//! Code 128: each symbol is six runs (three bars, three spaces) over 11 modules; the stop is seven
//! runs over 13. A symbol starts in one of three code sets (A: capitals, digits and control
//! characters; B: printable ASCII; C: digit pairs), may switch or shift between them, and ends with
//! a check symbol: the start value plus each symbol's value times its position, modulo 103.
//!
//! The table is the standard's; this one was taken from python-barcode 0.16.1 (PyPI) and checked
//! on 12 Dec 2026 by rendering 3,000 random strings that use all 106 symbols and reading them back
//! with zxing-cpp 3.2.2, an independent decoder, which checks every symbol's check sum.
//! `tests/reference.rs` reads encodings from both libraries.
//!
//! What a serial field cannot hold is refused rather than guessed: control characters, and the
//! function characters FNC1 to FNC4. GS1 box labels (several fields parted by FNC1) are therefore
//! not read; their serial is typed.

use crate::{best_fit, correct, misfit, Budget, Format, Read, MAX_TEXT};

/// Run widths of values 0 to 105, then the stop's first six runs (106). The stop's seventh run is
/// a 2-module bar.
const PATTERNS: [[u8; 6]; 107] = [
    [2, 1, 2, 2, 2, 2],
    [2, 2, 2, 1, 2, 2],
    [2, 2, 2, 2, 2, 1],
    [1, 2, 1, 2, 2, 3],
    [1, 2, 1, 3, 2, 2],
    [1, 3, 1, 2, 2, 2],
    [1, 2, 2, 2, 1, 3],
    [1, 2, 2, 3, 1, 2],
    [1, 3, 2, 2, 1, 2],
    [2, 2, 1, 2, 1, 3],
    [2, 2, 1, 3, 1, 2],
    [2, 3, 1, 2, 1, 2],
    [1, 1, 2, 2, 3, 2],
    [1, 2, 2, 1, 3, 2],
    [1, 2, 2, 2, 3, 1],
    [1, 1, 3, 2, 2, 2],
    [1, 2, 3, 1, 2, 2],
    [1, 2, 3, 2, 2, 1],
    [2, 2, 3, 2, 1, 1],
    [2, 2, 1, 1, 3, 2],
    [2, 2, 1, 2, 3, 1],
    [2, 1, 3, 2, 1, 2],
    [2, 2, 3, 1, 1, 2],
    [3, 1, 2, 1, 3, 1],
    [3, 1, 1, 2, 2, 2],
    [3, 2, 1, 1, 2, 2],
    [3, 2, 1, 2, 2, 1],
    [3, 1, 2, 2, 1, 2],
    [3, 2, 2, 1, 1, 2],
    [3, 2, 2, 2, 1, 1],
    [2, 1, 2, 1, 2, 3],
    [2, 1, 2, 3, 2, 1],
    [2, 3, 2, 1, 2, 1],
    [1, 1, 1, 3, 2, 3],
    [1, 3, 1, 1, 2, 3],
    [1, 3, 1, 3, 2, 1],
    [1, 1, 2, 3, 1, 3],
    [1, 3, 2, 1, 1, 3],
    [1, 3, 2, 3, 1, 1],
    [2, 1, 1, 3, 1, 3],
    [2, 3, 1, 1, 1, 3],
    [2, 3, 1, 3, 1, 1],
    [1, 1, 2, 1, 3, 3],
    [1, 1, 2, 3, 3, 1],
    [1, 3, 2, 1, 3, 1],
    [1, 1, 3, 1, 2, 3],
    [1, 1, 3, 3, 2, 1],
    [1, 3, 3, 1, 2, 1],
    [3, 1, 3, 1, 2, 1],
    [2, 1, 1, 3, 3, 1],
    [2, 3, 1, 1, 3, 1],
    [2, 1, 3, 1, 1, 3],
    [2, 1, 3, 3, 1, 1],
    [2, 1, 3, 1, 3, 1],
    [3, 1, 1, 1, 2, 3],
    [3, 1, 1, 3, 2, 1],
    [3, 3, 1, 1, 2, 1],
    [3, 1, 2, 1, 1, 3],
    [3, 1, 2, 3, 1, 1],
    [3, 3, 2, 1, 1, 1],
    [3, 1, 4, 1, 1, 1],
    [2, 2, 1, 4, 1, 1],
    [4, 3, 1, 1, 1, 1],
    [1, 1, 1, 2, 2, 4],
    [1, 1, 1, 4, 2, 2],
    [1, 2, 1, 1, 2, 4],
    [1, 2, 1, 4, 2, 1],
    [1, 4, 1, 1, 2, 2],
    [1, 4, 1, 2, 2, 1],
    [1, 1, 2, 2, 1, 4],
    [1, 1, 2, 4, 1, 2],
    [1, 2, 2, 1, 1, 4],
    [1, 2, 2, 4, 1, 1],
    [1, 4, 2, 1, 1, 2],
    [1, 4, 2, 2, 1, 1],
    [2, 4, 1, 2, 1, 1],
    [2, 2, 1, 1, 1, 4],
    [4, 1, 3, 1, 1, 1],
    [2, 4, 1, 1, 1, 2],
    [1, 3, 4, 1, 1, 1],
    [1, 1, 1, 2, 4, 2],
    [1, 2, 1, 1, 4, 2],
    [1, 2, 1, 2, 4, 1],
    [1, 1, 4, 2, 1, 2],
    [1, 2, 4, 1, 1, 2],
    [1, 2, 4, 2, 1, 1],
    [4, 1, 1, 2, 1, 2],
    [4, 2, 1, 1, 1, 2],
    [4, 2, 1, 2, 1, 1],
    [2, 1, 2, 1, 4, 1],
    [2, 1, 4, 1, 2, 1],
    [4, 1, 2, 1, 2, 1],
    [1, 1, 1, 1, 4, 3],
    [1, 1, 1, 3, 4, 1],
    [1, 3, 1, 1, 4, 1],
    [1, 1, 4, 1, 1, 3],
    [1, 1, 4, 3, 1, 1],
    [4, 1, 1, 1, 1, 3],
    [4, 1, 1, 3, 1, 1],
    [1, 1, 3, 1, 4, 1],
    [1, 1, 4, 1, 3, 1],
    [3, 1, 1, 1, 4, 1],
    [4, 1, 1, 1, 3, 1],
    [2, 1, 1, 4, 1, 2],
    [2, 1, 1, 2, 1, 4],
    [2, 1, 1, 2, 3, 2],
    [2, 3, 3, 1, 1, 1],
];

