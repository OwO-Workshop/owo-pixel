use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, DocumentLimits, LayerKind, Palette, PixelValue,
    Rgba8, TagDirection,
};
use owo_pixel_io::{
    AsepriteJsonOptions, ClutExportOptions, GIF89A_HEADER, GifExportOptions, GifLoopCount, IoError,
    OWO_ENGINE_LUT_BYTES, OwoBuddyOptions, PNG_SIGNATURE, SpriteSheetLayout, SpriteSlice,
    SpriteSliceKey, duration_ms_to_centiseconds, encode_aseprite_json, encode_frame_png,
    encode_gif, encode_owo_buddy_json, encode_owo_engine_clut, encode_png_rgba,
    encode_spritesheet_png, validate_owo_buddy,
};

fn parse_png_chunks(bytes: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    assert!(bytes.len() >= 8);
    assert_eq!(&bytes[0..8], &PNG_SIGNATURE);
    let mut pos = 8usize;
    let mut chunks = Vec::new();
    while pos < bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().expect("len")) as usize;
        let kind: [u8; 4] = bytes[pos + 4..pos + 8].try_into().expect("kind");
        let data = bytes[pos + 8..pos + 8 + len].to_vec();
        let stored_crc = u32::from_be_bytes(
            bytes[pos + 8 + len..pos + 12 + len]
                .try_into()
                .expect("crc"),
        );
        // Verify CRC-32 independently.
        let mut crc = 0xFFFF_FFFFu32;
        for &b in kind.iter().chain(data.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        assert_eq!(!crc, stored_crc, "CRC mismatch on chunk {kind:?}");
        chunks.push((kind, data));
        pos += 12 + len;
    }
    chunks
}

struct DecodedGif {
    width: u16,
    height: u16,
    gct: Vec<[u8; 3]>,
    loop_count: Option<u16>,
    frames: Vec<(u16, Option<u8>, Vec<u8>)>,
}

