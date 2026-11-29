//! The running Omarchy theme's colors, for the rack's LEDs and displays.

use std::path::PathBuf;

fn colors_file() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state/omarchy/current/theme/colors.toml")
}

/// Accent, LCD background and LCD text, read fresh each call; sensible amber hardware colors when
/// the theme file is missing.
pub fn current() -> serde_json::Value {
    let text = std::fs::read_to_string(colors_file()).unwrap_or_default();
    let get = |key: &str, fallback: &str| crate::logic::toml_color(&text, key).unwrap_or_else(|| fallback.to_string());
    serde_json::json!({
        "--led": get("accent", "#ffb238"),
        "--led2": get("magenta", "#ff5f8a"),
        "--lcd": get("darker_background", "#070a08"),
        "--lcdtext": get("bright_foreground", "#e9ffe6"),
        "--ok": get("green", "#7de38a"),
        "--warn": get("red", "#ff5a4f"),
    })
}
