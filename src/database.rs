//! Database implementation
//!
//! Package database management

use crate::package::Package;
use anyhow::Result;
use std::collections::HashMap;
use std::path::PathBuf;

/// Package database
pub struct PackageDatabase {
    pub packages: HashMap<String, Package>,
    pub files: HashMap<PathBuf, Vec<String>>,
    pub groups: HashMap<String, Vec<String>>,
    pub installed: bool,
    /// Localdb root; each package occupies `<path>/<name>/` with
    /// `desc` and `files` entries (pacman local-db layout).
    pub path: PathBuf,
}

impl PackageDatabase {
    /// Default localdb location.
    pub fn default_path() -> PathBuf {
        std::env::var_os("SIGMAOS_LOCALDB")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/var/lib/sigmaos/pacman/local"))
    }

    /// Create new package database
    pub fn new() -> Result<Self> {
        Ok(Self {
            packages: HashMap::new(),
            files: HashMap::new(),
            groups: HashMap::new(),
            installed: false,
            path: Self::default_path(),
        })
    }

    /// Create a database rooted at a custom localdb path.
    pub fn with_path(path: PathBuf) -> Result<Self> {
        let mut db = Self::new()?;
        db.path = path;
        Ok(db)
    }

    /// Initialize database by loading the localdb from disk.
    pub fn init(&mut self) -> Result<()> {
        self.packages.clear();
        self.files.clear();
        if self.path.is_dir() {
            for entry in std::fs::read_dir(&self.path)? {
                let entry = entry?;
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let desc = dir.join("desc");
                if let Ok(text) = std::fs::read_to_string(&desc) {
                    if let Some(mut pkg) = crate::repository::parse_desc(&text) {
                        pkg.repo = "local".to_string();
                        if let Ok(files_text) = std::fs::read_to_string(dir.join("files")) {
                            pkg.files = files_text
                                .lines()
                                .filter(|l| !l.trim().is_empty())
                                .map(|l| crate::pacman::FileEntry {
                                    path: PathBuf::from(l.trim()),
                                    size: 0,
                                    mode: 0,
                                })
                                .collect();
                        }
                        for f in &pkg.files {
                            self.files
                                .entry(f.path.clone())
                                .or_default()
                                .push(pkg.name.clone());
                        }
                        self.packages.insert(pkg.name.clone(), pkg);
                    }
                }
            }
        }
        self.installed = true;
        Ok(())
    }

    /// Persist the database to the localdb directory.
    pub fn save(&self) -> Result<()> {
        for pkg in self.packages.values() {
            let dir = self.path.join(&pkg.name);
            std::fs::create_dir_all(&dir)?;
            let mut desc = format!(
                "%NAME%\n{}\n%VERSION%\n{}\n%ARCH%\n{}\n%DESC%\n{}\n%URL%\n{}\n",
                pkg.name, pkg.version, pkg.arch, pkg.description, pkg.url
            );
            if !pkg.license.is_empty() {
                desc.push_str(&format!("%LICENSE%\n{}\n", pkg.license));
            }
            if !pkg.depends.is_empty() {
                desc.push_str("%DEPENDS%\n");
                for d in &pkg.depends {
                    desc.push_str(d);
                    desc.push('\n');
                }
            }
            if !pkg.opt_depends.is_empty() {
                desc.push_str("%OPTDEPENDS%\n");
                for d in &pkg.opt_depends {
                    desc.push_str(d);
                    desc.push('\n');
                }
            }
            if !pkg.backup.is_empty() {
                desc.push_str("%BACKUP%\n");
                for b in &pkg.backup {
                    desc.push_str(b);
                    desc.push('\n');
                }
            }
            desc.push_str(&format!(
                "%ISIZE%\n{}\n%CSIZE%\n{}\n%REASON%\n{}\n",
                pkg.installed_size,
                pkg.size,
                pkg.install_reason.to_db()
            ));
            std::fs::write(dir.join("desc"), desc)?;
            let files: String = pkg
                .files
                .iter()
                .map(|f| format!("{}\n", f.path.display()))
                .collect();
            std::fs::write(dir.join("files"), files)?;
        }
        Ok(())
    }

