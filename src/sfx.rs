//! Short interface sounds, made in code and played on a small output of their own
//! next to mpv. The output opens on first use and closes again once it is quiet.

use cpal::{
    FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use parking_lot::Mutex;
use std::{
    f32::consts::TAU,
    sync::{
        Arc, OnceLock,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::Duration,
};

/// How long the output stays open after the last sound.
const IDLE: Duration = Duration::from_secs(3);

/// The interface's other sounds, each soft and short.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sound {
    /// Two warm mallet notes going up.
    Like,
    /// One soft mallet note, lower.
    Unlike,
    /// A quiet tick, like a trackpad click.
    Queued,
    /// A tick and a light mallet note.
    Added,
    /// Three mallet notes going up, a small flourish.
    Saved,
}

/// The sounds are modelled on small physical things rather than pure tones: a
/// wooden mallet on a bar and a soft mechanical tick. No pitch slides, and every
/// play varies a little, so repeats don't sound machine-made.
#[derive(Clone, Copy)]
enum Shape {
    /// A marimba-like note: a round fundamental, a woody partial near four times
    /// its pitch that dies away almost at once, and a breath of noise on the strike.
    Mallet,
    /// The equalizer's dots landing: a mallet note, shorter and softer.
    Drop,
    /// A soft tick: a few milliseconds of filtered noise over a low thump.
    Tick,
}

impl Shape {
    fn length(self) -> f32 {
        match self {
            Shape::Mallet => 0.42,
            Shape::Drop => 0.2,
            Shape::Tick => 0.06,
        }
    }
}

/// Tiny random numbers for the strike noise and the per-play variation.
fn random() -> f32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEED: AtomicU32 = AtomicU32::new(0x9E37_79B9);
    let mut x = SEED.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    SEED.store(x, Ordering::Relaxed);
    x as f32 / u32::MAX as f32
}

struct Voice {
    shape: Shape,
    freq: f32,
    level: f32,
    /// Seconds since it started; below 0 while it waits its turn.
    t: f32,
    phase: f32,
    partial: f32,
    /// A one-pole low-pass over the strike noise, so it's a soft breath, not hiss.
    noise: f32,
}

impl Voice {
    fn new(shape: Shape, freq: f32, level: f32, delay: f32) -> Self {
        // Each play lands a hair off: within about a sixth of a semitone, and a
        // little louder or softer.
        let detune = 1.0 + (random() - 0.5) * 0.02;
        let loudness = 0.88 + random() * 0.24;
        Self {
            shape,
            freq: freq * detune,
            level: level * loudness,
            t: -delay,
            phase: random(),
            partial: random(),
            noise: 0.0,
        }
    }

    fn done(&self) -> bool {
        self.t >= self.shape.length()
    }

    fn next(&mut self, rate: f32) -> f32 {
        let t = self.t;
        self.t += 1.0 / rate;
        if t < 0.0 || t >= self.shape.length() {
            return 0.0;
        }
        // A short fade at the very end so nothing clicks off.
        let tail = ((self.shape.length() - t) / 0.02).min(1.0);
        let white = random() * 2.0 - 1.0;
        let sample = match self.shape {
            Shape::Mallet | Shape::Drop => {
                let (body, wood) = match self.shape {
                    Shape::Mallet => (0.11, 0.012),
                    _ => (0.045, 0.008),
                };
                self.phase = (self.phase + self.freq / rate).fract();
                self.partial = (self.partial + 3.93 * self.freq / rate).fract();
                // Soft-mallet attack, a few milliseconds, so it's round, not a click.
                let attack = (t / 0.003).min(1.0);
                let fundamental = (self.phase * TAU).sin() * (-t / body).exp();
                let woody = 0.32 * (self.partial * TAU).sin() * (-t / wood).exp();
                self.noise += (white - self.noise) * 0.25;
                let strike = 0.18 * self.noise * (-t / 0.004).exp();
                (fundamental + woody + strike) * attack
            }
            Shape::Tick => {
                self.phase = (self.phase + self.freq / rate).fract();
                self.noise += (white - self.noise) * 0.45;
                let click = self.noise * (-t / 0.0025).exp();
                let thump = 0.7 * (self.phase * TAU).sin() * (-t / 0.018).exp();
                (click + thump) * (t / 0.0008).min(1.0)
            }
        };
        sample * tail * self.level
    }
}

type Voices = Arc<Mutex<Vec<Voice>>>;

static OUT: OnceLock<Sender<Vec<Voice>>> = OnceLock::new();

