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
```

## Integration

This component is invoked by the SigmaOS package manager dispatcher (`sigmaos-pm`) when the package manager format is set to `arch-pkg` in `system.toml`.

## Component Metadata

- `kind`: package_manager
- `format`: source
- `tier`: 1
- `stability`: active

## See Also

- [SigmaOS-pkg-core](https://github.com/AaryanSinghChauhan09/SigmaOS-pkg-core) — Core package management logic
- [SigmaOS-system-profile](https://github.com/AaryanSinghChauhan09/SigmaOS-system-profile) — Declarative system configuration
