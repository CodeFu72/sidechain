//! LYR-1: song lyrics from LRCLIB (lrclib.net), a free open lyrics library with no account or key.
//! Time-stamped lyrics scroll with the song; otherwise plain lyrics show. Each answer is cached,
//! found or not, so a song is only asked about once.
use crate::library::Msg;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::Sender;

const AGENT: &str = concat!("Sidechain/", env!("CARGO_PKG_VERSION"), " ( https://github.com/CodeFu72/sidechain )");
const API: &str = "https://lrclib.net/api/";
/// "Not found" is asked again after this long, in case someone has added the song since.
const RETRY_MISSING_DAYS: u64 = 7;

fn cache_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache/sidechain/lyrics")
}

fn get(path: &str, query: &[(&str, &str)]) -> Option<serde_json::Value> {
    let mut args = vec!["-sfG".to_string(), "--max-time".into(), "12".into(), "-A".into(), AGENT.into()];
    for (k, v) in query {
        args.push("--data-urlencode".into());
        args.push(format!("{k}={v}"));
    }
    args.push(format!("{API}{path}"));
    let out = Command::new("curl").args(&args).output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// Look up lyrics on a background thread; the answer comes back as Msg::Lyrics, tagged with
/// `key` so a late answer for an earlier song can be ignored.
pub fn lookup(tx: &Sender<Msg>, key: String, artist: String, title: String, duration: f64) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let mut v = find(&artist, &title, duration);
        v["key"] = serde_json::json!(key);
        let _ = tx.send(Msg::Lyrics(v));
    });
}

fn find(artist: &str, title: &str, duration: f64) -> serde_json::Value {
    let (artist, song) = crate::logic::lyric_query(artist, title);
    if song.is_empty() {
        return serde_json::json!({ "none": true });
    }
    let file = cache_dir().join(format!("{}.json", crate::logic::slug(&format!("{artist} {song}"))));
    if let Some(saved) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
        let stale_miss = saved["none"] == true
            && std::fs::metadata(&file).and_then(|m| m.modified()).ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > RETRY_MISSING_DAYS * 86400);
        if !stale_miss {
            return saved;
        }
    }
    let dur = if duration > 0.0 { format!("{}", duration.round()) } else { String::new() };
    // 1) An exact match by artist, song and length. 2) A search by artist and song. 3) A loose search.
    let mut record = None;
    if !artist.is_empty() && !dur.is_empty() {
        record = get("get", &[("artist_name", &artist), ("track_name", &song), ("duration", &dur)])
            .filter(|r| r["id"].is_number());
    }
    if record.is_none() && !artist.is_empty() {
        record = get("search", &[("artist_name", &artist), ("track_name", &song)]).and_then(|r| crate::logic::pick_lyrics(&r, duration));
    }
    if record.is_none() {
        let q = format!("{artist} {song}");
        record = get("search", &[("q", q.trim())]).and_then(|r| crate::logic::pick_lyrics(&r, duration));
    }
    let Some(record) = record else {
        // Don't remember a miss when LRCLIB couldn't be reached at all.
        let reached = get("search", &[("q", "test")]).is_some();
        let v = serde_json::json!({ "none": true });
        if reached {
            crate::store::write_private(&file, &v.to_string());
        }
        return v;
    };
    let v = crate::logic::lyrics_view(&record);
    crate::store::write_private(&file, &v.to_string());
    v
}
