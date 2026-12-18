//! EAN-13, and UPC-A as the EAN-13 that starts with 0.
//!
//! A symbol is 95 modules: a 1-1-1 guard, six digits of 7 modules (4 runs each), a 1-1-1-1-1
//! middle guard, six more digits and a 1-1-1 guard. Each left-hand digit is written in one of two
//! sets (L, or G, which is R reversed), and which set each of the six used spells the 13th digit
//! at the front. The last digit is a check digit. Tables as GS1 publishes them; this file's were
//! checked against two independent encoders (python-barcode 0.16.1 and zxing-cpp 3.2.2, from PyPI,
//! 12 Dec 2026) by `tests/reference.rs`.

use crate::{best_fit, correct, Budget, Format, Read};

/// Run widths of each digit in set L (space first) and set R (bar first): the two sets have the
/// same widths with the colours swapped. Set G is set R reversed.
const DIGITS: [[u8; 4]; 10] = [
    [3, 2, 1, 1],
    [2, 2, 2, 1],
    [2, 1, 2, 2],
    [1, 4, 1, 1],
    [1, 1, 3, 2],
    [1, 2, 3, 1],
    [1, 1, 1, 4],
    [1, 3, 1, 2],
    [1, 2, 1, 3],
    [3, 1, 1, 2],
];

/// Which of the six left-hand digits are in set G, first digit leftmost in the high bit, for each
/// value of the 13th digit.
const FIRST: [u8; 10] = [
    0b000000, 0b001011, 0b001101, 0b001110, 0b010011, 0b011001, 0b011100, 0b010101, 0b010110,
    0b011010,
];

/// Runs in a whole symbol: 3 + 6×4 + 5 + 6×4 + 3.
const RUNS: usize = 59;
/// The quiet zone either side, in modules. The standard asks for 11 on the left and 7 on the
/// right; a label photographed close fills less, so this asks for less.
const QUIET: f32 = 5.0;

/// The left-hand table: L digits 0–9 then G digits 0–9.
fn left_table() -> [[u8; 4]; 20] {
    let mut t = [[0u8; 4]; 20];
    for d in 0..10 {
        t[d] = DIGITS[d];
        let mut g = DIGITS[d];
        g.reverse();
        t[10 + d] = g;
    }
    t
}

/// Decode a symbol whose first guard bar is `widths[i]` (an odd index, after a light run).
pub(crate) fn decode_at(widths: &[f32], i: usize, budget: &mut Budget) -> Option<Read> {
    // The run after the end guard is the right quiet zone, so it must exist too.
    if i + RUNS >= widths.len() {
        return None;
    }
    let sym = &widths[i..i + RUNS];
    let module = sym.iter().sum::<f32>() / 95.0;
    if module <= 0.0 || widths[i - 1] < QUIET * module || widths[i + RUNS] < QUIET * module {
        return None;
    }
    // The guards are single modules, measured edge to similar edge (bar and space together are two
    // modules), which a blur that all but closes one narrow space does not upset.
    for (from, to) in [(0, 3), (27, 32), (56, 59)] {
        if (from..to - 1).any(|g| {
            let pair = (sym[g] + sym[g + 1]) / module;
            !(1.3..=2.7).contains(&pair)
        }) {
            return None;
        }
    }
    // Print gain from the left guard (bar, space, bar, each one module), in pixels.
    let gain = ((sym[0] + sym[2]) / 2.0 - sym[1]) / 2.0;
    let left = left_table();
    let mut digits = [0u8; 13];
    let mut parity = 0u8;
    for d in 0..6 {
        let at = 3 + 4 * d;
        let fixed: [f32; 4] = correct(&sym[at..at + 4], false, gain);
        let k = digit(&fixed, &left, module, budget)?;
        digits[1 + d] = (k % 10) as u8;
        parity = (parity << 1) | u8::from(k >= 10);
    }
    for d in 0..6 {
        let at = 32 + 4 * d;
        let fixed: [f32; 4] = correct(&sym[at..at + 4], true, gain);
        let k = digit(&fixed, &DIGITS, module, budget)?;
        digits[7 + d] = k as u8;
    }
    digits[0] = FIRST.iter().position(|&p| p == parity)? as u8;
    if !check_digit_holds(&digits) {
        return None;
    }
    let text: String = digits.iter().map(|&d| char::from(b'0' + d)).collect();
    Some(if digits[0] == 0 {
        Read {
            format: Format::UpcA,
            text: text[1..].to_string(),
        }
    } else {
        Read {
            format: Format::Ean13,
            text,
        }
    })
}

fn digit<const T: usize>(
    runs: &[f32],
    table: &[[u8; 4]; T],
    module: f32,
    budget: &mut Budget,
) -> Option<usize> {
    let total: f32 = runs.iter().sum();
    // A digit is 7 modules; a perspective tilt shifts that a little across the symbol, not this much.
    if total < 5.0 * module || total > 9.0 * module {
        return None;
    }
    best_fit(runs, table, 1.5, 0.7, budget)
}

/// GS1's check: weights 1 and 3 alternating from the left over the first twelve digits.
fn check_digit_holds(d: &[u8; 13]) -> bool {
    let sum: u32 = d[..12]
        .iter()
        .enumerate()
        .map(|(k, &v)| u32::from(v) * if k % 2 == 0 { 1 } else { 3 })
        .sum();
    (10 - sum % 10) % 10 == u32::from(d[12])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_digit_is_gs1s() {
        // 4006381333931: both reference encoders in tests/fixtures/reference.txt append this check digit.
        let d = [4, 0, 0, 6, 3, 8, 1, 3, 3, 3, 9, 3, 1];
        assert!(check_digit_holds(&d));
        let mut bad = d;
        bad[12] = 2;
        assert!(!check_digit_holds(&bad));
    }

    #[test]
    fn every_digit_pattern_is_seven_modules() {
        for p in DIGITS {
            assert_eq!(p.iter().map(|&m| u32::from(m)).sum::<u32>(), 7);
        }
        assert_eq!(FIRST.iter().filter(|&&p| p.count_ones() == 3).count(), 9);
    }
}
