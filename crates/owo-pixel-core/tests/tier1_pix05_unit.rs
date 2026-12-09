use owo_pixel_core::{
    ActorId, BayerMatrix, BrushFill, CanvasSize, ColorMode, CommandBus, Connectivity, CoreError,
    Document, FlipAxis, HistoryLimits, MirrorMode, Palette, PixelCommand, PixelValue, RampAxis,
    Rgba8, Rotate90, SelectionMask, SelectionOp, ShapeFillMode, ToolOptions, bresenham_line,
    draw_ellipse, draw_eraser, draw_line, draw_pencil, draw_rect, eyedropper_cel,
    eyedropper_composite, flip_cel, flood_fill, palette_quantize, palette_remap, palette_swap,
    pixel_perfect_stroke, rotate_cel_90, tile_offset_cel,
};

fn rgba(r: u8, g: u8, b: u8) -> PixelValue {
    PixelValue::Rgba(Rgba8::new(r, g, b, 255))
}

fn grid_ascii(
    doc: &Document,
    layer_id: owo_pixel_core::LayerId,
    frame_id: owo_pixel_core::FrameId,
) -> Vec<String> {
    let w = doc.size().width();
    let h = doc.size().height();
    let mut rows = Vec::with_capacity(usize::from(h));
    for y in 0..h {
        let mut row = String::with_capacity(usize::from(w));
        for x in 0..w {
            let px = doc
                .get_pixel(layer_id, frame_id, i32::from(x), i32::from(y))
                .expect("in bounds");
            let ch = match px {
                PixelValue::Rgba(c) if c.is_transparent() => '.',
                PixelValue::Rgba(_) => '#',
                PixelValue::Index(0) => '.',
                PixelValue::Index(_) => '#',
            };
            row.push(ch);
        }
        rows.push(row);
    }
    rows
}

#[test]
fn pixel_perfect_pencil_removes_l_corners_and_eraser_eyedropper_work() {
    // Classic Aseprite staircase L-corner jaggies collapse to a clean diagonal.
    let staircase = vec![(0, 0), (1, 0), (1, 1), (2, 1), (2, 2), (3, 2), (3, 3)];
    assert_eq!(
        pixel_perfect_stroke(&staircase),
        vec![(0, 0), (1, 1), (2, 2), (3, 3)]
    );

    // Non-adjacent input points interpolate via Bresenham first, then prune L-corners.
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    let red = rgba(255, 0, 0);

    let dirty = draw_pencil(
        &mut doc,
        layer,
        frame,
        &staircase,
        true,
        &BrushFill::Solid(red),
        &ToolOptions::default(),
    )
    .expect("pencil");
    assert!(dirty.is_some());

    // Only the diagonal pixels should be set; L-corners (1,0), (2,1), (3,2) are removed.
    assert_eq!(eyedropper_cel(&doc, layer, frame, 0, 0).expect("eye"), red);
    assert_eq!(eyedropper_cel(&doc, layer, frame, 1, 1).expect("eye"), red);
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 1, 0).expect("eye"),
        PixelValue::Rgba(Rgba8::TRANSPARENT)
    );
    assert_eq!(
        eyedropper_composite(&doc, 0, 2, 2).expect("comp eye"),
        Rgba8::new(255, 0, 0, 255)
    );
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, -1, 0),
        Err(CoreError::OutOfBounds { x: -1, y: 0 })
    );

    // Eraser clears pixels along the stroke.
    draw_eraser(
        &mut doc,
        layer,
        frame,
        &[(1, 1), (2, 2)],
        true,
        &ToolOptions::default(),
    )
    .expect("eraser");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 1, 1).expect("erased"),
        PixelValue::Rgba(Rgba8::TRANSPARENT)
    );
    assert_eq!(eyedropper_cel(&doc, layer, frame, 3, 3).expect("kept"), red);
}

