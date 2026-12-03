//! Load packages from local `.pkg.tar.*` archives (`pacman -U` support).
//!
//! A package archive is a (possibly compressed) tar containing at least
//! `.PKGINFO` (key/value metadata), optionally `.INSTALL` (install
//! scripts), `.MTREE`, and the payload files under `./`.

use crate::package::{Package, PackageScripts};
use crate::pacman::FileEntry;
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

/// Extensions recognised as SigmaOS/pacman package archives, mapped to
/// the decompressor used to produce a plain tar stream.
fn decompressor_for(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy();
    if name.ends_with(".pkg.tar.zst") {
        Some("zstd")
    } else if name.ends_with(".pkg.tar.xz") {
        Some("xz")
    } else if name.ends_with(".pkg.tar.gz") || name.ends_with(".pkg.tar.lz") {
        Some("gzip")
    } else if name.ends_with(".pkg.tar.bz2") {
        Some("bzip2")
    } else if name.ends_with(".pkg.tar") {
        Some("cat")
    } else {
        None
    }
}

/// True when `path` looks like a package archive we can load.
pub fn is_package_archive(path: &Path) -> bool {
    decompressor_for(path).is_some()
}

/// Decompress `archive` to `out_tar` using the tool matching its suffix.
fn decompress(archive: &Path, out_tar: &Path) -> Result<()> {
    let tool = decompressor_for(archive).context("not a .pkg.tar.* archive")?;
    if tool == "cat" {
        fs::copy(archive, out_tar)?;
        return Ok(());
    }
    use std::io::Write;
    let output = Command::new(tool)
        .args(["-dc"])
        .arg(archive)
        .output()
        .with_context(|| format!("failed to run {}", tool))?;
    if !output.status.success() {
        anyhow::bail!("{} failed to decompress {}", tool, archive.display());
    }
    fs::File::create(out_tar)?.write_all(&output.stdout)?;
    Ok(())
}

/// Parse `.PKGINFO` (`key = value` lines; repeated keys are list fields)
/// into a [`Package`].
fn parse_pkginfo(text: &str) -> Result<Package> {
    let mut pkg: Option<Package> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let v = v.trim();
            let p = pkg.get_or_insert_with(|| Package::new("", ""));
            match key.as_str() {
                "pkgname" => p.name = v.to_string(),
                "pkgver" => p.version = v.to_string(),
                "pkgdesc" => p.description = v.to_string(),
                "url" => p.url = v.to_string(),
                "builddate" => p.build_date = v.parse().unwrap_or(0),
                "size" => p.size = v.parse().unwrap_or(0),
                "arch" => p.arch = v.to_string(),
                "license" => {
                    if !p.license.is_empty() {
                        p.license.push(' ');
                    }
                    p.license.push_str(v);
                }
                "depend" => p.depends.push(v.to_string()),
                "optdepend" => {
                    // Strip the ": description" suffix for the dep spec.
                    p.opt_depends
                        .push(v.split(':').next().unwrap_or(v).trim().to_string());
                }
                "conflict" => p.conflicts.push(v.to_string()),
                "provides" => p.provides.push(v.to_string()),
                "replaces" => p.replaces.push(v.to_string()),
                "backup" => p.backup.push(v.trim_start_matches('/').to_string()),
                _ => {}
            }
        }
    }
    let mut pkg = pkg.context(".PKGINFO has no recognised fields")?;
    if pkg.name.is_empty() {
        anyhow::bail!(".PKGINFO missing pkgname");
    }
    if pkg.version.is_empty() {
        anyhow::bail!(".PKGINFO missing pkgver");
    }
    pkg.repo = "local".to_string();
    Ok(pkg)
}

