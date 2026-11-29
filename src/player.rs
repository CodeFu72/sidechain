//! mpv running behind the scenes, driven over its JSON socket.

use crate::logic::Track;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default, Clone)]
pub struct Status {
    pub title: String,
    pub artist: String,
    pub pos: f64,
    pub dur: f64,
    pub id: String,
    pub paused: bool,
    pub idle: bool,
    /// Position in mpv's playlist (-1 when nothing is loaded).
    pub index: i64,
    pub path: String,
}

pub struct Player {
    child: Mutex<Option<Child>>,
    /// None when mpv couldn't start: the rack still opens so setup can say what's missing.
    out: Mutex<Option<UnixStream>>,
    pub status: Arc<Mutex<Status>>,
    socket: String,
    pub client_name: String,
    /// The tracks in mpv's playlist, in mpv's order, so Sidechain knows what's coming next.
    queue: Mutex<Vec<Track>>,
    /// Audio links fetched ahead of time: link -> (video id, artist).
    ready: Arc<Mutex<HashMap<String, (String, String)>>>,
}

impl Player {
    pub fn start(cookie_source: Option<&str>, volume: f64) -> Result<Player, String> {
        let runtime = std::env::var("XDG_RUNTIME_DIR").ok().filter(|d| !d.is_empty()).unwrap_or("/tmp".into());
        let socket = format!("{runtime}/sidechain-{}.sock", std::process::id());
        let raw = ytdl_options(cookie_source);
        let client_name = format!("sidechain-{}", std::process::id());
        let mut cmd = Command::new("mpv");
        cmd.args(["--no-video", "--idle=yes", "--no-terminal", "--ytdl-format=bestaudio/best", "--title=Sidechain"])
            .arg(format!("--input-ipc-server={socket}"))
            .arg(format!("--ytdl-raw-options={raw}"))
            .arg(format!("--volume={volume}"))
            .arg(format!("--audio-client-name={client_name}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(ao) = std::env::var("SIDECHAIN_AO") {
            cmd.arg(format!("--ao={ao}"));
        }
        // mpv goes away with Sidechain, even if Sidechain crashes.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let child = cmd.spawn().map_err(|e| format!("couldn't start mpv: {e}"))?;
        let mut stream = None;
        for _ in 0..50 {
            if let Ok(s) = UnixStream::connect(&socket) {
                stream = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let stream = stream.ok_or("mpv didn't open its control socket")?;
        let status = Arc::new(Mutex::new(Status::default()));
        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        let shared = status.clone();
        let ready: Arc<Mutex<HashMap<String, (String, String)>>> = Arc::default();
        let ready_for_events = ready.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    apply_event(&shared, &ready_for_events, &v);
                }
            }
        });
        let player = Player { child: Mutex::new(Some(child)), out: Mutex::new(Some(stream)), status, socket, client_name, queue: Mutex::default(), ready };
        for (id, name) in [(1, "media-title"), (2, "pause"), (3, "idle-active"), (4, "metadata"), (5, "time-pos"), (6, "duration"), (7, "path"), (8, "playlist-pos")] {
            player.send(json!(["observe_property", id, name]));
        }
        Ok(player)
    }

    pub fn send(&self, command: Value) {
        let line = json!({ "command": command }).to_string() + "\n";
        if let Ok(mut guard) = self.out.lock() {
            let Some(out) = guard.as_mut() else { return };
            let _ = out.write_all(line.as_bytes());
        }
    }

    /// A player with no mpv behind it (mpv missing or broken). Every command is a no-op.
    pub fn offline() -> Player {
        Player { child: Mutex::new(None), out: Mutex::new(None), status: Arc::default(), socket: String::new(), client_name: String::from("sidechain-offline"), queue: Mutex::default(), ready: Arc::default() }
    }

    /// Follow the playback position only while someone can see it (it updates many times a second).
    pub fn watch_time(&self, on: bool) {
        self.send(if on { json!(["observe_property", 5, "time-pos"]) } else { json!(["unobserve_property", 5]) });
    }

    /// Queue tracks and start at `start`, wrapping around so the whole list plays.
    pub fn play(&self, tracks: &[Track], start: usize, shuffle: bool) {
        if tracks.is_empty() {
            return;
        }
        let start = start.min(tracks.len() - 1);
        let mut order: Vec<&Track> = tracks[start..].iter().chain(tracks[..start].iter()).collect();
        if shuffle {
            // Shuffle here, so the first song mpv loads is the one that plays (no wasted fetch).
            shuffle_in_place(&mut order);
        }
        for (i, t) in order.iter().enumerate() {
            let flag = if i == 0 { "replace" } else { "append" };
            self.send(json!(["loadfile", format!("https://www.youtube.com/watch?v={}", t.id), flag]));
        }
        if let Ok(mut q) = self.queue.lock() {
            *q = order.into_iter().cloned().collect();
        }
        self.send(json!(["set_property", "pause", false]));
    }

    /// Start with a song whose link was saved last time (instant), then the rest shuffled.
    pub fn play_ready_first(&self, tracks: &[Track], first: &crate::store::ReadyLink) {
        let rest: Vec<Track> = tracks.iter().filter(|t| t.id != first.id).cloned().collect();
        if let Ok(mut r) = self.ready.lock() {
            r.insert(first.url.clone(), (first.id.clone(), first.artist.clone()));
        }
        self.send(json!({ "name": "loadfile", "url": first.url, "flags": "replace", "options": { "force-media-title": first.title } }));
        self.play_rest(&rest, true);
        if let Ok(mut q) = self.queue.lock() {
            q.insert(0, Track { id: first.id.clone(), title: first.title.clone() });
        }
        self.send(json!(["set_property", "pause", false]));
    }

    /// Append tracks after what's loaded (shuffled if asked), keeping the queue copy in step.
    fn play_rest(&self, tracks: &[Track], shuffle: bool) {
        let mut order: Vec<&Track> = tracks.iter().collect();
        if shuffle {
            shuffle_in_place(&mut order);
        }
        for t in &order {
            self.send(json!(["loadfile", format!("https://www.youtube.com/watch?v={}", t.id), "append"]));
        }
        if let Ok(mut q) = self.queue.lock() {
            *q = order.into_iter().cloned().collect();
        }
    }

    /// Play one track right away, keeping the rest of the queue after it.
    pub fn play_next(&self, track: &Track) {
        // "insert-next-play" only starts it when nothing is playing, so queue it next and skip to it.
        let (idle, index) = self.status.lock().map(|s| (s.idle, s.index)).unwrap_or((true, -1));
        if let Ok(mut q) = self.queue.lock() {
            if idle || index < 0 {
                q.push(track.clone());
            } else {
                let at = (index as usize + 1).min(q.len());
                q.insert(at, track.clone());
            }
        }
        self.send(json!(["loadfile", format!("https://www.youtube.com/watch?v={}", track.id), if idle { "append-play" } else { "insert-next" }]));
        if !idle {
            self.send(json!(["playlist-next", "force"]));
        }
        self.send(json!(["set_property", "pause", false]));
    }

    /// Use a newly connected login for everything played from here on.
    pub fn set_login(&self, cookie_source: &str) {
        self.send(json!(["set_property", "ytdl-raw-options", ytdl_options(Some(cookie_source))]));
    }

    pub fn pause(&self) {
        self.send(json!(["set_property", "pause", true]));
    }

    /// The track after the one playing, if there is one: (playlist position, track).
    pub fn up_next(&self) -> Option<(usize, Track)> {
        let index = self.status.lock().ok()?.index;
        if index < 0 {
            return None;
        }
        let at = index as usize + 1;
        self.queue.lock().ok()?.get(at).cloned().map(|t| (at, t))
    }

    /// Swap a fetched-ahead link into the playlist in place of the slow YouTube page link, if that
    /// slot still holds the same song and it's still up next.
    pub fn swap_in(&self, at: usize, id: &str, url: &str, title: &str, artist: &str) {
        let still_next = self.up_next().is_some_and(|(i, t)| i == at && t.id == id);
        if !still_next {
            return;
        }
        if let Ok(mut r) = self.ready.lock() {
            r.insert(url.to_string(), (id.to_string(), artist.to_string()));
        }
        self.send(json!({ "name": "loadfile", "url": url, "flags": "insert-at", "index": at, "options": { "force-media-title": title } }));
        self.send(json!(["playlist-remove", at + 1]));
    }

    pub fn toggle_pause(&self) {
        self.send(json!(["cycle", "pause"]));
    }
    pub fn next(&self) {
        self.send(json!(["playlist-next", "force"]));
    }
    pub fn previous(&self) {
        self.send(json!(["playlist-prev", "force"]));
    }
    pub fn set_volume(&self, volume: f64) {
        self.send(json!(["set_property", "volume", volume]));
    }
    pub fn seek(&self, seconds: f64) {
        self.send(json!(["seek", seconds, "absolute"]));
    }
    /// The whole audio filter chain (EQ and effects).
    pub fn set_filter(&self, filter: &str) {
        self.send(json!(["af", "set", filter]));
    }

    /// Playback speed with the pitch following it, like a record (Slowed / Nightcore).
    pub fn set_speed(&self, speed: f64) {
        self.send(json!(["set_property", "audio-pitch-correction", (speed - 1.0).abs() < 0.001]));
        self.send(json!(["set_property", "speed", speed]));
    }

    pub fn shutdown(&self) {
        self.send(json!(["quit"]));
        if let Ok(mut guard) = self.child.lock() {
            let Some(c) = guard.as_mut() else { return };
            std::thread::sleep(Duration::from_millis(150));
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// yt-dlp options for mpv: the login (if any) and the JavaScript runtime YouTube needs.
fn ytdl_options(cookie_source: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(source) = cookie_source.filter(|s| !s.is_empty()) {
        parts.push(format!("cookies-from-browser={source}"));
    }
    if let Some(js) = crate::deps::js_runtime() {
        parts.push(format!("js-runtimes={js}"));
    }
    parts.join(",")
}

fn shuffle_in_place<T>(items: &mut [T]) {
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.as_nanos() as u64) | 1;
    for i in (1..items.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        items.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}

fn apply_event(status: &Arc<Mutex<Status>>, ready: &Arc<Mutex<HashMap<String, (String, String)>>>, v: &Value) {
    if v["event"] != "property-change" {
        return;
    }
    let Ok(mut s) = status.lock() else { return };
    match v["name"].as_str() {
        Some("media-title") => s.title = v["data"].as_str().unwrap_or("").to_string(),
        Some("metadata") => {
            // A fetched-ahead link has no tags; keep the artist that came with it.
            let found = crate::logic::artist_from(&v["data"]);
            let fetched = ready.lock().map(|r| r.contains_key(&s.path) || r.contains_key(&format!("file://{}", s.path))).unwrap_or(false);
            if !found.is_empty() || !fetched {
                s.artist = found;
            }
        }
        Some("time-pos") => s.pos = v["data"].as_f64().unwrap_or(0.0),
        Some("duration") => s.dur = v["data"].as_f64().unwrap_or(0.0),
        Some("path") => {
            s.path = v["data"].as_str().unwrap_or("").to_string();
            let found = ready.lock().ok().and_then(|r| r.get(&s.path).or_else(|| r.get(&format!("file://{}", s.path))).cloned());
            match found {
                Some((id, artist)) => {
                    s.id = id;
                    s.artist = artist;
                }
                None => s.id = crate::logic::video_id(&s.path),
            }
        }
        Some("playlist-pos") => s.index = v["data"].as_i64().unwrap_or(-1),
        Some("pause") => s.paused = v["data"].as_bool().unwrap_or(false),
        Some("idle-active") => s.idle = v["data"].as_bool().unwrap_or(false),
        _ => {}
    }
}
