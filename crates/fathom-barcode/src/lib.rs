//! A striped-barcode reader for camera frames (VER-R, #400; ADR-0094 decision 9).
//!
//! Safari on iPhone keeps the browser's own barcode reader turned off (caniuse
//! `mdn-api_barcodedetector`, copy dated 10 Dec 2026, read 11 Dec 2026), so serials on boxes, optics and
//! power supplies had to be typed there. This crate reads the four striped symbologies serial labels
//! carry: Code 128, Code 39, EAN-13 and UPC-A. It has no dependencies; the research chose code written
//! here over a crate (`docs/plans/VERIFY.md`, VER-R). QR and Data Matrix are not read: Fathom's own
//! labels open from the phone's Camera app.
//!
//! **A camera frame is untrusted input.** Every size is checked before anything is read
//! ([`MAX_SIDE`], [`MAX_PIXELS`], an exact buffer length), every loop is bounded by the frame, and the
//! whole read spends at most [`BUDGET`] units of work, so no frame can make a read take long.
//! `tests/fuzz.rs` throws random and mutated frames at it.
//!
//! How a read works: sixteen lines across the frame and sixteen down it are sampled (each the
//! average of three neighbouring rows or columns) and cut into dark and light runs two ways, against
//! a local threshold and at the steepest slopes, with edges placed between pixels. Each cut is
//! tried forwards and backwards against the three decoders, which compare runs edge to similar
//! edge (a bar and its space together), the measure blur and print gain disturb least. Every
//! symbology here carries a check (Code 128 and EAN/UPC a check character; Code 39 a fixed start
//! and stop and a strict wide-to-narrow rule), and a read is only answered once **two lines
//! agree** on the same text, lines that share no pixels, which keeps a smudge from becoming a
//! serial.

#![forbid(unsafe_code)]

mod code128;
mod code39;
mod ean;
mod line;

/// The longest side of a frame, in pixels.
pub const MAX_SIDE: u32 = 2048;
/// The most pixels in a frame (the page sends about 460,000: a 1280-wide band of the camera).
pub const MAX_PIXELS: usize = 2_000_000;
/// The longest text a read answers with. Serials are far shorter.
pub const MAX_TEXT: usize = 64;
/// Lines sampled in each direction.
pub const LINES: u32 = 16;
/// Units of work one frame may spend. A unit is about a microsecond of comparing widths against a
/// table on one core of a CI machine (`tests/fuzz.rs` prints the figure): a Code 128 symbol checked
/// against all 107 patterns costs 11, a start or an EAN digit 1 or 2. A label reads well within
/// it; noise spends a few thousand; the costliest frame `tests/fuzz.rs` can build would spend
/// about 30,000 and is stopped here. 12,000 is about 12 ms native, which leaves room for the
/// WebAssembly build on a phone's slower core to stay near a tenth of a second.
pub const BUDGET: u32 = 12_000;

/// What was read. The names are the Barcode Detection API's own, so the page treats a read from
/// here the same as one from a browser that has a reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Code128,
    Code39,
    Ean13,
    UpcA,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Code128 => "code_128",
            Format::Code39 => "code_39",
            Format::Ean13 => "ean_13",
            Format::UpcA => "upc_a",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    pub format: Format,
    /// Printable ASCII only, 1 to [`MAX_TEXT`] characters.
    pub text: String,
}

/// The pixels of a frame, row by row from the top left.
#[derive(Clone, Copy, Debug)]
pub enum Pixels<'a> {
    /// One byte of brightness a pixel.
    Luma(&'a [u8]),
    /// Four bytes a pixel, red, green, blue and alpha, as a canvas's `getImageData` gives them.
    Rgba(&'a [u8]),
}

/// Why a frame was refused before it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A side is 0 or over [`MAX_SIDE`], or there are more than [`MAX_PIXELS`] pixels.
    Size,
    /// The buffer is not exactly width × height pixels long.
    Length,
}

