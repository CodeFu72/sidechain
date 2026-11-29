//! Is the focused window fullscreen? Hyprland announces changes on its event socket, so Sidechain
//! listens instead of asking every few seconds. It asks hyprctl once at start and again only when
//! the focused window or workspace changes.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn ask() -> bool {
    std::process::Command::new("hyprctl")
        .args(["activewindow", "-j"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .is_some_and(|v| v["fullscreen"].as_i64().unwrap_or(0) > 0)
}

/// What a line from Hyprland's event socket means for "is something fullscreen": Some(state) when
/// it says so directly, None when the answer has to be asked for again.
pub fn event(line: &str) -> Option<Option<bool>> {
    let (name, data) = line.split_once(">>")?;
    match name {
        "fullscreen" => Some(Some(data.trim() == "1")),
        "activewindow" | "workspace" | "workspacev2" | "focusedmon" | "closewindow" => Some(None),
        _ => None,
    }
}

pub fn watch() -> Arc<AtomicBool> {
    let fullscreen = Arc::new(AtomicBool::new(ask()));
    let f = fullscreen.clone();
    std::thread::spawn(move || loop {
        let path = format!(
            "{}/hypr/{}/.socket2.sock",
            std::env::var("XDG_RUNTIME_DIR").unwrap_or_default(),
            std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default()
        );
        if let Ok(stream) = UnixStream::connect(&path) {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                match event(&line) {
                    Some(Some(state)) => f.store(state, Ordering::Relaxed),
                    Some(None) => f.store(ask(), Ordering::Relaxed),
                    None => {}
                }
            }
        }
        // Not on Hyprland, or it restarted: try again in a while.
        std::thread::sleep(Duration::from_secs(30));
    });
    fullscreen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_events_are_read() {
        assert_eq!(event("fullscreen>>1"), Some(Some(true)));
        assert_eq!(event("fullscreen>>0"), Some(Some(false)));
        assert_eq!(event("workspace>>3"), Some(None));
        assert_eq!(event("openlayer>>sidechain-panel"), None);
        assert_eq!(event("garbage"), None);
    }
}
