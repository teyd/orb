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

/// Canonical, locale-independent case folding shared by SQLite and offline search.
pub fn fold_search(text: &str) -> String {
    use caseless::Caseless;
    use unicode_normalization::UnicodeNormalization;
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.nfd().default_case_fold().nfc().collect()
}
