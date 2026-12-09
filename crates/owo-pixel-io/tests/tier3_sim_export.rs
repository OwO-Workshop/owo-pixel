use owo_pixel_core::{CanvasSize, ColorMode, Document, Palette, PixelValue, Rgba8, TagDirection};
use owo_pixel_io::{
    AsepriteJsonOptions, ClutExportOptions, GifExportOptions, GifLoopCount, OwoBuddyOptions,
    SpriteSheetLayout, SpriteSlice, SpriteSliceKey, encode_aseprite_json, encode_frame_png,
    encode_gif, encode_owo_buddy_json, encode_owo_engine_clut,
};

fn hex32(digest: [u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[test]
fn deterministic_cross_platform_export_blake3_digests() {
    // 1. Canonical 64x64 4-bit CLUT texture with toroidal wrap
    let mut clut_doc = Document::new(CanvasSize::new(64, 64).expect("64x64"), ColorMode::Indexed4)
        .expect("clut doc");
    clut_doc.set_wrap(true, true);
    let mut pal_entries = vec![Rgba8::TRANSPARENT; 16];
    for (i, slot) in pal_entries.iter_mut().enumerate().skip(1) {
        *slot = Rgba8::new(
            ((i * 19) & 0xFF) as u8,
            ((i * 41) & 0xFF) as u8,
            ((i * 73) & 0xFF) as u8,
            255,
        );
    }
    clut_doc
        .set_palette(Palette::new(ColorMode::Indexed4, pal_entries, Some(0)).expect("pal"))
        .expect("set pal");
    let cl = clut_doc.root_layers()[0];
    let cf0 = clut_doc.frame_id(0).expect("cf0");
    for y in 0..64i32 {
        for x in 0..64i32 {
            let idx = (((x * 3 + y * 5) as u8) & 0x0F).max(1);
            clut_doc
                .set_pixel(cl, cf0, x, y, PixelValue::Index(idx))
                .expect("px");
        }
    }

    let clut_a = encode_owo_engine_clut(&clut_doc, &ClutExportOptions::default()).expect("clut a");
    let clut_b = encode_owo_engine_clut(&clut_doc, &ClutExportOptions::default()).expect("clut b");
    assert_eq!(clut_a, clut_b);

    let png_a = encode_frame_png(&clut_doc, 0).expect("png a");
    let png_b = encode_frame_png(&clut_doc, 0).expect("png b");
    assert_eq!(png_a, png_b);
    assert_eq!(png_a, clut_a.texture_png);

    // 2. Canonical 16x16 32-frame 2-color OwO Buddy (also drives GIF + Aseprite JSON)
    let mut buddy =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed4).expect("buddy");
    buddy
        .set_palette(
            Palette::new(
                ColorMode::Indexed4,
                vec![
                    Rgba8::TRANSPARENT,
                    Rgba8::new(0xFF, 0x6A, 0x5C, 255),
                    Rgba8::WHITE,
                ],
                Some(0),
            )
            .expect("pal"),
        )
        .expect("set pal");
    buddy.set_frame_duration(0, 125).expect("d0");
    let bl = buddy.root_layers()[0];
    for i in 0..32usize {
        let fid = if i == 0 {
            buddy.frame_id(0).expect("f0")
        } else {
            buddy.add_frame(125).expect("add frame")
        };
        let x = (i % 12 + 2) as i32;
        let y = (i / 8 + 4) as i32;
        buddy
            .set_pixel(bl, fid, x, y, PixelValue::Index(1))
            .expect("p1");
        buddy
            .set_pixel(bl, fid, 7, 7, PixelValue::Index(2))
            .expect("p2");
    }
    buddy
        .add_tag("typing", 0, 7, TagDirection::Forward)
        .expect("t0");
    buddy
        .add_tag("idle", 8, 15, TagDirection::Forward)
        .expect("t1");
    buddy
        .add_tag("thinking", 16, 23, TagDirection::PingPong)
        .expect("t2");
    buddy
        .add_tag("alarmed", 24, 31, TagDirection::Reverse)
        .expect("t3");

    let gif_opts = GifExportOptions {
        tag_name: Some(String::from("thinking")),
        loop_count: GifLoopCount::Infinite,
    };
    let gif_a = encode_gif(&buddy, &gif_opts).expect("gif a");
    let gif_b = encode_gif(&buddy, &gif_opts).expect("gif b");
    assert_eq!(gif_a, gif_b);

    let ase_opts = AsepriteJsonOptions {
        image_name: String::from("pincer.png"),
        sheet_name: String::from("pincer"),
        layout: SpriteSheetLayout::Grid { columns: 8 },
        slices: vec![SpriteSlice {
            name: String::from("body"),
            color: String::from("#ff6a5cff"),
            keys: vec![SpriteSliceKey {
                frame: 0,
                x: 2,
                y: 2,
                w: 12,
                h: 12,
                pivot: Some((8, 14)),
            }],
        }],
    };
    let (ase_a, _) = encode_aseprite_json(&buddy, &ase_opts).expect("ase a");
    let (ase_b, _) = encode_aseprite_json(&buddy, &ase_opts).expect("ase b");
    assert_eq!(ase_a, ase_b);

    let (buddy_json_a, _) =
        encode_owo_buddy_json(&buddy, &OwoBuddyOptions::default()).expect("buddy json a");
    let (buddy_json_b, _) =
        encode_owo_buddy_json(&buddy, &OwoBuddyOptions::default()).expect("buddy json b");
    assert_eq!(buddy_json_a, buddy_json_b);

    let png_hash = hex32(*blake3::hash(&png_a).as_bytes());
    let gif_hash = hex32(*blake3::hash(&gif_a).as_bytes());
    let ase_hash = hex32(*blake3::hash(ase_a.as_bytes()).as_bytes());
    let buddy_hash = hex32(*blake3::hash(buddy_json_a.as_bytes()).as_bytes());
    let lut_hash = hex32(clut_a.palette_lut_blake3);
    let clut_json_hash = hex32(*blake3::hash(clut_a.metadata_json.as_bytes()).as_bytes());

    println!("EXPORT_PNG_BLAKE3={png_hash}");
    println!("EXPORT_GIF_BLAKE3={gif_hash}");
    println!("EXPORT_ASEPRITE_JSON_BLAKE3={ase_hash}");
    println!("EXPORT_BUDDY_JSON_BLAKE3={buddy_hash}");
    println!("EXPORT_CLUT_LUT_BLAKE3={lut_hash}");
    println!("EXPORT_CLUT_JSON_BLAKE3={clut_json_hash}");

    assert_eq!(
        png_hash,
        "6e31a2cbe03eb5d945a36053479963b4e1da639bf017944604242b21efb23723"
    );
    assert_eq!(
        gif_hash,
        "0ac1749df751c3b8a69882e5f96fb06045ae5fa6392362ab964798649f0d1ad8"
    );
    assert_eq!(
        ase_hash,
        "8a21cee56743c0e15ed8079b36286d109640911bc8cedbc46f9cb4936220b11e"
    );
    assert_eq!(
        buddy_hash,
        "ef73fa2974362dd91e7aa44f196bcafa5db2265dc6d8449c8360a02a81c9bd8f"
    );
    assert_eq!(
        lut_hash,
        "b1af4693b362696440ae2eb8ccaa3ff700f659778f52cce4bdfd3b63e560495a"
    );
    assert_eq!(
        clut_json_hash,
        "163b75d8df07207137813b8cd3f1eb5c54cf04c6aef93c256e7ec92e55d223d1"
    );
}