#[test]
fn primitives_bresenham_rect_and_midpoint_ellipse_golden_grids() {
    assert_eq!(
        bresenham_line(0, 0, 3, 1),
        vec![(0, 0), (1, 0), (2, 1), (3, 1)]
    );

    // Crisp rect outline (4x3 at 1..=4, 1..=3)
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    let white = rgba(255, 255, 255);

    draw_rect(
        &mut doc,
        layer,
        frame,
        4,
        3,
        1,
        1,
        ShapeFillMode::Outline,
        &BrushFill::Solid(white),
        &ToolOptions::default(),
    )
    .expect("rect outline");
    let rows = grid_ascii(&doc, layer, frame);
    assert_eq!(rows[0], "........");
    assert_eq!(rows[1], ".####...");
    assert_eq!(rows[2], ".#..#...");
    assert_eq!(rows[3], ".####...");
    assert_eq!(rows[4], "........");

    // 5x5 midpoint ellipse outline at 1..=5, 1..=5
    let mut doc2 =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let l2 = doc2.root_layers()[0];
    let f2 = doc2.frame_id(0).expect("f0");
    draw_ellipse(
        &mut doc2,
        l2,
        f2,
        1,
        1,
        5,
        5,
        ShapeFillMode::Outline,
        &BrushFill::Solid(white),
        &ToolOptions::default(),
    )
    .expect("ellipse outline");
    let erows = grid_ascii(&doc2, l2, f2);
    assert_eq!(erows[1], "..###...");
    assert_eq!(erows[2], ".#...#..");
    assert_eq!(erows[3], ".#...#..");
    assert_eq!(erows[4], ".#...#..");
    assert_eq!(erows[5], "..###...");

    // 5x5 filled ellipse fills the interior too.
    draw_ellipse(
        &mut doc2,
        l2,
        f2,
        1,
        1,
        5,
        5,
        ShapeFillMode::Filled,
        &BrushFill::Solid(white),
        &ToolOptions::default(),
    )
    .expect("ellipse filled");
    let frows = grid_ascii(&doc2, l2, f2);
    assert_eq!(frows[1], "..###...");
    assert_eq!(frows[2], ".#####..");
    assert_eq!(frows[3], ".#####..");
    assert_eq!(frows[4], ".#####..");
    assert_eq!(frows[5], "..###...");
}

#[test]
fn flood_fill_four_vs_eight_connected_and_selection_clip() {
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    let wall = rgba(10, 10, 10);
    let fill_a = rgba(200, 50, 50);
    let fill_b = rgba(50, 200, 50);

    // Draw a diagonal barrier across the canvas from (0,7) to (7,0).
    draw_line(
        &mut doc,
        layer,
        frame,
        0,
        7,
        7,
        0,
        &BrushFill::Solid(wall),
        &ToolOptions::default(),
    )
    .expect("barrier");

    // 4-connected fill at (0,0) stops at the diagonal barrier; (7,7) remains empty.
    flood_fill(
        &mut doc,
        layer,
        frame,
        0,
        0,
        Connectivity::Four,
        0,
        &BrushFill::Solid(fill_a),
        &ToolOptions::default(),
    )
    .expect("fill4");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 0, 0).expect("tl"),
        fill_a
    );
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 7, 7).expect("br"),
        PixelValue::Rgba(Rgba8::TRANSPARENT)
    );

    // 8-connected fill at (0,0) leaks diagonally across the 1-pixel diagonal wall into (7,7) if same color.
    let mut doc8 =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let l8 = doc8.root_layers()[0];
    let f8 = doc8.frame_id(0).expect("f0");
    draw_line(
        &mut doc8,
        l8,
        f8,
        0,
        7,
        7,
        0,
        &BrushFill::Solid(wall),
        &ToolOptions::default(),
    )
    .expect("barrier8");
    flood_fill(
        &mut doc8,
        l8,
        f8,
        0,
        0,
        Connectivity::Eight,
        0,
        &BrushFill::Solid(fill_b),
        &ToolOptions::default(),
    )
    .expect("fill8");
    assert_eq!(eyedropper_cel(&doc8, l8, f8, 7, 7).expect("br8"), fill_b);
}

