# SigmaOS-pacman — Status, Connections & AI Agent Development Rules

> **Last Inspected:** 2026-12-08 | **Component ID:** `sigmaos-pacman` | **License:** `GPL-3.0-or-later`

## 1. Current Working Status

- **Description:** Universal Pacman wrapper for SigmaOS. Delegates to the system's pacman while tracking installs in the SigmaOS solver DB. Supports install, remove, and search actions. Generates /etc/pacman.d/sigmaos.conf with core/extra mirrors if needed.
- **Working State:** **Implemented & Tested**
- **Component Metadata:** Name `sigmaos-pacman` · Version `1.0.0` · Kind `package_manager` · Category `sigmaos`
- **Declared Maturity:** `Stable` | **Active Registry (`COMPONENTS-ACTIVE.toml`):** No
- **Test Evidence:** Wrapper scripts tested on target distro
- **Next Milestone:** Integration with sigmaos-pm dispatcher
- **Primary Language & Build:** `Rust` (`Cargo.toml`)
- **Codebase Footprint:** 17 source file(s), 5511 non-empty LOC, 1 dedicated test file(s), Unit/Inline Tests: Yes
- **Rust Safety Guard:** Yes (`#![forbid(unsafe_code)]` present)
- **Cargo Crates:** `anyhow`, `serde`, `serde_json`, `tempfile`
- **CI Workflows:** `ci.yml`, `component-ci.yml`, `repository-hygiene.yml`, `rust-validation.yml`
- **Git State:** Branch `main` · Remote `https://github.com/AaryanSinghChauhan09/SigmaOS-pacman.git` · Last Commit: `092654e (2026-12-07) ci: add least-privilege permissions (contents: read)` · Dirty Paths: 2

## 2. Connection Status (SigmaOS Fleet Interconnectivity)

- **Provides:** package_manager
- **Consolidation / Suite Status:** Consolidated into suite `alpm` (`SigmaOS-packages`)
- **Fleet Control Plane (`SigmaOS`):** `tools-sigmaos.sh` Present · `AGENTS.md` Present · `COMPONENTS.toml` Registered
- **GitHub Wiki Staging (`wiki/`):** Present (WARNING: contains unreplaced `$comp` placeholder)
- **Reverse Dependents (18):** `SigmaOS-aurutils`, `SigmaOS-checkupdates`, `SigmaOS-debtap`, `SigmaOS-downgrade`, `SigmaOS-expac`, `SigmaOS-paccache`, `SigmaOS-pacdiff`, `SigmaOS-paclist`, `SigmaOS-pacman-contrib`, `SigmaOS-pacman-key`, `SigmaOS-pacsearch`, `SigmaOS-pkgfile`, `SigmaOS-pkgstats`, `SigmaOS-reflector`, `SigmaOS-repo-add` *(+3 more)*
- **Declared Dependencies (1, 0 unresolved):**
- `SigmaOS-system` -> Resolved to sibling `SigmaOS-system` (Maturity: `Implemented`, LOC: 535)

## 3. AI Agent Rules for Future Development

### 3.1 Core SigmaOS Engineering Rules (Mandatory)

- **No Demo & No Stub:** Every scaffold or placeholder must be upgraded to real, tested, production-ready code. Never leave `todo!()`, `unimplemented!()`, or dummy outputs.
- **SigmaOS Identity Only:** Shipped code, comments, UI strings, and docs must carry SigmaOS identity only — never reference upstream/external project names in shipped code or UI.
- **Verification Gate:** Before marking any change done:
  - Enforce `#![forbid(unsafe_code)]` in crate root (`src/lib.rs` / `src/main.rs`).
  - Run `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo build`, and `cargo test`.
- **Testing Standard (AAA + FIRST):** Write Fast, Isolated, Repeatable, Self-Validating, Timely tests using Arrange-Act-Assert, including deterministic failure-path tests.
- **Security & Git Hygiene:** Single `main` branch (feature branches only for tested work, merged after tests pass). Never commit secrets/keys/tokens; use env vars or SigmaOS secret manager. Maintain `GPL-3.0-or-later` licensing and SOLID/DRY/KISS/YAGNI principles.
- **Registry Sync:** Keep `COMPONENT.toml` truthful and run `make verify` in `SigmaOS` when changing `[contract]` `provides` or `depends_on`.

### 3.2 Domain-Specific Rules (Package Management, Build Systems & ISO/Installer)

Architectural and reliability patterns inspired by mature open-source components in this domain:

- **Comparable Open-Source Inspirations:** pacman & libalpm (atomic package transactions & lockfiles); Nix & Cargo (reproducible, content-addressed build graphs); archiso & Calamares (live-ISO pipelines & defensive installers).

- Guard all destructive disk/package operations behind explicit `--dry-run` / confirmation checks and transaction lockfiles.
- Verify cryptographic signatures/checksums before extracting or installing artifacts; fail closed on mismatch.
- Keep builds reproducible and chroot-clean without relying on host-mutable global state.
- Validate shell pipelines with `bash -n`, `set -euo pipefail`, and QEMU/container smoke tests where applicable.

## 4. Future Development Plan (Open-Source Inspired Roadmap)

### 4.1 Immediate Actions (Stabilize & Verify)

- [ ] Replace `$comp` template placeholders in `wiki/` and sync to the SigmaOS GitHub Wiki.
- [ ] Deliver declared next milestone: Integration with sigmaos-pm dispatcher.

### 4.2 Architecture & Feature Roadmap (Package Management, Build Systems & ISO/Installer)

1. Implement atomic, lockfile-guarded transactions with pre/post-transaction hooks and rollback snapshots (pacman/Nix pattern).
2. Enforce cryptographic signature + SHA-256/BLAKE3 manifest verification across all build and install pipelines.
3. Wire reproducible chroot/container builds and QEMU boot/install smoke tests into CI.

### 4.3 Debian-Track Readiness (Debian/Mint-style stability)

This component wraps Arch `pacman`; the Debian track uses `apt`/`dpkg` instead:

1. **Track dispatch** — `SigmaOS-pm` selects the native backend per host (`apt` on Debian trixie, `pacman` on Arch). Keep `sigmaos-pacman`'s solver-DB tracking semantics aligned with `SigmaOS-apt`/`SigmaOS-dpkg` so install records are portable across tracks.
2. **Debian coexistence** — the Debian live image does not ship pacman; do not add hard pacman dependencies to shared code paths. Dual-track wrappers should degrade gracefully (probe backend, fall back via `sigmaos-pm`).
3. **Parity upkeep** — mirror DB/lockfile/transaction semantics against Debian `apt`/`dpkg` behavior (atomic dpkg transactions, `apt` solver marks) where the SigmaOS solver DB records installs; document divergences in `wiki/`.

<!-- sigmaos-whats-next:begin -->

## What's next

- **Declared maturity:** `Stable`
- **Next milestone:** Integration with sigmaos-pm dispatcher
- **Test evidence:** Wrapper scripts tested on target distro
- Declared next milestone: Integration with sigmaos-pm dispatcher
- Regression-watch: keep parity audits green, respond to fleet issues, and document behavior changes in `wiki/`.
- Agent entry points: `AGENTS.md` (rules), `STATUS.md` (current state + fleet connections), `COMPONENT.toml` (contract), `wiki/` (full docs).

<!-- sigmaos-whats-next:end -->
