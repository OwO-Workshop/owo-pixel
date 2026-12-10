use owo_pixel_core::{
    AnimationTag, BlendMode, BrushFill, CanvasSize, ColorMode, CoreError, Document, DocumentLimits,
    FlipAxis, Indexed4Buffer, Indexed8Buffer, LayerKind, Palette, PixelBuffer, PixelValue, Rgba8,
    Rgba32Buffer, Rotate90, SelectionMask, ShapeFillMode, TagDirection, ToolOptions, blend_channel,
    blend_pixel, draw_ellipse, draw_rect, flip_cel, rotate_cel_90,
};

#[test]
fn indexed4_nibble_packing_odd_and_even_widths() {
    // Odd width (5x3 = 15 pixels -> 8 packed bytes).
    let mut buf = Indexed4Buffer::new_filled(5, 3, 0).expect("valid 5x3 indexed4");
    assert_eq!(buf.as_packed_bytes().len(), 8);

    for y in 0..3u16 {
        for x in 0..5u16 {
            let val = ((y * 5 + x) % 16) as u8;
            buf.set(x, y, val).expect("in-range 4-bit index");
        }
    }
    for y in 0..3u16 {
        for x in 0..5u16 {
            let expected = ((y * 5 + x) % 16) as u8;
            assert_eq!(buf.get(x, y).expect("read back"), expected);
        }
    }

    assert_eq!(
        buf.set(0, 0, 16),
        Err(CoreError::InvalidPaletteIndex {
            index: 16,
            max_entries: 16,
        })
    );
    assert_eq!(
        Indexed4Buffer::new_filled(4, 4, 16),
        Err(CoreError::InvalidPaletteIndex {
            index: 16,
            max_entries: 16,
        })
    );
    assert_eq!(
        Indexed4Buffer::new_filled(0, 4, 0),
        Err(CoreError::InvalidBufferDimensions {
            width: 0,
            height: 4,
        })
    );
}

#[test]
fn indexed8_and_rgba32_buffers_and_palettes() {
    let mut idx8 = Indexed8Buffer::new_filled(8, 8, 42).expect("valid indexed8");
    assert_eq!(idx8.as_bytes().len(), 64);
    idx8.set(7, 7, 255).expect("max u8 index");
    assert_eq!(idx8.get(7, 7).expect("get"), 255);
    assert_eq!(idx8.get(0, 0).expect("get"), 42);

    let mut rgba =
        Rgba32Buffer::new_filled(4, 4, Rgba8::new(10, 20, 30, 40)).expect("valid rgba32");
    assert_eq!(rgba.as_bytes().len(), 64);
    rgba.set(2, 1, Rgba8::new(200, 150, 100, 255))
        .expect("set rgba");
    assert_eq!(
        rgba.get(2, 1).expect("get rgba"),
        Rgba8::new(200, 150, 100, 255)
    );
    assert_eq!(
        Rgba32Buffer::from_raw(4, 4, vec![0; 10]),
        Err(CoreError::BufferLengthMismatch {
            expected: 64,
            actual: 10,
        })
    );

    // Palette bounds for Indexed4 (max 16) vs Indexed8 (max 256).
    let too_many_idx4 = vec![Rgba8::WHITE; 17];
    assert_eq!(
        Palette::new(ColorMode::Indexed4, too_many_idx4, Some(0)),
        Err(CoreError::PaletteSizeExceeded {
            max_entries: 16,
            len: 17,
        })
    );
    let too_many_idx8 = vec![Rgba8::WHITE; 257];
    assert_eq!(
        Palette::new(ColorMode::Indexed8, too_many_idx8, Some(0)),
        Err(CoreError::PaletteSizeExceeded {
            max_entries: 256,
            len: 257,
        })
    );
}

