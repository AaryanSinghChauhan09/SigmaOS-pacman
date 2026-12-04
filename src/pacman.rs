//! Pacman implementation
//!
//! Main package manager

use crate::aur::AurHelper;
use crate::config::PacmanConfig;
use crate::database::PackageDatabase;
use crate::group::PackageGroup;
use crate::hook::Hook;
use crate::package::Package;
use crate::repository::Repository;
use crate::transaction::Transaction;
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Pacman package manager
pub struct Pacman {
    pub database: PackageDatabase,
    pub repositories: HashMap<String, Repository>,
    pub config: PacmanConfig,
    pub hooks: Vec<Hook>,
    pub aur: AurHelper,
    pub groups: HashMap<String, PackageGroup>,
    pub initialized: bool,
    /// Installation root for payload extraction (`SIGMAOS_ROOT`,
    /// default `/`). Mirrors pacman's `--root`.
    pub root: PathBuf,
    /// When true, transactions record metadata without downloading
    /// or extracting package payloads (`pacman -w` download-only is
    /// the inverse; this is a dry-install mode for testing).
    pub download_only: bool,
}

impl Pacman {
    /// Create new pacman
    pub fn new() -> Result<Self> {
        Ok(Self {
            database: PackageDatabase::new()?,
            repositories: HashMap::new(),
            config: PacmanConfig::default(),
            hooks: Vec::new(),
            aur: AurHelper::new()?,
            groups: HashMap::new(),
            initialized: false,
            root: std::env::var_os("SIGMAOS_ROOT")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
            download_only: false,
        })
    }

    /// Initialize pacman
    pub fn init(&mut self) -> Result<()> {
        // Load configuration
        self.config.load_default()?;

        // Initialize database
        self.database.init()?;

        self.initialized = true;
        Ok(())
    }

    /// Add repository
    pub fn add_repo(&mut self, name: &str, url: &str) -> Result<()> {
        let repo = Repository::new(name, url)?;
        self.repositories.insert(name.to_string(), repo);
        Ok(())
    }

    /// Remove repository
    pub fn remove_repo(&mut self, name: &str) -> Result<()> {
        self.repositories.remove(name);
        Ok(())
    }

    /// Sync repositories
    pub fn sync(&mut self) -> Result<()> {
        let sig_level = self.config.get_or_default("SigLevel", "Optional");
        for repo in self.repositories.values_mut() {
            repo.sig_level = sig_level.clone();
            repo.sync()?;
        }
        // Merge per-repo group definitions for -Sg/-Qg/IgnoreGroup.
        self.groups.clear();
        for repo in self.repositories.values() {
            for (name, group) in &repo.groups {
                self.groups.insert(name.clone(), group.clone());
            }
        }
        Ok(())
    }

    /// Install package
    pub fn install(&mut self, package_name: &str) -> Result<()> {
        // Find package in repositories
        let package = self.find_package(package_name)?;

        // Create transaction
        let transaction = Transaction::new_install(package.clone())?;

        // Execute transaction-level hooks
        self.execute_hooks("pre-install", package_name)?;

        // Execute transaction
        self.execute_transaction(transaction)?;

        // Execute hooks
        self.execute_hooks("post-install", package_name)?;

        Ok(())
    }

    /// Install package with dependencies
    pub fn install_with_deps(&mut self, package_name: &str) -> Result<()> {
        // Find package and dependencies
        let package = self.find_package(package_name)?;
        let deps = self.resolve_dependencies(&package)?;

        // Create transaction
        let mut transaction = Transaction::new_install(package)?;
        for dep in &deps {
            transaction.add_operation(crate::transaction::Operation::Install {
                package: dep.name.clone(),
                repo: dep.repo.clone(),
            });
        }

        // Execute transaction
        self.execute_transaction(transaction)?;

        // Dependencies pulled in automatically are marked as such
        // (`pacman -D --asdeps` semantics).
        for dep in &deps {
            let _ = self.set_install_reason(&dep.name, crate::package::InstallReason::Depend);
        }

        Ok(())
    }

    /// Whether the repo version of `name` is newer than what is
    /// installed (`pacman -S --needed` check). Returns `true` when the
    /// package is not installed or the repo version compares greater.
    pub fn needs_upgrade(&self, name: &str) -> Result<bool> {
        let repo_pkg = self.find_package(name)?;
        match self.database.get(name) {
            Ok(installed) => Ok(crate::solver::vercmp(&repo_pkg.version, &installed.version)
                == std::cmp::Ordering::Greater),
            Err(_) => Ok(true),
        }
    }

    /// Install package with dependencies, skipping it when the installed
    /// version already satisfies the repo version (`--needed`).
    ///
    /// Returns `true` when an install transaction ran, `false` when the
    /// package was skipped as up-to-date.
    pub fn install_with_deps_needed(&mut self, package_name: &str) -> Result<bool> {
        if !self.needs_upgrade(package_name)? {
            return Ok(false);
        }
        self.install_with_deps(package_name)?;
        Ok(true)
    }

    /// Install package from AUR
    pub fn install_aur(&mut self, package_name: &str) -> Result<()> {
        // Build package from AUR
        let package = self.aur.build_package(package_name)?;

        // Install package
        self.install_package(&package, None)?;

        Ok(())
    }

    /// Install a package from a local `.pkg.tar.*` archive (`pacman -U`).
    ///
    /// Loads metadata via [`crate::pkgfile`], pulls any unsatisfied
    /// dependencies from registered repositories, replaces an existing
    /// installation of the same package, then records it in the localdb.
    pub fn install_local(&mut self, archive: &std::path::Path) -> Result<Package> {
        let pkg = crate::pkgfile::load_package_archive(archive)?;

        // Pull in missing dependencies from repositories first.
        let installed = self.database.list_installed()?;
        let repo_pkgs: Vec<Package> = self
            .repositories
            .values()
            .flat_map(|r| r.list_packages().into_iter().cloned())
            .collect();
        for dep_str in &pkg.depends {
            let spec = crate::solver::parse_spec(dep_str);
            let inst_hit = crate::solver::resolve_name(
                &spec,
                &installed,
                |p| p.name.as_str(),
                |p| p.provides.as_slice(),
                |p| p.version.as_str(),
            );
            if inst_hit.is_some() {
                continue;
            }
            // Find a repo package that satisfies the spec and install it.
            let repo_hit = crate::solver::resolve_name(
                &spec,
                &repo_pkgs,
                |p| p.name.as_str(),
                |p| p.provides.as_slice(),
                |p| p.version.as_str(),
            )
            .map(|p| p.name.clone());
            match repo_hit {
                Some(name) => {
                    self.install_with_deps(&name)?;
                }
                None => anyhow::bail!(
                    "cannot satisfy dependency '{}' required by {}",
                    dep_str,
                    pkg.name
                ),
            }
        }

        // Upgrade path: drop the previous installation's payload (keeping
        // conffiles for .pacnew handling) and its db entry, then install
        // with upgrade hooks — same as pacman -U over an installed pkg.
        let upgrading = self.database.is_installed(&pkg.name);
        if upgrading {
            if let Ok(old) = self.database.get_installed(&pkg.name) {
                self.remove_payload_inner(&old, true)?;
            }
            self.database.remove(&pkg.name)?;
        }
        self.install_package_phase(&pkg, Some(archive), upgrading)?;
        self.database.save()?;
        self.execute_hooks(
            if upgrading {
                "post-upgrade"
            } else {
                "post-install"
            },
            &pkg.name,
        )?;
        Ok(pkg)
    }

    /// Install package group
    pub fn install_group(&mut self, group_name: &str) -> Result<()> {
        let package_names: Vec<String> = match self.groups.get(group_name) {
            Some(group) => group.packages.clone(),
            None => return Err(anyhow::anyhow!("Group not found: {}", group_name)),
        };
        for package_name in &package_names {
            self.install_with_deps(package_name)?;
        }
        Ok(())
    }

    /// Remove package
    pub fn remove(&mut self, package_name: &str) -> Result<()> {
        // Find installed package
        let package = self.database.get_installed(package_name)?;

        // Create transaction
        let transaction = Transaction::new_remove(package)?;

        // Execute transaction-level hooks
        self.execute_hooks("pre-remove", package_name)?;

        // Execute transaction
        self.execute_transaction(transaction)?;

        // Execute hooks
        self.execute_hooks("post-remove", package_name)?;

        Ok(())
    }

