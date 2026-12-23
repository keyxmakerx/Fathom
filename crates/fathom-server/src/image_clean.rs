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
//!   anything after the end marker are removed; a bare Adobe APP14 stays, because without it an
//!   RGB file is read as YCbCr and its colours turn).
//! - **Orientation** is the one piece of Exif that is kept, rebuilt as a 26-byte block holding that
//!   tag alone ([`minimal_exif`]), in a JPEG's APP1, a PNG's eXIf and a WebP's EXIF. Without it a
//!   phone's photo that was taken sideways is shown sideways. Exif orientation: CIPA DC-008, tag
//!   0x0112, values 1 to 8 (1 is upright and is not written).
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
//!   extensions (rewritten to their four defined bytes), and the NETSCAPE2.0 or ANIMEXTS1.0 loop
//!   extension (rewritten to its loop count alone). Comment, plain-text and every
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

/// The Exif Orientation (1 to 8) a TIFF structure gives in its first directory, if it gives one.
fn exif_orientation(tiff: &[u8]) -> Option<u16> {
    let big = match tiff.get(0..4)? {
        b"MM\0*" => true,
        b"II*\0" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let first = {
        let b: [u8; 4] = tiff.get(4..8)?.try_into().ok()?;
        (if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        }) as usize
    };
    let count = usize::from(u16_at(first)?);
    for n in 0..count {
        let at = first.checked_add(2)?.checked_add(n.checked_mul(12)?)?;
        // Tag, then type 3 (SHORT) and a count of 1, then the value in the first two bytes.
        if u16_at(at)? == 0x0112 && u16_at(at + 2)? == 3 {
            let value = u16_at(at + 8)?;
            return (1..=8).contains(&value).then_some(value);
        }
    }
    None
}

/// A TIFF structure that holds the Orientation tag and nothing else, for a picture that needs
/// turning; `None` when the input names no orientation, or names the upright one (1), which is
/// what a picture without the tag already means. 26 bytes, big-endian: the header, one directory
/// of one entry, no next directory.
pub fn minimal_exif(tiff: &[u8]) -> Option<Vec<u8>> {
    let orientation = exif_orientation(tiff).filter(|o| *o != 1)?;
    let mut out = b"MM\0*".to_vec();
    out.extend_from_slice(&[0, 0, 0, 8]); // the directory follows the header
    out.extend_from_slice(&[0, 1]); // one entry
    out.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1]); // Orientation, SHORT, count 1
    out.extend_from_slice(&orientation.to_be_bytes());
    out.extend_from_slice(&[0, 0]); // the value field's padding
    out.extend_from_slice(&[0, 0, 0, 0]); // no next directory
    Some(out)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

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

// ---- What a file really is ----

/// True when the text is an SVG document: after a byte-order mark, white space, an XML
/// declaration, comments and a doctype, the root element is `<svg`. An SVG carries metadata (RDF
/// and XMP blocks, comments, editor data) and can carry script and outside references, and it is
/// text, so it would otherwise be kept as a text file untouched. It is refused, not rewritten.
pub fn looks_like_svg(text: &str) -> bool {
    // Compared as bytes: a prefix test on `&str` indexes by byte, and text is any UTF-8.
    fn starts_with_ci(text: &str, prefix: &str) -> bool {
        text.as_bytes()
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
    }
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return false;
            };
            rest = after[end + 2..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return false;
            };
            rest = after[end + 3..].trim_start();
        } else if starts_with_ci(rest, "<!doctype") {
            // A doctype may hold an internal subset in brackets; skip to its closing `>`.
            let mut depth = 0usize;
            let mut end = None;
            for (n, c) in rest.char_indices() {
                match c {
                    '[' => depth += 1,
                    ']' => depth = depth.saturating_sub(1),
                    '>' if depth == 0 => {
                        end = Some(n);
                        break;
                    }
                    _ => {}
                }
            }
            let Some(end) = end else { return false };
            rest = rest[end + 1..].trim_start();
        } else {
            break;
        }
    }
    starts_with_ci(rest, "<svg")
}

/// True when a file that starts like a PDF has a whole picture inside its first kilobyte: a
/// picture with a PDF header put in front of it, which would be kept as a PDF with its metadata.
/// A real PDF has pictures in it too, but never one that starts that early and parses whole.
pub fn picture_hiding_behind_a_pdf_header(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"%PDF-") {
        return false;
    }
    let window = &bytes[..bytes.len().min(1024)];
    (1..window.len()).any(|at| {
        let tail = &bytes[at..];
        let magic = tail.starts_with(&[0xff, 0xd8, 0xff])
            || tail.starts_with(&PNG_SIGNATURE)
            || tail.starts_with(b"GIF87a")
            || tail.starts_with(b"GIF89a")
            || (tail.len() >= 12 && &tail[0..4] == b"RIFF" && &tail[8..12] == b"WEBP");
        magic && clean(tail).is_ok()
    })
}