#[test]
fn integer_blend_modes_and_opacity_math() {
    assert_eq!(blend_channel(BlendMode::Normal, 100, 200), 200);
    assert_eq!(blend_channel(BlendMode::Multiply, 255, 128), 128);
    assert_eq!(blend_channel(BlendMode::Multiply, 128, 128), 64);
    assert_eq!(blend_channel(BlendMode::Screen, 0, 128), 128);
    assert_eq!(blend_channel(BlendMode::Screen, 128, 128), 192);
    // Overlay dark branch (d < 128) and light branch (d >= 128).
    assert_eq!(blend_channel(BlendMode::Overlay, 64, 128), 64);
    assert_eq!(blend_channel(BlendMode::Overlay, 192, 128), 192);
    assert_eq!(blend_channel(BlendMode::Add, 200, 100), 255);
    assert_eq!(blend_channel(BlendMode::Subtract, 50, 100), 0);
    assert_eq!(blend_channel(BlendMode::Subtract, 150, 100), 50);

    // Source-over onto transparent dst.
    let dst_empty = Rgba8::TRANSPARENT;
    let src = Rgba8::new(120, 60, 30, 200);
    assert_eq!(
        blend_pixel(BlendMode::Multiply, dst_empty, src, 255),
        Rgba8::new(120, 60, 30, 200)
    );
    assert_eq!(blend_pixel(BlendMode::Normal, dst_empty, src, 0), dst_empty);

    // 50% opacity red over opaque blue: r = (128*255 + 127*0)/255 ≈ 128, b = (127*255)/255 = 127.
    let blue = Rgba8::new(0, 0, 255, 255);
    let red = Rgba8::new(255, 0, 0, 255);
    let mixed = blend_pixel(BlendMode::Normal, blue, red, 128);
    assert_eq!(mixed, Rgba8::new(128, 0, 127, 255));
}

#[test]
fn sparse_cel_bounds_expansion_and_trimming() {
    let mut doc = Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32)
        .expect("valid doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");

    // Painting a single pixel allocates a minimal 1x1 sparse cel.
    doc.set_pixel(layer, frame, 10, 12, PixelValue::Rgba(Rgba8::WHITE))
        .expect("set pixel");
    let cel = doc.cel(layer, frame).expect("cel exists");
    assert_eq!((cel.x, cel.y), (10, 12));
    let buf = doc.cel_buffer(cel.data_id).expect("buffer exists");
    assert_eq!((buf.width(), buf.height()), (1, 1));

    // Painting above and left expands minimally to (7..=10, 8..=12) => 4x5.
    doc.set_pixel(layer, frame, 7, 8, PixelValue::Rgba(Rgba8::BLACK))
        .expect("expand top-left");
    let cel = doc.cel(layer, frame).expect("cel exists");
    assert_eq!((cel.x, cel.y), (7, 8));
    let buf = doc.cel_buffer(cel.data_id).expect("buffer exists");
    assert_eq!((buf.width(), buf.height()), (4, 5));

    // Erasing (7, 8) and trimming shrinks back to 1x1 at (10, 12).
    doc.set_pixel(layer, frame, 7, 8, PixelValue::Rgba(Rgba8::TRANSPARENT))
        .expect("erase corner");
    doc.trim_cel(layer, frame).expect("trim");
    let cel = doc.cel(layer, frame).expect("cel exists");
    assert_eq!((cel.x, cel.y), (10, 12));
    let buf = doc.cel_buffer(cel.data_id).expect("buffer exists");
    assert_eq!((buf.width(), buf.height()), (1, 1));

    // Erasing the final pixel and trimming removes the cel completely.
    doc.set_pixel(layer, frame, 10, 12, PixelValue::Rgba(Rgba8::TRANSPARENT))
        .expect("erase last");
    doc.trim_cel(layer, frame).expect("trim empty");
    assert!(doc.cel(layer, frame).is_none());
    doc.validate_invariants().expect("invariants hold");
}

#[test]
fn linked_cel_mutation_expansion_unlink_and_gc() {
    let mut doc = Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed8)
        .expect("valid doc");
    doc.set_palette_entry(1, Rgba8::new(255, 0, 0, 255))
        .expect("p1");
    doc.set_palette_entry(2, Rgba8::new(0, 255, 0, 255))
        .expect("p2");

    let layer = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    let f1 = doc.add_frame(100).expect("f1");

    doc.set_pixel(layer, f0, 8, 8, PixelValue::Index(1))
        .expect("paint f0");
    let shared_id = doc.link_cel(layer, f0, f1).expect("link f0 -> f1");
    assert_eq!(doc.cel_ref_count(shared_id), 2);

    // Mutate via f1 at top-left of current bounds: must expand and keep f0 & f1 aligned.
    doc.set_pixel(layer, f1, 4, 5, PixelValue::Index(2))
        .expect("mutate linked via f1");
    assert_eq!(
        doc.composite_frame(0).expect("f0"),
        doc.composite_frame(1).expect("f1")
    );
    assert_eq!(
        doc.composite_frame(0).expect("f0").get(4, 5).expect("px"),
        Rgba8::new(0, 255, 0, 255)
    );

    // Unlink f1 and mutate only f1; f0 stays unchanged.
    let new_id = doc.unlink_cel(layer, f1).expect("unlink f1");
    assert_ne!(new_id, shared_id);
    assert_eq!(doc.cel_ref_count(shared_id), 1);
    assert_eq!(doc.cel_ref_count(new_id), 1);

    doc.set_pixel(layer, f1, 1, 1, PixelValue::Index(1))
        .expect("mutate unlinked f1");
    assert_ne!(
        doc.composite_frame(0).expect("f0"),
        doc.composite_frame(1).expect("f1")
    );

    // Removing frame 1 must reclaim `new_id` cleanly.
    doc.remove_frame(1).expect("remove f1");
    assert!(doc.cel_buffer(new_id).is_none());
    doc.validate_invariants().expect("invariants hold");
}