#[test]
fn bayer_dither_matrices_and_ramp_brush_are_deterministic() {
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Indexed8).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    doc.set_palette_entry(1, Rgba8::WHITE).expect("p1");
    doc.set_palette_entry(2, Rgba8::BLACK).expect("p2");
    doc.set_palette_entry(3, Rgba8::new(128, 128, 128, 255))
        .expect("p3");

    // 50% Bayer 2x2 dither produces exact checkerboard pattern.
    let fill_2x2 = BrushFill::BayerDither {
        matrix: BayerMatrix::Bayer2x2,
        primary: PixelValue::Index(1),
        secondary: PixelValue::Index(2),
        density: 128,
    };
    draw_rect(
        &mut doc,
        layer,
        frame,
        0,
        0,
        3,
        3,
        ShapeFillMode::Filled,
        &fill_2x2,
        &ToolOptions::default(),
    )
    .expect("bayer2x2");
    for y in 0..4i32 {
        for x in 0..4i32 {
            let expected = if (x + y) % 2 == 0 {
                PixelValue::Index(1)
            } else {
                PixelValue::Index(2)
            };
            assert_eq!(
                eyedropper_cel(&doc, layer, frame, x, y).expect("px"),
                expected
            );
        }
    }

    // Verify 4x4 and 8x8 Bayer threshold uniqueness (bijections onto 0..16 and 0..64).
    let mut seen4 = [false; 16];
    for y in 0..4u16 {
        for x in 0..4u16 {
            seen4[usize::from(BayerMatrix::Bayer4x4.threshold(x, y))] = true;
        }
    }
    assert!(seen4.iter().all(|&b| b));

    let mut seen8 = [false; 64];
    for y in 0..8u16 {
        for x in 0..8u16 {
            seen8[usize::from(BayerMatrix::Bayer8x8.threshold(x, y))] = true;
        }
    }
    assert!(seen8.iter().all(|&b| b));

    // Bayer ramp across x = 0..7 transitions cleanly from ramp[0] to ramp[2].
    let ramp = BrushFill::BayerRamp {
        matrix: BayerMatrix::Bayer4x4,
        ramp: vec![
            PixelValue::Index(1),
            PixelValue::Index(3),
            PixelValue::Index(2),
        ],
        axis: RampAxis::Horizontal,
        start: 0,
        end: 7,
    };
    draw_rect(
        &mut doc,
        layer,
        frame,
        0,
        4,
        7,
        7,
        ShapeFillMode::Filled,
        &ramp,
        &ToolOptions::default(),
    )
    .expect("ramp");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 0, 4).expect("left"),
        PixelValue::Index(1)
    );
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 7, 4).expect("right"),
        PixelValue::Index(2)
    );
}

#[test]
fn mirror_symmetry_x_y_and_quad() {
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    let c = rgba(90, 180, 255);

    let opts = ToolOptions {
        mirror: MirrorMode::Quad {
            axis_x: None,
            axis_y: None,
        },
        selection: None,
    };
    draw_pencil(
        &mut doc,
        layer,
        frame,
        &[(1, 2)],
        false,
        &BrushFill::Solid(c),
        &opts,
    )
    .expect("quad pencil");

    assert_eq!(eyedropper_cel(&doc, layer, frame, 1, 2).expect("tl"), c);
    assert_eq!(eyedropper_cel(&doc, layer, frame, 6, 2).expect("tr"), c);
    assert_eq!(eyedropper_cel(&doc, layer, frame, 1, 5).expect("bl"), c);
    assert_eq!(eyedropper_cel(&doc, layer, frame, 6, 5).expect("br"), c);
}

