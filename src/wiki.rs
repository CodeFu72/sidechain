//! Artist Info without AI: Wikipedia for the story, MusicBrainz for the lineup and years, and a
//! YouTube Music search for the songs people play most. Free, and it needs no account.

use std::process::Command;
use std::time::Duration;

const AGENT: &str = concat!("Sidechain/", env!("CARGO_PKG_VERSION"), " ( https://github.com/CodeFu72/sidechain )");

fn get(url: &str) -> Option<serde_json::Value> {
    let out = Command::new("curl")
        .args(["-sfLg", "--max-time", "15", "-A", AGENT, url])
        .output()
        .ok()?;
    let v = serde_json::from_slice(&out.stdout).ok();
    if v.is_none() {
        eprintln!("sidechain: {url} -> curl {:?}", out.status.code());
    }
    v
}

/// MusicBrainz turns busy clients away for a moment; wait and ask again, a few times.
fn musicbrainz(url: &str) -> Option<serde_json::Value> {
    for wait in [0u64, 1500, 3000, 5000] {
        std::thread::sleep(Duration::from_millis(wait));
        if let Some(v) = get(url) {
            return Some(v);
        }
    }
    None
}

/// Does a Wikipedia page's one-line description say it's about a music act (not a song or album)?
pub fn is_music_act(description: &str) -> bool {
    let d = description.to_lowercase();
    let act = ["band", "musician", "singer", "rapper", "group", "duo", "trio", "dj", "producer", "composer", "songwriter", "artist", "vocalist", "guitarist", "drummer", "pianist", "orchestra", "ensemble", "collective"];
    let thing = ["song", "album", "single", "film", "episode", "soundtrack", "ep", "game"];
    let words: Vec<&str> = d.split(|c: char| !c.is_alphanumeric()).collect();
    act.iter().any(|w| words.contains(w)) && !thing.iter().any(|w| words.contains(w))
}

/// The artist's own Wikipedia page: their name as a title first, then the usual "(band)" style
/// titles, then search results; the first one described as a music act wins.
fn find_page(artist: &str) -> Option<(String, serde_json::Value)> {
    let mut candidates: Vec<String> = [artist.to_string()].into_iter()
        .chain(["band", "musician", "singer", "rapper", "DJ", "group"].iter().map(|k| format!("{artist} ({k})")))
        .collect();
    let q = crate::logic::pct(artist);
    if let Some(search) = get(&format!("https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch={q}%20music&srlimit=5&format=json")) {
        for r in search["query"]["search"].as_array().cloned().unwrap_or_default() {
            if let Some(t) = r["title"].as_str() {
                candidates.push(t.to_string());
            }
        }
    }
    let mut seen = Vec::new();
    for title in candidates {
        if seen.contains(&title) || seen.len() >= 10 {
            continue;
        }
        seen.push(title.clone());
        let Some(summary) = get(&format!("https://en.wikipedia.org/api/rest_v1/page/summary/{}", crate::logic::pct(&title.replace(' ', "_")))) else { continue };
        if summary["type"].as_str() == Some("standard") && is_music_act(summary["description"].as_str().unwrap_or("")) {
            let real = summary["title"].as_str().unwrap_or(&title).to_string();
            return Some((real, summary));
        }
    }
    None
}

pub fn lookup(artist: &str, cookies: Option<&str>) -> Result<serde_json::Value, String> {
    let q = crate::logic::pct(artist);
    let (title, summary) = find_page(artist).ok_or("Wikipedia has no page for this artist.")?;
    let t = crate::logic::pct(&title);
    let page = get(&format!("https://en.wikipedia.org/w/api.php?action=query&prop=extracts&exintro=1&explaintext=1&redirects=1&titles={t}&format=json"))
        .ok_or("Wikipedia didn't answer.")?;
    let history = page["query"]["pages"].as_object().and_then(|p| p.values().next()).and_then(|p| p["extract"].as_str()).unwrap_or("").trim().to_string();
    let wiki_url = summary["content_urls"]["desktop"]["page"].as_str().map(str::to_string)
        .unwrap_or_else(|| format!("https://en.wikipedia.org/wiki/{}", title.replace(' ', "_")));
    if history.is_empty() {
        return Err("Wikipedia has no page for this artist.".into());
    }

    // MusicBrainz: years active and who's in the band. It asks for one request a second.
    let mut where_now = String::new();
    let mut sources = vec![serde_json::json!({ "title": format!("Wikipedia: {title}"), "url": wiki_url })];
    let mb_search = format!("https://musicbrainz.org/ws/2/artist/?query=artist:%22{q}%22&limit=1&fmt=json");
    let found = musicbrainz(&mb_search);
    if let Some(found) = found {
        let a = &found["artists"][0];
        if let Some(id) = a["id"].as_str() {
            std::thread::sleep(Duration::from_millis(1100));
            let full = musicbrainz(&format!("https://musicbrainz.org/ws/2/artist/{id}?inc=artist-rels&fmt=json")).unwrap_or_default();
            where_now = crate::logic::lineup_text(a, &full);
            sources.push(serde_json::json!({ "title": format!("MusicBrainz: {}", a["name"].as_str().unwrap_or(artist)), "url": format!("https://musicbrainz.org/artist/{id}") }));
        }
    }
    if where_now.is_empty() {
        where_now = "Wikipedia doesn't say what they're doing now. With Claude Code installed, Artist Info can search the latest news.".into();
    }

    let songs = crate::library::top_songs(artist, cookies).unwrap_or_else(|e| {
        eprintln!("sidechain: top songs: {e}");
        Vec::new()
    });
    Ok(serde_json::json!({
        "found": true,
        "artist": title,
        "tagline": summary["description"].as_str().unwrap_or(""),
        "history": history,
        "where_now": where_now,
        "top_songs": songs.iter().take(8).map(|t| serde_json::json!({ "title": t.title, "year": "" })).collect::<Vec<_>>(),
        "sources": sources,
        "via": "Wikipedia + MusicBrainz",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_acts_are_told_from_songs_and_albums() {
        assert!(is_music_act("English electronic band"));
        assert!(is_music_act("American singer-songwriter (born 1989)"));
        assert!(is_music_act("French DJ and record producer"));
        assert!(!is_music_act("2017 song by Depeche Mode"));
        assert!(!is_music_act("1990 studio album by Depeche Mode"));
        assert!(!is_music_act("Topics referred to by the same term"));
        assert!(!is_music_act("Bandit in folklore"));
    }
}
