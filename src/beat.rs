//! Hears the music Sidechain is actually playing and follows its beat.
//!
//! The audio comes from mpv's own PipeWire stream, and only that stream: capture starts after that
//! stream has been found by id, with fallback turned off so it can never land on the microphone.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const RATE: usize = 11025;
const HOP: usize = 256;
const WINDOW_SECONDS: f64 = 8.0;
const MIN_BPM: f64 = 70.0;
const MAX_BPM: f64 = 180.0;
const SILENCE: f64 = 0.0015;

fn hop_seconds() -> f64 {
    HOP as f64 / RATE as f64
}

/// What the character needs to move in time. `count` is beats counted so far, with the fraction
/// showing how far through the current beat the music is.
#[derive(Clone, Copy, Debug)]
pub struct Beat {
    pub count: f64,
    pub bpm: f64,
    pub confidence: f64,
    #[allow(dead_code)] // kept for the --analyze readout
    pub pulse: f64,
    pub at: Instant,
    /// The VU level in dB (about -40 to +3), with VU-meter ballistics.
    pub vu: f64,
    /// Peak level in dB, held briefly.
    pub peak: f64,
    /// Eight spectrum bands, 0 (quiet) to 1 (loud), low to high.
    pub bands: [f64; 8],
}

impl Default for Beat {
    fn default() -> Self {
        Beat { count: 0.0, bpm: 0.0, confidence: 0.0, pulse: 0.0, at: Instant::now(), vu: -60.0, peak: -60.0, bands: [0.0; 8] }
    }
}

impl Beat {
    /// The beat count right now, carried forward from the last audio that arrived.
    pub fn count_now(&self, now: Instant) -> f64 {
        self.count + now.saturating_duration_since(self.at).as_secs_f64() * self.bpm / 60.0
    }

    pub fn fresh(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < Duration::from_millis(800)
    }
}

/// Finds onsets in low and full-range energy, then the tempo and phase that best explain them.
pub struct Tracker {
    low1: f64,
    low2: f64,
    prev_low: f64,
    prev_all: f64,
    buffer: Vec<f32>,
    strength: Vec<f64>,
    mean: f64,
    variance: f64,
    level: f64,
    pulse: f64,
    since_pulse: usize,
    hops: usize,
    count: f64,
    bpm: f64,
    confidence: f64,
    vu: f64,
    peak: f64,
    peak_hold: usize,
    filters: [Bandpass; 8],
    bands: [f64; 8],
}

/// Centre frequencies for the spectrum (the capture runs at 11 kHz, so the top band is 4.5 kHz).
pub const BAND_HZ: [f64; 8] = [50.0, 100.0, 200.0, 400.0, 800.0, 1600.0, 3000.0, 4500.0];

/// A constant-gain band-pass filter (RBJ cookbook), one per spectrum band.
#[derive(Clone, Copy, Default)]
struct Bandpass {
    b0: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Bandpass {
    fn new(hz: f64) -> Bandpass {
        let w = 2.0 * std::f64::consts::PI * hz / RATE as f64;
        let alpha = w.sin() / (2.0 * 1.4);
        let a0 = 1.0 + alpha;
        Bandpass { b0: alpha / a0, b2: -alpha / a0, a1: -2.0 * w.cos() / a0, a2: (1.0 - alpha) / a0, ..Default::default() }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker {
            low1: 0.0,
            low2: 0.0,
            prev_low: 0.0,
            prev_all: 0.0,
            buffer: Vec::with_capacity(HOP),
            strength: Vec::new(),
            mean: 0.0,
            variance: 0.0,
            level: 0.0,
            pulse: 0.0,
            since_pulse: 0,
            hops: 0,
            count: 0.0,
            bpm: 0.0,
            confidence: 0.0,
            vu: -60.0,
            peak: -60.0,
            peak_hold: 0,
            filters: BAND_HZ.map(Bandpass::new),
            bands: [0.0; 8],
        }
    }
}

impl Tracker {
    pub fn feed(&mut self, samples: &[f32]) {
        for &s in samples {
            self.buffer.push(s);
            if self.buffer.len() == HOP {
                self.hop();
                self.buffer.clear();
            }
        }
    }

    pub fn snapshot(&self, at: Instant) -> Beat {
        Beat { count: self.count, bpm: self.bpm, confidence: self.confidence, pulse: self.pulse, at, vu: self.vu, peak: self.peak, bands: self.bands }
    }

