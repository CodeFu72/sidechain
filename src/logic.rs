//! Rules with no window or audio attached, so they can be tested.

use std::time::{Duration, Instant};

pub const GRACE: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    /// A radio station's stream (played as is); None for a YouTube song.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
}

/// When the panel is out. It slides out after the idle timeout and stays briefly once you move, so
/// the cursor has time to reach it. The cursor over it, or a click on the music button, holds it open.
#[derive(Default)]
pub struct Visibility {
    pub idle: bool,
    pub hover: bool,
    pub pinned: bool,
    pub fullscreen: bool,
    pub grace_until: Option<Instant>,
}

impl Visibility {
    pub fn set_idle(&mut self, idle: bool, now: Instant) {
        if self.idle && !idle {
            self.grace_until = Some(now + GRACE);
        }
        self.idle = idle;
    }

    pub fn greet(&mut self, now: Instant, for_how_long: Duration) {
        self.grace_until = Some(now + for_how_long);
    }

    /// The music button: out if it's away, away if it's out, whatever brought it out.
    pub fn toggle(&mut self, now: Instant) {
        if self.visible(now) {
            self.pinned = false;
            self.idle = false;
            self.hover = false;
            self.grace_until = None;
        } else {
            self.pinned = true;
        }
    }

    pub fn visible(&self, now: Instant) -> bool {
        if self.pinned || self.hover {
            return true;
        }
        if self.fullscreen {
            return false;
        }
        self.idle || self.grace_until.is_some_and(|t| now < t)
    }
}

/// The rack needs room for a row of knobs.
pub const MIN_SHARE: f64 = 0.30;

/// Panel width in pixels for a share of the screen.
pub fn panel_width(screen_width: f64, share: f64) -> i32 {
    (screen_width * share.clamp(MIN_SHARE, 0.5)).round() as i32
}

/// How far out the panel is, from a 0..1 progress: quick to start, settling softly at the end.
pub fn panel_ease(progress: f64) -> f64 {
    let p = progress.clamp(0.0, 1.0);
    1.0 - (1.0 - p).powi(3)
}

/// When a YouTube audio link stops working: its `expire=` value (seconds since 1970).
pub fn link_expires(url: &str) -> Option<u64> {
    url.split(['?', '&']).find_map(|part| part.strip_prefix("expire=")).and_then(|v| v.parse().ok())
}

/// A radio station from Radio Browser, as the page lists it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Station {
    pub uuid: String,
    pub name: String,
    pub url: String,
    pub tags: String,
    pub country: String,
    pub codec: String,
    pub bitrate: u64,
}

/// Radio Browser's JSON to stations: only working http(s) streams, names tidied, no duplicates.
pub fn parse_stations(json: &str) -> Vec<Station> {
    let list: Vec<serde_json::Value> = serde_json::from_str(json).unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    list.iter().filter_map(|s| {
        let url = s["url_resolved"].as_str().filter(|u| !u.is_empty()).or(s["url"].as_str())?.trim().to_string();
        let uuid = s["stationuuid"].as_str()?.to_string();
        let ok = (url.starts_with("https://") || url.starts_with("http://")) && !url.chars().any(char::is_whitespace)
            && uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        let name = clean_name(s["name"].as_str().unwrap_or(""));
        (ok && !name.is_empty() && seen.insert(uuid.clone())).then(|| Station {
            uuid,
            name,
            url,
            tags: s["tags"].as_str().unwrap_or("").split(',').filter(|t| !t.trim().is_empty()).take(3).collect::<Vec<_>>().join(", "),
            country: s["countrycode"].as_str().unwrap_or("").chars().take(3).collect(),
            codec: s["codec"].as_str().unwrap_or("").chars().take(8).collect(),
            bitrate: s["bitrate"].as_u64().unwrap_or(0),
        })
    }).collect()
}

/// A station's "now playing" line ("Artist - Title") split in two; the whole line is the title
/// when there's no clear artist.
pub fn split_now_playing(line: &str) -> (String, String) {
    let line = clean_name(line);
    match line.split_once(" - ") {
        Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => (a.trim().to_string(), t.trim().to_string()),
        _ => (String::new(), line),
    }
}

/// yt-dlp's "artist<TAB>title<TAB>link" line for a song fetched ahead of time.
/// Local files are only accepted from the test stand-in (`allow_files`).
pub fn parse_ready(output: &str, allow_files: bool) -> Option<(String, String, String)> {
    let line = output.lines().rev().find(|l| l.matches('\t').count() >= 2)?;
    let mut parts = line.splitn(3, '\t');
    let (artist, title, url) = (parts.next()?.trim(), parts.next()?.trim(), parts.next()?.trim());
    let ok = url.starts_with("https://") || (allow_files && url.starts_with("file://"));
    let artist = if artist == "NA" { "" } else { artist };
    (ok && !title.is_empty()).then(|| (artist.trim_end_matches(" - Topic").to_string(), title.to_string(), url.to_string()))
}

/// Why a YouTube Music login test failed, in a word the setup screen can explain.
pub fn login_problem(error: &str) -> &'static str {
    let e = error.to_lowercase();
    if e.contains("couldn't run yt-dlp") {
        "ytdlp"
    } else if e.contains("timed out") || e.contains("unable to download") || e.contains("resolve") || e.contains("network") || e.contains("connection") {
        "network"
    } else if e.contains("keyring") || e.contains("decrypt") || e.contains("secretstorage") || e.contains("kwallet") || e.contains("could not find") && e.contains("cookies") {
        "keyring"
    } else {
        "signin"
    }
}

/// The artist from mpv's metadata. Plain videos and mixes have no artist tag, so the channel stands
/// in; music channels end in " - Topic", which isn't part of the name.
pub fn artist_from(metadata: &serde_json::Value) -> String {
    let find = |name: &str| {
        metadata.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.as_str())
    };
    let found = find("artist").or_else(|| find("album_artist")).or_else(|| find("uploader")).unwrap_or("");
    found.trim().trim_end_matches(" - Topic").to_string()
}

/// Is the cursor inside a window anchored to the bottom-right of a screen? Margins are its gaps from
/// those two edges.
pub fn in_corner_window(cursor: (f64, f64), screen: (f64, f64), size: (f64, f64), margins: (f64, f64)) -> bool {
    let right = screen.0 - margins.0;
    let bottom = screen.1 - margins.1;
    cursor.0 >= right - size.0 && cursor.0 < right && cursor.1 >= bottom - size.1 && cursor.1 < bottom
}

