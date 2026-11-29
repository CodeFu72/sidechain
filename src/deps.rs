//! What's installed: the programs Sidechain leans on, and the browsers a YouTube login can come from.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Is a program on PATH?
pub fn have(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            let p = dir.join(program);
            std::fs::metadata(&p).is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0)
        })
    })
}

/// The JavaScript runtime yt-dlp should use for YouTube, if there is one.
pub fn js_runtime() -> Option<&'static str> {
    static FOUND: OnceLock<Option<&'static str>> = OnceLock::new();
    *FOUND.get_or_init(|| ["deno", "node", "bun"].into_iter().find(|r| have(r)))
}

/// Everything the setup unit shows on its power check.
pub fn report() -> serde_json::Value {
    serde_json::json!({
        "mpv": have("mpv"),
        "ytdlp": have("yt-dlp"),
        "js": js_runtime().unwrap_or(""),
        "claude": have("claude"),
        "curl": have("curl"),
    })
}

/// yt-dlp's browser names, with where each keeps its profile and a label for people.
const BROWSERS: &[(&str, &str, &[&str])] = &[
    ("chromium", "Chromium", &[".config/chromium"]),
    ("chrome", "Google Chrome", &[".config/google-chrome"]),
    ("brave", "Brave", &[".config/BraveSoftware/Brave-Browser"]),
    ("firefox", "Firefox", &[".mozilla/firefox", ".config/mozilla/firefox"]),
    ("vivaldi", "Vivaldi", &[".config/vivaldi"]),
    ("edge", "Microsoft Edge", &[".config/microsoft-edge"]),
    ("opera", "Opera", &[".config/opera"]),
];

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// Browsers with a profile on this machine.
pub fn browsers() -> Vec<serde_json::Value> {
    browsers_in(&home())
}

fn browsers_in(home: &Path) -> Vec<serde_json::Value> {
    BROWSERS
        .iter()
        .filter(|(_, _, dirs)| dirs.iter().any(|d| home.join(d).is_dir()))
        .map(|(id, label, _)| serde_json::json!({ "id": id, "label": label }))
        .collect()
}

/// The ways to read a browser's login, most likely first. Chromium-family browsers on Linux keep
/// their cookie key in a keyring, and which one varies by desktop.
pub fn cookie_variants(browser: &str) -> Vec<String> {
    if !BROWSERS.iter().any(|(id, _, _)| *id == browser) {
        return Vec::new();
    }
    if browser == "firefox" {
        return vec!["firefox".into()];
    }
    ["", "+gnomekeyring", "+kwallet6", "+basictext"].iter().map(|k| format!("{browser}{k}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_browsers_get_variants() {
        assert_eq!(cookie_variants("firefox"), vec!["firefox"]);
        assert_eq!(cookie_variants("chromium")[1], "chromium+gnomekeyring");
        assert!(cookie_variants("chromium; rm -rf /").is_empty());
    }

    #[test]
    fn browsers_are_found_by_their_profile_folders() {
        let dir = std::env::temp_dir().join(format!("sidechain-deps-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".config/BraveSoftware/Brave-Browser")).unwrap();
        let found = browsers_in(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["id"], "brave");
        let _ = std::fs::remove_dir_all(dir);
    }
}