fn send(voices: Vec<Voice>) {
    let tx = OUT.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("sfx".into())
            .spawn(move || run(rx));
        tx
    });
    let _ = tx.send(voices);
}

/// Opens the output ahead of a sound so the first one isn't late.
pub fn warm() {
    send(Vec::new());
}

/// Plays one equalizer dot landing at `freq` Hz; `level` is 0 to 1.
pub fn bubble(freq: f32, level: f32) {
    if level > 0.0 {
        send(vec![Voice::new(Shape::Drop, freq, level * 0.8, 0.0)]);
    }
}

/// Plays `sound`; `level` is 0 to 1.
pub fn play(sound: Sound, level: f32) {
    if level <= 0.0 {
        return;
    }
    // Notes from one warm major chord (G), in the range of a small marimba.
    let notes: &[(Shape, f32, f32, f32)] = match sound {
        Sound::Like => &[
            (Shape::Mallet, 587.3, 0.7, 0.0),
            (Shape::Mallet, 880.0, 0.6, 0.075),
        ],
        Sound::Unlike => &[(Shape::Mallet, 392.0, 0.55, 0.0)],
        Sound::Queued => &[(Shape::Tick, 220.0, 0.6, 0.0)],
        Sound::Added => &[
            (Shape::Tick, 220.0, 0.55, 0.0),
            (Shape::Mallet, 784.0, 0.35, 0.05),
        ],
        Sound::Saved => &[
            (Shape::Mallet, 587.3, 0.5, 0.0),
            (Shape::Mallet, 740.0, 0.5, 0.07),
            (Shape::Mallet, 880.0, 0.55, 0.14),
        ],
    };
    send(
        notes
            .iter()
            .map(|&(shape, freq, gain, delay)| Voice::new(shape, freq, gain * level, delay))
            .collect(),
    );
}

fn run(rx: Receiver<Vec<Voice>>) {
    let voices: Voices = Arc::default();
    while let Ok(new) = rx.recv() {
        voices.lock().extend(new);
        let Some(stream) = open(voices.clone()) else {
            // No output to play on (none plugged in, or one held exclusively):
            // drop these sounds and try again with the next one.
            voices.lock().clear();
            continue;
        };
        loop {
            match rx.recv_timeout(IDLE) {
                Ok(new) => voices.lock().extend(new),
                Err(RecvTimeoutError::Timeout) if voices.lock().is_empty() => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        drop(stream);
        voices.lock().clear();
    }
}

fn open(voices: Voices) -> Option<Stream> {
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    let format = config.sample_format();
    let config: StreamConfig = config.into();
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, voices),
        SampleFormat::I16 => build::<i16>(&device, config, voices),
        SampleFormat::I32 => build::<i32>(&device, config, voices),
        SampleFormat::U16 => build::<u16>(&device, config, voices),
        _ => None,
    }?;
    stream.play().ok()?;
    Some(stream)
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: StreamConfig,
    voices: Voices,
) -> Option<Stream> {
    let rate = config.sample_rate as f32;
    let channels = config.channels as usize;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &OutputCallbackInfo| {
                let Some(mut voices) = voices.try_lock() else {
                    data.fill(T::from_sample(0.0));
                    return;
                };
                for frame in data.chunks_mut(channels) {
                    let mix: f32 = voices.iter_mut().map(|v| v.next(rate)).sum();
                    frame.fill(T::from_sample(mix.tanh()));
                }
                voices.retain(|v| !v.done());
            },
            |err| log::warn!("sfx output: {err}"),
            None,
        )
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(shape: Shape, freq: f32) -> Vec<f32> {
        let mut voice = Voice::new(shape, freq, 1.0, 0.0);
        let mut out = Vec::new();
        while !voice.done() {
            out.push(voice.next(48_000.0));
        }
        out
    }

    #[test]
    fn sounds_are_short_quiet_and_end_silently() {
        for shape in [Shape::Mallet, Shape::Drop, Shape::Tick] {
            let out = render(shape, 600.0);
            let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak > 0.05 && peak <= 1.6, "peak {peak}");
            assert!(out.last().unwrap().abs() < 0.01, "ends without a click");
            assert!(out.len() as f32 / 48_000.0 <= 0.45);
        }
    }

    #[test]
    fn repeats_vary_a_little() {
        let a = Voice::new(Shape::Mallet, 600.0, 1.0, 0.0);
        let b = Voice::new(Shape::Mallet, 600.0, 1.0, 0.0);
        assert_ne!(a.freq, b.freq);
        assert!((a.freq / 600.0 - 1.0).abs() <= 0.011);
    }
}
