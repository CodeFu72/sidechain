# Changelog

## 0.1.0-alpha.1 — first public release (2026-11-28)
- **Q-8 Up Next:** a new rack unit showing the songs coming up. Click one to play it now, NEXT to play it after the current song, ✕ to remove it, or drag it by ⋮⋮ to reorder. START RADIO replaces what's up next with YouTube Music's mix of songs like the one playing. The song playing never moves; live radio has no queue.
- **LYR-1 Lyrics:** a new rack unit (after AI-1) with lyrics that scroll in time with the song, the current line lit, from LRCLIB, a free open lyrics library with no account. SYNC − / + nudges them half a second at a time. When only plain lyrics exist, or on radio, it shows them as text you can scroll. YouTube titles are cleaned up (Official Video, ft. guests, "Artist - Song") before looking. Each song is looked up once and kept. Hide it under RACK if you don't want it.
- **Artist Info for mixes and channels:** a YouTube mix or channel (like a phonk mix series) now gets notes about the channel and its style instead of "couldn't tell who this is". Errors are shorter, wrap to two lines, and clear when the song changes. Sidechain also tidies away control files left by earlier runs.
- **Artist Info shows its progress:** while Claude looks up a band, the display shows what it is doing right now (each web search, reading the results, writing the notes) and a bar with the seconds left, based on how long your recent lookups took.
- **Leveler:** a new FX-7 unit that keeps every song and radio station at about the same loudness, so you stop reaching for the volume. LEVEL sets the target, SMOOTH how gently it moves, and a meter shows how much it's turning the music up or down right now. It never boosts more than 18 dB, so quiet intros and silence aren't pumped up. Patch it in like any other effect; BYPASS turns it off too.
- **Scrolling past knobs:** a trackpad or wheel scroll of the rack no longer turns knobs it passes over. Move onto a knob (or click it), then scroll to adjust it.
- **Internet Radio:** a new source that needs no account, and a RADIO tab for everyone. Stations come from Radio Browser, a free community directory; mpv plays them directly, so EQ, effects, meters, ducking and BYPASS all work. The deck shows the station, the song it says is on and a LIVE light; Artist Info follows that song.
- A second read-only review (Gemini 4 Neon High) of the newest features found 13 issues; all 13 are fixed. The biggest change: Sidechain now owns the queue and mpv only holds the song that's playing, so pressing Next as a fetched link arrives can no longer cut off a song. Also: songs that won't load stop after five in a row instead of looping; the deck says when nothing's playing; Previous restarts the song or goes back; the saved link is checked and deleted when used; Reset while bypassed can't blip the old sound; background helpers sleep completely while unused.
- Faster song changes: while a song plays, Sidechain fetches the next song's audio link in the background, so Next and the automatic change start right away. Shuffling now happens in Sidechain, so the first song isn't fetched twice.
- Top songs in Artist Info play right away.
- The first song starts right away when you reopen Sidechain within a few hours (the last link fetched ahead is saved until YouTube says it expires). While any song is still loading, the deck says FETCHING and the position lights run a chase, so it never looks stuck.
- BYPASS on the top rail: hear the track as it was mixed (EQ, effects, speed and ducking off; settings kept), mappable to a MIDI pad. RACK → Reset to clean, with Undo.
- The rack opens only from the ♪ button by default. Sliding out when you step away is a switch under RACK → Behavior (30 s, 2, 5 or 15 minutes).


Sidechain grew out of a private player called Bop (an anime character that played YouTube Music while you were away). It's now a studio rack:

- Front units: DECK-1 transport, MX-6 volume + EQ knobs, FX-7 effects, VU-2 meters, AI-1 Artist Info, LIB-3 library.
- Engineering view: FX routing with patch cables (Reverb, Echo, Compressor, Tape / Lo-fi, Stereo Width, Speed, Ducking with a real sidechain input) and an EQ patch bay.
- Artist Info with Claude Code (web search) or Wikipedia + MusicBrainz; answers kept as Markdown notes.
- First-run setup: YouTube Music through your browser's existing login, or Remote mode for any MPRIS player.
- Build your own rack: reorder, hide, faceplate colors, factory and saved patches, USB MIDI controllers with MIDI LEARN.
- Follows the running Omarchy theme's colors for LEDs and displays.

Before release, a read-only review by Gemini 4 Neon High found 23 issues; 16 were checked against the code and fixed, among them: the rack now opens even without mpv (setup shows what to install); first-run setup no longer leaves the rack stuck open; right-clicking can't freeze the seek bar or a cable; MIDI LEARN works across every effect, and knobs mapped to buttons fire once; ♪ always closes the rack; a long Claude answer can't stall a lookup; the beat tracker can't produce an impossible tempo; meters rest when music stops; muted apps don't trigger ducking; nothing listens, polls or wakes up while the rack is hidden; setup explains why a login failed; settings and notes are private to you; and the installer checks for every library it needs.
