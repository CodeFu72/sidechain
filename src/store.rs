//! Small settings file: volume, EQ, panel width, where the YouTube login lives and where artist notes go.

use crate::logic::Track;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub volume: f64,
    pub eq: [f64; 6],
    pub cookie_source: String,
    pub panel_share: f64,
    /// Folder for Artist Info notes; empty means the data folder's `artists/`.
    pub artists_dir: String,
    /// "youtube", "radio", "remote", or "" until first-run setup is done.
    pub source: String,
    /// Remote mode's player (MPRIS name without the prefix); empty means whatever's playing.
    pub remote_player: String,
    /// Artist Info: "auto" (Claude Code if installed, else Wikipedia), "claude" or "wikipedia".
    pub info_source: String,
    /// The rear-panel effects patch as the page keeps it: cables, knob values, the chain they make
    /// and whether ducking is patched in.
    pub fx: serde_json::Value,
    /// The front rack as the page keeps it: unit order, hidden units, faceplate colors.
    pub rack: serde_json::Value,
    /// Saved patches by name: EQ, effects and rack layout.
    pub patches: serde_json::Value,
    /// MIDI controller mappings: "cc:1:7" or "note:10:36" to a knob or button on the rack.
    pub midi: serde_json::Value,
    /// Slide out on its own when you step away (off: only the music button opens it).
    pub idle_slide: bool,
    /// How long "stepped away" is, in seconds (30 or more).
    pub idle_secs: f64,
    /// BYPASS: play the track as mixed (EQ, effects, speed and ducking off; their settings kept).
    pub bypass: bool,
    /// Starred radio stations, as the page keeps them.
    pub radio_favorites: serde_json::Value,
    /// The station playing last, to start again in radio mode.
    pub last_station: Option<crate::logic::Station>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { volume: 70.0, eq: [0.0; 6], cookie_source: String::new(), panel_share: 0.32, artists_dir: String::new(), source: String::new(), remote_player: String::new(), info_source: "auto".into(), fx: serde_json::Value::Null, rack: serde_json::Value::Null, patches: serde_json::Value::Null, midi: serde_json::Value::Null, idle_slide: false, idle_secs: 120.0, bypass: false, radio_favorites: serde_json::Value::Null, last_station: None }
    }
}

/// ~/.local/share/sidechain (or under XDG_DATA_HOME).
pub fn data_dir() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME").ok().filter(|d| !d.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    base.join("sidechain")
}

fn path() -> PathBuf {
    data_dir().join("settings.json")
}

/// Where Artist Info notes live.
pub fn artists_dir(settings: &Settings) -> PathBuf {
    if let Ok(dir) = std::env::var("SIDECHAIN_ARTISTS_DIR") {
        return PathBuf::from(dir);
    }
    let set = settings.artists_dir.trim();
    if set.is_empty() {
        return data_dir().join("artists");
    }
    match set.strip_prefix("~/") {
        Some(rest) => Path::new(&std::env::var("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(set),
    }
}

/// The last song link fetched ahead, so the next launch can start playing right away.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct ReadyLink {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub url: String,
}

pub fn save_ready(link: &ReadyLink) {
    if let Ok(text) = serde_json::to_string(link) {
        write_private(&path().with_file_name("ready.json"), &text);
    }
}

/// The saved link, only if YouTube says it's still good for at least ten more minutes.
pub fn load_ready(now_unix: u64) -> Option<ReadyLink> {
    let link: ReadyLink = serde_json::from_str(&std::fs::read_to_string(path().with_file_name("ready.json")).ok()?).ok()?;
    (link.url.starts_with("https://") && crate::logic::link_expires(&link.url)? > now_unix + 600).then_some(link)
}

/// Delete the saved link (used, expired, or the login or source changed).
pub fn forget_ready() {
    let _ = std::fs::remove_file(path().with_file_name("ready.json"));
}

fn liked_path() -> PathBuf {
    path().with_file_name("liked.json")
}

/// The Liked list from last time, so music starts without waiting for YouTube.
pub fn load_liked() -> Vec<Track> {
    parse_liked(&std::fs::read_to_string(liked_path()).unwrap_or_default())
}

pub fn save_liked(tracks: &[Track]) {
    if let Ok(text) = serde_json::to_string(tracks) {
        write_private(&liked_path(), &text);
    }
}

fn parse_liked(text: &str) -> Vec<Track> {
    serde_json::from_str(text).unwrap_or_default()
}

pub fn load() -> Settings {
    let mut s: Settings = std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // Only the browser logins setup can produce are allowed (the value ends up in yt-dlp's options).
    let browser = s.cookie_source.split('+').next().unwrap_or("").to_string();
    if !crate::deps::cookie_variants(&browser).contains(&s.cookie_source) {
        s.cookie_source.clear();
    }
    // Settings from before first-run setup existed already had a working YouTube login.
    if s.source.is_empty() && !s.cookie_source.is_empty() {
        s.source = "youtube".into();
    }
    s
}

/// Sidechain's folders are private to you (listening history and settings live there).
pub fn private_dir(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

/// Write a file only you can read, atomically.
pub fn write_private(p: &Path, text: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = p.parent() {
        private_dir(dir);
    }
    let tmp = p.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp); // a leftover temp file could have looser permissions
    let ok = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()));
    if ok.is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

pub fn save(s: &Settings) {
    let p = path();
    if let Some(dir) = p.parent() {
        private_dir(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(s) {
        write_private(&p, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_liked_list_reads_back_and_junk_is_empty() {
        let t = vec![Track { id: "abc".into(), title: "Tank!".into(), stream: None }];
        assert_eq!(parse_liked(&serde_json::to_string(&t).unwrap()), t);
        assert!(parse_liked("not json").is_empty());
        assert!(parse_liked("").is_empty());
    }
}
