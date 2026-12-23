# SigmaOS Pacman Wrapper

> Part of [SigmaOS](https://github.com/AaryanSinghChauhan09) — a modular, rolling-release operating system.

## Overview

SigmaOS-compatible wrapper for the Arch Linux pacman package manager. Delegates to the system's pacman while tracking installations in the SigmaOS solver database. Generates `/etc/pacman.d/sigmaos.conf` with core/extra mirrors when needed.

## Usage

```bash
# Install a package
sigmaos-pacman install <package>

# Remove a package
sigmaos-pacman remove <package>

# Search for a package
sigmaos-pacman search <query>

# Update system
sigmaos-pacman update

# Show package info
sigmaos-pacman info <package>

# List installed packages
sigmaos-pacman list [query]

# Check system consistency
sigmaos-pacman check [package]

# List package files
sigmaos-pacman files <package>

# List foreign (AUR) packages
sigmaos-pacman foreign

# List native (repository) packages
sigmaos-pacman native

# Clean package cache
sigmaos-pacman clean

# Sync package databases
sigmaos-pacman sync

# List pending updates from synced databases
sigmaos-pacman checkupdates

# List packages installed as dependencies
sigmaos-pacman deps

# List explicitly-installed packages
sigmaos-pacman explicit

# List orphaned dependencies
sigmaos-pacman orphans

# Mark a package's install reason (install|depend)
sigmaos-pacman reason <package> <install|depend>

# Find which package owns a file (syncs file databases first)
sigmaos-pacman owns <path>

# Inspect a package archive (.pkg.tar.*); --files lists contents
sigmaos-pacman pkgfile [--files] <archive>

# Verify installed package file integrity
sigmaos-pacman verify [package]

# Show installed package info (pacman -Qi style)
sigmaos-pacman qi <package>

# Check whether a package is installed (pacman -Q style)
sigmaos-pacman installed <package>
```

Install/remove accept `--needed`, `--downloadonly`, `--asdeps`,
`--asexplicit`, and `--root <dir>`; `list`, `explicit`, `deps`, and
`orphans` accept pacman-style `--print` format strings. `syncfiles`
refreshes the file databases used by `owns`, `groups`/`group` manage
package groups, and `removedeps` removes a package plus its unneeded
dependencies.

## Integration

This component is invoked by the SigmaOS package manager dispatcher (`sigmaos-pm`) when the package manager format is set to `arch-pkg` in `system.toml`.

## Component Metadata

- `kind`: package_manager
- `format`: source
- `tier`: 1
- `stability`: active

## What's next

- Declared next milestone: Integration with sigmaos-pm dispatcher
- Regression-watch: keep parity audits green, respond to fleet issues, and document behavior changes in `wiki/`.
- Agent entry points: `AGENTS.md` (rules), `STATUS.md` (current state + fleet connections), `COMPONENT.toml` (contract), `wiki/` (full docs).

## See Also

- [SigmaOS-pkg-core](https://github.com/AaryanSinghChauhan09/SigmaOS-pkg-core) — Core package management logic
- [SigmaOS-system-profile](https://github.com/AaryanSinghChauhan09/SigmaOS-system-profile) — Declarative system configuration
