use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, LayerKind, Palette, PixelValue, Rgba8, TagDirection,
};
use owo_pixel_io::{AsepriteDecodeLimits, decode_aseprite, encode_aseprite};

fn hex32(digest: [u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[test]
fn deterministic_cross_target_aseprite_blake3_hashes() {
    // 1. Canonical RGBA32 animated sprite with group, blend mode, linked cel, and tags.
    let mut rgba_doc = Document::new(CanvasSize::new(32, 32).unwrap(), ColorMode::Rgba32).unwrap();
    let base = rgba_doc.root_layers()[0];
    let grp = rgba_doc.add_layer("FX", LayerKind::Group, None).unwrap();
    let glow = rgba_doc
        .add_layer("Glow", LayerKind::Image, Some(grp))
        .unwrap();
    rgba_doc.set_layer_blend_mode(glow, BlendMode::Add).unwrap();
    rgba_doc.set_layer_opacity(glow, 200).unwrap();

    let f0 = rgba_doc.frames()[0].id;
    rgba_doc.set_frame_duration(0, 90).unwrap();
    let f1 = rgba_doc.add_frame(110).unwrap();
    let f2 = rgba_doc.add_frame(130).unwrap();

    for y in 4..28i32 {
        for x in 4..28i32 {
            let r = ((x * 9 + y * 5) & 0xFF) as u8;
            let g = ((x * 3 + y * 11) & 0xFF) as u8;
            let b = (((x ^ y) * 13) & 0xFF) as u8;
            rgba_doc
                .set_pixel(base, f0, x, y, PixelValue::Rgba(Rgba8::new(r, g, b, 255)))
                .unwrap();
        }
    }
    rgba_doc.link_cel(base, f0, f1).unwrap();
    rgba_doc
        .set_pixel(
            glow,
            f0,
            16,
            16,
            PixelValue::Rgba(Rgba8::new(255, 220, 40, 200)),
        )
        .unwrap();
    rgba_doc
        .set_pixel(
            glow,
            f2,
            18,
            14,
            PixelValue::Rgba(Rgba8::new(40, 220, 255, 200)),
        )
        .unwrap();
    rgba_doc
        .add_tag("idle", 0, 1, TagDirection::Forward)
        .unwrap();
    rgba_doc
        .add_tag("cast", 0, 2, TagDirection::PingPong)
        .unwrap();

    let rgba_a = encode_aseprite(&rgba_doc).expect("rgba aseprite a");
    let rgba_b = encode_aseprite(&rgba_doc).expect("rgba aseprite b");
    assert_eq!(rgba_a, rgba_b);
    let rgba_dec = decode_aseprite(&rgba_a, &AsepriteDecodeLimits::default()).unwrap();
    assert_eq!(encode_aseprite(&rgba_dec.document).unwrap(), rgba_a);

    // 2. Canonical Indexed8 64x64 CLUT sprite.
    let mut idx8_doc =
        Document::new(CanvasSize::new(64, 64).unwrap(), ColorMode::Indexed8).unwrap();
    let mut entries = vec![Rgba8::TRANSPARENT];
    for i in 1..64usize {
        entries.push(Rgba8::new(
            ((i * 17) & 0xFF) as u8,
            ((i * 31) & 0xFF) as u8,
            ((i * 59) & 0xFF) as u8,
            255,
        ));
    }
    idx8_doc
        .set_palette(Palette::new(ColorMode::Indexed8, entries, Some(0)).unwrap())
        .unwrap();
    let l0 = idx8_doc.root_layers()[0];
    let df0 = idx8_doc.frames()[0].id;
    for y in 0..64i32 {
        for x in 0..64i32 {
            let idx = (((x * 5 + y * 7) % 63) + 1) as u8;
            idx8_doc
                .set_pixel(l0, df0, x, y, PixelValue::Index(idx))
                .unwrap();
        }
    }
    let idx8_a = encode_aseprite(&idx8_doc).expect("idx8 aseprite a");
    let idx8_b = encode_aseprite(&idx8_doc).expect("idx8 aseprite b");
    assert_eq!(idx8_a, idx8_b);

    // 3. Canonical Indexed4 16x16 OwO Buddy sprite.
    let mut idx4_doc =
        Document::new(CanvasSize::new(16, 16).unwrap(), ColorMode::Indexed4).unwrap();
    idx4_doc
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
            .unwrap(),
        )
        .unwrap();
    let bl = idx4_doc.root_layers()[0];
    let bf0 = idx4_doc.frames()[0].id;
    let bf1 = idx4_doc.add_frame(125).unwrap();
    idx4_doc
        .set_pixel(bl, bf0, 4, 4, PixelValue::Index(1))
        .unwrap();
    idx4_doc
        .set_pixel(bl, bf0, 8, 8, PixelValue::Index(2))
        .unwrap();
    idx4_doc.link_cel(bl, bf0, bf1).unwrap();
    idx4_doc
        .add_tag("idle", 0, 1, TagDirection::Forward)
        .unwrap();

    let idx4_a = encode_aseprite(&idx4_doc).expect("idx4 aseprite a");
    let idx4_b = encode_aseprite(&idx4_doc).expect("idx4 aseprite b");
    assert_eq!(idx4_a, idx4_b);

    let rgba_hash = hex32(*blake3::hash(&rgba_a).as_bytes());
    let idx8_hash = hex32(*blake3::hash(&idx8_a).as_bytes());
    let idx4_hash = hex32(*blake3::hash(&idx4_a).as_bytes());

    println!("ASEPRITE_RGBA_BLAKE3={rgba_hash}");
    println!("ASEPRITE_INDEXED8_BLAKE3={idx8_hash}");
    println!("ASEPRITE_INDEXED4_BLAKE3={idx4_hash}");
}
