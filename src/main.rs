// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-pacman — SigmaOS package manager CLI.
//!
//! Uses the native [`Pacman`] engine (localdb + sync dbs + solver).
//! Repositories are loaded from `$SIGMAOS_PACMAN_CONF`,
//! `/etc/sigmaos/pacman.conf`, or `/etc/pacman.conf` when present.

use sigmaos_pacman::package::{InstallReason, Package};
use sigmaos_pacman::pacman::{FileIssue, Pacman};
use sigmaos_pacman::printfmt;
use std::path::PathBuf;
use std::process;

fn conf_path() -> PathBuf {
    std::env::var_os("SIGMAOS_PACMAN_CONF")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let sigmaos = PathBuf::from("/etc/sigmaos/pacman.conf");
            if sigmaos.exists() {
                sigmaos
            } else {
                PathBuf::from("/etc/pacman.conf")
            }
        })
}

fn usage() -> ! {
    eprintln!("Usage: sigmaos-pacman <command> [args]");
    eprintln!("Commands:");
    eprintln!("  sync                  Sync all repository databases");
    eprintln!("  syncfiles             Sync files databases (pacman -Fy)");
    eprintln!("  install [--needed] <pkg>...   Install packages with dependencies");
    eprintln!("  remove <pkg>...       Remove packages");
    eprintln!("  removedeps <pkg>...   Remove packages and unneeded deps (pacman -Rs)");
    eprintln!("  update                Sync and upgrade all packages");
    eprintln!("  checkupdates          List pending updates without installing");
    eprintln!("  search <query>        Search repositories and installed packages");
    eprintln!("  info <pkg>            Show package details");
    eprintln!("  list [query]          List installed packages");
    eprintln!("  files <pkg>           List files owned by an installed package");
    eprintln!("  owns <path>           Find packages owning a file (pacman -F)");
    eprintln!("  foreign               List packages not from any repository");
    eprintln!("  explicit              List explicitly installed packages (-Qe)");
    eprintln!("  deps                  List dependency-installed packages (-Qd)");
    eprintln!("  orphans               List orphaned dependencies (-Qtd)");
    eprintln!("  groups                List repo package groups (-Sg)");
    eprintln!("  group <name>          Show group members");
    eprintln!("  reason <pkg> <install|depend>   Set install reason (pacman -D)");
    eprintln!("  check <pkg|dep>...    Check dependency satisfiability (pacman -T)");
    eprintln!("  verify [pkg]          Verify installed file integrity (-Qk)");
    eprintln!("  clean [all]           Remove cached package archives (-Sc/-Scc)");
    eprintln!("  pkgfile [--files] <archive>   Inspect a .pkg.tar.* file (pacman -W)");
    eprintln!("  installed <pkg>       Check if a package is installed (pacman -Q)");
    eprintln!("  qi <pkg>              Installed package info, pacman -Qi format");
    process::exit(1);
}

fn need_args(args: &[String], n: usize, cmd: &str) {
    if args.len() < n {
        eprintln!("Usage: sigmaos-pacman {} <args>", cmd);
        process::exit(1);
    }
}

fn fmt_pkg(p: &Package) -> String {
    format!("{} {} ({})", p.name, p.version, p.repo)
}

/// Extract a `--print <fmt>` pair from argv (pacman --print parity).
fn print_fmt_arg(args: &[String]) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == "--print")
        .map(|w| w[1].clone())
}

/// Format a package: custom printfmt when `--print` given, else
/// pacman-style `name version`.
fn print_pkg(p: &Package, fmt: Option<&str>) -> String {
    match fmt {
        Some(f) => printfmt::format_package(p, f),
        None => format!("{} {}", p.name, p.version),
    }
}