// ---- PNG ----

/// The chunks that draw the picture. Everything else is dropped.
const PNG_KEPT: [&[u8; 4]; 15] = [
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"sBIT", b"bKGD",
    b"hIST", b"pHYs", b"acTL", b"fcTL", b"fdAT",
];

/// The chunks with a fixed size are kept only at that size, so a chunk cannot carry text in its
/// tail. The others (PLTE, IDAT, tRNS, hIST, fdAT) are data of the picture.
fn png_length_is_right(kind: &[u8; 4], len: usize) -> bool {
    match kind {
        b"IHDR" => len == 13,
        b"gAMA" => len == 4,
        b"cHRM" => len == 32,
        b"sRGB" => len == 1,
        b"pHYs" => len == 9,
        b"acTL" => len == 8,
        b"fcTL" => len == 26,
        b"IEND" => len == 0,
        _ => true,
    }
}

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
        let data = &bytes[i + 8..end - 4];
        if &kind == b"eXIf" {
            // Only the orientation, in a block built here.
            if let Some(tiff) = minimal_exif(data) {
                let mut body = b"eXIf".to_vec();
                body.extend_from_slice(&tiff);
                out.extend_from_slice(&(tiff.len() as u32).to_be_bytes());
                out.extend_from_slice(&body);
                out.extend_from_slice(&crc32(&body).to_be_bytes());
            }
        } else if PNG_KEPT.iter().any(|k| **k == kind) && png_length_is_right(&kind, len) {
            out.extend_from_slice(&bytes[i..end]);
        } else if &kind == b"IHDR" {
            return Err(ImageError::Malformed);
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
                match label {
                    0xf9 => {
                        // Graphic control: one sub-block of four bytes. Rewritten to just that,
                        // so a second sub-block cannot carry text.
                        if bytes.get(i + 2) != Some(&4) || end < i + 8 {
                            return Err(ImageError::Malformed);
                        }
                        out.extend_from_slice(&bytes[i..i + 7]);
                        out.push(0);
                    }
                    0xff => {
                        // Application: the first sub-block names it. Only a loop extension is
                        // kept, as its identifier and its loop count (sub-block id 1, 2 bytes).
                        let size = usize::from(*bytes.get(i + 2).ok_or(ImageError::Malformed)?);
                        let id = bytes.get(i + 3..i + 3 + size).unwrap_or(&[]);
                        if size == 11 && (id == b"NETSCAPE2.0" || id == b"ANIMEXTS1.0") {
                            let mut j = i + 3 + size;
                            while j < end {
                                let len = usize::from(bytes[j]);
                                if len == 3 && bytes.get(j + 1) == Some(&1) {
                                    out.extend_from_slice(&bytes[i..i + 3 + size]);
                                    out.extend_from_slice(&bytes[j..j + 4]);
                                    out.push(0);
                                    break;
                                }
                                j += 1 + len;
                            }
                        }
                    }
                    0x01 => return Err(ImageError::Unsupported), // plain text
                    _ => {} // comment (fe) and any extension nobody listed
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
    let mut has_vp8x = false;
    let mut orientation: Option<Vec<u8>> = None;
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
        if &fourcc == b"EXIF" {
            // Some writers put the "Exif\0\0" prefix of a JPEG's block in front of the TIFF.
            let tiff = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
            orientation = minimal_exif(tiff);
        } else if webp_kept(fourcc) {
            let mut data = data.to_vec();
            match fourcc {
                b"VP8X" => {
                    if data.len() < 10 || !chunks.is_empty() {
                        return Err(ImageError::Malformed); // too short, or not the first chunk
                    }
                    data.truncate(10);
                    data[0] &= !VP8X_METADATA_FLAGS;
                    has_vp8x = true;
                }
                b"ANIM" => {
                    if data.len() < 6 {
                        return Err(ImageError::Malformed);
                    }
                    data.truncate(6);
                }
                b"ANMF" => {
                    webp_frame_is_clean(&data)?;
                    has_picture = true;
                }
                b"VP8 " | b"VP8L" => has_picture = true,
                _ => {}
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
    if let Some(tiff) = orientation.filter(|_| has_vp8x) {
        // The orientation goes last, as metadata chunks do, and the layout chunk says so.
        chunks.extend_from_slice(b"EXIF");
        chunks.extend_from_slice(&(tiff.len() as u32).to_le_bytes());
        chunks.extend_from_slice(&tiff);
        // The VP8X chunk is the first chunk: 8 bytes of header, then the flags byte.
        chunks[8] |= 0x08;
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
