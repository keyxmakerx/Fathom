//! One sampled line cut into dark and light runs.
//!
//! The threshold is local: the midpoint of the darkest and brightest sample within a window either
//! side, so a label in uneven light (a shadow across half of it) still cuts cleanly. Where the
//! window holds too little contrast to be a bar at all, the line counts as light. Edges are placed
//! between pixels where the brightness crosses the threshold, which matters when a bar is only one
//! or two pixels wide.

use std::collections::VecDeque;

/// Less difference than this between the darkest and brightest sample nearby is not a bar.
const MIN_CONTRAST: i32 = 24;
/// Fewer samples than this cannot hold a barcode.
const MIN_SAMPLES: usize = 32;

/// Run widths in pixels, light first: `widths[0]` is light (0 wide when the line starts dark), and
/// from there they alternate.
pub(crate) fn runs(samples: &[u8]) -> Option<Vec<f32>> {
    let n = samples.len();
    if n < MIN_SAMPLES {
        return None;
    }
    let half = (n / 12).clamp(8, 96);
    let (lo, hi) = window_min_max(samples, half);

    // The threshold at each sample, or None where there is no contrast to cut.
    let mut dark = Vec::with_capacity(n);
    let mut level = Vec::with_capacity(n);
    for i in 0..n {
        let (l, h) = (i32::from(lo[i]), i32::from(hi[i]));
        if h - l < MIN_CONTRAST {
            dark.push(false);
            level.push(None);
        } else {
            let t = (l + h) * 8; // sixteenths, to keep the midpoint exact
            let v = i32::from(samples[i]) * 16;
            dark.push(v < t);
            level.push(Some(v - t));
        }
    }

    let mut widths = Vec::new();
    if dark[0] {
        widths.push(0.0);
    }
    let mut from = 0.0f32;
    for i in 1..n {
        if dark[i] == dark[i - 1] {
            continue;
        }
        let edge = match (level[i - 1], level[i]) {
            (Some(a), Some(b)) if a != b => {
                // a and b have opposite signs (or one is 0): where the straight line between crosses 0.
                let f = a as f32 / (a - b) as f32;
                (i - 1) as f32 + f.clamp(0.0, 1.0)
            }
            _ => i as f32 - 0.5,
        };
        widths.push((edge - from).max(0.0));
        from = edge;
    }
    widths.push(n as f32 - from);
    if widths.len() < 4 {
        return None;
    }
    Some(widths)
}

