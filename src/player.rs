//! mpv running behind the scenes, driven over its JSON socket.
//!
//! Sidechain owns the queue. mpv only ever holds the song that's playing: when it ends, Sidechain
//! loads the next one itself, from a link it fetched while the previous song played (so it starts
//! right away). With one list instead of two there is nothing to keep in step, so Next, a song
//! ending and a fetch finishing can arrive in any order.

use crate::logic::Track;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Songs in a row that fail to load before Sidechain stops trying (no login, no network...).
const GIVE_UP_AFTER_ERRORS: u32 = 5;

#[derive(Clone)]
pub struct Status {
    pub title: String,
    pub artist: String,
    pub pos: f64,
    pub dur: f64,
    pub id: String,
    pub paused: bool,
    pub idle: bool,
    /// Between asking for a song and hearing it.
    pub loading: bool,
    /// The radio station playing, if it's radio.
    pub station: String,
    /// The Leveler's meters (mpv af-metadata), read only while the rack shows them.
    pub level_in: Value,
    pub level_out: Value,
}

impl Default for Status {
    fn default() -> Self {
        Status { title: String::new(), artist: String::new(), pos: 0.0, dur: 0.0, id: String::new(), paused: false, idle: true, loading: false, station: String::new(), level_in: Value::Null, level_out: Value::Null }
    }
}

/// A song's audio link, fetched ahead.
#[derive(Clone)]
struct Ready {
    url: String,
    title: String,
    artist: String,
}

#[derive(Default)]
struct Queue {
    tracks: Vec<Track>,
    index: Option<usize>,
    /// Bumped whenever the queue or the current song changes, so late work can tell it's stale.
    generation: u64,
}

struct Shared {
    out: Mutex<Option<UnixStream>>,
    status: Arc<Mutex<Status>>,
    queue: Mutex<Queue>,
    ready: Mutex<HashMap<String, Ready>>,
    fetching: Mutex<HashSet<String>>,
    cookies: Mutex<Option<String>>,
    /// Save fetched links for the next launch (only when playing your Liked list with a login).
    remember: AtomicBool,
    errors: AtomicU32,
    /// mpv's id for the file Sidechain loaded last, and the request that will tell us it.
    current_entry: AtomicU64,
    pending_load: AtomicU64,
    next_request: AtomicU64,
    /// Requests for the Leveler's two meters, so their replies can be told apart.
    level_reqs: Mutex<(u64, u64)>,
}

pub struct Player {
    child: Mutex<Option<Child>>,
    shared: Arc<Shared>,
    pub status: Arc<Mutex<Status>>,
    socket: String,
    pub client_name: String,
}

impl Shared {
    fn send(&self, command: Value) -> u64 {
        let id = self.next_request.fetch_add(1, Ordering::Relaxed) + 1;
        let line = json!({ "command": command, "request_id": id }).to_string() + "\n";
        if let Ok(mut guard) = self.out.lock() {
            if let Some(out) = guard.as_mut() {
                let _ = out.write_all(line.as_bytes());
            }
        }
        id
    }

    /// Load song `index` of the queue and play it.
    fn load(self: &Arc<Self>, index: usize) {
        let (track, generation) = {
            let Ok(mut q) = self.queue.lock() else { return };
            let Some(track) = q.tracks.get(index).cloned() else { return };
            q.index = Some(index);
            q.generation += 1;
            (track, q.generation)
        };
        let ready = self.ready.lock().ok().and_then(|r| r.get(&track.id).cloned()).filter(|r| link_good(&r.url));
        if let Ok(mut s) = self.status.lock() {
            s.title = ready.as_ref().map_or(track.title.clone(), |r| r.title.clone());
            s.artist = ready.as_ref().map_or(String::new(), |r| r.artist.clone());
            s.id = track.id.clone();
            s.pos = 0.0;
            s.dur = 0.0;
            s.idle = false;
            s.loading = true;
            s.station = if track.stream.is_some() { track.title.clone() } else { String::new() };
        }
        let request = match (&track.stream, &ready) {
            (Some(stream), _) => self.send(json!(["loadfile", stream, "replace"])),
            (None, ready) => match ready {
            Some(r) => self.send(json!({ "name": "loadfile", "url": r.url, "flags": "replace", "options": { "force-media-title": r.title } })),
            // SIDECHAIN_TEST_FILE plays a local file in place of a YouTube page (testing without a login).
            None => match std::env::var("SIDECHAIN_TEST_FILE") {
                Ok(file) => self.send(json!({ "name": "loadfile", "url": file, "flags": "replace", "options": { "force-media-title": track.title } })),
                Err(_) => self.send(json!(["loadfile", watch_url(&track.id), "replace"])),
            },
            },
        };
        self.pending_load.store(request, Ordering::Relaxed);
        self.current_entry.store(0, Ordering::Relaxed);
        self.send(json!(["set_property", "pause", false]));
        let _ = generation;
    }

