//! Package implementation
//!
//! Package data structure

use crate::pacman::FileEntry;

/// Package
#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub description: String,
    pub url: String,
    pub license: String,
    pub arch: String,
    pub size: u64,
    pub installed_size: u64,
    pub depends: Vec<String>,
    pub opt_depends: Vec<String>,
    pub conflicts: Vec<String>,
    pub provides: Vec<String>,
    pub replaces: Vec<String>,
    /// Conffiles (pacman `backup` array): preserved as `.pacsave` on
    /// remove and `.pacnew` on upgrade when modified.
    pub backup: Vec<String>,
    pub files: Vec<FileEntry>,
    pub scripts: PackageScripts,
    pub repo: String,
    pub build_date: u64,
    /// Why the package was installed (`pacman -D` reason).
    pub install_reason: InstallReason,
}

/// Install reason recorded in the localdb (`%REASON%`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallReason {
    /// Explicitly requested by the user (`-Qe`).
    #[default]
    Install,
    /// Installed automatically as a dependency (`-Qd`).
    Depend,
}

impl InstallReason {
    /// Parse the numeric `%REASON%` value (0 = install, 1 = depend).
    pub fn from_db(v: &str) -> Self {
        match v.trim() {
            "1" => Self::Depend,
            _ => Self::Install,
        }
    }

    /// The numeric `%REASON%` value.
    pub fn to_db(self) -> u8 {
        match self {
            Self::Install => 0,
            Self::Depend => 1,
        }
    }
}

/// Package scripts
#[derive(Debug, Clone, Default)]
pub struct PackageScripts {
    pub pre_install: Option<String>,
    pub post_install: Option<String>,
    pub pre_remove: Option<String>,
    pub post_remove: Option<String>,
    pub pre_upgrade: Option<String>,
    pub post_upgrade: Option<String>,
}

impl Package {
    /// Create new package
    pub fn new(name: &str, version: &str) -> Self {
        Self {
            name: name.to_string(),
            version: version.to_string(),
            description: String::new(),
            url: String::new(),
            license: String::new(),
            arch: String::new(),
            size: 0,
            installed_size: 0,
            depends: Vec::new(),
            opt_depends: Vec::new(),
            conflicts: Vec::new(),
            provides: Vec::new(),
            replaces: Vec::new(),
            backup: Vec::new(),
            files: Vec::new(),
            scripts: PackageScripts::default(),
            repo: String::new(),
            build_date: 0,
            install_reason: InstallReason::Install,
        }
    }

    /// Check if package is installed
    pub fn is_installed(&self) -> bool {
        // Would check database
        false
    }

    /// Get package dependencies
    pub fn dependencies(&self) -> &[String] {
        &self.depends
    }

    /// Get package conflicts
    pub fn conflicts(&self) -> &[String] {
        &self.conflicts
    }

    /// Get package provides
    pub fn provides(&self) -> &[String] {
        &self.provides
    }
}
