//! Shared by the three RustySteel GG processes: settings, logging and the named pipe protocol.
pub mod clips;
pub mod config;
pub mod games;
pub mod hotkey;
pub mod ipc;
pub mod logging;
pub mod single;

use std::path::PathBuf;

/// Suffix that keeps a test run apart from the installed app (pipe, mutex, autostart entry).
pub fn instance() -> String {
    std::env::var("RUSTYSTEEL_INSTANCE").map(|v| format!("-{v}")).unwrap_or_default()
}

/// `%APPDATA%\RustySteelGG`, or `RUSTYSTEEL_DATA` when set.
pub fn data_dir() -> PathBuf {
    std::env::var_os("RUSTYSTEEL_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("RustySteelGG"))
}