    /// Remove package with its now-unneeded dependencies (`pacman -Rs`).
    ///
    /// Removes the target, then repeatedly drops dependency-closure
    /// members that are orphaned (installed as deps and no longer
    /// required by any explicit package). Packages marked as explicit
    /// installs are never removed.
    pub fn remove_with_deps(&mut self, package_name: &str) -> Result<()> {
        let package = self.database.get_installed(package_name)?;

        // Dependency closure of the target among installed packages.
        let installed = self.database.list_installed()?;
        let mut closure: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut stack: Vec<String> = package.depends.clone();
        while let Some(spec_str) = stack.pop() {
            let spec = crate::solver::parse_spec(&spec_str);
            if let Some(dep) = crate::solver::resolve_name(
                &spec,
                &installed,
                |p| p.name.as_str(),
                |p| p.provides.as_slice(),
                |p| p.version.as_str(),
            ) {
                if closure.insert(dep.name.clone()) {
                    stack.extend(dep.depends.iter().cloned());
                }
            }
        }

        self.remove(package_name)?;

        // Drop closure members that became orphaned; repeat because each
        // removal can orphan further members of the closure.
        loop {
            let orphans = self.orphaned_packages()?;
            let doomed: Vec<String> = orphans
                .into_iter()
                .filter(|p| closure.contains(&p.name))
                .map(|p| p.name)
                .collect();
            if doomed.is_empty() {
                break;
            }
            for name in doomed {
                self.remove(&name)?;
            }
        }
        Ok(())
    }

    /// Remove package group
    pub fn remove_group(&mut self, group_name: &str) -> Result<()> {
        let package_names: Vec<String> = match self.groups.get(group_name) {
            Some(group) => group.packages.clone(),
            None => return Err(anyhow::anyhow!("Group not found: {}", group_name)),
        };
        for package_name in &package_names {
            self.remove_with_deps(package_name)?;
        }
        Ok(())
    }

    /// Update all packages
    pub fn update(&mut self) -> Result<()> {
        // Sync repositories first
        self.sync()?;

        // Check for updates
        let updates = self.check_updates()?;

        // Upgrade packages
        for update in updates {
            self.upgrade_package(&update.package, &update.from_version, &update.to_version)?;
        }

        Ok(())
    }

    /// Update specific package
    pub fn update_package(&mut self, package_name: &str) -> Result<()> {
        // Sync repositories
        self.sync()?;

        // Check for update
        let update = self.check_package_update(package_name)?;

        if let Some(update) = update {
            self.upgrade_package(&update.package, &update.from_version, &update.to_version)?;
        }

        Ok(())
    }

    /// Update package from AUR
    pub fn update_aur(&mut self, package_name: &str) -> Result<()> {
        // Update AUR package
        self.aur.update_package(package_name)?;

        // Reinstall package
        self.install_aur(package_name)?;

        Ok(())
    }

    /// Upgrade all packages
    pub fn upgrade(&mut self) -> Result<()> {
        self.update()?;
        Ok(())
    }

    /// Search packages
    pub fn search(&self, query: &str) -> Result<Vec<Package>> {
        let mut results = Vec::new();

        // Search in repositories
        for repo in self.repositories.values() {
            let matches = repo.search(query)?;
            results.extend(matches);
        }

        // Search in installed packages
        let installed_matches = self.database.search(query)?;
        results.extend(installed_matches);

        // Search in AUR
        let aur_matches = self.aur.search(query)?;
        results.extend(aur_matches);

        Ok(results)
    }

    /// Search in repositories
    pub fn search_repo(&self, query: &str) -> Result<Vec<Package>> {
        let mut results = Vec::new();

        for repo in self.repositories.values() {
            let matches = repo.search(query)?;
            results.extend(matches);
        }

        Ok(results)
    }

    /// Search in AUR
    pub fn search_aur(&self, query: &str) -> Result<Vec<Package>> {
        self.aur.search(query)
    }

    /// Get package info
    ///
    /// Checks the localdb first (`pacman -Qi`), then falls back to
    /// repositories and AUR (`pacman -Si`).
    pub fn info(&self, package_name: &str) -> Result<Package> {
        if let Ok(p) = self.database.get(package_name) {
            return Ok(p);
        }
        self.find_package(package_name)
    }

    /// List installed packages
    pub fn list_installed(&self) -> Result<Vec<Package>> {
        self.database.list_installed()
    }

    /// List package files
    pub fn list_files(&self, package_name: &str) -> Result<Vec<FileEntry>> {
        let package = self.database.get(package_name)?;
        Ok(package.files.clone())
    }

    /// Set configuration option
    pub fn set_config(&mut self, key: &str, value: &str) -> Result<()> {
        self.config.set(key, value)?;
        Ok(())
    }

    /// Check whether a package's dependencies are satisfiable
    /// (`pacman -T` equivalent) — does not install anything.
    ///
    /// Returns the list of unsatisfied dependency specs; an empty vec
    /// means every dependency resolves against installed packages or
    /// registered repositories (including `provides` entries).
    pub fn check_deps(&self, package_name: &str) -> Result<Vec<String>> {
        // Look up in repos first, then the localdb.
        let package = match self.find_package(package_name) {
            Ok(p) => p,
            Err(_) => self.database.get(package_name)?,
        };

        // Candidates: everything installed plus everything in repos.
        let installed = self.database.list_installed()?;
        let repo_pkgs: Vec<Package> = self
            .repositories
            .values()
            .flat_map(|r| r.list_packages().into_iter().cloned())
            .collect();
        let all: Vec<&Package> = installed.iter().chain(repo_pkgs.iter()).collect();

        let mut missing = Vec::new();
        for dep_str in &package.depends {
            let spec = crate::solver::parse_spec(dep_str);
            let found = crate::solver::resolve_name(
                &spec,
                &all,
                |p| p.name.as_str(),
                |p| p.provides.as_slice(),
                |p| p.version.as_str(),
            );
            if found.is_none() {
                missing.push(dep_str.clone());
            }
        }
        Ok(missing)
    }

    /// Check arbitrary dependency specs for satisfiability
    /// (`pacman -T dep...` semantics) — does not install anything.
    ///
    /// Returns the subset of `specs` that cannot be resolved against
    /// installed packages or registered repositories.
    pub fn check_specs(&self, specs: &[String]) -> Result<Vec<String>> {
        let installed = self.database.list_installed()?;
        let repo_pkgs: Vec<Package> = self
            .repositories
            .values()
            .flat_map(|r| r.list_packages().into_iter().cloned())
            .collect();
        let all: Vec<&Package> = installed.iter().chain(repo_pkgs.iter()).collect();

        let mut missing = Vec::new();
        for dep_str in specs {
            let spec = crate::solver::parse_spec(dep_str);
            let found = crate::solver::resolve_name(
                &spec,
                &all,
                |p| p.name.as_str(),
                |p| p.provides.as_slice(),
                |p| p.version.as_str(),
            );
            if found.is_none() {
                missing.push(dep_str.clone());
            }
        }
        Ok(missing)
    }

