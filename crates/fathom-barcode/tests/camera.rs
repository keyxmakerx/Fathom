//! Frames the way a phone sees a label: tilted, small, blurred, unevenly lit, noisy, bars printed
//! fat or thin. Each condition must read most symbols, and no frame may ever read wrong text.

mod common;

use common::{draw, expected, references, Look, Rng};
use fathom_barcode::{read, Pixels};

/// (name, look, least share of symbols read)
fn conditions() -> Vec<(&'static str, Look, f32)> {
    let base = Look::default();
    vec![
        ("small: 1.5 px a module", Look { px: 1.5, ..base }, 0.95),
        (
            "tilted 5 degrees",
            Look {
                tilt: 5.0,
                px: 2.5,
                ..base
            },
            0.95,
        ),
        (
            "tilted 10 degrees",
            Look {
                tilt: 10.0,
                px: 3.0,
                ..base
            },
            0.85,
        ),
        (
            "blurred",
            Look {
                blur: 1,
                px: 3.0,
                ..base
            },
            0.95,
        ),
        (
            "blurred and small",
            Look {
                blur: 1,
                px: 2.5,
                ..base
            },
            0.85,
        ),
        (
            "very blurred",
            Look {
                blur: 2,
                px: 4.0,
                ..base
            },
            0.95,
        ),
        ("noisy", Look { noise: 25, ..base }, 0.95),
        ("in shadow", Look { shade: 0.6, ..base }, 0.95),
        (
            "dim and flat",
            Look {
                dark: 90,
                light: 160,
                noise: 6,
                ..base
            },
            0.95,
        ),
        (
            "fat bars",
            Look {
                spread: 0.4,
                px: 3.0,
                ..base
            },
            0.95,
        ),
        (
            "thin bars",
            Look {
                spread: -0.4,
                px: 3.0,
                ..base
            },
            0.95,
        ),
        (
            "a band of the frame",
            Look {
                cover: 0.35,
                ..base
            },
            0.95,
        ),
        ("tight quiet zone", Look { quiet: 6.0, ..base }, 0.95),
        (
            "tilted, blurred, noisy and in shadow",
            Look {
                px: 2.5,
                tilt: 4.0,
                blur: 1,
                noise: 12,
                shade: 0.4,
                ..base
            },
            0.85,
        ),
        // Fat print that a blur then smears is the hardest here: narrow spaces all but close.
        (
            "fat bars, blurred",
            Look {
                px: 2.5,
                blur: 1,
                spread: 0.3,
                ..base
            },
            0.8,
        ),
    ]
}

#[test]
fn camera_like_frames_read_and_never_read_wrong() {
    let refs = references();
    let mut report = Vec::new();
    let mut failed = Vec::new();
    for (k, (name, look, least)) in conditions().into_iter().enumerate() {
        let mut rng = Rng::new(100 + k as u64);
        let (mut tried, mut good) = (0, 0);
        for r in &refs {
            let (w, h, px) = draw(&r.modules, look, &mut rng);
            let got = read(w, h, Pixels::Luma(&px)).unwrap();
            let want = expected(r);
            if want.is_some() {
                tried += 1;
            }
            match (&got, &want) {
                (Some(g), Some(t)) if g.text == *t && g.format == r.format => good += 1,
                (None, _) => {}
                _ => panic!(
                    "{name}: {} {:?} read as {got:?}, want {want:?}",
                    r.encoder, r.format
                ),
            }
        }
        let share = good as f32 / tried as f32;
        report.push(format!("{name}: {good}/{tried}"));
        if share < least {
            failed.push(format!("{name}: {good}/{tried}, wanted {least}"));
        }
    }
    println!("{}", report.join("\n"));
    assert!(failed.is_empty(), "{failed:?}\n{}", report.join("\n"));
}
