//! Every picture the server keeps is cleaned first (`image_clean`). The JPEG here is a real photo
//! from an Apple iPhone 5 with a GPS position (`tests/photos/SOURCE.md` names where it came from
//! and on what terms). The PNG, GIF and WebP pictures are tiny ones that real encoders wrote
//! (Pillow 13.0.0 and libwebp, 22 December 2026); metadata is put around them using the real
//! phone's own Exif block, because no real GPS-tagged file in those formats was found.

use fathom_server::image_clean::{clean, ImageError, ImageKind};

fn photo() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/photos/apple-iphone-5-gps.jpg"
    ))
    .expect("the committed phone photo")
}

/// When `FATHOM_PHOTO_OUT` names a folder, what was kept is written there, so a real decoder can
/// be pointed at it.
fn keep_for_a_decoder(name: &str, bytes: &[u8]) {
    if let Ok(dir) = std::env::var("FATHOM_PHOTO_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(name), bytes).expect("write");
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// The Exif block of a JPEG: the TIFF structure inside its APP1 segment.
fn exif_of(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut i = 2;
    while i + 4 <= jpeg.len() && jpeg[i] == 0xff {
        let marker = jpeg[i + 1];
        if marker == 0xda {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
        let body = &jpeg[i + 4..i + 2 + len];
        if marker == 0xe1 && body.starts_with(b"Exif\0\0") {
            return Some(body[6..].to_vec());
        }
        i += 2 + len;
    }
    None
}

/// True when the TIFF's first directory points at a GPS directory (tag 0x8825).
fn has_gps_directory(tiff: &[u8]) -> bool {
    let big = tiff.starts_with(b"MM");
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = tiff.get(at..at + 4)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    let Some(first) = u32_at(4) else { return false };
    let first = first as usize;
    let Some(count) = u16_at(first) else {
        return false;
    };
    (0..usize::from(count)).any(|n| u16_at(first + 2 + n * 12) == Some(0x8825))
}

/// Every segment marker of a JPEG up to its scan.
fn jpeg_markers(jpeg: &[u8]) -> Vec<u8> {
    let mut found = Vec::new();
    let mut i = 2;
    while i + 4 <= jpeg.len() && jpeg[i] == 0xff {
        let marker = jpeg[i + 1];
        found.push(marker);
        if marker == 0xda {
            break;
        }
        i += 2 + usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
    }
    found
}

/// From the scan's marker to the end, found by walking the segments (a phone's Exif can hold a
/// whole thumbnail JPEG, with a scan marker of its own, so a byte search would find the wrong one).
fn scan_data(jpeg: &[u8]) -> &[u8] {
    let mut i = 2;
    while jpeg[i] == 0xff && jpeg[i + 1] != 0xda {
        i += 2 + usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
    }
    &jpeg[i..]
}

#[test]
fn a_real_phone_photo_loses_its_location_and_keeps_its_picture() {
    let before = photo();
    let exif = exif_of(&before).expect("the phone's photo carries Exif");
    assert!(
        has_gps_directory(&exif),
        "the phone's photo carries a GPS position"
    );

    let cleaned = clean(&before).expect("a real phone photo is accepted");
    assert_eq!(cleaned.kind, ImageKind::Jpeg);
    let after = cleaned.bytes;

    assert!(exif_of(&after).is_none(), "no Exif block is left");
    assert!(!contains(&after, b"Exif"), "not even the word");
    assert!(
        !contains(&after, &exif[..64]),
        "none of the phone's Exif bytes remain"
    );
    for marker in jpeg_markers(&after) {
        assert!(
            !(0xe1..=0xef).contains(&marker) && marker != 0xfe,
            "a metadata segment {marker:#x} survived"
        );
    }
    assert!(after.len() < before.len());
    assert_eq!(&after[..2], [0xff, 0xd8]);
    assert_eq!(&after[after.len() - 2..], [0xff, 0xd9]);
    // The picture itself is the same bytes: the scan, and the tables before it.
    assert!(scan_data(&before).starts_with(scan_data(&after)));
}

/// Real photos tried from outside the repository, when `FATHOM_PHOTO_DIR` names a folder of them.
#[test]
fn any_phone_photos_in_the_named_folder_are_cleaned() {
    let Ok(dir) = std::env::var("FATHOM_PHOTO_DIR") else {
        return;
    };
    let mut tried = 0;
    for entry in std::fs::read_dir(dir).expect("the folder") {
        let path = entry.expect("an entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("jpg") {
            continue;
        }
        let before = std::fs::read(&path).expect("a photo");
        let cleaned = clean(&before).unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
        assert!(exif_of(&cleaned.bytes).is_none(), "{}", path.display());
        keep_for_a_decoder(
            &format!("clean-{}", path.file_name().unwrap().to_string_lossy()),
            &cleaned.bytes,
        );
        assert!(
            jpeg_markers(&cleaned.bytes)
                .iter()
                .all(|m| !(0xe1..=0xef).contains(m) && *m != 0xfe),
            "{}",
            path.display()
        );
        tried += 1;
    }
    eprintln!("cleaned {tried} photos");
}

// ---- tiny pictures that real encoders wrote ----

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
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

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = (data.len() as u32).to_be_bytes().to_vec();
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    c.extend_from_slice(&body);
    c.extend_from_slice(&crc32(&body).to_be_bytes());
    c
}

fn png_chunks(png: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    let mut i = 8;
    while i + 8 <= png.len() {
        let len = u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]) as usize;
        names.push(String::from_utf8_lossy(&png[i + 4..i + 8]).into_owned());
        i += 12 + len;
    }
    names
}