/// The work a read spent and the lines it tried; for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub work: u32,
    pub lines: u32,
}

/// Read one frame. `Ok(None)` means nothing was read; that is the usual answer while the camera
/// looks for a label.
pub fn read(width: u32, height: u32, pixels: Pixels<'_>) -> Result<Option<Read>, Refused> {
    read_with_stats(width, height, pixels).map(|(read, _)| read)
}

/// [`read`], with what it spent.
pub fn read_with_stats(
    width: u32,
    height: u32,
    pixels: Pixels<'_>,
) -> Result<(Option<Read>, Stats), Refused> {
    let frame = Frame::new(width, height, pixels)?;
    let mut budget = Budget::new(BUDGET);
    let mut votes: Vec<(Read, Line)> = Vec::new();
    let mut lines = 0u32;
    let mut sample = Vec::new();
    // Across first: a label is usually held level.
    for down in [false, true] {
        let (along, across) = if down {
            (frame.height, frame.width)
        } else {
            (frame.width, frame.height)
        };
        let mut last = None;
        for k in 1..=LINES {
            let at = (u64::from(k) * u64::from(across) / u64::from(LINES + 1)) as u32;
            // A frame under 17 rows puts several lines on one row; read each row once.
            if last == Some(at) {
                continue;
            }
            last = Some(at);
            frame.sample(down, at, along, &mut sample);
            lines += 1;
            // Two ways of cutting the line (a threshold, and the steepest slopes), each read both
            // ways; the first read counts as this line's one vote.
            let cuts = [line::runs(&sample), line::edge_runs(&sample)];
            let mut found = None;
            'line: for runs in cuts.iter().flatten() {
                for forwards in [true, false] {
                    let widths = if forwards {
                        runs.clone()
                    } else {
                        line::reversed(runs)
                    };
                    found = decode_line(&widths, &mut budget);
                    if found.is_some() || budget.exhausted() {
                        break 'line;
                    }
                }
            }
            if let Some(read) = found {
                if let Some(agreed) = vote(&mut votes, read, Line { down, at }) {
                    return Ok((
                        Some(agreed),
                        Stats {
                            work: budget.spent(),
                            lines,
                        },
                    ));
                }
            }
            if budget.exhausted() {
                return Ok((
                    None,
                    Stats {
                        work: budget.spent(),
                        lines,
                    },
                ));
            }
        }
    }
    Ok((
        None,
        Stats {
            work: budget.spent(),
            lines,
        },
    ))
}

/// Where a line was sampled: row `at`, or column `at` when `down`.
#[derive(Clone, Copy)]
struct Line {
    down: bool,
    at: u32,
}

impl Line {
    /// Whether the two lines share no pixels. Each line averages three neighbouring rows (or
    /// columns), so lines fewer than three apart see some of the same pixels.
    fn apart(self, other: Line) -> bool {
        self.down != other.down || self.at.abs_diff(other.at) >= 3
    }
}

/// Add a vote; the read once a second line, sharing no pixels with the first, agrees. A smudge
/// that spells a serial on one row cannot vote twice through a neighbouring row.
fn vote(votes: &mut Vec<(Read, Line)>, read: Read, line: Line) -> Option<Read> {
    if let Some((first, at)) = votes.iter().find(|(r, _)| *r == read) {
        return line.apart(*at).then(|| first.clone());
    }
    // At most one vote a line, so this list holds at most 2 × LINES reads.
    votes.push((read, line));
    None
}

/// Try every decoder at every dark run that follows a light one.
fn decode_line(widths: &[f32], budget: &mut Budget) -> Option<Read> {
    // widths[0] is light; dark runs sit at odd indexes.
    let mut i = 1;
    while i < widths.len() {
        if budget.exhausted() {
            return None;
        }
        let found = ean::decode_at(widths, i, budget)
            .or_else(|| code128::decode_at(widths, i, budget))
            .or_else(|| code39::decode_at(widths, i, budget));
        if let Some(read) = found {
            if is_plain(&read.text) {
                return Some(read);
            }
        }
        i += 2;
    }
    None
}

