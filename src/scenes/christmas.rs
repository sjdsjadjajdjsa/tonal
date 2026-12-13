//! The Christmas scene: snowy spruces in fog under a winter night, a warm glow low
//! on the horizon, snow falling in three depths and fairy lights out of focus.
//!
//! The still part is an illustration, `christmas.jpg`, drawn by
//! packaging/scenes/christmas.py. It is fitted to the window once (again when the
//! window settles at a new size) and kept; each frame copies it and draws only what
//! moves, so it stays sharp at full size without costing more than other scenes.

use super::draw::{C, Canvas, hash, rand, smooth};
use super::{Ctx, Preset};
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::time::{Duration, Instant};

const SNOW: C = [0.92, 0.95, 1.0];
/// Fairy lights; warm and muted, they're seen out of focus.
const LIGHTS: [C; 4] = [
    [1.0, 0.72, 0.38],
    [1.0, 0.42, 0.36],
    [0.98, 0.86, 0.6],
    [0.55, 0.85, 0.62],
];
/// How long the window keeps a size before the still is fitted to it again; until
/// then the last one is stretched, so resizing stays smooth.
const SETTLE: Duration = Duration::from_millis(250);

/// The illustration, decoded each time it's needed: that's only when the window
/// settles at a new size, and keeping the full picture would hold 12 MB.
fn art() -> Option<image::RgbImage> {
    image::load_from_memory(include_bytes!("christmas.jpg"))
        .map(|i| i.to_rgb8())
        .map_err(|e| log::warn!("Christmas scene: {e}"))
        .ok()
}

/// The illustration fitted to `w` by `h`: filling it, cropping what doesn't fit,
/// keeping the middle across and the forest (low in the picture) top to bottom.
fn fitted(w: u32, h: u32) -> Option<image::RgbImage> {
    let art = art()?;
    let (aw, ah) = (art.width() as f32, art.height() as f32);
    let scale = (w as f32 / aw).max(h as f32 / ah);
    let (sw, sh) = (((aw * scale) as u32).max(w), ((ah * scale) as u32).max(h));
    // Shrinking (the usual case) averages pixels with little scratch memory.
    let fit = if scale <= 1.0 {
        image::imageops::thumbnail(&art, sw, sh)
    } else {
        image::imageops::resize(&art, sw, sh, image::imageops::FilterType::Triangle)
    };
    drop(art);
    let ox = (sw - w) / 2;
    let oy = ((sh - h) as f32 * 0.7) as u32;
    Some(image::imageops::crop_imm(&fit, ox, oy, w, h).to_image())
}

/// Paints the illustration into `c` (theme thumbnails and crossfades).
pub fn paint_still(c: &mut Canvas, _k: &Ctx) {
    let Some(fit) = fitted(c.w as u32, c.h as u32) else {
        return c.fill(|_, _, _, v| [0.02, 0.04, 0.08].map(|x| x + 0.08 * v));
    };
    for (p, px) in c.px.iter_mut().zip(fit.pixels()) {
        *p = px.0.map(|v| v as f32 / 255.0);
    }
}

/// A soft dot that moves: where, how big, its colour and how strongly it shows.
struct Dot {
    x: f32,
    y: f32,
    r: f32,
    col: C,
    k: f32,
    /// The fraction of the radius that fades out; near snow is out of focus.
    soft: f32,
}

