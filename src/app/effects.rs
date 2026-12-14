//! Effects drawn in code into small pictures, since the software renderer has no
//! shaders: the colourful wave that carries one cover into the next on the now
//! playing view, and the light that rides around the play button.
use crate::AppWindow;
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::cell::RefCell;
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// How long the wave takes to cross the cover.
const WAVE: Duration = Duration::from_millis(820);
/// Frames for the effects, about 60 a second.
const FRAME: Duration = Duration::from_millis(16);

thread_local! {
    static WAVE_TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
    static RING: RefCell<Option<Ring>> = const { RefCell::new(None) };
}

/// Carries `old` into `new` with a wave sweeping across from the lower left, bending
/// the picture and leaving colour on its edges, then shows `new`.
pub fn wave(window: &AppWindow, old: Pixels, new: Pixels) {
    if old.width() != new.width() || old.height() != new.height() {
        window.set_now_big_art(slint::Image::from_rgba8(new));
        return;
    }
    let started = Instant::now();
    let weak = window.as_weak();
    let mut frame = new.clone();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, FRAME, move || {
        let Some(w) = weak.upgrade() else { return };
        let t = started.elapsed().as_secs_f32() / WAVE.as_secs_f32();
        if t >= 1.0 {
            w.set_now_big_art(slint::Image::from_rgba8(new.clone()));
            WAVE_TIMER.with(|cell| cell.borrow_mut().take());
            return;
        }
        wave_frame(&old, &new, t, frame.make_mut_slice());
        w.set_now_big_art(slint::Image::from_rgba8(frame.clone()));
    });
    WAVE_TIMER.with(|cell| *cell.borrow_mut() = Some(timer));
}

/// Stops a wave halfway, as when the view closes.
pub fn stop_wave() {
    WAVE_TIMER.with(|cell| cell.borrow_mut().take());
}

fn ease(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// A bright, soft colour from a hue in 0..1.
fn hue(h: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    let (r, g, b) = match h as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    // Pastel: lifted towards white so it reads as light, not paint.
    [0.35 + 0.65 * r, 0.35 + 0.65 * g, 0.35 + 0.65 * b]
}

/// One frame of the wave at `t` (0 to 1) into `out`.
fn wave_frame(old: &Pixels, new: &Pixels, t: f32, out: &mut [Rgba8Pixel]) {
    let (w, h) = (new.width() as usize, new.height() as usize);
    let (old, new) = (old.as_slice(), new.as_slice());
    let (wf, hf) = (w as f32, h as f32);
    // Half the width of the moving band, as a share of the sweep.
    let band = 0.17;
    let e = ease(t);
    let front = -band + e * (1.0 + 2.0 * band);
    let lean = 0.35;
    let span = wf + lean * hf;
    let amp = 0.07 * wf;
    let fringe = 0.014 * wf;
    let sample = |src: &[Rgba8Pixel], x: f32, y: usize| {
        let x = (x as isize).clamp(0, w as isize - 1) as usize;
        src[y * w + x]
    };
    for y in 0..h {
        let wobble = (y as f32 * 0.03 + t * 10.0).sin();
        let row = y * w;
        for x in 0..w {
            let i = row + x;
            let d = (x as f32 + lean * (hf - y as f32)) / span - front;
            if d > band {
                out[i] = old[i];
                continue;
            }
            if d < -band {
                out[i] = new[i];
                continue;
            }
            // 1 on the crest, 0 at the band's edges.
            let env = (d / band * PI * 0.5).cos().powi(2);
            let src = if d > 0.0 { old } else { new };
            // The picture is pulled along with the wave and rippled across it.
            let sx = x as f32 - env * (amp * wobble + 0.04 * wf);
            let c = env * fringe;
            let r = sample(src, sx + c, y);
            let g = sample(src, sx, y);
            let b = sample(src, sx - c, y);
            let tint = hue(y as f32 / hf * 0.8 + e * 0.6 + d * 2.0);
            let m = env * 0.5;
            let mix =
                |v: u8, k: f32| (v as f32 * (1.0 - m) + 255.0 * k * m).clamp(0.0, 255.0) as u8;
            // The cover's own rounded shape: both covers share it.
            let alpha = new[i].a.max(old[i].a);
            out[i] = Rgba8Pixel {
                r: mix(r.r, tint[0]),
                g: mix(g.g, tint[1]),
                b: mix(b.b, tint[2]),
                a: alpha,
            };
        }
    }
}

/// The light around the play button: where it is and the frames that draw it.
struct Ring {
    /// Its own frames, only when the waves aren't running to draw it on theirs.
    timer: Option<Timer>,
    phase: f32,
    last: Instant,
    buffer: Pixels,
}

/// The ring's size around a 40px button, in logical pixels.
const RING_SIZE: f32 = 60.0;

/// Starts or stops the light riding around the play button while music plays.
/// `driven`: the waves are running and draw it on their frames (`ring_frame`), so
/// the window isn't redrawn on two clocks.
pub fn ring(window: &AppWindow, playing: bool, driven: bool) {
    let motion = window.global::<crate::Motion>().get_on();
    RING.with(|cell| {
        let mut slot = cell.borrow_mut();
        if !(playing && motion) {
            slot.take();
            return;
        }
        let ring = slot.get_or_insert_with(|| Ring {
            timer: None,
            phase: 0.0,
            last: Instant::now(),
            buffer: Pixels::new(1, 1),
        });
        if driven {
            ring.timer = None;
        } else if ring.timer.is_none() {
            let weak = window.as_weak();
            let timer = Timer::default();
            timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
                if let Some(w) = weak.upgrade() {
                    ring_frame(&w);
                }
            });
            ring.timer = Some(timer);
        }
    });
}