fn decode_gif_lzw(data: &[u8], min_code_size: u8) -> Vec<u8> {
    let clear = 1u16 << min_code_size;
    let eoi = clear + 1;
    let mut code_size = min_code_size + 1;
    let mut bit_pos = 0usize;

    let read_code = |bit_pos: &mut usize, width: u8| -> Option<u16> {
        let mut val = 0u32;
        for i in 0..usize::from(width) {
            let byte_idx = (*bit_pos + i) / 8;
            let bit_idx = (*bit_pos + i) % 8;
            if byte_idx >= data.len() {
                return None;
            }
            if (data[byte_idx] >> bit_idx) & 1 != 0 {
                val |= 1 << i;
            }
        }
        *bit_pos += usize::from(width);
        Some(val as u16)
    };

    let mut dict: Vec<Vec<u8>> = (0..clear).map(|i| vec![i as u8]).collect();
    dict.push(Vec::new()); // clear
    dict.push(Vec::new()); // eoi

    let mut out = Vec::new();
    let mut prev: Option<Vec<u8>> = None;

    while let Some(code) = read_code(&mut bit_pos, code_size) {
        if code == clear {
            dict.truncate(usize::from(eoi) + 1);
            code_size = min_code_size + 1;
            prev = None;
            continue;
        }
        if code == eoi {
            break;
        }
        let entry = if usize::from(code) < dict.len() {
            dict[usize::from(code)].clone()
        } else if usize::from(code) == dict.len() {
            let mut p = prev.clone().expect("valid KwKwK prev");
            p.push(p[0]);
            p
        } else {
            panic!("invalid LZW code {code} >= {}", dict.len());
        };
        out.extend_from_slice(&entry);
        if let Some(mut p) = prev
            && dict.len() < 4096
        {
            p.push(entry[0]);
            dict.push(p);
            if dict.len() == (1usize << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        prev = Some(entry);
    }
    out
}

fn parse_gif(bytes: &[u8]) -> DecodedGif {
    assert_eq!(&bytes[0..6], GIF89A_HEADER);
    let width = u16::from_le_bytes([bytes[6], bytes[7]]);
    let height = u16::from_le_bytes([bytes[8], bytes[9]]);
    let packed = bytes[10];
    assert_eq!(packed & 0x80, 0x80, "expected GCT");
    let gct_count = 1usize << ((packed & 0x07) + 1);
    let mut pos = 13usize;
    let mut gct = Vec::with_capacity(gct_count);
    for _ in 0..gct_count {
        gct.push([bytes[pos], bytes[pos + 1], bytes[pos + 2]]);
        pos += 3;
    }

    let mut loop_count = None;
    let mut frames = Vec::new();
    let mut cur_delay = 0u16;
    let mut cur_trans = None;

    while pos < bytes.len() {
        match bytes[pos] {
            0x21 => {
                let label = bytes[pos + 1];
                pos += 2;
                if label == 0xF9 {
                    assert_eq!(bytes[pos], 4);
                    let gce_packed = bytes[pos + 1];
                    cur_delay = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]);
                    cur_trans = if (gce_packed & 1) != 0 {
                        Some(bytes[pos + 4])
                    } else {
                        None
                    };
                    assert_eq!(bytes[pos + 5], 0);
                    pos += 6;
                } else if label == 0xFF {
                    assert_eq!(bytes[pos], 11);
                    let app_id = &bytes[pos + 1..pos + 12];
                    pos += 12;
                    assert_eq!(app_id, b"NETSCAPE2.0");
                    assert_eq!(bytes[pos], 3);
                    assert_eq!(bytes[pos + 1], 1);
                    loop_count = Some(u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]));
                    assert_eq!(bytes[pos + 4], 0);
                    pos += 5;
                } else {
                    panic!("unexpected extension 0x{label:02x}");
                }
            }
            0x2C => {
                pos += 1;
                let fw = u16::from_le_bytes([bytes[pos + 4], bytes[pos + 5]]);
                let fh = u16::from_le_bytes([bytes[pos + 6], bytes[pos + 7]]);
                assert_eq!(fw, width);
                assert_eq!(fh, height);
                pos += 9;
                let min_code_size = bytes[pos];
                pos += 1;
                let mut lzw_data = Vec::new();
                while bytes[pos] != 0 {
                    let sub_len = usize::from(bytes[pos]);
                    pos += 1;
                    lzw_data.extend_from_slice(&bytes[pos..pos + sub_len]);
                    pos += sub_len;
                }
                pos += 1;
                let decoded = decode_gif_lzw(&lzw_data, min_code_size);
                assert_eq!(decoded.len(), usize::from(width) * usize::from(height));
                frames.push((cur_delay, cur_trans, decoded));
            }
            0x3B => {
                assert_eq!(pos + 1, bytes.len());
                break;
            }
            other => panic!("unexpected GIF sentinel 0x{other:02x}"),
        }
    }

    DecodedGif {
        width,
        height,
        gct,
        loop_count,
        frames,
    }
}

fn build_valid_buddy_doc() -> Document {
    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed4).expect("doc");
    let pal = Palette::new(
        ColorMode::Indexed4,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(0xFF, 0x6A, 0x5C, 255),
            Rgba8::WHITE,
        ],
        Some(0),
    )
    .expect("buddy palette");
    doc.set_palette(pal).expect("set pal");
    doc.set_frame_duration(0, 125).expect("dur 0");
    let layer = doc.root_layers()[0];
    for i in 1..32 {
        doc.add_frame(125).expect("add frame");
        let fid = doc.frame_id(i).expect("fid");
        doc.set_pixel(
            layer,
            fid,
            (i % 16) as i32,
            (i / 16) as i32,
            PixelValue::Index(1),
        )
        .expect("px1");
        doc.set_pixel(layer, fid, 7, 7, PixelValue::Index(2))
            .expect("px2");
    }
    let f0 = doc.frame_id(0).expect("f0");
    doc.set_pixel(layer, f0, 4, 4, PixelValue::Index(1))
        .expect("f0 px1");
    doc.set_pixel(layer, f0, 7, 7, PixelValue::Index(2))
        .expect("f0 px2");
    doc.add_tag("typing", 0, 7, TagDirection::Forward)
        .expect("tag 0");
    doc.add_tag("idle", 8, 15, TagDirection::Forward)
        .expect("tag 1");
    doc.add_tag("thinking", 16, 23, TagDirection::Forward)
        .expect("tag 2");
    doc.add_tag("alarmed", 24, 31, TagDirection::Forward)
        .expect("tag 3");
    doc
}