/// Printable ASCII, 1 to [`MAX_TEXT`] long: what may go into a serial field.
fn is_plain(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_TEXT && text.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// How well `widths` fit `pattern` (module counts) once scaled to the pattern's total: the summed
/// and the largest difference, in modules.
pub(crate) fn misfit(widths: &[f32], pattern: &[u8]) -> (f32, f32) {
    let total: f32 = widths.iter().sum();
    let modules: u32 = pattern.iter().map(|&m| u32::from(m)).sum();
    if total <= 0.0 {
        return (f32::MAX, f32::MAX);
    }
    let scale = modules as f32 / total;
    let mut sum = 0.0f32;
    let mut most = 0.0f32;
    for (w, &m) in widths.iter().zip(pattern) {
        let d = (w * scale - f32::from(m)).abs();
        sum += d;
        most = most.max(d);
    }
    (sum, most)
}

/// `widths` with print gain taken out: bars `gain` pixels narrower and spaces that much wider.
/// `bar_first` says whether `widths[0]` is a bar. Ink spreads (or a blur and threshold thin bars)
/// the same way across one label, so a decoder measures the gain on a pattern it already knows
/// (a start symbol, a guard) and applies it to the rest.
pub(crate) fn correct<const N: usize>(widths: &[f32], bar_first: bool, gain: f32) -> [f32; N] {
    let mut out = [0f32; N];
    for (k, (o, &w)) in out.iter_mut().zip(widths).enumerate() {
        let bar = (k % 2 == 0) == bar_first;
        *o = (if bar { w - gain } else { w + gain }).max(0.0);
    }
    out
}

/// How well `widths` fit `pattern` measured edge to similar edge: each pair of neighbouring runs
/// (a bar and a space) against the pattern's pair. A blur or print gain moves every leading edge
/// the same way, so these sums hold where single widths do not. Summed and largest difference,
/// in modules.
pub(crate) fn pair_misfit(widths: &[f32], pattern: &[u8]) -> (f32, f32) {
    let total: f32 = widths.iter().sum();
    let modules: u32 = pattern.iter().map(|&m| u32::from(m)).sum();
    if total <= 0.0 {
        return (f32::MAX, f32::MAX);
    }
    let scale = modules as f32 / total;
    let mut sum = 0.0f32;
    let mut most = 0.0f32;
    for k in 1..widths.len().min(pattern.len()) {
        let d =
            ((widths[k - 1] + widths[k]) * scale - f32::from(pattern[k - 1] + pattern[k])).abs();
        sum += d;
        most = most.max(d);
    }
    (sum, most)
}

/// The pattern among `patterns` that `widths` fit best, if it fits within `sum_limit` and
/// `each_limit` modules edge to similar edge, and clearly better than the next best. The single
/// widths only break ties (EAN's 1 and 7, and 2 and 8, have the same pairs). Costs one unit for
/// every 64 widths it compares, plus one: 11 for a Code 128 symbol, 1 or 2 for an EAN digit.
pub(crate) fn best_fit<const N: usize>(
    widths: &[f32],
    patterns: &[[u8; N]],
    sum_limit: f32,
    each_limit: f32,
    budget: &mut Budget,
) -> Option<usize> {
    let cost = 1 + (patterns.len() * N / 64) as u32;
    if widths.len() != N || !budget.take(cost) {
        return None;
    }
    let mut best: Option<(usize, f32)> = None;
    let mut second = f32::MAX;
    for (k, p) in patterns.iter().enumerate() {
        let (pairs, most) = pair_misfit(widths, p);
        let score = pairs + 0.35 * misfit(widths, p).0;
        if pairs > sum_limit || most > each_limit {
            second = second.min(score);
            continue;
        }
        match best {
            Some((_, b)) if score >= b => second = second.min(score),
            _ => {
                if let Some((_, b)) = best {
                    second = second.min(b);
                }
                best = Some((k, score));
            }
        }
    }
    let (k, score) = best?;
    // A frame between two patterns is not a read of either.
    (second - score >= 0.15).then_some(k)
}

/// The work a read may still spend.
pub(crate) struct Budget {
    left: u32,
    total: u32,
}

impl Budget {
    fn new(total: u32) -> Self {
        Budget { left: total, total }
    }
    /// Spend `n`; false once nothing is left.
    pub(crate) fn take(&mut self, n: u32) -> bool {
        if self.left < n {
            self.left = 0;
            return false;
        }
        self.left -= n;
        true
    }
    pub(crate) fn exhausted(&self) -> bool {
        self.left == 0
    }
    fn spent(&self) -> u32 {
        self.total - self.left
    }
}

/// A checked frame.
struct Frame<'a> {
    width: u32,
    height: u32,
    pixels: Pixels<'a>,
}

