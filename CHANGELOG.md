# Changelog

## Unreleased

### Added

- pacman flag-style CLI compatibility (-S/-Q/-R/-D/-T/-F/-W/-U) (2026-12-04, `ba85432`)
- honor pacman.conf SigLevel for db and package signatures (2026-12-04, `162cb2c`)
- complete pacman -Qi field set (2026-12-04, `167b37a`)
- install --asdeps/--asexplicit, --help/--version (2026-12-04, `604e673`)
- verify package archive signatures on download (2026-12-04, `6d04163`)
- verify repo db signatures on sync (pacman SigLevel parity) (2026-12-04, `3810432`)
- conffile preservation — .pacsave on remove, .pacnew on upgrade (2026-12-04, `63b0d61`)
- 'qi' command — pacman -Qi-compatible installed info output (2026-12-03, `f4064d6`)
- 'Required By' reverse-dependency query (pacman -Qi parity) (2026-12-03, `e21620b`)
- add 'installed <pkg>' query (pacman -Q equivalent) (2026-12-03, `f9b94e7`)
- --print-format support for search and list (2026-12-03, `bdddf60`)
- add pacman -W equivalent (pkgfile archive inspection) (2026-12-03, `af10b07`)
- load pacman hook files and fire operation-level events (2026-12-03, `a4dee94`)
- execute .INSTALL package script hooks on install/upgrade/remove (2026-12-03, `28ba0e0`)
- install repo groups by name (pacman -S <group>) (2026-12-03, `f9319e8`)

### Fixed

- --help prints usage to stdout and exits 0 (2026-12-15, `c0364ce`)
- accept '--' end-of-options marker like pacman (2026-12-03, `0ddea00`)
- remove old payload files on package upgrade (2026-12-03, `7e8553c`)
- pacman -Rs removes orphaned deps, not reverse deps (2026-12-03, `4c2174a`)
- hooks actually execute + wildcard matching (2026-12-03, `e7692ba`)
- tilde pre-release ordering in solver vercmp (2026-12-03, `7059d2b`)
- '<' dep constraint parsed as <= in solver (2026-12-03, `fa7bc12`)

### Changed

- print Groups for repo packages (pacman -Si parity) (2026-12-07, `b9effb0`)