/// "285, 479" from `hyprctl cursorpos`.
pub fn parse_cursor(text: &str) -> Option<(f64, f64)> {
    let (x, y) = text.trim().split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Move toward a target without overshooting, and stay put once there.
pub fn approach(current: f64, target: f64, step: f64) -> f64 {
    if current < target {
        (current + step).min(target)
    } else {
        (current - step).max(target)
    }
}

/// The 18-band superequalizer for six slider values in dB; None when everything is flat.
fn eq_part(db: &[f64; 6]) -> Option<String> {
    if db.iter().all(|d| d.abs() < 0.05) {
        return None;
    }
    let bands: Vec<String> = (0..18).map(|i| format!("{}b={:.3}", i + 1, 10f64.powf(db[i / 3].clamp(-12.0, 12.0) / 20.0))).collect();
    Some(format!("superequalizer={}", bands.join(":")))
}

/// A knob's value from the saved effects settings, clamped to its range.
fn knob(params: &serde_json::Value, unit: &str, name: &str, default: f64, lo: f64, hi: f64) -> f64 {
    params[unit][name].as_f64().unwrap_or(default).clamp(lo, hi)
}

/// One effect unit as an ffmpeg filter, from its knobs. None when it would do nothing.
pub fn fx_part(unit: &str, params: &serde_json::Value) -> Option<String> {
    let k = |name: &str, d: f64, lo: f64, hi: f64| knob(params, unit, name, d, lo, hi);
    match unit {
        "reverb" => {
            // A dense cluster of early reflections: bigger rooms spread them out, mix sets how loud.
            let (size, mix) = (k("size", 50.0, 0.0, 100.0) / 100.0, k("mix", 30.0, 0.0, 100.0) / 100.0);
            if mix < 0.01 {
                return None;
            }
            let base = [23.0, 37.0, 53.0, 71.0, 97.0, 127.0, 163.0];
            let fall = [0.5, 0.45, 0.4, 0.35, 0.3, 0.26, 0.22];
            let delays: Vec<String> = base.iter().map(|d| format!("{:.0}", d * (0.5 + 1.5 * size))).collect();
            let decays: Vec<String> = fall.iter().map(|f| format!("{:.3}", (f * mix * (0.7 + 0.5 * size)).clamp(0.001, 0.95))).collect();
            Some(format!("aecho=1.0:0.9:{}:{}", delays.join("|"), decays.join("|")))
        }
        "echo" => {
            let (time, fb, mix) = (k("time", 300.0, 50.0, 800.0), k("feedback", 40.0, 0.0, 90.0) / 100.0, k("mix", 35.0, 0.0, 100.0) / 100.0);
            if mix < 0.01 {
                return None;
            }
            let taps = [1.0, 2.0, 3.0];
            let delays: Vec<String> = taps.iter().map(|n| format!("{:.0}", time * n)).collect();
            let decays: Vec<String> = taps.iter().enumerate().map(|(i, _)| format!("{:.3}", (mix * fb.powi(i as i32)).clamp(0.001, 0.95))).collect();
            Some(format!("aecho=1.0:0.9:{}:{}", delays.join("|"), decays.join("|")))
        }
        "comp" => {
            let (squash, makeup) = (k("squash", 40.0, 0.0, 100.0) / 100.0, k("makeup", 3.0, 0.0, 12.0));
            if squash < 0.01 && makeup < 0.05 {
                return None;
            }
            let threshold = 10f64.powf(-30.0 * squash / 20.0).max(0.001);
            Some(format!("acompressor=threshold={threshold:.4}:ratio={:.2}:attack=15:release=200:makeup={:.3}", 1.0 + 9.0 * squash, 10f64.powf(makeup / 20.0)))
        }
        "tape" => {
            let (warmth, wobble, crush) = (k("warmth", 40.0, 0.0, 100.0) / 100.0, k("wobble", 20.0, 0.0, 100.0) / 100.0, k("crush", 0.0, 0.0, 100.0) / 100.0);
            let mut parts = Vec::new();
            if warmth > 0.01 {
                parts.push(format!("lowpass=f={:.0}", 18000.0 - warmth * 14000.0));
                parts.push("asoftclip=type=tanh".to_string());
            }
            if wobble > 0.01 {
                parts.push(format!("vibrato=f=0.8:d={:.3}", wobble * 0.3));
            }
            if crush > 0.01 {
                parts.push(format!("acrusher=bits={:.1}:mode=log:aa=1:mix=0.8", 16.0 - crush * 12.0));
            }
            (!parts.is_empty()).then(|| parts.join(","))
        }
        "level" => {
            // Leveler: dynamic normalising toward a target loudness (RMS), never past 0.95 peak and
            // never more than +18 dB, so quiet intros and silence don't get pumped up. Smooth sets
            // how many 150 ms frames it averages over (odd, 9 to 41: about 0.7 to 3 s each side).
            let target = k("target", -16.0, -24.0, -10.0);
            let smooth = k("smooth", 50.0, 0.0, 100.0) / 100.0;
            let g = 9 + 2 * (smooth * 16.0).round() as i64;
            Some(format!("dynaudnorm=f=150:g={g}:p=0.95:m=8:r={:.4}", 10f64.powf(target / 20.0)))
        }
        "width" => {
            let w = k("width", 140.0, 0.0, 200.0) / 100.0;
            ((w - 1.0).abs() > 0.01).then(|| format!("extrastereo=m={w:.2}"))
        }
        _ => None,
    }
}

/// Effect units that sit in the signal chain (Ducking works on the volume instead).
pub const CHAIN_UNITS: [&str; 7] = ["level", "reverb", "echo", "comp", "tape", "width", "speed"];

/// Level meters mpv runs just before and after the Leveler, read back as `af-metadata/<label>`.
pub const LEVEL_IN: &str = "lvin";
pub const LEVEL_OUT: &str = "lvout";
fn level_meter(label: &str) -> String {
    format!("@{label}:lavfi=[astats=metadata=1:reset=8:measure_perchannel=none:measure_overall=RMS_level]")
}

fn cables(fx: &serde_json::Value) -> Vec<(String, String)> {
    fx["cables"].as_array().cloned().unwrap_or_default().iter()
        .filter_map(|c| Some((c[0].as_str()?.to_string(), c[1].as_str()?.to_string())))
        .collect()
}

/// Follow the cables from DECK OUT: every unit on the way is in the chain, in order. A loop, a
/// dead end or MIX IN ends it.
pub fn chain_of(fx: &serde_json::Value) -> Vec<String> {
    let all = cables(fx);
    let mut out: Vec<String> = Vec::new();
    let mut cur = "deck.out".to_string();
    for _ in 0..12 {
        let Some((_, to)) = all.iter().find(|(from, _)| *from == cur) else { break };
        let unit = to.split('.').next().unwrap_or("");
        if to == "mix.in" || !to.ends_with(".in") || !CHAIN_UNITS.contains(&unit) || out.iter().any(|u| u == unit) {
            break;
        }
        out.push(unit.to_string());
        cur = format!("{unit}.out");
    }
    out
}

/// The whole mpv audio filter: EQ, then the patched effects in cable order, then a limiter so
/// boosts never clip. Empty when there's nothing to do. Speed isn't a filter (see `speed_of`).
/// With the Leveler patched in, the chain is split around it so meters can read its input and
/// output: `lavfi=[before],@lvin:meter,lavfi=[leveler],@lvout:meter,lavfi=[after,limiter]`.
pub fn audio_filter(eq: &[f64; 6], fx: &serde_json::Value) -> String {
    let mut before: Vec<String> = eq_part(eq).into_iter().collect();
    let mut after: Vec<String> = Vec::new();
    let mut leveler: Option<String> = None;
    for unit in chain_of(fx) {
        let Some(part) = fx_part(&unit, &fx["params"]) else { continue };
        if unit == "level" {
            leveler = Some(part);
        } else if leveler.is_some() {
            after.push(part);
        } else {
            before.push(part);
        }
    }
    let limiter = "alimiter=level=0:limit=0.97".to_string();
    let Some(leveler) = leveler else {
        if before.is_empty() {
            return String::new();
        }
        before.push(limiter);
        return format!("lavfi=[{}]", before.join(","));
    };
    after.push(limiter);
    let mut entries = Vec::new();
    if !before.is_empty() {
        entries.push(format!("lavfi=[{}]", before.join(",")));
    }
    entries.push(level_meter(LEVEL_IN));
    entries.push(format!("lavfi=[{leveler}]"));
    entries.push(level_meter(LEVEL_OUT));
    entries.push(format!("lavfi=[{}]", after.join(",")));
    entries.join(",")
}

/// Whether the Leveler is in the chain (and so its meters are running).
pub fn leveler_on(fx: &serde_json::Value) -> bool {
    chain_of(fx).iter().any(|u| u == "level")
}

/// How much the Leveler is turning the music up (+) or down (-), in dB, from the two meters'
/// RMS readings. None while either is silent or unknown.
pub fn leveler_gain(input: &serde_json::Value, output: &serde_json::Value) -> Option<f64> {
    let read = |m: &serde_json::Value| {
        let v = &m["lavfi.astats.Overall.RMS_level"];
        v.as_f64().or_else(|| v.as_str()?.trim().parse::<f64>().ok()).filter(|d| d.is_finite() && *d > -70.0)
    };
    Some((read(output)? - read(input)?).clamp(-24.0, 24.0))
}

/// Playback speed when the Speed unit is patched in (pitch follows, like a record), else 1.
pub fn speed_of(fx: &serde_json::Value) -> f64 {
    let patched = chain_of(fx).iter().any(|u| u == "speed");
    if patched { knob(&fx["params"], "speed", "rate", 85.0, 50.0, 150.0) / 100.0 } else { 1.0 }
}

/// Ducking: (on, how far down 0..1, seconds to come back).
pub fn duck_of(fx: &serde_json::Value) -> (bool, f64, f64) {
    let on = cables(fx).iter().any(|(from, to)| from == "apps.out" && to == "duck.sc");
    (on, knob(&fx["params"], "duck", "depth", 70.0, 0.0, 100.0) / 100.0, knob(&fx["params"], "duck", "release", 15.0, 2.0, 50.0) / 10.0)
}

/// One step of the duck: drop fast when other sound starts, come back over `release` seconds.
pub fn duck_step(gain: f64, others: bool, depth: f64, release: f64, dt: f64) -> f64 {
    let floor = 1.0 - depth;
    if others {
        (gain - dt * 4.0).max(floor)
    } else {
        (gain + dt / release.max(0.1)).min(1.0)
    }
}

/// Lines of "id<TAB>title" from yt-dlp.
pub fn parse_tracks(output: &str) -> Vec<Track> {
    output
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(id, _)| !id.is_empty() && *id != "NA")
        .map(|(id, title)| Track { id: id.to_string(), title: title.trim().to_string(), stream: None })
        .collect()
}