    fn advance(self: &Arc<Self>) {
        let next = self.queue.lock().ok().and_then(|q| q.index.map(|i| i + 1).filter(|n| *n < q.tracks.len()));
        match next {
            Some(n) => self.load(n),
            None => self.stopped(),
        }
    }

    fn stopped(&self) {
        if let Ok(mut s) = self.status.lock() {
            s.loading = false;
            s.idle = true;
        }
    }

    /// Once a song has really started and settled, fetch the next one's link in the background.
    fn fetch_ahead_later(self: &Arc<Self>) {
        let generation = self.queue.lock().map(|q| q.generation).unwrap_or(0);
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            let next = {
                let Ok(q) = me.queue.lock() else { return };
                if q.generation != generation {
                    return; // skipped on already
                }
                q.index.and_then(|i| q.tracks.get(i + 1)).cloned()
            };
            let paused = me.status.lock().map(|s| s.paused).unwrap_or(true);
            let Some(next) = next else { return };
            if paused || me.ready.lock().map(|r| r.get(&next.id).is_some_and(|x| link_good(&x.url))).unwrap_or(false) {
                return;
            }
            let cookies = me.cookies.lock().ok().and_then(|c| c.clone());
            let test_resolver = std::env::var("SIDECHAIN_RESOLVER").is_ok();
            if cookies.is_none() && !test_resolver {
                return; // without a login YouTube won't hand out links anyway
            }
            if !me.fetching.lock().map(|mut f| f.insert(next.id.clone())).unwrap_or(false) {
                return; // already on its way
            }
            let found = crate::library::resolve(&next.id, cookies.as_deref());
            if let Ok(mut f) = me.fetching.lock() {
                f.remove(&next.id);
            }
            let Some((artist, title, url)) = found else { return };
            let link = Ready { url: url.clone(), title: title.clone(), artist: artist.clone() };
            if let Ok(mut r) = me.ready.lock() {
                r.insert(next.id.clone(), link);
                // Keep only links for songs still in the queue.
                if let Ok(q) = me.queue.lock() {
                    let keep: HashSet<&String> = q.tracks.iter().map(|t| &t.id).collect();
                    r.retain(|id, _| keep.contains(id));
                }
            }
            if me.remember.load(Ordering::Relaxed) && url.starts_with("https://") {
                crate::store::save_ready(&crate::store::ReadyLink { id: next.id, title, artist, url });
            }
        });
    }
}