#[test]
fn fail_closed_bounds_locks_cycles_and_tags() {
    let limits = DocumentLimits::new(32, 32, 2, 2).expect("valid small limits");
    assert!(matches!(
        Document::new_with_limits(
            CanvasSize::new(64, 32).expect("64x32"),
            ColorMode::Rgba32,
            limits
        ),
        Err(CoreError::LimitExceeded {
            kind: "canvas_width",
            ..
        })
    ));

    let mut doc = Document::new_with_limits(
        CanvasSize::new(16, 16).expect("16x16"),
        ColorMode::Rgba32,
        limits,
    )
    .expect("valid doc");

    let base = doc.root_layers()[0];
    let group = doc
        .add_layer("grp", LayerKind::Group, None)
        .expect("add group");
    // Layer limit = 2 reached.
    assert!(matches!(
        doc.add_layer("extra", LayerKind::Image, None),
        Err(CoreError::LimitExceeded { kind: "layers", .. })
    ));

    // Cannot attach cel to group.
    let f0 = doc.frame_id(0).expect("f0");
    assert_eq!(
        doc.set_pixel(group, f0, 0, 0, PixelValue::Rgba(Rgba8::WHITE)),
        Err(CoreError::CannotHaveCelOnGroup(group))
    );

    // Move base under group, then lock group -> base is effectively locked.
    doc.reorder_layer(base, Some(group), 0)
        .expect("reparent under group");
    doc.set_layer_locked(group, true).expect("lock group");
    assert!(doc.is_layer_effectively_locked(base).expect("locked"));
    assert_eq!(
        doc.set_pixel(base, f0, 0, 0, PixelValue::Rgba(Rgba8::WHITE)),
        Err(CoreError::LayerLocked(base))
    );

    // Self-cycle rejected.
    assert_eq!(
        doc.reorder_layer(group, Some(group), 0),
        Err(CoreError::CycleDetected {
            layer: group,
            new_parent: group,
        })
    );

    // Cannot delete last frame or set 0 ms duration.
    assert_eq!(doc.remove_frame(0), Err(CoreError::CannotDeleteLastFrame));
    assert_eq!(doc.add_frame(0), Err(CoreError::InvalidFrameDuration));
    let _f1 = doc.add_frame(50).expect("f1");
    assert!(matches!(
        doc.add_frame(50),
        Err(CoreError::LimitExceeded { kind: "frames", .. })
    ));

    // Tag validation.
    assert_eq!(
        doc.add_tag("   ", 0, 0, TagDirection::Forward),
        Err(CoreError::InvalidTagName)
    );
    assert_eq!(
        doc.add_tag("bad", 1, 0, TagDirection::Forward),
        Err(CoreError::InvalidTagRange {
            from_frame: 1,
            to_frame: 0,
            frame_count: 2,
        })
    );
    doc.add_tag("idle", 0, 1, TagDirection::Forward)
        .expect("valid tag");
    assert_eq!(
        doc.add_tag("idle", 0, 1, TagDirection::Reverse),
        Err(CoreError::DuplicateTagName)
    );

    // Put empty buffer removes cel cleanly.
    doc.set_layer_locked(group, false).expect("unlock");
    let empty_buf = PixelBuffer::new_empty(ColorMode::Rgba32, 4, 4, doc.palette()).expect("empty");
    assert_eq!(
        doc.put_cel(base, f0, 0, 0, empty_buf).expect("put empty"),
        None
    );
    doc.validate_invariants().expect("invariants hold");
}

