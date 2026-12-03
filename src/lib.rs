// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS pacman — native package manager engine and CLI.
//!
//! [`pacman::Pacman`] is the full engine: pacman.conf repository loading,
//! sync-db/files-db syncing, ALPM-style dependency solving, localdb
//! persistence, install reasons, file-integrity verification, and
//! orphan detection. [`PacmanManager`] is a lightweight state-file
//! wrapper retained for compatibility.

#![forbid(unsafe_code)]

pub mod aur;
pub mod config;
pub mod database;
pub mod dependency;
pub mod group;
pub mod hook;
pub mod package;
pub mod pacman;
pub mod repository;
pub mod solver;
pub mod transaction;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PacmanError {
    #[error("Command failed: {0}")]
    CommandFailed(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Pacman not found: is this an Arch-based system?")]
    PacmanNotFound,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: Option<String>,
    pub installed: bool,
    pub installed_at: Option<DateTime<Utc>>,
}

pub struct PacmanManager {
    pub packages: HashMap<String, Package>,
    pub state_path: PathBuf,
}

impl PacmanManager {
    pub fn new(state_path: PathBuf) -> Result<Self, PacmanError> {
        let mut packages = HashMap::new();
        if state_path.exists() {
            #[derive(Deserialize)]
            struct Persist {
                packages: Vec<Package>,
            }
            let content = fs::read_to_string(&state_path)?;
            if let Ok(p) = serde_json::from_str::<Persist>(&content) {
                for pkg in p.packages {
                    packages.insert(pkg.name.clone(), pkg);
                }
            }
        }
        Ok(Self {
            packages,
            state_path,
        })
    }

    pub fn save(&self) -> Result<(), PacmanError> {
        #[derive(Serialize)]
        struct Persist<'a> {
            packages: Vec<&'a Package>,
        }
        if let Some(parent) = self.state_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let p = Persist {
            packages: self.packages.values().collect(),
        };
        fs::write(&self.state_path, serde_json::to_string_pretty(&p)?)?;
        Ok(())
    }

    pub fn check_pacman_available(&self) -> Result<(), PacmanError> {
        let result = Command::new("which").arg("pacman").output()?;
        if !result.status.success() {
            return Err(PacmanError::PacmanNotFound);
        }
        Ok(())
    }

    pub fn install(&mut self, packages: &[String]) -> Result<(), PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman")
            .arg("-S")
            .arg("--noconfirm")
            .args(packages)
            .output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman install failed".into()));
        }
        for pkg in packages {
            self.packages.insert(
                pkg.clone(),
                Package {
                    name: pkg.clone(),
                    version: None,
                    installed: true,
                    installed_at: Some(Utc::now()),
                },
            );
        }
        Ok(())
    }

    pub fn remove(&mut self, packages: &[String]) -> Result<(), PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman")
            .arg("-R")
            .arg("--noconfirm")
            .args(packages)
            .output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman remove failed".into()));
        }
        for pkg in packages {
            if let Some(p) = self.packages.get_mut(pkg) {
                p.installed = false;
                p.installed_at = None;
            }
        }
        Ok(())
    }

    pub fn update(&self) -> Result<(), PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman")
            .arg("-Syu")
            .arg("--noconfirm")
            .output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman update failed".into()));
        }
        Ok(())
    }

    pub fn sync(&self) -> Result<(), PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman").arg("-Sy").output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman sync failed".into()));
        }
        Ok(())
    }

    pub fn search(&self, query: &str) -> Result<String, PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman").arg("-Ss").arg(query).output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman search failed".into()));
        }
        Ok(String::from_utf8_lossy(&result.stdout).to_string())
    }

    pub fn info(&self, package: &str) -> Result<String, PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman").arg("-Qi").arg(package).output()?;
        if !result.status.success() {
            let result2 = Command::new("pacman").arg("-Si").arg(package).output()?;
            if !result2.status.success() {
                return Err(PacmanError::CommandFailed("Package not found".into()));
            }
            return Ok(String::from_utf8_lossy(&result2.stdout).to_string());
        }
        Ok(String::from_utf8_lossy(&result.stdout).to_string())
    }

    pub fn list(&self, query: Option<&str>) -> Result<String, PacmanError> {
        self.check_pacman_available()?;
        let result = if let Some(q) = query {
            Command::new("pacman").arg("-Qs").arg(q).output()?
        } else {
            Command::new("pacman").arg("-Q").output()?
        };
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman list failed".into()));
        }
        Ok(String::from_utf8_lossy(&result.stdout).to_string())
    }

    pub fn files(&self, package: &str) -> Result<String, PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman").arg("-Ql").arg(package).output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman -Ql failed".into()));
        }
        Ok(String::from_utf8_lossy(&result.stdout).to_string())
    }

    pub fn foreign(&self) -> Result<String, PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman").arg("-Qm").output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman -Qm failed".into()));
        }
        Ok(String::from_utf8_lossy(&result.stdout).to_string())
    }

    pub fn native(&self) -> Result<String, PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("pacman").arg("-Qn").output()?;
        if !result.status.success() {
            return Err(PacmanError::CommandFailed("pacman -Qn failed".into()));
        }
        Ok(String::from_utf8_lossy(&result.stdout).to_string())
    }

    pub fn clean(&self) -> Result<(), PacmanError> {
        self.check_pacman_available()?;
        let result = Command::new("paccache").arg("-r").output();
        if result.is_ok() && result.unwrap().status.success() {
            return Ok(());
        }
        let result2 = Command::new("pacman")
            .arg("-Sc")
            .arg("--noconfirm")
            .output()?;
        if !result2.status.success() {
            return Err(PacmanError::CommandFailed("pacman clean failed".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_manager_creation() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("pacman.json");
        let mgr = PacmanManager::new(path).unwrap();
        assert_eq!(mgr.packages.len(), 0);
    }

    #[test]
    fn test_persistence() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("pacman.json");
        let mut mgr = PacmanManager::new(path.clone()).unwrap();
        mgr.packages.insert(
            "test".to_string(),
            Package {
                name: "test".to_string(),
                version: None,
                installed: true,
                installed_at: Some(Utc::now()),
            },
        );
        mgr.save().unwrap();
        let loaded = PacmanManager::new(path).unwrap();
        assert_eq!(loaded.packages.len(), 1);
    }

    #[test]
    fn test_package_structure() {
        let pkg = Package {
            name: "test-package".to_string(),
            version: Some("1.0.0".to_string()),
            installed: true,
            installed_at: Some(Utc::now()),
        };
        assert_eq!(pkg.name, "test-package");
        assert_eq!(pkg.version, Some("1.0.0".to_string()));
        assert!(pkg.installed);
        assert!(pkg.installed_at.is_some());
    }

    #[test]
    fn test_package_not_installed() {
        let pkg = Package {
            name: "test-package".to_string(),
            version: None,
            installed: false,
            installed_at: None,
        };
        assert!(!pkg.installed);
        assert!(pkg.installed_at.is_none());
    }

    #[test]
    fn test_error_display() {
        let err = PacmanError::PacmanNotFound;
        assert!(err.to_string().contains("Pacman not found"));
    }

    #[test]
    fn test_save_creates_directories() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("nested/dir/pacman.json");
        let mgr = PacmanManager::new(path.clone()).unwrap();
        mgr.save().unwrap();
        assert!(path.exists());
    }

    #[test]
    fn test_load_nonexistent_file() {
        let temp_dir = tempdir().unwrap();
        let path = temp_dir.path().join("nonexistent.json");
        let mgr = PacmanManager::new(path).unwrap();
        assert_eq!(mgr.packages.len(), 0);
    }
}
