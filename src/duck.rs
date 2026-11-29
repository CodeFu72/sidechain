//! Sidechain ducking: is another app making sound right now? Checked twice a second through
//! PipeWire's Pulse layer, only while the Duck unit is patched in.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub struct Duck {
    /// On only while ducking is patched in and Sidechain is playing; the watcher sleeps otherwise.
    pub enabled: crate::gate::Gate,
    pub others: AtomicBool,
}

/// Any playing stream that isn't Sidechain's own?
pub fn others_playing(pactl_json: &str) -> bool {
    let Ok(streams) = serde_json::from_str::<Vec<serde_json::Value>>(pactl_json) else { return false };
    streams.iter().any(|s| {
        let name = s["properties"]["application.name"].as_str().unwrap_or("");
        s["corked"].as_bool() == Some(false) && s["mute"].as_bool() != Some(true) && !name.starts_with("sidechain-")
    })
}

pub fn watch() -> Arc<Duck> {
    let duck = Arc::new(Duck { enabled: crate::gate::Gate::default(), others: AtomicBool::new(false) });
    let d = duck.clone();
    std::thread::spawn(move || loop {
        if !d.enabled.is_on() {
            d.others.store(false, Ordering::Relaxed);
            d.enabled.wait_on();
        }
        std::thread::sleep(Duration::from_millis(500));
        let out = Command::new("pactl").args(["-f", "json", "list", "sink-inputs"]).stderr(Stdio::null()).output();
        let playing = out.map(|o| others_playing(&String::from_utf8_lossy(&o.stdout))).unwrap_or(false);
        d.others.store(playing, Ordering::Relaxed);
    });
    duck
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_other_apps_that_are_playing_count() {
        let ours = r#"[{"corked":false,"properties":{"application.name":"sidechain-123"}}]"#;
        let paused = r#"[{"corked":true,"properties":{"application.name":"Chromium"}}]"#;
        let call = r#"[{"corked":false,"properties":{"application.name":"Chromium"}}]"#;
        let muted = r#"[{"corked":false,"mute":true,"properties":{"application.name":"Chromium"}}]"#;
        assert!(!others_playing(muted), "a muted tab doesn't duck the music");
        assert!(!others_playing(ours));
        assert!(!others_playing(paused));
        assert!(others_playing(call));
        assert!(!others_playing("nonsense"));
    }
}