#[test]
fn a_png_keeps_its_picture_and_loses_exif_and_text() {
    let exif = exif_of(&photo()).unwrap();
    let mut p = unhex("89504e470d0a1a0a").to_vec();
    p.extend(png_chunk(b"IHDR", &unhex("00000001000000010800000000")));
    p.extend(png_chunk(b"eXIf", &exif));
    p.extend(png_chunk(b"tEXt", b"GPS Latitude\x0041 51 10.8 N"));
    p.extend(png_chunk(
        b"iTXt",
        b"XML:com.adobe.xmp\0\0\0\0\0<x:xmpmeta>home</x:xmpmeta>",
    ));
    p.extend(png_chunk(
        b"zTXt",
        b"Comment\0\0x\x9c\x03\x00\x00\x00\x00\x01",
    ));
    p.extend(png_chunk(b"tIME", &[0x07, 0xea, 12, 22, 10, 30, 0]));
    p.extend(png_chunk(
        b"iCCP",
        b"profile\0\0x\x9c\x03\x00\x00\x00\x00\x01",
    ));
    p.extend(png_chunk(b"pHYs", &[0, 0, 0x0e, 0xc4, 0, 0, 0x0e, 0xc4, 1]));
    p.extend(png_chunk(b"IDAT", &unhex("7801010200fdff000000020001")));
    p.extend(png_chunk(b"IEND", b""));
    p.extend_from_slice(b"trailing GPS Latitude");

    let cleaned = clean(&p).expect("a PNG is accepted");
    assert_eq!(cleaned.kind, ImageKind::Png);
    keep_for_a_decoder("clean.png", &cleaned.bytes);
    assert_eq!(png_chunks(&cleaned.bytes), ["IHDR", "pHYs", "IDAT", "IEND"]);
    assert!(!contains(&cleaned.bytes, &exif[..64]));
    assert!(!contains(&cleaned.bytes, b"GPS"));
    assert!(!contains(&cleaned.bytes, b"xmpmeta"));
    // The kept chunks are byte for byte what came in.
    assert!(contains(
        &cleaned.bytes,
        &png_chunk(b"IDAT", &unhex("7801010200fdff000000020001"))
    ));
}

fn gif_with_metadata(exif: &[u8]) -> Vec<u8> {
    // A GIF89a that Pillow wrote (1 by 1, graphic control, one image), with a comment, an XMP
    // application extension and a loop extension added between its parts.
    let mut g = unhex(
        "474946383961010001008000 00ffffff 000000"
            .replace(' ', "")
            .as_str(),
    );
    g.extend(unhex("21f9040100000000"));
    g.extend([0x21, 0xfe, 14]);
    g.extend(b"lat 41.85 long");
    g.extend([0, 0x21, 0xff, 11]);
    g.extend(b"XMP DataXMP");
    g.extend([exif.len().min(255) as u8]);
    g.extend(&exif[..exif.len().min(255)]);
    g.extend([0, 0x21, 0xff, 11]);
    g.extend(b"NETSCAPE2.0");
    g.extend([3, 1, 0, 0, 0]);
    g.extend(unhex("2c00000000010001000002024401003b"));
    g
}