#[test]
fn deterministic_png_bytes_and_stripped_timestamps_across_modes() {
    for mode in [ColorMode::Indexed4, ColorMode::Indexed8, ColorMode::Rgba32] {
        let mut doc = Document::new(CanvasSize::new(16, 12).expect("size"), mode).expect("doc");
        let layer = doc.root_layers()[0];
        let f0 = doc.frame_id(0).expect("f0");
        match mode {
            ColorMode::Indexed4 | ColorMode::Indexed8 => {
                doc.set_pixel(layer, f0, 1, 2, PixelValue::Index(1))
                    .expect("px1");
                doc.set_pixel(layer, f0, 5, 6, PixelValue::Index(2))
                    .expect("px2");
            }
            ColorMode::Rgba32 => {
                doc.set_pixel(
                    layer,
                    f0,
                    1,
                    2,
                    PixelValue::Rgba(Rgba8::new(255, 80, 40, 255)),
                )
                .expect("px1");
                doc.set_pixel(
                    layer,
                    f0,
                    5,
                    6,
                    PixelValue::Rgba(Rgba8::new(20, 40, 200, 128)),
                )
                .expect("px2");
            }
        }

        let first = encode_frame_png(&doc, 0).expect("encode 1");
        let second = encode_frame_png(&doc, 0).expect("encode 2");
        assert_eq!(first, second, "PNG bytes must be identical across runs");

        let chunks = parse_png_chunks(&first);
        assert_eq!(chunks.first().expect("ihdr").0, *b"IHDR");
        assert_eq!(chunks.last().expect("iend").0, *b"IEND");
        for (kind, _) in &chunks {
            assert_ne!(kind, b"tIME", "timestamps must be stripped");
            assert_ne!(kind, b"tEXt", "no text metadata chunks");
            assert_ne!(kind, b"zTXt");
            assert_ne!(kind, b"iTXt");
        }
        let ihdr = &chunks[0].1;
        // Concatenate IDAT chunks and verify zlib decompression round-trip.
        let mut idat_bytes = Vec::new();
        for (kind, data) in &chunks {
            if kind == b"IDAT" {
                idat_bytes.extend_from_slice(data);
            }
        }
        let decompressed =
            miniz_oxide::inflate::decompress_to_vec_zlib(&idat_bytes).expect("valid zlib IDAT");
        match mode {
            ColorMode::Indexed4 => {
                assert_eq!(ihdr[8], 4);
                assert_eq!(ihdr[9], 3);
                assert!(chunks.iter().any(|(k, _)| k == b"PLTE"));
                assert!(chunks.iter().any(|(k, _)| k == b"tRNS"));
                // 12 rows * (1 filter byte + 8 packed 4-bit bytes) = 108 bytes
                assert_eq!(decompressed.len(), 12 * (1 + 8));
                // Row 2, pixel x=1 -> low nibble of byte 0 after filter byte
                let row2_start = 2 * 9 + 1;
                assert_eq!(decompressed[row2_start] & 0x0F, 1);
            }
            ColorMode::Indexed8 => {
                assert_eq!(ihdr[8], 8);
                assert_eq!(ihdr[9], 3);
                assert!(chunks.iter().any(|(k, _)| k == b"PLTE"));
                assert_eq!(decompressed.len(), 12 * (1 + 16));
                assert_eq!(decompressed[2 * 17 + 1 + 1], 1);
            }
            ColorMode::Rgba32 => {
                assert_eq!(ihdr[8], 8);
                assert_eq!(ihdr[9], 6);
                assert!(!chunks.iter().any(|(k, _)| k == b"PLTE"));
                assert_eq!(decompressed.len(), 12 * (1 + 16 * 4));
                let px_off = 2 * (1 + 64) + 1 + 4;
                assert_eq!(&decompressed[px_off..px_off + 4], &[255, 80, 40, 255]);
            }
        }
    }
}

#[test]
fn gif_centisecond_timing_math_is_pure_integer() {
    assert_eq!(duration_ms_to_centiseconds(0), 0);
    assert_eq!(duration_ms_to_centiseconds(1), 1);
    assert_eq!(duration_ms_to_centiseconds(4), 1);
    assert_eq!(duration_ms_to_centiseconds(5), 1);
    assert_eq!(duration_ms_to_centiseconds(10), 1);
    assert_eq!(duration_ms_to_centiseconds(16), 2);
    assert_eq!(duration_ms_to_centiseconds(80), 8);
    assert_eq!(duration_ms_to_centiseconds(100), 10);
    assert_eq!(duration_ms_to_centiseconds(125), 13);
    assert_eq!(duration_ms_to_centiseconds(655_350), 65_535);
    assert_eq!(duration_ms_to_centiseconds(u32::MAX), u16::MAX);
}