/// Run widths found from the slope instead: an edge is where the brightness changes fastest,
/// placed between pixels by fitting a parabola to the three slopes around the steepest. A blur
/// that leaves a narrow space only half as light as the quiet zone still has a steepest point
/// each side of it, where a threshold may miss it. Same shape of answer as [`runs`].
pub(crate) fn edge_runs(samples: &[u8]) -> Option<Vec<f32>> {
    let n = samples.len();
    if n < MIN_SAMPLES {
        return None;
    }
    let half = (n / 12).clamp(8, 96);
    let (lo, hi) = window_min_max(samples, half);
    // slope[i] sits between samples i and i + 1.
    let slope: Vec<i32> = samples
        .windows(2)
        .map(|w| i32::from(w[1]) - i32::from(w[0]))
        .collect();
    // (position, falling): falling is light to dark, where a bar starts.
    let mut edges: Vec<(f32, bool, i32)> = Vec::new();
    for i in 1..slope.len().saturating_sub(1) {
        let (a, b, c) = (slope[i - 1], slope[i], slope[i + 1]);
        let contrast = i32::from(hi[i]) - i32::from(lo[i]);
        if contrast < MIN_CONTRAST || b.abs() * 10 < contrast || b.abs() < 4 {
            continue;
        }
        // The steepest of three, ties going to the first.
        if !(b.abs() >= a.abs() && b.abs() > c.abs()) {
            continue;
        }
        let falling = b < 0;
        let curve = a - 2 * b + c;
        let offset = if curve != 0 && (a < 0) == falling && (c < 0) == falling {
            (0.5 * (a - c) as f32 / curve as f32).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let at = i as f32 + 0.5 + offset;
        match edges.last_mut() {
            // Two edges the same way running: keep the steeper.
            Some(last) if last.1 == falling => {
                if b.abs() > last.2 {
                    *last = (at, falling, b.abs());
                }
            }
            _ => edges.push((at, falling, b.abs())),
        }
    }
    if edges.len() < 3 {
        return None;
    }
    let mut widths = Vec::with_capacity(edges.len() + 2);
    // The first edge falling means the line starts light.
    if !edges[0].1 {
        widths.push(0.0);
    }
    let mut from = 0.0f32;
    for &(at, _, _) in &edges {
        widths.push((at - from).max(0.0));
        from = at;
    }
    widths.push(n as f32 - from);
    Some(widths)
}

/// The same runs read from the other end, still light first.
pub(crate) fn reversed(widths: &[f32]) -> Vec<f32> {
    let mut out: Vec<f32> = widths.iter().rev().copied().collect();
    // A light-first list ends light when it has an odd number of runs.
    if widths.len().is_multiple_of(2) {
        out.insert(0, 0.0);
    }
    out
}

/// The darkest and brightest sample within `half` either side of each sample, in one pass each
/// (a queue of candidates, so the cost is linear in the line).
fn window_min_max(s: &[u8], half: usize) -> (Vec<u8>, Vec<u8>) {
    let n = s.len();
    let mut lo = vec![0u8; n];
    let mut hi = vec![0u8; n];
    let mut qmin: VecDeque<usize> = VecDeque::new();
    let mut qmax: VecDeque<usize> = VecDeque::new();
    // The window for sample i is [i - half, i + half]; `j` is the next sample to enter.
    let mut j = 0usize;
    for i in 0..n {
        let end = (i + half).min(n - 1);
        while j <= end {
            while qmin.back().is_some_and(|&b| s[b] >= s[j]) {
                qmin.pop_back();
            }
            qmin.push_back(j);
            while qmax.back().is_some_and(|&b| s[b] <= s[j]) {
                qmax.pop_back();
            }
            qmax.push_back(j);
            j += 1;
        }
        let start = i.saturating_sub(half);
        while qmin.front().is_some_and(|&f| f < start) {
            qmin.pop_front();
        }
        while qmax.front().is_some_and(|&f| f < start) {
            qmax.pop_front();
        }
        // Both queues hold sample i at least, so neither is empty.
        lo[i] = qmin.front().map_or(s[i], |&f| s[f]);
        hi[i] = qmax.front().map_or(s[i], |&f| s[f]);
    }
    (lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(modules: &str, px: usize, margin: usize) -> Vec<u8> {
        let mut out = vec![230u8; margin];
        for c in modules.chars() {
            out.extend(std::iter::repeat_n(if c == '1' { 20 } else { 230 }, px));
        }
        out.extend(std::iter::repeat_n(230, margin));
        out
    }

    #[test]
    fn a_clean_line_cuts_into_its_runs() {
        let w = runs(&line("1101001", 3, 20)).unwrap();
        let px: Vec<i32> = w.iter().map(|x| x.round() as i32).collect();
        assert_eq!(px, vec![20, 6, 3, 3, 6, 3, 21]);
    }

    #[test]
    fn a_flat_line_has_no_runs() {
        assert_eq!(runs(&[128u8; 200]), None);
        assert_eq!(runs(&[1u8; 8]), None);
    }

    #[test]
    fn reversing_keeps_light_first() {
        assert_eq!(reversed(&[5.0, 1.0, 2.0]), vec![2.0, 1.0, 5.0]);
        assert_eq!(
            reversed(&[5.0, 1.0, 2.0, 3.0]),
            vec![0.0, 3.0, 2.0, 1.0, 5.0]
        );
    }

    #[test]
    fn the_window_finds_the_extremes() {
        let s = [5u8, 9, 1, 7, 3, 8];
        let (lo, hi) = window_min_max(&s, 1);
        assert_eq!(lo, vec![5, 1, 1, 1, 3, 3]);
        assert_eq!(hi, vec![9, 9, 9, 7, 8, 8]);
    }
}
