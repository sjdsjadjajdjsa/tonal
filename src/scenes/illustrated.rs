//! Scenes drawn from an illustration: Christmas eve, Misty pines, Golden hour, Low
//! tide and City rain.
//!
//! Each still is a picture drawn by a script in packaging/scenes (Python writing SVG,
//! rendered by rsvg-convert). It is fitted to the window once (again when the window
//! settles at a new size) and kept; each frame copies it and draws only what moves
//! for that scene (snow, fireflies, sand, glints on the water, rain), so it stays
//! sharp at full size without costing more than the painted scenes.

use super::draw::{C, Canvas, hash, rand, smooth};
use super::{Ctx, Preset, Scene};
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

/// The size every illustration is drawn at.
const ART_SIZE: (f32, f32) = (2560.0, 1600.0);

/// Whether `scene` is drawn from an illustration.
pub fn is(scene: Scene) -> bool {
    matches!(
        scene.kept(),
        Scene::Winter | Scene::Pines | Scene::Tide | Scene::Rain | Scene::Dunes
    )
}

/// The picture behind `scene`, as a JPEG.
fn bytes(scene: Scene) -> &'static [u8] {
    match scene.kept() {
        Scene::Pines => include_bytes!("pines.jpg"),
        Scene::Tide => include_bytes!("tide.jpg"),
        Scene::Rain => include_bytes!("rain.jpg"),
        Scene::Dunes => include_bytes!("dunes.jpg"),
        _ => include_bytes!("christmas.jpg"),
    }
}

/// The illustration, decoded each time it's needed: that's only when the window
/// settles at a new size, and keeping the full picture would hold 12 MB.
fn art(scene: Scene) -> Option<image::RgbImage> {
    image::load_from_memory(bytes(scene))
        .map(|i| i.to_rgb8())
        .map_err(|e| log::warn!("{} scene: {e}", scene.label()))
        .ok()
}

