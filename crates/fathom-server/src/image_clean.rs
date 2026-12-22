//! The one place a picture is cleaned before the server keeps it. Every route that stores an image
//! calls [`clean`]: a doc's files and device photos (`design_api::store_file_handler`) and
//! Receive's photos (`unsorted::add_photo`). A browser that skips its own redraw cannot get a
//! location, a camera serial number or a thumbnail of the original past this.
//!
//! What is kept is what draws the picture; anything not named below is dropped, so a chunk or
//! extension nobody listed cannot carry metadata through. Input is untrusted: every loop moves
//! forward by at least one byte or returns, and nothing is read past the input's length.
//!
//! - **JPEG** goes through [`crate::jpeg_clean`] (Exif and GPS, XMP, ICC, IPTC, comments and
//!   anything after the end marker are removed).
//! - **PNG** keeps IHDR, PLTE, IDAT, IEND, the colour and transparency chunks (tRNS, gAMA, cHRM,
//!   sRGB, sBIT, bKGD, hIST), pHYs, and the animation chunks (acTL, fcTL, fdAT). That drops eXIf,
//!   tEXt, iTXt and zTXt, and also tIME, iCCP, sPLT and any private chunk. Chunk names and layout:
//!   W3C, "Portable Network Graphics (PNG) Specification (Third Edition)", Recommendation of
//!   24 June 2025, read 22 Dec 2026 (length counts only the data; the CRC covers type and data).
//! - **WebP** keeps VP8, VP8L, VP8X, ALPH, ANIM and ANMF. That drops EXIF, XMP and ICCP, and the
//!   VP8X flags for them are cleared. Layout: Google, "WebP Container Specification", last
//!   updated 2025-08-07, read 20 Dec 2026 (flag bits I, L, E, X, A; the RIFF size counts from
//!   offset 8; an odd chunk is followed by one zero pad byte).
//! - **GIF** keeps the header, the screen descriptor and colour tables, images, graphic-control
//!   extensions, and the NETSCAPE2.0 or ANIMEXTS1.0 loop extension. Comment, plain-text and every
//!   other application extension (XMP rides in one) are dropped; a plain-text extension is
//!   refused instead, because dropping it would change what a later frame shows. Layout: CompuServe,
//!   "Graphics Interchange Format, Version 89a", 31 July 1990, read 22 Dec 2026.
//!
//! Anything else, and anything malformed, is refused.

use crate::jpeg_clean;

/// What kind of picture it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Jpeg,
    Png,
    Gif,
    Webp,
}

/// Why a picture was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum ImageError {
    /// Not a format this cleans.
    NotAnImage,
    /// A length runs past the end, a required part is missing, or the layout is not the format's.
    Malformed,
    /// A well-formed picture of a shape this will not rewrite without changing what it shows.
    Unsupported,
}

/// A picture with only what draws it.
#[derive(Debug)]
pub struct Cleaned {
    pub kind: ImageKind,
    pub bytes: Vec<u8>,
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// The picture's bytes without anything that is not the picture, or why it was refused.
pub fn clean(bytes: &[u8]) -> Result<Cleaned, ImageError> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        let bytes = jpeg_clean::strip(bytes).map_err(|_| ImageError::Malformed)?;
        return Ok(Cleaned {
            kind: ImageKind::Jpeg,
            bytes,
        });
    }
    if bytes.starts_with(&PNG_SIGNATURE) {
        return Ok(Cleaned {
            kind: ImageKind::Png,
            bytes: png(bytes)?,
        });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Ok(Cleaned {
            kind: ImageKind::Gif,
            bytes: gif(bytes)?,
        });
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok(Cleaned {
            kind: ImageKind::Webp,
            bytes: webp(bytes)?,
        });
    }
    Err(ImageError::NotAnImage)
}

// ---- PNG ----

/// The chunks that draw the picture. Everything else is dropped.
const PNG_KEPT: [&[u8; 4]; 15] = [
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"sBIT", b"bKGD",
    b"hIST", b"pHYs", b"acTL", b"fcTL", b"fdAT",
];

fn png(bytes: &[u8]) -> Result<Vec<u8>, ImageError> {
    let mut out = PNG_SIGNATURE.to_vec();
    let mut i = PNG_SIGNATURE.len();
    let mut first = true;
    loop {
        // Length (4), type (4), data, CRC (4).
        let Some(head) = bytes.get(i..i + 8) else {
            return Err(ImageError::Malformed); // no IEND
        };
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind: [u8; 4] = [head[4], head[5], head[6], head[7]];
        let Some(end) = i.checked_add(12).and_then(|n| n.checked_add(len)) else {
            return Err(ImageError::Malformed);
        };
        if end > bytes.len() {
            return Err(ImageError::Malformed);
        }
        if first {
            if &kind != b"IHDR" {
                return Err(ImageError::Malformed);
            }
            first = false;
        }
        if PNG_KEPT.iter().any(|k| **k == kind) {
            out.extend_from_slice(&bytes[i..end]);
        }
        i = end;
        if &kind == b"IEND" {
            return Ok(out); // anything after IEND is dropped
        }
    }
}

