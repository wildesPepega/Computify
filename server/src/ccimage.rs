//! Image -> CC:Tweaked monitor converter.
//!
//! Goal: the best possible image quality within the limits of CC:Tweaked:
//!  * 16 colours per screen, but a freely selectable palette (`setPaletteColour`)
//!  * teletext characters 128..159: every text cell = 2x3 sub-pixels, but only 2 colours (fg/bg) per cell
//!  * sub-pixels are square (cell 6x9 px -> 2x3 sub-pixels of 3x3 px)
//!
//! Pipeline:
//!  1. border trimming (black letterbox bars in YouTube thumbnails)
//!  2. Lanczos3 scaling to (w*2) x (h*3) sub-pixels
//!  3. work in the OKLab colour space (perceptually uniform distances)
//!  4. k-means++ palette: fixed UI colours stay, the remaining slots are optimised
//!  5. per cell the optimal colour pair (all 120 pairs are tested)
//!  6. Floyd-Steinberg error diffusion that respects the 2-colours-per-cell rule

use image::{imageops, imageops::FilterType, DynamicImage, Rgb, RgbImage};
use serde::Serialize;

/// Character index 0..31 -> char(128+n). In Lua: `string.char(128 + tonumber(c, 32))`.
const B32: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";
const HEX: &[u8; 16] = b"0123456789abcdef";

type Lab = [f32; 3];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fit {
    Contain,
    Cover,
}

#[derive(Serialize)]
pub struct Rendered {
    pub w: u32,
    pub h: u32,
    pub palette: Vec<u32>,
    /// per row: [text, fg, bg] for term.blit (text is base32-encoded)
    pub rows: Vec<[String; 3]>,
}

// ------------------------------------------------------------------ Colour space

