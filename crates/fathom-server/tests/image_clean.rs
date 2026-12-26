//! Every picture the server keeps is cleaned first (`image_clean`). The JPEG here is a real photo
//! from an Apple iPhone 5 with a GPS position (`tests/photos/SOURCE.md` names where it came from
//! and on what terms). The PNG, GIF and WebP pictures are tiny ones that real encoders wrote
//! (Pillow 13.0.0 and libwebp, 22 December 2026); metadata is put around them using the real
//! phone's own Exif block, because no real GPS-tagged file in those formats was found.

use fathom_server::image_clean::{clean, minimal_exif, ImageError, ImageKind};

fn photo() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/photos/apple-iphone-5-gps.jpg"
    ))
    .expect("the committed phone photo")
}

/// When `FATHOM_PHOTO_OUT` names a folder, what was kept is written there, so a real decoder can
/// be pointed at it.
/// What the stored-picture count (`picture_count`) rests on: a picture with metadata counts as
/// such, what cleaning made of it counts as clean, and cleaning that again changes nothing.
fn assert_cleaning_twice_is_cleaning_once(original: &[u8]) {
    use fathom_server::picture_count::{classify, Kind};
    let once = clean(original).expect("accepted").bytes;
    assert_eq!(classify(original), Kind::Metadata);
    assert_eq!(classify(&once), Kind::Clean);
    let twice = clean(&once)
        .expect("a cleaned picture is accepted again")
        .bytes;
    assert_eq!(once, twice, "cleaning twice is cleaning once");
}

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

/// The Orientation value in a TIFF's first directory, if there is one.
fn orientation_of(tiff: &[u8]) -> Option<u16> {
    let big = tiff.starts_with(b"MM");
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(at..at + 2)?.try_into().ok()?;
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
    (0..usize::from(u16_at(first)?)).find_map(|n| {
        (u16_at(first + 2 + n * 12) == Some(0x0112))
            .then(|| u16_at(first + 2 + n * 12 + 8))
            .flatten()
    })
}