/// Percent-encode text for a URL.
pub fn pct(text: &str) -> String {
    let mut encoded = String::new();
    for b in text.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => encoded.push(b as char),
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    encoded
}

pub fn search_url(query: &str) -> String {
    format!("https://music.youtube.com/search?q={}#songs", pct(query))
}

/// "Where are they now" from MusicBrainz: years active and who's in the band.
pub fn lineup_text(artist: &serde_json::Value, full: &serde_json::Value) -> String {
    let span = &artist["life-span"];
    let begin = span["begin"].as_str().unwrap_or("").get(..4).unwrap_or("").to_string();
    let end = span["end"].as_str().unwrap_or("").get(..4).unwrap_or("").to_string();
    let ended = span["ended"].as_bool().unwrap_or(false);
    let person = artist["type"].as_str() == Some("Person");
    let name = artist["name"].as_str().unwrap_or("They");
    let mut out = match (person, ended) {
        (true, true) if !end.is_empty() => format!("{name} died in {end}."),
        (true, _) if !begin.is_empty() => format!("{name} was born in {begin}."),
        (false, true) => if end.is_empty() { "The band has split up.".to_string() } else { format!("The band split up in {end}.") },
        (false, false) if !begin.is_empty() => format!("Still going, since {begin}."),
        _ => String::new(),
    };
    let mut now = Vec::new();
    let mut past = Vec::new();
    for rel in full["relations"].as_array().cloned().unwrap_or_default() {
        if rel["type"].as_str() != Some("member of band") || rel["direction"].as_str() != Some("backward") {
            continue;
        }
        let Some(who) = rel["artist"]["name"].as_str() else { continue };
        let list = if rel["ended"].as_bool().unwrap_or(false) { &mut past } else { &mut now };
        if !list.iter().any(|w: &String| w == who) {
            list.push(who.to_string());
        }
    }
    if !now.is_empty() && !ended {
        out += &format!(" Current lineup: {}.", now.join(", "));
    }
    if !past.is_empty() {
        out += &format!(" Past members include {}.", past.iter().take(6).cloned().collect::<Vec<_>>().join(", "));
    }
    out.trim().to_string()
}

/// A name safe to put in a prompt: no control characters or quotes, and not too long.
pub fn clean_name(name: &str) -> String {
    let flat: String = name.chars().map(|c| if c.is_control() || c == '"' { ' ' } else { c }).collect();
    flat.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect()
}

/// A file name for an artist: lowercase letters and digits joined by dashes.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_end_matches('-').chars().take(80).collect::<String>();
    if trimmed.is_empty() { "unknown".into() } else { trimmed }
}

/// Claude's JSON reply to the answer the page shows. Only http(s) sources are kept.
pub fn parse_info(reply: &str) -> Result<serde_json::Value, String> {
    let v: serde_json::Value = serde_json::from_str(reply).map_err(|_| "Claude's answer didn't come through.".to_string())?;
    if v["is_error"].as_bool() == Some(true) {
        return Err("Claude couldn't do the lookup just now.".into());
    }
    let mut a = v["structured_output"].clone();
    if !a.is_object() {
        return Err("Claude's answer didn't come through.".into());
    }
    if a["found"].as_bool() != Some(true) {
        return Err("Couldn't tell who this is. Try another song.".into());
    }
    let sources: Vec<serde_json::Value> = a["sources"].as_array().cloned().unwrap_or_default().into_iter()
        .filter(|s| s["url"].as_str().is_some_and(|u| u.starts_with("https://") || u.starts_with("http://")))
        .take(8)
        .collect();
    a["sources"] = serde_json::json!(sources);
    Ok(a)
}