/// Everything that moves at `time`, in pixels for a `w` by `h` frame.
fn moving(w: usize, h: usize, k: &Ctx) -> Vec<Dot> {
    let (fw, fh) = (w as f32, h as f32);
    let t = k.time;
    let mut dots = Vec::with_capacity(220);
    // A few faint stars high up, breathing slowly.
    for i in 0..28u32 {
        let id = hash(k.seed ^ (i * 3301));
        let x = rand(id) * fw;
        let y = rand(id ^ 1) * 0.3 * fh;
        let breathe = 0.6 + 0.4 * (t * (0.4 + rand(id ^ 2)) + i as f32).sin();
        dots.push(Dot {
            x,
            y,
            r: 0.7 + rand(id ^ 3) * 0.6,
            col: [0.95, 0.96, 1.0],
            k: 0.45 * breathe,
            soft: 0.9,
        });
    }
    // Fairy lights out of focus along the top, as if strung across a window.
    for i in 0..9u32 {
        let id = hash(k.seed ^ (i * 7717) ^ 0xBEEF);
        let f = (i as f32 + 0.5) / 9.0;
        let x = (f + 0.03 * (rand(id) - 0.5)) * fw;
        let sag = 0.035 * (1.0 - ((f * 3.0).fract() * 2.0 - 1.0).powi(2));
        let y = (0.015 + sag + 0.01 * rand(id ^ 1)) * fh;
        let col = LIGHTS[(i as usize) % LIGHTS.len()];
        let breathe = 0.75 + 0.25 * (t * 0.8 + i as f32 * 1.7).sin();
        let glow = (breathe + k.sparkle * 0.5 + k.pulse * 0.25).min(1.4);
        dots.push(Dot {
            x,
            y,
            r: fh * (0.05 + 0.025 * rand(id ^ 2)),
            col,
            k: 0.16 * glow,
            soft: 1.0,
        });
        dots.push(Dot {
            x,
            y,
            r: fh * 0.018,
            col,
            k: 0.22 * glow,
            soft: 0.5,
        });
    }
    // Snow in three depths: far and slow, middle, and big soft flakes close by.
    let layers: [(u32, f32, f32, f32, f32); 3] = [
        (120, 0.0011, 0.022, 0.5, 0.35),
        (55, 0.0022, 0.045, 0.7, 0.45),
        (10, 0.009, 0.09, 0.16, 1.0),
    ];
    for (layer, (count, size, speed, strength, soft)) in layers.into_iter().enumerate() {
        for i in 0..count {
            let id = hash(i ^ (layer as u32 + 1).wrapping_mul(0x9E37_79B9) ^ k.seed);
            // Speed can't follow the music: it multiplies the running time, so any
            // change would jump every flake. The music speeds up `time` itself.
            let fall = speed * (0.75 + 0.5 * rand(id ^ 3));
            let y = (rand(id) + t * fall).rem_euclid(1.1) - 0.05;
            let sway = 0.012 * (t * (0.3 + rand(id ^ 5) * 0.5) + rand(id ^ 9) * 6.3).sin();
            let x = (rand(id ^ 7) + sway + t * 0.004).rem_euclid(1.0);
            let r = fh * size * (0.7 + 0.6 * rand(id ^ 11));
            dots.push(Dot {
                x: x * fw,
                y: y * fh,
                r,
                col: SNOW,
                k: strength,
                soft,
            });
        }
    }
    dots
}

/// Draws the moving dots on a float canvas (for theme thumbnails and crossfades).
pub fn paint_moving(c: &mut Canvas, k: &Ctx) {
    for d in moving(c.w, c.h, k) {
        c.ellipse(d.x, d.y, d.r, d.r, 0.0, d.col, d.k, d.soft);
    }
}

/// The still part at full size, kept between frames.
#[derive(Default)]
pub struct Still {
    key: Option<(u32, u32, u32, bool)>,
    px: Vec<u8>,
    w: u32,
    h: u32,
    frost: Option<SharedPixelBuffer<Rgb8Pixel>>,
    /// A size the window has been at since `.1`, waiting to settle.
    resizing: Option<((u32, u32), Instant)>,
}

