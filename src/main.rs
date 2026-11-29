// Sidechain: your music in a studio rack that slides out from the right when you step away.
// Real knobs for volume and EQ, and an Artist Info unit that looks up the band with Claude.
// The music button calls it in and out.

mod beat;
mod deps;
mod duck;
mod gate;
mod hypr;
mod idle;
mod info;
mod library;
mod logic;
mod lyrics;
mod midi;
mod player;
mod radio;
mod remote;
mod store;
mod theme;
mod wiki;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use webkit6::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use library::Msg;
use logic::{Track, Visibility};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const APP_ID: &str = "io.github.CodeFu72.Sidechain";
const LOCKED: f64 = 0.18;
const SUMMON_FOR: Duration = Duration::from_secs(8);
const SLIDE_SECONDS: f64 = 0.42;
const SLIDE_FRAME: Duration = Duration::from_millis(16);
const BUTTON_GAP: i32 = 8;
const FLYOUT: &str = include_str!("../ui/flyout.html");
const ORBITRON: &[u8] = include_bytes!("../ui/fonts/Orbitron.ttf");
const GROTESK: &[u8] = include_bytes!("../ui/fonts/SpaceGrotesk.ttf");
const CSS: &str = r#"
window.sidechain-tab { background: none; }
window.sidechain-panel { background: #16171a; }
"#;

/// A font as a data URL, so the page carries everything it needs.
fn font_url(bytes: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 40);
    out.push_str("data:font/ttf;base64,");
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(CHARS[(n >> 18) as usize & 63] as char);
        out.push(CHARS[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { CHARS[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { CHARS[n as usize & 63] as char } else { '=' });
    }
    out
}

/// The music button, lit in the theme's accent like a rack LED.
fn tab_style(theme: &serde_json::Value) -> String {
    let led = theme["--led"].as_str().unwrap_or("#ffb238");
    format!(
        "window.sidechain-tab {{ background: linear-gradient(180deg, #3a3c41, #1d1e22); border: 1px solid #0b0b0c; border-radius: 10px; color: {led}; \
         font-size: 21px; font-weight: 700; box-shadow: inset 0 1px 0 alpha(white, .18), inset 0 0 0 2px alpha({led}, .55), inset 0 0 14px alpha({led}, .35); }}"
    )
}

fn flyout_page(theme: &serde_json::Value) -> String {
    FLYOUT
        .replace("/*ORBITRON*/", &font_url(ORBITRON))
        .replace("/*GROTESK*/", &font_url(GROTESK))
        .replace("/*THEME*/{}", &theme.to_string().replace("</", "<\\/"))
        .replace("\"/*TAB*/\"", &serde_json::to_string(&std::env::var("SIDECHAIN_TAB").unwrap_or_default()).unwrap_or_default().replace("</", "<\\/"))
}

/// Open a source link in the browser. Only web links.
fn open_link(url: &str) {
    if (url.starts_with("https://") || url.starts_with("http://")) && !url.chars().any(char::is_whitespace) {
        let _ = std::process::Command::new("xdg-open").arg(url).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }
}

/// Call `sidechain.<name>(...)` in the flyout page. A call before the page is ready is harmless:
/// the page asks for everything again once it has loaded.
fn call(web: &webkit6::WebView, name: &str, args: &[serde_json::Value]) {
    let joined = args.iter().map(|a| a.to_string().replace("</", "<\\/")).collect::<Vec<_>>().join(",");
    let script = format!("window.sidechain && sidechain.{name}({joined})");
    web.evaluate_javascript(&script, None, None, None::<&gtk4::gio::Cancellable>, |_| {});
}

/// The focused monitor as (left, top, width, height) in logical pixels.
fn focused_screen() -> Option<(f64, f64, f64, f64)> {
    let out = std::process::Command::new("hyprctl").args(["monitors", "-j"]).output().ok()?;
    let all: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    // SIDECHAIN_MONITOR puts a test copy on a hidden screen.
    let wanted = std::env::var("SIDECHAIN_MONITOR").ok();
    let m = all.as_array()?.iter().find(|m| match &wanted {
        Some(name) => m["name"].as_str() == Some(name.as_str()),
        None => m["focused"].as_bool() == Some(true),
    })?;
    let scale = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
    Some((m["x"].as_f64()?, m["y"].as_f64()?, m["width"].as_f64()? / scale, m["height"].as_f64()? / scale))
}

/// Whether the cursor is really over the panel. GTK reports the pointer as inside a layer window the
/// moment it maps, even from across the screen, so measure instead.
fn cursor_over_panel(screen: (f64, f64, f64, f64), size: (i32, i32)) -> Option<bool> {
    let out = std::process::Command::new("hyprctl").arg("cursorpos").output().ok()?;
    let cursor = logic::parse_cursor(&String::from_utf8_lossy(&out.stdout))?;
    let corner = (screen.0 + screen.2, screen.1 + screen.3);
    Some(logic::in_corner_window(cursor, corner, (size.0 as f64, size.1 as f64), (0.0, 0.0)))
}

/// SIDECHAIN_TEST_ARTIST="Artist|Song" stands in for the playing track, for testing Artist Info without a login.
fn test_track() -> Option<(String, String)> {
    let v = std::env::var("SIDECHAIN_TEST_ARTIST").ok()?;
    let (a, t) = v.split_once('|').unwrap_or((v.as_str(), ""));
    Some((a.to_string(), t.to_string()))
}

/// SIDECHAIN_DEMO=1: a made-up band and songs for screenshots, with no account and no network.
fn demo() -> bool {
    std::env::var("SIDECHAIN_DEMO").is_ok()
}

fn demo_tracks() -> Vec<Track> {
    ["Neon Harbor", "Patch Bay Blues", "Low Pass at Midnight", "Sidechain Summer", "Tape Hiss Lullaby", "Four on the Floor",
     "Analog Heart", "Signal Flow", "The Long Release", "Wobble Street", "Gain Staging", "Last Light on the Fader"]
        .iter().enumerate().map(|(i, t)| Track { id: format!("demo{i}"), title: t.to_string(), stream: None }).collect()
}

fn demo_info() -> serde_json::Value {
    serde_json::json!({
        "found": true, "artist": "The Patch Cables", "tagline": "Made-up synthwave band for Sidechain's demo mode",
        "history": "The Patch Cables are a pretend band that only exists inside Sidechain's demo mode. Real Artist Info looks up the artist that's playing, with Claude Code and web search or with Wikipedia and MusicBrainz, and keeps every answer as a Markdown note.",
        "where_now": "Still pretending. In real use this tab says what the band and its members are doing now, with dates, and notes anyone who has died.",
        "top_songs": [{"title": "Neon Harbor", "year": "2024"}, {"title": "Signal Flow", "year": "2025"}, {"title": "Analog Heart", "year": "2025"}],
        "sources": [], "looked_up": "2026-11-28", "via": "Demo", "cached": true,
    })
}

/// Send the EQ, effects and speed to mpv, or nothing at all while BYPASS is on.
fn apply_sound(p: &player::Player, set: &store::Settings) {
    if set.bypass {
        p.set_filter("");
        p.set_speed(1.0);
    } else {
        p.set_filter(&logic::audio_filter(&set.eq, &set.fx));
        p.set_speed(logic::speed_of(&set.fx));
    }
}

/// What the setup unit needs to show.
fn setup_info(settings: &store::Settings, remote: &remote::Remote) -> serde_json::Value {
    serde_json::json!({
        "source": settings.source,
        "browser": settings.cookie_source.split('+').next().unwrap_or(""),
        "remote_player": settings.remote_player,
        "info_source": settings.info_source,
        "deps": deps::report(),
        "browsers": deps::browsers(),
        "players": players_json(remote),
    })
}

fn players_json(remote: &remote::Remote) -> serde_json::Value {
    remote.players().into_iter().map(|(id, label)| serde_json::json!({ "id": id, "label": label })).collect()
}

/// Pin a layer window to a named monitor (for test copies on a hidden screen).
fn put_on_monitor(win: &impl IsA<gtk4::Window>, name: &str) {
    let Some(display) = gdk::Display::default() else { return };
    let monitors = display.monitors();
    for i in 0..monitors.n_items() {
        if let Some(m) = monitors.item(i).and_downcast::<gdk::Monitor>() {
            if m.connector().as_deref() == Some(name) {
                win.as_ref().set_monitor(Some(&m));
            }
        }
    }
}

fn activate(app: &gtk4::Application, summon: Rc<Cell<bool>>) {
    let vis = Rc::new(RefCell::new(Visibility::default()));
    let settings = store::load();
    let no_login = std::env::var("SIDECHAIN_NO_LOGIN").is_ok();
    let cookies: Rc<RefCell<Option<String>>> =
        Rc::new(RefCell::new(if no_login || settings.cookie_source.is_empty() { None } else { Some(settings.cookie_source.clone()) }));
    let remote = remote::Remote::start(&settings.remote_player, settings.source == "remote");
    let needs_setup = settings.source.is_empty() || std::env::var("SIDECHAIN_TAB").as_deref() == Ok("setup");

    let css = gtk4::CssProvider::new();
    css.load_from_string(CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(&display, &css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }

    let settings = Rc::new(RefCell::new(settings));
    let theme_now = theme::current();

    // Without mpv the rack still opens: setup's power check says what to install, and Remote works.
    let player = Rc::new(match player::Player::start(cookies.borrow().as_deref(), settings.borrow().volume) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("sidechain: {e}");
            player::Player::offline()
        }
    });
    {
        let set = settings.borrow();
        apply_sound(&player, &set);
    }
    let ducker = duck::watch();

    // ---- the panel: a rack of controls ----
    let screen = focused_screen().unwrap_or((0.0, 0.0, 1200.0, 675.0));
    let panel_px = Rc::new(Cell::new(logic::panel_width(screen.2, settings.borrow().panel_share)));
    let panel = gtk4::ApplicationWindow::builder().application(app).title("Sidechain").css_classes(["sidechain-panel"]).default_width(panel_px.get()).build();
    panel.init_layer_shell();
    panel.set_namespace(Some("sidechain-panel"));
    if let Ok(name) = std::env::var("SIDECHAIN_MONITOR") {
        put_on_monitor(&panel, &name);
    }
    panel.set_layer(Layer::Overlay);
    panel.set_anchor(Edge::Top, true);
    panel.set_anchor(Edge::Bottom, true);
    panel.set_anchor(Edge::Right, true);
    panel.set_margin(Edge::Right, -panel_px.get());
    panel.set_keyboard_mode(KeyboardMode::OnDemand);

    let beat_active = std::sync::Arc::new(gate::Gate::default());
    let heard = beat::follow(player.client_name.clone(), beat_active.clone());
    let (tx, rx) = mpsc::channel::<Msg>();
    let liked: Rc<RefCell<Vec<Track>>> = Rc::default();
    let playlists: Rc<RefCell<Vec<Track>>> = Rc::default();
    let results: Rc<RefCell<Vec<Track>>> = Rc::default();
    let typing = Rc::new(Cell::new(false));
    let started_now = Rc::new(Cell::new(false));
    let gain = Rc::new(Cell::new(1.0f64)); // the duck's current level, 1 = full volume
    let meters_on = Rc::new(Cell::new(false));
    // Q-8 Up Next: shown in the rack, and the queue version it last drew (MAX = draw again).
    let queue_on = Rc::new(Cell::new(false));
    let queue_drawn = Rc::new(Cell::new(u64::MAX));
    let midi_in = midi::watch();

    let manager = webkit6::UserContentManager::new();
    manager.register_script_message_handler("sidechain", None);
    let web = webkit6::WebView::builder().user_content_manager(&manager).build();
    web.set_background_color(&gdk::RGBA::new(0.086, 0.09, 0.1, 1.0));
    if std::env::var("SIDECHAIN_DEBUG").is_ok() {
        if let Some(ws) = webkit6::prelude::WebViewExt::settings(&web) {
            ws.set_enable_write_console_messages_to_stdout(true);
        }
    }
    web.load_html(&flyout_page(&theme_now), None);
    // Swallow touchpad pinches so the page can never zoom.
    let no_pinch = gtk4::GestureZoom::new();
    no_pinch.set_propagation_phase(gtk4::PropagationPhase::Capture);
    no_pinch.connect_begin(|g, _| { g.set_state(gtk4::EventSequenceState::Claimed); });
    panel.add_controller(no_pinch);
    panel.set_child(Some(&web));
    {
        let gain = gain.clone();
        let mtr = meters_on.clone();
        let (qon, qdrawn) = (queue_on.clone(), queue_drawn.clone());
        let vs = vis.clone();
        let begun = started_now.clone();
        let (a, p, st, l, pl, res, t, c, ty, w, r) = (app.clone(), player.clone(), settings.clone(), liked.clone(), playlists.clone(), results.clone(), tx.clone(), cookies.clone(), typing.clone(), web.clone(), remote.clone());
        manager.connect_script_message_received(Some("sidechain"), move |_, value| {
            let Ok(m) = serde_json::from_str::<serde_json::Value>(&value.to_str()) else { return };
            let remote_mode = st.borrow().source == "remote";
            let cookies_now = || c.borrow().clone();
            match m["cmd"].as_str().unwrap_or("") {
                "ready" => {
                    let set = st.borrow();
                    call(&w, "settings", &[serde_json::json!({ "volume": set.volume, "eq": set.eq, "fx": set.fx, "rack": set.rack, "patches": set.patches, "midi": set.midi, "idle_slide": set.idle_slide, "idle_secs": set.idle_secs, "bypass": set.bypass, "radio_favorites": set.radio_favorites, "source": set.source })]);
                    call(&w, "setup", &[setup_info(&set, &r), serde_json::json!(needs_setup)]);
                    call(&w, "list", &[serde_json::json!("liked"), serde_json::json!(*l.borrow())]);
                    if !pl.borrow().is_empty() {
                        call(&w, "list", &[serde_json::json!("playlists"), serde_json::json!(*pl.borrow())]);
                    }
                }
                "toggle" if remote_mode => r.toggle(),
                "next" if remote_mode => r.next(),
                "prev" if remote_mode => r.previous(),
                "seek" if remote_mode => r.seek(m["v"].as_f64().unwrap_or(0.0)),
                "toggle" => p.toggle_pause(),
                "next" => p.next(),
                "prev" => p.previous(),
                "shuffle" | "play" | "playlist" if remote_mode => {} // these play through YouTube Music
                "shuffle" => {
                    begun.set(true);
                    p.play(&l.borrow(), 0, true, true);
                }
                "quit" => a.quit(),
                "seek" => p.seek(m["v"].as_f64().unwrap_or(0.0)),
                "volume" => {
                    let v = m["v"].as_f64().unwrap_or(70.0);
                    if remote_mode {
                        r.set_volume(v / 100.0);
                        return;
                    }
                    p.set_volume(v * gain.get());
                    st.borrow_mut().volume = v;
                    store::save(&st.borrow());
                }
                "eq" => {
                    if let Ok(values) = serde_json::from_value::<[f64; 6]>(m["v"].clone()) {
                        let mut set = st.borrow_mut();
                        set.eq = values;
                        if !set.bypass {
                            apply_sound(&p, &set);
                        }
                        store::save(&set);
                    }
                }
                "fx" => {
                    let mut set = st.borrow_mut();
                    set.fx = m["v"].clone();
                    if !set.bypass {
                        apply_sound(&p, &set);
                    }
                    store::save(&set);
                }
                "rack" | "patches" | "midi_map" => {
                    let mut set = st.borrow_mut();
                    let v = m["v"].clone();
                    match m["cmd"].as_str() {
                        Some("rack") => set.rack = v,
                        Some("patches") => set.patches = v,
                        _ => set.midi = v,
                    }
                    store::save(&set);
                }
                "meters" => mtr.set(m["on"].as_bool().unwrap_or(false)),
                // ---- Q-8 Up Next ----
                "queue_on" => { qon.set(m["on"].as_bool().unwrap_or(false)); qdrawn.set(u64::MAX); }
                "q_move" | "q_remove" | "q_next" | "q_jump" if !remote_mode => {
                    let at = |k: &str| m[k].as_u64().map(|v| v as usize);
                    match (m["cmd"].as_str().unwrap_or(""), at("i"), at("to")) {
                        ("q_move", Some(i), Some(to)) => { p.queue_move(i, to); }
                        ("q_remove", Some(i), _) => { p.queue_remove(i); }
                        ("q_next", Some(i), _) => { p.queue_next(i); }
                        ("q_jump", Some(i), _) => p.queue_jump(i),
                        _ => {}
                    }
                    qdrawn.set(u64::MAX);
                }
                "q_radio" if !remote_mode => match p.current_song_id() {
                    Some(id) => library::start_radio(&t, cookies_now(), id),
                    None => call(&w, "note", &[serde_json::json!("Start radio works from a YouTube Music song.")]),
                },
                "bypass" => {
                    let mut set = st.borrow_mut();
                    set.bypass = m["on"].as_bool().unwrap_or(false);
                    apply_sound(&p, &set);
                    store::save(&set);
                }
                "idle" => {
                    let mut set = st.borrow_mut();
                    set.idle_slide = m["on"].as_bool().unwrap_or(false);
                    set.idle_secs = m["secs"].as_f64().unwrap_or(120.0).clamp(30.0, 3600.0);
                    store::save(&set);
                }
                "setup_done" => {
                    // First-run setup held the rack open; now it behaves normally again.
                    if std::env::var("SIDECHAIN_HOLD_FLYOUT").is_err() {
                        let mut v = vs.borrow_mut();
                        v.pinned = false;
                        v.greet(Instant::now(), Duration::from_secs(3));
                    }
                }
                "focus" => ty.set(m["on"].as_bool().unwrap_or(false)),
                "search" => library::search(&t, cookies_now(), m["q"].as_str().unwrap_or("").to_string()),
                "info" if demo() => {
                    let _ = t.send(Msg::Info(Ok(demo_info())));
                }
                "info" => {
                    let (artist, title) = if remote_mode {
                        let now = r.status.lock().map(|s| s.clone()).unwrap_or_default();
                        (now.artist, now.title)
                    } else {
                        let now = p.status.lock().map(|s| s.clone()).unwrap_or_default();
                        (now.artist, now.title)
                    };
                    let (artist, title) = test_track().unwrap_or((artist, title));
                    info::lookup(&t, artist, title, m["fresh"].as_bool().unwrap_or(false), cookies_now());
                }
                "lyrics" => {
                    // LYR-1 asks when the song changes (and only while it's in the rack).
                    let (artist, title, dur) = if remote_mode {
                        let now = r.status.lock().map(|s| s.clone()).unwrap_or_default();
                        (now.artist, now.title, now.dur)
                    } else {
                        let now = p.status.lock().map(|s| s.clone()).unwrap_or_default();
                        (now.artist, now.title, if now.station.is_empty() { now.dur } else { 0.0 })
                    };
                    let (artist, title) = test_track().unwrap_or((artist, title));
                    let key = m["key"].as_str().unwrap_or("").chars().take(300).collect();
                    lyrics::lookup(&t, key, artist, title, dur);
                }
                "playsong" if remote_mode => call(&w, "note", &[serde_json::json!("Top songs play through the YouTube Music source. In Remote mode, play them in your player.")]),
                "playsong" => library::play_song(&t, cookies_now(), m["q"].as_str().unwrap_or("").chars().take(200).collect()),
                // ---- first-run setup ----
                "setup" => call(&w, "setup", &[setup_info(&st.borrow(), &r), serde_json::json!(true)]),
                "login_test" => library::test_login(&t, m["browser"].as_str().unwrap_or("").to_string()),
                "players" => call(&w, "players", &[players_json(&r)]),
                "use_remote" => {
                    let player_name = m["player"].as_str().unwrap_or("").chars().take(200).collect::<String>();
                    {
                        let mut set = st.borrow_mut();
                        set.source = "remote".into();
                        set.remote_player = player_name.clone();
                        store::save(&set);
                    }
                    if let Ok(mut target) = r.target.lock() {
                        *target = player_name;
                    }
                    r.set_active(true);
                    store::forget_ready();
                    p.pause();
                    call(&w, "mode", &[serde_json::json!("remote")]);
                }
                // ---- internet radio ----
                "radio_top" => radio::top(&t),
                "radio_search" => radio::search(&t, m["q"].as_str().unwrap_or("").to_string()),
                "radio_play" if !remote_mode => {
                    // Only a station shaped like Radio Browser's, with a web stream, is played.
                    let station = serde_json::from_value::<logic::Station>(m["station"].clone()).ok()
                        .and_then(|s| logic::parse_stations(&serde_json::json!([{ "stationuuid": s.uuid, "name": s.name, "url_resolved": s.url, "tags": s.tags, "countrycode": s.country, "codec": s.codec, "bitrate": s.bitrate }]).to_string()).into_iter().next());
                    if let Some(station) = station {
                        begun.set(true);
                        p.play_station(&station);
                        radio::count_play(station.uuid.clone());
                        let mut set = st.borrow_mut();
                        set.last_station = Some(station);
                        store::save(&set);
                    }
                }
                "radio_favs" => {
                    let mut set = st.borrow_mut();
                    set.radio_favorites = m["v"].clone();
                    store::save(&set);
                }
                "use_radio" => {
                    {
                        let mut set = st.borrow_mut();
                        set.source = "radio".into();
                        store::save(&set);
                    }
                    r.set_active(false);
                    store::forget_ready();
                    call(&w, "mode", &[serde_json::json!("radio")]);
                }
                "info_source" => {
                    let v = m["v"].as_str().unwrap_or("auto");
                    if ["auto", "claude", "wikipedia"].contains(&v) {
                        let mut set = st.borrow_mut();
                        set.info_source = v.to_string();
                        store::save(&set);
                    }
                }
                "open" => open_link(m["url"].as_str().unwrap_or("")),
                "playlist" => {
                    if let Some(item) = pl.borrow().get(m["i"].as_u64().unwrap_or(0) as usize) {
                        begun.set(true);
                        library::play_playlist(&t, cookies_now(), item.id.clone());
                    }
                }
                "play" => {
                    let i = m["i"].as_u64().unwrap_or(0) as usize;
                    match m["list"].as_str() {
                        Some("search") => { begun.set(true); p.play(&res.borrow(), i, false, false) }
                        _ => { begun.set(true); p.play(&l.borrow(), i, false, true) }
                    }
                }
                _ => {}
            }
        });
    }

    // ---- the music button: always within reach, riding out with the panel ----
    let tab = gtk4::Window::builder().application(app).title("Sidechain").css_classes(["sidechain-tab"]).default_width(44).default_height(44).build();
    tab.init_layer_shell();
    tab.set_namespace(Some("sidechain-tab"));
    if let Ok(name) = std::env::var("SIDECHAIN_MONITOR") {
        put_on_monitor(&tab, &name);
    }
    tab.set_layer(Layer::Overlay);
    tab.set_anchor(Edge::Bottom, true);
    tab.set_anchor(Edge::Right, true);
    tab.set_margin(Edge::Right, BUTTON_GAP);
    tab.set_margin(Edge::Bottom, BUTTON_GAP);
    tab.set_keyboard_mode(KeyboardMode::None);
    tab.set_child(Some(&gtk4::Label::builder().label("♪").width_request(40).height_request(40).build()));
    let tab_css = gtk4::CssProvider::new();
    tab_css.load_from_string(&tab_style(&theme_now));
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(&display, &tab_css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    {
        let click = gtk4::GestureClick::new();
        let (v, ty, w) = (vis.clone(), typing.clone(), web.clone());
        click.connect_released(move |_, _, _, _| {
            let now = Instant::now();
            let was_open = v.borrow().visible(now);
            v.borrow_mut().toggle(now);
            if was_open {
                // A focused text box would otherwise hold the rack open.
                ty.set(false);
                call(&w, "blur", &[]);
            }
        });
        tab.add_controller(click);
    }

    // ---- the slide -------------------------------------------------------
    let progress = Rc::new(Cell::new(0.0f64));
    let sliding = Rc::new(Cell::new(false));
    let open = Rc::new(Cell::new(false));
    let start_slide: Rc<dyn Fn()> = {
        let (panel, tab, progress, sliding, open, width) = (panel.clone(), tab.clone(), progress.clone(), sliding.clone(), open.clone(), panel_px.clone());
        Rc::new(move || {
            if sliding.replace(true) {
                return;
            }
            let (panel, tab, progress, sliding, open, width) = (panel.clone(), tab.clone(), progress.clone(), sliding.clone(), open.clone(), width.clone());
            let last = Cell::new(Instant::now());
            glib::timeout_add_local(SLIDE_FRAME, move || {
                let now = Instant::now();
                let step = now.duration_since(last.replace(now)).as_secs_f64() / SLIDE_SECONDS;
                let target = if open.get() { 1.0 } else { 0.0 };
                let p = logic::approach(progress.get(), target, step);
                progress.set(p);
                let shown = logic::panel_ease(p);
                let px = width.get();
                panel.set_margin(Edge::Right, -((px as f64 * (1.0 - shown)).round() as i32));
                tab.set_margin(Edge::Right, (px as f64 * shown).round() as i32 + BUTTON_GAP);
                if p == target {
                    sliding.set(false);
                    if p == 0.0 {
                        panel.set_visible(false);
                    }
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        })
    };

    // ---- start ----------------------------------------------------------
    let (idle_tx, idle_rx) = mpsc::channel::<bool>();
    let idle_secs = std::env::var("SIDECHAIN_IDLE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(30);
    idle::watch(idle_secs, idle_tx);
    vis.borrow_mut().greet(Instant::now(), Duration::from_secs(6)); // say hello at launch
    if std::env::var("SIDECHAIN_HOLD_FLYOUT").is_ok() || needs_setup {
        vis.borrow_mut().pinned = true; // first-run setup stays out until it's done
    }

    // Whether music has been started (so a late Liked list doesn't replace what you picked).
    started_now.set(false);
    let started = started_now.clone();
    if demo() {
        *liked.borrow_mut() = demo_tracks();
    } else if let Ok(query) = std::env::var("SIDECHAIN_START_QUERY") {
        library::play_query(&tx, query);
    } else if settings.borrow().source == "radio" {
        // Radio mode: pick up the station from last time.
        let last = settings.borrow().last_station.clone();
        if let Some(station) = last {
            player.play_station(&station);
            started.set(true);
        }
    } else if settings.borrow().source == "youtube" {
        let saved = store::load_liked();
        let now_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        // A song link saved last time (and still valid) starts the music right away.
        let quick = store::load_ready(now_unix).filter(|r| saved.iter().any(|t| t.id == r.id) && !no_login);
        if let (Some(first), false) = (quick, saved.is_empty()) {
            player.play_ready_first(&saved, &first);
            store::forget_ready(); // used; the next fetched link replaces it
            *liked.borrow_mut() = saved;
            started.set(true);
        } else if !saved.is_empty() {
            player.play(&saved, 0, true, true);
            *liked.borrow_mut() = saved;
            started.set(true);
        }
        library::load_liked(&tx, cookies.borrow().clone());
        library::load_playlists(&tx, cookies.borrow().clone());
    }

    let screen_now = Cell::new(screen);
    let tick_heard = heard.clone();
    let tick_web = web.clone();
    let last_now = RefCell::new(String::new());
    let tick_player = player.clone();
    let (win, swap_settings, tick_tab) = (panel.clone(), settings.clone(), tab.clone());
    let (tick_remote, tick_cookies, tick_tx) = (remote.clone(), cookies.clone(), tx.clone());
    let (tick_duck, tick_gain) = (ducker.clone(), gain.clone());
    let tick_fullscreen = hypr::watch();
    let tick_midi = midi_in.clone();
    let (tick_qon, tick_qdrawn) = (queue_on.clone(), queue_drawn.clone());
    let idle_since: Cell<Option<Instant>> = Cell::new(None);
    let fast_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let tick_fast = fast_slot.clone();
    let (tick_beat, was_visible) = (beat_active.clone(), Cell::new(false));
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let now = Instant::now();
        if summon.take() {
            vis.borrow_mut().greet(now, SUMMON_FOR);
        }
        // Wayland says "idle" after 30 s; Sidechain waits the rest of the chosen delay, and only
        // slides out on its own if that's switched on.
        while let Ok(idle) = idle_rx.try_recv() {
            if idle {
                idle_since.set(Some(now));
            } else {
                idle_since.set(None);
                vis.borrow_mut().set_idle(false, now);
            }
        }
        {
            let (on, secs) = { let s = swap_settings.borrow(); (s.idle_slide, s.idle_secs.max(30.0)) };
            let away = idle_since.get().is_some_and(|t| now.duration_since(t).as_secs_f64() + idle_secs as f64 >= secs);
            if on && away && !vis.borrow().idle {
                vis.borrow_mut().set_idle(true, now);
            } else if !on && vis.borrow().idle {
                vis.borrow_mut().set_idle(false, now);
            }
        }
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Liked(t) => {
                    // An empty answer never replaces the Liked list you already have.
                    if !t.is_empty() {
                        store::save_liked(&t);
                        call(&tick_web, "list", &[serde_json::json!("liked"), serde_json::json!(t)]);
                        *liked.borrow_mut() = t;
                        if !started.replace(true) {
                            tick_player.play(&liked.borrow(), 0, true, true);
                        }
                    } else if liked.borrow().is_empty() {
                        call(&tick_web, "list", &[serde_json::json!("liked"), serde_json::json!([])]);
                    }
                }
                Msg::Playlists(t) => {
                    call(&tick_web, "list", &[serde_json::json!("playlists"), serde_json::json!(t)]);
                    *playlists.borrow_mut() = t;
                }
                Msg::Search(t) => {
                    call(&tick_web, "list", &[serde_json::json!("search"), serde_json::json!(t)]);
                    *results.borrow_mut() = t;
                }
                Msg::PlayNow(t) => {
                    started.set(true);
                    tick_player.play(&t, 0, false, false);
                }
                Msg::PlayNext(t) => {
                    started.set(true);
                    tick_player.play_next(&t);
                }
                Msg::RadioMix(mix) => {
                    let n = tick_player.queue_radio(mix);
                    tick_qdrawn.set(u64::MAX);
                    let note = if n > 0 { format!("Radio started: {n} songs like this one are up next.") } else { "YouTube didn't send a mix for this song. Try another.".to_string() };
                    call(&tick_web, "note", &[serde_json::json!(note)]);
                }
                Msg::Lyrics(v) => call(&tick_web, "lyrics", &[v]),
                Msg::InfoStep(step) => call(&tick_web, "infostep", &[step]),
                Msg::Info(answer) => {
                    let shown = match answer {
                        Ok(a) => a,
                        Err(e) => serde_json::json!({ "error": e }),
                    };
                    call(&tick_web, "info", &[shown]);
                }
                Msg::LoginOk(variant, sample) => {
                    {
                        let mut set = swap_settings.borrow_mut();
                        set.source = "youtube".into();
                        set.cookie_source = variant.clone();
                        store::save(&set);
                    }
                    *tick_cookies.borrow_mut() = Some(variant.clone());
                    tick_remote.set_active(false);
                    tick_player.set_login(&variant);
                    store::forget_ready();
                    started.set(false);
                    library::load_liked(&tick_tx, Some(variant.clone()));
                    library::load_playlists(&tick_tx, Some(variant));
                    call(&tick_web, "loginResult", &[serde_json::json!({ "ok": true, "sample": sample, "browser": swap_settings.borrow().cookie_source.split('+').next().unwrap_or("") })]);
                    call(&tick_web, "mode", &[serde_json::json!("youtube")]);
                }
                Msg::LoginFailed(browser, e) => {
                    eprintln!("sidechain: login from {browser}: {e}");
                    call(&tick_web, "loginResult", &[serde_json::json!({ "ok": false, "browser": browser, "why": logic::login_problem(&e) })]);
                }
                Msg::Stations(list) => call(&tick_web, "stations", &[serde_json::json!(list)]),
                Msg::Problem(e) => {
                    eprintln!("sidechain: {e}");
                    let note = if e.starts_with("Radio Browser") { "Radio Browser didn't answer just now. Try again in a moment." } else { "YouTube didn't answer just now. Your music keeps playing." };
                    call(&tick_web, "note", &[serde_json::json!(note)]);
                }
            }
        }

        let remote_mode = swap_settings.borrow().source == "remote";
        let playing_now = tick_player.status.lock().map(|s| !s.paused && !s.idle).unwrap_or(false);
        // Listen to the music (beat light, meters) only while the rack is out and something plays.
        tick_beat.set(win.is_visible() && playing_now && !remote_mode);
        // The position updates many times a second; follow it only while it can be seen.
        if was_visible.replace(win.is_visible()) != win.is_visible() {
            tick_player.watch_time(win.is_visible());
        }
        // Ducking: ease the volume down while another app makes sound, then back up. Other apps
        // are only checked while ducking is patched in and Sidechain is playing.
        {
            let (patched, depth, release) = logic::duck_of(&swap_settings.borrow().fx);
            let on = patched && !remote_mode && playing_now && !swap_settings.borrow().bypass;
            tick_duck.enabled.set(on);
            let others = on && !remote_mode && tick_duck.others.load(Ordering::Relaxed);
            let g = if on || tick_gain.get() < 1.0 { logic::duck_step(tick_gain.get(), others, depth, release, 0.25) } else { 1.0 };
            if (g - tick_gain.get()).abs() > 0.004 || (g == 1.0 && tick_gain.get() < 1.0) {
                tick_gain.set(g);
                tick_player.set_volume(swap_settings.borrow().volume * g);
                call(&tick_web, "duck", &[serde_json::json!(g)]);
            }
        }
        // Leveler meter: while the rack is out, read mpv's meters around the Leveler and show
        // how much it's turning the music up or down (the reply lands by the next tick).
        if win.is_visible() && playing_now && !remote_mode && !swap_settings.borrow().bypass && logic::leveler_on(&swap_settings.borrow().fx) {
            let (lv_in, lv_out) = tick_player.status.lock().map(|s| (s.level_in.clone(), s.level_out.clone())).unwrap_or_default();
            if let Some(db) = logic::leveler_gain(&lv_in, &lv_out) {
                call(&tick_web, "leveler", &[serde_json::json!(db)]);
            }
            tick_player.read_leveler();
        }
        // Q-8: send the queue when it changed and the unit can be seen.
        if tick_qon.get() && win.is_visible() {
            let g = tick_player.queue_gen();
            if tick_qdrawn.get() != g {
                tick_qdrawn.set(g);
                let view = if remote_mode { serde_json::json!({ "remote": true }) } else { tick_player.queue_view(60) };
                call(&tick_web, "queue", &[view]);
            }
        }
        tick_remote.set_watching(win.is_visible());
        if win.is_visible() || tick_midi.devices.lock().map(|d| !d.is_empty()).unwrap_or(false) {
            if let Some(start) = tick_fast.borrow().as_ref() {
                start();
            }
        }
        let mut status = tick_player.status.lock().map(|s| s.clone()).unwrap_or_default();
        let mut art = String::new();
        let mut player_label = String::new();
        if remote_mode {
            let r = tick_remote.status.lock().map(|s| s.clone()).unwrap_or_default();
            status = player::Status { title: r.title, artist: r.artist, pos: r.pos, dur: r.dur, id: String::new(), paused: r.paused, idle: !r.found, ..Default::default() };
            art = r.art;
            player_label = if r.found { r.player } else { String::new() };
        }
        if demo() {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            status = player::Status { title: "Neon Harbor".into(), artist: "The Patch Cables".into(), pos: 71.0 + secs % 120.0, dur: 254.0, id: String::new(), paused: false, idle: false, ..Default::default() };
        }
        let shown = if remote_mode {
            if player_label.is_empty() { "No player found".to_string() } else if status.title.is_empty() { format!("{player_label} is idle") } else { status.title.clone() }
        } else if status.idle && started.get() && !status.loading {
            "Nothing playing. Press PLAY to start again.".to_string()
        } else if status.title.is_empty() {
            if swap_settings.borrow().source.is_empty() { "Set up your music below".to_string() }
            else if started.get() { "Starting…".to_string() } else { "Loading your music…".to_string() }
        } else {
            status.title.clone()
        };
        if win.is_visible() {
            let (bpm, phase) = if demo() { (118.0, 0.0) } else if remote_mode { (0.0, 0.0) } else { tick_heard.lock().map(|h| if h.fresh(now) && h.confidence > LOCKED { (h.bpm.round(), h.count_now(now).rem_euclid(1.0)) } else { (0.0, 0.0) }).unwrap_or((0.0, 0.0)) };
            let resolved = shown == status.title;
            let state = serde_json::json!({
                "title": shown,
                "artist": test_track().map(|t| t.0).unwrap_or(if resolved { status.artist.clone() } else { String::new() }),
                "paused": status.paused || (status.idle && !status.loading),
                "pos": status.pos,
                "dur": status.dur,
                "bpm": bpm,
                "phase": (phase * 20.0).round() / 20.0,
                // Getting the song from YouTube: the deck shows it's working.
                "loading": !remote_mode && status.loading,
                "id": status.id,
                "art": art,
                "mode": if remote_mode { "remote" } else if swap_settings.borrow().source == "radio" { "radio" } else { "youtube" },
                "station": status.station,
                "player": player_label,
            });
            if *last_now.borrow() != state.to_string() {
                *last_now.borrow_mut() = state.to_string();
                call(&tick_web, "now", &[state]);
            }
        }

        // Fullscreen comes from Hyprland's events (no polling).
        vis.borrow_mut().fullscreen = tick_fullscreen.load(Ordering::Relaxed);

        // The cursor holds the panel open, measured for real while it's out.
        let over = win.is_visible() && open.get() && cursor_over_panel(screen_now.get(), (panel_px.get(), win.height())).unwrap_or(false);
        vis.borrow_mut().hover = over || typing.get();

        let want_open = vis.borrow().visible(now);
        if want_open != open.get() {
            if want_open && !win.is_visible() {
                // Measure again on opening, in case the screen has changed.
                if let Some(s) = focused_screen() {
                    screen_now.set(s);
                    let px = logic::panel_width(s.2, swap_settings.borrow().panel_share);
                    panel_px.set(px);
                    win.set_default_size(px, -1);
                    win.set_margin(Edge::Right, -px);
                }
                // The theme may have changed since last time.
                let fresh_theme = theme::current();
                tab_css.load_from_string(&tab_style(&fresh_theme));
                call(&tick_web, "theme", &[fresh_theme]);
                win.set_visible(true);
            }
            open.set(want_open);
            start_slide();
        }

        // The button steps aside for fullscreen video unless the panel is out.
        let want_tab = open.get() || !vis.borrow().fullscreen;
        if want_tab != tick_tab.is_visible() {
            tick_tab.set_visible(want_tab);
        }
        glib::ControlFlow::Continue
    });

    // SIDECHAIN_SNAPSHOT=<file.png>: save a picture of the rack after a few seconds (for screenshots
    // without a pointer or wallpaper), then quit.
    if let Ok(path) = std::env::var("SIDECHAIN_SNAPSHOT") {
        let (w, a) = (web.clone(), app.clone());
        glib::timeout_add_local_once(Duration::from_secs(9), move || {
            w.snapshot(webkit6::SnapshotRegion::Visible, webkit6::SnapshotOptions::NONE, None::<&gtk4::gio::Cancellable>, move |r| {
                match r {
                    Ok(texture) => { let _ = texture.save_to_png(&path); }
                    Err(e) => eprintln!("sidechain: snapshot: {e}"),
                }
                a.quit();
            });
        });
    }

    // ---- the fast lane: meters and MIDI, about 14 times a second, but only while the rack is out or
    // a MIDI controller is plugged in. Otherwise it stops and the 250 ms tick starts it again.
    let fast_running = Rc::new(Cell::new(false));
    let start_fast: Rc<dyn Fn()> = {
        let (w, win, heard, p, st, mtr, mi, running) = (web.clone(), panel.clone(), heard.clone(), player.clone(), settings.clone(), meters_on.clone(), midi_in.clone(), fast_running.clone());
        let last_devices = Rc::new(RefCell::new(Vec::<String>::new()));
        let last_meter = Rc::new(RefCell::new(String::new()));
        Rc::new(move || {
        if running.replace(true) {
            return;
        }
        let (w, win, heard, p, st, mtr, mi, running, last_devices, last_meter) = (w.clone(), win.clone(), heard.clone(), p.clone(), st.clone(), mtr.clone(), mi.clone(), running.clone(), last_devices.clone(), last_meter.clone());
        glib::timeout_add_local(Duration::from_millis(70), move || {
            // MIDI: the latest value for each knob, so a fast twist doesn't queue up.
            let events: Vec<midi::Event> = mi.events.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
            if !events.is_empty() {
                let mut seen = std::collections::HashSet::new();
                let mut out: Vec<serde_json::Value> = Vec::new();
                for e in events.iter().rev() {
                    match *e {
                        midi::Event::Cc(ch, cc, v) => if seen.insert((ch, cc)) { out.push(serde_json::json!(["cc", ch, cc, v])) },
                        midi::Event::Note(ch, n) => out.push(serde_json::json!(["note", ch, n, 127])),
                    }
                }
                out.reverse();
                call(&w, "midi", &[serde_json::json!(out)]);
            }
            let devices = mi.devices.lock().map(|d| d.clone()).unwrap_or_default();
            if *last_devices.borrow() != devices {
                call(&w, "mididevs", &[serde_json::json!(devices)]);
                *last_devices.borrow_mut() = devices;
            }
            // Meters: only while the rack is out, the meters unit is showing and music is playing.
            let playing = p.status.lock().map(|s| !s.paused && !s.idle).unwrap_or(false);
            let fake = std::env::var("SIDECHAIN_TEST_METER").is_ok() || demo(); // a moving test signal for screenshots
            if win.is_visible() && mtr.get() && (playing || fake) && st.borrow().source != "remote" {
                let mut b = heard.lock().map(|h| *h).unwrap_or_default();
                if fake {
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                    b = beat::Beat { at: Instant::now(), vu: -6.0 + 4.0 * (t * 1.7).sin(), peak: -0.5, bands: std::array::from_fn(|i| (0.85 - i as f64 * 0.08 + 0.1 * (t * 3.0 + i as f64).sin()).clamp(0.0, 1.0)), ..Default::default() };
                }
                let fresh = b.fresh(Instant::now());
                let r = |v: f64| (v * 100.0).round() / 100.0;
                let meter = serde_json::json!({
                    "vu": if fresh { (b.vu * 10.0).round() / 10.0 } else { -60.0 },
                    "peak": if fresh { (b.peak * 10.0).round() / 10.0 } else { -60.0 },
                    "bands": b.bands.iter().map(|v| if fresh { r(*v) } else { 0.0 }).collect::<Vec<_>>(),
                });
                let text = meter.to_string();
                if *last_meter.borrow() != text {
                    call(&w, "meter", &[meter]);
                    *last_meter.borrow_mut() = text;
                }
            } else if !last_meter.borrow().is_empty() {
                // Music stopped or the rack closed: let the needle and bars come to rest.
                call(&w, "meter", &[serde_json::json!({ "vu": -60.0, "peak": -60.0, "bands": vec![0.0f64; 8] })]);
                last_meter.borrow_mut().clear();
            }
            let devices_now = !mi.devices.lock().map(|d| d.is_empty()).unwrap_or(true);
            if win.is_visible() || devices_now {
                glib::ControlFlow::Continue
            } else {
                running.set(false);
                glib::ControlFlow::Break
            }
        });
        })
    };
    *fast_slot.borrow_mut() = Some(start_fast.clone());
    start_fast();

    {
        let (p, st) = (player.clone(), settings.clone());
        app.connect_shutdown(move |_| {
            store::save(&st.borrow());
            p.shutdown();
        });
    }
    tab.present();
}

fn main() -> glib::ExitCode {
    if std::env::args().any(|a| a == "--analyze") {
        beat::analyze_stdin();
        return glib::ExitCode::SUCCESS;
    }
    if std::env::args().any(|a| a == "--help" || a == "-h") {
        println!("sidechain    your YouTube Music in a studio rack that slides out from the right; click the music button");
        return glib::ExitCode::SUCCESS;
    }
    let id = std::env::var("SIDECHAIN_APP_ID").unwrap_or(APP_ID.to_string()); // lets a test copy run beside the real one
    let app = gtk4::Application::builder().application_id(id).build();
    let opened = Cell::new(false);
    let summon = Rc::new(Cell::new(false));
    app.connect_activate(move |app| {
        // Opening Sidechain again brings the rack back out.
        if opened.replace(true) {
            summon.set(true);
        } else {
            activate(app, summon.clone());
        }
    });
    app.run_with_args::<&str>(&[])
}