/// What Claude is doing right now, read from one line of `--output-format stream-json`, for the
/// Artist Info display. `searches` counts (asked, answered). None when the line isn't a new step.
pub fn info_step(line: &serde_json::Value, searches: &mut (u32, u32)) -> Option<String> {
    let content = line["message"]["content"].as_array()?;
    match line["type"].as_str()? {
        "assistant" => {
            let mut step = None;
            for c in content {
                match (c["type"].as_str(), c["name"].as_str()) {
                    (Some("tool_use"), Some("WebSearch")) => {
                        searches.0 += 1;
                        let q: String = c["input"]["query"].as_str().unwrap_or("").chars().filter(|ch| !ch.is_control()).take(60).collect();
                        step = Some(if q.is_empty() { "Searching the web".to_string() } else { format!("Searching: {q}") });
                    }
                    (Some("tool_use"), Some("StructuredOutput")) => step = Some("Writing the notes".to_string()),
                    (Some("thinking"), _) | (Some("text"), _) if searches.1 > 0 && step.is_none() => step = Some("Putting it together".to_string()),
                    _ => {}
                }
            }
            step
        }
        "user" => {
            let answered = content.iter().filter(|c| c["type"] == "tool_result" && c["content"].as_str().is_some_and(|t| t.starts_with("Web search results"))).count() as u32;
            if answered == 0 {
                return None;
            }
            searches.1 += answered;
            Some(format!("Reading results · {} of {}", searches.1, searches.0.max(searches.1)))
        }
        _ => None,
    }
}

// ---- Q-8 Up Next: changes to the songs after the one playing ------------------------------------------
// Only songs after `index` (the one playing) can be moved or removed, so what's playing never shifts.

/// Move upcoming song `from` to position `to` (both after the playing one).
pub fn queue_move(tracks: &mut Vec<Track>, index: Option<usize>, from: usize, to: usize) -> bool {
    let first = index.map_or(0, |i| i + 1);
    if from < first || to < first || from >= tracks.len() || to >= tracks.len() || from == to {
        return false;
    }
    let t = tracks.remove(from);
    tracks.insert(to, t);
    true
}

/// Take upcoming song `i` out of the queue.
pub fn queue_remove(tracks: &mut Vec<Track>, index: Option<usize>, i: usize) -> bool {
    if i < index.map_or(0, |i| i + 1) || i >= tracks.len() {
        return false;
    }
    tracks.remove(i);
    true
}

/// Start radio: everything after the playing song becomes the mix (without the playing song
/// itself and without repeats). Returns how many songs were added.
pub fn queue_radio(tracks: &mut Vec<Track>, index: Option<usize>, mix: Vec<Track>) -> usize {
    let keep = index.map_or(0, |i| i + 1).min(tracks.len());
    tracks.truncate(keep);
    let mut seen: std::collections::HashSet<String> = tracks.iter().map(|t| t.id.clone()).collect();
    let before = tracks.len();
    for t in mix {
        if t.stream.is_none() && seen.insert(t.id.clone()) {
            tracks.push(t);
        }
    }
    tracks.len() - before
}

/// YouTube Music's radio (a mix of related songs) for one song.
pub fn radio_url(id: &str) -> Option<String> {
    let ok = !id.is_empty() && id.len() <= 20 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| format!("https://music.youtube.com/watch?v={id}&list=RDAMVM{id}"))
}

// ---- LYR-1 lyrics ---------------------------------------------------------------------------------

/// Time-stamped lines from an LRC file (`[01:23.45] words`), sorted. A line with several stamps
/// repeats; tags like `[ar:...]` and empty stamps' text stay out except as blank pauses.
pub fn parse_lrc(text: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some(after) = rest.strip_prefix('[') {
            let Some(end) = after.find(']') else { break };
            let tag = &after[..end];
            let Some((m, sec)) = tag.split_once(':') else { break };
            match (m.trim().parse::<f64>(), sec.trim().parse::<f64>()) {
                (Ok(m), Ok(sec)) if m >= 0.0 && sec >= 0.0 => stamps.push(m * 60.0 + sec),
                _ => break, // a tag such as [ar:Artist], not a time
            }
            rest = after[end + 1..].trim_start();
        }
        let words: String = rest.chars().filter(|c| !c.is_control()).take(300).collect();
        for t in stamps {
            out.push((t, words.trim().to_string()));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// The artist and song to look lyrics up by, from what the player shows. YouTube titles often
/// carry "Artist - Song (Official Video) [4K] ft. X"; the artist may be a "- Topic" channel or
/// "VEVO" name.
pub fn lyric_query(artist: &str, title: &str) -> (String, String) {
    let mut artist = clean_name(artist).trim_end_matches(" - Topic").to_string();
    for tail in ["VEVO", "Vevo", "Official"] {
        if let Some(a) = artist.strip_suffix(tail) {
            artist = a.trim().to_string();
        }
    }
    let mut song = clean_name(title);
    // "Artist - Song": take the song part (and the artist, if we have none).
    for dash in [" - ", " – ", " — "] {
        if let Some((left, right)) = song.clone().split_once(dash) {
            if artist.is_empty() || left.to_lowercase().contains(&artist.to_lowercase()) || artist.to_lowercase().contains(&left.to_lowercase()) {
                if artist.is_empty() {
                    artist = left.trim().to_string();
                }
                song = right.trim().to_string();
            }
            break;
        }
    }
    // Drop bracketed extras that aren't part of the song's name.
    let noise = ["official", "video", "audio", "lyric", "visualizer", "hd", "4k", "remaster", "live", "mv", "m/v", "explicit", "clean", "music video"];
    let mut cleaned = String::new();
    let mut depth = 0;
    let mut chunk = String::new();
    for c in song.chars() {
        match c {
            '(' | '[' => { if depth == 0 { cleaned.push_str(&chunk); chunk.clear(); } else { chunk.push(c); } depth += 1; if depth == 1 { chunk.push(c); } }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                chunk.push(c);
                if depth == 0 {
                    let low = chunk.to_lowercase();
                    if !noise.iter().any(|n| low.contains(n)) {
                        cleaned.push_str(&chunk);
                    }
                    chunk.clear();
                }
            }
            _ => chunk.push(c),
        }
    }
    if depth == 0 { cleaned.push_str(&chunk); }
    // "ft." / "feat." guests aren't part of the title LRCLIB knows.
    let low = cleaned.to_lowercase();
    let cut = [" ft. ", " feat. ", " ft ", " featuring "].iter().filter_map(|f| low.find(f)).min();
    if let Some(i) = cut {
        cleaned.truncate(i);
    }
    let song = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    (artist.trim().to_string(), song)
}

/// The best of LRCLIB's search results: synced lyrics first, then the closest length to the song
/// (within 6 s when we know it), then plain lyrics.
pub fn pick_lyrics(results: &serde_json::Value, duration: f64) -> Option<serde_json::Value> {
    let list = results.as_array()?;
    let fits = |r: &serde_json::Value| duration <= 0.0 || r["duration"].as_f64().is_some_and(|d| (d - duration).abs() <= 6.0);
    let gap = |r: &serde_json::Value| if duration > 0.0 { (r["duration"].as_f64().unwrap_or(1e9) - duration).abs() } else { 0.0 };
    let has = |r: &serde_json::Value, k: &str| r[k].as_str().is_some_and(|t| !t.trim().is_empty());
    let mut best: Option<&serde_json::Value> = None;
    for r in list.iter().filter(|r| fits(r) && (has(r, "syncedLyrics") || has(r, "plainLyrics") || r["instrumental"] == true)) {
        let score = |x: &serde_json::Value| (if has(x, "syncedLyrics") { 0 } else { 1 }, gap(x));
        if best.is_none_or(|b| score(r).0 < score(b).0 || (score(r).0 == score(b).0 && score(r).1 < score(b).1)) {
            best = Some(r);
        }
    }
    best.cloned()
}

/// What LYR-1 shows, from one LRCLIB record: {"synced":[[secs,line]…]} or {"plain":"…"} or
/// {"instrumental":true}, plus the names it matched.
pub fn lyrics_view(record: &serde_json::Value) -> serde_json::Value {
    let synced = parse_lrc(record["syncedLyrics"].as_str().unwrap_or(""));
    let mut v = serde_json::json!({
        "artist": record["artistName"].as_str().unwrap_or(""),
        "track": record["trackName"].as_str().unwrap_or(""),
    });
    if !synced.is_empty() {
        v["synced"] = serde_json::json!(synced);
    } else if let Some(p) = record["plainLyrics"].as_str().filter(|p| !p.trim().is_empty()) {
        v["plain"] = serde_json::json!(p.chars().take(20000).collect::<String>());
    } else if record["instrumental"] == true {
        v["instrumental"] = serde_json::json!(true);
    } else {
        v["none"] = serde_json::json!(true);
    }
    v
}

/// The process id in a Sidechain control socket's name, `sidechain-<pid>.sock`.
pub fn socket_pid(name: &str) -> Option<u32> {
    name.strip_prefix("sidechain-")?.strip_suffix(".sock")?.parse().ok()
}

/// How long a Claude lookup usually takes here: the median of the recent ones, or 32 s at first.
pub fn info_estimate(recent: &[f64]) -> f64 {
    let mut v: Vec<f64> = recent.iter().copied().filter(|s| s.is_finite() && *s > 3.0 && *s < 200.0).collect();
    if v.is_empty() {
        return 32.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2].round()
}

/// `key = "#RRGGBB"` from a theme's colors.toml.
pub fn toml_color(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        if k.trim() != key {
            return None;
        }
        let v = v.trim().trim_matches('"');
        (v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit())).then(|| v.to_string())
    })
}