    /// Packages that depend on `package_name` (`pacman -Qi` "Required By").
    ///
    /// Scans the localdb for installed packages whose `depends` entries
    /// name the package directly or name one of its `provides` entries.
    pub fn required_by(&self, package_name: &str) -> Result<Vec<String>> {
        let target = self.database.get(package_name)?;
        let mut names: Vec<String> = self
            .database
            .list_installed()?
            .iter()
            .filter(|p| {
                p.name != package_name
                    && p.depends.iter().any(|dep| {
                        let spec = crate::solver::parse_spec(dep);
                        spec.name == target.name
                            || target.provides.iter().any(|pr| pr == &spec.name)
                    })
            })
            .map(|p| p.name.clone())
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    /// Set a package's install reason (`pacman -D --asexplicit/--asdeps`).
    pub fn set_install_reason(
        &mut self,
        package_name: &str,
        reason: crate::package::InstallReason,
    ) -> Result<()> {
        let pkg = self
            .database
            .packages
            .get_mut(package_name)
            .ok_or_else(|| anyhow::anyhow!("package not installed: {}", package_name))?;
        pkg.install_reason = reason;
        self.database.save()?;
        Ok(())
    }

    /// List explicitly-installed packages (`pacman -Qe`).
    pub fn list_explicit(&self) -> Result<Vec<Package>> {
        Ok(self
            .database
            .list_installed()?
            .into_iter()
            .filter(|p| p.install_reason == crate::package::InstallReason::Install)
            .collect())
    }

    /// List packages installed as dependencies (`pacman -Qd`).
    pub fn list_deps(&self) -> Result<Vec<Package>> {
        Ok(self
            .database
            .list_installed()?
            .into_iter()
            .filter(|p| p.install_reason == crate::package::InstallReason::Depend)
            .collect())
    }

    /// Find orphaned dependencies (`pacman -Qtdq` equivalent).
    ///
    /// An orphan is an installed package whose install reason is
    /// `Depend` and which is not reachable — directly or transitively —
    /// from any explicitly-installed package's dependency graph.
    pub fn orphaned_packages(&self) -> Result<Vec<Package>> {
        let installed = self.database.list_installed()?;

        // Resolve a dep spec to an installed package (name or provides).
        let resolve = |spec_str: &str| -> Option<Package> {
            let spec = crate::solver::parse_spec(spec_str);
            crate::solver::resolve_name(
                &spec,
                &installed,
                |p| p.name.as_str(),
                |p| p.provides.as_slice(),
                |p| p.version.as_str(),
            )
            .cloned()
        };

        // BFS from explicit packages through depends edges.
        let mut needed: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut queue: Vec<String> = installed
            .iter()
            .filter(|p| p.install_reason == crate::package::InstallReason::Install)
            .map(|p| p.name.clone())
            .collect();
        while let Some(name) = queue.pop() {
            if !needed.insert(name.clone()) {
                continue;
            }
            if let Some(pkg) = installed.iter().find(|p| p.name == name) {
                for dep in &pkg.depends {
                    if let Some(d) = resolve(dep) {
                        if !needed.contains(&d.name) {
                            queue.push(d.name.clone());
                        }
                    }
                }
            }
        }

        Ok(installed
            .into_iter()
            .filter(|p| {
                p.install_reason == crate::package::InstallReason::Depend
                    && !needed.contains(&p.name)
            })
            .collect())
    }

    /// Verify installed files of a package (`pacman -Qk` equivalent).
    ///
    /// Checks that every file recorded in the localdb exists on disk.
    /// When the recorded `FileEntry.size` is non-zero, the on-disk size
    /// is compared too. Returns all issues found; an empty vec means
    /// the package's files are intact.
    pub fn verify_package_files(&self, package_name: &str) -> Result<Vec<FileIssue>> {
        let package = self.database.get(package_name)?;
        let mut issues = Vec::new();
        for f in &package.files {
            match std::fs::metadata(&f.path) {
                Err(_) => issues.push(FileIssue::Missing(f.path.clone())),
                Ok(meta) => {
                    if f.size > 0 && meta.len() != f.size {
                        issues.push(FileIssue::SizeMismatch {
                            path: f.path.clone(),
                            expected: f.size,
                            actual: meta.len(),
                        });
                    }
                }
            }
        }
        Ok(issues)
    }

    /// Verify files of every installed package (`pacman -Qkk` style
    /// sweep). Returns a map of package name → issues; only packages
    /// with at least one issue are included.
    pub fn verify_all_files(&self) -> Result<std::collections::HashMap<String, Vec<FileIssue>>> {
        let mut out = std::collections::HashMap::new();
        for pkg in self.database.list_installed()? {
            let issues = self.verify_package_files(&pkg.name)?;
            if !issues.is_empty() {
                out.insert(pkg.name, issues);
            }
        }
        Ok(out)
    }

    /// Extract the package name from a `*.pkg.tar.*` cache filename.
    ///
    /// Filenames are `<name>-<pkgver>-<pkgrel>-<arch>.pkg.tar.*`; the
    /// name may itself contain dashes, so we strip the last three
    /// dash-separated fields plus the archive suffix.
    fn cache_pkg_name(file_name: &str) -> Option<String> {
        let stem = file_name
            .strip_suffix(".pkg.tar.zst")
            .or_else(|| file_name.strip_suffix(".pkg.tar.xz"))
            .or_else(|| file_name.strip_suffix(".pkg.tar.gz"))
            .or_else(|| file_name.strip_suffix(".pkg.tar"))?;
        let mut parts = stem.rsplitn(4, '-');
        let _arch = parts.next()?;
        let _rel = parts.next()?;
        let _ver = parts.next()?;
        parts.next().map(str::to_string)
    }

    /// Remove cached package archives (`pacman -Sc` / `pacman -Scc`).
    ///
    /// `all=false` removes only archives whose package is not currently
    /// installed; `all=true` removes every archive. Returns the number
    /// of files removed. Cache dir: `$SIGMAOS_PACMAN_CACHE` or
    /// `/var/cache/pacman/pkg`.
    pub fn clean_cache(&self, all: bool) -> Result<usize> {
        let dir = std::env::var_os("SIGMAOS_PACMAN_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/var/cache/pacman/pkg"));
        self.clean_cache_dir(&dir, all)
    }