#[test]
fn a_gif_keeps_its_picture_and_its_loop_and_loses_comments_and_xmp() {
    let exif = exif_of(&photo()).unwrap();
    let g = gif_with_metadata(&exif);
    let cleaned = clean(&g).expect("a GIF is accepted");
    assert_eq!(cleaned.kind, ImageKind::Gif);
    keep_for_a_decoder("clean.gif", &cleaned.bytes);
    assert!(!contains(&cleaned.bytes, b"lat 41.85"));
    assert!(!contains(&cleaned.bytes, b"XMP Data"));
    assert!(!contains(&cleaned.bytes, &exif[..32]));
    assert!(contains(&cleaned.bytes, b"NETSCAPE2.0"));
    assert!(contains(&cleaned.bytes, &unhex("21f9040100000000")));
    assert_eq!(*cleaned.bytes.last().unwrap(), 0x3b);
}

fn riff_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = kind.to_vec();
    c.extend_from_slice(&(data.len() as u32).to_le_bytes());
    c.extend_from_slice(data);
    if data.len() % 2 == 1 {
        c.push(0);
    }
    c
}

fn webp_with_metadata(exif: &[u8]) -> Vec<u8> {
    // The picture chunk is libwebp's lossless encoding of one pixel; around it, the extended
    // layout (VP8X) with the phone's Exif, an XMP packet and an ICC profile.
    let vp8l = unhex("2f00000000075081540820000a9afec78888fe07");
    let mut vp8x = vec![0x20 | 0x08 | 0x04]; // ICC, Exif and XMP flags set
    vp8x.extend([0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut chunks = riff_chunk(b"VP8X", &vp8x);
    chunks.extend(riff_chunk(b"ICCP", b"profile of a camera"));
    chunks.extend(riff_chunk(b"VP8L", &vp8l));
    chunks.extend(riff_chunk(b"EXIF", exif));
    chunks.extend(riff_chunk(b"XMP ", b"<x:xmpmeta>home</x:xmpmeta>"));
    let mut w = b"RIFF".to_vec();
    w.extend_from_slice(&((chunks.len() + 4) as u32).to_le_bytes());
    w.extend_from_slice(b"WEBP");
    w.extend(chunks);
    w
}

#[test]
fn a_webp_keeps_its_picture_and_loses_exif_xmp_and_icc_and_their_flags() {
    let exif = exif_of(&photo()).unwrap();
    let w = webp_with_metadata(&exif);
    let cleaned = clean(&w).expect("a WebP is accepted");
    assert_eq!(cleaned.kind, ImageKind::Webp);
    let out = cleaned.bytes;
    keep_for_a_decoder("clean.webp", &out);
    assert!(!contains(&out, b"EXIF") && !contains(&out, b"XMP ") && !contains(&out, b"ICCP"));
    assert!(!contains(&out, &exif[..64]));
    assert!(contains(
        &out,
        &unhex("2f00000000075081540820000a9afec78888fe07")
    ));
    // The flags that said "Exif", "XMP" and "ICC" are cleared, and the sizes still add up.
    let vp8x = out.windows(4).position(|w| w == b"VP8X").unwrap();
    assert_eq!(out[vp8x + 8] & (0x20 | 0x08 | 0x04), 0);
    let riff = u32::from_le_bytes([out[4], out[5], out[6], out[7]]) as usize;
    assert_eq!(riff + 8, out.len());
}

#[test]
fn what_is_not_a_listed_picture_or_is_cut_short_is_refused() {
    assert_eq!(clean(b"%PDF-1.7\n").unwrap_err(), ImageError::NotAnImage);
    assert_eq!(
        clean(b"II*\0\x08\0\0\0").unwrap_err(),
        ImageError::NotAnImage
    );
    let p = photo();
    assert!(
        clean(&p[..p.len() / 2]).is_err(),
        "a photo cut in half is not kept"
    );
}