/// Artist Info as a Markdown note people can read and edit.
pub fn info_to_md(a: &serde_json::Value) -> String {
    let text = |k: &str| a[k].as_str().unwrap_or("").trim().to_string();
    let via = text("via");
    let via = if via.is_empty() { "Claude".to_string() } else { via };
    let mut md = format!("# {}\n\n> {}\n\nLooked up: {}\nVia: {}\n\n## History\n\n{}\n\n## Where are they now\n\n{}\n\n## Top songs\n\n",
        text("artist"), text("tagline").replace('\n', " "), text("looked_up"), via, text("history"), text("where_now"));
    for (i, s) in a["top_songs"].as_array().cloned().unwrap_or_default().iter().enumerate() {
        let title = s["title"].as_str().unwrap_or("").replace('\n', " ");
        let year = s["year"].as_str().unwrap_or("").trim().to_string();
        md += &if year.is_empty() { format!("{}. {}\n", i + 1, title) } else { format!("{}. {} ({})\n", i + 1, title, year) };
    }
    md += "\n## Sources\n\n";
    for s in a["sources"].as_array().cloned().unwrap_or_default() {
        let title = s["title"].as_str().unwrap_or("").replace(['[', ']'], "").replace('\n', " ");
        md += &format!("- [{}]({})\n", title, s["url"].as_str().unwrap_or(""));
    }
    md
}

