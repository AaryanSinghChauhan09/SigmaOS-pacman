//! Repository implementation
//!
//! Package repository management

use crate::group::PackageGroup;
use crate::package::Package;
use crate::pacman::FileEntry;
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Repository
pub struct Repository {
    pub name: String,
    pub url: String,
    /// Additional `Server` lines from pacman.conf — tried in order
    /// when the primary url fails (pacman mirror failover).
    pub mirrors: Vec<String>,
    pub packages: HashMap<String, Package>,
    /// Package groups from the repo's `groups` db file (pacman -Sg).
    pub groups: HashMap<String, PackageGroup>,
    /// pacman.conf `SigLevel` value governing db signature checks.
    pub sig_level: String,
    pub synced: bool,
    pub last_sync: u64,
}

impl Repository {
    /// Create new repository
    pub fn new(name: &str, url: &str) -> Result<Self> {
        Ok(Self {
            name: name.to_string(),
            url: url.to_string(),
            mirrors: Vec::new(),
            packages: HashMap::new(),
            groups: HashMap::new(),
            // Permissive default: verify signatures when published,
            // never require them. pacman.conf SigLevel overrides this.
            sig_level: "Optional".to_string(),
            synced: false,
            last_sync: 0,
        })
    }

    /// Add a mirror URL (additional `Server` line for this repo).
    pub fn add_mirror(&mut self, url: &str) {
        let url = url.trim();
        if !url.is_empty() && url != self.url && !self.mirrors.iter().any(|m| m == url) {
            self.mirrors.push(url.to_string());
        }
    }

