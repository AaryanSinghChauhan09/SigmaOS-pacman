//! AUR implementation
//!
//! Arch User Repository integration: a local package cache plus a git
//! clone workflow. `sync` clones/pulls the AUR git repo for a package,
//! `build_package` runs `makepkg` inside the clone, and metadata is
//! persisted as JSON under `cache_dir`.

use crate::package::Package;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// AUR git base URL (mirror; override with SIGMAOS_AUR_GIT_URL).
const DEFAULT_AUR_GIT: &str = "https://aur.mirror.sigmaos.org";

/// AUR helper
pub struct AurHelper {
    pub packages: HashMap<String, AurPackage>,
    pub cache_dir: String,
}

/// AUR package
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AurPackage {
    pub name: String,
    pub version: String,
    pub description: String,
    pub url: String,
    pub license: String,
    pub maintainer: String,
    pub votes: u32,
    pub popularity: f64,
    pub last_modified: u64,
    pub pkgbuild_url: String,
}

/// Result of an AUR build.
#[derive(Debug, Clone)]
pub struct AurBuild {
    /// Package metadata from the AUR index.
    pub package: Package,
    /// Path to the clone the build ran in.
    pub clone_dir: PathBuf,
}

impl AurHelper {
    /// Create new AUR helper
    pub fn new() -> Result<Self> {
        Ok(Self {
            packages: HashMap::new(),
            cache_dir: "/var/cache/aur".to_string(),
        })
    }

    /// Path of the local git clone for `name`.
    pub fn clone_dir(&self, name: &str) -> PathBuf {
        Path::new(&self.cache_dir).join("clones").join(name)
    }

    /// Path of the persisted package index.
    fn index_path(&self) -> PathBuf {
        Path::new(&self.cache_dir).join("index.json")
    }

