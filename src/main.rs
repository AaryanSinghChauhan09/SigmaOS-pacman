// SPDX-License-Identifier: GPL-3.0-or-later
use sigmaos_pacman::PacmanManager;
use std::path::PathBuf;
use std::process;

fn state_path() -> PathBuf {
    dirs::state_dir()
        .map(|p| p.join("sigmaos/pacman.json"))
        .unwrap_or_else(|| PathBuf::from("/var/lib/sigmaos/pacman.json"))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: {} <command> [args]", args[0]);
        eprintln!("Commands: install, remove, search, update, sync, info, list, files, foreign, native, clean");
        process::exit(1);
    }

    let mut mgr = PacmanManager::new(state_path())?;

    match args[1].as_str() {
        "install" => {
            if args.len() < 3 {
                eprintln!("Usage: {} install <package>...", args[0]);
                process::exit(1);
            }
            let pkgs: Vec<String> = args[2..].to_vec();
            println!("Installing: {}", pkgs.join(" "));
            mgr.install(&pkgs)?;
            mgr.save()?;
            println!("Installed");
        }
        "remove" => {
            if args.len() < 3 {
                eprintln!("Usage: {} remove <package>...", args[0]);
                process::exit(1);
            }
            let pkgs: Vec<String> = args[2..].to_vec();
            mgr.remove(&pkgs)?;
            mgr.save()?;
            println!("Removed");
        }
        "search" => {
            if args.len() < 3 {
                eprintln!("Usage: {} search <query>", args[0]);
                process::exit(1);
            }
            print!("{}", mgr.search(&args[2])?);
        }
        "update" => {
            mgr.update()?;
            println!("Updated");
        }
        "sync" => {
            mgr.sync()?;
            println!("Synced");
        }
        "info" => {
            if args.len() < 3 {
                eprintln!("Usage: {} info <package>", args[0]);
                process::exit(1);
            }
            print!("{}", mgr.info(&args[2])?);
        }
        "list" => {
            let q = args.get(2).map(|s| s.as_str());
            print!("{}", mgr.list(q)?);
        }
        "files" => {
            if args.len() < 3 {
                eprintln!("Usage: {} files <package>", args[0]);
                process::exit(1);
            }
            print!("{}", mgr.files(&args[2])?);
        }
        "foreign" => {
            print!("{}", mgr.foreign()?);
        }
        "native" => {
            print!("{}", mgr.native()?);
        }
        "clean" => {
            mgr.clean()?;
            println!("Cleaned");
        }
        _ => {
            eprintln!("Unknown command: {}", args[1]);
            process::exit(1);
        }
    }
    Ok(())
}