/// Extract a named install-script function body from `.INSTALL` text.
///
/// `.INSTALL` files define bash functions like `pre_install() { ... }`.
/// We capture the body between the opening brace and the closing brace
/// at column 0 — sufficient for the hooks this engine records.
fn extract_function(script: &str, name: &str) -> Option<String> {
    let mut in_fn = false;
    let mut body = String::new();
    let mut depth = 0i32;
    for line in script.lines() {
        if !in_fn {
            let trimmed = line.trim_start();
            if trimmed.starts_with(&format!("{}()", name))
                || trimmed.starts_with(&format!("function {}", name))
            {
                in_fn = true;
                if let Some(pos) = line.find('{') {
                    let rest = &line[pos + 1..];
                    depth = 1 + rest.matches('}').count() as i32 - rest.matches('{').count() as i32;
                    if depth <= 0 {
                        // One-line function: keep text before the
                        // closing brace.
                        let keep = rest.split('}').next().unwrap_or("");
                        return Some(keep.trim().to_string());
                    }
                    body.push_str(rest);
                    body.push('\n');
                }
            }
            continue;
        }
        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
        if depth <= 0 {
            // The closing brace is on this line — keep only the text
            // before it so the body stays brace-balanced.
            let keep = line.split('}').next().unwrap_or("");
            if !keep.trim().is_empty() {
                body.push_str(keep);
                body.push('\n');
            }
            return Some(body.trim().to_string());
        }
        body.push_str(line);
        body.push('\n');
    }
    if in_fn && !body.trim().is_empty() {
        Some(body.trim().to_string())
    } else {
        None
    }
}

/// Parse `.INSTALL` into [`PackageScripts`].
fn parse_install_script(text: &str) -> PackageScripts {
    PackageScripts {
        pre_install: extract_function(text, "pre_install"),
        post_install: extract_function(text, "post_install"),
        pre_remove: extract_function(text, "pre_remove"),
        post_remove: extract_function(text, "post_remove"),
        pre_upgrade: extract_function(text, "pre_upgrade"),
        post_upgrade: extract_function(text, "post_upgrade"),
    }
}

/// Metadata files at the archive root that are not payload.
fn is_metadata(name: &str) -> bool {
    matches!(
        name,
        ".PKGINFO" | ".MTREE" | ".BUILDINFO" | ".INSTALL" | ".MTREE.sig" | ".PKGINFO.sig"
    )
}

/// Walk the extracted payload and build the [`FileEntry`] list.
fn collect_files(root: &Path) -> Result<Vec<FileEntry>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            // Top-level metadata files are not payload.
            if path.parent() == Some(root) && is_metadata(&name) {
                continue;
            }
            let meta = entry.metadata()?;
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o7777
            };
            #[cfg(not(unix))]
            let mode = if meta.is_dir() { 0o755 } else { 0o644 };
            out.push(FileEntry {
                path: rel,
                size: if meta.is_dir() { 0 } else { meta.len() },
                mode,
            });
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// Load a [`Package`] from a local `.pkg.tar.*` archive.
///
/// Extracts `.PKGINFO` for metadata, `.INSTALL` for script hooks, and
/// walks the payload for the file list. Does not verify signatures —
/// callers needing that should verify before calling.
pub fn load_package_archive(archive: &Path) -> Result<Package> {
    let tmp = tempfile::tempdir()?;
    let tar_path = tmp.path().join("pkg.tar");
    decompress(archive, &tar_path)?;

    let extract = tmp.path().join("root");
    fs::create_dir_all(&extract)?;
    let status = Command::new("tar")
        .args(["-xf"])
        .arg(&tar_path)
        .arg("-C")
        .arg(&extract)
        .status()?;
    if !status.success() {
        anyhow::bail!("failed to extract {}", archive.display());
    }

    let pkginfo = fs::read_to_string(extract.join(".PKGINFO"))
        .with_context(|| format!("{} has no .PKGINFO", archive.display()))?;
    let mut pkg = parse_pkginfo(&pkginfo)?;

    let install_path = extract.join(".INSTALL");
    if install_path.is_file() {
        if let Ok(text) = fs::read_to_string(&install_path) {
            pkg.scripts = parse_install_script(&text);
        }
    }

    pkg.files = collect_files(&extract)?;
    if pkg.installed_size == 0 {
        pkg.installed_size = pkg.files.iter().map(|f| f.size).sum();
    }
    Ok(pkg)
}