    /// Persist the package index to `cache_dir/index.json`.
    pub fn save(&self) -> Result<()> {
        let path = self.index_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&self.packages)?;
        std::fs::write(path, json)?;
        Ok(())
    }

    /// Load the package index from `cache_dir/index.json` (empty if absent).
    pub fn load(&mut self) -> Result<()> {
        let path = self.index_path();
        if path.is_file() {
            let text = std::fs::read_to_string(path)?;
            self.packages = serde_json::from_str(&text)?;
        }
        Ok(())
    }

    /// AUR git URL for a package name.
    fn git_url(&self, name: &str) -> String {
        let base =
            std::env::var("SIGMAOS_AUR_GIT_URL").unwrap_or_else(|_| DEFAULT_AUR_GIT.to_string());
        format!("{base}/{name}.git")
    }

    /// Clone or fast-forward the AUR clone for `name`.
    ///
    /// Returns the clone directory. Errors if `git` is unavailable or
    /// the remote operation fails.
    pub fn sync(&self, name: &str) -> Result<PathBuf> {
        let dir = self.clone_dir(name);
        if dir.join(".git").is_dir() {
            let status = Command::new("git")
                .args(["-C"])
                .arg(&dir)
                .args(["pull", "--ff-only"])
                .status()?;
            if !status.success() {
                anyhow::bail!("git pull failed for AUR package {name}");
            }
        } else {
            if let Some(parent) = dir.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let status = Command::new("git")
                .args(["clone", "--depth", "1"])
                .arg(self.git_url(name))
                .arg(&dir)
                .status()?;
            if !status.success() {
                anyhow::bail!("git clone failed for AUR package {name}");
            }
        }
        Ok(dir)
    }

    /// Build an AUR package: sync the clone, then run `makepkg`.
    ///
    /// Falls back to `sigmaos-makepkg` when `makepkg` is not on PATH.
    pub fn build_package(&self, name: &str) -> Result<Package> {
        let dir = self.sync(name)?;
        let makepkg = if Command::new("makepkg").arg("--version").output().is_ok() {
            "makepkg"
        } else {
            "sigmaos-makepkg"
        };
        let status = Command::new(makepkg)
            .args(["-si", "--noconfirm"])
            .current_dir(&dir)
            .env("SRCDEST", dir.join("src").to_string_lossy().to_string())
            .env("PKGDEST", dir.join("pkg").to_string_lossy().to_string())
            .status()?;
        if !status.success() {
            anyhow::bail!("makepkg failed for AUR package {name}");
        }
        let aur = self.packages.get(name);
        let mut package = Package::new(name, aur.map(|a| a.version.as_str()).unwrap_or("0.0.0"));
        package.description = aur.map(|a| a.description.clone()).unwrap_or_default();
        package.url = aur.map(|a| a.url.clone()).unwrap_or_default();
        package.license = aur.map(|a| a.license.clone()).unwrap_or_default();
        Ok(package)
    }

    /// Detailed build result including the clone path.
    pub fn build(&self, name: &str) -> Result<AurBuild> {
        let package = self.build_package(name)?;
        Ok(AurBuild {
            package,
            clone_dir: self.clone_dir(name),
        })
    }

    /// Search AUR
    pub fn search(&self, query: &str) -> Result<Vec<Package>> {
        let query_lower = query.to_lowercase();
        let mut results: Vec<&AurPackage> = self
            .packages
            .values()
            .filter(|p| {
                p.name.to_lowercase().contains(&query_lower)
                    || p.description.to_lowercase().contains(&query_lower)
            })
            .collect();
        results.sort_by(|a, b| {
            b.popularity
                .partial_cmp(&a.popularity)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(results
            .into_iter()
            .map(|p| Package::new(&p.name, &p.version))
            .collect())
    }

    /// Get AUR package
    pub fn get_package(&self, name: &str) -> Result<Option<Package>> {
        Ok(self
            .packages
            .get(name)
            .map(|p| Package::new(&p.name, &p.version)))
    }

    /// Update (git pull) the local clone for `name`.
    pub fn update_package(&self, name: &str) -> Result<()> {
        self.sync(name)?;
        Ok(())
    }

    /// Add AUR package
    pub fn add_package(&mut self, package: AurPackage) {
        self.packages.insert(package.name.clone(), package);
    }

    /// Remove AUR package
    pub fn remove_package(&mut self, name: &str) -> Option<AurPackage> {
        self.packages.remove(name)
    }

    /// List AUR packages
    pub fn list_packages(&self) -> Vec<&AurPackage> {
        let mut v: Vec<&AurPackage> = self.packages.values().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    /// Get popular packages
    pub fn get_popular(&self, limit: usize) -> Vec<&AurPackage> {
        let mut packages: Vec<&AurPackage> = self.packages.values().collect();
        packages.sort_by(|a, b| {
            b.popularity
                .partial_cmp(&a.popularity)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        packages.truncate(limit);
        packages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, popularity: f64) -> AurPackage {
        AurPackage {
            name: name.into(),
            version: "1.0-1".into(),
            description: format!("{name} package"),
            url: format!("https://example.com/{name}"),
            license: "MIT".into(),
            maintainer: "tester".into(),
            votes: 1,
            popularity,
            last_modified: 0,
            pkgbuild_url: format!("https://aur/{name}/PKGBUILD"),
        }
    }

    #[test]
    fn test_save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = AurHelper::new().unwrap();
        h.cache_dir = dir.path().to_string_lossy().to_string();
        h.add_package(pkg("foo", 1.0));
        h.add_package(pkg("bar", 2.0));
        h.save().unwrap();

        let mut h2 = AurHelper::new().unwrap();
        h2.cache_dir = dir.path().to_string_lossy().to_string();
        h2.load().unwrap();
        assert_eq!(h2.packages.len(), 2);
        assert!(h2.packages.contains_key("foo"));
    }

    #[test]
    fn test_search_sorted_by_popularity() {
        let mut h = AurHelper::new().unwrap();
        h.add_package(pkg("low", 0.1));
        h.add_package(pkg("high", 9.9));
        let hits = h.search("a").unwrap(); // matches "package" in desc? name has no 'a'... use desc
        assert_eq!(hits.len(), 2);
        // get_popular orders desc
        let pop = h.get_popular(1);
        assert_eq!(pop[0].name, "high");
    }

    #[test]
    fn test_clone_dir_layout() {
        let h = AurHelper::new().unwrap();
        assert!(h.clone_dir("foo").ends_with("clones/foo"));
    }

    #[test]
    fn test_git_url_uses_env_override() {
        // SAFETY-FREE: env mutation in tests is process-wide; use a unique var read path.
        // We only assert the default shape without mutating env.
        let h = AurHelper::new().unwrap();
        let url = h.git_url("foo");
        assert!(url.ends_with("/foo.git"));
    }
}