/// Draws the next frame of the light, when it's on.
pub fn ring_frame(window: &AppWindow) {
    let scale = window.window().scale_factor().max(1.0);
    let kick = window.global::<crate::WaveLook>().get_kick();
    let image = RING.with(|cell| {
        let mut slot = cell.borrow_mut();
        let ring = slot.as_mut()?;
        let now = Instant::now();
        let dt = now.duration_since(ring.last).as_secs_f32().min(0.1);
        ring.last = now;
        // About one turn every three seconds, a little quicker on a beat.
        ring.phase = (ring.phase + dt * (2.1 + 2.5 * kick)) % TAU;
        let size = (RING_SIZE * scale).round() as u32;
        if ring.buffer.width() != size {
            ring.buffer = Pixels::new(size, size);
        }
        draw_ring(ring.buffer.make_mut_slice(), size, scale, ring.phase, kick);
        Some(slint::Image::from_rgba8(ring.buffer.clone()))
    });
    if let Some(image) = image {
        window.set_play_ring(image);
    }
}

/// Distance from a rounded square of half-size `half` and corner radius `r`.
fn rounded(x: f32, y: f32, half: f32, r: f32) -> f32 {
    let qx = x.abs() - (half - r);
    let qy = y.abs() - (half - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// A thin line just outside the button's soft square, with two beams of colour
/// travelling round it and a glow that swells on the beat.
fn draw_ring(out: &mut [Rgba8Pixel], size: u32, scale: f32, phase: f32, kick: f32) {
    let c = size as f32 / 2.0;
    // The button playing: a 40px soft square with corners of 0.32 of its size.
    let half = 20.0 * scale;
    let radius = 12.8 * scale;
    let glow = (2.2 + 1.8 * kick) * scale;
    let strength = 0.6 + 0.4 * kick;
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5 - c;
            let py = y as f32 + 0.5 - c;
            let d = rounded(px, py, half, radius);
            let i = (y * size + x) as usize;
            if d < 0.5 * scale {
                out[i] = Rgba8Pixel {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                };
                continue;
            }
            // A line a little apart from the button, about two pixels wide, with a
            // soft glow either side of it.
            let off = (d - 4.0 * scale).abs();
            let line = (1.0 - (off - 0.6 * scale).max(0.0) / (0.8 * scale)).clamp(0.0, 1.0);
            let halo = (-off / glow).exp() * 0.5;
            let angle = py.atan2(px);
            let near = |at: f32| {
                let a = (angle - at + PI).rem_euclid(TAU) - PI;
                (-(a * a) / 0.55).exp()
            };
            let beam = 0.18 + near(phase) + 0.6 * near(phase + PI);
            // A whole turn of colour per turn of the beams, so nothing jumps as they wrap.
            let [r, g, b] = hue(angle / TAU + phase / TAU);
            let a = ((line * 0.95 + halo) * beam * strength).clamp(0.0, 1.0);
            out[i] = Rgba8Pixel {
                r: (r * 255.0) as u8,
                g: (g * 255.0) as u8,
                b: (b * 255.0) as u8,
                a: (a * 255.0) as u8,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(c: u8) -> Pixels {
        let mut p = Pixels::new(64, 64);
        for px in p.make_mut_slice() {
            *px = Rgba8Pixel {
                r: c,
                g: c,
                b: c,
                a: 255,
            };
        }
        p
    }

    #[test]
    fn wave_starts_on_the_old_cover_and_ends_on_the_new() {
        let (old, new) = (solid(0), solid(200));
        let mut out = vec![Rgba8Pixel::default(); 64 * 64];
        wave_frame(&old, &new, 0.0, &mut out);
        assert!(out.iter().all(|p| p.g == 0), "all old at the start");
        wave_frame(&old, &new, 0.999, &mut out);
        assert!(out.iter().all(|p| p.g == 200), "all new at the end");
        wave_frame(&old, &new, 0.5, &mut out);
        let tinted = out.iter().filter(|p| p.r != p.b).count();
        assert!(tinted > 0, "colour on the crest");
    }

    #[test]
    fn ring_is_clear_inside_the_button_and_lit_around_it() {
        let size = 60;
        let mut out = vec![Rgba8Pixel::default(); size * size];
        draw_ring(&mut out, size as u32, 1.0, 0.0, 0.0);
        assert_eq!(out[30 * size + 30].a, 0, "nothing over the button");
        // Four pixels out from the right edge, where the beam starts.
        let ring = out[30 * size + 54].a;
        assert!(ring > 100, "the beam lights the ring");
        assert!(
            out[30 * size + 51].a < ring / 3,
            "a darker gap next to the button"
        );
        assert!(out[0].a < 40, "fades out towards the corners");
    }
}