/// Extract a package archive's payload into `dest_root`.
///
/// Metadata members (`.PKGINFO`, `.INSTALL`, `.MTREE`, `*.sig`, …) are
/// skipped; every other member is copied under `dest_root` with its
/// recorded mode. Paths containing `..` are rejected. Returns the
/// installed [`FileEntry`] list (real sizes and modes) plus the
/// package's `.INSTALL` script hooks.
pub fn extract_package(
    archive: &Path,
    dest_root: &Path,
) -> Result<(Vec<FileEntry>, crate::package::PackageScripts)> {
    let tmp = tempfile::tempdir()?;
    let tar_path = tmp.path().join("pkg.tar");
    decompress(archive, &tar_path)?;

    let staging = tmp.path().join("root");
    fs::create_dir_all(&staging)?;
    let status = Command::new("tar")
        .args(["-xf"])
        .arg(&tar_path)
        .arg("-C")
        .arg(&staging)
        .status()?;
    if !status.success() {
        anyhow::bail!("failed to extract {}", archive.display());
    }

    let scripts = fs::read_to_string(staging.join(".INSTALL"))
        .map(|t| parse_install_script(&t))
        .unwrap_or_default();
    let entries = collect_files(&staging)?;
    for entry in &entries {
        let rel = entry
            .path
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if rel.split('/').any(|c| c == "..") {
            anyhow::bail!("archive member escapes root: {}", entry.path.display());
        }
        let src = staging.join(&entry.path);
        let dst = dest_root.join(&entry.path);
        let meta = fs::metadata(&src)?;
        if meta.is_dir() {
            fs::create_dir_all(&dst)?;
        } else {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src, &dst)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dst, fs::Permissions::from_mode(entry.mode))?;
        }
    }
    Ok((entries, scripts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_archive(dir: &Path, name: &str) -> PathBuf {
        // Build a minimal .pkg.tar.gz with .PKGINFO, .INSTALL, payload.
        let src = dir.join("src");
        fs::create_dir_all(src.join("usr/bin")).unwrap();
        fs::write(
            src.join(".PKGINFO"),
            "pkgname = demo\npkgver = 1.2-3\npkgdesc = Demo pkg\nurl = https://example\n\
             arch = x86_64\nsize = 100\nbuilddate = 1700000000\nlicense = MIT\n\
             depend = glibc\noptdepend = bash: for scripts\nconflict = old-demo\n\
             provides = demo-virt = 1.2\n",
        )
        .unwrap();
        fs::write(
            src.join(".INSTALL"),
            "pre_install() {\n    echo hi\n}\n\npost_install() {\n    true\n}\n",
        )
        .unwrap();
        fs::write(src.join("usr/bin/demo"), "#!/bin/sh\necho demo\n").unwrap();
        let archive = dir.join(name);
        let status = Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success());
        archive
    }

    #[test]
    fn loads_pkginfo_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = make_archive(tmp.path(), "demo-1.2-3-x86_64.pkg.tar.gz");
        let pkg = load_package_archive(&archive).unwrap();
        assert_eq!(pkg.name, "demo");
        assert_eq!(pkg.version, "1.2-3");
        assert_eq!(pkg.description, "Demo pkg");
        assert_eq!(pkg.depends, vec!["glibc"]);
        assert_eq!(pkg.opt_depends, vec!["bash"]);
        assert_eq!(pkg.conflicts, vec!["old-demo"]);
        assert_eq!(pkg.provides, vec!["demo-virt = 1.2"]);
        assert_eq!(pkg.repo, "local");
    }

    #[test]
    fn collects_payload_files_and_skips_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = make_archive(tmp.path(), "demo-1.2-3-x86_64.pkg.tar.gz");
        let pkg = load_package_archive(&archive).unwrap();
        let paths: Vec<_> = pkg.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(paths.len(), 3); // usr/, usr/bin/, usr/bin/demo
        assert!(paths.iter().any(|p| p.ends_with("usr/bin/demo")));
        assert!(!paths.iter().any(|p| p.starts_with(".PKGINFO")));
    }

    #[test]
    fn extracts_install_scripts() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = make_archive(tmp.path(), "demo-1.2-3-x86_64.pkg.tar.gz");
        let pkg = load_package_archive(&archive).unwrap();
        assert!(pkg.scripts.pre_install.is_some());
        assert!(pkg.scripts.post_install.is_some());
        assert!(pkg.scripts.pre_remove.is_none());
    }

    #[test]
    fn rejects_non_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("foo.txt");
        fs::write(&f, "hi").unwrap();
        assert!(load_package_archive(&f).is_err());
        assert!(!is_package_archive(&f));
    }
}
