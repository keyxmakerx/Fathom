//! Takes what is not the picture out of a JPEG: Exif (with any GPS position), XMP, ICC and every
//! other APPn segment, comments, and anything after the end-of-image marker. Unsorted's photos go
//! through it on the server, so a photo keeps no location even when a client skipped its own
//! redraw. The phone already redraws each photo through a canvas; this is the second, server-side
//! wall.
//!
//! Where JPEG keeps metadata (exiv2, "The Metadata in JPEG files", dev.exiv2.org, revision of
//! April 2017, read 11 Dec 2026): Exif, its GPS section included, in APP1 (`Exif\0\0`); XMP in APP1
//! (`http://ns.adobe.com/xap/1.0/\0`); IPTC in APP13 (a Photoshop resource block); ICC profiles in
//! APP2; comments in COM. All are written before the scan data.
//!
//! What is kept: SOI, APP0 only when it is a bare JFIF header (no thumbnail), APP14 only when it is
//! a bare Adobe header (12 bytes: the colour transform an RGB or CMYK file needs to be read right),
//! an Exif block rebuilt to hold only the Orientation tag (a phone writes its sideways-or-not into
//! Exif, and a picture without it turns on its side; see `image_clean::minimal_exif`), the tables and frame
//! headers (DQT, DHT, DAC, DRI, DNL, DHP, EXP, SOFn), each SOS with its entropy-coded data
//! (restart markers included), and EOI. Anything else, and anything malformed, is refused: the
//! input is untrusted, and every loop below is bounded by the input's length.

/// Why a photo was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum JpegError {
    /// Not a JPEG at all (no SOI).
    NotJpeg,
    /// A segment's length runs past the end, a marker is unknown, or there is no EOI.
    Malformed,
}

const SOI: u8 = 0xd8;
const EOI: u8 = 0xd9;
const SOS: u8 = 0xda;
const APP0: u8 = 0xe0;

/// A bare JFIF APP0: "JFIF\0", version (2), units (1), densities (4), thumbnail size (2) = 14
/// bytes, and a 0 by 0 thumbnail.
fn bare_jfif(body: &[u8]) -> bool {
    body.len() == 14 && body.starts_with(b"JFIF\0") && body[12] == 0 && body[13] == 0
}

/// An Adobe APP14: "Adobe", version (2), flags0 (2), flags1 (2), transform (1) = 12 bytes. It says
/// how the components are coloured, and a decoder that does not find it reads an RGB file as YCbCr.
fn bare_adobe(body: &[u8]) -> bool {
    body.len() == 12 && body.starts_with(b"Adobe")
}

/// Segments that describe the picture itself and are kept.
fn kept(marker: u8) -> bool {
    matches!(
        marker,
        0xc0..=0xcf // SOF0..SOF15, DHT (c4), JPG (c8), DAC (cc)
        | 0xdb // DQT
        | 0xdc // DNL
        | 0xdd // DRI
        | 0xde // DHP
        | 0xdf // EXP
    )
}