#[test]
fn selection_mask_rect_lasso_magic_wand_and_boolean_ops() {
    let size = CanvasSize::new(16, 16).expect("16x16");

    // Zero-area rect produces empty mask without panic.
    let empty_rect = SelectionMask::from_rect(size, 4, 4, 0, 5, false, false);
    assert!(empty_rect.is_empty());
    assert_eq!(empty_rect.selected_count(), 0);

    // Normal rect + subtract.
    let mut mask = SelectionMask::from_rect(size, 2, 2, 4, 4, false, false);
    assert_eq!(mask.selected_count(), 16);
    let hole = SelectionMask::from_rect(size, 3, 3, 2, 2, false, false);
    mask.combine(&hole, SelectionOp::Subtract).expect("sub");
    assert_eq!(mask.selected_count(), 12);
    assert!(!mask.contains(3, 3));
    assert!(mask.contains(2, 2));

    // Lasso triangle (pure integer scanline fill).
    let lasso = SelectionMask::from_lasso(size, &[(2, 2), (10, 2), (2, 10)], false, false);
    assert!(lasso.contains(3, 3));
    assert!(!lasso.contains(9, 9));

    // Magic wand selects contiguous region.
    let mut doc = Document::new(size, ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    let green = rgba(20, 220, 40);
    draw_rect(
        &mut doc,
        layer,
        frame,
        1,
        1,
        3,
        3,
        ShapeFillMode::Filled,
        &BrushFill::Solid(green),
        &ToolOptions::default(),
    )
    .expect("box1");
    draw_rect(
        &mut doc,
        layer,
        frame,
        10,
        10,
        11,
        11,
        ShapeFillMode::Filled,
        &BrushFill::Solid(green),
        &ToolOptions::default(),
    )
    .expect("box2");

    let wand_contig =
        SelectionMask::from_magic_wand(&doc, layer, frame, 2, 2, Connectivity::Four, true, 0)
            .expect("wand contig");
    assert_eq!(wand_contig.selected_count(), 9);
    assert!(!wand_contig.contains(10, 10));

    let wand_global =
        SelectionMask::from_magic_wand(&doc, layer, frame, 2, 2, Connectivity::Four, false, 0)
            .expect("wand global");
    assert_eq!(wand_global.selected_count(), 13);
    assert!(wand_global.contains(10, 10));
}

#[test]
fn lossless_flip_rot90_and_cyclic_tile_offset_round_trips() {
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    doc.set_pixel(layer, frame, 1, 2, rgba(255, 0, 0))
        .expect("p1");
    doc.set_pixel(layer, frame, 5, 1, rgba(0, 255, 0))
        .expect("p2");
    doc.set_pixel(layer, frame, 2, 6, rgba(0, 0, 255))
        .expect("p3");

    let orig_hash = doc.composite_frame_hash(0).expect("orig");

    // Flip H twice -> exact identity.
    flip_cel(&mut doc, layer, frame, FlipAxis::Horizontal, None).expect("fh1");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 6, 2).expect("flipped"),
        rgba(255, 0, 0)
    );
    flip_cel(&mut doc, layer, frame, FlipAxis::Horizontal, None).expect("fh2");
    assert_eq!(doc.composite_frame_hash(0).expect("after fh2"), orig_hash);

    // Flip V twice -> exact identity.
    flip_cel(&mut doc, layer, frame, FlipAxis::Vertical, None).expect("fv1");
    flip_cel(&mut doc, layer, frame, FlipAxis::Vertical, None).expect("fv2");
    assert_eq!(doc.composite_frame_hash(0).expect("after fv2"), orig_hash);

    // 4x Cw90 -> exact identity; Cw90 + Ccw90 -> exact identity; 2x Rot180 -> exact identity.
    for _ in 0..4 {
        rotate_cel_90(&mut doc, layer, frame, Rotate90::Cw90, None).expect("cw90");
    }
    assert_eq!(
        doc.composite_frame_hash(0).expect("after 4x cw90"),
        orig_hash
    );

    rotate_cel_90(&mut doc, layer, frame, Rotate90::Cw90, None).expect("cw");
    rotate_cel_90(&mut doc, layer, frame, Rotate90::Ccw90, None).expect("ccw");
    assert_eq!(doc.composite_frame_hash(0).expect("cw+ccw"), orig_hash);

    rotate_cel_90(&mut doc, layer, frame, Rotate90::Rot180, None).expect("r180_1");
    rotate_cel_90(&mut doc, layer, frame, Rotate90::Rot180, None).expect("r180_2");
    assert_eq!(doc.composite_frame_hash(0).expect("2x r180"), orig_hash);

    // Cyclic tile offset (dx, dy) + (-dx, -dy) -> exact identity.
    tile_offset_cel(&mut doc, layer, frame, 3, -5, None).expect("off+");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 4, 5).expect("shifted"),
        rgba(255, 0, 0)
    );
    tile_offset_cel(&mut doc, layer, frame, -3, 5, None).expect("off-");
    assert_eq!(doc.composite_frame_hash(0).expect("after off-"), orig_hash);
}

