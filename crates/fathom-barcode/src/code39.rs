//! Code 39: each character is nine runs (five bars, four spaces), three of them wide, and
//! characters are parted by a narrow space. A symbol starts and ends with `*`. There is no check
//! character unless the label's maker added one, so this asks for more than the others do: three
//! clearly wide runs in every character, every character the same width as the start, and a quiet
//! zone both ends. The table is the standard one, checked against two independent encoders
//! (python-barcode 0.16.1 and zxing-cpp 3.2.2, from PyPI, 12 Dec 2026) by `tests/reference.rs`.

use crate::{Budget, Format, Read, MAX_TEXT};

/// Each character's nine runs, first run in the high bit, 1 for wide.
const TABLE: [(u8, u16); 44] = [
    (b'0', 0b000110100),
    (b'1', 0b100100001),
    (b'2', 0b001100001),
    (b'3', 0b101100000),
    (b'4', 0b000110001),
    (b'5', 0b100110000),
    (b'6', 0b001110000),
    (b'7', 0b000100101),
    (b'8', 0b100100100),
    (b'9', 0b001100100),
    (b'A', 0b100001001),
    (b'B', 0b001001001),
    (b'C', 0b101001000),
    (b'D', 0b000011001),
    (b'E', 0b100011000),
    (b'F', 0b001011000),
    (b'G', 0b000001101),
    (b'H', 0b100001100),
    (b'I', 0b001001100),
    (b'J', 0b000011100),
    (b'K', 0b100000011),
    (b'L', 0b001000011),
    (b'M', 0b101000010),
    (b'N', 0b000010011),
    (b'O', 0b100010010),
    (b'P', 0b001010010),
    (b'Q', 0b000000111),
    (b'R', 0b100000110),
    (b'S', 0b001000110),
    (b'T', 0b000010110),
    (b'U', 0b110000001),
    (b'V', 0b011000001),
    (b'W', 0b111000000),
    (b'X', 0b010010001),
    (b'Y', 0b110010000),
    (b'Z', 0b011010000),
    (b'-', 0b010000101),
    (b'.', 0b110000100),
    (b' ', 0b011000100),
    (b'*', 0b010010100),
    (b'$', 0b010101000),
    (b'/', 0b010100010),
    (b'+', 0b010001010),
    (b'%', 0b000101010),
];

/// Characters in the longest symbol read: the text plus start and stop.
const MAX_CHARS: usize = MAX_TEXT + 2;

/// The character nine runs spell, if three of them are clearly wider than the other six.
fn character(runs: &[f32], budget: &mut Budget) -> Option<u8> {
    if runs.len() != 9 || !budget.take(1) {
        return None;
    }
    // Bars and spaces are judged apart: print gain makes every bar wider (or thinner) and every
    // space the opposite, which would blur one shared cut. Of five bars two are wide (none in
    // $ / + %), and of four spaces one is wide (three in those four).
    let mut mask = 0u16;
    let mut wide = 0;
    let mut cuts = [0f32; 2];
    for (colour, cut) in cuts.iter_mut().enumerate() {
        let mut lo = f32::MAX;
        let mut hi = 0f32;
        for w in runs.iter().skip(colour).step_by(2) {
            lo = lo.min(*w);
            hi = hi.max(*w);
        }
        // All one width: all narrow (a run of every-narrow bars is how $ / + % are made).
        *cut = if hi < 1.3 * lo {
            f32::MAX
        } else {
            (lo + hi) / 2.0
        };
        if lo <= 0.0 || hi > 5.0 * lo {
            return None;
        }
    }
    for (k, &w) in runs.iter().enumerate() {
        let is_wide = w > cuts[k % 2];
        wide += usize::from(is_wide);
        mask = (mask << 1) | u16::from(is_wide);
    }
    if wide != 3 {
        return None;
    }
    // Every wide run clearly wider than every narrow one of its colour.
    for (colour, &cut) in cuts.iter().enumerate() {
        let narrow = runs.iter().skip(colour).step_by(2).filter(|&&w| w <= cut);
        let broad = runs.iter().skip(colour).step_by(2).filter(|&&w| w > cut);
        let widest_narrow = narrow.fold(0f32, |a, &w| a.max(w));
        let narrowest_wide = broad.fold(f32::MAX, |a, &w| a.min(w));
        if narrowest_wide < f32::MAX && narrowest_wide < 1.3 * widest_narrow {
            return None;
        }
    }
    TABLE.iter().find(|(_, p)| *p == mask).map(|(c, _)| *c)
}

/// Decode a symbol whose start character's first bar is `widths[i]`.
pub(crate) fn decode_at(widths: &[f32], i: usize, budget: &mut Budget) -> Option<Read> {
    if i + 10 > widths.len() {
        return None;
    }
    let size: f32 = widths[i..i + 9].iter().sum();
    // Half a character's width of light before the start: about 6 narrow modules.
    if widths[i - 1] < size / 2.0 || character(&widths[i..i + 9], budget)? != b'*' {
        return None;
    }
    let mut text = Vec::new();
    let mut at = i + 9;
    for _ in 1..MAX_CHARS {
        // `at` is the light gap after a character.
        let gap = *widths.get(at)?;
        let next = at + 1;
        if next + 9 > widths.len() {
            return None;
        }
        if gap > size / 3.0 {
            return None;
        }
        let runs = &widths[next..next + 9];
        let width: f32 = runs.iter().sum();
        if width < 0.8 * size || width > 1.25 * size {
            return None;
        }
        let c = character(runs, budget)?;
        if c == b'*' {
            let after = *widths.get(next + 9)?;
            if after < size / 2.0 || text.is_empty() {
                return None;
            }
            return Some(Read {
                format: Format::Code39,
                text: String::from_utf8(text).ok()?,
            });
        }
        text.push(c);
        at = next + 9;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_has_three_wide_runs_and_is_its_own() {
        for (c, p) in TABLE {
            assert_eq!(p.count_ones(), 3, "{}", c as char);
            assert!(p < 1 << 9);
        }
        let mut masks: Vec<u16> = TABLE.iter().map(|t| t.1).collect();
        masks.sort_unstable();
        masks.dedup();
        assert_eq!(masks.len(), TABLE.len());
    }
}
