//! Internet radio from Radio Browser (radio-browser.info): a free, community-run directory of
//! stations with an open API. No account, no key. mpv plays the streams directly, so the whole
//! rack works on them.

use crate::library::Msg;
use crate::logic::{parse_stations, pct};
use std::process::Command;
use std::sync::mpsc::Sender;

const API: &str = "https://all.api.radio-browser.info/json";
const AGENT: &str = concat!("Sidechain/", env!("CARGO_PKG_VERSION"), " ( https://github.com/CodeFu72/sidechain )");

fn get(path: &str) -> Option<String> {
    let out = Command::new("curl").args(["-sfLg", "--max-time", "12", "-A", AGENT, &format!("{API}{path}")]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

fn send(tx: &Sender<Msg>, job: impl FnOnce() -> Result<Msg, String> + Send + 'static) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(job().unwrap_or_else(Msg::Problem));
    });
}

/// The most played stations right now.
pub fn top(tx: &Sender<Msg>) {
    send(tx, || {
        let json = get("/stations/topclick/60?hidebroken=true").ok_or("Radio Browser didn't answer.")?;
        Ok(Msg::Stations(parse_stations(&json)))
    });
}

/// Stations whose name or genre matches, most played first.
pub fn search(tx: &Sender<Msg>, query: String) {
    send(tx, move || {
        let q = pct(&query.chars().take(80).collect::<String>());
        let common = "&limit=40&hidebroken=true&order=clickcount&reverse=true";
        let by_name = get(&format!("/stations/search?name={q}{common}")).ok_or("Radio Browser didn't answer.")?;
        let by_tag = get(&format!("/stations/search?tag={q}{common}")).unwrap_or_default();
        let mut all = parse_stations(&by_name);
        for s in parse_stations(&by_tag) {
            if !all.iter().any(|a| a.uuid == s.uuid) {
                all.push(s);
            }
        }
        Ok(Msg::Stations(all))
    });
}

/// Tell Radio Browser a station was played (how it ranks stations). Fire and forget.
pub fn count_play(uuid: String) {
    if uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') && !uuid.is_empty() {
        std::thread::spawn(move || {
            let _ = get(&format!("/url/{uuid}"));
        });
    }
}