    /// VU ballistics (about 300 ms to settle), a peak that holds for half a second, and spectrum
    /// bars that jump up and fall back gently.
    fn meter(&mut self, rms: f64, biggest: f64, band_energy: &[f64; 8]) {
        let db = |v: f64| 20.0 * v.max(1e-6).log10();
        let step = hop_seconds() / 0.3;
        self.vu += step.min(1.0) * ((db(rms) + 3.0) - self.vu);
        let p = db(biggest);
        if p >= self.peak {
            self.peak = p;
            self.peak_hold = (0.5 / hop_seconds()) as usize;
        } else if self.peak_hold > 0 {
            self.peak_hold -= 1;
        } else {
            self.peak -= 1.2;
        }
        for (b, e) in self.bands.iter_mut().zip(band_energy) {
            let level = ((db((e / HOP as f64).sqrt()) + 54.0) / 48.0).clamp(0.0, 1.0);
            *b = if level > *b { level } else { (*b - 0.035).max(level) };
        }
    }

    fn hop(&mut self) {
        // Two gentle low-pass stages isolate the kick and bass, around 150 Hz.
        let a = 1.0 - (-2.0 * std::f64::consts::PI * 150.0 / RATE as f64).exp();
        let (mut low_energy, mut all_energy) = (0.0, 0.0);
        let mut band_energy = [0.0f64; 8];
        let mut biggest = 0.0f64;
        for &s in &self.buffer {
            let x = s as f64;
            biggest = biggest.max(x.abs());
            for (f, e) in self.filters.iter_mut().zip(band_energy.iter_mut()) {
                let y = f.run(x);
                *e += y * y;
            }
            self.low1 += a * (x - self.low1);
            self.low2 += a * (self.low1 - self.low2);
            low_energy += self.low2 * self.low2;
            all_energy += x * x;
        }
        let n = HOP as f64;
        let rms = (all_energy / n).sqrt();
        self.meter(rms, biggest, &band_energy);
        self.level += 0.08 * (rms - self.level);
        let low = (1e-7 + low_energy / n).log10();
        let all = (1e-7 + all_energy / n).log10();
        let flux = (low - self.prev_low).max(0.0) + 0.5 * (all - self.prev_all).max(0.0);
        self.prev_low = low;
        self.prev_all = all;
        let flux = if self.level < SILENCE { 0.0 } else { flux };

        self.strength.push(flux);
        let keep = (WINDOW_SECONDS / hop_seconds()) as usize;
        if self.strength.len() > keep {
            let extra = self.strength.len() - keep;
            self.strength.drain(..extra);
        }

        // A pulse for each clear hit, fading quickly.
        self.pulse *= 0.86;
        self.since_pulse += 1;
        let threshold = self.mean + 2.0 * self.variance.sqrt();
        if flux > threshold.max(0.05) && self.since_pulse as f64 * hop_seconds() > 0.14 {
            self.pulse = 1.0;
            self.since_pulse = 0;
        }
        let d = flux - self.mean;
        self.mean += 0.02 * d;
        self.variance += 0.02 * (d * d - self.variance);

        if self.bpm > 0.0 {
            self.count += hop_seconds() * self.bpm / 60.0;
        }
        self.hops += 1;
        if self.level < SILENCE {
            self.confidence *= 0.97;
        }
        // Rethink the tempo about twice a second, once there's enough to go on.
        if self.hops % 21 == 0 && self.strength.len() as f64 * hop_seconds() >= 3.0 {
            self.estimate();
        }
    }