// ---- GIF ----

/// The end of a run of data sub-blocks that starts at `j`: past the zero-length terminator.
fn gif_skip_sub_blocks(bytes: &[u8], mut j: usize) -> Result<usize, ImageError> {
    loop {
        let size = usize::from(*bytes.get(j).ok_or(ImageError::Malformed)?);
        j += 1 + size;
        if j > bytes.len() {
            return Err(ImageError::Malformed);
        }
        if size == 0 {
            return Ok(j);
        }
    }
}

fn gif(bytes: &[u8]) -> Result<Vec<u8>, ImageError> {
    // Header (6) and logical screen descriptor (7), then the global colour table if it has one.
    if bytes.len() < 13 {
        return Err(ImageError::Malformed);
    }
    let mut i = 13;
    let flags = bytes[10];
    if flags & 0x80 != 0 {
        i += 3 * (1usize << ((flags & 7) + 1));
        if i > bytes.len() {
            return Err(ImageError::Malformed);
        }
    }
    let mut out = bytes[..i].to_vec();
    loop {
        match *bytes.get(i).ok_or(ImageError::Malformed)? {
            0x3b => {
                out.push(0x3b);
                return Ok(out); // anything after the trailer is dropped
            }
            0x2c => {
                // Image descriptor: separator, left, top, width, height (9 bytes), packed flags.
                let packed = *bytes.get(i + 9).ok_or(ImageError::Malformed)?;
                let mut j = i + 10;
                if packed & 0x80 != 0 {
                    j += 3 * (1usize << ((packed & 7) + 1));
                }
                j += 1; // LZW minimum code size
                if j >= bytes.len() {
                    return Err(ImageError::Malformed);
                }
                let end = gif_skip_sub_blocks(bytes, j)?;
                out.extend_from_slice(&bytes[i..end]);
                i = end;
            }
            0x21 => {
                let label = *bytes.get(i + 1).ok_or(ImageError::Malformed)?;
                let end = gif_skip_sub_blocks(bytes, i + 2)?;
                let keep = match label {
                    0xf9 => true, // graphic control
                    0xff => {
                        // Application: the first sub-block names it.
                        let size = usize::from(*bytes.get(i + 2).ok_or(ImageError::Malformed)?);
                        let id = bytes.get(i + 3..i + 3 + size).unwrap_or(&[]);
                        size == 11 && (id == b"NETSCAPE2.0" || id == b"ANIMEXTS1.0")
                    }
                    0x01 => return Err(ImageError::Unsupported), // plain text
                    _ => false, // comment (fe) and any extension nobody listed
                };
                if keep {
                    out.extend_from_slice(&bytes[i..end]);
                }
                i = end;
            }
            _ => return Err(ImageError::Malformed),
        }
    }
}

// ---- WebP ----

/// VP8X flag bits for what is dropped: ICC profile, Exif and XMP. The alpha and animation bits
/// describe the picture and stay.
const VP8X_METADATA_FLAGS: u8 = 0x20 | 0x08 | 0x04;

/// The chunks that draw the picture.
fn webp_kept(fourcc: &[u8]) -> bool {
    matches!(
        fourcc,
        b"VP8 " | b"VP8L" | b"VP8X" | b"ALPH" | b"ANIM" | b"ANMF"
    )
}

/// An animation frame is a 16-byte header and then chunks of its own. Only picture chunks may
/// be inside, so a frame cannot carry metadata past the filter.
fn webp_frame_is_clean(data: &[u8]) -> Result<(), ImageError> {
    let mut i = 16;
    if data.len() < i {
        return Err(ImageError::Malformed);
    }
    while i < data.len() {
        let head = data.get(i..i + 8).ok_or(ImageError::Malformed)?;
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if !matches!(&head[0..4], b"ALPH" | b"VP8 " | b"VP8L") {
            return Err(ImageError::Unsupported);
        }
        i = i
            .checked_add(8 + size + (size & 1))
            .ok_or(ImageError::Malformed)?;
        if i > data.len() {
            return Err(ImageError::Malformed);
        }
    }
    Ok(())
}

