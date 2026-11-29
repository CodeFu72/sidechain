# Sidechain

**Your music in a studio rack.** Sidechain slides out from the right edge of your screen when you click its ♪ button (or, if you switch it on under RACK → Behavior, whenever you step away): a hardware-style rack with real knobs, an EQ, an effects chain you patch together with cables on the back, VU meters, and an Artist Info unit that tells you the band's story while the song plays.

Built for [Omarchy](https://omarchy.org) (Arch Linux + Hyprland); it uses Hyprland's `hyprctl` and won't fully work on other desktops. Alpha: it works every day on one ThinkPad; other setups haven't been tried yet.

| Front | Engineering (rear) | Artist Info | Build your own rack |
|---|---|---|---|
| ![Front of the rack](docs/sidechain-liked.webp) | ![Rear panel with patch cables](docs/sidechain-rear.webp) | ![Artist Info display](docs/sidechain-info.webp) | ![Rack editor](docs/sidechain-rack.webp) |

*Screenshots are demo mode: the band and songs are made up.*

## What's in the rack

- **DECK-1** — now playing, an LED position bar (click to seek), a beat light with BPM, transport.
- **MX-6** — volume and a six-band EQ. Knobs: drag up/down (Shift = fine), scroll, arrow keys, double-click to reset.
- **FX-7** — Leveler (same loudness for every song and station, with an up/down meter), Reverb, Echo, Compressor, Tape / Lo-fi, Stereo Width, Speed (Slowed + Reverb or Nightcore, pitch follows like a record) and Ducking.
- **LYR-1** — lyrics that scroll in time with the song, from [LRCLIB](https://lrclib.net) (free, no account), with SYNC buttons to nudge them earlier or later. Plain lyrics when only those exist, and on radio.
- **Q-8 Up Next** — the queue: click a song to play it now, NEXT to play it after this one, ✕ to take it out, drag ⋮⋮ to reorder, and START RADIO to fill it with songs like the one playing (YouTube Music's own mix).
- **VU-2** — an analog VU needle with a peak light, and an 8-band spectrum.
- **AI-1 Artist Info** — the band's history, where they are now, top songs (click one to play it right away; your queue carries on after) and sources. Uses [Claude Code](https://claude.com/claude-code) with web search if you have it, otherwise free Wikipedia + MusicBrainz facts. Every answer is saved as a Markdown note and only looked up again when you press ↻.
- **LIB-3** — your Liked songs, playlists and search, plus **Radio**: thousands of internet radio stations from [Radio Browser](https://www.radio-browser.info), a free community directory. Search by name, genre or city, browse the most played, and star your own.

**Engineering** turns the rack around:
- **FX ROUTING** — drag cables from DECK OUT through the effect units to MIX IN. The signal follows the cables from DECK OUT, so cable order is effect order; units it doesn't reach are bypassed. Patch OTHER APPS into Ducking's SC IN and your music dips whenever another app plays (a call, a video), then comes back — a real sidechain.
- **EQ patch bay** — one cable per band; plug it into a level jack (+12 to −12 dB).

**BYPASS** (top rail) plays the track exactly as it was mixed: EQ, effects, speed and ducking off in one press, with your settings kept for when you press it again. **RACK** (top rail) also has *Reset to clean* (with Undo) and lets you reorder and hide units, pick faceplate colors, load factory patches (Clean, Slowed + Reverb, Nightcore, Lo-fi Study, Night Drive, Club, Work Mode) or save your own, and map a **USB MIDI controller** with MIDI LEARN: click a knob, turn a knob on your controller, done.

## Where the music comes from

On first run a SETUP display asks:

- **YouTube Music** — pick the browser you're signed into music.youtube.com with (Chromium, Chrome, Brave, Firefox, Vivaldi, Edge, Opera). Sidechain reads that browser's existing login the way [yt-dlp](https://github.com/yt-dlp/yt-dlp) does and proves it by loading a few of your Liked songs. **Sidechain never asks for your password and never sends your login anywhere but YouTube.** EQ, effects and meters work with this source.
- **Internet Radio** — no account at all. Pick stations from the Radio tab; everything in the rack works on them, and Artist Info follows the song the station says is on.
- **Remote** — drive a player that's already running (Spotify, Tidal, a browser tab…) through MPRIS. Transport, volume and Artist Info work; EQ and effects need the YouTube Music source because they shape Sidechain's own audio.

> **Please read:** YouTube's terms of service may not allow third-party players like this one, and YouTube can change things at any time. Use it at your own risk. Sidechain is not affiliated with YouTube, Google, Spotify or Reason Studios.

## Install

Requires Hyprland, PipeWire, and:

```sh
sudo pacman -S --needed base-devel rust mpv yt-dlp curl pipewire pipewire-pulse nodejs gtk4 gtk4-layer-shell webkitgtk-6.0 xdg-utils
git clone https://github.com/CodeFu72/sidechain
cd sidechain
scripts/install.sh
```

Then open **Sidechain** from your app launcher, or run `sidechain`. `scripts/uninstall.sh` removes it (your settings in `~/.local/share/sidechain` stay unless you delete them). Optional: [Claude Code](https://claude.com/claude-code) for richer Artist Info.

Not on Arch? You need the same pieces: a C toolchain and pkg-config, Rust, mpv, yt-dlp, a JavaScript runtime (node or deno), curl, PipeWire with `pw-record`, `pw-dump` and `pactl`, xdg-open, GTK 4, gtk4-layer-shell and WebKitGTK 6. `scripts/install.sh` checks for all of them first.

## Privacy

- No accounts, no telemetry, no servers of ours. Settings, patches and Artist Info notes stay in `~/.local/share/sidechain/` (readable only by you); Claude lookups run from `~/.cache/sidechain/`.
- The beat light and meters read **only Sidechain's own audio stream**, never the microphone, and only while the rack is open and music plays.
- Ducking only checks *whether* other apps are playing (through `pactl`), not what they play.
- To start the first song right away next time, Sidechain keeps the last song link it fetched (`ready.json`, readable only by you). It's a YouTube streaming link tied to your network address that stops working after a few hours; it's deleted once used, and when you change logins or switch to Remote.
- Radio searches go to Radio Browser, and playing a station tells Radio Browser it was played (that's how the directory ranks stations). Station logos aren't loaded; each station gets a colored badge instead.
- Artist Info sends the artist and song name to Claude (if you use it), Wikipedia, MusicBrainz and YouTube Music search.

## For developers

`cargo test` runs the tests. Handy switches: `SIDECHAIN_DEMO=1` (made-up music, no account or network), `SIDECHAIN_TAB=liked|playlists|search|info|rear|rack|setup` (open a view), `SIDECHAIN_SNAPSHOT=file.png` (save a picture of the rack and quit), `SIDECHAIN_MONITOR=<output>` (put it on another screen), `SIDECHAIN_DEBUG=1` (print the page's console), `SIDECHAIN_TEST_METER=1`, `SIDECHAIN_MIDI_DEV=<fifo>`, `SIDECHAIN_NO_LOGIN=1`, `SIDECHAIN_AO=null`, `SIDECHAIN_RESOLVER=<program>` (stands in for yt-dlp when fetching the next song ahead).

## Credits

Made by Kirk Fuson ([EchoLine](https://echoline.digital)). MIT licensed; see [LICENSE](LICENSE). Fonts: Orbitron and Space Grotesk (SIL Open Font License, see `ui/fonts`). The rack look is inspired by hardware studio racks; all artwork is original.