/// What a cleaned picture may keep of the Exif: a block of exactly the Orientation, the same as
/// the original's, and no GPS directory.
fn assert_only_the_orientation(original_tiff: &[u8], kept_tiff: &[u8]) {
    assert_eq!(kept_tiff.len(), 26, "the kept block is the minimal one");
    assert_eq!(
        kept_tiff,
        minimal_exif(original_tiff)
            .expect("the original turns")
            .as_slice()
    );
    assert_eq!(orientation_of(kept_tiff), orientation_of(original_tiff));
    assert!(!has_gps_directory(kept_tiff));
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

    // The phone's own sideways-or-not survives, alone; the GPS, the thumbnail and the rest do not.
    assert_eq!(
        orientation_of(&exif),
        Some(3),
        "this photo was taken upside down"
    );
    assert_only_the_orientation(&exif, &exif_of(&after).expect("the orientation is kept"));
    assert!(
        !contains(&after, &exif[..64]),
        "none of the phone's Exif bytes remain"
    );
    assert!(
        jpeg_markers(&after).iter().filter(|m| **m == 0xe1).count() == 1,
        "one APP1, the orientation"
    );
    for marker in jpeg_markers(&after) {
        assert!(
            !((0xe2..=0xef).contains(&marker) && marker != 0xee) && marker != 0xfe,
            "a metadata segment {marker:#x} survived"
        );
    }
    assert!(after.len() < before.len());
    assert_eq!(&after[..2], [0xff, 0xd8]);
    assert_eq!(&after[after.len() - 2..], [0xff, 0xd9]);
    // The picture itself is the same bytes: the scan, and the tables before it.
    assert!(scan_data(&before).starts_with(scan_data(&after)));
    assert_cleaning_twice_is_cleaning_once(&before);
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
        // Whatever turned in the original turns in the copy, and nothing else of the Exif is left.
        match exif_of(&before).filter(|t| minimal_exif(t).is_some()) {
            Some(original) => {
                assert_only_the_orientation(&original, &exif_of(&cleaned.bytes).expect("kept"));
            }
            None => assert!(exif_of(&cleaned.bytes).is_none(), "{}", path.display()),
        }
        keep_for_a_decoder(
            &format!("clean-{}", path.file_name().unwrap().to_string_lossy()),
            &cleaned.bytes,
        );
        assert!(
            jpeg_markers(&cleaned.bytes)
                .iter()
                .all(|m| !((0xe2..=0xef).contains(m) && *m != 0xee) && *m != 0xfe),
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
    assert_eq!(
        png_chunks(&cleaned.bytes),
        ["IHDR", "eXIf", "pHYs", "IDAT", "IEND"]
    );
    // The eXIf that is left holds the orientation alone.
    let at = cleaned.bytes.windows(4).position(|w| w == b"eXIf").unwrap();
    assert_only_the_orientation(&exif, &cleaned.bytes[at + 4..at + 4 + 26]);
    assert!(!contains(&cleaned.bytes, &exif[..64]));
    assert!(!contains(&cleaned.bytes, b"GPS"));
    assert!(!contains(&cleaned.bytes, b"xmpmeta"));
    // The kept chunks are byte for byte what came in.
    assert!(contains(
        &cleaned.bytes,
        &png_chunk(b"IDAT", &unhex("7801010200fdff000000020001"))
    ));
    assert_cleaning_twice_is_cleaning_once(&p);
}

fn gif_with_metadata(exif: &[u8]) -> Vec<u8> {
    // A GIF89a that Pillow wrote (1 by 1, graphic control, one image), with a comment, an XMP
    // application extension and a loop extension added between its parts.
    let mut g = unhex(
        "474946383961010001008000 00ffffff 000000"
            .replace(' ', "")
            .as_str(),
    );
    // A graphic-control extension with a second sub-block of text after its four bytes.
    g.extend(unhex("21f90401000000"));
    g.extend(unhex("06"));
    g.extend(b"hidden");
    g.push(0);
    g.extend([0x21, 0xfe, 14]);
    g.extend(b"lat 41.85 long");
    g.extend([0, 0x21, 0xff, 11]);
    g.extend(b"XMP DataXMP");
    g.extend([exif.len().min(255) as u8]);
    g.extend(&exif[..exif.len().min(255)]);
    g.extend([0, 0x21, 0xff, 11]);
    g.extend(b"NETSCAPE2.0");
    g.extend([3, 1, 0, 0]);
    g.extend([12]);
    g.extend(b"home address");
    g.extend([0]);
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
    // Only the loop count is left of the loop extension, and only the four bytes of the other.
    assert!(contains(
        &cleaned.bytes,
        &[&b"NETSCAPE2.0"[..], &[3, 1, 0, 0, 0]].concat()
    ));
    assert!(!contains(&cleaned.bytes, b"home address") && !contains(&cleaned.bytes, b"hidden"));
    assert!(contains(&cleaned.bytes, &unhex("21f9040100000000")));
    assert_eq!(*cleaned.bytes.last().unwrap(), 0x3b);
    assert_cleaning_twice_is_cleaning_once(&g);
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
    assert!(!contains(&out, b"XMP ") && !contains(&out, b"ICCP"));
    assert!(!contains(&out, &exif[..64]));
    assert!(contains(
        &out,
        &unhex("2f00000000075081540820000a9afec78888fe07")
    ));
    // The orientation is kept in an EXIF chunk of its own, and its flag says so; the ICC and XMP
    // flags are cleared; the sizes still add up.
    let vp8x = out.windows(4).position(|w| w == b"VP8X").unwrap();
    assert_eq!(out[vp8x + 8] & (0x20 | 0x08 | 0x04), 0x08);
    let at = out.windows(4).position(|w| w == b"EXIF").unwrap();
    assert_only_the_orientation(&exif, &out[at + 8..at + 8 + 26]);
    let riff = u32::from_le_bytes([out[4], out[5], out[6], out[7]]) as usize;
    assert_eq!(riff + 8, out.len());
    assert_cleaning_twice_is_cleaning_once(&w);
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

/// A real encoder's RGB JPEG (Pillow 13.0.0, `keep_rgb`, 22 December 2026): its components are
/// R, G, B and a bare Adobe APP14 says so. Without that marker a decoder reads it as YCbCr and
/// the colours turn, so the marker is kept.
const RGB_JPEG_WITH_ADOBE: &str = "ffd8ffee000e41646f626500640000000000ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b0a0b0b0d0e12100d0e110e0b0b1016101113141515150c0f171816141812141514ffc00011080010001003521100471100421100ffc4001f0000010501010101010100000000000000000102030405060708090a0bffc400b5100002010303020403050504040000017d01020300041105122131410613516107227114328191a1082342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a434445464748494a535455565758595a636465666768696a737475767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7f8f9faffda000c03520047004200003f00fcc4afbd6bf3eabf7eebf016b6abf012bf7eab16bf7eebf016b6abffd9";

#[test]
fn an_rgb_jpeg_keeps_the_adobe_marker_that_says_its_components_are_rgb() {
    let before = unhex(RGB_JPEG_WITH_ADOBE);
    let cleaned = clean(&before).expect("accepted");
    keep_for_a_decoder("clean-rgb.jpg", &cleaned.bytes);
    assert!(contains(&cleaned.bytes, b"Adobe"));
    assert!(jpeg_markers(&cleaned.bytes).contains(&0xee));
    // Nothing else was in it to take out, so the file is what came in.
    assert_eq!(cleaned.bytes, before);
    // An Adobe segment with text after it is not the bare one, and goes.
    let mut with_text = before.clone();
    let seg = [
        &[0xff, 0xee, 0x00, 0x1e][..],
        b"Adobe",
        &[0; 7],
        b"owner: A. Person",
    ]
    .concat();
    with_text.splice(2..2 + 16, seg);
    let cleaned = clean(&with_text).expect("accepted");
    assert!(!contains(&cleaned.bytes, b"A. Person"));
}

#[test]
fn an_svg_and_a_picture_behind_a_pdf_header_are_not_kept_as_files() {
    use fathom_server::designs::sniff_file;
    for svg in [
        &b"<svg xmlns=\"http://www.w3.org/2000/svg\"><metadata>home</metadata></svg>"[..],
        b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- made in an editor -->\n<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"x\" [ <!ENTITY a \"b\"> ]>\n<SVG/>",
    ] {
        assert!(sniff_file(svg).is_none(), "{}", String::from_utf8_lossy(svg));
    }
    // Text that merely mentions svg, and other XML, is still text.
    assert!(sniff_file(b"<config><svg-enabled>yes</svg-enabled></config>").is_some());
    assert!(sniff_file(b"the <svg tag is a drawing").is_some());
    // Text with multi-byte characters where a keyword would end is text, and is not a panic.
    for text in [
        "<!doctyp\u{2013}x",
        "<sv\u{e9}g>",
        "<!doc\u{2013}\u{2013}type",
        "\u{2013}",
        "<?xml \u{2013}",
    ] {
        assert!(
            sniff_file(text.as_bytes()).is_some() || text.starts_with("<?xml"),
            "{text}"
        );
    }

    // A phone photo with a PDF header put in front is refused; a PDF with the photo far inside
    // it (as a real PDF holds pictures) is a PDF.
    let photo = photo();
    let polyglot = [&b"%PDF-1.4\n"[..], &photo].concat();
    assert!(sniff_file(&polyglot).is_none());
    let real = [&b"%PDF-1.4\n"[..], &[b'%'; 4000], &photo].concat();
    assert_eq!(
        sniff_file(&real),
        Some(fathom_server::designs::FileMedia::Pdf)
    );
    assert_eq!(
        sniff_file(b"%PDF-1.7\n1 0 obj"),
        Some(fathom_server::designs::FileMedia::Pdf)
    );
}

#[test]
fn an_exif_that_lies_about_its_lengths_gives_no_orientation_and_no_panic() {
    assert!(minimal_exif(b"").is_none());
    assert!(minimal_exif(b"MM\0*\xff\xff\xff\xff").is_none());
    assert!(minimal_exif(b"II*\0\x08\0\0\0\xff\xff").is_none());
    let upright = [
        &b"MM\0*\0\0\0\x08\0\x01"[..],
        &[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 1, 0, 0],
        &[0; 4],
    ]
    .concat();
    assert!(minimal_exif(&upright).is_none(), "upright needs no block");
    let sideways = [
        &b"II*\0\x08\0\0\0\x01\0"[..],
        &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0],
        &[0; 4],
    ]
    .concat();
    assert_eq!(orientation_of(&minimal_exif(&sideways).unwrap()), Some(6));
}

#[test]
fn the_count_tells_a_clean_picture_a_dirty_one_a_refused_one_an_svg_and_the_rest_apart() {
    use fathom_server::picture_count::{classify, Kind};
    let phone = photo();
    assert_eq!(classify(&phone), Kind::Metadata);
    assert_eq!(classify(&clean(&phone).unwrap().bytes), Kind::Clean);
    // The Adobe RGB JPEG from a real encoder has nothing to take out.
    assert_eq!(classify(&unhex(RGB_JPEG_WITH_ADOBE)), Kind::Clean);
    // Looks like a JPEG by its first bytes, but the cleaner refuses it: cut short.
    assert_eq!(classify(&phone[..phone.len() / 2]), Kind::CannotClean);
    assert_eq!(classify(&phone[..3]), Kind::CannotClean);
    // An SVG stored before SVG was refused was text.
    assert_eq!(
        classify(b"<svg xmlns=\"http://www.w3.org/2000/svg\"><metadata>home</metadata></svg>"),
        Kind::SvgText
    );
    assert_eq!(
        classify(b"\xef\xbb\xbf<?xml version=\"1.0\"?><!-- x --><svg/>"),
        Kind::SvgText
    );
    // Text, a PDF, a picture inside a PDF, and empty are not pictures.
    assert_eq!(
        classify(b"hostname core-1\ninterface ge-0/0/0\n"),
        Kind::Other
    );
    assert_eq!(
        classify(b"<config><svg-enabled>yes</svg-enabled></config>"),
        Kind::Other
    );
    assert_eq!(classify(b"%PDF-1.7\n1 0 obj"), Kind::Other);
    assert_eq!(
        classify(&[&b"%PDF-1.4\n"[..], &[b'%'; 4000], &phone].concat()),
        Kind::Other
    );
    assert_eq!(classify(b""), Kind::Other);
    // Never a panic, whatever the bytes.
    for n in [0usize, 1, 2, 3, 8, 12, 100] {
        let _ = classify(&phone[..n.min(phone.len())]);
        let _ = classify(&vec![0xffu8; n]);
    }
}