    /// Sync repository
    ///
    /// Tries the primary `url` then each mirror in order (pacman
    /// mirror failover). If a url is a local directory, loads pacman
    /// `desc` files directly; otherwise downloads
    /// `{url}/syncdb.tar.gz` via curl and loads it.
    pub fn sync(&mut self) -> Result<()> {
        let mut loaded = None;
        let mut last_err: Option<anyhow::Error> = None;
        for url in std::iter::once(&self.url).chain(self.mirrors.iter()) {
            match self.sync_url(url) {
                Ok(m) => {
                    loaded = Some(m);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let (mut loaded, groups) = loaded.ok_or_else(|| {
            last_err.unwrap_or_else(|| anyhow::anyhow!("repository {} has no servers", self.name))
        })?;
        for pkg in loaded.values_mut() {
            pkg.repo = self.name.clone();
        }
        self.groups = groups;
        self.packages = loaded;
        self.synced = true;
        self.last_sync = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        Ok(())
    }

    /// Sync a single server url (primary or mirror).
    fn sync_url(
        &self,
        url: &str,
    ) -> Result<(HashMap<String, Package>, HashMap<String, PackageGroup>)> {
        if url.starts_with("http://") || url.starts_with("https://") {
            self.sync_remote_url(url)
        } else {
            load_repo_dir(Path::new(url))
        }
    }

    /// Download `{url}/<file>` and extract it into a temp dir.
    ///
    /// Returns `(temp_root, extract_dir)`; caller removes `temp_root`.
    fn fetch_db_tarball(&self, url: &str, file: &str) -> Result<(PathBuf, PathBuf)> {
        let tmp =
            std::env::temp_dir().join(format!("sigmaos-{}-{}", self.name, file.replace('.', "_")));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        let tarball = tmp.join(file);
        let file_url = format!("{}/{}", url.trim_end_matches('/'), file);
        let status = Command::new("curl")
            .args(["-fL", "--retry", "2"])
            .arg(&file_url)
            .arg("-o")
            .arg(&tarball)
            .status()?;
        if !status.success() {
            let _ = std::fs::remove_dir_all(&tmp);
            anyhow::bail!("failed to download {} for repository {}", file, self.name);
        }
        // Verify the detached signature when the repo publishes one and a
        // keyring is available (pacman SigLevel parity). A present-but-bad
        // signature is a hard failure (triggers mirror failover); a
        // missing .sig only fails when SigLevel requires it.
        // SIGMAOS_PACMAN_NOSIG=1 or SigLevel=Never disables verification.
        let level = self.sig_level.as_str();
        if std::env::var_os("SIGMAOS_PACMAN_NOSIG").is_none() && !sig_level_never(level) {
            verify_db_signature(
                url,
                &tarball,
                file,
                &self.name,
                sig_level_db_required(level),
            )?;
        }
        let extract = tmp.join("db");
        std::fs::create_dir_all(&extract)?;
        let status = Command::new("tar")
            .args(["-xf"])
            .arg(&tarball)
            .arg("-C")
            .arg(&extract)
            .status()?;
        if !status.success() {
            let _ = std::fs::remove_dir_all(&tmp);
            anyhow::bail!("failed to extract {} for repository {}", file, self.name);
        }
        Ok((tmp, extract))
    }

    /// Download and unpack the remote sync db tarball.
    fn sync_remote_url(
        &self,
        url: &str,
    ) -> Result<(HashMap<String, Package>, HashMap<String, PackageGroup>)> {
        let (tmp, extract) = self.fetch_db_tarball(url, "syncdb.tar.gz")?;
        let result = load_repo_dir(&extract);
        let _ = std::fs::remove_dir_all(&tmp);
        result
    }

    /// Sync the files database (`pacman -Fy` equivalent).
    ///
    /// Downloads `{url}/files.tar.gz` (remote) or reads per-package
    /// `files` entries (local dir) and attaches file lists to the
    /// matching packages already loaded by [`Repository::sync`].
    pub fn sync_files(&mut self) -> Result<()> {
        let mut loaded = None;
        let mut last_err: Option<anyhow::Error> = None;
        for url in std::iter::once(&self.url).chain(self.mirrors.iter()) {
            let is_remote = url.starts_with("http://") || url.starts_with("https://");
            let r = if is_remote {
                match self.fetch_db_tarball(url, "files.tar.gz") {
                    Ok((tmp, extract)) => {
                        let r = load_files_dir(&extract);
                        let _ = std::fs::remove_dir_all(&tmp);
                        r
                    }
                    Err(e) => Err(e),
                }
            } else {
                load_files_dir(Path::new(url))
            };
            match r {
                Ok(m) => {
                    loaded = Some(m);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let loaded = loaded.ok_or_else(|| {
            last_err.unwrap_or_else(|| anyhow::anyhow!("repository {} has no servers", self.name))
        })?;
        for (name, files) in loaded {
            if let Some(pkg) = self.packages.get_mut(&name) {
                pkg.files = files;
            }
        }
        Ok(())
    }

    /// Get package
    pub fn get_package(&self, name: &str) -> Option<&Package> {
        self.packages.get(name)
    }

    /// Add package
    pub fn add_package(&mut self, package: Package) {
        self.packages.insert(package.name.clone(), package);
    }

    /// Remove package
    pub fn remove_package(&mut self, name: &str) -> Option<Package> {
        self.packages.remove(name)
    }

    /// Search packages
    pub fn search(&self, query: &str) -> Result<Vec<Package>> {
        let query_lower = query.to_lowercase();
        let mut results = Vec::new();

        for package in self.packages.values() {
            if package.name.to_lowercase().contains(&query_lower)
                || package.description.to_lowercase().contains(&query_lower)
            {
                results.push(package.clone());
            }
        }

        Ok(results)
    }

    /// List all packages
    pub fn list_packages(&self) -> Vec<&Package> {
        self.packages.values().collect()
    }

    /// Check if repository is synced
    pub fn is_synced(&self) -> bool {
        self.synced
    }

    /// Get last sync time
    pub fn get_last_sync(&self) -> u64 {
        self.last_sync
    }
}

/// Candidate GPG home dirs for repo db signature verification, in order.
fn gnupg_homes() -> Vec<PathBuf> {
    let mut homes = Vec::new();
    if let Some(h) = std::env::var_os("SIGMAOS_PACMAN_GNUPGHOME") {
        homes.push(PathBuf::from(h));
    }
    homes.push(PathBuf::from("/etc/sigmaos/pacman.d/gnupg"));
    homes.push(PathBuf::from("/etc/pacman.d/gnupg"));
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        homes.push(PathBuf::from(xdg).join("sigmaos/pacman.d/gnupg"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        homes.push(PathBuf::from(home).join(".local/share/sigmaos/pacman.d/gnupg"));
    }
    homes
}

/// `warn_missing=false` stays silent when no `.sig` is published — used
/// for package payloads where unsigned archives are common.
/// `required=true` turns a missing signature (or missing keyring) into
/// a hard error, matching pacman `SigLevel = ... Required`.
pub(crate) fn verify_optional_signature(
    base_url: &str,
    tarball: &Path,
    file: &str,
    repo: &str,
    required: bool,
) -> Result<()> {
    verify_detached_signature(base_url, tarball, file, repo, false, required)
}

/// Same as [`verify_optional_signature`] but warns on missing sigs —
/// used for repo databases.
pub(crate) fn verify_db_signature(
    base_url: &str,
    tarball: &Path,
    file: &str,
    repo: &str,
    required: bool,
) -> Result<()> {
    verify_detached_signature(base_url, tarball, file, repo, !required, required)
}

/// True when a pacman `SigLevel` value disables verification entirely.
pub(crate) fn sig_level_never(level: &str) -> bool {
    level
        .split_whitespace()
        .any(|t| t.eq_ignore_ascii_case("never"))
}

/// Whether `SigLevel` requires a *database* signature. `DatabaseRequired`
/// or a bare `Required` (without `DatabaseOptional`) counts.
pub(crate) fn sig_level_db_required(level: &str) -> bool {
    let has = |tok: &str| {
        level
            .split_whitespace()
            .any(|t| t.eq_ignore_ascii_case(tok))
    };
    has("DatabaseRequired") || (has("Required") && !has("DatabaseOptional"))
}

/// Whether `SigLevel` requires a *package* signature.
pub(crate) fn sig_level_pkg_required(level: &str) -> bool {
    let has = |tok: &str| {
        level
            .split_whitespace()
            .any(|t| t.eq_ignore_ascii_case(tok))
    };
    has("PackageRequired") || (has("Required") && !has("PackageOptional"))
}

fn verify_detached_signature(
    base_url: &str,
    tarball: &Path,
    file: &str,
    repo: &str,
    warn_missing: bool,
    required: bool,
) -> Result<()> {
    let sig_url = format!("{}/{}.sig", base_url.trim_end_matches('/'), file);
    let sig_tmp = tarball.with_file_name(format!("{file}.sig"));
    let fetched = Command::new("curl")
        .args(["-fsSL", "--max-time", "15", &sig_url, "-o"])
        .arg(&sig_tmp)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !fetched || !sig_tmp.is_file() {
        let _ = std::fs::remove_file(&sig_tmp);
        if required {
            anyhow::bail!(
                "repository {}: required signature missing for {}",
                repo,
                file
            );
        }
        if warn_missing {
            eprintln!(
                "warning: repository {}: no signature for {} (unsigned)",
                repo, file
            );
        }
        return Ok(());
    }
    let gnupg = gnupg_homes().into_iter().find(|h| h.is_dir());
    let Some(gnupg) = gnupg else {
        let _ = std::fs::remove_file(&sig_tmp);
        if required {
            anyhow::bail!(
                "repository {}: {}.sig present but no pacman keyring found",
                repo,
                file
            );
        }
        eprintln!(
            "warning: repository {}: {}.sig present but no pacman keyring found — skipping verification",
            repo, file
        );
        return Ok(());
    };
    let status = Command::new("gpg")
        .arg("--homedir")
        .arg(gnupg.to_str().unwrap_or(""))
        .args(["--batch", "--verify"])
        .arg(&sig_tmp)
        .arg(tarball)
        .status()?;
    let _ = std::fs::remove_file(&sig_tmp);
    if !status.success() {
        anyhow::bail!(
            "repository {}: signature verification failed for {}",
            repo,
            file
        );
    }
    Ok(())
}

/// Load a pacman sync-db directory into packages and groups.
///
/// Handles both layouts: a flat directory of `desc` files, or the
/// per-package subdirectory layout (`<pkg>/desc`), plus a top-level
/// `groups` file (pacman -Sg data).
fn load_repo_dir(dir: &Path) -> Result<(HashMap<String, Package>, HashMap<String, PackageGroup>)> {
    // A repository directory may contain a pacman `repo.db.tar.gz`
    // (or `repo.db`) archive instead of loose desc dirs — the layout
    // produced by repo-add/repo-remove and served by real mirrors.
    // Extract it and load the per-package dirs inside.
    for db_name in ["repo.db.tar.gz", "repo.db"] {
        let db = dir.join(db_name);
        if db.is_file() {
            let tmp = std::env::temp_dir().join(format!(
                "sigmaos-db-{}-{}",
                std::process::id(),
                db_name.replace('.', "_")
            ));
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp)?;
            let status = Command::new("tar")
                .arg("-xf")
                .arg(&db)
                .arg("-C")
                .arg(&tmp)
                .status()?;
            if !status.success() {
                let _ = std::fs::remove_dir_all(&tmp);
                anyhow::bail!("failed to extract {}", db.display());
            }
            let res = load_repo_dir(&tmp);
            let _ = std::fs::remove_dir_all(&tmp);
            // A loose `groups` file next to the db archive still
            // applies — merge entries the archive doesn't define.
            return merge_loose_groups(res?, dir);
        }
    }
    let mut out = HashMap::new();
    let mut groups = HashMap::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        // Top-level `groups` file carries package-group definitions.
        if path.is_file() && path.file_name().map(|n| n == "groups").unwrap_or(false) {
            if let Ok(text) = std::fs::read_to_string(&path) {
                groups = parse_groups_db(&text);
            }
            continue;
        }
        let desc = if path.is_dir() {
            path.join("desc")
        } else if path.is_file() && path.file_name().map(|n| n == "desc").unwrap_or(false) {
            path.clone()
        } else {
            continue;
        };
        if desc.is_file() {
            if let Ok(text) = std::fs::read_to_string(&desc) {
                if let Some(pkg) = parse_desc(&text) {
                    out.insert(pkg.name.clone(), pkg);
                }
            }
        }
    }
    Ok((out, groups))
}

/// Merge a loose `groups` file sitting next to a `repo.db*` archive
/// into an already-loaded `(packages, groups)` pair. Archive-defined
/// groups win; loose entries only fill gaps.
fn merge_loose_groups(
    mut res: (HashMap<String, Package>, HashMap<String, PackageGroup>),
    dir: &Path,
) -> Result<(HashMap<String, Package>, HashMap<String, PackageGroup>)> {
    let loose = dir.join("groups");
    if loose.is_file() {
        if let Ok(text) = std::fs::read_to_string(&loose) {
            for (name, g) in parse_groups_db(&text) {
                res.1.entry(name).or_insert(g);
            }
        }
    }
    Ok(res)
}

/// Parse a pacman sync-db `groups` file.
///
/// Format: repeated `%GROUP%` blocks — the group name follows the
/// marker, `%DESCRIPTION%` introduces the description, and
/// `%PACKAGES%` introduces the member package list which runs until
/// the next `%`-field or end of file.
fn parse_groups_db(text: &str) -> HashMap<String, PackageGroup> {
    #[derive(PartialEq)]
    enum Section {
        None,
        Name,
        Desc,
        Packages,
    }
    let mut groups = HashMap::new();
    let mut section = Section::None;
    let mut cur: Option<PackageGroup> = None;
    for raw in text.lines() {
        let line = raw.trim();
        match line {
            "%GROUP%" => {
                if let Some(g) = cur.take() {
                    groups.insert(g.name.clone(), g);
                }
                cur = Some(PackageGroup::new("", ""));
                section = Section::Name;
            }
            "%DESCRIPTION%" => section = Section::Desc,
            "%PACKAGES%" => section = Section::Packages,
            _ if line.starts_with('%') => section = Section::None,
            "" => {}
            _ => {
                let Some(g) = cur.as_mut() else { continue };
                match section {
                    Section::Name => g.name = line.to_string(),
                    Section::Desc => g.description = line.to_string(),
                    Section::Packages => g.packages.push(line.to_string()),
                    Section::None => {}
                }
            }
        }
    }
    if let Some(g) = cur.take() {
        if !g.name.is_empty() {
            groups.insert(g.name.clone(), g);
        }
    }
    groups
}

/// Load a pacman files-db directory into a `pkgname → files` map.
///
/// Pacman files dbs use the same per-package subdirectory layout as
/// sync dbs, but each dir contains a `files` file instead of `desc`.
fn load_files_dir(dir: &Path) -> Result<HashMap<String, Vec<FileEntry>>> {
    // Handle packed files db archives like load_db_dir does for descs.
    for db_name in ["files.db.tar.gz", "files.tar.gz"] {
        let db = dir.join(db_name);
        if db.is_file() {
            let tmp = std::env::temp_dir().join(format!(
                "sigmaos-filesdb-{}-{}",
                std::process::id(),
                db_name.replace('.', "_")
            ));
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp)?;
            let status = Command::new("tar")
                .arg("-xf")
                .arg(&db)
                .arg("-C")
                .arg(&tmp)
                .status()?;
            if !status.success() {
                let _ = std::fs::remove_dir_all(&tmp);
                anyhow::bail!("failed to extract {}", db.display());
            }
            let result = load_files_dir(&tmp);
            let _ = std::fs::remove_dir_all(&tmp);
            return result;
        }
    }
    let mut out = HashMap::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let files_path = path.join("files");
        if files_path.is_file() {
            if let Ok(text) = std::fs::read_to_string(&files_path) {
                out.insert(name, parse_files_db(&text));
            }
        }
    }
    Ok(out)
}

/// Parse a pacman files-db `files` file.
///
/// Format: `%FILES%` section header followed by one path per line;
/// paths ending in `/` are directories. Other `%FIELD%` sections
/// terminate the list.
fn parse_files_db(text: &str) -> Vec<FileEntry> {
    let mut in_files = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t == "%FILES%" {
            in_files = true;
            continue;
        }
        if t.starts_with('%') && t.ends_with('%') {
            in_files = false;
            continue;
        }
        if !in_files || t.is_empty() {
            continue;
        }
        let is_dir = t.ends_with('/');
        out.push(FileEntry {
            path: PathBuf::from(t.trim_end_matches('/')),
            size: 0,
            // mode records dir-ness heuristically: S_IFDIR|0755 vs S_IFREG|0644
            mode: if is_dir { 0o40755 } else { 0o100644 },
        });
    }
    out
}

/// Parse a pacman `desc` file into a [`Package`].
///
/// Returns `None` when `%NAME%` is absent. `%`-fields and list fields
/// (`%DEPENDS%`, `%OPTDEPENDS%`, `%CONFLICTS%`, `%PROVIDES%`,
/// `%REPLACES%`, `%LICENSE%`) follow the pacman db format.
pub(crate) fn parse_desc(text: &str) -> Option<Package> {
    let mut name = String::new();
    let mut version = String::new();
    let mut p = Package::new("", "");
    let mut field: Option<String> = None;
    let mut list: Option<&'static str> = None;
    let mut in_list = false;

    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('%') && t.ends_with('%') && t.len() > 2 {
            field = Some(t[1..t.len() - 1].to_string());
            list = match field.as_deref() {
                Some("DEPENDS") => Some("depends"),
                Some("OPTDEPENDS") => Some("optdepends"),
                Some("CONFLICTS") => Some("conflicts"),
                Some("PROVIDES") => Some("provides"),
                Some("REPLACES") => Some("replaces"),
                Some("LICENSE") => Some("license"),
                Some("BACKUP") => Some("backup"),
                _ => None,
            };
            in_list = list.is_some();
            continue;
        }
        if in_list {
            if t.is_empty() {
                in_list = false;
                list = None;
                field = None;
            } else {
                match list {
                    Some("depends") => p.depends.push(t.to_string()),
                    Some("optdepends") => p.opt_depends.push(t.to_string()),
                    Some("conflicts") => p.conflicts.push(t.to_string()),
                    Some("provides") => p.provides.push(t.to_string()),
                    Some("replaces") => p.replaces.push(t.to_string()),
                    Some("backup") => p.backup.push(t.trim_start_matches('/').to_string()),
                    Some("license") => {
                        if !p.license.is_empty() {
                            p.license.push(' ');
                        }
                        p.license.push_str(t);
                    }
                    _ => {}
                }
                continue;
            }
        }
        match field.as_deref() {
            Some("NAME") => name = t.to_string(),
            Some("VERSION") => version = t.to_string(),
            Some("ARCH") => p.arch = t.to_string(),
            Some("DESC") => p.description = t.to_string(),
            Some("URL") => p.url = t.to_string(),
            Some("ISIZE") => p.installed_size = t.parse().unwrap_or(0),
            Some("CSIZE") => p.size = t.parse().unwrap_or(0),
            Some("BUILDDATE") => p.build_date = t.parse().unwrap_or(0),
            Some("REASON") => p.install_reason = crate::package::InstallReason::from_db(t),
            _ => {}
        }
        field = None;
    }

    if name.is_empty() {
        return None;
    }
    p.name = name;
    p.version = version;
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_desc() {
        let desc = "%NAME%\nfoo\n%VERSION%\n1.0-1\n%ARCH%\nx86_64\n%DESC%\nFoo pkg\n%URL%\nhttps://x\n%LICENSE%\nMIT\n%DEPENDS%\nbar\nbaz\n%ISIZE%\n1024\n";
        let p = parse_desc(desc).unwrap();
        assert_eq!(p.name, "foo");
        assert_eq!(p.version, "1.0-1");
        assert_eq!(p.depends, vec!["bar", "baz"]);
        assert_eq!(p.license, "MIT");
        assert_eq!(p.installed_size, 1024);
    }

    #[test]
    fn test_sync_local_dir() {
        let dir = tempfile::tempdir().unwrap();
        let pkgdir = dir.path().join("foo");
        std::fs::create_dir_all(&pkgdir).unwrap();
        std::fs::write(pkgdir.join("desc"), "%NAME%\nfoo\n%VERSION%\n1.0-1\n").unwrap();
        let mut repo = Repository::new("local", dir.path().to_str().unwrap()).unwrap();
        repo.sync().unwrap();
        assert!(repo.is_synced());
        assert!(repo.get_package("foo").is_some());
        assert!(repo.get_last_sync() > 0);
    }

    #[test]
    fn test_sync_missing_dir_errors() {
        let mut repo = Repository::new("bad", "/nonexistent/sigmaos-db").unwrap();
        assert!(repo.sync().is_err());
        assert!(!repo.is_synced());
    }

    #[test]
    fn test_parse_files_db() {
        let text = "%FILES%\nusr/bin/foo\netc/\nusr/lib/libfoo.so\n%FOO%\nbar\n";
        let files = parse_files_db(text);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].path, PathBuf::from("usr/bin/foo"));
        assert_eq!(files[0].mode, 0o100644);
        assert_eq!(files[1].path, PathBuf::from("etc"));
        assert_eq!(files[1].mode, 0o40755);
        assert_eq!(files[2].path, PathBuf::from("usr/lib/libfoo.so"));
    }

    #[test]
    fn test_sync_files_local_dir() {
        let dir = tempfile::tempdir().unwrap();
        let pkgdir = dir.path().join("foo");
        std::fs::create_dir_all(&pkgdir).unwrap();
        std::fs::write(pkgdir.join("desc"), "%NAME%\nfoo\n%VERSION%\n1.0-1\n").unwrap();
        std::fs::write(pkgdir.join("files"), "%FILES%\nusr/bin/foo\n").unwrap();
        let mut repo = Repository::new("local", dir.path().to_str().unwrap()).unwrap();
        repo.sync().unwrap();
        repo.sync_files().unwrap();
        let pkg = repo.get_package("foo").unwrap();
        assert_eq!(pkg.files.len(), 1);
        assert_eq!(pkg.files[0].path, PathBuf::from("usr/bin/foo"));
        assert_eq!(pkg.repo, "local");
    }

    #[test]
    fn groups_file_parses_into_repo_groups() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("groups"),
            "%GROUP%\nbase\n%DESCRIPTION%\nBase packages\n%PACKAGES%\nfilesystem\nlinux\n%GROUP%\nfoo\n%PACKAGES%\nbar\n",
        )
        .unwrap();
        let mut repo = Repository::new("core", dir.path().to_str().unwrap()).unwrap();
        repo.sync().unwrap();
        let base = repo.groups.get("base").unwrap();
        assert_eq!(base.description, "Base packages");
        assert_eq!(base.packages, vec!["filesystem", "linux"]);
        assert_eq!(repo.groups["foo"].packages, vec!["bar"]);
    }
}