fn srgb_to_lin(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn lin_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn rgb_to_oklab(rgb: [f32; 3]) -> Lab {
    let (r, g, b) = (srgb_to_lin(rgb[0]), srgb_to_lin(rgb[1]), srgb_to_lin(rgb[2]));
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn oklab_to_rgb(lab: Lab) -> [f32; 3] {
    let [ll, a, b] = lab;
    let l = (ll + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (ll - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (ll - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        lin_to_srgb(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        lin_to_srgb(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s),
        lin_to_srgb(-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s),
    ]
}

pub fn hex_to_rgb(h: u32) -> [f32; 3] {
    [((h >> 16) & 255) as f32 / 255.0, ((h >> 8) & 255) as f32 / 255.0, (h & 255) as f32 / 255.0]
}

fn rgb_to_hex(c: [f32; 3]) -> u32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (q(c[0]) << 16) | (q(c[1]) << 8) | q(c[2])
}

#[inline]
fn dist(a: &Lab, b: &Lab) -> f32 {
    let (x, y, z) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    x * x + y * y + z * z
}

#[inline]
fn clamp_lab(v: Lab) -> Lab {
    [v[0].clamp(0.0, 1.0), v[1].clamp(-0.4, 0.4), v[2].clamp(-0.4, 0.4)]
}

/// Minimal deterministic PRNG (xorshift64*) so equal inputs produce equal images.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

// ------------------------------------------------------------- Preparation --

fn trim_borders(img: RgbImage, tol: i32) -> RgbImage {
    let (w, h) = img.dimensions();
    if w < 4 || h < 4 {
        return img;
    }
    let corner = *img.get_pixel(0, 0);
    let differs = |p: &Rgb<u8>| (0..3).any(|i| (p[i] as i32 - corner[i] as i32).abs() > tol);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels() {
        if differs(p) {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x1 < x0 || y1 < y0 {
        return img;
    }
    let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
    if (bw as f32) < w as f32 * 0.3 || (bh as f32) < h as f32 * 0.3 || (bw == w && bh == h) {
        return img;
    }
    imageops::crop_imm(&img, x0, y0, bw, bh).to_image()
}

fn fit_image(img: &RgbImage, pw: u32, ph: u32, fit: Fit, bg: u32) -> RgbImage {
    match fit {
        Fit::Cover => {
            let d = DynamicImage::ImageRgb8(img.clone());
            d.resize_to_fill(pw, ph, FilterType::Lanczos3).to_rgb8()
        }
        Fit::Contain => {
            let scale = (pw as f32 / img.width() as f32).min(ph as f32 / img.height() as f32);
            let nw = ((img.width() as f32 * scale).round() as u32).clamp(1, pw);
            let nh = ((img.height() as f32 * scale).round() as u32).clamp(1, ph);
            let resized = imageops::resize(img, nw, nh, FilterType::Lanczos3);
            let bgc = Rgb([(bg >> 16) as u8, (bg >> 8) as u8, bg as u8]);
            let mut canvas = RgbImage::from_pixel(pw, ph, bgc);
            imageops::overlay(&mut canvas, &resized, ((pw - nw) / 2) as i64, ((ph - nh) / 2) as i64);
            canvas
        }
    }
}

// ------------------------------------------------------------------ Palette --

/// k-means in OKLab. `fixed[i] = Some(lab)` -> slot is fixed (UI colour).
/// `init`: previous palette as warm start (video: faster and less flicker between frames).
fn build_palette(
    pixels: &[Lab],
    fixed: &[Option<Lab>; 16],
    iters: usize,
    init: Option<&[Lab; 16]>,
    max_samples: usize,
) -> [Lab; 16] {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let sample: Vec<Lab> = if pixels.len() > max_samples {
        (0..max_samples).map(|_| pixels[rng.below(pixels.len())]).collect()
    } else {
        pixels.to_vec()
    };
    let fixed_c: Vec<Lab> = fixed.iter().flatten().copied().collect();
    let free_slots: Vec<usize> = (0..16).filter(|&i| fixed[i].is_none()).collect();
    let k = free_slots.len();

    // k-means++: fixed colours count as already placed centres
    let mut d: Vec<f32> = sample
        .iter()
        .map(|p| fixed_c.iter().map(|c| dist(p, c)).fold(f32::MAX, f32::min).min(10.0))
        .collect();
    let mut centers: Vec<Lab> = Vec::with_capacity(k);
    if let Some(prev) = init {
        centers.extend(free_slots.iter().map(|&s| prev[s]));
    }
    while centers.len() < k {
        let total: f64 = d.iter().map(|&v| v as f64).sum();
        let idx = if total <= 0.0 {
            rng.below(sample.len())
        } else {
            let mut t = rng.unit() * total;
            let mut pick = sample.len() - 1;
            for (i, &v) in d.iter().enumerate() {
                t -= v as f64;
                if t <= 0.0 {
                    pick = i;
                    break;
                }
            }
            pick
        };
        let c = sample[idx];
        centers.push(c);
        for (dv, p) in d.iter_mut().zip(&sample) {
            *dv = dv.min(dist(p, &c));
        }
    }

    let nf = fixed_c.len();
    let mut assign = vec![0usize; sample.len()];
    let mut best_d = vec![0f32; sample.len()];
    for _ in 0..iters {
        for (i, p) in sample.iter().enumerate() {
            let (mut bi, mut bd) = (0usize, f32::MAX);
            for (j, c) in fixed_c.iter().chain(centers.iter()).enumerate() {
                let dd = dist(p, c);
                if dd < bd {
                    bd = dd;
                    bi = j;
                }
            }
            assign[i] = bi;
            best_d[i] = bd;
        }
        let mut sums = vec![[0f64; 4]; k];
        for (p, &a) in sample.iter().zip(&assign) {
            if a >= nf {
                let s = &mut sums[a - nf];
                s[0] += p[0] as f64;
                s[1] += p[1] as f64;
                s[2] += p[2] as f64;
                s[3] += 1.0;
            }
        }
        for (j, s) in sums.iter().enumerate() {
            if s[3] > 0.0 {
                centers[j] = [(s[0] / s[3]) as f32, (s[1] / s[3]) as f32, (s[2] / s[3]) as f32];
            } else {
                // empty cluster -> move it to the worst-explained pixel
                let worst = best_d
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                centers[j] = sample[worst];
                best_d[worst] = 0.0;
            }
        }
    }

    let mut pal = [[0f32; 3]; 16];
    for i in 0..16 {
        if let Some(c) = fixed[i] {
            pal[i] = c;
        }
    }
    for (j, &slot) in free_slots.iter().enumerate() {
        pal[slot] = centers[j];
    }
    pal
}

// ---------------------------------------------------------------- Rendering --

/// Floyd-Steinberg targets relative to the sub-pixel: (dy, dx, weight)
const FS: [(i32, i32, f32); 4] = [(0, 1, 7.0 / 16.0), (1, -1, 3.0 / 16.0), (1, 0, 5.0 / 16.0), (1, 1, 1.0 / 16.0)];

/// All 120 unordered colour pairs.
fn pairs() -> Vec<(u8, u8)> {
    let mut v = Vec::with_capacity(120);
    for i in 0..16u8 {
        for j in (i + 1)..16u8 {
            v.push((i, j));
        }
    }
    v
}

/// Quantises the sub-pixels to palette indices: per cell the best colour pair,
/// then Floyd-Steinberg error diffusion that respects the 2-colour rule.
fn quantize(work: &mut [Lab], w: usize, h: usize, pal: &[Lab; 16], dither: f32) -> Vec<u8> {
    let (pwi, phi) = (w * 2, h * 3);
    let mut out = vec![0u8; pwi * phi];
    let pairs = pairs();
    for cy in 0..h {
        for cx in 0..w {
            // optimal colour pair for the 6 sub-pixels (including diffused error)
            let mut dmat = [[0f32; 16]; 6];
            for k in 0..6 {
                let (x, y) = (cx * 2 + k % 2, cy * 3 + k / 2);
                let v = clamp_lab(work[y * pwi + x]);
                for c in 0..16 {
                    dmat[k][c] = dist(&v, &pal[c]);
                }
            }
            let (mut ba, mut bb, mut bc) = (0u8, 1u8, f32::MAX);
            for &(a, b) in &pairs {
                let mut cost = 0f32;
                for row in &dmat {
                    cost += row[a as usize].min(row[b as usize]);
                }
                if cost < bc {
                    bc = cost;
                    ba = a;
                    bb = b;
                }
            }
            // quantise sub-pixels and diffuse the error
            for k in 0..6 {
                let (x, y) = (cx * 2 + k % 2, cy * 3 + k / 2);
                let v = clamp_lab(work[y * pwi + x]);
                let (idx, c) = if dist(&v, &pal[ba as usize]) <= dist(&v, &pal[bb as usize]) {
                    (ba, pal[ba as usize])
                } else {
                    (bb, pal[bb as usize])
                };
                out[y * pwi + x] = idx;
                if dither > 0.0 {
                    let e = [(v[0] - c[0]) * dither, (v[1] - c[1]) * dither, (v[2] - c[2]) * dither];
                    for &(dy, dx, wt) in &FS {
                        let (yy, xx) = (y as i32 + dy, x as i32 + dx);
                        if yy >= 0 && (yy as usize) < phi && xx >= 0 && (xx as usize) < pwi {
                            let t = &mut work[yy as usize * pwi + xx as usize];
                            t[0] += e[0] * wt;
                            t[1] += e[1] * wt;
                            t[2] += e[2] * wt;
                        }
                    }
                }
            }
        }
    }
    out
}

/// One text cell: (teletext bits 0..31, fg palette index, bg palette index)
fn cell(out: &[u8], w: usize, cx: usize, cy: usize) -> (usize, u8, u8) {
    let pwi = w * 2;
    let px = |k: usize| out[(cy * 3 + k / 2) * pwi + cx * 2 + k % 2];
    let back = px(5); // bottom-right sub-pixel is always the background
    let mut fore = back;
    let mut bits = 0usize;
    for k in 0..5 {
        if px(k) != back {
            fore = px(k);
            bits |= 1 << k;
        }
    }
    (bits, fore, back)
}

fn palette_hex(pal: &[Lab; 16], fixed_hex: &[Option<u32>; 16]) -> Vec<u32> {
    let mut palette: Vec<u32> = pal.iter().map(|&c| rgb_to_hex(oklab_to_rgb(c))).collect();
    for i in 0..16 {
        if let Some(hx) = fixed_hex[i] {
            palette[i] = hx; // fixed slots exactly (no rounding errors)
        }
    }
    palette
}

fn fixed_to_lab(fixed_hex: &[Option<u32>; 16]) -> [Option<Lab>; 16] {
    let mut fixed_lab = [None; 16];
    for i in 0..16 {
        fixed_lab[i] = fixed_hex[i].map(|h| rgb_to_oklab(hex_to_rgb(h)));
    }
    fixed_lab
}

pub fn render(
    src: &DynamicImage,
    w: u32,
    h: u32,
    fixed_hex: &[Option<u32>; 16],
    fit: Fit,
    bg_slot: usize,
    dither: f32,
    trim: bool,
) -> Rendered {
    let mut rgb = src.to_rgb8();
    if trim {
        rgb = trim_borders(rgb, 18);
    }
    let (pw, ph) = (w * 2, h * 3);
    let bg = fixed_hex[bg_slot.min(15)].unwrap_or(0);
    let img = fit_image(&rgb, pw, ph, fit, bg);

    let mut work: Vec<Lab> = img
        .pixels()
        .map(|p| rgb_to_oklab([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]))
        .collect();
    let pal = build_palette(&work, &fixed_to_lab(fixed_hex), 16, None, 40_000);
    let out = quantize(&mut work, w as usize, h as usize, &pal, dither);

    let mut rows = Vec::with_capacity(h as usize);
    for cy in 0..h as usize {
        let (mut t, mut f, mut b) = (String::new(), String::new(), String::new());
        for cx in 0..w as usize {
            let (bits, fore, back) = cell(&out, w as usize, cx, cy);
            t.push(B32[bits] as char);
            f.push(HEX[fore as usize] as char);
            b.push(HEX[back as usize] as char);
        }
        rows.push([t, f, b]);
    }
    Rendered { w, h, palette: palette_hex(&pal, fixed_hex), rows }
}

/// Converts video frames (raw RGB24, (w*2) x (h*3) pixels) into a compact binary frame:
///   48 bytes palette (16 x RGB), then per row: w bytes text (chars 128..159),
///   w bytes fg (hex digits), w bytes bg (hex digits) -> ready for term.blit.
/// The palette of the previous frame is the warm start for the next one.
pub struct VideoRenderer {
    w: usize,
    h: usize,
    fixed_hex: [Option<u32>; 16],
    fixed_lab: [Option<Lab>; 16],
    dither: f32,
    prev: Option<[Lab; 16]>,
    frames: u64,
}

impl VideoRenderer {
    pub fn new(w: usize, h: usize, fixed_hex: [Option<u32>; 16], dither: f32) -> Self {
        Self { w, h, fixed_lab: fixed_to_lab(&fixed_hex), fixed_hex, dither, prev: None, frames: 0 }
    }

    pub fn frame_bytes(&self) -> usize {
        self.w * 2 * self.h * 3 * 3
    }

    pub fn render(&mut self, rgb: &[u8]) -> Vec<u8> {
        let mut work: Vec<Lab> = rgb
            .as_chunks::<3>().0.iter()
            .map(|p| rgb_to_oklab([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]))
            .collect();
        // full k-means every 2 s (scene changes), otherwise a few warm-started iterations
        let fresh = self.prev.is_none() || self.frames.is_multiple_of(20);
        let pal = if fresh {
            build_palette(&work, &self.fixed_lab, 8, None, 12_000)
        } else {
            build_palette(&work, &self.fixed_lab, 3, self.prev.as_ref(), 8_000)
        };
        self.prev = Some(pal);
        self.frames += 1;
        let out = quantize(&mut work, self.w, self.h, &pal, self.dither);

        let mut buf = Vec::with_capacity(48 + self.w * self.h * 3);
        for c in palette_hex(&pal, &self.fixed_hex) {
            buf.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8]);
        }
        let (mut t, mut f, mut b) = (Vec::new(), Vec::new(), Vec::new());
        for cy in 0..self.h {
            t.clear();
            f.clear();
            b.clear();
            for cx in 0..self.w {
                let (bits, fore, back) = cell(&out, self.w, cx, cy);
                t.push(128 + bits as u8);
                f.push(HEX[fore as usize]);
                b.push(HEX[back as usize]);
            }
            buf.extend_from_slice(&t);
            buf.extend_from_slice(&f);
            buf.extend_from_slice(&b);
        }
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders an image and reconstructs a preview (6x9 px per cell) as CC shows it.
    /// CCYT_TEST_IMG=<input> CCYT_TEST_OUT=<preview.png> cargo test --release -- --nocapture
    #[test]
    fn render_roundtrip() {
        let src = match std::env::var("CCYT_TEST_IMG") {
            Ok(p) => image::open(p).unwrap(),
            Err(_) => DynamicImage::ImageRgb8(RgbImage::from_fn(640, 360, |x, y| {
                Rgb([(x * 255 / 640) as u8, (y * 255 / 360) as u8, 128])
            })),
        };
        let mut fixed = [None; 16];
        fixed[15] = Some(0x111111);
        fixed[0] = Some(0xF0F0F0);
        fixed[7] = Some(0x3A3A3A);
        fixed[8] = Some(0x9A9A9A);
        fixed[14] = Some(0xE53935);
        let (w, h) = (164, 81);
        let t = std::time::Instant::now();
        let r = render(&src, w, h, &fixed, Fit::Contain, 15, 0.85, true);
        eprintln!("render {w}x{h}: {:?}", t.elapsed());
        assert_eq!(r.rows.len(), h as usize);
        assert!(r.rows.iter().all(|row| row.iter().all(|s| s.len() == w as usize)));
        assert_eq!(r.palette[15], 0x111111);

        if let Ok(out) = std::env::var("CCYT_TEST_OUT") {
            let mut img = RgbImage::new(w * 6, h * 9);
            for (cy, row) in r.rows.iter().enumerate() {
                let (t, f, b) = (row[0].as_bytes(), row[1].as_bytes(), row[2].as_bytes());
                for cx in 0..w as usize {
                    let bits = B32.iter().position(|&c| c == t[cx]).unwrap();
                    let fg = r.palette[(f[cx] as char).to_digit(16).unwrap() as usize];
                    let bg = r.palette[(b[cx] as char).to_digit(16).unwrap() as usize];
                    for k in 0..6 {
                        let on = k < 5 && bits & (1 << k) != 0;
                        let c = if on { fg } else { bg };
                        for py in 0..3 {
                            for px in 0..3 {
                                img.put_pixel(
                                    (cx * 6 + (k % 2) * 3 + px) as u32,
                                    (cy * 9 + (k / 2) * 3 + py) as u32,
                                    Rgb([(c >> 16) as u8, (c >> 8) as u8, c as u8]),
                                );
                            }
                        }
                    }
                }
            }
            img.save(out).unwrap();
        }
    }
}
