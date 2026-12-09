use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, LayerKind, PixelBuffer, PixelValue, Rgba8,
    Rgba32Buffer, TagDirection, blend_pixel,
};

#[test]
fn nested_groups_composite_matches_reference_rgba() {
    let size = CanvasSize::new(8, 8).expect("8x8");
    let mut doc = Document::new(size, ColorMode::Rgba32).expect("rgba32 doc");
    let f0 = doc.frame_id(0).expect("f0");

    let bg = doc.root_layers()[0];
    let outer = doc
        .add_layer("outer", LayerKind::Group, None)
        .expect("outer group");
    let inner = doc
        .add_layer("inner", LayerKind::Group, Some(outer))
        .expect("inner group");
    let hidden_group = doc
        .add_layer("hidden", LayerKind::Group, None)
        .expect("hidden group");

    let inner_child = doc
        .add_layer("inner_child", LayerKind::Image, Some(inner))
        .expect("inner_child");
    let outer_child = doc
        .add_layer("outer_child", LayerKind::Image, Some(outer))
        .expect("outer_child");
    let hidden_child = doc
        .add_layer("hidden_child", LayerKind::Image, Some(hidden_group))
        .expect("hidden_child");

    doc.set_layer_opacity(outer, 180).expect("outer opacity");
    doc.set_layer_blend_mode(outer, BlendMode::Multiply)
        .expect("outer multiply");
    doc.set_layer_opacity(inner, 200).expect("inner opacity");
    doc.set_layer_blend_mode(inner, BlendMode::Normal)
        .expect("inner normal");
    doc.set_layer_blend_mode(outer_child, BlendMode::Add)
        .expect("outer_child add");
    doc.set_layer_visible(hidden_group, false)
        .expect("hide group");

    let c_bg = Rgba8::new(100, 150, 200, 255);
    let c_inner = Rgba8::new(200, 100, 50, 255);
    let c_outer = Rgba8::new(40, 80, 120, 255);

    doc.set_pixel(bg, f0, 3, 4, PixelValue::Rgba(c_bg))
        .expect("bg");
    doc.set_pixel(inner_child, f0, 3, 4, PixelValue::Rgba(c_inner))
        .expect("inner");
    doc.set_pixel(outer_child, f0, 3, 4, PixelValue::Rgba(c_outer))
        .expect("outer");
    doc.set_pixel(hidden_child, f0, 3, 4, PixelValue::Rgba(Rgba8::WHITE))
        .expect("hidden");

    // Compute exact reference pixel at (3, 4).
    let inner_isolated = blend_pixel(BlendMode::Normal, Rgba8::TRANSPARENT, c_inner, 255);
    let mut outer_isolated =
        blend_pixel(BlendMode::Normal, Rgba8::TRANSPARENT, inner_isolated, 200);
    outer_isolated = blend_pixel(BlendMode::Add, outer_isolated, c_outer, 255);
    let expected_px = blend_pixel(BlendMode::Multiply, c_bg, outer_isolated, 180);

    let mut reference = Rgba32Buffer::new_filled(8, 8, Rgba8::TRANSPARENT).expect("ref");
    reference.set(3, 4, expected_px).expect("set ref");

    let actual = doc.composite_frame(0).expect("composite");
    assert_eq!(actual, reference);
}