#[test]
fn gif89a_palette_exact_transparent_timing_and_tag_loops() {
    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("size"), ColorMode::Indexed4).expect("doc");
    let pal = Palette::new(
        ColorMode::Indexed4,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(255, 0, 0, 255),
            Rgba8::new(0, 255, 0, 255),
            Rgba8::new(0, 0, 255, 255),
        ],
        Some(0),
    )
    .expect("pal");
    doc.set_palette(pal).expect("set pal");
    doc.set_frame_duration(0, 80).expect("d0");
    let f0 = doc.frame_id(0).expect("f0");
    let f1 = doc.add_frame(125).expect("f1");
    let f2 = doc.add_frame(200).expect("f2");
    let layer = doc.root_layers()[0];
    doc.set_pixel(layer, f0, 0, 0, PixelValue::Index(1))
        .expect("p0");
    doc.set_pixel(layer, f1, 1, 0, PixelValue::Index(2))
        .expect("p1");
    doc.set_pixel(layer, f2, 2, 0, PixelValue::Index(3))
        .expect("p2");
    doc.add_tag("bounce", 0, 2, TagDirection::PingPong)
        .expect("tag");

    let opts = GifExportOptions {
        tag_name: Some(String::from("bounce")),
        loop_count: GifLoopCount::Finite(3),
    };
    let bytes_a = encode_gif(&doc, &opts).expect("gif a");
    let bytes_b = encode_gif(&doc, &opts).expect("gif b");
    assert_eq!(bytes_a, bytes_b);

    let decoded = parse_gif(&bytes_a);
    assert_eq!(decoded.width, 16);
    assert_eq!(decoded.height, 16);
    assert_eq!(decoded.loop_count, Some(3));
    assert_eq!(decoded.gct[1], [255, 0, 0]);
    assert_eq!(decoded.gct[2], [0, 255, 0]);
    assert_eq!(decoded.gct[3], [0, 0, 255]);
    // PingPong over 0..=2 -> [0, 1, 2, 1]
    assert_eq!(decoded.frames.len(), 4);
    assert_eq!(decoded.frames[0].0, 8);
    assert_eq!(decoded.frames[1].0, 13);
    assert_eq!(decoded.frames[2].0, 20);
    assert_eq!(decoded.frames[3].0, 13);
    assert_eq!(decoded.frames[0].1, Some(0));
    assert_eq!(decoded.frames[0].2[0], 1);
    assert_eq!(decoded.frames[1].2[1], 2);
    assert_eq!(decoded.frames[2].2[2], 3);
    assert_eq!(decoded.frames[3].2[1], 2);

    // LoopCount::Once and Finite(0) both omit NETSCAPE2.0 extension.
    for loop_count in [GifLoopCount::Once, GifLoopCount::Finite(0)] {
        let once_bytes = encode_gif(
            &doc,
            &GifExportOptions {
                tag_name: None,
                loop_count,
            },
        )
        .expect("gif once");
        assert_eq!(parse_gif(&once_bytes).loop_count, None);
    }

    // Semi-transparent pixels fail closed in GIF89a.
    let mut semi_doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("semi");
    let sl = semi_doc.root_layers()[0];
    let sf0 = semi_doc.frame_id(0).expect("sf0");
    semi_doc
        .set_pixel(
            sl,
            sf0,
            0,
            0,
            PixelValue::Rgba(Rgba8::new(100, 100, 100, 128)),
        )
        .expect("semi px");
    assert!(matches!(
        encode_gif(&semi_doc, &GifExportOptions::default()),
        Err(IoError::ExportValidation {
            reason: "gif_forbids_semi_transparent_pixels"
        })
    ));

    // 1-color opaque indexed GIF must NOT mark padded index 1 as transparent.
    let mut opaque1 =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Indexed4).expect("opaque1");
    opaque1
        .set_palette(
            Palette::new(
                ColorMode::Indexed4,
                vec![Rgba8::new(40, 80, 120, 255)],
                None,
            )
            .expect("1-color opaque pal"),
        )
        .expect("set pal");
    let ol = opaque1.root_layers()[0];
    let of0 = opaque1.frame_id(0).expect("of0");
    let buf = owo_pixel_core::PixelBuffer::Indexed4(
        owo_pixel_core::Indexed4Buffer::new_filled(8, 8, 0).expect("filled"),
    );
    opaque1.put_cel(ol, of0, 0, 0, buf).expect("put cel");
    let opaque_gif = encode_gif(&opaque1, &GifExportOptions::default()).expect("opaque1 gif");
    assert_eq!(parse_gif(&opaque_gif).frames[0].1, None);

    // GIF pre-allocation cap rejects > MAX_EXPORT_PIXELS total frame pixels before compositing.
    let mut huge_gif = Document::new_with_limits(
        CanvasSize::new(2048, 2048).expect("2048x2048"),
        ColorMode::Indexed4,
        DocumentLimits::strict_max(),
    )
    .expect("huge gif");
    for _ in 0..17 {
        huge_gif.add_frame(100).expect("frame");
    }
    assert!(matches!(
        encode_gif(&huge_gif, &GifExportOptions::default()),
        Err(IoError::LimitExceeded {
            kind: "gif_total_pixels",
            ..
        })
    ));

    // Indexed grid with empty trailing cells and fully opaque palette falls back to RGBA32 PNG.
    opaque1.add_frame(100).expect("f2");
    opaque1.add_frame(100).expect("f3");
    let (grid_png, _) = encode_spritesheet_png(&opaque1, SpriteSheetLayout::Grid { columns: 2 })
        .expect("opaque grid fallback");
    let grid_chunks = parse_png_chunks(&grid_png);
    assert_eq!(
        grid_chunks[0].1[9], 6,
        "must fall back to RGBA8 for empty grid cells"
    );
}