#[test]
fn review_regressions_limits_palette_overflow_and_canonical_nibbles() {
    // 1. Direct DocumentLimits struct literal with invalid fields is rejected fail-closed.
    let bad_limits = DocumentLimits {
        max_width: 2048,
        max_height: 2048,
        max_frames: 0,
        max_layers: 1000,
    };
    assert!(matches!(
        Document::new_with_limits(
            CanvasSize::new(16, 16).expect("16x16"),
            ColorMode::Rgba32,
            bad_limits
        ),
        Err(CoreError::LimitExceeded {
            kind: "max_frames",
            ..
        })
    ));

    // 2. Indexed4 odd-pixel-count buffers zero unused high nibble so PartialEq is canonical.
    let mut a = Indexed4Buffer::new_filled(3, 3, 5).expect("3x3");
    let b = Indexed4Buffer::new_filled(3, 3, 0).expect("3x3");
    for y in 0..3 {
        for x in 0..3 {
            a.set(x, y, 0).expect("zero");
        }
    }
    assert_eq!(a, b);
    assert_eq!(a.as_packed_bytes(), b.as_packed_bytes());

    // 3. Sparse cel expansion with transparent_index: None uses an actual transparent slot or fails closed.
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Indexed4).expect("idx4");
    let pal = Palette::new(
        ColorMode::Indexed4,
        vec![Rgba8::BLACK, Rgba8::WHITE, Rgba8::TRANSPARENT],
        None,
    )
    .expect("valid pal");
    doc.set_palette(pal).expect("set pal");
    let l0 = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    doc.set_pixel(l0, f0, 0, 0, PixelValue::Index(0))
        .expect("p0");
    doc.set_pixel(l0, f0, 3, 3, PixelValue::Index(1))
        .expect("p1");
    let comp = doc.composite_frame(0).expect("comp");
    assert_eq!(comp.get(1, 1).expect("untouched"), Rgba8::TRANSPARENT);

    // All 16 slots opaque -> fail closed with NoTransparentPaletteIndex.
    let full_opaque =
        Palette::new(ColorMode::Indexed4, vec![Rgba8::BLACK; 16], None).expect("full");
    doc.set_palette(full_opaque).expect("set full");
    assert_eq!(
        doc.set_pixel(l0, f0, 5, 5, PixelValue::Index(1)),
        Err(CoreError::NoTransparentPaletteIndex)
    );

    // 4. OutOfBounds preserves both actual (x, y) coordinates.
    assert_eq!(
        doc.set_pixel(l0, f0, -1, 5, PixelValue::Index(1)),
        Err(CoreError::OutOfBounds { x: -1, y: 5 })
    );

    // 5. put_cel rejects extreme i32::MAX origin that would overflow on trim_cel.
    let mut doc_rgba =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("rgba");
    let rl0 = doc_rgba.root_layers()[0];
    let rf0 = doc_rgba.frame_id(0).expect("f0");
    let b2 = Rgba32Buffer::new_filled(2, 1, Rgba8::WHITE).expect("2x1");
    assert_eq!(
        doc_rgba.put_cel(rl0, rf0, i32::MAX, 0, PixelBuffer::Rgba32(b2)),
        Err(CoreError::AllocationOverflow)
    );

    // 6. AnimationTag::frame_sequence does not overflow when from_frame == usize::MAX.
    let extreme_tag = AnimationTag {
        name: String::from("edge"),
        from_frame: usize::MAX,
        to_frame: usize::MAX,
        direction: TagDirection::PingPong,
    };
    assert_eq!(extreme_tag.frame_sequence(), vec![usize::MAX]);
}

#[test]
fn rgba32_palette_rejects_over_256_entries() {
    let ok_pal = Palette::new(ColorMode::Rgba32, vec![Rgba8::WHITE; 256], None);
    assert!(ok_pal.is_ok(), "256 entries must be accepted in Rgba32");

    let too_big = Palette::new(ColorMode::Rgba32, vec![Rgba8::WHITE; 257], None);
    assert_eq!(
        too_big,
        Err(CoreError::PaletteSizeExceeded {
            max_entries: 256,
            len: 257,
        })
    );
}