#[test]
fn wrap_x_and_wrap_y_toroidal_compositing() {
    let size = CanvasSize::new(8, 8).expect("8x8");
    let mut doc = Document::new(size, ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");

    // Place a 2x2 cel at (-1, 7) with wrap_x=true, wrap_y=true.
    let mut raw = Rgba32Buffer::new_filled(2, 2, Rgba8::TRANSPARENT).expect("2x2");
    let tl = Rgba8::new(255, 0, 0, 255);
    let tr = Rgba8::new(0, 255, 0, 255);
    let bl = Rgba8::new(0, 0, 255, 255);
    let br = Rgba8::new(255, 255, 0, 255);
    raw.set(0, 0, tl).expect("tl");
    raw.set(1, 0, tr).expect("tr");
    raw.set(0, 1, bl).expect("bl");
    raw.set(1, 1, br).expect("br");
    doc.put_cel(layer, f0, -1, 7, PixelBuffer::Rgba32(raw))
        .expect("put cel");

    // Without wrap: only (0, 7) == tr is inside [0..8, 0..8).
    let clipped = doc.composite_frame(0).expect("clipped");
    assert_eq!(clipped.get(0, 7).expect("tr"), tr);
    assert_eq!(clipped.get(7, 7).expect("tl clipped"), Rgba8::TRANSPARENT);
    assert_eq!(clipped.get(7, 0).expect("bl clipped"), Rgba8::TRANSPARENT);
    assert_eq!(clipped.get(0, 0).expect("br clipped"), Rgba8::TRANSPARENT);

    // With wrap_x=true, wrap_y=true: all 4 corners wrap toroidally.
    doc.set_wrap(true, true);
    let wrapped = doc.composite_frame(0).expect("wrapped");
    assert_eq!(wrapped.get(7, 7).expect("tl wrapped"), tl);
    assert_eq!(wrapped.get(0, 7).expect("tr wrapped"), tr);
    assert_eq!(wrapped.get(7, 0).expect("bl wrapped"), bl);
    assert_eq!(wrapped.get(0, 0).expect("br wrapped"), br);
}

#[test]
fn animation_tags_playback_order_and_frame_mutations() {
    let size = CanvasSize::new(8, 8).expect("8x8");
    let mut doc = Document::new(size, ColorMode::Indexed4).expect("idx4 doc");
    for i in 1..=4u8 {
        doc.set_palette_entry(i, Rgba8::new(i * 50, 0, 0, 255))
            .expect("palette");
    }

    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    let f1 = doc.add_frame(100).expect("f1");
    let f2 = doc.add_frame(100).expect("f2");
    let f3 = doc.add_frame(100).expect("f3");

    for (idx, fid) in [(1u8, f0), (2, f1), (3, f2), (4, f3)] {
        doc.set_pixel(layer, fid, 0, 0, PixelValue::Index(idx))
            .expect("paint frame");
    }

    doc.add_tag("fwd", 0, 3, TagDirection::Forward)
        .expect("fwd");
    doc.add_tag("rev", 1, 3, TagDirection::Reverse)
        .expect("rev");
    doc.add_tag("pp", 0, 3, TagDirection::PingPong).expect("pp");

    let fwd_reds: Vec<u8> = doc
        .composite_tag_frames("fwd")
        .expect("fwd")
        .iter()
        .map(|b| b.get(0, 0).expect("px").r)
        .collect();
    assert_eq!(fwd_reds, vec![50, 100, 150, 200]);

    let rev_reds: Vec<u8> = doc
        .composite_tag_frames("rev")
        .expect("rev")
        .iter()
        .map(|b| b.get(0, 0).expect("px").r)
        .collect();
    assert_eq!(rev_reds, vec![200, 150, 100]);

    let pp_reds: Vec<u8> = doc
        .composite_tag_frames("pp")
        .expect("pp")
        .iter()
        .map(|b| b.get(0, 0).expect("px").r)
        .collect();
    assert_eq!(pp_reds, vec![50, 100, 150, 200, 150, 100]);

    // Inserting a frame at index 0 shifts `rev` from (1..=3) to (2..=4).
    doc.insert_frame(0, 50).expect("insert at 0");
    let rev = doc.tag("rev").expect("rev");
    assert_eq!((rev.from_frame, rev.to_frame), (2, 4));
    doc.validate_invariants().expect("invariants");

    // Removing frame 0 shifts `rev` back to (1..=3).
    doc.remove_frame(0).expect("remove at 0");
    let rev = doc.tag("rev").expect("rev");
    assert_eq!((rev.from_frame, rev.to_frame), (1, 3));
    doc.validate_invariants().expect("invariants");
}