    /// [`Pacman::clean_cache`] against an explicit directory.
    pub fn clean_cache_dir(&self, dir: &Path, all: bool) -> Result<usize> {
        if !dir.is_dir() {
            return Ok(0);
        }
        let installed: std::collections::HashSet<String> = self
            .database
            .list_installed()?
            .into_iter()
            .map(|p| p.name)
            .collect();
        let mut removed = 0usize;
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() || !crate::pkgfile::is_package_archive(&path) {
                continue;
            }
            if !all {
                let name = entry.file_name().to_string_lossy().to_string();
                if let Some(pkg) = Self::cache_pkg_name(&name) {
                    if installed.contains(&pkg) {
                        continue;
                    }
                }
            }
            std::fs::remove_file(&path)?;
            removed += 1;
        }
        Ok(removed)
    }

    /// Get configuration option
    pub fn get_config(&self, key: &str) -> Result<String> {
        self.config.get(key)
    }

    /// Load configuration file
    pub fn load_config(&mut self, path: &str) -> Result<()> {
        self.config.load(path)?;
        Ok(())
    }

    /// Save configuration
    pub fn save_config(&self, path: &str) -> Result<()> {
        self.config.save(path)
    }

    /// Add hook
    pub fn add_hook(&mut self, event: &str, package: &str, command: &str) -> Result<()> {
        let hook = Hook::new(event, package, command)?;
        self.hooks.push(hook);
        Ok(())
    }

    /// Remove hook
    pub fn remove_hook(&mut self, event: &str, package: &str) -> Result<()> {
        self.hooks
            .retain(|h| !(h.event == event && h.package == package));
        Ok(())
    }

    /// Load `*.hook` files from a pacman hooks directory
    /// (`/etc/pacman.d/hooks` upstream layout).
    pub fn load_hooks(&mut self, dir: &std::path::Path) -> Result<usize> {
        let hooks = crate::hook::load_hook_dir(dir)?;
        let n = hooks.len();
        self.hooks.extend(hooks);
        Ok(n)
    }

    /// Execute hooks
    pub fn execute_hooks(&self, event: &str, package: &str) -> Result<()> {
        for hook in &self.hooks {
            if hook.matches(event, package) {
                hook.execute()?;
            }
        }
        Ok(())
    }

    /// Sync files databases for all repositories (`pacman -Fy`).
    ///
    /// Requires repositories to be synced first so file lists can be
    /// attached to the loaded packages.
    pub fn sync_files(&mut self) -> Result<()> {
        let sig_level = self.config.get_or_default("SigLevel", "Optional");
        for repo in self.repositories.values_mut() {
            repo.sig_level = sig_level.clone();
            repo.sync_files()?;
        }
        Ok(())
    }

    /// Find packages owning a file path (`pacman -F` query).
    ///
    /// Searches synced repository packages first, then installed
    /// packages. Returns `(repo, package)` pairs; repo is `"local"` for
    /// installed packages.
    pub fn find_file_owners(&self, path: &str) -> Result<Vec<(String, String)>> {
        // pacman dbs store paths without a leading slash; accept both.
        let needle = PathBuf::from(path.trim_start_matches('/'));
        let mut out = Vec::new();
        for repo in self.repositories.values() {
            for pkg in repo.packages.values() {
                if pkg.files.iter().any(|f| f.path == needle) {
                    out.push((repo.name.clone(), pkg.name.clone()));
                }
            }
        }
        for pkg in self.database.list_installed()? {
            if pkg.files.iter().any(|f| f.path == needle) {
                out.push(("local".to_string(), pkg.name.clone()));
            }
        }
        Ok(out)
    }

    /// Load repositories from a pacman.conf-style file.
    ///
    /// Each `[section]` containing a `Server = url` line registers a
    /// repository named after the section. `Include` directives and
    /// non-server settings are ignored. Returns the number of repos
    /// registered.
    pub fn load_repos(&mut self, path: &str) -> Result<usize> {
        let text = std::fs::read_to_string(path)?;
        let mut section = String::new();
        let mut count = 0;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            if section.is_empty() {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim();
                // [options] upgrade-policy lists feed config.settings so
                // check_updates can honor IgnorePkg/HoldPkg/IgnoreGroup.
                if section == "options" {
                    let canon = match key.to_ascii_lowercase().as_str() {
                        "ignorepkg" => Some("IgnorePkg"),
                        "holdpkg" => Some("HoldPkg"),
                        "ignoregroup" => Some("IgnoreGroup"),
                        "siglevel" => Some("SigLevel"),
                        _ => None,
                    };
                    if let Some(c) = canon {
                        let _ = self.config.set(c, v.trim());
                    }
                    continue;
                }
                if k.trim().eq_ignore_ascii_case("server") {
                    let url = v.trim();
                    // file:// URLs address local db dirs — strip the scheme
                    // so Repository::sync sees a plain filesystem path.
                    let url = url
                        .strip_prefix("file://localhost")
                        .or_else(|| url.strip_prefix("file://"))
                        .unwrap_or(url);
                    if url.is_empty() {
                        continue;
                    }
                    if !self.repositories.contains_key(&section) {
                        self.add_repo(&section, url)?;
                        count += 1;
                    } else if let Some(repo) = self.repositories.get_mut(&section) {
                        // Additional Server lines are mirrors (pacman
                        // tries them in order on sync failure).
                        repo.add_mirror(url);
                    }
                }
            }
        }
        Ok(count)
    }

    /// Find package in repositories
    pub fn find_package(&self, package_name: &str) -> Result<Package> {
        // Search in repositories
        for repo in self.repositories.values() {
            if let Some(package) = repo.get_package(package_name) {
                return Ok(package.clone());
            }
        }

        // Search in AUR
        if let Some(package) = self.aur.get_package(package_name)? {
            return Ok(package.clone());
        }

        Err(anyhow::anyhow!("Package not found: {}", package_name))
    }

    /// Resolve dependencies using the ALPM-style solver: version
    /// constraints are checked via `vercmp`, and unsatisfied specs fall
    /// back to `provides` entries before giving up.
    fn resolve_dependencies(&self, package: &Package) -> Result<Vec<Package>> {
        let mut deps = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for dep_str in &package.depends {
            let spec = crate::solver::parse_spec(dep_str);
            let mut resolved: Option<Package> = None;

            // 1. Direct name match + version constraint.
            if let Ok(dep) = self.find_package(&spec.name) {
                if crate::solver::satisfies(&spec, &dep.version) {
                    resolved = Some(dep);
                }
            }

            // 2. Provides fallback: dep name may be a virtual provide.
            if resolved.is_none() {
                for inst in self.database.list_installed().unwrap_or_default() {
                    for prov in &inst.provides {
                        let ps = crate::solver::parse_spec(prov);
                        if ps.name == spec.name
                            && crate::solver::satisfies(
                                &spec,
                                ps.version.as_deref().unwrap_or(&inst.version),
                            )
                        {
                            resolved = Some(inst.clone());
                            break;
                        }
                    }
                    if resolved.is_some() {
                        break;
                    }
                }
            }

            if let Some(dep) = resolved {
                if seen.insert(dep.name.clone()) {
                    deps.push(dep);
                }
            }
        }

        Ok(deps)
    }

    /// Glob match: trailing `*` is a prefix match, otherwise exact.
    fn glob_match(pat: &str, s: &str) -> bool {
        match pat.strip_suffix('*') {
            Some(prefix) => s.starts_with(prefix),
            None => s == pat,
        }
    }

    /// Whether `name` is blocked from automatic upgrades by pacman.conf
    /// `IgnorePkg`, `HoldPkg`, or `IgnoreGroup` (glob `*` supported).
    pub fn upgrade_blocked(&self, name: &str) -> bool {
        let pkg_list = |key: &str| -> bool {
            let Ok(list) = self.config.get(key) else {
                return false;
            };
            list.split(|c: char| c.is_whitespace() || c == ',')
                .filter(|t| !t.is_empty())
                .any(|pat| Self::glob_match(pat, name))
        };
        if pkg_list("IgnorePkg") || pkg_list("HoldPkg") {
            return true;
        }
        // IgnoreGroup matches group names; block members of ignored groups.
        if let Ok(list) = self.config.get("IgnoreGroup") {
            for pat in list
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|t| !t.is_empty())
            {
                for (gname, group) in &self.groups {
                    if Self::glob_match(pat, gname) && group.packages.iter().any(|p| p == name) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Check for updates
    ///
    /// Compares installed packages against synced repositories without
    /// modifying anything (`checkupdates` equivalent). Packages blocked
    /// by `IgnorePkg`/`HoldPkg`/`IgnoreGroup` are skipped.
    pub fn check_updates(&self) -> Result<Vec<PackageUpdate>> {
        let mut updates = Vec::new();

        for installed in self.database.list_installed()? {
            if self.upgrade_blocked(&installed.name) {
                continue;
            }
            if let Ok(Some(update)) = self.check_package_update(&installed.name) {
                updates.push(update);
            }
        }

        Ok(updates)
    }

    /// Check package update
    fn check_package_update(&self, package_name: &str) -> Result<Option<PackageUpdate>> {
        // Find installed package
        let installed = self.database.get_installed(package_name)?;

        // Find latest version in repositories
        if let Ok(latest) = self.find_package(package_name) {
            if latest.version != installed.version {
                return Ok(Some(PackageUpdate {
                    package: package_name.to_string(),
                    from_version: installed.version,
                    to_version: latest.version,
                }));
            }
        }

        Ok(None)
    }

    /// Execute transaction
    fn execute_transaction(&mut self, transaction: Transaction) -> Result<()> {
        // pacman runs PreTransaction/PostTransaction hooks around the
        // whole operation, in addition to per-package script hooks.
        self.execute_hooks("pre-transaction", "*")?;
        for operation in transaction.operations {
            match operation {
                crate::transaction::Operation::Install { package, repo: _ } => {
                    if let Ok(pkg) = self.find_package(&package) {
                        self.install_package(&pkg, None)?;
                    }
                }
                crate::transaction::Operation::Remove { package } => {
                    if let Ok(pkg) = self.database.get_installed(&package) {
                        self.run_pkg_script(&pkg.scripts, "pre_remove", &pkg)?;
                        self.remove_payload(&pkg)?;
                        self.run_pkg_script(&pkg.scripts, "post_remove", &pkg)?;
                    }
                    self.database.remove(&package)?;
                }
                crate::transaction::Operation::Upgrade { package, from, to } => {
                    self.upgrade_package(&package, &from, &to)?;
                }
            }
        }

        self.database.save()?;
        self.execute_hooks("post-transaction", "*")?;
        Ok(())
    }

    /// Install package
    ///
    /// `archive` is the local `.pkg.tar.*` path for `-U` installs;
    /// `None` means a repo/AUR package whose archive is downloaded
    /// from the owning repository's servers.
    fn install_package(&mut self, package: &Package, archive: Option<&Path>) -> Result<()> {
        self.install_package_phase(package, archive, false)
    }

    /// Install/upgrade a package, running `.INSTALL` script hooks.
    ///
    /// `upgrade` selects pre/post_upgrade hooks instead of
    /// pre/post_install (pacman runs upgrade hooks when replacing an
    /// existing installation).
    fn install_package_phase(
        &mut self,
        package: &Package,
        archive: Option<&Path>,
        upgrade: bool,
    ) -> Result<()> {
        let mut pkg = package.clone();
        if self.download_only {
            self.database.add(pkg)?;
            return Ok(());
        }
        let archive_path = match archive {
            Some(p) => Some(p.to_path_buf()),
            None => self.download_package(&pkg),
        };
        // On upgrade, snapshot existing conffiles so modified ones can be
        // preserved as `.pacnew` after the new payload is extracted.
        let old_conffiles = if upgrade {
            self.snapshot_conffiles(&pkg)?
        } else {
            std::collections::HashMap::new()
        };
        if let Some(ap) = archive_path {
            let (entries, scripts) = crate::pkgfile::extract_package(&ap, &self.root)?;
            pkg.files = entries;
            if pkg.installed_size == 0 {
                pkg.installed_size = pkg.files.iter().map(|f| f.size).sum();
            }
            self.preserve_pacnew(&pkg, &old_conffiles)?;
            // `.INSTALL` hooks run with the payload already staged
            // (extract_package writes files first); pre_* hooks still
            // execute before the localdb commit, matching pacman's
            // failure semantics closely enough for script hooks that
            // prepare the system (users, dirs) rather than inspect
            // freshly-copied files.
            let (pre, post) = if upgrade {
                ("pre_upgrade", "post_upgrade")
            } else {
                ("pre_install", "post_install")
            };
            self.run_pkg_script(&scripts, pre, &pkg)?;
            self.run_pkg_script(&scripts, post, &pkg)?;
        }
        self.database.add(pkg)?;
        Ok(())
    }

    /// Execute a `.INSTALL` script hook (`pre_install`, `post_remove`,
    /// …) extracted from a package archive. The function body runs in
    /// a bash subprocess with pacman's `PKG*` environment variables
    /// and `self.root` as working directory.
    fn run_pkg_script(
        &self,
        scripts: &crate::package::PackageScripts,
        phase: &str,
        pkg: &Package,
    ) -> Result<()> {
        let (func, body) = match phase {
            "pre_install" => ("pre_install", &scripts.pre_install),
            "post_install" => ("post_install", &scripts.post_install),
            "pre_remove" => ("pre_remove", &scripts.pre_remove),
            "post_remove" => ("post_remove", &scripts.post_remove),
            "pre_upgrade" => ("pre_upgrade", &scripts.pre_upgrade),
            "post_upgrade" => ("post_upgrade", &scripts.post_upgrade),
            _ => return Ok(()),
        };
        let Some(body) = body else { return Ok(()) };
        let tmp = std::env::temp_dir().join(format!(
            "sigmaos-install-{}-{}-{}.sh",
            pkg.name,
            std::process::id(),
            phase
        ));
        std::fs::write(
            &tmp,
            format!(
                "{}() {{
{}
}}
",
                func, body
            ),
        )?;
        let status = Command::new("bash")
            .arg("-c")
            .arg(format!("source \"$1\" && {func}"))
            .arg("sigmaos-pacman")
            .arg(&tmp)
            .current_dir(&self.root)
            .env("PKGNAME", &pkg.name)
            .env(
                "PKGVER",
                pkg.version.split('-').next().unwrap_or(&pkg.version),
            )
            .env("PKGREL", pkg.version.rsplit('-').next().unwrap_or("1"))
            .env("PKGARCH", &pkg.arch)
            .status()?;
        let _ = std::fs::remove_file(&tmp);
        if !status.success() {
            anyhow::bail!("{} script failed for {}", phase, pkg.name);
        }
        Ok(())
    }

    /// Locate and download a repo package's `.pkg.tar.*` archive into
    /// the package cache. Returns `None` when no archive can be found
    /// (callers then record metadata only).
    fn download_package(&self, pkg: &Package) -> Option<PathBuf> {
        let cache = std::env::var("SIGMAOS_PACMAN_CACHE")
            .unwrap_or_else(|_| "/var/cache/sigmaos/pacman/pkg".to_string());
        let _ = std::fs::create_dir_all(&cache);
        for repo in self.repositories.values() {
            if !repo.packages.contains_key(&pkg.name) {
                continue;
            }
            for url in std::iter::once(&repo.url).chain(repo.mirrors.iter()) {
                for ext in [".pkg.tar.zst", ".pkg.tar.xz", ".pkg.tar.gz"] {
                    let fname = format!("{}-{}-{}{}", pkg.name, pkg.version, pkg.arch, ext);
                    let dest = Path::new(&cache).join(&fname);
                    if dest.is_file() {
                        return Some(dest);
                    }
                    // Local-path repos (file:// stripped) are copied;
                    // remote servers are fetched with curl.
                    if !url.starts_with("http://") && !url.starts_with("https://") {
                        let src = Path::new(url).join(&fname);
                        if src.is_file() && std::fs::copy(&src, &dest).is_ok() {
                            if self.verify_payload_sig(url, &dest, &fname, &repo.name) {
                                return Some(dest);
                            }
                            let _ = std::fs::remove_file(&dest);
                            continue;
                        }
                        continue;
                    }
                    let src = format!("{}/{}", url.trim_end_matches('/'), fname);
                    let ok = Command::new("curl")
                        .args(["-fL", "--retry", "2", "-sS", "-o"])
                        .arg(&dest)
                        .arg(&src)
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if ok && self.verify_payload_sig(url, &dest, &fname, &repo.name) {
                        return Some(dest);
                    }
                    let _ = std::fs::remove_file(&dest);
                }
            }
        }
        None
    }

    /// Verify a downloaded package archive's detached `.sig` when one is
    /// published (pacman package signature checking). Returns false on a
    /// present-but-invalid signature so the caller tries the next mirror.
    /// Skipped entirely when `SIGMAOS_PACMAN_NOSIG` is set.
    fn verify_payload_sig(&self, url: &str, dest: &Path, fname: &str, repo: &str) -> bool {
        let level = self.config.get_or_default("SigLevel", "Optional");
        if std::env::var_os("SIGMAOS_PACMAN_NOSIG").is_some()
            || crate::repository::sig_level_never(&level)
        {
            return true;
        }
        let required = crate::repository::sig_level_pkg_required(&level);
        let base = if url.starts_with("http://") || url.starts_with("https://") {
            url.trim_end_matches('/').to_string()
        } else {
            format!("file://{}", url.trim_end_matches('/'))
        };
        match crate::repository::verify_optional_signature(&base, dest, fname, repo, required) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("warning: {e}");
                false
            }
        }
    }

    /// Delete an installed package's payload files under `self.root`.
    ///
    /// Conffiles listed in `pkg.backup` are preserved as `<path>.pacsave`
    /// (pacman's default `-R` behavior); everything else is removed.
    fn remove_payload(&self, pkg: &Package) -> Result<()> {
        self.remove_payload_inner(pkg, false)
    }

    /// `keep_conffiles` leaves `backup` files in place — used on upgrade,
    /// where the incoming payload decides between overwrite and `.pacnew`.
    fn remove_payload_inner(&self, pkg: &Package, keep_conffiles: bool) -> Result<()> {
        for f in &pkg.files {
            if f.path.components().any(|c| c.as_os_str() == "..") {
                continue;
            }
            let path = self.root.join(&f.path);
            if pkg.backup.iter().any(|b| Path::new(b) == f.path) {
                if keep_conffiles {
                    continue;
                }
                self.save_as_pacsave(&path)?;
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Directories fail remove_file; try remove_dir (only
                // succeeds when empty — matching pacman's behavior of
                // leaving non-empty dirs behind).
                Err(_) => {
                    let _ = std::fs::remove_dir(&path);
                }
            }
        }
        Ok(())
    }

    /// Rename `path` to `path.pacsave`, replacing any stale `.pacsave`.
    fn save_as_pacsave(&self, path: &Path) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let mut dst = path.as_os_str().to_os_string();
        dst.push(".pacsave");
        let dst = PathBuf::from(dst);
        if dst.exists() {
            std::fs::remove_file(&dst)?;
        }
        std::fs::rename(path, &dst)?;
        Ok(())
    }

    /// Read the current on-disk contents of a package's conffiles before
    /// an upgrade extracts the new payload.
    fn snapshot_conffiles(
        &self,
        pkg: &Package,
    ) -> Result<std::collections::HashMap<PathBuf, Vec<u8>>> {
        let mut map = std::collections::HashMap::new();
        for b in &pkg.backup {
            let path = self.root.join(b);
            if path.is_file() {
                if let Ok(bytes) = std::fs::read(&path) {
                    map.insert(PathBuf::from(b), bytes);
                }
            }
        }
        Ok(map)
    }

    /// After an upgrade extraction, move each conffile that existed before
    /// and differs from the snapshot to `<path>.pacnew` — pacman's
    /// "modified conffile" preservation.
    fn preserve_pacnew(
        &self,
        pkg: &Package,
        old: &std::collections::HashMap<PathBuf, Vec<u8>>,
    ) -> Result<()> {
        for b in &pkg.backup {
            let Some(old_bytes) = old.get(&PathBuf::from(b)) else {
                continue;
            };
            let path = self.root.join(b);
            let Ok(new_bytes) = std::fs::read(&path) else {
                continue;
            };
            if new_bytes == *old_bytes {
                continue;
            }
            let mut dst = path.as_os_str().to_os_string();
            dst.push(".pacnew");
            let dst = PathBuf::from(dst);
            if dst.exists() {
                std::fs::remove_file(&dst)?;
            }
            std::fs::rename(&path, &dst)?;
            // Restore the user's modified conffile — pacman keeps the
            // old file in place and offers the new one as .pacnew.
            std::fs::write(&path, old_bytes)?;
        }
        Ok(())
    }

    /// Upgrade package
    fn upgrade_package(
        &mut self,
        package_name: &str,
        _from_version: &str,
        _to_version: &str,
    ) -> Result<()> {
        // Remove old version's payload files, then its db entry.
        // Conffiles stay in place — install_package_phase preserves
        // modified ones as `.pacnew` after extraction.
        if let Ok(old) = self.database.get_installed(package_name) {
            self.remove_payload_inner(&old, true)?;
        }
        self.database.remove(package_name)?;

        // Install new version (upgrade hooks when scripts exist)
        let package = self.find_package(package_name)?;
        self.install_package_phase(&package, None, true)?;

        Ok(())
    }
}

