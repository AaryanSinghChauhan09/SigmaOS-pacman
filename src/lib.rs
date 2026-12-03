// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS pacman — native package manager engine and CLI.
//!
//! [`pacman::Pacman`] is the full engine: pacman.conf repository loading,
//! sync-db/files-db syncing, ALPM-style dependency solving, localdb
//! persistence, install reasons, file-integrity verification, orphan
//! detection, and local `.pkg.tar.*` archive loading (`pacman -U`).

#![forbid(unsafe_code)]

pub mod aur;
pub mod config;
pub mod database;
pub mod dependency;
pub mod group;
pub mod hook;
pub mod package;
pub mod pacman;
pub mod pkgfile;
pub mod printfmt;
pub mod repository;
pub mod solver;
pub mod transaction;
