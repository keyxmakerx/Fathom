//! `OP_BARCODE`: read a striped barcode from one camera frame (VER-R, #400), for browsers that
//! have no barcode reader of their own (Safari on iPhone). The reading is `fathom-barcode`'s; this
//! is the frame and the reply.

use fathom_barcode::{Pixels, Refused};

use crate::protocol::{self, ERR_BAD_FRAME};

/// The frame's pixel layout byte.
pub const LUMA: u8 = 0;
pub const RGBA: u8 = 1;

/// The opcode: no rows when nothing was read, one `FACE_BARCODE` row when something was, and
/// `ERR_BAD_FRAME` for a frame of the wrong size or shape.
pub fn call(req: &[u8]) -> Vec<u8> {
    let bad = |why: &str| protocol::encode_error(ERR_BAD_FRAME, why);
    let (Some(w), Some(h), Some(&kind)) = (u32_at(req, 0), u32_at(req, 4), req.get(8)) else {
        return bad("a barcode frame is u32 width, u32 height, one layout byte, then the pixels");
    };
    let pixels = &req[9..];
    let pixels = match kind {
        LUMA => Pixels::Luma(pixels),
        RGBA => Pixels::Rgba(pixels),
        _ => return bad("a barcode frame's layout byte is 0 (grey) or 1 (RGBA)"),
    };
    match fathom_barcode::read(w, h, pixels) {
        Ok(Some(read)) => protocol::encode_barcode_reply(Some((read.format.name(), &read.text))),
        Ok(None) => protocol::encode_barcode_reply(None),
        Err(Refused::Size) => {
            bad("a barcode frame is at most 2048 pixels a side and 2,000,000 in all")
        }
        Err(Refused::Length) => {
            bad("a barcode frame's pixels are not width × height of its layout")
        }
    }
}

fn u32_at(req: &[u8], at: usize) -> Option<u32> {
    req.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::Shell;
    use crate::OP_BARCODE;

    /// EAN-13 4006381333931, its modules as both reference encoders write them
    /// (`fathom-barcode/tests/fixtures/reference.txt`).
    const EAN: &str = "10100011010100111010111101111010001001011001101010100001010000101000010111010010000101100110101";

    fn frame(layout: u8, w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
        let mut req = Vec::new();
        req.extend_from_slice(&w.to_le_bytes());
        req.extend_from_slice(&h.to_le_bytes());
        req.push(layout);
        req.extend_from_slice(pixels);
        req
    }

    fn drawn() -> (u32, u32, Vec<u8>) {
        let mut row = vec![230u8; 30];
        for c in EAN.bytes() {
            row.extend([if c == b'1' { 20 } else { 230 }; 2]);
        }
        row.extend([230u8; 30]);
        let h = 40;
        (row.len() as u32, h, row.repeat(h as usize))
    }

    #[test]
    fn a_frame_with_a_symbol_answers_one_row_through_the_shell() {
        let (w, h, px) = drawn();
        let mut shell = Shell::new();
        let reply = shell.handle(OP_BARCODE, &frame(LUMA, w, h, &px));
        assert_eq!(
            reply,
            protocol::encode_barcode_reply(Some(("ean_13", "4006381333931")))
        );
        let rgba: Vec<u8> = px.iter().flat_map(|&v| [v, v, v, 255]).collect();
        assert_eq!(call(&frame(RGBA, w, h, &rgba)), reply);
    }

    #[test]
    fn a_frame_with_nothing_answers_no_rows_and_a_bad_frame_is_refused() {
        assert_eq!(
            call(&frame(LUMA, 4, 4, &[200; 16])),
            protocol::encode_barcode_reply(None)
        );
        let error_head = &protocol::encode_error(ERR_BAD_FRAME, "")[..12];
        for bad in [
            vec![1, 2, 3],
            frame(2, 4, 4, &[0; 16]),
            frame(LUMA, 4, 4, &[0; 15]),
            frame(RGBA, 4, 4, &[0; 16]),
            frame(LUMA, 0, 4, &[]),
            frame(LUMA, 3000, 1, &[0; 3000]),
        ] {
            assert_eq!(&call(&bad)[..12], error_head, "{bad:?}");
        }
    }
}