    /// Add package
    pub fn add(&mut self, package: Package) -> Result<()> {
        self.packages.insert(package.name.clone(), package.clone());

        // Update file database
        for file in &package.files {
            self.files
                .entry(file.path.clone())
                .or_default()
                .push(package.name.clone());
        }

        Ok(())
    }

    /// Remove package
    pub fn remove(&mut self, name: &str) -> Result<()> {
        if let Some(package) = self.packages.remove(name) {
            let _ = std::fs::remove_dir_all(self.path.join(name));
            // Update file database
            for file in &package.files {
                if let Some(packages) = self.files.get_mut(&file.path) {
                    packages.retain(|p| p != name);
                    if packages.is_empty() {
                        self.files.remove(&file.path);
                    }
                }
            }
        }
        Ok(())
    }

    /// Get package
    pub fn get(&self, name: &str) -> Result<Package> {
        self.packages
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Package not found: {}", name))
    }

    /// Get installed package
    pub fn get_installed(&self, name: &str) -> Result<Package> {
        self.get(name)
    }

    /// Check if package is installed
    pub fn is_installed(&self, name: &str) -> bool {
        self.packages.contains_key(name)
    }

    /// List all packages
    pub fn list(&self) -> Vec<&Package> {
        self.packages.values().collect()
    }

    /// List installed packages
    pub fn list_installed(&self) -> Result<Vec<Package>> {
        Ok(self.packages.values().cloned().collect())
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

    /// Get packages by file
    pub fn get_packages_by_file(&self, path: &PathBuf) -> Vec<String> {
        self.files.get(path).cloned().unwrap_or_default()
    }

    /// Add group
    pub fn add_group(&mut self, name: &str, packages: Vec<String>) {
        self.groups.insert(name.to_string(), packages);
    }

    /// Get group
    pub fn get_group(&self, name: &str) -> Option<&Vec<String>> {
        self.groups.get(name)
    }

    /// Remove group
    pub fn remove_group(&mut self, name: &str) -> Option<Vec<String>> {
        self.groups.remove(name)
    }

    /// List groups
    pub fn list_groups(&self) -> Vec<&String> {
        self.groups.keys().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pacman::FileEntry;

    #[test]
    fn save_then_init_roundtrips_packages() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let mut pkg = Package::new("foo", "1.0-1");
        pkg.description = "Foo package".to_string();
        pkg.depends = vec!["bar".to_string()];
        pkg.files = vec![FileEntry {
            path: PathBuf::from("/usr/bin/foo"),
            size: 100,
            mode: 0o755,
        }];
        db.add(pkg).unwrap();
        db.save().unwrap();

        let mut db2 = PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        db2.init().unwrap();
        assert!(db2.is_installed("foo"));
        let loaded = db2.get("foo").unwrap();
        assert_eq!(loaded.version, "1.0-1");
        assert_eq!(loaded.depends, vec!["bar"]);
        assert_eq!(loaded.repo, "local");
        assert_eq!(
            db2.get_packages_by_file(&PathBuf::from("/usr/bin/foo")),
            vec!["foo"]
        );
    }

    #[test]
    fn remove_deletes_localdb_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        db.add(Package::new("gone", "1.0")).unwrap();
        db.save().unwrap();
        db.remove("gone").unwrap();
        assert!(!tmp.path().join("local/gone").exists());
    }

    #[test]
    fn init_on_missing_dir_is_empty_but_installed() {
        let mut db = PackageDatabase::with_path(PathBuf::from("/nonexistent/localdb")).unwrap();
        db.init().unwrap();
        assert!(db.installed);
        assert!(db.list().is_empty());
    }
}