#[test]
fn palette_swap_remap_quantize_and_command_bus_undo() {
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Indexed4).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    doc.set_palette_entry(1, Rgba8::new(255, 0, 0, 255))
        .expect("red");
    doc.set_palette_entry(2, Rgba8::new(0, 0, 255, 255))
        .expect("blue");
    doc.set_palette_entry(3, Rgba8::new(0, 255, 0, 255))
        .expect("green");
    doc.set_pixel(layer, frame, 0, 0, PixelValue::Index(1))
        .expect("p0");
    doc.set_pixel(layer, frame, 1, 0, PixelValue::Index(2))
        .expect("p1");

    // Swap palette entries 1 and 2 with pixel remap preserves rendered RGBA!
    let before_rgba = doc.composite_frame_hash(0).expect("before swap");
    palette_swap(&mut doc, 1, 2, true).expect("swap");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 0, 0).expect("p0"),
        PixelValue::Index(2)
    );
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 1, 0).expect("p1"),
        PixelValue::Index(1)
    );
    assert_eq!(
        doc.composite_frame_hash(0).expect("after swap"),
        before_rgba
    );

    // Remap index 2 -> 3, index 1 -> 1.
    let mut map: Vec<u8> = (0..16).collect();
    map[2] = 3;
    palette_remap(&mut doc, &map).expect("remap");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 0, 0).expect("p0"),
        PixelValue::Index(3)
    );

    // Quantize an Rgba32 document onto a 2-color palette via CommandBus and undo cleanly.
    let mut rgba_doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("doc");
    let rl = rgba_doc.root_layers()[0];
    let rf = rgba_doc.frame_id(0).expect("f0");
    rgba_doc
        .set_pixel(rl, rf, 0, 0, rgba(240, 10, 10))
        .expect("near red");
    rgba_doc
        .set_pixel(rl, rf, 1, 0, rgba(10, 10, 240))
        .expect("near blue");

    let mut bus = CommandBus::new(rgba_doc, HistoryLimits::default()).expect("bus");
    let before_q = bus.doc().composite_frame_hash(0).expect("before q");
    let target_pal = Palette::new(
        ColorMode::Indexed4,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(255, 0, 0, 255),
            Rgba8::new(0, 0, 255, 255),
        ],
        Some(0),
    )
    .expect("target pal");

    bus.execute(
        ActorId::Human,
        None,
        PixelCommand::PaletteQuantize {
            target_palette: target_pal,
            dither: Some(BayerMatrix::Bayer2x2),
        },
    )
    .expect("quantize");
    assert_eq!(
        eyedropper_cel(bus.doc(), rl, rf, 0, 0).expect("q0"),
        rgba(255, 0, 0)
    );
    assert_eq!(
        eyedropper_cel(bus.doc(), rl, rf, 1, 0).expect("q1"),
        rgba(0, 0, 255)
    );

    bus.undo(ActorId::Human).expect("undo quantize");
    assert_eq!(
        bus.doc().composite_frame_hash(0).expect("after undo"),
        before_q
    );
    // Also test direct palette_quantize on Indexed8.
    let mut idx_doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Indexed8).expect("doc");
    let il = idx_doc.root_layers()[0];
    let if0 = idx_doc.frame_id(0).expect("f0");
    idx_doc
        .set_palette_entry(1, Rgba8::new(250, 20, 20, 255))
        .expect("e1");
    idx_doc
        .set_pixel(il, if0, 0, 0, PixelValue::Index(1))
        .expect("ip");
    let small_pal = Palette::new(
        ColorMode::Indexed8,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(0, 0, 255, 255),
            Rgba8::new(255, 0, 0, 255),
        ],
        Some(0),
    )
    .expect("small pal");
    palette_quantize(&mut idx_doc, small_pal, None).expect("idx quantize");
    assert_eq!(
        eyedropper_cel(&idx_doc, il, if0, 0, 0).expect("q idx"),
        PixelValue::Index(2)
    );
}

