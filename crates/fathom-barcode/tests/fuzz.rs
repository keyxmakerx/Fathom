//! A camera frame is untrusted input. These throw frames at the reader that no camera should send
//! and many it might: noise, stripes of every width, near-barcodes, real symbols with damage, the
//! largest frame allowed. Every one must come back without a panic, within the work budget, and
//! with nothing or plain text; a damaged real symbol reads as itself or not at all.

mod common;

use std::time::Instant;

use common::{draw, expected, references, Look, Rng};
use fathom_barcode::{
    read, read_with_stats, Pixels, Refused, BUDGET, LINES, MAX_PIXELS, MAX_SIDE, MAX_TEXT,
};

fn plain(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_TEXT && text.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// One frame of a random kind.
fn frame(rng: &mut Rng, w: usize, h: usize) -> Vec<u8> {
    let mut px = vec![0u8; w * h];
    match rng.below(5) {
        // Noise.
        0 => px.iter_mut().for_each(|p| *p = rng.below(256) as u8),
        // Vertical stripes of random widths and shades, the same down every row.
        1 => {
            let mut row = Vec::with_capacity(w);
            while row.len() < w {
                let run = 1 + rng.below(9) as usize;
                let v = rng.below(256) as u8;
                row.extend(std::iter::repeat_n(v, run));
            }
            for y in 0..h {
                px[y * w..y * w + w].copy_from_slice(&row[..w]);
            }
        }
        // Black and white stripes one to four pixels wide: the closest thing to a symbol.
        2 => {
            let mut row = Vec::with_capacity(w);
            let mut dark = false;
            while row.len() < w {
                let run = 1 + rng.below(4) as usize;
                row.extend(std::iter::repeat_n(if dark { 20 } else { 230 }, run));
                dark = !dark;
            }
            for y in 0..h {
                px[y * w..y * w + w].copy_from_slice(&row[..w]);
            }
        }
        // A random module string drawn like a symbol, with quiet zones.
        3 => {
            let modules: Vec<bool> = (0..(w / 3).max(1)).map(|_| rng.below(2) == 1).collect();
            let (fw, fh, f) = draw(
                &modules,
                Look {
                    px: 2.0,
                    ..Look::default()
                },
                rng,
            );
            for y in 0..h.min(fh as usize) {
                for x in 0..w.min(fw as usize) {
                    px[y * w + x] = f[y * fw as usize + x];
                }
            }
        }
        // Blocks of flat grey.
        _ => {
            let block = 1 + rng.below(32) as usize;
            for y in 0..h {
                for x in 0..w {
                    let seed = ((y / block) * 131 + (x / block) * 7) as u64;
                    px[y * w + x] = (seed.wrapping_mul(2_654_435_761) >> 13) as u8;
                }
            }
        }
    }
    px
}

#[test]
fn random_frames_read_nothing_or_plain_text_within_the_budget() {
    let mut rng = Rng::new(400);
    for _ in 0..3_000 {
        let w = 1 + rng.below(400) as usize;
        let h = 1 + rng.below(160) as usize;
        let px = frame(&mut rng, w, h);
        let (got, stats) = read_with_stats(w as u32, h as u32, Pixels::Luma(&px)).unwrap();
        assert!(stats.work <= BUDGET);
        if let Some(r) = got {
            assert!(plain(&r.text), "{r:?}");
        }
    }
}

#[test]
fn the_largest_frames_stay_inside_the_budget_and_quick() {
    let mut rng = Rng::new(401);
    let mut slowest = 0u128;
    for (w, h) in [
        (MAX_SIDE as usize, MAX_PIXELS / MAX_SIDE as usize),
        (1280, 360),
        (976, MAX_SIDE as usize),
    ] {
        for _ in 0..4 {
            let px = frame(&mut rng, w, h);
            let rgba: Vec<u8> = px.iter().flat_map(|&v| [v, v, v, 255]).collect();
            let t = Instant::now();
            let (_, stats) = read_with_stats(w as u32, h as u32, Pixels::Rgba(&rgba)).unwrap();
            slowest = slowest.max(t.elapsed().as_millis());
            println!(
                "{w}x{h} work {} lines {} {} ms",
                stats.work,
                stats.lines,
                t.elapsed().as_millis()
            );
            assert!(stats.work <= BUDGET);
            assert_eq!(stats.lines.min(32), stats.lines);
        }
    }
    println!("slowest {slowest} ms");
    // Generous for a shared CI machine; a phone reads a 1280 × 360 band in a few tens of ms.
    assert!(slowest < 3_000, "slowest frame {slowest} ms");
}

/// The costliest frame there is: every line a row of Code 128 starts, each followed by symbols
/// that decode but never reach a stop, so every start is followed as far as it goes.
fn costly(w: usize, h: usize) -> Vec<u8> {
    // Start B, then value 17 over and over (both from the table every encoder shares).
    let start = [2u8, 1, 1, 2, 1, 4];
    let sym = [1u8, 2, 3, 2, 2, 1];
    let mut row: Vec<u8> = Vec::with_capacity(w);
    let mut dark;
    let push = |row: &mut Vec<u8>, modules: u8, dark: bool| {
        row.extend(std::iter::repeat_n(
            if dark { 20 } else { 230 },
            2 * modules as usize,
        ));
    };
    while row.len() < w {
        push(&mut row, 12, false);
        dark = true;
        for m in start.iter().chain(sym.iter().cycle().take(6 * 70)) {
            push(&mut row, *m, dark);
            dark = !dark;
        }
    }
    row.truncate(w);
    let mut px = Vec::with_capacity(w * h);
    for _ in 0..h {
        px.extend_from_slice(&row);
    }
    px
}

#[test]
fn the_costliest_frame_spends_the_budget_and_stops_early() {
    for (w, h) in [
        (MAX_SIDE as usize, MAX_PIXELS / MAX_SIDE as usize),
        (1280, 360),
    ] {
        let px = costly(w, h);
        let t = Instant::now();
        let (got, stats) = read_with_stats(w as u32, h as u32, Pixels::Luma(&px)).unwrap();
        println!(
            "costly {w}x{h}: work {} lines {} {} ms",
            stats.work,
            stats.lines,
            t.elapsed().as_millis()
        );
        assert_eq!(got, None);
        // It spends the whole budget and stops early: fewer lines than the 32 a frame has.
        assert_eq!(stats.work, BUDGET);
        assert!(stats.lines < 2 * LINES, "read all {} lines", stats.lines);
    }
}

/// Two lines agree only when they share no pixels. A frame two rows tall puts every across line
/// on the same few rows (each averaged with its neighbours), so a symbol there is never answered;
/// four rows leave room for two separate lines, and it is.
#[test]
fn a_frame_too_short_for_two_separate_lines_reads_nothing() {
    let mut rng = Rng::new(404);
    let refs = references();
    let mut checked = 0;
    for r in refs.iter().filter(|r| expected(r).is_some()).take(40) {
        let (w, h, px) = draw(&r.modules, Look::default(), &mut rng);
        if read(w, h, Pixels::Luma(&px)).unwrap().is_none() {
            continue;
        }
        let mid = (h / 2) as usize * w as usize;
        let rows = |n: usize| px[mid..mid + n * w as usize].to_vec();
        assert_eq!(read(w, 2, Pixels::Luma(&rows(2))).unwrap(), None);
        let got = read(w, 4, Pixels::Luma(&rows(4))).unwrap().map(|g| g.text);
        assert_eq!(got, expected(r), "{} {:?}", r.encoder, r.format);
        checked += 1;
    }
    assert!(checked >= 30, "only {checked} symbols read at full height");
}

#[test]
fn a_damaged_symbol_reads_as_itself_or_not_at_all() {
    let mut rng = Rng::new(402);
    let refs = references();
    for round in 0..600 {
        let r = &refs[rng.below(refs.len() as u64) as usize];
        let (w, h, mut px) = draw(
            &r.modules,
            Look {
                px: 2.0 + rng.unit(),
                ..Look::default()
            },
            &mut rng,
        );
        // Scratches: short runs of pixels set to black or white, and flipped bytes.
        for _ in 0..(1 + rng.below(40)) {
            let at = rng.below(px.len() as u64) as usize;
            let len = 1 + rng.below(6) as usize;
            let v = if rng.below(2) == 0 { 0 } else { 255 };
            for p in px.iter_mut().skip(at).take(len) {
                *p = if round % 3 == 0 { !*p } else { v };
            }
        }
        if let Some(got) = read(w, h, Pixels::Luma(&px)).unwrap() {
            assert_eq!(
                Some(got.text.clone()),
                expected(r),
                "{} {:?}",
                r.encoder,
                r.format
            );
            assert_eq!(got.format, r.format);
        }
    }
}

#[test]
fn wrong_sizes_are_refused_whatever_the_bytes() {
    let mut rng = Rng::new(403);
    for _ in 0..2_000 {
        let w = rng.below(u64::from(MAX_SIDE) + 3) as u32;
        let h = rng.below(u64::from(MAX_SIDE) + 3) as u32;
        let len = rng.below(4_000) as usize;
        let px = vec![128u8; len];
        let fits = w > 0
            && h > 0
            && w <= MAX_SIDE
            && h <= MAX_SIDE
            && (w as usize * h as usize) <= MAX_PIXELS;
        let got = read(w, h, Pixels::Luma(&px));
        match got {
            Err(Refused::Size) => assert!(!fits),
            Err(Refused::Length) => assert!(fits && len != w as usize * h as usize),
            Ok(_) => assert!(fits && len == w as usize * h as usize),
        }
    }
}