impl Player {
    pub fn start(cookie_source: Option<&str>, volume: f64) -> Result<Player, String> {
        // mpv's control socket goes somewhere only you can reach.
        let runtime = std::env::var("XDG_RUNTIME_DIR").ok().filter(|d| !d.is_empty()).map(std::path::PathBuf::from).unwrap_or_else(|| {
            let dir = crate::store::data_dir();
            crate::store::private_dir(&dir);
            dir
        });
        sweep_old_sockets(&runtime);
        let socket = runtime.join(format!("sidechain-{}.sock", std::process::id())).to_string_lossy().to_string();
        let raw = ytdl_options(cookie_source);
        let client_name = format!("sidechain-{}", std::process::id());
        let mut cmd = Command::new("mpv");
        cmd.args(["--no-video", "--idle=yes", "--no-terminal", "--keep-open=no", "--ytdl-format=bestaudio/best", "--title=Sidechain"])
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
        let mut child = cmd.spawn().map_err(|e| format!("couldn't start mpv: {e}"))?;
        let mut stream = None;
        for _ in 0..50 {
            if let Ok(s) = UnixStream::connect(&socket) {
                stream = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let Some(stream) = stream else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("mpv didn't open its control socket".into());
        };
        let status = Arc::new(Mutex::new(Status::default()));
        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            out: Mutex::new(Some(stream)),
            status: status.clone(),
            queue: Mutex::default(),
            ready: Mutex::default(),
            fetching: Mutex::default(),
            cookies: Mutex::new(cookie_source.map(str::to_string)),
            remember: AtomicBool::new(false),
            errors: AtomicU32::new(0),
            current_entry: AtomicU64::new(0),
            pending_load: AtomicU64::new(0),
            next_request: AtomicU64::new(0),
            level_reqs: Mutex::new((0, 0)),
        });
        let events = shared.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    handle(&events, &v);
                }
            }
        });
        // time-pos is watched only while the rack is out (see watch_time).
        for (id, name) in [(1, "media-title"), (2, "pause"), (3, "idle-active"), (4, "metadata"), (6, "duration")] {
            shared.send(json!(["observe_property", id, name]));
        }
        Ok(Player { child: Mutex::new(Some(child)), shared, status, socket, client_name })
    }

    /// A player with no mpv behind it (mpv missing or broken). Every command is a no-op.
    pub fn offline() -> Player {
        let status = Arc::new(Mutex::new(Status::default()));
        let shared = Arc::new(Shared {
            out: Mutex::new(None),
            status: status.clone(),
            queue: Mutex::default(),
            ready: Mutex::default(),
            fetching: Mutex::default(),
            cookies: Mutex::new(None),
            remember: AtomicBool::new(false),
            errors: AtomicU32::new(0),
            current_entry: AtomicU64::new(0),
            pending_load: AtomicU64::new(0),
            next_request: AtomicU64::new(0),
            level_reqs: Mutex::new((0, 0)),
        });
        Player { child: Mutex::new(None), shared, status, socket: String::new(), client_name: String::from("sidechain-offline") }
    }

    pub fn send(&self, command: Value) {
        self.shared.send(command);
    }

    /// Follow the playback position only while someone can see it (it updates many times a second).
    pub fn watch_time(&self, on: bool) {
        self.send(if on { json!(["observe_property", 5, "time-pos"]) } else { json!(["unobserve_property", 5]) });
    }

    /// Ask mpv for the Leveler's input and output meters; the replies land in `status`.
    pub fn read_leveler(&self) {
        let a = self.shared.send(json!(["get_property", format!("af-metadata/{}", crate::logic::LEVEL_IN)]));
        let b = self.shared.send(json!(["get_property", format!("af-metadata/{}", crate::logic::LEVEL_OUT)]));
        if let Ok(mut r) = self.shared.level_reqs.lock() {
            *r = (a, b);
        }
    }

    /// Play `tracks` from `start` (wrapping around so the whole list plays), shuffled if asked.
    /// `remember` keeps fetched links for the next launch (your Liked list).
    pub fn play(&self, tracks: &[Track], start: usize, shuffle: bool, remember: bool) {
        if tracks.is_empty() {
            return;
        }
        let start = start.min(tracks.len() - 1);
        let mut order: Vec<Track> = tracks[start..].iter().chain(tracks[..start].iter()).cloned().collect();
        if shuffle {
            shuffle_in_place(&mut order);
        }
        self.replace_queue(order, remember);
    }

    /// Start with a song whose link was saved last time (instant), then the rest shuffled.
    pub fn play_ready_first(&self, tracks: &[Track], first: &crate::store::ReadyLink) {
        let mut rest: Vec<Track> = tracks.iter().filter(|t| t.id != first.id).cloned().collect();
        shuffle_in_place(&mut rest);
        rest.insert(0, Track { id: first.id.clone(), title: first.title.clone(), stream: None });
        if let Ok(mut r) = self.shared.ready.lock() {
            r.insert(first.id.clone(), Ready { url: first.url.clone(), title: first.title.clone(), artist: first.artist.clone() });
        }
        self.replace_queue(rest, true);
    }

    fn replace_queue(&self, order: Vec<Track>, remember: bool) {
        self.shared.remember.store(remember, Ordering::Relaxed);
        self.shared.errors.store(0, Ordering::Relaxed);
        if let Ok(mut q) = self.shared.queue.lock() {
            q.tracks = order;
            q.index = None;
        }
        if let Ok(mut r) = self.shared.ready.lock() {
            if let Ok(q) = self.shared.queue.lock() {
                let keep: HashSet<&String> = q.tracks.iter().map(|t| &t.id).collect();
                r.retain(|id, _| keep.contains(id));
            }
        }
        self.shared.load(0);
    }

    /// Play a radio station (a live stream, so nothing to fetch ahead).
    pub fn play_station(&self, station: &crate::logic::Station) {
        self.replace_queue(vec![Track { id: station.uuid.clone(), title: station.name.clone(), stream: Some(station.url.clone()) }], false);
    }

    /// Play one track right away; the rest of the queue carries on after it.
    pub fn play_next(&self, track: &Track) {
        let at = {
            let Ok(mut q) = self.shared.queue.lock() else { return };
            let at = q.index.map_or(q.tracks.len(), |i| i + 1).min(q.tracks.len());
            q.tracks.insert(at, track.clone());
            at
        };
        self.shared.errors.store(0, Ordering::Relaxed);
        self.shared.load(at);
    }

    /// Q-8 Up Next: what's playing and the songs after it (at most `limit` of them).
    pub fn queue_view(&self, limit: usize) -> Value {
        let Ok(q) = self.shared.queue.lock() else { return Value::Null };
        let first = q.index.map_or(0, |i| i + 1);
        let live = q.index.and_then(|i| q.tracks.get(i)).is_some_and(|t| t.stream.is_some());
        let upcoming: Vec<Value> = q.tracks.iter().enumerate().skip(first).take(limit)
            .map(|(i, t)| json!({ "i": i, "id": t.id, "title": t.title })).collect();
        json!({ "gen": q.generation, "index": q.index, "live": live, "upcoming": upcoming, "more": q.tracks.len().saturating_sub(first + limit) })
    }

    /// The queue's change counter (moves, removals, a new song), so Q-8 redraws only when needed.
    pub fn queue_gen(&self) -> u64 {
        self.shared.queue.lock().map(|q| q.generation).unwrap_or(0)
    }

    /// Apply an Up Next change; on success the next song's link is fetched afresh.
    fn change_queue(&self, f: impl FnOnce(&mut Vec<Track>, Option<usize>) -> bool) -> bool {
        let changed = {
            let Ok(mut q) = self.shared.queue.lock() else { return false };
            let index = q.index;
            let changed = f(&mut q.tracks, index);
            if changed {
                q.generation += 1;
            }
            changed
        };
        if changed {
            self.shared.fetch_ahead_later();
        }
        changed
    }
    pub fn queue_move(&self, from: usize, to: usize) -> bool {
        self.change_queue(|t, i| crate::logic::queue_move(t, i, from, to))
    }
    pub fn queue_remove(&self, at: usize) -> bool {
        self.change_queue(|t, i| crate::logic::queue_remove(t, i, at))
    }
    /// Play upcoming song `at` next, right after the one playing.
    pub fn queue_next(&self, at: usize) -> bool {
        self.change_queue(|t, i| crate::logic::queue_move(t, i, at, i.map_or(0, |i| i + 1)))
    }
    /// Jump straight to upcoming song `at`.
    pub fn queue_jump(&self, at: usize) {
        let ok = self.shared.queue.lock().map(|q| at < q.tracks.len() && q.index.is_none_or(|i| at > i)).unwrap_or(false);
        if ok {
            self.shared.errors.store(0, Ordering::Relaxed);
            self.shared.load(at);
        }
    }
    /// Start radio from the playing song: the mix replaces everything after it.
    pub fn queue_radio(&self, mix: Vec<Track>) -> usize {
        let mut added = 0;
        self.change_queue(|t, i| { added = crate::logic::queue_radio(t, i, mix); added > 0 });
        added
    }
    /// The playing song's YouTube id (none for radio).
    pub fn current_song_id(&self) -> Option<String> {
        let q = self.shared.queue.lock().ok()?;
        q.index.and_then(|i| q.tracks.get(i)).filter(|t| t.stream.is_none()).map(|t| t.id.clone())
    }

    /// Use a newly connected login for everything played from here on.
    pub fn set_login(&self, cookie_source: &str) {
        if let Ok(mut c) = self.shared.cookies.lock() {
            *c = Some(cookie_source.to_string());
        }
        self.send(json!(["set_property", "ytdl-raw-options", ytdl_options(Some(cookie_source))]));
    }

    pub fn pause(&self) {
        self.send(json!(["set_property", "pause", true]));
    }

    pub fn toggle_pause(&self) {
        let idle = self.status.lock().map(|s| s.idle).unwrap_or(true);
        let has_queue = self.shared.queue.lock().map(|q| !q.tracks.is_empty()).unwrap_or(false);
        if idle && has_queue {
            // Ended or stopped: play starts the current song again.
            let i = self.shared.queue.lock().ok().and_then(|q| q.index).unwrap_or(0);
            self.shared.errors.store(0, Ordering::Relaxed);
            self.shared.load(i);
        } else {
            self.send(json!(["cycle", "pause"]));
        }
    }

    /// Whether a radio station is what's loaded (live: no next, previous or seeking).
    fn on_air(&self) -> bool {
        self.shared.queue.lock().ok().is_some_and(|q| q.index.and_then(|i| q.tracks.get(i)).is_some_and(|t| t.stream.is_some()))
    }

    pub fn next(&self) {
        if self.on_air() {
            return;
        }
        self.shared.errors.store(0, Ordering::Relaxed);
        self.shared.advance();
    }

    /// Back to the start of the song, or to the one before if it only just started.
    pub fn previous(&self) {
        if self.on_air() {
            return;
        }
        let (pos, index) = (self.status.lock().map(|s| s.pos).unwrap_or(0.0), self.shared.queue.lock().ok().and_then(|q| q.index));
        match index {
            Some(i) if i > 0 && pos < 3.0 => {
                self.shared.errors.store(0, Ordering::Relaxed);
                self.shared.load(i - 1);
            }
            _ => self.seek(0.0),
        }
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

/// Remove control sockets left by Sidechains that have quit (a killed mpv never deletes its own).
fn sweep_old_sockets(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(pid) = crate::logic::socket_pid(&name) else { continue };
        if pid != std::process::id() && !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// A fetched link still worth using: not expiring in the next minute (local test files always are).
fn link_good(url: &str) -> bool {
    if url.starts_with("file://") {
        return true;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    crate::logic::link_expires(url).is_some_and(|e| e > now + 60)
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

fn handle(shared: &Arc<Shared>, v: &Value) {
    // The reply to our last loadfile names mpv's entry for it.
    if let Some(req) = v["request_id"].as_u64() {
        let (lv_in, lv_out) = shared.level_reqs.lock().map(|r| *r).unwrap_or((0, 0));
        if req != 0 && (req == lv_in || req == lv_out) {
            if let Ok(mut s) = shared.status.lock() {
                let data = v["data"].clone(); // Null (with an error) when the meter isn't running
                if req == lv_in { s.level_in = data } else { s.level_out = data }
            }
            return;
        }
        if req != 0 && req == shared.pending_load.load(Ordering::Relaxed) {
            if let Some(entry) = v["data"]["playlist_entry_id"].as_u64() {
                shared.current_entry.store(entry, Ordering::Relaxed);
            }
        }
        return;
    }
    match v["event"].as_str() {
        Some("playback-restart") => {
            let was_loading = shared.status.lock().map(|mut s| std::mem::replace(&mut s.loading, false)).unwrap_or(false);
            if was_loading {
                shared.errors.store(0, Ordering::Relaxed);
            }
            // Seeks also land here; the fetch checks it isn't already done or on its way.
            shared.fetch_ahead_later();
        }
        Some("end-file") => {
            // Only the file Sidechain loaded last counts; a song we already moved on from doesn't.
            let entry = v["playlist_entry_id"].as_u64().unwrap_or(0);
            let current = shared.current_entry.load(Ordering::Relaxed);
            if current == 0 || entry != current {
                return;
            }
            match v["reason"].as_str() {
                Some("eof") => shared.advance(),
                Some("error") => {
                    if shared.errors.fetch_add(1, Ordering::Relaxed) + 1 >= GIVE_UP_AFTER_ERRORS {
                        shared.stopped();
                    } else {
                        shared.advance();
                    }
                }
                _ => {}
            }
        }
        Some("property-change") => apply_property(&shared.status, v),
        _ => {}
    }
}

fn apply_property(status: &Arc<Mutex<Status>>, v: &Value) {
    let Ok(mut s) = status.lock() else { return };
    match v["name"].as_str() {
        Some("media-title") => {
            // mpv names a page link by its address until yt-dlp answers; keep the queue's title.
            // Radio's song names come from the station's metadata below instead.
            let t = v["data"].as_str().unwrap_or("");
            if s.station.is_empty() && !t.is_empty() && !t.starts_with("watch?") && !t.starts_with("https://") {
                s.title = t.to_string();
            }
        }
        Some("metadata") => {
            if !s.station.is_empty() {
                // Stations send "Artist - Title" for the song that's on.
                let now = v["data"].as_object().and_then(|m| m.iter().find(|(k, _)| k.eq_ignore_ascii_case("icy-title")).and_then(|(_, v)| v.as_str()))
                    .unwrap_or("").to_string();
                let (artist, title) = crate::logic::split_now_playing(&now);
                s.artist = artist;
                s.title = if title.is_empty() { s.station.clone() } else { title };
                return;
            }
            let found = crate::logic::artist_from(&v["data"]);
            if !found.is_empty() {
                s.artist = found;
            }
        }
        Some("time-pos") => s.pos = v["data"].as_f64().unwrap_or(0.0),
        Some("duration") => s.dur = v["data"].as_f64().unwrap_or(0.0),
        Some("pause") => s.paused = v["data"].as_bool().unwrap_or(false),
        Some("idle-active") => {
            let idle = v["data"].as_bool().unwrap_or(false);
            // Between one song ending and the next loading mpv is idle for a moment; that's not a stop.
            if idle && s.loading {
                return;
            }
            s.idle = idle;
            if idle {
                s.loading = false;
            }
        }
        _ => {}
    }
}
