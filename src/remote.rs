//! Remote mode: drive a music player that's already running (Spotify, Tidal, a browser tab…) over
//! MPRIS, the standard Linux media-player D-Bus interface. Reading happens on a background thread
//! and only while the rack is out; commands are sent without waiting.

use gtk4::gio;
use gtk4::glib::{self, prelude::*};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Default, Clone)]
pub struct Status {
    pub title: String,
    pub artist: String,
    pub art: String,
    pub pos: f64,
    pub dur: f64,
    pub paused: bool,
    pub player: String,
    pub found: bool,
}

pub struct Remote {
    conn: Option<gio::DBusConnection>,
    /// The chosen player's bus name without the MPRIS prefix; empty means "whatever's playing".
    pub target: Mutex<String>,
    pub active: AtomicBool,
    pub watching: AtomicBool,
    pub status: Mutex<Status>,
    running: crate::gate::Gate,
    /// The bus name actually being driven right now.
    current: Mutex<String>,
}

impl Remote {
    pub fn start(target: &str, active: bool) -> Arc<Remote> {
        let conn = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).ok();
        let remote = Arc::new(Remote {
            conn,
            target: Mutex::new(target.to_string()),
            active: AtomicBool::new(active),
            watching: AtomicBool::new(false),
            status: Mutex::new(Status::default()),
            running: crate::gate::Gate::default(),
            current: Mutex::new(String::new()),
        });
        let r = remote.clone();
        std::thread::spawn(move || loop {
            r.running.wait_on(); // asleep unless Remote mode is on and the rack is out
            std::thread::sleep(Duration::from_millis(700));
            if r.active.load(Ordering::Relaxed) && r.watching.load(Ordering::Relaxed) {
                r.poll();
            }
        });
        remote
    }

    /// Remote mode on or off.
    pub fn set_active(&self, on: bool) {
        self.active.store(on, Ordering::Relaxed);
        self.running.set(on && self.watching.load(Ordering::Relaxed));
    }

    /// The rack is out (so the deck needs fresh status) or not.
    pub fn set_watching(&self, on: bool) {
        self.watching.store(on, Ordering::Relaxed);
        self.running.set(on && self.active.load(Ordering::Relaxed));
    }

    fn get(&self, bus: &str, iface: &str, prop: &str) -> Option<glib::Variant> {
        let conn = self.conn.as_ref()?;
        let reply = conn
            .call_sync(Some(bus), PATH, "org.freedesktop.DBus.Properties", "Get", Some(&(iface, prop).to_variant()),
                Some(glib::VariantTy::new("(v)").ok()?), gio::DBusCallFlags::NONE, 600, None::<&gio::Cancellable>)
            .ok()?;
        reply.child_value(0).as_variant()
    }

    /// Players on the bus, as (name without prefix, label).
    pub fn players(&self) -> Vec<(String, String)> {
        let Some(conn) = self.conn.as_ref() else { return Vec::new() };
        let Ok(reply) = conn.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames",
            None, Some(glib::VariantTy::new("(as)").unwrap()), gio::DBusCallFlags::NONE, 600, None::<&gio::Cancellable>) else { return Vec::new() };
        let names: Vec<String> = reply.child_value(0).get().unwrap_or_default();
        let mut out: Vec<(String, String)> = names
            .into_iter()
            .filter_map(|n| n.strip_prefix(PREFIX).map(str::to_string))
            // Sidechain's own mpv (and any other copy of Sidechain) is never a remote.
            .filter(|n| !n.contains("sidechain-"))
            .map(|short| {
                let label = self.get(&format!("{PREFIX}{short}"), "org.mpris.MediaPlayer2", "Identity")
                    .and_then(|v| v.get::<String>())
                    .unwrap_or_else(|| short.split('.').next().unwrap_or(&short).to_string());
                (short, label)
            })
            .collect();
        out.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        out
    }

    /// The bus name to drive: the chosen player, or the one that's playing, or the first one.
    fn pick(&self) -> Option<String> {
        let target = self.target.lock().ok()?.clone();
        let players = self.players();
        if !target.is_empty() {
            return players.iter().find(|(n, _)| *n == target || n.starts_with(&format!("{target}."))).map(|(n, _)| format!("{PREFIX}{n}"));
        }
        let playing = players.iter().find(|(n, _)| {
            self.get(&format!("{PREFIX}{n}"), PLAYER, "PlaybackStatus").and_then(|v| v.get::<String>()).as_deref() == Some("Playing")
        });
        playing.or(players.first()).map(|(n, _)| format!("{PREFIX}{n}"))
    }

    fn poll(&self) {
        let Some(bus) = self.pick() else {
            if let Ok(mut s) = self.status.lock() {
                *s = Status::default();
            }
            return;
        };
        let meta = self.get(&bus, PLAYER, "Metadata").map(|m| glib::VariantDict::new(Some(&m)));
        let text = |key: &str| meta.as_ref().and_then(|m| m.lookup_value(key, None)).and_then(|v| v.get::<String>()).unwrap_or_default();
        let artists = meta.as_ref().and_then(|m| m.lookup_value("xesam:artist", None)).and_then(|v| v.get::<Vec<String>>()).unwrap_or_default();
        let length = meta.as_ref().and_then(|m| m.lookup_value("mpris:length", None))
            .and_then(|v| v.get::<i64>().or_else(|| v.get::<u64>().map(|u| u as i64))).unwrap_or(0);
        let state = self.get(&bus, PLAYER, "PlaybackStatus").and_then(|v| v.get::<String>()).unwrap_or_default();
        let pos = self.get(&bus, PLAYER, "Position").and_then(|v| v.get::<i64>()).unwrap_or(0);
        let label = self.get(&bus, "org.mpris.MediaPlayer2", "Identity").and_then(|v| v.get::<String>()).unwrap_or_default();
        let art = text("mpris:artUrl");
        if let Ok(mut cur) = self.current.lock() {
            *cur = bus;
        }
        if let Ok(mut s) = self.status.lock() {
            *s = Status {
                title: text("xesam:title"),
                artist: artists.join(", "),
                art: if art.starts_with("https://") || art.starts_with("http://") { art } else { String::new() },
                pos: pos as f64 / 1e6,
                dur: length as f64 / 1e6,
                paused: state != "Playing",
                player: label,
                found: true,
            };
        }
    }

    fn send(&self, method: &str, args: Option<glib::Variant>) {
        let (Some(conn), Ok(bus)) = (self.conn.as_ref(), self.current.lock().map(|c| c.clone())) else { return };
        if bus.is_empty() {
            return;
        }
        conn.call(Some(&bus), PATH, PLAYER, method, args.as_ref(), None, gio::DBusCallFlags::NONE, 1000, None::<&gio::Cancellable>, |_| {});
    }

    pub fn toggle(&self) {
        self.send("PlayPause", None);
    }
    pub fn next(&self) {
        self.send("Next", None);
    }
    pub fn previous(&self) {
        self.send("Previous", None);
    }
    /// Jump to a time, as an offset from where the player last said it was.
    pub fn seek(&self, seconds: f64) {
        let now = self.status.lock().map(|s| s.pos).unwrap_or(0.0);
        self.send("Seek", Some(((((seconds - now) * 1e6) as i64),).to_variant()));
    }
    pub fn set_volume(&self, fraction: f64) {
        let (Some(conn), Ok(bus)) = (self.conn.as_ref(), self.current.lock().map(|c| c.clone())) else { return };
        if bus.is_empty() {
            return;
        }
        let args = (PLAYER, "Volume", fraction.clamp(0.0, 1.0).to_variant()).to_variant();
        conn.call(Some(&bus), PATH, "org.freedesktop.DBus.Properties", "Set", Some(&args), None, gio::DBusCallFlags::NONE, 1000, None::<&gio::Cancellable>, |_| {});
    }
}