/// A file integrity problem found by [`Pacman::verify_package_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileIssue {
    /// The file recorded in the localdb does not exist on disk.
    Missing(std::path::PathBuf),
    /// The file exists but its size differs from the recorded size.
    SizeMismatch {
        /// Path of the file.
        path: std::path::PathBuf,
        /// Size recorded in the package database.
        expected: u64,
        /// Actual size on disk.
        actual: u64,
    },
}

/// Package update information
#[derive(Debug, Clone)]
pub struct PackageUpdate {
    pub package: String,
    pub from_version: String,
    pub to_version: String,
}

/// File entry
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    pub mode: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::Package;
    use crate::repository::Repository;

    #[test]
    fn pacman_new_initializes_empty_state() {
        let pacman = Pacman::new().expect("pacman should initialize");
        assert!(!pacman.initialized);
        assert!(pacman.repositories.is_empty());
        assert!(pacman.groups.is_empty());
    }

    #[test]
    fn package_registers_and_retrieves_by_name() {
        let mut repo = Repository::new("core", "file:///repo").expect("repo");
        let pkg = Package::new("linux", "6.1.0");
        repo.add_package(pkg);
        assert!(repo.get_package("linux").is_some());
        assert!(repo.get_package("missing").is_none());
    }

    #[test]
    fn find_package_searches_registered_repositories() {
        let mut pacman = Pacman::new().expect("pacman");
        let mut repo = Repository::new("extra", "file:///extra").expect("repo");
        repo.add_package(Package::new("bash", "5.2"));
        pacman.repositories.insert("extra".to_string(), repo);
        let found = pacman.find_package("bash").expect("bash should be found");
        assert_eq!(found.name, "bash");
        assert!(pacman.find_package("nonexistent").is_err());
    }

    #[test]
    fn verify_package_files_reports_missing_and_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let file_path = tmp.path().join("realfile");
        std::fs::write(&file_path, b"12345").unwrap(); // 5 bytes

        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let mut pkg = Package::new("testpkg", "1.0");
        pkg.files = vec![
            FileEntry {
                path: file_path.clone(),
                size: 5,
                mode: 0o644,
            },
            FileEntry {
                path: tmp.path().join("ghost"),
                size: 0,
                mode: 0,
            },
            FileEntry {
                path: tmp.path().join("other"),
                size: 0,
                mode: 0,
            },
        ];
        std::fs::write(tmp.path().join("other"), b"123456789").unwrap();
        // size recorded as 0 -> no size check; only missing checked
        pacman.database.add(pkg).unwrap();

        let issues = pacman.verify_package_files("testpkg").unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0], FileIssue::Missing(tmp.path().join("ghost")));
    }

    #[test]
    fn verify_package_files_detects_size_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let file_path = tmp.path().join("f");
        std::fs::write(&file_path, b"12345").unwrap();

        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let mut pkg = Package::new("p", "1.0");
        pkg.files = vec![FileEntry {
            path: file_path,
            size: 10,
            mode: 0,
        }];
        pacman.database.add(pkg).unwrap();

        let issues = pacman.verify_package_files("p").unwrap();
        assert!(matches!(
            issues[0],
            FileIssue::SizeMismatch {
                expected: 10,
                actual: 5,
                ..
            }
        ));
    }

    #[test]
    fn verify_all_files_only_reports_packages_with_issues() {
        let tmp = tempfile::tempdir().unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman.database.add(Package::new("clean", "1.0")).unwrap();
        let mut bad = Package::new("bad", "1.0");
        bad.files = vec![FileEntry {
            path: tmp.path().join("nope"),
            size: 0,
            mode: 0,
        }];
        pacman.database.add(bad).unwrap();

        let report = pacman.verify_all_files().unwrap();
        assert!(!report.contains_key("clean"));
        assert!(report.contains_key("bad"));
    }

    #[test]
    fn install_reason_roundtrips_and_filters() {
        let tmp = tempfile::tempdir().unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman.database.add(Package::new("top", "1.0")).unwrap();
        let dep = Package::new("lib", "2.0");
        pacman.database.add(dep.clone()).unwrap();

        pacman
            .set_install_reason("lib", crate::package::InstallReason::Depend)
            .unwrap();

        assert_eq!(pacman.list_explicit().unwrap().len(), 1);
        assert_eq!(pacman.list_explicit().unwrap()[0].name, "top");
        assert_eq!(pacman.list_deps().unwrap()[0].name, "lib");

        // reason persists through save/init
        pacman.database.save().unwrap();
        let mut db2 =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        db2.init().unwrap();
        assert_eq!(
            db2.get("lib").unwrap().install_reason,
            crate::package::InstallReason::Depend
        );
        assert_eq!(
            db2.get("top").unwrap().install_reason,
            crate::package::InstallReason::Install
        );
    }

    #[test]
    fn set_install_reason_unknown_package_errors() {
        let mut pacman = Pacman::new().unwrap();
        assert!(pacman
            .set_install_reason("ghost", crate::package::InstallReason::Depend)
            .is_err());
    }

    #[test]
    fn check_deps_reports_missing_and_satisfied() {
        let mut pacman = Pacman::new().unwrap();
        let mut repo = Repository::new("extra", "file:///extra").unwrap();
        let mut app = Package::new("app", "1.0");
        app.depends = vec![
            "liba".to_string(),
            "libb>=2.0".to_string(),
            "ghost".to_string(),
        ];
        let mut liba = Package::new("liba", "1.0");
        liba.provides = vec!["virtual-lib".to_string()];
        repo.add_package(app);
        repo.add_package(liba);
        let libb = Package::new("libb", "1.0"); // too old for >=2.0
        repo.add_package(libb.clone());
        pacman.repositories.insert("extra".to_string(), repo);
        // provide virtual-lib via installed package
        let mut virt = Package::new("virtpkg", "1.0");
        virt.provides = vec!["virtual-lib".to_string()];
        pacman.database.add(virt).unwrap();

        let missing = pacman.check_deps("app").unwrap();
        assert_eq!(missing, vec!["libb>=2.0".to_string(), "ghost".to_string()]);
    }

    #[test]
    fn check_specs_resolves_installed_and_repo_packages() {
        let mut pacman = Pacman::new().unwrap();
        let mut repo = Repository::new("core", "file:///core").unwrap();
        repo.add_package(Package::new("curl", "8.0"));
        pacman.repositories.insert("core".to_string(), repo);
        pacman.database.add(Package::new("zlib", "1.3")).unwrap();

        let missing = pacman
            .check_specs(&[
                "curl".to_string(),
                "zlib>=1.2".to_string(),
                "ghost".to_string(),
            ])
            .unwrap();
        assert_eq!(missing, vec!["ghost".to_string()]);
    }

    #[test]
    fn orphaned_packages_finds_unneeded_deps() {
        let tmp = tempfile::tempdir().unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();

        // app (explicit) -> liba -> libb ; orphan dep not needed
        let mut app = Package::new("app", "1.0");
        app.depends = vec!["liba".to_string()];
        let mut liba = Package::new("liba", "1.0");
        liba.depends = vec!["libb".to_string()];
        liba.install_reason = crate::package::InstallReason::Depend;
        let mut libb = Package::new("libb", "1.0");
        libb.install_reason = crate::package::InstallReason::Depend;
        let mut orphan = Package::new("orphan", "1.0");
        orphan.install_reason = crate::package::InstallReason::Depend;

        for p in [app, liba, libb, orphan] {
            pacman.database.add(p).unwrap();
        }

        let orphans = pacman.orphaned_packages().unwrap();
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].name, "orphan");
    }

    #[test]
    fn load_repos_parses_pacman_conf() {
        let tmp = tempfile::tempdir().unwrap();
        let conf = tmp.path().join("pacman.conf");
        std::fs::write(
            &conf,
            "[options]\nHoldPkg = linux\n\n[core]\nServer = https://mirror.example/core\nServer = https://mirror2.example/core\n\n[extra]\n# comment\nServer = file:///srv/repo\n",
        )
        .unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let n = pacman.load_repos(conf.to_str().unwrap()).unwrap();
        assert_eq!(n, 2);
        assert!(pacman.repositories.contains_key("core"));
        assert!(pacman.repositories.contains_key("extra"));
        assert_eq!(pacman.repositories["extra"].url, "/srv/repo");
        // options section must not register a repo
        assert!(!pacman.repositories.contains_key("options"));
        // second Server line for [core] is registered as a mirror
        assert_eq!(
            pacman.repositories["core"].mirrors,
            vec!["https://mirror2.example/core".to_string()]
        );
    }

    #[test]
    fn sync_falls_back_to_mirror() {
        // Arrange: repo whose primary url is missing but whose mirror
        // is a valid local db dir.
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("good");
        std::fs::create_dir_all(good.join("foo")).unwrap();
        std::fs::write(
            good.join("foo").join("desc"),
            "%NAME%\nfoo\n%VERSION%\n1.0-1\n%DESC%\nd\n%ARCH%\nx86_64\n",
        )
        .unwrap();
        let mut repo = Repository::new("core", "/nonexistent-primary").unwrap();
        repo.add_mirror(good.to_str().unwrap());
        // Act
        repo.sync().unwrap();
        // Assert
        assert!(repo.get_package("foo").is_some());
    }

    #[test]
    fn find_file_owners_searches_repos_and_local() {
        let tmp = tempfile::tempdir().unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let mut repo = Repository::new("core", "file:///repo").unwrap();
        let mut pkg = Package::new("foo", "1.0");
        pkg.files = vec![crate::pacman::FileEntry {
            path: PathBuf::from("usr/bin/foo"),
            size: 0,
            mode: 0o100644,
        }];
        repo.packages.insert("foo".to_string(), pkg);
        pacman.repositories.insert("core".to_string(), repo);

        let owners = pacman.find_file_owners("usr/bin/foo").unwrap();
        assert_eq!(owners, vec![("core".to_string(), "foo".to_string())]);
        assert!(pacman.find_file_owners("usr/bin/none").unwrap().is_empty());
    }

    #[test]
    fn orphaned_packages_empty_when_all_needed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let mut app = Package::new("app", "1.0");
        app.depends = vec!["lib".to_string()];
        let mut lib = Package::new("lib", "1.0");
        lib.install_reason = crate::package::InstallReason::Depend;
        pacman.database.add(app).unwrap();
        pacman.database.add(lib).unwrap();
        assert!(pacman.orphaned_packages().unwrap().is_empty());
    }

    #[test]
    fn required_by_lists_reverse_deps() {
        let tmp = tempfile::tempdir().unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let mut lib = Package::new("lib", "1.0");
        lib.provides = vec!["libfoo.so".to_string()];
        let mut app = Package::new("app", "1.0");
        app.depends = vec!["lib>=1.0".to_string()];
        let mut shim = Package::new("shim", "1.0");
        shim.depends = vec!["libfoo.so".to_string()];
        let other = Package::new("other", "1.0");
        pacman.database.add(lib).unwrap();
        pacman.database.add(app).unwrap();
        pacman.database.add(shim).unwrap();
        pacman.database.add(other).unwrap();

        let req = pacman.required_by("lib").unwrap();
        // app depends on lib directly; shim depends on lib's provides entry.
        assert_eq!(req, vec!["app".to_string(), "shim".to_string()]);
    }

    fn write_test_archive(dir: &std::path::Path, name: &str, depends: &str) -> std::path::PathBuf {
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("usr/bin")).unwrap();
        std::fs::write(
            src.join(".PKGINFO"),
            format!(
                "pkgname = {}\npkgver = 1.0-1\npkgdesc = T\nurl = https://x\n\
                 arch = x86_64\nsize = 1\nlicense = MIT\n{}",
                name, depends
            ),
        )
        .unwrap();
        std::fs::write(src.join("usr/bin/tool"), "bin").unwrap();
        let archive = dir.join(format!("{}-1.0-1-x86_64.pkg.tar.gz", name));
        let ok = std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .arg(".")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        archive
    }

    fn write_test_archive_with_install(
        dir: &std::path::Path,
        name: &str,
        install_script: &str,
    ) -> std::path::PathBuf {
        let src = dir.join("src2");
        std::fs::create_dir_all(src.join("usr/bin")).unwrap();
        std::fs::write(
            src.join(".PKGINFO"),
            format!(
                "pkgname = {}\npkgver = 1.0-1\npkgdesc = T\nurl = https://x\n\
                 arch = x86_64\nsize = 1\nlicense = MIT\n",
                name
            ),
        )
        .unwrap();
        std::fs::write(src.join(".INSTALL"), install_script).unwrap();
        std::fs::write(src.join("usr/bin/tool"), "bin").unwrap();
        let archive = dir.join(format!("{}-1.0-1-x86_64.pkg.tar.gz", name));
        let ok = std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .arg(".")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        archive
    }

    #[test]
    fn install_local_runs_install_scripts() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = write_test_archive_with_install(
            tmp.path(),
            "scriptpkg",
            "post_install() {\n    echo ran-$PKGNAME > hook-marker\n}\n",
        );
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman.root = tmp.path().join("root");
        pacman.install_local(&archive).unwrap();
        let marker = pacman.root.join("hook-marker");
        assert!(marker.is_file(), "post_install hook should have run");
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "ran-scriptpkg\n");
    }

    /// Build a test archive containing a conffile listed in `backup`.
    fn write_conf_archive(dir: &std::path::Path, name: &str, conf: &str) -> std::path::PathBuf {
        let src = dir.join(format!("src-{name}-{}", conf.len()));
        std::fs::create_dir_all(src.join("etc")).unwrap();
        std::fs::write(
            src.join(".PKGINFO"),
            format!(
                "pkgname = {}\npkgver = 1.0-1\npkgdesc = T\nurl = https://x\n\
                 arch = x86_64\nsize = 1\nlicense = MIT\nbackup = etc/app.conf\n",
                name
            ),
        )
        .unwrap();
        std::fs::write(src.join("etc/app.conf"), conf).unwrap();
        let archive = dir.join(format!("{}-1.0-1-x86_64.pkg.tar.gz", name));
        let ok = std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .arg(".")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        archive
    }

    #[test]
    fn remove_saves_conffile_as_pacsave() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = write_conf_archive(tmp.path(), "confpkg", "v1");
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman.root = tmp.path().join("root");
        pacman.install_local(&archive).unwrap();
        // User edits the conffile, then removes the package.
        std::fs::write(pacman.root.join("etc/app.conf"), "user-edited").unwrap();
        pacman.remove("confpkg").unwrap();
        assert!(!pacman.root.join("etc/app.conf").exists());
        assert_eq!(
            std::fs::read_to_string(pacman.root.join("etc/app.conf.pacsave")).unwrap(),
            "user-edited"
        );
    }

    #[test]
    fn upgrade_preserves_modified_conffile_as_pacnew() {
        let tmp = tempfile::tempdir().unwrap();
        let v1 = write_conf_archive(tmp.path(), "confpkg2", "old-default");
        // Second archive with different default content (same name → upgrade).
        let v2dir = tmp.path().join("v2");
        std::fs::create_dir_all(&v2dir).unwrap();
        let v2 = write_conf_archive(&v2dir, "confpkg2", "new-default");
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman.root = tmp.path().join("root");
        pacman.install_local(&v1).unwrap();
        // User modifies the conffile.
        std::fs::write(pacman.root.join("etc/app.conf"), "user-edited").unwrap();
        pacman.install_local(&v2).unwrap();
        // Old modified file stays; new default lands as .pacnew.
        assert_eq!(
            std::fs::read_to_string(pacman.root.join("etc/app.conf")).unwrap(),
            "user-edited"
        );
        assert_eq!(
            std::fs::read_to_string(pacman.root.join("etc/app.conf.pacnew")).unwrap(),
            "new-default"
        );
    }

    #[test]
    fn install_local_registers_package_and_files() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = write_test_archive(tmp.path(), "toolpkg", "");
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman.root = tmp.path().join("root");
        let pkg = pacman.install_local(&archive).unwrap();
        assert_eq!(pkg.name, "toolpkg");
        assert_eq!(pkg.version, "1.0-1");
        assert!(pacman.database.is_installed("toolpkg"));
        assert!(pacman
            .database
            .get("toolpkg")
            .unwrap()
            .files
            .iter()
            .any(|f| f.path.ends_with("usr/bin/tool")));
    }

    #[test]
    fn install_local_pulls_deps_from_repos() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = write_test_archive(tmp.path(), "appkg", "depend = libdep\n");
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        let mut repo = Repository::new("extra", "file:///extra").unwrap();
        repo.add_package(Package::new("libdep", "2.0"));
        pacman.repositories.insert("extra".to_string(), repo);
        pacman.root = tmp.path().join("root");
        pacman.install_local(&archive).unwrap();
        assert!(pacman.database.is_installed("appkg"));
        assert!(pacman.database.is_installed("libdep"));
    }

    #[test]
    fn install_local_extracts_payload_and_remove_deletes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = write_test_archive(tmp.path(), "payloadpkg", "");
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman.root = tmp.path().join("root");
        pacman.install_local(&archive).unwrap();
        let installed = pacman.root.join("usr/bin/tool");
        assert!(installed.is_file(), "payload file should exist under root");
        pacman.remove("payloadpkg").unwrap();
        assert!(!installed.exists(), "remove should delete payload files");
    }

    #[test]
    fn remove_with_deps_drops_orphaned_deps_only() {
        let tmp = tempfile::tempdir().unwrap();
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();

        // app (explicit) -> liba (dep) -> libb (dep); keep (explicit) -> liba too.
        let mut app = Package::new("app", "1.0");
        app.depends = vec!["liba".to_string()];
        let mut liba = Package::new("liba", "1.0");
        liba.depends = vec!["libb".to_string()];
        liba.install_reason = crate::package::InstallReason::Depend;
        let mut libb = Package::new("libb", "1.0");
        libb.install_reason = crate::package::InstallReason::Depend;
        let mut keep = Package::new("keep", "1.0");
        keep.depends = vec!["liba".to_string()];
        pacman.database.add(app).unwrap();
        pacman.database.add(liba).unwrap();
        pacman.database.add(libb).unwrap();
        pacman.database.add(keep).unwrap();

        // Removing keep must NOT remove liba/libb — still needed by app.
        pacman.remove_with_deps("keep").unwrap();
        assert!(!pacman.database.is_installed("keep"));
        assert!(pacman.database.is_installed("liba"));
        assert!(pacman.database.is_installed("libb"));

        // Removing app orphans liba+libb (nothing explicit needs them).
        pacman.remove_with_deps("app").unwrap();
        assert!(!pacman.database.is_installed("app"));
        assert!(!pacman.database.is_installed("liba"));
        assert!(!pacman.database.is_installed("libb"));
    }

    #[test]
    fn upgrade_blocked_honors_ignore_lists() {
        let mut pacman = Pacman::new().unwrap();
        pacman.config.set("IgnorePkg", "linux-firmware").unwrap();
        pacman.config.set("HoldPkg", "kernel-*").unwrap();
        assert!(pacman.upgrade_blocked("linux-firmware"));
        assert!(pacman.upgrade_blocked("kernel-zen"));
        assert!(!pacman.upgrade_blocked("bash"));

        // IgnoreGroup matches group membership.
        pacman.config.set("IgnoreGroup", "base").unwrap();
        let mut g = crate::group::PackageGroup::new("base", "Base system");
        g.packages.push("syslinux".to_string());
        pacman.groups.insert("base".to_string(), g);
        assert!(pacman.upgrade_blocked("syslinux"));
        assert!(!pacman.upgrade_blocked("other"));
    }

    #[test]
    fn needs_upgrade_compares_repo_and_installed() {
        let mut pacman = Pacman::new().unwrap();
        let mut repo = Repository::new("extra", "file:///extra").unwrap();
        repo.add_package(Package::new("app", "2.0"));
        pacman.repositories.insert("extra".to_string(), repo);

        // Not installed → needs upgrade.
        assert!(pacman.needs_upgrade("app").unwrap());

        // Same version installed → skip.
        pacman.database.add(Package::new("app", "2.0")).unwrap();
        assert!(!pacman.needs_upgrade("app").unwrap());

        // Older installed → upgrade.
        pacman.database.remove("app").unwrap();
        pacman.database.add(Package::new("app", "1.0")).unwrap();
        assert!(pacman.needs_upgrade("app").unwrap());
    }

    #[test]
    fn clean_cache_removes_only_uninstalled() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("pkg");
        std::fs::create_dir_all(&cache).unwrap();
        for f in [
            "keep-me-1.0-1-x86_64.pkg.tar.zst",
            "gone-pkg-2.0-1-x86_64.pkg.tar.zst",
            "not-a-package.txt",
        ] {
            std::fs::write(cache.join(f), b"x").unwrap();
        }
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        pacman
            .database
            .add(Package::new("keep-me", "1.0-1"))
            .unwrap();

        // -Sc: only the uninstalled package's archive is removed.
        assert_eq!(pacman.clean_cache_dir(&cache, false).unwrap(), 1);
        assert!(cache.join("keep-me-1.0-1-x86_64.pkg.tar.zst").exists());
        assert!(!cache.join("gone-pkg-2.0-1-x86_64.pkg.tar.zst").exists());
        assert!(cache.join("not-a-package.txt").exists());

        // -Scc: everything goes, including the installed package's archive.
        assert_eq!(pacman.clean_cache_dir(&cache, true).unwrap(), 1);
        assert!(!cache.join("keep-me-1.0-1-x86_64.pkg.tar.zst").exists());
        assert!(cache.join("not-a-package.txt").exists());
    }

    #[test]
    fn install_local_fails_on_unsatisfiable_dep() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = write_test_archive(tmp.path(), "badpkg", "depend = ghost\n");
        let mut pacman = Pacman::new().unwrap();
        pacman.database =
            crate::database::PackageDatabase::with_path(tmp.path().join("local")).unwrap();
        assert!(pacman.install_local(&archive).is_err());
        assert!(!pacman.database.is_installed("badpkg"));
    }
}
