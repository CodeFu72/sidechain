//! MIDI controllers: knobs, faders and pads on any USB controller, read straight from Linux's raw
//! MIDI devices (/dev/snd/midiC*D*). No extra software. Devices are looked for every few seconds,
//! so plugging one in while Sidechain runs just works. SIDECHAIN_MIDI_DEV adds another path (a
//! FIFO, for testing without hardware).

use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// Control change: a knob or fader. (channel 1-16, controller, value 0-127)
    Cc(u8, u8, u8),
    /// Note on with a velocity above zero: a pad or key press. (channel 1-16, note)
    Note(u8, u8),
}

/// Bytes in, events out, with running status and System Exclusive skipped.
#[derive(Default)]
pub struct Parser {
    status: u8,
    data: Vec<u8>,
    in_sysex: bool,
}

impl Parser {
    pub fn feed(&mut self, byte: u8) -> Option<Event> {
        if byte >= 0xF8 {
            return None; // clock and other real-time bytes can arrive anywhere
        }
        if byte == 0xF0 {
            self.in_sysex = true;
            return None;
        }
        if byte >= 0x80 {
            self.in_sysex = false;
            if byte >= 0xF0 {
                self.status = 0;
            } else {
                self.status = byte;
            }
            self.data.clear();
            return None;
        }
        if self.in_sysex || self.status == 0 {
            return None;
        }
        self.data.push(byte);
        let kind = self.status & 0xF0;
        let channel = (self.status & 0x0F) + 1;
        let needed = if kind == 0xC0 || kind == 0xD0 { 1 } else { 2 };
        if self.data.len() < needed {
            return None;
        }
        let (a, b) = (self.data[0], *self.data.get(1).unwrap_or(&0));
        self.data.clear(); // running status: the next bytes reuse this status
        match kind {
            0xB0 => Some(Event::Cc(channel, a, b)),
            0x90 if b > 0 => Some(Event::Note(channel, a)),
            _ => None,
        }
    }
}

pub struct Midi {
    pub events: Mutex<Vec<Event>>,
    /// Names of the devices currently open.
    pub devices: Mutex<Vec<String>>,
}

fn device_paths() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir("/dev/snd").map(|dir| {
        dir.filter_map(|e| e.ok()).map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("midiC")))
            .collect()
    }).unwrap_or_default();
    if let Ok(extra) = std::env::var("SIDECHAIN_MIDI_DEV") {
        found.push(PathBuf::from(extra));
    }
    found.sort();
    found
}

/// "Arturia MiniLab mkII" for /dev/snd/midiC2D0, from the sound card's name.
fn device_name(path: &std::path::Path) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let card = name.strip_prefix("midiC").and_then(|r| r.split('D').next()).and_then(|c| c.parse::<u32>().ok());
    card.and_then(|c| std::fs::read_to_string(format!("/proc/asound/card{c}/id")).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| name.to_string())
}

pub fn watch() -> Arc<Midi> {
    let midi = Arc::new(Midi { events: Mutex::new(Vec::new()), devices: Mutex::new(Vec::new()) });
    let m = midi.clone();
    std::thread::spawn(move || {
        let open: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        loop {
            for path in device_paths() {
                if open.lock().map(|o| o.contains(&path)).unwrap_or(true) {
                    continue;
                }
                let Ok(mut file) = std::fs::File::open(&path) else { continue };
                let name = device_name(&path);
                if let (Ok(mut o), Ok(mut d)) = (open.lock(), m.devices.lock()) {
                    o.insert(path.clone());
                    d.push(name.clone());
                }
                let (m2, open2) = (m.clone(), open.clone());
                std::thread::spawn(move || {
                    let mut parser = Parser::default();
                    let mut buf = [0u8; 64];
                    loop {
                        match file.read(&mut buf) {
                            Ok(0) if path.starts_with("/dev") => break,
                            Ok(0) => std::thread::sleep(Duration::from_millis(50)), // a test FIFO with no writer yet
                            Ok(n) => {
                                for &byte in &buf[..n] {
                                    if let Some(e) = parser.feed(byte) {
                                        if let Ok(mut q) = m2.events.lock() {
                                            q.push(e);
                                        }
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    // Unplugged: forget it so it's picked up again if it comes back.
                    if let (Ok(mut o), Ok(mut d)) = (open2.lock(), m2.devices.lock()) {
                        o.remove(&path);
                        d.retain(|n| *n != name);
                    }
                });
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    midi
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(bytes: &[u8]) -> Vec<Event> {
        let mut p = Parser::default();
        bytes.iter().filter_map(|b| p.feed(*b)).collect()
    }

    #[test]
    fn knobs_and_pads_parse_with_running_status() {
        assert_eq!(all(&[0xB0, 7, 100]), vec![Event::Cc(1, 7, 100)]);
        assert_eq!(all(&[0xB3, 20, 1, 21, 127]), vec![Event::Cc(4, 20, 1), Event::Cc(4, 21, 127)], "running status");
        assert_eq!(all(&[0x99, 36, 90, 0x99, 36, 0]), vec![Event::Note(10, 36)], "note off by zero velocity is ignored");
        assert_eq!(all(&[0xB0, 0xF8, 7, 0xF8, 64]), vec![Event::Cc(1, 7, 64)], "clock bytes in the middle");
        assert_eq!(all(&[0xF0, 1, 2, 3, 0xF7, 0xB0, 1, 2]), vec![Event::Cc(1, 1, 2)], "sysex skipped");
        assert_eq!(all(&[5, 6, 0xC0, 3, 0xB0, 1]), vec![], "stray data, program change, half a message");
    }
}