    fn estimate(&mut self) {
        let s = &self.strength;
        let mean = s.iter().sum::<f64>() / s.len() as f64;
        // Smooth a little, so a beat that falls between two hops still lines up with itself.
        let x: Vec<f64> = (0..s.len())
            .map(|i| {
                let before = s[i.saturating_sub(1)];
                let after = s[(i + 1).min(s.len() - 1)];
                0.25 * before + 0.5 * s[i] + 0.25 * after - mean
            })
            .collect();
        let zero: f64 = x.iter().map(|v| v * v).sum();
        if zero < 1e-6 {
            self.confidence *= 0.8;
            return;
        }
        let hop = hop_seconds();
        let min_lag = (60.0 / MAX_BPM / hop).floor() as usize;
        let max_lag = ((60.0 / MIN_BPM / hop).ceil() as usize).min(x.len() / 2);
        let acf = |lag: usize| -> f64 {
            if lag >= x.len() {
                return 0.0;
            }
            x[lag..].iter().zip(x.iter()).map(|(a, b)| a * b).sum::<f64>() / zero
        };
        let values: Vec<f64> = (0..=max_lag * 2).map(acf).collect();
        let (mut best, mut best_score) = (0usize, f64::MIN);
        for lag in min_lag..=max_lag {
            let tempo = 60.0 / (lag as f64 * hop);
            // Lean toward tempos people feel as the beat, and reward a tempo whose double also lines up.
            let lean = (-0.5 * ((tempo / 115.0).log2() / 0.8).powi(2)).exp();
            let score = (values[lag] + 0.5 * values[lag * 2]) * lean;
            if score > best_score {
                best_score = score;
                best = lag;
            }
        }
        if best == 0 || best + 1 >= values.len() {
            return;
        }
        // Parabolic peak for a finer tempo than one hop allows.
        let (l, c, r) = (values[best - 1], values[best], values[best + 1]);
        let bend = l - 2.0 * c + r;
        // Only refine a real peak (higher than both neighbours), and never by more than half a step.
        let shift = if c > l && c > r && bend < -1e-9 { (0.5 * (l - r) / bend).clamp(-0.5, 0.5) } else { 0.0 };
        let exact = best as f64 + shift;
        let tempo = 60.0 / (exact * hop);
        if !tempo.is_finite() {
            return;
        }
        let tempo = tempo.clamp(MIN_BPM, MAX_BPM);
        self.confidence += 0.3 * ((c * 2.2).clamp(0.0, 1.0) - self.confidence);
        if self.bpm == 0.0 || (tempo - self.bpm).abs() / self.bpm > 0.05 {
            self.bpm = tempo;
        } else {
            self.bpm += 0.2 * (tempo - self.bpm);
        }

        // Where do the beats fall? Slide a comb of this period across the recent energy.
        let period = 60.0 / self.bpm / hop;
        let last = x.len() - 1;
        let (mut best_offset, mut best_sum) = (0.0, f64::MIN);
        let steps = period.round() as usize;
        for o in 0..steps {
            let offset = o as f64;
            let mut sum = 0.0;
            let mut k = 0.0;
            while offset + k * period <= last as f64 && k < 12.0 {
                let i = last as f64 - offset - k * period;
                sum += s[i.round() as usize] * (1.0 - k * 0.05);
                k += 1.0;
            }
            if sum > best_sum {
                best_sum = sum;
                best_offset = offset;
            }
        }
        // That many hops have passed since the last beat, so this is the phase now.
        let target = best_offset / period;
        let mut error = target - self.count.rem_euclid(1.0);
        error -= error.round();
        // Follow gently once locked, so a stray hit can't make the character lurch.
        let pull = if self.confidence > 0.25 { 0.25 } else { 0.6 };
        self.count += pull * error;
    }
}

/// mpv's PipeWire stream, found by the unique client name Sidechain gave it.
fn find_stream(client_name: &str) -> Option<String> {
    let out = Command::new("pw-dump").stderr(Stdio::null()).output().ok()?;
    let all: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    all.as_array()?.iter().find_map(|o| {
        let p = &o["info"]["props"];
        let is_output = p["media.class"].as_str()?.starts_with("Stream/Output/Audio");
        let named = p["application.name"].as_str() == Some(client_name) || p["node.name"].as_str() == Some(client_name);
        if is_output && named {
            p["object.serial"].as_u64().map(|s| s.to_string())
        } else {
            None
        }
    })
}

fn capture(serial: &str, active: &crate::gate::Gate, on_samples: &mut impl FnMut(&[f32])) {
    let properties = format!("{{ target.object={serial} node.dont-fallback=true node.dont-reconnect=true node.passive=true }}");
    let mut cmd = Command::new("pw-record");
    cmd.args(["--target", serial, "-P", &properties, "--rate", &RATE.to_string(), "--channels", "1", "--format", "f32", "--raw", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let Ok(mut child) = cmd.spawn() else { return };
    let Some(mut out) = child.stdout.take() else { return };
    let mut bytes = [0u8; HOP * 4];
    let mut samples: Vec<f32> = Vec::with_capacity(HOP);
    // Stop listening as soon as nobody can see the beat light or meters, even while paused (when
    // no audio arrives): wait for data at most a third of a second, then look at the switch again.
    let fd = std::os::fd::AsRawFd::as_raw_fd(&out);
    loop {
        if !active.is_on() {
            break;
        }
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let ready = unsafe { libc::poll(&mut poll, 1, 300) };
        if ready < 0 {
            break;
        }
        if ready == 0 {
            continue;
        }
        if out.read_exact(&mut bytes).is_err() {
            break;
        }
        samples.clear();
        samples.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        on_samples(&samples);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Follow the named stream for as long as Sidechain runs. mpv may reopen its stream between songs, so
/// this keeps looking, and the tempo carries over until the new song says otherwise.
/// `active` is on only while the rack is out and music is playing; otherwise nothing is captured
/// or looked up.
pub fn follow(client_name: String, active: Arc<crate::gate::Gate>) -> Arc<Mutex<Beat>> {
    let shared = Arc::new(Mutex::new(Beat::default()));
    let out = shared.clone();
    std::thread::spawn(move || {
        let mut tracker = Tracker::default();
        loop {
            active.wait_on(); // asleep while the rack is closed or nothing plays
            match std::env::var("SIDECHAIN_BEAT_TARGET").ok().or_else(|| find_stream(&client_name)) {
                Some(serial) => capture(&serial, &active, &mut |samples| {
                    tracker.feed(samples);
                    if let Ok(mut b) = out.lock() {
                        *b = tracker.snapshot(Instant::now());
                    }
                }),
                None => {}
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    shared
}

/// `sidechain --analyze < audio.raw` (mono f32, 11025 Hz): prints the tempo as it goes, for checking.
pub fn analyze_stdin() {
    let mut data = Vec::new();
    if std::io::stdin().read_to_end(&mut data).is_err() {
        return;
    }
    let samples: Vec<f32> = data.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let mut t = Tracker::default();
    for (i, chunk) in samples.chunks(RATE * 5).enumerate() {
        t.feed(chunk);
        println!("{:>3}s  {:>6.1} BPM  confidence {:.2}", (i + 1) * 5, t.bpm, t.confidence);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kick drum at this tempo, over quiet noise from a simple repeatable generator.
    fn kicks(bpm: f64, seconds: f64) -> Vec<f32> {
        let total = (seconds * RATE as f64) as usize;
        let period = 60.0 / bpm * RATE as f64;
        let mut seed = 12345u32;
        (0..total)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 16) as f32 / 65536.0 - 0.5;
                let since = (i as f64 % period) / RATE as f64;
                let kick = (-since * 22.0).exp() * (2.0 * std::f64::consts::PI * 60.0 * since).sin();
                (kick * 0.6) as f32 + noise * 0.01
            })
            .collect()
    }

    fn tracked(bpm: f64, seconds: f64) -> Tracker {
        let mut t = Tracker::default();
        t.feed(&kicks(bpm, seconds));
        t
    }

    #[test]
    fn finds_the_tempo_of_a_steady_kick() {
        for bpm in [85.0, 96.0, 110.0, 128.0, 140.0] {
            let t = tracked(bpm, 20.0);
            let found = t.bpm;
            assert!((found - bpm).abs() / bpm < 0.03, "{bpm} BPM was heard as {found}");
            assert!(t.confidence > 0.3, "{bpm} BPM confidence {}", t.confidence);
        }
    }

    #[test]
    fn beats_land_on_the_kicks() {
        for bpm in [96.0, 128.0] {
            // End exactly on a kick, so the phase should be near a whole beat.
            let period = 60.0 / bpm;
            let t = tracked(bpm, (20.0 / period).round() * period + 0.05);
            let phase = t.count.rem_euclid(1.0);
            let off = phase.min(1.0 - phase);
            assert!(off < 0.2, "{bpm} BPM phase was off by {off:.2} of a beat");
        }
    }

    #[test]
    fn a_tempo_change_is_followed() {
        let mut t = Tracker::default();
        t.feed(&kicks(90.0, 15.0));
        t.feed(&kicks(126.0, 15.0));
        assert!((t.bpm - 126.0).abs() < 5.0, "heard {}", t.bpm);
    }

    #[test]
    fn silence_has_no_confidence() {
        let mut t = tracked(120.0, 12.0);
        assert!(t.confidence > 0.3);
        t.feed(&vec![0.0; RATE * 8]);
        assert!(t.confidence < 0.1, "confidence {}", t.confidence);
    }

    #[test]
    fn plain_noise_earns_little_confidence() {
        let mut seed = 7u32;
        let noise: Vec<f32> = (0..RATE * 15)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                ((seed >> 16) as f32 / 65536.0 - 0.5) * 0.2
            })
            .collect();
        let mut t = Tracker::default();
        t.feed(&noise);
        assert!(t.confidence < 0.3, "confidence {}", t.confidence);
    }

    #[test]
    fn count_carries_forward_between_audio_chunks() {
        let t0 = Instant::now();
        let b = Beat { count: 4.0, bpm: 120.0, confidence: 1.0, pulse: 0.0, at: t0, ..Default::default() };
        assert!((b.count_now(t0 + Duration::from_millis(500)) - 5.0).abs() < 1e-6);
    }
}

#[cfg(test)]
mod meter_tests {
    use super::*;

    #[test]
    fn a_low_tone_lights_the_low_bands_and_the_vu() {
        let mut t = Tracker::default();
        let tone: Vec<f32> = (0..RATE).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / RATE as f64).sin()) as f32).collect();
        t.feed(&tone);
        let b = t.snapshot(Instant::now());
        assert!(b.bands[1] > 0.7, "100 Hz band lit: {:?}", b.bands);
        assert!(b.bands[6] < b.bands[1] - 0.3, "3 kHz band much lower: {:?}", b.bands);
        assert!(b.vu > -12.0 && b.vu < 3.0, "vu {}", b.vu);
        assert!(b.peak > -8.0, "peak {}", b.peak);
        let mut quiet = Tracker::default();
        quiet.feed(&vec![0.0f32; RATE]);
        assert!(quiet.snapshot(Instant::now()).vu < -50.0);
    }
}
