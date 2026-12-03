//! `pacman --print-format` support: printf-like package formatting.
//!
//! Field letters match upstream pacman's `--print-format`:
//! `%a` arch, `%b` build date, `%d` description, `%e` pkgbase,
//! `%f` filename, `%g` base64 PGP signature, `%h` sha256, `%m` md5,
//! `%n` pkgname, `%p` packager, `%v` pkgver, `%l` location,
//! `%r` repository, `%s` size, `%C` checkdepends, `%D` depends,
//! `%G` groups, `%H` conflicts, `%L` licenses, `%M` makedepends,
//! `%O` optdepends, `%P` provides, `%R` replaces. `%%` is a literal
//! percent sign. Unknown letters are passed through unchanged.

use crate::package::Package;

/// Render `pkg` according to a `--print-format` string.
pub fn format_package(pkg: &Package, fmt: &str) -> String {
    let mut out = String::with_capacity(fmt.len() * 2);
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            None => out.push('%'),
            Some('%') => out.push('%'),
            Some(f) => push_field(&mut out, pkg, f),
        }
    }
    out
}

fn push_field(out: &mut String, p: &Package, f: char) {
    match f {
        'a' => out.push_str(&p.arch),
        'b' => out.push_str(&p.build_date.to_string()),
        'd' => out.push_str(&p.description),
        'e' => out.push_str(&p.name), // pkgbase ≈ pkgname for single-pkg specs
        'f' => out.push_str(&format!("{}-{}-{}.pkg.tar.zst", p.name, p.version, p.arch)),
        'g' | 'h' | 'm' => {} // signature/hash fields: not stored
        'n' => out.push_str(&p.name),
        'p' => {} // packager: not stored
        'v' => out.push_str(&p.version),
        'l' | 'r' => out.push_str(&p.repo),
        's' => out.push_str(&p.size.to_string()),
        'C' | 'G' | 'M' => {} // checkdepends/groups/makedepends: not stored
        'D' => push_list(out, &p.depends),
        'H' => push_list(out, &p.conflicts),
        'L' => push_list(
            out,
            &p.license
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        ),
        'O' => push_list(out, &p.opt_depends),
        'P' => push_list(out, &p.provides),
        'R' => push_list(out, &p.replaces),
        other => {
            out.push('%');
            out.push(other);
        }
    }
}

fn push_list(out: &mut String, items: &[String]) {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{InstallReason, Package, PackageScripts};

    fn pkg() -> Package {
        Package {
            name: "foo".into(),
            version: "1.2.3-1".into(),
            description: "a test package".into(),
            url: "https://example.com".into(),
            license: "MIT".into(),
            arch: "x86_64".into(),
            size: 1024,
            installed_size: 2048,
            depends: vec!["bar>=1".into(), "baz".into()],
            opt_depends: vec!["qux: for extra".into()],
            conflicts: vec!["old-foo".into()],
            provides: vec!["foo-git".into()],
            replaces: vec![],
            backup: vec![],
            files: vec![],
            scripts: PackageScripts::default(),
            repo: "core".into(),
            build_date: 1700000000,
            install_reason: InstallReason::Install,
        }
    }

    #[test]
    fn formats_common_fields() {
        // Arrange
        let p = pkg();
        // Act
        let out = format_package(&p, "%n %v %a %r");
        // Assert
        assert_eq!(out, "foo 1.2.3-1 x86_64 core");
    }

    #[test]
    fn list_fields_join_with_spaces() {
        // Arrange
        let p = pkg();
        // Act
        let out = format_package(&p, "deps:%D opt:%O conf:%H");
        // Assert
        assert_eq!(out, "deps:bar>=1 baz opt:qux: for extra conf:old-foo");
    }

    #[test]
    fn percent_and_unknown_passthrough() {
        // Arrange
        let p = pkg();
        // Act
        let out = format_package(&p, "100%% %n %Zend");
        // Assert
        assert_eq!(out, "100% foo %Zend");
    }

    #[test]
    fn missing_fields_render_empty() {
        // Arrange
        let p = pkg();
        // Act
        let out = format_package(&p, "[%g][%p][%C]");
        // Assert
        assert_eq!(out, "[][][]");
    }
}
