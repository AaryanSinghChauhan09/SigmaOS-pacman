# AGENTS — SigmaOS-pacman

SigmaOS component: **SigmaOS-pacman**.

Automated agents working on this component must:
- Maintain `#![forbid(unsafe_code)]` where applicable (except low-level kernel/MM/driver modules).
- Keep all code and documentation SigmaOS-native (no foreign distro references).
- Run `cargo test --offline --lib` before committing (for `#![no_std]` kernel crates).
- Keep `COMPONENT.toml`, `README.md` (`## See Also`), and `tools-sigmaos.sh` up to date.