#[test]
fn flip_and_rotate_clip_strictly_to_non_rectangular_selection_mask() {
    let size = CanvasSize::new(8, 8).expect("8x8");
    let mut doc = Document::new(size, ColorMode::Rgba32).expect("doc");
    let l0 = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");

    let red = PixelValue::Rgba(Rgba8::new(255, 0, 0, 255));
    let sentinel = PixelValue::Rgba(Rgba8::new(0, 255, 0, 255));

    // L-shaped non-rectangular selection inside bounding box (1..=3, 1..=3):
    // selected: (1,1), (1,2), (1,3), (2,3), (3,3)
    // unselected sentinel inside the bounding box: (3,1) and (2,1)
    let mut mask = SelectionMask::new_empty(size);
    for (x, y) in [(1, 1), (1, 2), (1, 3), (2, 3), (3, 3)] {
        mask.set(x, y, true);
        doc.set_pixel(l0, f0, x as i32, y as i32, red)
            .expect("set red");
    }
    doc.set_pixel(l0, f0, 3, 1, sentinel).expect("set sentinel");
    doc.set_pixel(l0, f0, 2, 1, sentinel).expect("set sentinel");

    // Horizontal flip of L-shape maps (1,1) -> (3,1), which is UNSELECTED.
    let mut flip_doc = doc.clone();
    let _ = flip_cel(&mut flip_doc, l0, f0, FlipAxis::Horizontal, Some(&mask)).expect("flip");
    assert_eq!(
        flip_doc.get_pixel(l0, f0, 3, 1).expect("read (3,1)"),
        sentinel,
        "flip_cel must never overwrite unselected pixel (3,1)"
    );
    assert_eq!(
        flip_doc.get_pixel(l0, f0, 2, 1).expect("read (2,1)"),
        sentinel,
        "flip_cel must never overwrite unselected pixel (2,1)"
    );

    // 90-degree CW rotation of L-shape maps (1,1) -> (3,1), which is UNSELECTED.
    let mut rot_doc = doc.clone();
    let _ = rotate_cel_90(&mut rot_doc, l0, f0, Rotate90::Cw90, Some(&mask)).expect("rot");
    assert_eq!(
        rot_doc.get_pixel(l0, f0, 3, 1).expect("read (3,1)"),
        sentinel,
        "rotate_cel_90 must never overwrite unselected pixel (3,1)"
    );
    assert_eq!(
        rot_doc.get_pixel(l0, f0, 2, 1).expect("read (2,1)"),
        sentinel,
        "rotate_cel_90 must never overwrite unselected pixel (2,1)"
    );

    // Non-square rectangular selection (1..=5, 2..=3): CW90 extends outside vertical bounds.
    let mut ns_doc = Document::new(size, ColorMode::Rgba32).expect("doc");
    let nl0 = ns_doc.root_layers()[0];
    let nf0 = ns_doc.frame_id(0).expect("f0");
    let mut rect_mask = SelectionMask::new_empty(size);
    for y in 2..=3u16 {
        for x in 1..=5u16 {
            rect_mask.set(x, y, true);
            ns_doc
                .set_pixel(nl0, nf0, x as i32, y as i32, red)
                .expect("set");
        }
    }
    // Unselected sentinels directly above and below the non-square selection.
    ns_doc
        .set_pixel(nl0, nf0, 3, 0, sentinel)
        .expect("top sentinel");
    ns_doc
        .set_pixel(nl0, nf0, 3, 1, sentinel)
        .expect("top2 sentinel");
    ns_doc
        .set_pixel(nl0, nf0, 3, 4, sentinel)
        .expect("bot sentinel");
    ns_doc
        .set_pixel(nl0, nf0, 3, 5, sentinel)
        .expect("bot2 sentinel");
    let _ = rotate_cel_90(&mut ns_doc, nl0, nf0, Rotate90::Cw90, Some(&rect_mask)).expect("rot ns");
    for (sx, sy) in [(3, 0), (3, 1), (3, 4), (3, 5)] {
        assert_eq!(
            ns_doc.get_pixel(nl0, nf0, sx, sy).expect("read"),
            sentinel,
            "rotate_cel_90 must preserve unselected pixel ({sx},{sy}) outside non-square mask"
        );
    }
}

#[test]
fn oob_filled_rect_and_ellipse_fast_exit_in_o1() {
    let mut doc =
        Document::new(CanvasSize::new(32, 32).expect("32x32"), ColorMode::Rgba32).expect("doc");
    let l0 = doc.root_layers()[0];
    let f0 = doc.frame_id(0).expect("f0");
    let fill = BrushFill::Solid(PixelValue::Rgba(Rgba8::WHITE));
    let opts = ToolOptions::default();

    // Large completely out-of-bounds shapes (4096x4096 off-canvas, repeated 32x).
    for _ in 0..32 {
        let d_rect = draw_rect(
            &mut doc,
            l0,
            f0,
            10_000,
            10_000,
            14_096,
            14_096,
            ShapeFillMode::Filled,
            &fill,
            &opts,
        )
        .expect("oob rect");
        let d_ellipse = draw_ellipse(
            &mut doc,
            l0,
            f0,
            -14_096,
            -14_096,
            -10_000,
            -10_000,
            ShapeFillMode::Filled,
            &fill,
            &opts,
        )
        .expect("oob ellipse");
        assert_eq!(d_rect, None);
        assert_eq!(d_ellipse, None);
    }
    assert!(
        doc.cel(l0, f0).is_none(),
        "OOB shapes must not allocate a cel"
    );
}
