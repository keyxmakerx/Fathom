//! Every reference encoding (two independent encoders, `fixtures/reference.txt`) drawn as a frame
//! and read back: the right text and format, or nothing for text a serial field cannot hold.

mod common;

use common::{draw, expected, references, Look, Rng};
use fathom_barcode::{read, Pixels};

#[test]
fn every_reference_encoding_reads_back_as_its_text() {
    let mut rng = Rng::new(1);
    let refs = references();
    assert!(refs.len() >= 200);
    let mut refused = 0;
    for r in &refs {
        let (w, h, px) = draw(&r.modules, Look::default(), &mut rng);
        let got = read(w, h, Pixels::Luma(&px)).unwrap();
        match expected(r) {
            Some(text) => {
                let got = got.unwrap_or_else(|| {
                    panic!("{} {:?} {text:?}: nothing read", r.encoder, r.format)
                });
                assert_eq!(
                    (got.format, got.text.as_str()),
                    (r.format, text.as_str()),
                    "{}",
                    r.encoder
                );
            }
            None => {
                refused += 1;
                assert_eq!(got, None, "{} {:?}", r.encoder, r.text);
            }
        }
    }
    assert!(refused >= 5, "the fixtures hold text to refuse");
}

#[test]
fn a_symbol_reads_upright_and_upside_down_and_in_colour() {
    let mut rng = Rng::new(2);
    for r in references()
        .iter()
        .filter(|r| expected(r).is_some())
        .step_by(9)
    {
        let text = expected(r).unwrap();
        for (upright, upside_down) in [(true, false), (false, true), (true, true)] {
            let look = Look {
                upright,
                upside_down,
                ..Look::default()
            };
            let (w, h, px) = draw(&r.modules, look, &mut rng);
            let got = read(w, h, Pixels::Luma(&px)).unwrap().map(|g| g.text);
            assert_eq!(got.as_deref(), Some(text.as_str()), "{look:?}");
        }
        let (w, h, px) = draw(&r.modules, Look::default(), &mut rng);
        let rgba: Vec<u8> = px.iter().flat_map(|&v| [v, v, v, 255]).collect();
        let got = read(w, h, Pixels::Rgba(&rgba)).unwrap().map(|g| g.text);
        assert_eq!(got.as_deref(), Some(text.as_str()));
    }
}