#[test]
fn gif89a_rejects_over_256_unique_rgba_colors() {
    let mut doc =
        Document::new(CanvasSize::new(32, 16).expect("size"), ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    for i in 0..260u16 {
        let x = (i % 32) as i32;
        let y = (i / 32) as i32;
        doc.set_pixel(
            layer,
            f0,
            x,
            y,
            PixelValue::Rgba(Rgba8::new((i & 0xFF) as u8, (i >> 8) as u8, 42, 255)),
        )
        .expect("px");
    }
    let err = encode_gif(&doc, &GifExportOptions::default()).expect_err("must fail > 256 colors");
    assert!(matches!(
        err,
        IoError::ExportValidation {
            reason: "gif_palette_exceeds_256_colors"
        }
    ));
}

#[test]
fn aseprite_json_and_owo_buddy_json_validation() {
    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed8).expect("doc");
    let l2 = doc.add_layer("FX", LayerKind::Image, None).expect("layer");
    doc.set_layer_blend_mode(l2, BlendMode::Subtract)
        .expect("subtract");
    doc.add_frame(150).expect("f1");
    doc.add_tag("walk", 0, 1, TagDirection::Forward)
        .expect("tag");

    let opts = AsepriteJsonOptions {
        image_name: String::from("hero.png"),
        sheet_name: String::from("hero"),
        layout: SpriteSheetLayout::HorizontalStrip,
        slices: vec![SpriteSlice {
            name: String::from("hitbox"),
            color: String::from("#0000ffff"),
            keys: vec![SpriteSliceKey {
                frame: 0,
                x: 2,
                y: 2,
                w: 12,
                h: 12,
                pivot: Some((6, 12)),
            }],
        }],
    };
    let (json1, geom) = encode_aseprite_json(&doc, &opts).expect("aseprite json");
    let (json2, _) = encode_aseprite_json(&doc, &opts).expect("aseprite json 2");
    assert_eq!(json1, json2);
    assert_eq!(geom.sheet_width, 32);
    assert_eq!(geom.sheet_height, 16);
    assert!(json1.contains("\"frameTags\""));
    assert!(json1.contains("\"slices\""));
    assert!(json1.contains("\"hitbox\""));
    assert!(json1.contains("\"subtract\""));

    // Valid OwO Buddy
    let buddy = build_valid_buddy_doc();
    let val = validate_owo_buddy(&buddy).expect("valid buddy");
    assert_eq!(val.signature_hex, "#FF6A5C");
    assert_eq!(val.accent_hex, "#FFFFFF");
    assert_eq!(val.frame_count, 32);

    let (buddy_json, _) =
        encode_owo_buddy_json(&buddy, &OwoBuddyOptions::default()).expect("buddy json");
    assert!(buddy_json.contains("\"logical_grid_size\": 16"));
    assert!(buddy_json.contains("\"max_colors_per_frame\": 2"));
    assert!(buddy_json.contains("\"colorHex\": \"#FF6A5C\""));

    // Invalid: 3 opaque colors on a frame
    let mut bad_buddy = build_valid_buddy_doc();
    bad_buddy
        .set_palette_entry(3, Rgba8::new(0, 255, 0, 255))
        .expect("entry 3");
    let bl = bad_buddy.root_layers()[0];
    let bf0 = bad_buddy.frame_id(0).expect("bf0");
    bad_buddy
        .set_pixel(bl, bf0, 1, 1, PixelValue::Index(3))
        .expect("3rd color");
    assert!(matches!(
        validate_owo_buddy(&bad_buddy),
        Err(IoError::ExportValidation {
            reason: "owo_buddy_exceeds_2_colors_per_frame"
        })
    ));
}