/// The note read back. None if it isn't one of ours.
pub fn md_to_info(md: &str) -> Option<serde_json::Value> {
    let mut artist = None;
    let (mut tagline, mut looked_up, mut via) = (String::new(), String::new(), String::from("Claude"));
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    for line in md.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            sections.push((h.trim().to_lowercase(), Vec::new()));
        } else if let Some((_, body)) = sections.last_mut() {
            body.push(line.to_string());
        } else if let Some(t) = line.strip_prefix("# ") {
            artist = Some(t.trim().to_string());
        } else if let Some(t) = line.strip_prefix("> ") {
            tagline = t.trim().to_string();
        } else if let Some(t) = line.strip_prefix("Looked up:") {
            looked_up = t.trim().to_string();
        } else if let Some(t) = line.strip_prefix("Via:") {
            via = t.trim().to_string();
        }
    }
    let section = |name: &str| sections.iter().find(|(h, _)| h == name).map(|(_, b)| b.clone()).unwrap_or_default();
    let prose = |name: &str| section(name).join("\n").trim().to_string();
    let songs: Vec<serde_json::Value> = section("top songs").iter().filter_map(|l| {
        let (num, rest) = l.trim().split_once(". ")?;
        num.parse::<u32>().ok()?;
        let (title, year) = match rest.rsplit_once(" (") {
            Some((t, y)) if y.ends_with(')') && y.len() <= 12 && y.chars().next().is_some_and(|c| c.is_ascii_digit()) => (t, y.trim_end_matches(')')),
            _ => (rest, ""),
        };
        Some(serde_json::json!({ "title": title.trim(), "year": year }))
    }).collect();
    let sources: Vec<serde_json::Value> = section("sources").iter().filter_map(|l| {
        let (title, url) = l.trim().strip_prefix("- [")?.split_once("](")?;
        let url = url.strip_suffix(')')?;
        (url.starts_with("https://") || url.starts_with("http://")).then(|| serde_json::json!({ "title": title, "url": url }))
    }).collect();
    Some(serde_json::json!({
        "found": true, "artist": artist?, "tagline": tagline, "looked_up": looked_up, "via": via,
        "history": prose("history"), "where_now": prose("where are they now"),
        "top_songs": songs, "sources": sources,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides_out_when_idle_and_lingers_after_you_move() {
        let t = Instant::now();
        let mut v = Visibility::default();
        assert!(!v.visible(t));
        v.set_idle(true, t);
        assert!(v.visible(t));
        v.set_idle(false, t);
        assert!(v.visible(t + Duration::from_secs(2)));
        assert!(!v.visible(t + Duration::from_secs(4)));
    }

    #[test]
    fn the_cursor_over_it_holds_it_open() {
        let t = Instant::now();
        let mut v = Visibility::default();
        v.set_idle(true, t);
        v.set_idle(false, t);
        v.hover = true;
        assert!(v.visible(t + Duration::from_secs(60)));
    }

    #[test]
    fn the_music_button_opens_and_closes_it() {
        let t = Instant::now();
        let mut v = Visibility::default();
        v.toggle(t);
        assert!(v.visible(t + Duration::from_secs(600)), "a click holds it open");
        v.toggle(t);
        assert!(!v.visible(t), "a second click puts it away");
    }

    #[test]
    fn the_music_button_can_dismiss_an_idle_panel() {
        let t = Instant::now();
        let mut v = Visibility::default();
        v.set_idle(true, t);
        assert!(v.visible(t));
        v.toggle(t);
        assert!(!v.visible(t));
    }

    #[test]
    fn fullscreen_blocks_idle_but_not_a_click() {
        let t = Instant::now();
        let mut v = Visibility { fullscreen: true, ..Default::default() };
        v.set_idle(true, t);
        assert!(!v.visible(t));
        v.pinned = true;
        assert!(v.visible(t));
    }

    #[test]
    fn panel_width_is_a_share_of_the_screen() {
        assert_eq!(panel_width(1200.0, 0.35), 420);
        assert_eq!(panel_width(1200.0, 0.25), 360, "never narrower than the rack");
    }

    #[test]
    fn the_ease_runs_from_away_to_fully_out() {
        assert_eq!(panel_ease(0.0), 0.0);
        assert_eq!(panel_ease(1.0), 1.0);
        assert!(panel_ease(0.5) > 0.5, "moves fast early");
    }

    #[test]
    fn artist_comes_from_the_tag_then_the_channel() {
        let tagged = serde_json::json!({"Artist": "Seatbelts, Yoko Kanno", "Uploader": "SEATBELTS - Topic"});
        assert_eq!(artist_from(&tagged), "Seatbelts, Yoko Kanno");
        assert_eq!(artist_from(&serde_json::json!({"uploader": "SEATBELTS - Topic"})), "SEATBELTS");
        assert_eq!(artist_from(&serde_json::json!({"uploader": "Midnight Goth Community"})), "Midnight Goth Community");
        assert_eq!(artist_from(&serde_json::Value::Null), "");
    }

    #[test]
    fn the_flyout_rectangle_is_measured_from_the_corner() {
        let (screen, size, margins) = ((1200.0, 675.0), (300.0, 675.0), (0.0, 0.0));
        assert!(!in_corner_window((285.0, 479.0), screen, size, margins), "far left of the panel");
        assert!(in_corner_window((1000.0, 400.0), screen, size, margins));
        assert!(in_corner_window((1199.0, 674.0), screen, size, margins));
        assert!(!in_corner_window((899.0, 400.0), screen, size, margins), "just outside it");
        assert_eq!(parse_cursor("285, 479\n"), Some((285.0, 479.0)));
        assert_eq!(parse_cursor("nonsense"), None);
    }

    #[test]
    fn slide_stops_at_its_target_instead_of_shaking() {
        assert_eq!(approach(1.0, 1.0, 0.05), 1.0);
        assert_eq!(approach(0.0, 0.0, 0.05), 0.0);
        assert_eq!(approach(0.98, 1.0, 0.05), 1.0);
        assert_eq!(approach(0.02, 0.0, 0.05), 0.0);
        assert_eq!(approach(0.5, 1.0, 0.1), 0.6);
    }

    #[test]
    fn leveler_is_metered_and_splits_the_chain() {
        let fx = serde_json::json!({
            "cables": [["deck.out", "comp.in"], ["comp.out", "level.in"], ["level.out", "width.in"], ["width.out", "mix.in"]],
            "params": {"level": {"target": -16, "smooth": 50}, "width": {"width": 150}},
        });
        assert!(leveler_on(&fx));
        let f = audio_filter(&[0.0; 6], &fx);
        let (comp, lvin, lv, lvout, width) = (f.find("acompressor").unwrap(), f.find("@lvin:").unwrap(), f.find("dynaudnorm=f=150:g=25:").unwrap(), f.find("@lvout:").unwrap(), f.find("extrastereo").unwrap());
        assert!(comp < lvin && lvin < lv && lv < lvout && lvout < width, "{f}");
        assert!(f.contains("r=0.1585"), "{f}");
        assert!(f.ends_with("alimiter=level=0:limit=0.97]"), "{f}");
        // Leveler alone, nothing before it: no empty lavfi=[] entry.
        let alone = serde_json::json!({"cables": [["deck.out", "level.in"], ["level.out", "mix.in"]], "params": {"level": {"smooth": 0}}});
        let f = audio_filter(&[0.0; 6], &alone);
        assert!(f.starts_with("@lvin:") && f.contains("g=9:") && !f.contains("lavfi=[]"), "{f}");
        let s = serde_json::json!({"level": {"smooth": 100, "target": -99}});
        let p = fx_part("level", &s).unwrap();
        assert!(p.contains("g=41:") && p.contains("r=0.0631"), "{p}");
    }

    #[test]
    fn up_next_only_touches_what_comes_after() {
        let t = |id: &str| Track { id: id.into(), title: id.to_uppercase(), stream: None };
        let ids = |v: &Vec<Track>| v.iter().map(|x| x.id.as_str()).collect::<Vec<_>>().join("");
        let mut q = vec![t("a"), t("b"), t("c"), t("d"), t("e")];
        assert!(!queue_move(&mut q, Some(1), 1, 3), "the playing song stays put");
        assert!(!queue_move(&mut q, Some(1), 3, 0), "nothing moves before it");
        assert!(queue_move(&mut q, Some(1), 4, 2));
        assert_eq!(ids(&q), "abecd");
        assert!(!queue_remove(&mut q, Some(1), 1));
        assert!(queue_remove(&mut q, Some(1), 3));
        assert_eq!(ids(&q), "abed");
        let added = queue_radio(&mut q, Some(1), vec![t("b"), t("x"), t("a"), t("y"), t("x")]);
        assert_eq!((ids(&q), added), ("abxy".to_string(), 2));
        assert_eq!(radio_url("qeMFqkcPYcg").unwrap(), "https://music.youtube.com/watch?v=qeMFqkcPYcg&list=RDAMVMqeMFqkcPYcg");
        assert!(radio_url("x&list=evil").is_none());
    }

    #[test]
    fn lrc_lines_parse_and_sort() {
        let l = parse_lrc("[ar:Eurythmics]\n[00:12.42] Who am I to disagree\n[00:08.97] Sweet dreams are made of this\n[01:00.00][02:00.50]Chorus\n[03:10.00]\nno stamp");
        assert_eq!(l.len(), 5);
        assert_eq!(l[0], (8.97, "Sweet dreams are made of this".to_string()));
        assert_eq!(l[2], (60.0, "Chorus".to_string()));
        assert_eq!(l[3].0, 120.5);
        assert_eq!(l[4], (190.0, String::new()));
    }

    #[test]
    fn lyric_queries_lose_youtube_noise() {
        assert_eq!(lyric_query("EurythmicsVEVO", "Eurythmics - Sweet Dreams (Are Made Of This) (Official Video)"), ("Eurythmics".into(), "Sweet Dreams (Are Made Of This)".into()));
        assert_eq!(lyric_query("", "Daft Punk - Get Lucky ft. Pharrell Williams [4K Remaster]"), ("Daft Punk".into(), "Get Lucky".into()));
        assert_eq!(lyric_query("Fleetwood Mac - Topic", "Dreams (2004 Remaster)"), ("Fleetwood Mac".into(), "Dreams".into()));
        assert_eq!(lyric_query("Some Channel", "Other Band - Song"), ("Some Channel".into(), "Other Band - Song".into()), "a dash that isn't the artist stays");
    }

    #[test]
    fn best_lyrics_prefer_synced_and_close_length() {
        let r = serde_json::json!([
            {"trackName":"A","duration":295.0,"syncedLyrics":"[00:01.00]x","plainLyrics":"x"},
            {"trackName":"B","duration":217.0,"syncedLyrics":"","plainLyrics":"y"},
            {"trackName":"C","duration":218.0,"syncedLyrics":"[00:01.00]z","plainLyrics":"z"},
        ]);
        assert_eq!(pick_lyrics(&r, 217.0).unwrap()["trackName"], "C");
        assert_eq!(pick_lyrics(&r, 0.0).unwrap()["syncedLyrics"], "[00:01.00]x");
        assert!(pick_lyrics(&r, 500.0).is_none());
        let v = lyrics_view(&r[1]);
        assert_eq!(v["plain"], "y");
        assert!(lyrics_view(&serde_json::json!({"instrumental":true}))["instrumental"] == true);
        assert_eq!(lyrics_view(&r[2])["synced"][0][1], "z");
    }

    #[test]
    fn info_steps_follow_claude() {
        let mut n = (0, 0);
        let ask = serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"WebSearch","input":{"query":"Fleetwood Mac 2026 news"}}]}});
        assert_eq!(info_step(&ask, &mut n).as_deref(), Some("Searching: Fleetwood Mac 2026 news"));
        info_step(&ask, &mut n);
        assert_eq!(n, (2, 0));
        let think = serde_json::json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]}});
        assert_eq!(info_step(&think, &mut n), None, "no results yet");
        let got = serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","content":"Web search results for query: x"}]}});
        assert_eq!(info_step(&got, &mut n).as_deref(), Some("Reading results · 1 of 2"));
        assert_eq!(info_step(&think, &mut n).as_deref(), Some("Putting it together"));
        let write = serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"StructuredOutput","input":{}}]}});
        assert_eq!(info_step(&write, &mut n).as_deref(), Some("Writing the notes"));
        let done = serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","content":"Structured output provided successfully"}]}});
        assert_eq!(info_step(&done, &mut n), None);
        assert_eq!(info_step(&serde_json::json!({"type":"result"}), &mut n), None);
        assert_eq!(socket_pid("sidechain-347080.sock"), Some(347080));
        assert_eq!(socket_pid("sidechain-x.sock"), None);
        assert_eq!(socket_pid("other-12.sock"), None);
        assert_eq!(info_estimate(&[]), 32.0);
        assert_eq!(info_estimate(&[30.7, 41.0, 28.2, 1.0, 900.0]), 31.0);
    }

    #[test]
    fn leveler_gain_reads_both_meters() {
        let m = |v: serde_json::Value| serde_json::json!({ "lavfi.astats.Overall.RMS_level": v });
        assert_eq!(leveler_gain(&m("-30.0".into()), &m("-16.0".into())), Some(14.0));
        assert_eq!(leveler_gain(&m((-10.0).into()), &m((-16.0).into())), Some(-6.0));
        assert_eq!(leveler_gain(&m("-inf".into()), &m("-16".into())), None);
        assert_eq!(leveler_gain(&serde_json::Value::Null, &m("-16".into())), None);
    }

    #[test]
    fn flat_eq_is_no_filter_and_boost_is_a_gain() {
        let none = serde_json::json!({});
        assert_eq!(audio_filter(&[0.0; 6], &none), "");
        let f = audio_filter(&[6.0, 0.0, 0.0, 0.0, 0.0, -6.0], &none);
        assert!(f.contains("1b=1.995"), "{f}");
        assert!(f.contains("7b=1.000"), "{f}");
        assert!(f.contains("18b=0.501"), "{f}");
        assert!(f.ends_with("alimiter=level=0:limit=0.97]"), "{f}");
    }

    #[test]
    fn effects_follow_the_cable_order() {
        let fx = serde_json::json!({"cables": [["deck.out", "echo.in"], ["echo.out", "reverb.in"], ["reverb.out", "speed.in"], ["speed.out", "nope.in"]], "params": {}});
        let f = audio_filter(&[0.0; 6], &fx);
        let echo = f.find("aecho=1.0:0.9:300|600|900").unwrap();
        let reverb = f.find("aecho=1.0:0.9:29|").unwrap();
        assert!(echo < reverb, "{f}");
        assert!(!f.contains("nope"));
        assert_eq!(speed_of(&fx), 0.85);
        assert_eq!(speed_of(&serde_json::json!({"cables": [["deck.out", "echo.in"]]})), 1.0);
        let looped = serde_json::json!({"cables": [["deck.out", "echo.in"], ["echo.out", "reverb.in"], ["reverb.out", "echo.in"]]});
        assert_eq!(chain_of(&looped), vec!["echo", "reverb"], "a loop ends the chain");
        let unplugged = serde_json::json!({"cables": [["echo.out", "reverb.in"], ["reverb.out", "mix.in"]]});
        assert!(chain_of(&unplugged).is_empty(), "nothing leaves the deck, so nothing is patched");
    }

    #[test]
    fn effect_knobs_turn_into_safe_numbers() {
        let p = serde_json::json!({"width": {"width": 100}, "tape": {"warmth": 0, "wobble": 0, "crush": 0}, "comp": {"squash": 500, "makeup": 99}});
        assert_eq!(fx_part("width", &p), None, "100% width is no change");
        assert_eq!(fx_part("tape", &p), None);
        let c = fx_part("comp", &p).unwrap();
        assert!(c.contains("ratio=10.00") && c.contains("makeup=3.981"), "out-of-range knobs are clamped: {c}");
        assert_eq!(fx_part("reverb", &serde_json::json!({"reverb": {"mix": 0}})), None);
    }

    #[test]
    fn ducking_drops_fast_and_returns_slowly() {
        let mut g = 1.0;
        for _ in 0..4 { g = duck_step(g, true, 0.7, 1.5, 0.25); }
        assert!((g - 0.3).abs() < 1e-9, "down to the floor in a second: {g}");
        g = duck_step(g, false, 0.7, 1.5, 0.25);
        assert!(g > 0.3 && g < 0.5);
        for _ in 0..20 { g = duck_step(g, false, 0.7, 1.5, 0.25); }
        assert_eq!(g, 1.0);
        assert_eq!(duck_of(&serde_json::json!({"cables": [["apps.out", "duck.sc"]]})), (true, 0.7, 1.5));
        assert!(!duck_of(&serde_json::json!({"cables": [["deck.out", "mix.in"]]})).0);
    }

    #[test]
    fn track_lines_parse_and_junk_is_skipped() {
        let t = parse_tracks("abc\tTank!\nNA\tDeleted\nnonsense\n\tNo id\n");
        assert_eq!(t, vec![Track { id: "abc".into(), title: "Tank!".into(), stream: None }]);
    }

    #[test]
    fn search_text_is_encoded() {
        assert_eq!(search_url("love my way"), "https://music.youtube.com/search?q=love%20my%20way#songs");
        assert!(search_url("a&b=c").contains("a%26b%3Dc"));
    }

    #[test]
    fn names_are_cleaned_for_the_prompt() {
        assert_eq!(clean_name("  The \"Cure\"\n "), "The Cure");
        assert_eq!(clean_name(&"a".repeat(300)).len(), 120);
    }

    #[test]
    fn artist_file_names_are_tidy() {
        assert_eq!(slug("The Cure"), "the-cure");
        assert_eq!(slug("AC/DC!"), "ac-dc");
        assert_eq!(slug("Sigur Rós"), "sigur-rós");
        assert_eq!(slug("../.."), "unknown");
    }

    #[test]
    fn claude_answers_parse_and_bad_links_drop() {
        let reply = serde_json::json!({"is_error": false, "structured_output": {"found": true, "artist": "X", "sources": [
            {"title": "ok", "url": "https://en.wikipedia.org/wiki/X"}, {"title": "bad", "url": "javascript:alert(1)"}]}});
        let a = parse_info(&reply.to_string()).unwrap();
        assert_eq!(a["sources"].as_array().unwrap().len(), 1);
        let unknown = serde_json::json!({"structured_output": {"found": false}});
        assert!(parse_info(&unknown.to_string()).is_err());
        assert!(parse_info("not json").is_err());
        assert!(parse_info(r#"{"is_error": true}"#).is_err());
    }

    #[test]
    fn theme_colors_read_from_toml() {
        let t = "accent = \"#52E5D5\"\naccent_dim = \"#000000\"\nbad = \"red\"\n";
        assert_eq!(toml_color(t, "accent").as_deref(), Some("#52E5D5"));
        assert_eq!(toml_color(t, "bad"), None);
        assert_eq!(toml_color(t, "missing"), None);
    }

    #[test]
    fn artist_notes_round_trip_through_markdown() {
        let a = serde_json::json!({"artist": "The Cure", "tagline": "Post-punk from Crawley", "looked_up": "2026-11-28",
            "history": "First line.\n\nSecond paragraph.", "where_now": "Touring in 2027.",
            "top_songs": [{"title": "Lovesong", "year": "1989"}, {"title": "Close to Me (Remix)", "year": "1990"}, {"title": "Untitled", "year": ""}],
            "sources": [{"title": "Wiki [page]", "url": "https://en.wikipedia.org/wiki/The_Cure"}]});
        let md = info_to_md(&a);
        assert!(md.starts_with("# The Cure\n"));
        let back = md_to_info(&md).unwrap();
        assert_eq!(back["artist"], "The Cure");
        assert_eq!(back["tagline"], "Post-punk from Crawley");
        assert_eq!(back["looked_up"], "2026-11-28");
        assert_eq!(back["history"], "First line.\n\nSecond paragraph.");
        assert_eq!(back["where_now"], "Touring in 2027.");
        assert_eq!(back["top_songs"][1]["title"], "Close to Me (Remix)");
        assert_eq!(back["top_songs"][1]["year"], "1990");
        assert_eq!(back["top_songs"][2]["year"], "");
        assert_eq!(back["sources"][0]["title"], "Wiki page");
        assert!(md_to_info("just some text").is_none());
    }

    #[test]
    fn lineup_reads_like_a_sentence() {
        let band = serde_json::json!({"name": "The Cure", "type": "Group", "life-span": {"begin": "1978-01", "ended": false}});
        let rels = serde_json::json!({"relations": [
            {"type": "member of band", "direction": "backward", "ended": false, "artist": {"name": "Robert Smith"}},
            {"type": "member of band", "direction": "backward", "ended": true, "artist": {"name": "Lol Tolhurst"}},
            {"type": "producer", "direction": "backward", "ended": false, "artist": {"name": "Someone Else"}}]});
        assert_eq!(lineup_text(&band, &rels), "Still going, since 1978. Current lineup: Robert Smith. Past members include Lol Tolhurst.");
        let split = serde_json::json!({"name": "X", "type": "Group", "life-span": {"begin": "1990", "end": "2004-06-01", "ended": true}});
        assert_eq!(lineup_text(&split, &serde_json::json!({})), "The band split up in 2004.");
        let gone = serde_json::json!({"name": "Prince", "type": "Person", "life-span": {"begin": "1958", "end": "2016-04-21", "ended": true}});
        assert_eq!(lineup_text(&gone, &serde_json::json!({})), "Prince died in 2016.");
    }

    #[test]
    fn notes_remember_where_they_came_from() {
        let a = serde_json::json!({"artist": "X", "via": "Wikipedia + MusicBrainz"});
        assert_eq!(md_to_info(&info_to_md(&a)).unwrap()["via"], "Wikipedia + MusicBrainz");
        let old = "# X\n\nLooked up: 2026-11-28\n\n## History\n\nHi\n";
        assert_eq!(md_to_info(old).unwrap()["via"], "Claude");
    }

    #[test]
    fn login_failures_are_explained() {
        assert_eq!(login_problem("couldn't run yt-dlp: No such file"), "ytdlp");
        assert_eq!(login_problem("timed out"), "network");
        assert_eq!(login_problem("ERROR: failed to decrypt cookie with gnome keyring"), "keyring");
        assert_eq!(login_problem("ERROR: [youtube:tab] LM: The playlist does not exist."), "signin");
    }

    #[test]
    fn fetched_ahead_links_parse() {
        let out = "WARNING: something\nThe Cure\tLovesong\thttps://rr3.googlevideo.com/videoplayback?x=1&y=2\n";
        assert_eq!(parse_ready(out, false), Some(("The Cure".into(), "Lovesong".into(), "https://rr3.googlevideo.com/videoplayback?x=1&y=2".into())));
        assert_eq!(parse_ready("NA\tSong\thttps://a/b", false).unwrap().0, "");
        assert_eq!(parse_ready("SEATBELTS - Topic\tTank!\thttps://a/b", false).unwrap().0, "SEATBELTS");
        assert!(parse_ready("x\ty\tjavascript:alert(1)", false).is_none());
        assert!(parse_ready("x\ty\tfile:///etc/passwd", false).is_none(), "local files only from the test stand-in");
        assert!(parse_ready("x\ty\tfile:///tmp/a.wav", true).is_some());
        assert!(parse_ready("ERROR: Sign in to confirm", false).is_none());
    }

    #[test]
    fn link_expiry_is_read_from_the_link() {
        assert_eq!(link_expires("https://rr1.googlevideo.com/videoplayback?expire=1795900000&ei=x"), Some(1795900000));
        assert_eq!(link_expires("https://rr1.googlevideo.com/videoplayback?ei=x&expire=17"), Some(17));
        assert_eq!(link_expires("https://example.com/a?b=c"), None);
    }

    #[test]
    fn stations_parse_and_bad_ones_drop() {
        let json = r#"[
            {"stationuuid":"d284-20a4","name":"101 SMOOTH JAZZ","url_resolved":"http://jking.cdnstream1.com/b22139_128mp3","tags":"easy listening,jazz,smooth jazz,more","countrycode":"US","codec":"MP3","bitrate":192},
            {"stationuuid":"d284-20a4","name":"dupe","url_resolved":"http://a/b"},
            {"stationuuid":"aaaa","name":"Bad","url_resolved":"file:///etc/passwd"},
            {"stationuuid":"bbbb","name":"Bad 2","url_resolved":"javascript:alert(1)"},
            {"stationuuid":"cc'; drop","name":"Bad id","url_resolved":"https://x/y"},
            {"stationuuid":"dddd","name":"","url_resolved":"https://x/y"}]"#;
        let s = parse_stations(json);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "101 SMOOTH JAZZ");
        assert_eq!(s[0].tags, "easy listening, jazz, smooth jazz");
        assert!(parse_stations("not json").is_empty());
    }

    #[test]
    fn now_playing_lines_split_into_artist_and_title() {
        assert_eq!(split_now_playing("The Cure - Lovesong"), ("The Cure".into(), "Lovesong".into()));
        assert_eq!(split_now_playing("Morning Show with Dave"), ("".into(), "Morning Show with Dave".into()));
        assert_eq!(split_now_playing(" - "), ("".into(), "-".into()));
    }
}