/// The illustration fitted to `w` by `h`: filling it, cropping what doesn't fit,
/// keeping the middle across and the forest (low in the picture) top to bottom.
fn fitted(scene: Scene, w: u32, h: u32) -> Option<image::RgbImage> {
    let art = art(scene)?;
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
pub fn paint_still(scene: Scene, c: &mut Canvas) {
    let Some(fit) = fitted(scene, c.w as u32, c.h as u32) else {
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
    /// For a streak (rain), where its far end is, relative to (x, y); zero for a dot.
    tail: (f32, f32),
}

impl Dot {
    fn new(x: f32, y: f32, r: f32, col: C, k: f32, soft: f32) -> Self {
        Self {
            x,
            y,
            r,
            col,
            k,
            soft,
            tail: (0.0, 0.0),
        }
    }
}

/// Everything that moves at `time`, in pixels for a `w` by `h` frame.
fn snow(w: usize, h: usize, k: &Ctx) -> Vec<Dot> {
    let (fw, fh) = (w as f32, h as f32);
    let t = k.time;
    let mut dots = Vec::with_capacity(220);
    // A few faint stars high up, breathing slowly.
    for i in 0..28u32 {
        let id = hash(k.seed ^ (i * 3301));
        let x = rand(id) * fw;
        let y = rand(id ^ 1) * 0.3 * fh;
        let breathe = 0.6 + 0.4 * (t * (0.4 + rand(id ^ 2)) + i as f32).sin();
        dots.push(Dot::new(
            x,
            y,
            0.7 + rand(id ^ 3) * 0.6,
            [0.95, 0.96, 1.0],
            0.45 * breathe,
            0.9,
        ));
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
        dots.push(Dot::new(
            x,
            y,
            fh * (0.05 + 0.025 * rand(id ^ 2)),
            col,
            0.16 * glow,
            1.0,
        ));
        dots.push(Dot::new(x, y, fh * 0.018, col, 0.22 * glow, 0.5));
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
            dots.push(Dot::new(x * fw, y * fh, r, SNOW, strength, soft));
        }
    }
    dots
}

/// What moves in `scene` at `time`, in pixels for a `w` by `h` frame.
fn moving(scene: Scene, w: usize, h: usize, k: &Ctx) -> Vec<Dot> {
    match scene.kept() {
        Scene::Pines => fireflies(w, h, k),
        Scene::Tide => glints(w, h, k),
        Scene::Rain => rain(w, h, k),
        Scene::Dunes => sand(w, h, k),
        _ => snow(w, h, k),
    }
}

/// Fireflies drifting low among the trees, blinking, and slow mist.
fn fireflies(w: usize, h: usize, k: &Ctx) -> Vec<Dot> {
    let (fw, fh) = (w as f32, h as f32);
    let t = k.time;
    let mut dots = Vec::with_capacity(60);
    for i in 0..10u32 {
        let id = hash(k.seed ^ i.wrapping_mul(0x2F1B) ^ 0x51);
        let x = (rand(id) + 0.02 * t * (0.3 + rand(id ^ 1))).rem_euclid(1.2) - 0.1;
        let y = 0.5 + 0.3 * rand(id ^ 2) + 0.02 * (t * 0.1 + i as f32).sin();
        dots.push(Dot::new(
            x * fw,
            y * fh,
            fh * (0.09 + 0.06 * rand(id ^ 3)),
            [0.75, 0.85, 0.82],
            0.05,
            1.0,
        ));
    }
    for i in 0..34u32 {
        let id = hash(k.seed ^ i.wrapping_mul(0x9E37) ^ 0xF1);
        let speed = 0.4 + 0.6 * rand(id ^ 1);
        let x = rand(id)
            + 0.025 * (t * 0.5 * speed + rand(id ^ 2) * 6.3).sin()
            + 0.01 * (t * 1.3 * speed).cos();
        let y = 0.52 + 0.36 * rand(id ^ 3) + 0.02 * (t * 0.4 * speed + rand(id ^ 4) * 6.3).cos();
        let blink = (0.5 + 0.5 * (t * (0.8 + rand(id ^ 5)) + rand(id ^ 6) * 6.3).sin()).powi(3);
        let glow = (blink + k.sparkle * 0.4 + k.pulse * 0.2).min(1.3);
        let col = [1.0, 0.86, 0.42];
        let (x, y) = (x.rem_euclid(1.0) * fw, y * fh);
        dots.push(Dot::new(x, y, fh * 0.012, col, 0.35 * glow, 1.0));
        dots.push(Dot::new(
            x,
            y,
            fh * 0.0022,
            [1.0, 0.95, 0.7],
            0.9 * glow,
            0.4,
        ));
    }
    dots
}

/// Where a point of the picture (as fractions of its width and height) lands in a
/// `w` by `h` frame, cropped the way `fitted` crops it.
fn place(w: usize, h: usize, ix: f32, iy: f32) -> (f32, f32) {
    let (aw, ah) = ART_SIZE;
    let scale = (w as f32 / aw).max(h as f32 / ah);
    let (sw, sh) = (aw * scale, ah * scale);
    let ox = (sw - w as f32).max(0.0) / 2.0;
    let oy = (sh - h as f32).max(0.0) * 0.7;
    (ix * sw - ox, iy * sh - oy)
}

/// Light catching the water, mostly along the moon's path (packaging/scenes/tide.py:
/// horizon at 50% of the picture, open water to about 68%, the path centred at 58%
/// across, narrow at the horizon and widening towards the shore).
fn glints(w: usize, h: usize, k: &Ctx) -> Vec<Dot> {
    let t = k.time;
    let fh = h as f32;
    let mut dots = Vec::with_capacity(160);
    for i in 0..130u32 {
        let id = hash(k.seed ^ i.wrapping_mul(0x85EB) ^ 0x7A);
        let depth = rand(id).powf(1.3);
        let iy = 0.505 + 0.175 * depth;
        // Most glints on the path; a few scattered over the open water.
        let on_path = rand(id ^ 9) < 0.8;
        let half = if on_path { 0.016 + 0.1 * depth } else { 0.42 };
        let ix = 0.582
            + half * (rand(id ^ 1) * 2.0 - 1.0) * if on_path { rand(id ^ 2).sqrt() } else { 1.0 };
        // Spare the headland's dark reflection on the right.
        if ix > 0.85 && iy < 0.62 && rand(id ^ 8) < 0.85 {
            continue;
        }
        let twinkle =
            ((t * (1.2 + 2.0 * rand(id ^ 3)) + rand(id ^ 4) * 6.3).sin() * 0.5 + 0.5).powi(6);
        let glow = (twinkle * (if on_path { 1.0 } else { 0.5 }) * (0.9 + k.sparkle * 0.8)).min(1.4);
        if glow < 0.02 {
            continue;
        }
        let (x, y) = place(w, h, ix, iy);
        let r = fh * (0.0014 + 0.0014 * rand(id ^ 5)) * (0.7 + depth * 1.4);
        dots.push(Dot::new(x, y, r * 3.2, [0.8, 0.9, 1.0], 0.22 * glow, 1.0));
        dots.push(Dot::new(x, y, r, [1.0, 1.0, 1.0], 0.9 * glow, 0.35));
    }
    dots
}

/// Rain in three depths, slanting a little in the wind, and a few city lights out
/// of focus drifting past.
fn rain(w: usize, h: usize, k: &Ctx) -> Vec<Dot> {
    let (fw, fh) = (w as f32, h as f32);
    let t = k.time;
    let mut dots = Vec::with_capacity(240);
    let bokeh: [C; 4] = [
        [1.0, 0.3, 0.7],
        [0.3, 0.85, 1.0],
        [1.0, 0.7, 0.35],
        [0.7, 0.45, 1.0],
    ];
    for i in 0..9u32 {
        let id = hash(k.seed ^ i.wrapping_mul(0x6A09) ^ 0xB0);
        let x = (rand(id) + t * 0.006 * (0.5 + rand(id ^ 1))).rem_euclid(1.2) - 0.1;
        let y = if i % 2 == 0 {
            0.05 + 0.15 * rand(id ^ 2)
        } else {
            0.78 + 0.12 * rand(id ^ 2)
        };
        let col = bokeh[(i as usize) % bokeh.len()];
        let breathe = 0.75 + 0.25 * (t * 0.5 + i as f32 * 1.3).sin();
        let k_glow = (breathe + k.pulse * 0.3).min(1.3);
        dots.push(Dot::new(
            x * fw,
            y * fh,
            fh * (0.035 + 0.03 * rand(id ^ 3)),
            col,
            0.1 * k_glow,
            1.0,
        ));
    }
    // (count, length, fall per second, width, strength) for far, middle and near.
    let layers: [(u32, f32, f32, f32, f32); 3] = [
        (130, 0.025, 1.1, 0.5, 0.22),
        (60, 0.045, 1.6, 0.75, 0.3),
        (14, 0.09, 2.4, 1.1, 0.35),
    ];
    for (layer, (count, length, fall, width, strength)) in layers.into_iter().enumerate() {
        for i in 0..count {
            let id = hash(i ^ (layer as u32 + 7).wrapping_mul(0x9E37_79B9) ^ k.seed);
            let speed = fall * (0.85 + 0.3 * rand(id ^ 3));
            let y = (rand(id) + t * speed).rem_euclid(1.25) - 0.15;
            let x = (rand(id ^ 7) + t * speed * 0.12).rem_euclid(1.1) - 0.05;
            let len = length * fh * (0.8 + 0.4 * rand(id ^ 5));
            let mut drop = Dot::new(x * fw, y * fh, width, [0.78, 0.84, 1.0], strength, 0.6);
            // The tail trails up and back against the slant.
            drop.tail = (-len * 0.12, -len);
            dots.push(drop);
        }
    }
    dots
}

/// Sand blowing off the dunes: fine specks skimming low in the wind, and faint
/// wisps of dust.
fn sand(w: usize, h: usize, k: &Ctx) -> Vec<Dot> {
    let (fw, fh) = (w as f32, h as f32);
    let t = k.time;
    let mut dots = Vec::with_capacity(150);
    for i in 0..8u32 {
        let id = hash(k.seed ^ i.wrapping_mul(0x3C6E) ^ 0xD5);
        let speed = 0.03 + 0.03 * rand(id ^ 1);
        let x = (rand(id) + t * speed).rem_euclid(1.4) - 0.2;
        let y = 0.5 + 0.3 * rand(id ^ 2) + 0.01 * (t * 0.3 + i as f32).sin();
        let len = fw * (0.12 + 0.1 * rand(id ^ 3));
        let mut wisp = Dot::new(x * fw, y * fh, fh * 0.012, [1.0, 0.82, 0.6], 0.05, 1.0);
        wisp.tail = (-len, len * 0.02);
        dots.push(wisp);
    }
    for i in 0..70u32 {
        let id = hash(k.seed ^ i.wrapping_mul(0x9E37) ^ 0x5A);
        let speed = 0.06 + 0.1 * rand(id ^ 1);
        let x = (rand(id) + t * speed).rem_euclid(1.1) - 0.05;
        let hop = 0.006 * ((t * (2.0 + 2.0 * rand(id ^ 4)) + rand(id ^ 5) * 6.3).sin()).abs();
        let y = 0.55 + 0.38 * rand(id ^ 2).powf(0.7) - hop;
        let near = rand(id ^ 3);
        let r = 0.45 + near * 0.6;
        // Faint: catching the light now and then rather than streaking.
        let glint =
            (0.08 + 0.18 * near) * (0.6 + 0.4 * (t * 3.0 + i as f32).sin()) + k.sparkle * 0.1;
        let mut speck = Dot::new(
            x * fw,
            y * fh,
            r,
            [1.0, 0.86, 0.66],
            glint.clamp(0.0, 0.4),
            0.6,
        );
        speck.tail = (-r * (1.5 + 2.5 * near), 0.0);
        dots.push(speck);
    }
    dots
}

/// Draws what moves on a float canvas (theme thumbnails and crossfades).
pub fn paint_moving(scene: Scene, c: &mut Canvas, k: &Ctx) {
    for d in moving(scene, c.w, c.h, k) {
        let (len, angle) = (
            (d.tail.0 * d.tail.0 + d.tail.1 * d.tail.1).sqrt(),
            d.tail.1.atan2(d.tail.0),
        );
        if len > 0.0 {
            let (cx, cy) = (d.x + d.tail.0 / 2.0, d.y + d.tail.1 / 2.0);
            c.ellipse(cx, cy, len / 2.0 + d.r, d.r, angle, d.col, d.k, d.soft);
        } else {
            c.ellipse(d.x, d.y, d.r, d.r, 0.0, d.col, d.k, d.soft);
        }
    }
}

/// The still part at full size, kept between frames.
#[derive(Default)]
pub struct Still {
    key: Option<(Scene, u32, u32, u32, bool)>,
    px: Vec<u8>,
    w: u32,
    h: u32,
    frost: Option<SharedPixelBuffer<Rgb8Pixel>>,
    /// A size the window has been at since `.1`, waiting to settle.
    resizing: Option<((u32, u32), Instant)>,
}

impl Still {
    /// The scene this holds a still for, if any yet.
    pub fn scene(&self) -> Option<Scene> {
        self.key.map(|k| k.0)
    }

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
        let scene = look.scene.kept();
        let key = (scene, w, h, (look.dim * 1000.0) as u32, glass);
        let resized = self
            .key
            .is_some_and(|k| (k.1, k.2) != (w, h) && (k.0, k.3, k.4) == (key.0, key.3, key.4));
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
            self.px = still_bytes(scene, w, h, look.dim);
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
        for d in moving(scene, fw, fh, ctx) {
            blend_dot(out, fw, fh, &d, keep);
        }
        (image, self.frost.clone())
    }
}