#[test]
fn owo_engine_clut_validation_and_256_entry_lut() {
    let mut doc =
        Document::new(CanvasSize::new(64, 64).expect("64x64"), ColorMode::Indexed4).expect("doc");
    doc.set_wrap(true, true);
    doc.set_palette_entry(1, Rgba8::new(200, 100, 50, 255))
        .expect("p1");
    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    doc.set_pixel(layer, f0, 0, 0, PixelValue::Index(1))
        .expect("px");

    let out = encode_owo_engine_clut(&doc, &ClutExportOptions::default()).expect("valid clut");
    assert_eq!(out.width, 64);
    assert_eq!(out.height, 64);
    assert_eq!(out.bit_depth, 4);
    assert_eq!(out.palette_lut_rgba.len(), OWO_ENGINE_LUT_BYTES);
    assert_eq!(&out.palette_lut_rgba[0..4], &[0, 0, 0, 0]);
    assert_eq!(&out.palette_lut_rgba[4..8], &[200, 100, 50, 255]);
    assert_eq!(&out.palette_lut_rgba[1020..1024], &[0, 0, 0, 0]);
    assert!(
        out.metadata_json
            .contains("\"format\": \"owo-engine-clut\"")
    );
    assert!(out.metadata_json.contains("\"paletteLutEntries\": 256"));

    // Reject missing toroidal wrap
    doc.set_wrap(true, false);
    assert!(matches!(
        encode_owo_engine_clut(&doc, &ClutExportOptions::default()),
        Err(IoError::ExportValidation {
            reason: "clut_requires_toroidal_wrap"
        })
    ));

    // Reject non-64/128 power-of-two size
    let mut bad_dim =
        Document::new(CanvasSize::new(48, 64).expect("48x64"), ColorMode::Indexed8).expect("doc");
    bad_dim.set_wrap(true, true);
    assert!(matches!(
        encode_owo_engine_clut(&bad_dim, &ClutExportOptions::default()),
        Err(IoError::ExportValidation {
            reason: "clut_dimensions_must_be_64_or_128_pot"
        })
    ));

    // Reject Rgba32 mode
    let mut rgba_doc = Document::new(
        CanvasSize::new(128, 128).expect("128x128"),
        ColorMode::Rgba32,
    )
    .expect("doc");
    rgba_doc.set_wrap(true, true);
    assert!(matches!(
        encode_owo_engine_clut(&rgba_doc, &ClutExportOptions::default()),
        Err(IoError::ExportValidation {
            reason: "clut_requires_indexed_color_mode"
        })
    ));

    // Reject invalid PNG RGBA length & zero dimensions
    assert!(matches!(
        encode_png_rgba(0, 8, &[]),
        Err(IoError::ExportValidation {
            reason: "export_dimensions_zero"
        })
    ));
    assert!(matches!(
        encode_png_rgba(8, 8, &[0u8; 4]),
        Err(IoError::ExportValidation {
            reason: "png_rgba_length_mismatch"
        })
    ));

    // Reject sprite-sheet exceeding MAX_EXPORT_SHEET_DIM before allocation
    let mut huge = Document::new_with_limits(
        CanvasSize::new(2048, 16).expect("2048x16"),
        ColorMode::Indexed4,
        DocumentLimits::strict_max(),
    )
    .expect("huge");
    for _ in 0..9 {
        huge.add_frame(100).expect("frame");
    }
    assert!(matches!(
        encode_spritesheet_png(&huge, SpriteSheetLayout::HorizontalStrip),
        Err(IoError::LimitExceeded {
            kind: "export_width",
            ..
        })
    ));
}