impl<'a> Frame<'a> {
    fn new(width: u32, height: u32, pixels: Pixels<'a>) -> Result<Self, Refused> {
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(Refused::Size);
        }
        let count = width as usize * height as usize;
        if count > MAX_PIXELS {
            return Err(Refused::Size);
        }
        let len = match pixels {
            Pixels::Luma(p) => p.len(),
            Pixels::Rgba(p) => p.len(),
        };
        let want = match pixels {
            Pixels::Luma(_) => count,
            Pixels::Rgba(_) => count * 4,
        };
        if len != want {
            return Err(Refused::Length);
        }
        Ok(Frame {
            width,
            height,
            pixels,
        })
    }

    /// Brightness at (x, y), both inside the frame (callers clamp).
    fn luma(&self, x: u32, y: u32) -> u16 {
        let i = y as usize * self.width as usize + x as usize;
        match self.pixels {
            Pixels::Luma(p) => u16::from(p[i]),
            Pixels::Rgba(p) => {
                let px = &p[i * 4..i * 4 + 4];
                // ITU-R BT.601 weights in eighths of 256: 77, 150, 29.
                ((u32::from(px[0]) * 77 + u32::from(px[1]) * 150 + u32::from(px[2]) * 29) >> 8)
                    as u16
            }
        }
    }

    /// One line: row `at` (or column, when `down`), averaged with its two neighbours.
    fn sample(&self, down: bool, at: u32, along: u32, out: &mut Vec<u8>) {
        out.clear();
        let last = if down {
            self.width - 1
        } else {
            self.height - 1
        };
        let near = [at.saturating_sub(1), at.min(last), (at + 1).min(last)];
        for t in 0..along {
            let sum: u16 = near
                .iter()
                .map(|&n| {
                    if down {
                        self.luma(n, t)
                    } else {
                        self.luma(t, n)
                    }
                })
                .sum();
            out.push((sum / 3) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_outside_the_sizes_is_refused_before_it_is_read() {
        assert_eq!(read(0, 10, Pixels::Luma(&[])), Err(Refused::Size));
        assert_eq!(
            read(MAX_SIDE + 1, 1, Pixels::Luma(&[0; 2049])),
            Err(Refused::Size)
        );
        assert_eq!(read(2000, 1001, Pixels::Luma(&[])), Err(Refused::Size));
        assert_eq!(read(4, 4, Pixels::Luma(&[0; 15])), Err(Refused::Length));
        assert_eq!(read(4, 4, Pixels::Rgba(&[0; 16])), Err(Refused::Length));
        assert_eq!(read(4, 4, Pixels::Luma(&[255; 16])), Ok(None));
    }

    #[test]
    fn only_printable_text_of_a_sensible_length_counts() {
        assert!(is_plain("SN-0001 A"));
        assert!(!is_plain(""));
        assert!(!is_plain("a\u{1d}b"));
        assert!(!is_plain("a\u{7f}"));
        assert!(!is_plain(&"9".repeat(MAX_TEXT + 1)));
    }
}
