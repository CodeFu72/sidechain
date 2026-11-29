//! Your music, through yt-dlp. Runs on background threads; results come back over a channel.

use crate::logic::{parse_tracks, search_url, Track};
use std::process::Command;
use std::sync::mpsc::Sender;

const LIKED: &str = "https://music.youtube.com/playlist?list=LM";
const PLAYLISTS: &str = "https://www.youtube.com/feed/playlists";
const MOST: &str = "1000";

pub enum Msg {
    Liked(Vec<Track>),
    Playlists(Vec<Track>),
    Search(Vec<Track>),
    PlayNow(Vec<Track>),
    PlayNext(Track),
    Info(Result<serde_json::Value, String>),
    /// A step of a Claude lookup in progress: {"text"} and, on the first one, {"est"} seconds.
    InfoStep(serde_json::Value),
    /// Q-8's Start radio: the mix for the playing song.
    RadioMix(Vec<Track>),
    /// LYR-1's lyrics for the song named by "key".
    Lyrics(serde_json::Value),
    LoginOk(String, Vec<Track>),
    LoginFailed(String, String),
    Stations(Vec<crate::logic::Station>),
    Problem(String),
}

/// Run a command for at most `limit`, collecting its output. A keyring prompt or a stalled network
/// can't hang Sidechain forever.
fn run_for(mut cmd: Command, limit: std::time::Duration) -> Result<std::process::Output, String> {
    use std::io::Read;
    use std::process::Stdio;
    // Its own process group, so a timeout also stops the helpers it starts (node, deno).
    let mut child = std::os::unix::process::CommandExt::process_group(cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()), 0)
        .spawn().map_err(|e| format!("couldn't run yt-dlp: {e}"))?;
    let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let reader = std::thread::spawn(move || { let mut v = Vec::new(); let _ = out.read_to_end(&mut v); v });
    let errors = std::thread::spawn(move || { let mut v = Vec::new(); let _ = err.read_to_end(&mut v); v });
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() > limit => {
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".into());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    };
    Ok(std::process::Output { status, stdout: reader.join().unwrap_or_default(), stderr: errors.join().unwrap_or_default() })
}

fn list(url: &str, limit: &str, cookies: Option<&str>) -> Result<Vec<Track>, String> {
    let mut cmd = Command::new("yt-dlp");
    if let Some(js) = crate::deps::js_runtime() {
        cmd.args(["--js-runtimes", js]);
    }
    cmd.args(["--flat-playlist", "--no-warnings", "--ignore-errors", "--playlist-end", limit, "--print", "%(id)s\t%(title)s"]);
    if let Some(c) = cookies {
        cmd.args(["--cookies-from-browser", c]);
    }
    cmd.arg(url);
    let out = run_for(cmd, std::time::Duration::from_secs(90))?;
    let tracks = parse_tracks(&String::from_utf8_lossy(&out.stdout));
    let err = String::from_utf8_lossy(&out.stderr);
    // An empty list is fine (no playlists, nothing found); only a real error is an error.
    if tracks.is_empty() && (!out.status.success() || err.contains("ERROR")) {
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("nothing came back");
        return Err(last.chars().take(300).collect());
    }
    Ok(tracks)
}

fn spawn(tx: &Sender<Msg>, job: impl FnOnce() -> Result<Msg, String> + Send + 'static) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(job().unwrap_or_else(Msg::Problem));
    });
}

pub fn load_liked(tx: &Sender<Msg>, cookies: Option<String>) {
    spawn(tx, move || list(LIKED, MOST, cookies.as_deref()).map(Msg::Liked));
}

pub fn load_playlists(tx: &Sender<Msg>, cookies: Option<String>) {
    spawn(tx, move || list(PLAYLISTS, "200", cookies.as_deref()).map(Msg::Playlists));
}

pub fn search(tx: &Sender<Msg>, cookies: Option<String>, query: String) {
    spawn(tx, move || list(&search_url(&query), "25", cookies.as_deref()).map(Msg::Search));
}

pub fn play_playlist(tx: &Sender<Msg>, cookies: Option<String>, id: String) {
    let url = format!("https://www.youtube.com/playlist?list={id}");
    spawn(tx, move || list(&url, MOST, cookies.as_deref()).map(Msg::PlayNow));
}

/// Dev testing without an account: search and start playing.
pub fn play_query(tx: &Sender<Msg>, query: String) {
    spawn(tx, move || list(&search_url(&query), "5", None).map(Msg::PlayNow));
}

/// A top song from Artist Info: find it on YouTube Music and play it now, then carry on with the queue.
pub fn play_song(tx: &Sender<Msg>, cookies: Option<String>, query: String) {
    spawn(tx, move || {
        let found = list(&search_url(&query), "1", cookies.as_deref())?;
        found.into_iter().next().map(Msg::PlayNext).ok_or_else(|| "couldn't find that song".to_string())
    });
}

/// Q-8's Start radio: YouTube Music's mix of songs like this one.
pub fn start_radio(tx: &Sender<Msg>, cookies: Option<String>, id: String) {
    spawn(tx, move || {
        let url = crate::logic::radio_url(&id).ok_or_else(|| "no song to start radio from".to_string())?;
        list(&url, "50", cookies.as_deref()).map(Msg::RadioMix)
    });
}

/// The artist's most-played songs, from a YouTube Music search (for Artist Info without Claude).
pub fn top_songs(artist: &str, cookies: Option<&str>) -> Result<Vec<Track>, String> {
    list(&search_url(artist), "8", cookies)
}

/// Can we read a YouTube Music login from this browser? Tries each way of reading it and
/// returns the one that works, with a few Liked songs as proof.
pub fn test_login(tx: &Sender<Msg>, browser: String) {
    spawn(tx, move || {
        let variants = crate::deps::cookie_variants(&browser);
        if variants.is_empty() {
            return Err("unknown browser".into());
        }
        let mut last = String::new();
        for v in variants {
            match list(LIKED, "3", Some(&v)) {
                Ok(t) => return Ok(Msg::LoginOk(v, t)),
                Err(e) => last = e,
            }
        }
        Ok(Msg::LoginFailed(browser, last))
    });
}

/// A song's direct audio link with its artist and title, from yt-dlp (or SIDECHAIN_RESOLVER in tests).
/// Blocking; the player calls it on a background thread.
pub fn resolve(id: &str, cookies: Option<&str>) -> Option<(String, String, String)> {
    let page = format!("https://www.youtube.com/watch?v={id}");
    let test = std::env::var("SIDECHAIN_RESOLVER").ok();
    let cmd = match &test {
        Some(program) => {
            let mut c = Command::new(program);
            c.arg(&page);
            c
        }
        None => {
            let mut c = Command::new("yt-dlp");
            if let Some(js) = crate::deps::js_runtime() {
                c.args(["--js-runtimes", js]);
            }
            c.args(["--no-playlist", "--no-warnings", "-f", "bestaudio/best", "--print", "%(artist,creator,uploader)s\t%(title)s\t%(url)s"]);
            if let Some(c2) = cookies {
                c.args(["--cookies-from-browser", c2]);
            }
            c.arg(&page);
            c
        }
    };
    let out = run_for(cmd, std::time::Duration::from_secs(60)).ok()?;
    crate::logic::parse_ready(&String::from_utf8_lossy(&out.stdout), test.is_some())
}