/// Translate pacman-style flag invocations (`-Syu`, `-Qe`, `-Ss foo`,
/// `-D --asdeps pkg`) into sigmaos-pacman word subcommands so flag-based
/// callers and scripts work unchanged. Args are returned unmodified when
/// the first operand is not a single-dash operation.
fn translate_pacman_flags(args: Vec<String>) -> Vec<String> {
    if args.len() < 2 {
        return args;
    }
    let op = args[1].clone();
    if !op.starts_with('-') || op.starts_with("--") {
        return args;
    }
    let flags: Vec<char> = op[1..].chars().collect();
    let has = |c: char| flags.contains(&c);
    let rest = &args[2..];

    // Split positionals from pacman global/operation flags.
    let mut pos: Vec<String> = Vec::new();
    let mut extra: Vec<String> = Vec::new();
    let mut print_fmt: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        match a {
            "--noconfirm" | "--noprogressbar" | "--ask" | "--debug" | "--color" | "--verbose"
            | "--quiet" => {}
            "--needed" | "--downloadonly" | "--asdeps" | "--asexplicit" => {
                extra.push(a.to_string())
            }
            "--print" => {
                if let Some(f) = rest.get(i + 1) {
                    print_fmt = Some(f.clone());
                    i += 1;
                }
            }
            "--root" => {
                if let Some(d) = rest.get(i + 1) {
                    extra.push("--root".into());
                    extra.push(d.clone());
                    i += 1;
                }
            }
            // Flags taking a value we don't model — skip both tokens.
            "--dbpath" | "--arch" | "--cachedir" | "--logfile" | "--config"
            | "--assume-installed" | "--ignore" | "--ignoregroup" => {
                i += 1;
            }
            s if s.starts_with('-') => {}
            _ => pos.push(a.to_string()),
        }
        i += 1;
    }
    // `-q` asks for machine-readable name-only output on query ops.
    let quiet = has('q');
    let mut out = vec![args[0].clone()];
    // Append `--print <fmt>` to `out` when a format was given, or `%n`
    // when the op was quiet (`-q`).
    let push_print = |out: &mut Vec<String>, default_n: bool| {
        if let Some(f) = &print_fmt {
            out.push("--print".into());
            out.push(f.clone());
        } else if quiet && default_n {
            out.push("--print".into());
            out.push("%n".into());
        }
    };

    if has('S') {
        if has('u') {
            // -Syu / -Syyu: full system upgrade.
            out.push("update".into());
        } else if has('s') {
            out.push("search".into());
            push_print(&mut out, false);
            out.extend(pos);
        } else if has('i') {
            out.push("info".into());
            push_print(&mut out, false);
            out.extend(pos);
        } else if has('g') {
            if let Some(g) = pos.first() {
                out.push("group".into());
                out.push(g.clone());
            } else {
                out.push("groups".into());
            }
        } else if has('c') {
            out.push("clean".into());
        } else {
            // -S / -Sy / -Sw: install already syncs dbs first.
            out.push("install".into());
            out.extend(extra);
            out.extend(pos);
        }
    } else if has('R') {
        out.push(if has('s') { "removedeps" } else { "remove" }.into());
        out.extend(pos);
    } else if has('Q') {
        if has('k') {
            out.push("verify".into());
            out.extend(pos);
        } else if has('i') {
            out.push("qi".into());
            out.extend(pos.into_iter().take(1));
        } else if has('e') {
            out.push("explicit".into());
            push_print(&mut out, true);
        } else if has('t') {
            out.push("orphans".into());
            push_print(&mut out, true);
        } else if has('d') {
            out.push("deps".into());
            push_print(&mut out, true);
        } else if has('m') {
            out.push("foreign".into());
            push_print(&mut out, true);
        } else if has('l') {
            out.push("files".into());
            out.extend(pos.into_iter().take(1));
        } else if has('o') {
            out.push("owns".into());
            out.extend(pos.into_iter().take(1));
        } else if has('g') {
            out.push("groups".into());
        } else {
            // -Q / -Qq / -Qs: installed package listing.
            out.push("list".into());
            push_print(&mut out, true);
            out.extend(pos);
        }
    } else if has('D') {
        // pacman -D --asdeps/--asexplicit <pkg>
        let reason = if extra.iter().any(|e| e == "--asdeps") {
            Some("depend")
        } else if extra.iter().any(|e| e == "--asexplicit") {
            Some("install")
        } else {
            None
        };
        match (reason, pos.first()) {
            (Some(r), Some(p)) => {
                out.push("reason".into());
                out.push(p.clone());
                out.push(r.into());
            }
            _ => {
                eprintln!("sigmaos-pacman: unsupported -D operation (use --asdeps/--asexplicit)");
                process::exit(1);
            }
        }
    } else if has('T') {
        out.push("check".into());
        out.extend(pos);
    } else if has('F') {
        if has('y') {
            out.push("syncfiles".into());
        } else if has('i') {
            out.push("info".into());
            out.extend(pos);
        } else {
            out.push("owns".into());
            out.extend(pos.into_iter().take(1));
        }
    } else if has('W') {
        out.push("pkgfile".into());
        if has('l') {
            out.push("--files".into());
        }
        out.extend(pos);
    } else if has('U') {
        // -U <archive>: install already auto-detects package archives.
        out.push("install".into());
        out.extend(extra);
        out.extend(pos);
    } else if has('G') {
        out.push("groups".into());
    } else if has('V') {
        out.push("version".into());
    } else if has('h') {
        out.push("help".into());
    } else {
        return args;
    }
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // pacman accepts `--` as end-of-options; drop it everywhere.
    let args: Vec<String> = std::env::args().filter(|a| a != "--").collect();
    // pacman flag-style compat: -Syu/-Qe/-D --asdeps/... → subcommands.
    let args = translate_pacman_flags(args);
    if args.len() < 2 {
        usage();
    }

    let mut pm = Pacman::new()?;
    pm.init()?;

    // Load repositories from pacman.conf when available.
    let conf = conf_path();
    if conf.exists() {
        let n = pm.load_repos(conf.to_str().unwrap_or("/etc/pacman.conf"))?;
        if n > 0 {
            eprintln!("Loaded {} repositories from {}", n, conf.display());
        }
    }

    // Load pacman hook files when present.
    for dir in ["/etc/sigmaos/pacman.d/hooks", "/etc/pacman.d/hooks"] {
        let hook_dir = std::path::Path::new(dir);
        if hook_dir.is_dir() {
            match pm.load_hooks(hook_dir) {
                Ok(n) if n > 0 => eprintln!("Loaded {} hooks from {}", n, dir),
                Ok(_) => {}
                Err(e) => eprintln!("warning: failed to load hooks from {}: {}", dir, e),
            }
        }
    }

    match args[1].as_str() {
        "--help" | "-h" | "help" => usage(),
        "--version" | "-V" | "version" => {
            println!("sigmaos-pacman {}", env!("CARGO_PKG_VERSION"));
        }
        "sync" => {
            pm.sync()?;
            println!("Synced");
        }
        "syncfiles" => {
            pm.sync_files()?;
            println!("Files databases synced");
        }
        "install" => {
            // install [--needed] [--downloadonly] [--root <dir>] <pkg>...
            let mut needed = false;
            let mut download_only = false;
            let mut asdeps = false;
            let mut asexplicit = false;
            let mut targets: Vec<String> = Vec::new();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--needed" => needed = true,
                    "--downloadonly" => download_only = true,
                    "--asdeps" => asdeps = true,
                    "--asexplicit" => asexplicit = true,
                    "--root" => {
                        i += 1;
                        pm.root = PathBuf::from(args.get(i).ok_or("install: --root needs a dir")?);
                    }
                    a => targets.push(a.to_string()),
                }
                i += 1;
            }
            pm.download_only = download_only;
            if targets.is_empty() {
                eprintln!("Usage: sigmaos-pacman install [--needed] [--downloadonly] [--root <dir>] <pkg>...");
                process::exit(1);
            }
            // Ensure repo dbs are fresh before resolving repo packages.
            if !pm.repositories.is_empty() {
                pm.sync()?;
            }
            let reason = if asdeps {
                Some(InstallReason::Depend)
            } else if asexplicit {
                Some(InstallReason::Install)
            } else {
                None
            };
            for name in &targets {
                let path = PathBuf::from(name.as_str());
                // pacman -S <group>: a target matching a repo group
                // installs all its member packages.
                if !sigmaos_pacman::pkgfile::is_package_archive(&path)
                    && pm.groups.contains_key(name.as_str())
                {
                    println!("Installing group {}", name);
                    pm.install_group(name)?;
                    if let Some(r) = reason {
                        let members: Vec<String> = pm
                            .groups
                            .get(name.as_str())
                            .map(|g| g.packages.clone())
                            .unwrap_or_default();
                        for m in &members {
                            let _ = pm.set_install_reason(m, r);
                        }
                    }
                    continue;
                }
                if sigmaos_pacman::pkgfile::is_package_archive(&path) {
                    // pacman -U: install from a local package archive.
                    println!("Installing {}", name);
                    let pkg = pm.install_local(&path)?;
                    println!("Installed {} {}", pkg.name, pkg.version);
                    if let Some(r) = reason {
                        let _ = pm.set_install_reason(&pkg.name, r);
                    }
                } else if needed {
                    if pm.install_with_deps_needed(name)? {
                        println!("Installed {}", name);
                        if let Some(r) = reason {
                            let _ = pm.set_install_reason(name, r);
                        }
                    } else {
                        println!("{} is up to date -- skipping", name);
                    }
                } else {
                    println!("Installing {}", name);
                    pm.install_with_deps(name)?;
                    if let Some(r) = reason {
                        let _ = pm.set_install_reason(name, r);
                    }
                }
            }
            println!("Installed");
        }
        "remove" => {
            // remove [--root <dir>] <pkg>...
            let mut names: Vec<&String> = Vec::new();
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--root" {
                    i += 1;
                    pm.root = PathBuf::from(args.get(i).ok_or("remove: --root needs a dir")?);
                } else {
                    names.push(&args[i]);
                }
                i += 1;
            }
            if names.is_empty() {
                eprintln!("Usage: sigmaos-pacman remove [--root <dir>] <pkg>...");
                process::exit(1);
            }
            for name in names {
                pm.remove(name)?;
                println!("Removed {}", name);
            }
        }
        "removedeps" => {
            need_args(&args, 3, "removedeps");
            for name in &args[2..] {
                pm.remove_with_deps(name)?;
                println!("Removed {} and unneeded dependencies", name);
            }
        }
        "checkupdates" => {
            // Dry-run upgrade check: sync dbs, list pending updates.
            if !pm.repositories.is_empty() {
                pm.sync()?;
            }
            let updates = pm.check_updates()?;
            if updates.is_empty() {
                println!("System is up to date");
            } else {
                for u in updates {
                    println!("{} {} -> {}", u.package, u.from_version, u.to_version);
                }
            }
        }
        "update" => {
            pm.update()?;
            println!("Updated");
        }
        "search" => {
            // search [--print <fmt>] <query>
            let mut print_fmt: Option<String> = None;
            let mut query: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--print" {
                    i += 1;
                    print_fmt = Some(args.get(i).ok_or("search: --print needs a format")?.clone());
                } else {
                    query = Some(args[i].clone());
                }
                i += 1;
            }
            let query = query.ok_or("search: missing query")?;
            pm.sync()?;
            for p in pm.search(&query)? {
                match &print_fmt {
                    Some(fmt) => println!("{}", printfmt::format_package(&p, fmt)),
                    None => println!("{}", fmt_pkg(&p)),
                }
            }
        }
        "info" => {
            // info [--print <fmt>] <pkg>
            let mut print_fmt: Option<String> = None;
            let mut target: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--print" {
                    i += 1;
                    print_fmt = Some(args.get(i).ok_or("info: --print needs a format")?.clone());
                } else {
                    target = Some(args[i].clone());
                }
                i += 1;
            }
            let target = target.ok_or("info: missing package name")?;
            if !pm.repositories.is_empty() {
                pm.sync()?;
            }
            let p = pm.info(&target)?;
            if let Some(fmt) = print_fmt {
                println!("{}", printfmt::format_package(&p, &fmt));
            } else {
                println!("Name        : {}", p.name);
                println!("Version     : {}", p.version);
                println!("Repo        : {}", p.repo);
                println!("Arch        : {}", p.arch);
                println!("Description : {}", p.description);
                println!("URL         : {}", p.url);
                println!("License     : {}", p.license);
                let groups: Vec<String> = pm
                    .groups
                    .iter()
                    .filter(|(_, g)| g.packages.iter().any(|m| m == &p.name))
                    .map(|(name, _)| name.clone())
                    .collect();
                if !groups.is_empty() {
                    println!("Groups      : {}", groups.join(" "));
                }
                println!("Depends     : {}", p.depends.join(" "));
                // pacman -Qi "Required By": reverse deps from the localdb
                // (only meaningful for installed packages).
                if let Ok(req) = pm.required_by(&p.name) {
                    if !req.is_empty() {
                        println!("Required By : {}", req.join(" "));
                    }
                }
                println!("Size        : {}", p.size);
            }
        }
        "list" => {
            // list [--print <fmt>] [filter]
            let mut print_fmt: Option<String> = None;
            let mut filter: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--print" {
                    i += 1;
                    print_fmt = Some(args.get(i).ok_or("list: --print needs a format")?.clone());
                } else {
                    filter = Some(args[i].clone());
                }
                i += 1;
            }
            for p in pm.list_installed()? {
                if filter.as_deref().is_none_or(|q| p.name.contains(q)) {
                    match &print_fmt {
                        Some(fmt) => println!("{}", printfmt::format_package(&p, fmt)),
                        None => println!("{} {}", p.name, p.version),
                    }
                }
            }
        }
        "files" => {
            need_args(&args, 3, "files");
            for f in pm.list_files(&args[2])? {
                println!("{}", f.path.display());
            }
        }
        "owns" => {
            need_args(&args, 3, "owns");
            // pacman -F requires fresh sync + files dbs.
            pm.sync()?;
            pm.sync_files()?;
            let owners = pm.find_file_owners(&args[2])?;
            if owners.is_empty() {
                eprintln!("No package owns {}", args[2]);
                process::exit(1);
            }
            for (repo, pkg) in owners {
                println!("{} {}", repo, pkg);
            }
        }
        "groups" => {
            // pacman -Sg: list package groups from synced repos.
            pm.sync()?;
            let mut names: Vec<&String> = pm.groups.keys().collect();
            names.sort();
            for name in names {
                let g = &pm.groups[name];
                if g.description.is_empty() {
                    println!("{}", g.name);
                } else {
                    println!("{}: {}", g.name, g.description);
                }
            }
        }
        "group" => {
            // pacman -Sg <name>: show group members.
            need_args(&args, 3, "group");
            pm.sync()?;
            let g = pm
                .groups
                .get(&args[2])
                .ok_or_else(|| format!("Group not found: {}", args[2]))?;
            println!("{}: {}", g.name, g.description);
            for pkg in &g.packages {
                println!("    {}", pkg);
            }
        }
        "foreign" => {
            // Installed packages with no matching repo package.
            let print = print_fmt_arg(&args);
            let repo_names: std::collections::HashSet<String> = pm
                .repositories
                .values()
                .flat_map(|r| r.packages.keys().cloned())
                .collect();
            for p in pm.list_installed()? {
                if !repo_names.contains(&p.name) {
                    println!("{}", print_pkg(&p, print.as_deref()));
                }
            }
        }
        "explicit" => {
            let print = print_fmt_arg(&args);
            for p in pm.list_explicit()? {
                println!("{}", print_pkg(&p, print.as_deref()));
            }
        }
        "deps" => {
            let print = print_fmt_arg(&args);
            for p in pm.list_deps()? {
                println!("{}", print_pkg(&p, print.as_deref()));
            }
        }
        "orphans" => {
            let print = print_fmt_arg(&args);
            let orphans = pm.orphaned_packages()?;
            if orphans.is_empty() {
                println!("No orphaned packages");
            } else {
                for p in orphans {
                    println!("{}", print_pkg(&p, print.as_deref()));
                }
            }
        }
        "reason" => {
            need_args(&args, 4, "reason");
            let reason = match args[3].as_str() {
                "install" | "explicit" => InstallReason::Install,
                "depend" | "deps" => InstallReason::Depend,
                other => {
                    eprintln!("reason must be 'install' or 'depend', got '{}'", other);
                    process::exit(1);
                }
            };
            pm.set_install_reason(&args[2], reason)?;
            println!("{} marked as {}", args[2], args[3]);
        }
        "check" => {
            need_args(&args, 3, "check");
            // Args are dependency specs; if one is a bare package name,
            // also check that package's own depends.
            let mut specs = Vec::new();
            for arg in &args[2..] {
                if let Ok(pkg) = pm.find_package(arg).or_else(|_| pm.database.get(arg)) {
                    for dep in &pkg.depends {
                        specs.push(dep.clone());
                    }
                } else {
                    specs.push(arg.clone());
                }
            }
            let missing = pm.check_specs(&specs)?;
            if missing.is_empty() {
                println!("All dependencies satisfied");
            } else {
                for m in &missing {
                    println!("missing: {}", m);
                }
                process::exit(1);
            }
        }
        "clean" => {
            let all = args.iter().skip(2).any(|a| a == "all" || a == "-scc");
            let n = pm.clean_cache(all)?;
            println!("Removed {} cached package file(s)", n);
        }
        "verify" => {
            if args.len() >= 3 {
                let issues = pm.verify_package_files(&args[2])?;
                print_issues(&args[2], &issues);
            } else {
                let report = pm.verify_all_files()?;
                let mut total = 0;
                for (pkg, issues) in &report {
                    if !issues.is_empty() {
                        print_issues(pkg, issues);
                        total += issues.len();
                    }
                }
                if total == 0 {
                    println!("All files verified");
                } else {
                    eprintln!("{} issue(s) found", total);
                    process::exit(1);
                }
            }
        }
        "installed" => {
            // installed <pkg>: exact-name localdb lookup (pacman -Q).
            need_args(&args, 3, "installed");
            let installed = pm.list_installed()?.iter().any(|p| p.name == args[2]);
            if installed {
                println!("{}", args[2]);
            } else {
                process::exit(1);
            }
        }
        // pacman -Qi: installed-package info in pacman field format.
        "qi" => {
            need_args(&args, 3, "qi");
            let p = pm.database.get(&args[2])?;
            let req = pm.required_by(&args[2]).unwrap_or_default();
            let groups: Vec<String> = pm
                .groups
                .iter()
                .filter(|(_, g)| g.packages.iter().any(|m| m == &p.name))
                .map(|(n, _)| n.clone())
                .collect();
            let has_script = p.scripts.pre_install.is_some()
                || p.scripts.post_install.is_some()
                || p.scripts.pre_remove.is_some()
                || p.scripts.post_remove.is_some()
                || p.scripts.pre_upgrade.is_some()
                || p.scripts.post_upgrade.is_some();
            println!("Name            : {}", p.name);
            println!("Version         : {}", p.version);
            println!("Description     : {}", p.description);
            println!("Architecture    : {}", p.arch);
            println!("URL             : {}", p.url);
            println!("Licenses        : {}", p.license);
            println!(
                "Groups          : {}",
                if groups.is_empty() {
                    "None".into()
                } else {
                    groups.join(" ")
                }
            );
            println!(
                "Provides        : {}",
                if p.provides.is_empty() {
                    "None".into()
                } else {
                    p.provides.join(" ")
                }
            );
            println!(
                "Depends On      : {}",
                if p.depends.is_empty() {
                    "None".into()
                } else {
                    p.depends.join(" ")
                }
            );
            println!(
                "Optional Deps   : {}",
                if p.opt_depends.is_empty() {
                    "None".into()
                } else {
                    p.opt_depends.join(" ")
                }
            );
            println!(
                "Required By     : {}",
                if req.is_empty() {
                    "None".into()
                } else {
                    req.join(" ")
                }
            );
            println!("Optional For    : None");
            println!(
                "Conflicts With  : {}",
                if p.conflicts.is_empty() {
                    "None".into()
                } else {
                    p.conflicts.join(" ")
                }
            );
            println!(
                "Replaces        : {}",
                if p.replaces.is_empty() {
                    "None".into()
                } else {
                    p.replaces.join(" ")
                }
            );
            println!(
                "Installed Size  : {:.2} MiB",
                p.installed_size as f64 / 1_048_576.0
            );
            println!("Packager        : SigmaOS");
            println!("Build Date      : {}", p.build_date);
            println!(
                "Install Reason  : {}",
                match p.install_reason {
                    InstallReason::Install => "Explicitly installed",
                    InstallReason::Depend => "Installed as a dependency for another package",
                }
            );
            println!(
                "Install Script  : {}",
                if has_script { "Yes" } else { "No" }
            );
        }
        // pacman -W: query a package archive file directly
        "pkgfile" => {
            let mut files = false;
            let mut archive: Option<std::path::PathBuf> = None;
            for a in &args[2..] {
                match a.as_str() {
                    "--files" | "-l" => files = true,
                    _ => archive = Some(std::path::PathBuf::from(a)),
                }
            }
            let Some(archive) = archive else {
                eprintln!("pkgfile: missing package archive");
                process::exit(2);
            };
            let pkg = sigmaos_pacman::pkgfile::load_package_archive(&archive)
                .map_err(|e| format!("{}: {}", archive.display(), e))?;
            if files {
                for f in &pkg.files {
                    println!("{}", f.path.display());
                }
            } else {
                println!("Name            : {}", pkg.name);
                println!("Version         : {}", pkg.version);
                if !pkg.description.is_empty() {
                    println!("Description     : {}", pkg.description);
                }
                println!("Architecture    : {}", pkg.arch);
                println!("Installed Size  : {}", pkg.installed_size);
                if pkg.build_date != 0 {
                    println!("Build Date      : {}", pkg.build_date);
                }
                if !pkg.depends.is_empty() {
                    println!("Depends On      : {}", pkg.depends.join(" "));
                }
                println!("Files           : {}", pkg.files.len());
            }
        }
        _ => usage(),
    }
    Ok(())
}

fn print_issues(pkg: &str, issues: &[FileIssue]) {
    if issues.is_empty() {
        println!("{}: OK", pkg);
        return;
    }
    for i in issues {
        match i {
            FileIssue::Missing(path) => println!("{}: missing {}", pkg, path.display()),
            FileIssue::SizeMismatch { path, .. } => {
                println!("{}: size mismatch {}", pkg, path.display())
            }
        }
    }
}