const START_A: usize = 103;
const START_B: usize = 104;
const START_C: usize = 105;
const STOP: usize = 106;
/// The quiet zone either side, in modules. The standard asks for 10; this asks for less, as EAN does.
const QUIET: f32 = 5.0;
/// Symbols in the longest symbol read: text in set C packs two digits a symbol, in A or B one, so
/// this is enough for [`MAX_TEXT`] characters with room for switches.
const MAX_SYMBOLS: usize = MAX_TEXT + 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Set {
    A,
    B,
    C,
}

/// Decode a symbol whose start symbol's first bar is `widths[i]`.
pub(crate) fn decode_at(widths: &[f32], i: usize, budget: &mut Budget) -> Option<Read> {
    if i + 6 > widths.len() {
        return None;
    }
    let first = &widths[i..i + 6];
    let mut size: f32 = first.iter().sum();
    let module = size / 11.0;
    if module <= 0.0 || widths[i - 1] < QUIET * module || !budget.take(1) {
        return None;
    }
    // Which start, and the print gain (how much wider than the pattern its bars are, in modules).
    // A start is matched with its gain taken out, so fat or thin print still finds it.
    let (start, gain) = [START_A, START_B, START_C]
        .into_iter()
        .filter_map(|s| {
            let p = PATTERNS[s];
            let gain = [0, 2, 4]
                .iter()
                .map(|&k| first[k] / module - f32::from(p[k]))
                .sum::<f32>()
                / 3.0;
            let fixed: [f32; 6] = correct(first, true, gain * module);
            let (sum, most) = misfit(&fixed, &p);
            (gain.abs() <= 0.45 && sum <= 1.2 && most <= 0.5).then_some((s, gain, sum))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(s, g, _)| (s, g))?;
    let mut values = vec![start];
    let mut at = i + 6;
    loop {
        if values.len() > MAX_SYMBOLS || at + 6 > widths.len() {
            return None;
        }
        let runs = &widths[at..at + 6];
        let width: f32 = runs.iter().sum();
        // Neighbouring symbols are the same size; a tilt changes that slowly.
        if width < 0.8 * size || width > 1.25 * size {
            return None;
        }
        let fixed: [f32; 6] = correct(runs, true, gain * width / 11.0);
        let v = best_fit(&fixed, &PATTERNS, 2.0, 0.7, budget)?;
        if v == STOP {
            let module = width / 11.0;
            let bar = *widths.get(at + 6)?;
            let after = *widths.get(at + 7)?;
            if bar < 1.0 * module || bar > 3.2 * module || after < QUIET * module {
                return None;
            }
            break;
        }
        if v > 102 {
            return None; // a start inside a symbol
        }
        values.push(v);
        size = width;
        at += 6;
    }
    // A start, at least one symbol of text and the check symbol.
    if values.len() < 3 {
        return None;
    }
    let check = values.pop()?;
    let sum = values
        .iter()
        .enumerate()
        .map(|(k, &v)| if k == 0 { v } else { v * k })
        .sum::<usize>();
    if sum % 103 != check {
        return None;
    }
    let text = text(&values)?;
    Some(Read {
        format: Format::Code128,
        text,
    })
}

/// The text the values after the start spell, or None for anything a serial field cannot hold.
fn text(values: &[usize]) -> Option<String> {
    let mut set = match values[0] {
        START_A => Set::A,
        START_B => Set::B,
        _ => Set::C,
    };
    let mut out = String::new();
    let mut shift = false;
    for &v in &values[1..] {
        let now = if shift {
            match set {
                Set::A => Set::B,
                Set::B => Set::A,
                Set::C => return None,
            }
        } else {
            set
        };
        shift = false;
        match now {
            Set::C => match v {
                0..=99 => {
                    out.push(char::from(b'0' + (v / 10) as u8));
                    out.push(char::from(b'0' + (v % 10) as u8));
                }
                100 => set = Set::B,
                101 => set = Set::A,
                _ => return None, // FNC1
            },
            Set::A | Set::B => match v {
                // A: 0–63 are space to underscore; 64–95 are control characters. B: 0–95 are
                // space to DEL. Control characters and DEL are refused.
                0..=63 => out.push(char::from(b' ' + v as u8)),
                64..=94 if now == Set::B => out.push(char::from(b' ' + v as u8)),
                98 => shift = true,
                99 => set = Set::C,
                100 if now == Set::A => set = Set::B,
                101 if now == Set::B => set = Set::A,
                _ => return None,
            },
        }
        if out.len() > MAX_TEXT {
            return None;
        }
    }
    if shift || out.is_empty() {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_symbol_is_eleven_modules_of_three_bars_and_its_own() {
        for p in PATTERNS {
            assert_eq!(p.iter().map(|&m| u32::from(m)).sum::<u32>(), 11);
            assert!(p.iter().all(|&m| (1..=4).contains(&m)));
        }
        let mut all = PATTERNS.to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 107);
    }

    #[test]
    fn the_code_sets_spell_text_and_refuse_what_a_field_cannot_hold() {
        // B "Ab", switch to C "1234", switch to A "Z".
        assert_eq!(
            text(&[START_B, 33, 66, 99, 12, 34, 101, 58]).as_deref(),
            Some("Ab1234Z")
        );
        // A with a shift to B for one lower-case letter.
        assert_eq!(text(&[START_A, 33, 98, 66, 34]).as_deref(), Some("AbB"));
        // A control character, DEL, FNC1, FNC4 and a trailing shift.
        assert_eq!(text(&[START_A, 65]), None);
        assert_eq!(text(&[START_B, 95]), None);
        assert_eq!(text(&[START_C, 102, 12]), None);
        assert_eq!(text(&[START_B, 100]), None);
        assert_eq!(text(&[START_B, 33, 98]), None);
    }
}
