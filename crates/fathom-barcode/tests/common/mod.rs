//! Test support: reference encodings, a seeded random source, and frames drawn from a symbol's
//! modules the way a phone camera might see them (tilted, blurred, unevenly lit, noisy).

#![allow(dead_code)]

use fathom_barcode::Format;

pub struct Reference {
    pub encoder: String,
    pub format: Format,
    pub text: Vec<u8>,
    pub modules: Vec<bool>,
}

pub fn references() -> Vec<Reference> {
    let raw = include_str!("../fixtures/reference.txt");
    raw.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 4, "{l}");
            let format = match f[1] {
                "code_128" => Format::Code128,
                "code_39" => Format::Code39,
                "ean_13" => Format::Ean13,
                "upc_a" => Format::UpcA,
                other => panic!("format {other}"),
            };
            let text = (0..f[2].len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&f[2][i..i + 2], 16).unwrap())
                .collect();
            let modules = f[3].bytes().map(|b| b == b'1').collect();
            Reference {
                encoder: f[0].to_string(),
                format,
                text,
                modules,
            }
        })
        .collect()
}

/// What a read of this reference should answer: its text, unless a serial field cannot hold it.
pub fn expected(r: &Reference) -> Option<String> {
    let plain = !r.text.is_empty()
        && r.text.len() <= fathom_barcode::MAX_TEXT
        && r.text.iter().all(|b| (0x20..0x7f).contains(b));
    plain.then(|| String::from_utf8(r.text.clone()).unwrap())
}

/// xorshift64*, seeded: the same frames every run.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Pixels a module.
    pub px: f32,
    /// Light modules either side of the symbol.
    pub quiet: f32,
    /// Tilt in degrees.
    pub tilt: f32,
    /// Box-blur radius in pixels, applied twice.
    pub blur: usize,
    /// Uniform noise, ± this many levels.
    pub noise: u8,
    /// How much darker the right-hand edge is than the left (0 = even light).
    pub shade: f32,
    /// Bars printed this many pixels wider on each side (negative: thinner).
    pub spread: f32,
    pub dark: u8,
    pub light: u8,
    /// Drawn top to bottom instead of left to right.
    pub upright: bool,
    /// Turned half round.
    pub upside_down: bool,
    /// Rows of the frame (or columns, upright) the symbol covers, as a fraction from the middle.
    pub cover: f32,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            px: 2.0,
            quiet: 10.0,
            tilt: 0.0,
            blur: 0,
            noise: 0,
            shade: 0.0,
            spread: 0.0,
            dark: 30,
            light: 220,
            upright: false,
            upside_down: false,
            cover: 1.0,
        }
    }
}

/// A grey frame of the symbol: (width, height, pixels).
pub fn draw(modules: &[bool], look: Look, rng: &mut Rng) -> (u32, u32, Vec<u8>) {
    let along = ((modules.len() as f32 + 2.0 * look.quiet) * look.px).ceil() as usize + 8;
    let across = 120usize;
    let (w, h) = if look.upright {
        (across, along)
    } else {
        (along, across)
    };
    let start = look.quiet * look.px + 4.0;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let (sin, cos) = look.tilt.to_radians().sin_cos();
    let is_dark = |u: f32| -> bool {
        let m = ((u - start) / look.px).floor();
        m >= 0.0 && (m as usize) < modules.len() && modules[m as usize]
    };
    let mut img = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            // Position along and across the symbol, before the tilt.
            let (mut a, mut b) = if look.upright {
                (y as f32 + 0.5 - cy, x as f32 + 0.5 - cx)
            } else {
                (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy)
            };
            if look.upside_down {
                a = -a;
                b = -b;
            }
            let (u0, v) = (a * cos + b * sin, -a * sin + b * cos);
            let half_len = if look.upright { h } else { w } as f32 / 2.0;
            let inside = v.abs() <= look.cover * across as f32 / 2.0;
            // Four samples a pixel along the symbol.
            let mut darkness = 0.0;
            for s in 0..4 {
                let u = u0 + half_len + (s as f32 - 1.5) / 4.0;
                let d = inside
                    && (is_dark(u) || is_dark(u - look.spread) || is_dark(u + look.spread))
                    && !(look.spread < 0.0
                        && (!is_dark(u + look.spread) || !is_dark(u - look.spread)));
                darkness += if d { 0.25 } else { 0.0 };
            }
            let pos = if look.upright {
                y as f32 / h as f32
            } else {
                x as f32 / w as f32
            };
            let light = f32::from(look.light) * (1.0 - look.shade * pos);
            let dark = f32::from(look.dark).min(light);
            img[y * w + x] = light + (dark - light) * darkness;
        }
    }
    for _ in 0..2 {
        img = box_blur(&img, w, h, look.blur);
    }
    let px = img
        .iter()
        .map(|&v| {
            let n = if look.noise > 0 {
                rng.below(2 * u64::from(look.noise) + 1) as f32 - f32::from(look.noise)
            } else {
                0.0
            };
            (v + n).round().clamp(0.0, 255.0) as u8
        })
        .collect();
    (w as u32, h as u32, px)
}

fn box_blur(img: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 {
        return img.to_vec();
    }
    let mut tmp = vec![0f32; w * h];
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            tmp[y * w + x] = (a..=b).map(|i| img[y * w + i]).sum::<f32>() / (b - a + 1) as f32;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
            out[y * w + x] = (a..=b).map(|j| tmp[j * w + x]).sum::<f32>() / (b - a + 1) as f32;
        }
    }
    out
}