#[test]
fn review_regressions_lasso_ellipse_mirror_flood_clip_and_palette_bounds() {
    let size = CanvasSize::new(16, 16).expect("16x16");

    // 1. Lasso exact column alignment and CW == CCW winding invariance.
    let box_cw = [(2, 2), (6, 2), (6, 6), (2, 6)];
    let box_ccw = [(2, 2), (2, 6), (6, 6), (6, 2)];
    let m_cw = SelectionMask::from_lasso(size, &box_cw, false, false);
    let m_ccw = SelectionMask::from_lasso(size, &box_ccw, false, false);
    assert_eq!(m_cw, m_ccw);
    assert_eq!(m_cw.selected_count(), 16);
    assert!(!m_cw.contains(1, 2));
    assert!(m_cw.contains(2, 2));
    assert!(m_cw.contains(5, 5));
    assert!(!m_cw.contains(6, 2));

    let tri_cw = [(1, 1), (9, 3), (3, 11)];
    let tri_ccw = [(1, 1), (3, 11), (9, 3)];
    assert_eq!(
        SelectionMask::from_lasso(size, &tri_cw, false, false),
        SelectionMask::from_lasso(size, &tri_ccw, false, false)
    );

    // 2. Tall narrow ellipse includes both top (y=0) and bottom (y=10) tip rows.
    let mut doc = Document::new(size, ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    let frame = doc.frame_id(0).expect("f0");
    let white = rgba(255, 255, 255);
    draw_ellipse(
        &mut doc,
        layer,
        frame,
        2,
        0,
        3,
        10,
        ShapeFillMode::Outline,
        &BrushFill::Solid(white),
        &ToolOptions::default(),
    )
    .expect("tall ellipse");
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 2, 0).expect("top"),
        white
    );
    assert_eq!(
        eyedropper_cel(&doc, layer, frame, 2, 10).expect("bottom"),
        white
    );

    // 3. Flood fill clipped to 1-bit selection mask never paints outside the mask.
    let mut fdoc = Document::new(size, ColorMode::Rgba32).expect("fdoc");
    let fl = fdoc.root_layers()[0];
    let ff = fdoc.frame_id(0).expect("f0");
    let clip = SelectionMask::from_rect(size, 2, 2, 3, 3, false, false);
    flood_fill(
        &mut fdoc,
        fl,
        ff,
        3,
        3,
        Connectivity::Four,
        0,
        &BrushFill::Solid(rgba(10, 200, 30)),
        &ToolOptions {
            mirror: MirrorMode::None,
            selection: Some(clip),
        },
    )
    .expect("clipped fill");
    assert_eq!(
        eyedropper_cel(&fdoc, fl, ff, 2, 2).expect("in"),
        rgba(10, 200, 30)
    );
    assert_eq!(
        eyedropper_cel(&fdoc, fl, ff, 1, 2).expect("out"),
        PixelValue::Rgba(Rgba8::TRANSPARENT)
    );

    // 4. Mirror Horizontal, Vertical, and custom axis_x/axis_y.
    let mut mdoc = Document::new(size, ColorMode::Rgba32).expect("mdoc");
    let ml = mdoc.root_layers()[0];
    let mf = mdoc.frame_id(0).expect("f0");
    let cyan = rgba(0, 255, 255);
    draw_pencil(
        &mut mdoc,
        ml,
        mf,
        &[(2, 3)],
        false,
        &BrushFill::Solid(cyan),
        &ToolOptions {
            mirror: MirrorMode::Horizontal { axis_x: Some(5) },
            selection: None,
        },
    )
    .expect("mirror h custom");
    assert_eq!(eyedropper_cel(&mdoc, ml, mf, 2, 3).expect("orig"), cyan);
    assert_eq!(
        eyedropper_cel(&mdoc, ml, mf, 8, 3).expect("reflected"),
        cyan
    );

    draw_pencil(
        &mut mdoc,
        ml,
        mf,
        &[(1, 2)],
        false,
        &BrushFill::Solid(cyan),
        &ToolOptions {
            mirror: MirrorMode::Vertical { axis_y: Some(6) },
            selection: None,
        },
    )
    .expect("mirror v custom");
    assert_eq!(
        eyedropper_cel(&mdoc, ml, mf, 1, 10).expect("reflected v"),
        cyan
    );

    // 5. palette_swap with transparent_index and remap_pixels = false preserves opaque color.
    let mut pdoc = Document::new(size, ColorMode::Indexed4).expect("pdoc");
    pdoc.set_palette_entry(1, Rgba8::new(0, 0, 255, 255))
        .expect("blue");
    palette_swap(&mut pdoc, 0, 1, false).expect("swap 0<->1 no remap");
    assert_eq!(pdoc.palette().transparent_index(), Some(1));
    assert_eq!(pdoc.palette().resolve(0), Rgba8::new(0, 0, 255, 255));
    assert_eq!(pdoc.palette().resolve(1), Rgba8::TRANSPARENT);

    // 6. palette_quantize fails closed on >256 Rgba32 palette and all-transparent palette.
    let mut qdoc = Document::new(size, ColorMode::Rgba32).expect("qdoc");
    let huge_pal = Palette::new(ColorMode::Rgba32, vec![Rgba8::WHITE; 257], None).expect("huge");
    assert!(matches!(
        palette_quantize(&mut qdoc, huge_pal, None),
        Err(CoreError::PaletteSizeExceeded {
            max_entries: 256,
            len: 257
        })
    ));
    let all_trans =
        Palette::new(ColorMode::Rgba32, vec![Rgba8::TRANSPARENT], Some(0)).expect("trans");
    assert_eq!(
        palette_quantize(&mut qdoc, all_trans, None),
        Err(CoreError::InvalidPaletteRemap)
    );
}
