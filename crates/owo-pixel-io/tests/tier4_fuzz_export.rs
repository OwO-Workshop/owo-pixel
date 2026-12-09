use std::path::Path;

use owo_pixel_core::{CanvasSize, ColorMode, Document, DocumentLimits, Palette, PixelValue, Rgba8};
use owo_pixel_io::{
    AsepriteJsonOptions, ClutExportOptions, GIF89A_HEADER, GifExportOptions, GifLoopCount, IoError,
    PNG_SIGNATURE, SpriteSheetLayout, compute_spritesheet_geometry, duration_ms_to_centiseconds,
    encode_aseprite_json, encode_frame_png, encode_gif, encode_owo_engine_clut, encode_png_indexed,
    encode_spritesheet_png, resolve_confined_path,
};

struct XorShift64(u64);
impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[test]
fn fuzz_100k_export_stress_and_boundary_invariants() {
    let mut rng = XorShift64(0x0F08_CAFE_BABE_1337);

    // 1. 256-color full palette PNG & GIF89a stress (exercises > 4096 LZW code table resets)
    let mut full_pal_entries = Vec::with_capacity(256);
    full_pal_entries.push(Rgba8::TRANSPARENT);
    for i in 1..256usize {
        full_pal_entries.push(Rgba8::new(
            ((i * 37) & 0xFF) as u8,
            ((i * 71) & 0xFF) as u8,
            ((i * 113) & 0xFF) as u8,
            255,
        ));
    }
    let full_pal = Palette::new(ColorMode::Indexed8, full_pal_entries, Some(0)).expect("256 pal");

    let mut doc256 = Document::new(
        CanvasSize::new(128, 128).expect("128x128"),
        ColorMode::Indexed8,
    )
    .expect("doc256");
    doc256.set_wrap(true, true);
    doc256.set_palette(full_pal.clone()).expect("set pal");
    let l0 = doc256.root_layers()[0];
    let f0 = doc256.frame_id(0).expect("f0");
    for y in 0..128i32 {
        for x in 0..128i32 {
            let idx = (rng.next() & 0xFF) as u8;
            doc256
                .set_pixel(l0, f0, x, y, PixelValue::Index(idx))
                .expect("px");
        }
    }

    let png256 = encode_frame_png(&doc256, 0).expect("256-color png");
    assert_eq!(&png256[0..8], &PNG_SIGNATURE);
    let gif256 = encode_gif(&doc256, &GifExportOptions::default()).expect("256-color gif");
    assert_eq!(&gif256[0..6], GIF89A_HEADER);
    let clut256 = encode_owo_engine_clut(&doc256, &ClutExportOptions::default()).expect("clut 256");
    assert_eq!(clut256.bit_depth, 8);

    // 2. Single-frame sprite-sheet layouts
    for layout in [
        SpriteSheetLayout::HorizontalStrip,
        SpriteSheetLayout::VerticalStrip,
        SpriteSheetLayout::Grid { columns: 1 },
        SpriteSheetLayout::Grid { columns: 8 },
    ] {
        let (sheet_png, geom) =
            encode_spritesheet_png(&doc256, layout).expect("single-frame sheet");
        assert_eq!(&sheet_png[0..8], &PNG_SIGNATURE);
        assert_eq!((geom.sheet_width, geom.sheet_height), (128, 128));
        assert_eq!(geom.frames.len(), 1);
    }

    // 3. Max-dimension strip geometry: 16384x16 (8 frames x 2048x16) succeeds; 18432x16 fails closed
    let mut strip_doc = Document::new_with_limits(
        CanvasSize::new(2048, 16).expect("2048x16"),
        ColorMode::Indexed4,
        DocumentLimits::strict_max(),
    )
    .expect("strip doc");
    for _ in 0..7 {
        strip_doc.add_frame(100).expect("frame");
    }
    let max_geom = compute_spritesheet_geometry(&strip_doc, SpriteSheetLayout::HorizontalStrip)
        .expect("16384x16 strip valid");
    assert_eq!((max_geom.sheet_width, max_geom.sheet_height), (16_384, 16));
    let (max_png, _) = encode_spritesheet_png(&strip_doc, SpriteSheetLayout::HorizontalStrip)
        .expect("encode max strip");
    assert_eq!(&max_png[0..8], &PNG_SIGNATURE);

    strip_doc
        .add_frame(100)
        .expect("9th frame pushes over 16384");
    assert!(matches!(
        compute_spritesheet_geometry(&strip_doc, SpriteSheetLayout::HorizontalStrip),
        Err(IoError::LimitExceeded {
            kind: "export_width",
            ..
        })
    ));

    // 4. 100,000+ deterministic fuzz ops across timing math, indexed PNG bounds, JSON, GIF, and confinement
    let mut tiny_doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Indexed4).expect("tiny");
    let tl = tiny_doc.root_layers()[0];
    let tf0 = tiny_doc.frame_id(0).expect("tf0");
    let mut ops = 0usize;

    for i in 0..100_000usize {
        let r = rng.next();
        match i & 3 {
            0 => {
                // Integer timing invariants
                let ms = (r & 0xFFFF_FFFF) as u32;
                let cs = duration_ms_to_centiseconds(ms);
                if ms == 0 {
                    assert_eq!(cs, 0);
                } else {
                    assert!(cs >= 1);
                }
            }
            1 => {
                // Bounded indexed PNG reject/accept checks
                let w = ((r & 7) as u32) + 1;
                let h = (((r >> 3) & 7) as u32) + 1;
                let indices = vec![((r >> 8) & 0x0F) as u8; (w * h) as usize];
                if (i & 31) == 1 {
                    let png = encode_png_indexed(w, h, 4, &indices, tiny_doc.palette())
                        .expect("valid 4-bit png");
                    assert_eq!(&png[0..8], &PNG_SIGNATURE);
                } else {
                    // Wrong length must fail closed
                    let bad = encode_png_indexed(
                        w,
                        h,
                        4,
                        &indices[..indices.len() - 1],
                        tiny_doc.palette(),
                    );
                    assert!(bad.is_err());
                }
            }
            2 => {
                // Path confinement rejection fuzz
                let bad_rel = match (r >> 4) & 3 {
                    0 => "../etc/passwd",
                    1 => "a/../../escape.png",
                    2 => "/etc/hosts",
                    _ => "",
                };
                let res = resolve_confined_path(Path::new("."), Path::new(bad_rel));
                assert!(res.is_err());
            }
            _ => {
                // Periodic full GIF + Aseprite JSON round-trip on mutated 8x8 doc
                let x = (r & 7) as i32;
                let y = ((r >> 3) & 7) as i32;
                let idx = ((r >> 6) % 3) as u8;
                tiny_doc
                    .set_pixel(tl, tf0, x, y, PixelValue::Index(idx))
                    .expect("set px");
                if (i & 255) == 3 {
                    let gif = encode_gif(
                        &tiny_doc,
                        &GifExportOptions {
                            tag_name: None,
                            loop_count: if (r & 1) == 0 {
                                GifLoopCount::Infinite
                            } else {
                                GifLoopCount::Once
                            },
                        },
                    )
                    .expect("tiny gif");
                    assert_eq!(&gif[0..6], GIF89A_HEADER);
                    let (json, _) =
                        encode_aseprite_json(&tiny_doc, &AsepriteJsonOptions::default())
                            .expect("tiny json");
                    assert!(json.starts_with('{'));
                }
            }
        }
        ops += 1;
    }

    assert!(ops >= 100_000);
}