fn webp(bytes: &[u8]) -> Result<Vec<u8>, ImageError> {
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let end = riff_size.checked_add(8).ok_or(ImageError::Malformed)?;
    if riff_size < 4 || end > bytes.len() {
        return Err(ImageError::Malformed);
    }
    let body = &bytes[12..end]; // after "WEBP"; anything past the RIFF size is dropped
    let mut chunks: Vec<u8> = Vec::with_capacity(body.len());
    let mut has_picture = false;
    let mut i = 0;
    while i < body.len() {
        let head = body.get(i..i + 8).ok_or(ImageError::Malformed)?;
        let fourcc = &head[0..4];
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let data_end = (i + 8).checked_add(size).ok_or(ImageError::Malformed)?;
        let next = data_end + (size & 1);
        if next > body.len() {
            return Err(ImageError::Malformed);
        }
        let data = &body[i + 8..data_end];
        if webp_kept(fourcc) {
            let mut data = data.to_vec();
            match fourcc {
                b"VP8X" => {
                    if data.len() < 10 {
                        return Err(ImageError::Malformed);
                    }
                    data[0] &= !VP8X_METADATA_FLAGS;
                }
                b"ANMF" => webp_frame_is_clean(&data)?,
                b"VP8 " | b"VP8L" => has_picture = true,
                _ => {}
            }
            if fourcc == b"ANMF" {
                has_picture = true;
            }
            chunks.extend_from_slice(fourcc);
            chunks.extend_from_slice(&(data.len() as u32).to_le_bytes());
            chunks.extend_from_slice(&data);
            if data.len() & 1 == 1 {
                chunks.push(0);
            }
        }
        i = next;
    }
    if !has_picture {
        return Err(ImageError::Malformed);
    }
    let mut out = Vec::with_capacity(12 + chunks.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((chunks.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&chunks);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = (data.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(data);
        c.extend_from_slice(&[0, 0, 0, 0]); // CRC: this file is never decoded
        c
    }

    #[test]
    fn a_png_that_ends_early_or_starts_wrong_is_refused() {
        let mut p = PNG_SIGNATURE.to_vec();
        p.extend(png_chunk(b"IDAT", b"x")); // IHDR is not first
        p.extend(png_chunk(b"IEND", b""));
        assert_eq!(clean(&p).unwrap_err(), ImageError::Malformed);
        let mut p = PNG_SIGNATURE.to_vec();
        p.extend(png_chunk(b"IHDR", &[0; 13]));
        assert_eq!(clean(&p).unwrap_err(), ImageError::Malformed); // no IEND
        let mut p = PNG_SIGNATURE.to_vec();
        p.extend_from_slice(&[0x7f, 0xff, 0xff, 0xff]);
        p.extend_from_slice(b"IHDR");
        assert_eq!(clean(&p).unwrap_err(), ImageError::Malformed); // length past the end
    }

    #[test]
    fn a_format_that_is_not_listed_is_refused() {
        assert_eq!(clean(b"%PDF-1.7").unwrap_err(), ImageError::NotAnImage);
        assert_eq!(clean(b"BM\x00\x00").unwrap_err(), ImageError::NotAnImage);
        assert_eq!(clean(b"").unwrap_err(), ImageError::NotAnImage);
        // TIFF carries Exif in its own structure; it is not on the list.
        assert_eq!(
            clean(b"II*\x00\x08\x00\x00\x00").unwrap_err(),
            ImageError::NotAnImage
        );
    }

    #[test]
    fn a_gif_with_a_plain_text_extension_is_refused_not_rewritten() {
        let mut g = b"GIF89a".to_vec();
        g.extend_from_slice(&[1, 0, 1, 0, 0, 0, 0]);
        g.extend_from_slice(&[0x21, 0x01, 0x00]); // plain text, no sub-blocks
        g.push(0x3b);
        assert_eq!(clean(&g).unwrap_err(), ImageError::Unsupported);
    }

    #[test]
    fn a_webp_whose_frame_holds_a_metadata_chunk_is_refused() {
        let mut frame = vec![0u8; 16];
        frame.extend_from_slice(b"EXIF");
        frame.extend_from_slice(&1u32.to_le_bytes());
        frame.extend_from_slice(&[0, 0]);
        let mut chunks = b"ANMF".to_vec();
        chunks.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        chunks.extend_from_slice(&frame);
        let mut w = b"RIFF".to_vec();
        w.extend_from_slice(&((chunks.len() + 4) as u32).to_le_bytes());
        w.extend_from_slice(b"WEBP");
        w.extend_from_slice(&chunks);
        assert_eq!(clean(&w).unwrap_err(), ImageError::Unsupported);
    }

    #[test]
    fn garbage_never_panics() {
        // Every prefix of a few shapes, and bytes that lie about their lengths.
        let seeds: [&[u8]; 4] = [
            &[
                0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0xff, 0xff, 0xff, b'I', b'H',
            ],
            b"GIF89a\x01\x00\x01\x00\xf7\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x80",
            b"RIFF\xff\xff\xff\xffWEBPVP8X\xff\xff\xff\xff",
            b"RIFF\x0c\x00\x00\x00WEBPVP8 \x01\x00\x00\x00",
        ];
        for seed in seeds {
            for n in 0..=seed.len() {
                let _ = clean(&seed[..n]);
            }
        }
    }
}
