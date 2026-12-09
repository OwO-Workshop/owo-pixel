//! Deterministic simulation fixtures (`--features sim`; zero sim symbols in release).

use crate::{
    BlendMode, CanvasSize, ColorMode, Document, LayerKind, PixelValue, Rgba8, TagDirection,
};

/// Build a canonical multi-layer, nested-group, linked-cel, wrapped-canvas document and return
/// the BLAKE3 hash of its composited frames across all three color modes (`Indexed4`, `Indexed8`, `Rgba32`).
///
/// Used by Tier 3 Sim to verify bit-exact native == `wasm32-unknown-unknown` parity.
pub fn multi_layer_parity_hash() -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();

    // 1. Rgba32 multi-layer nested groups with all 6 blend modes, wrap_x/wrap_y, and linked cels.
    let size = CanvasSize::new(32, 32).expect("32x32 is valid");
    let mut doc = Document::new(size, ColorMode::Rgba32).expect("valid rgba32 doc");
    doc.set_wrap(true, true);

    let f0 = doc.frame_id(0).expect("frame 0");
    let f1 = doc.add_frame(80).expect("frame 1");
    let f2 = doc.add_frame(120).expect("frame 2");
    doc.add_tag("cycle", 0, 2, TagDirection::PingPong)
        .expect("valid tag");

    let base = doc.root_layers()[0];
    let group_outer = doc
        .add_layer("outer", LayerKind::Group, None)
        .expect("outer group");
    doc.set_layer_opacity(group_outer, 200).expect("opacity");
    doc.set_layer_blend_mode(group_outer, BlendMode::Overlay)
        .expect("blend");

    let group_inner = doc
        .add_layer("inner", LayerKind::Group, Some(group_outer))
        .expect("inner group");
    doc.set_layer_opacity(group_inner, 180).expect("opacity");
    doc.set_layer_blend_mode(group_inner, BlendMode::Screen)
        .expect("blend");

    let l_mul = doc
        .add_layer("mul", LayerKind::Image, Some(group_inner))
        .expect("mul layer");
    doc.set_layer_blend_mode(l_mul, BlendMode::Multiply)
        .expect("blend");
    doc.set_layer_opacity(l_mul, 210).expect("opacity");

    let l_add = doc
        .add_layer("add", LayerKind::Image, Some(group_outer))
        .expect("add layer");
    doc.set_layer_blend_mode(l_add, BlendMode::Add)
        .expect("blend");

    let l_sub = doc
        .add_layer("sub", LayerKind::Image, None)
        .expect("sub layer");
    doc.set_layer_blend_mode(l_sub, BlendMode::Subtract)
        .expect("blend");
    doc.set_layer_opacity(l_sub, 128).expect("opacity");

    // Paint deterministic pattern across negative/wrapped coordinates and link base cel across f0->f1.
    for y in 0..32i32 {
        for x in 0..32i32 {
            let r = ((x * 7 + y * 3) & 0xFF) as u8;
            let g = ((x * 5 + y * 11) & 0xFF) as u8;
            let b = ((x * 13 + y * 2) & 0xFF) as u8;
            doc.set_pixel(base, f0, x, y, PixelValue::Rgba(Rgba8::new(r, g, b, 255)))
                .expect("base pixel");
        }
    }
    doc.link_cel(base, f0, f1).expect("link f0->f1");
    // Mutate linked cel via f1 with wrapped negative coordinate; affects f0 & f1 identically.
    doc.set_pixel(
        base,
        f1,
        -3,
        -5,
        PixelValue::Rgba(Rgba8::new(240, 120, 60, 220)),
    )
    .expect("wrapped linked edit");

    for i in 0..24i32 {
        doc.set_pixel(
            l_mul,
            f0,
            i + 4,
            i + 2,
            PixelValue::Rgba(Rgba8::new(180, 90, 220, 190)),
        )
        .expect("mul pixel");
        doc.set_pixel(
            l_add,
            f1,
            31 - i,
            i,
            PixelValue::Rgba(Rgba8::new(40, 80, 120, 160)),
        )
        .expect("add pixel");
        doc.set_pixel(
            l_sub,
            f2,
            i,
            31 - i,
            PixelValue::Rgba(Rgba8::new(50, 30, 70, 200)),
        )
        .expect("sub pixel");
    }

    for frame_buf in doc.composite_tag_frames("cycle").expect("tag frames") {
        hasher.update(&frame_buf.blake3_hash());
    }

    // 2. Indexed4 (16-color CLUT) with odd-width sparse cel and opacity.
    let mut idx4 = Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed4)
        .expect("idx4 doc");
    idx4.set_palette_entry(1, Rgba8::new(255, 64, 32, 255))
        .expect("p1");
    idx4.set_palette_entry(15, Rgba8::new(32, 200, 255, 192))
        .expect("p15");
    let idx4_l0 = idx4.root_layers()[0];
    let idx4_f0 = idx4.frame_id(0).expect("f0");
    for i in 0..15i32 {
        let color_idx = if (i & 1) == 0 { 1 } else { 15 };
        idx4.set_pixel(idx4_l0, idx4_f0, i, 15 - i, PixelValue::Index(color_idx))
            .expect("idx4 px");
    }
    hasher.update(&idx4.composite_frame_hash(0).expect("idx4 hash"));

    // 3. Indexed8 (256-color CLUT) with two layers.
    let mut idx8 = Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed8)
        .expect("idx8 doc");
    idx8.set_palette_entry(200, Rgba8::new(12, 240, 96, 255))
        .expect("p200");
    idx8.set_palette_entry(255, Rgba8::new(250, 10, 180, 140))
        .expect("p255");
    let idx8_l0 = idx8.root_layers()[0];
    let idx8_l1 = idx8
        .add_layer("top", LayerKind::Image, None)
        .expect("top layer");
    idx8.set_layer_blend_mode(idx8_l1, BlendMode::Screen)
        .expect("screen");
    let idx8_f0 = idx8.frame_id(0).expect("f0");
    for y in 0..16i32 {
        for x in 0..16i32 {
            idx8.set_pixel(idx8_l0, idx8_f0, x, y, PixelValue::Index(200))
                .expect("idx8 bg");
            if (x + y) % 3 == 0 {
                idx8.set_pixel(idx8_l1, idx8_f0, x, y, PixelValue::Index(255))
                    .expect("idx8 fg");
            }
        }
    }
    hasher.update(&idx8.composite_frame_hash(0).expect("idx8 hash"));

    *hasher.finalize().as_bytes()
}