impl Still {
    /// One frame at `size`: the kept still, with the snow and lights drawn over it.
    pub fn frame(
        &mut self,
        look: &Preset,
        ctx: &Ctx,
        size: (u32, u32),
        frost: impl FnOnce(&Canvas) -> SharedPixelBuffer<Rgb8Pixel>,
    ) -> (
        SharedPixelBuffer<Rgb8Pixel>,
        Option<SharedPixelBuffer<Rgb8Pixel>>,
    ) {
        let (w, h) = (size.0.max(1), size.1.max(1));
        let glass = look.style == super::Style::Glass;
        let key = (w, h, (look.dim * 1000.0) as u32, glass);
        let resized = self
            .key
            .is_some_and(|k| (k.0, k.1) != (w, h) && (k.2, k.3) == (key.2, key.3));
        // While the window is being resized, stretch the last still rather than
        // fitting the picture again on every frame.
        let settling = resized && {
            let since = match self.resizing {
                Some((s, at)) if s == (w, h) => at,
                _ => {
                    self.resizing = Some(((w, h), Instant::now()));
                    Instant::now()
                }
            };
            since.elapsed() < SETTLE
        };
        if self.key != Some(key) && !settling {
            self.px = still_bytes(w, h, look.dim);
            if glass {
                // A quarter-size copy for the frosted panels.
                let (fw, fh) = ((w as usize / 4).max(8), (h as usize / 4).max(6));
                let mut small = Canvas::default();
                small.resize(fw, fh);
                for y in 0..fh {
                    for x in 0..fw {
                        let i = ((y * 4).min(h as usize - 1) * w as usize
                            + (x * 4).min(w as usize - 1))
                            * 3;
                        small.px[y * fw + x] = [0, 1, 2].map(|c| self.px[i + c] as f32 / 255.0);
                    }
                }
                self.frost = Some(frost(&small));
            } else {
                self.frost = None;
            }
            (self.w, self.h) = (w, h);
            self.key = Some(key);
            self.resizing = None;
        }
        let mut image = SharedPixelBuffer::<Rgb8Pixel>::new(self.w, self.h);
        let out = image.make_mut_bytes();
        out.copy_from_slice(&self.px);
        let keep = 1.0 - look.dim.clamp(0.0, 0.85) * 0.6;
        let (fw, fh) = (self.w as usize, self.h as usize);
        for d in moving(fw, fh, ctx) {
            blend_dot(out, fw, fh, &d, keep);
        }
        (image, self.frost.clone())
    }
}

/// The still at `w` by `h`, dimmed like the other scenes, as bytes. Dimming adds
/// less than a step of noise, so the night sky shows no bands.
fn still_bytes(w: u32, h: u32, dim: f32) -> Vec<u8> {
    let (wu, hu) = (w as usize, h as usize);
    let mut out = match fitted(w, h) {
        Some(fit) => fit.into_raw(),
        None => vec![8; wu * hu * 3],
    };
    let across: Vec<f32> = (0..wu).map(|x| super::shade_across(x, wu, dim)).collect();
    for (y, row) in out.chunks_exact_mut(wu * 3).enumerate() {
        let down = super::shade_down(y, hu, dim);
        for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let k = across[x] - down;
            let n = rand((y * wu + x) as u32 ^ 0x5bd1_e995) - 0.5;
            for v in px {
                *v = (*v as f32 * k + 0.5 + n).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn blend_dot(out: &mut [u8], w: usize, h: usize, d: &Dot, keep: f32) {
    let r = d.r.max(0.4);
    let x0 = (d.x - r - 1.0).floor().max(0.0) as usize;
    let y0 = (d.y - r - 1.0).floor().max(0.0) as usize;
    let x1 = ((d.x + r + 1.0).ceil() as usize).min(w.saturating_sub(1));
    let y1 = ((d.y + r + 1.0).ceil() as usize).min(h.saturating_sub(1));
    if d.x + r < 0.0 || d.y + r < 0.0 || x0 > x1 || y0 > y1 {
        return;
    }
    let edge = 1.0 - d.soft.clamp(0.05, 1.0);
    let col = d.col.map(|v| v * 255.0);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (dx, dy) = (x as f32 + 0.5 - d.x, y as f32 + 0.5 - d.y);
            let dist = (dx * dx + dy * dy).sqrt() / r;
            if dist >= 1.0 {
                continue;
            }
            // Small dots keep a hard but smooth edge a pixel wide.
            let soft = if dist <= edge {
                1.0
            } else {
                1.0 - smooth(edge, 1.0, dist)
            };
            let aa = ((1.0 - dist) * r + 0.5).clamp(0.0, 1.0);
            let a = (soft.min(aa) * d.k * keep).min(1.0);
            let i = (y * w + x) * 3;
            for ch in 0..3 {
                let p = out[i + ch] as f32;
                out[i + ch] = (p + (col[ch] - p) * a + 0.5) as u8;
            }
        }
    }
}