/// The same JPEG with only the picture's own segments, or why it was refused.
pub fn strip(bytes: &[u8]) -> Result<Vec<u8>, JpegError> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != SOI {
        return Err(JpegError::NotJpeg);
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&[0xff, SOI]);
    let mut wrote_orientation = false;
    let mut i = 2;
    loop {
        // Every pass moves `i` forward by at least one byte or returns.
        // A marker: one or more 0xFF fill bytes, then its code.
        if i >= bytes.len() || bytes[i] != 0xff {
            return Err(JpegError::Malformed);
        }
        while i < bytes.len() && bytes[i] == 0xff {
            i += 1;
        }
        let Some(&marker) = bytes.get(i) else {
            return Err(JpegError::Malformed);
        };
        i += 1;
        match marker {
            EOI => {
                out.extend_from_slice(&[0xff, EOI]);
                return Ok(out); // anything after EOI is dropped
            }
            0x01 | 0xd0..=0xd7 => return Err(JpegError::Malformed), // TEM, RSTn outside a scan
            0x00 | SOI => return Err(JpegError::Malformed),
            _ => {}
        }
        // Every other marker has a two-byte length that counts itself.
        let Some(len) = bytes
            .get(i..i + 2)
            .map(|l| usize::from(u16::from_be_bytes([l[0], l[1]])))
        else {
            return Err(JpegError::Malformed);
        };
        if len < 2 || i + len > bytes.len() {
            return Err(JpegError::Malformed);
        }
        let segment = &bytes[i..i + len];
        let body = &segment[2..];
        i += len;
        if marker == SOS {
            out.extend_from_slice(&[0xff, SOS]);
            out.extend_from_slice(segment);
            // Entropy-coded data runs to the next marker that is not a stuffed 0xFF00 or a
            // restart marker.
            let start = i;
            while i < bytes.len() {
                if bytes[i] == 0xff {
                    match bytes.get(i + 1) {
                        Some(0x00) | Some(0xd0..=0xd7) => i += 2,
                        Some(_) => break,
                        None => return Err(JpegError::Malformed),
                    }
                } else {
                    i += 1;
                }
            }
            if i >= bytes.len() {
                return Err(JpegError::Malformed);
            }
            out.extend_from_slice(&bytes[start..i]);
            continue;
        }
        if marker == 0xe1 && !wrote_orientation && body.starts_with(b"Exif\0\0") {
            // The first Exif block gives its orientation and nothing else.
            if let Some(tiff) = crate::image_clean::minimal_exif(&body[6..]) {
                let mut keep = b"Exif\0\0".to_vec();
                keep.extend_from_slice(&tiff);
                out.extend_from_slice(&[0xff, 0xe1]);
                out.extend_from_slice(&((keep.len() + 2) as u16).to_be_bytes());
                out.extend_from_slice(&keep);
                wrote_orientation = true;
            }
        } else if kept(marker)
            || (marker == APP0 && bare_jfif(body))
            || (marker == 0xee && bare_adobe(body))
        {
            out.extend_from_slice(&[0xff, marker]);
            out.extend_from_slice(segment);
        } else if !(0xe0..=0xef).contains(&marker) && marker != 0xfe {
            // Not an APPn, not COM, not a table or frame: nothing a camera or a canvas writes.
            return Err(JpegError::Malformed);
        }
        // APPn and COM are dropped.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut s = vec![0xff, marker];
        s.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        s.extend_from_slice(body);
        s
    }

    /// A JPEG-shaped file: SOI, JFIF, Exif with a GPS tag's text, XMP, ICC, a comment, DQT, SOF0,
    /// DHT, SOS with scan data holding a stuffed byte and a restart marker, EOI, then trailing
    /// data. The decoder never sees it; the shape is what is tested.
    fn camera_jpeg() -> Vec<u8> {
        let mut j = vec![0xff, SOI];
        j.extend(seg(APP0, b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00"));
        j.extend(seg(0xe1, b"Exif\0\0MM\0*GPSLatitude 51.5007N"));
        j.extend(seg(
            0xe1,
            b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>Home</x:xmpmeta>",
        ));
        j.extend(seg(0xe2, b"ICC_PROFILE\0\x01\x01profile"));
        j.extend(seg(0xed, b"Photoshop 3.0\08BIM city=London"));
        j.extend(seg(0xfe, b"taken at 10 Downing Street"));
        j.extend(seg(0xdb, &[0u8; 65]));
        j.extend(seg(0xc0, &[8, 0, 16, 0, 16, 1, 1, 0x11, 0]));
        j.extend(seg(0xc4, &[0u8; 20]));
        j.extend(seg(SOS, &[1, 1, 0, 0, 63, 0]));
        j.extend_from_slice(&[0x12, 0xff, 0x00, 0x34, 0xff, 0xd0, 0x56]);
        j.extend_from_slice(&[0xff, EOI]);
        j.extend_from_slice(b"trailing GPSLatitude");
        j
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn location_and_every_other_metadata_segment_is_taken_out() {
        let out = strip(&camera_jpeg()).unwrap();
        for gone in [
            &b"GPSLatitude"[..],
            b"Exif",
            b"xmpmeta",
            b"ICC_PROFILE",
            b"Photoshop",
            b"Downing",
            b"trailing",
        ] {
            assert!(
                !contains(&out, gone),
                "{} survived",
                String::from_utf8_lossy(gone)
            );
        }
        assert!(contains(&out, b"JFIF\0"));
        assert!(
            contains(&out, &[0x12, 0xff, 0x00, 0x34, 0xff, 0xd0, 0x56]),
            "scan data kept"
        );
        assert_eq!(&out[out.len() - 2..], &[0xff, EOI]);
        // Stripping again changes nothing.
        assert_eq!(strip(&out).unwrap(), out);
    }

    #[test]
    fn a_jfif_header_carrying_a_thumbnail_is_dropped() {
        let mut j = vec![0xff, SOI];
        let mut body = b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x01\x01".to_vec();
        body.extend_from_slice(&[9, 9, 9]);
        j.extend(seg(APP0, &body));
        j.extend(seg(SOS, &[1, 1, 0, 0, 63, 0]));
        j.extend_from_slice(&[1, 2, 0xff, EOI]);
        let out = strip(&j).unwrap();
        assert!(!contains(&out, b"JFIF"));
    }

    #[test]
    fn what_is_not_a_well_formed_jpeg_is_refused() {
        assert_eq!(strip(b""), Err(JpegError::NotJpeg));
        assert_eq!(strip(b"\x89PNG\r\n\x1a\n...."), Err(JpegError::NotJpeg));
        assert_eq!(strip(b"GIF89a......"), Err(JpegError::NotJpeg));
        let good = camera_jpeg();
        // Cut anywhere before EOI: refused, never a panic.
        let eoi = good.windows(2).rposition(|w| w == [0xff, EOI]).unwrap();
        for cut in 2..eoi {
            assert!(strip(&good[..cut]).is_err(), "cut at {cut} was accepted");
        }
        // A length that runs past the end.
        let mut long = vec![0xff, SOI, 0xff, 0xe1, 0xff, 0xff, 1, 2];
        long.extend_from_slice(&[0xff, EOI]);
        assert_eq!(strip(&long), Err(JpegError::Malformed));
        // A length below two.
        assert_eq!(
            strip(&[0xff, SOI, 0xff, 0xdb, 0, 1, 0xff, EOI]),
            Err(JpegError::Malformed)
        );
        // A marker no camera writes.
        assert_eq!(
            strip(&[0xff, SOI, 0xff, 0x02, 0, 2, 0xff, EOI]),
            Err(JpegError::Malformed)
        );
    }

    /// Untrusted input: random and mutated bytes never panic, never loop, and never let a
    /// metadata segment through.
    #[test]
    fn random_and_mutated_input_never_panics_and_never_keeps_metadata() {
        let base = camera_jpeg();
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..20_000 {
            let mut input = if round % 2 == 0 {
                base.clone()
            } else {
                let n = (next() % 512) as usize;
                let mut v = vec![0xff, SOI];
                v.extend((0..n).map(|_| next() as u8));
                v
            };
            for _ in 0..(next() % 6) {
                if input.is_empty() {
                    break;
                }
                let at = (next() as usize) % input.len();
                input[at] = next() as u8;
            }
            if let Ok(out) = strip(&input) {
                assert!(out.len() <= input.len() + 2);
                assert_eq!(strip(&out).as_ref(), Ok(&out), "not stable on {input:?}");
                // Walk the output's header segments: none may be APP1..APP15 or COM.
                let mut i = 2;
                while i + 4 <= out.len() && out[i] == 0xff && out[i + 1] != SOS {
                    let m = out[i + 1];
                    assert!(
                        !(0xe1..=0xef).contains(&m) && m != 0xfe,
                        "kept marker {m:#x}"
                    );
                    i += 2 + usize::from(u16::from_be_bytes([out[i + 2], out[i + 3]]));
                }
            }
        }
    }
}