/// The still at `w` by `h`, dimmed like the other scenes, as bytes. Dimming adds
/// less than a step of noise, so the night sky shows no bands.
fn still_bytes(scene: Scene, w: u32, h: u32, dim: f32) -> Vec<u8> {
    let (wu, hu) = (w as usize, h as usize);
    let mut out = match fitted(scene, w, h) {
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
    let (tx, ty) = d.tail;
    let (lo_x, hi_x) = (d.x.min(d.x + tx), d.x.max(d.x + tx));
    let (lo_y, hi_y) = (d.y.min(d.y + ty), d.y.max(d.y + ty));
    if hi_x + r < 0.0 || hi_y + r < 0.0 {
        return;
    }
    let x0 = (lo_x - r - 1.0).floor().max(0.0) as usize;
    let y0 = (lo_y - r - 1.0).floor().max(0.0) as usize;
    let x1 = ((hi_x + r + 1.0).ceil() as usize).min(w.saturating_sub(1));
    let y1 = ((hi_y + r + 1.0).ceil() as usize).min(h.saturating_sub(1));
    if x0 > x1 || y0 > y1 {
        return;
    }
    let edge = 1.0 - d.soft.clamp(0.05, 1.0);
    let col = d.col.map(|v| v * 255.0);
    let len2 = tx * tx + ty * ty;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (mut dx, mut dy) = (x as f32 + 0.5 - d.x, y as f32 + 0.5 - d.y);
            // A streak: measure from the nearest point on its line, and fade it
            // towards its tail.
            let mut fade = 1.0;
            if len2 > 0.0 {
                let along = ((dx * tx + dy * ty) / len2).clamp(0.0, 1.0);
                dx -= tx * along;
                dy -= ty * along;
                fade = 1.0 - along * 0.85;
            }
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
            let a = (soft.min(aa) * d.k * keep * fade).min(1.0);
            let i = (y * w + x) * 3;
            for ch in 0..3 {
                let p = out[i + ch] as f32;
                out[i + ch] = (p + (col[ch] - p) * a + 0.5) as u8;
            }
        }
    }
}
