//! Orb — Native Windows Valorant companion application.

pub mod config;
pub mod dev_capture;
pub mod dev_seed;
pub mod diagnostics;
pub mod filter;
pub mod models;
pub mod platform;
pub mod riot;
pub mod runtime;
pub mod storage;
pub mod tray;
pub mod ui;
pub mod updater;

pub mod migration;
pub const APP_NAME: &str = "Orb";
