//! Deterministic simulation fixtures (`--features sim`; zero sim symbols in release).

use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use crate::{
    ActorId, BayerMatrix, BlendMode, BrushFill, CanvasSize, ColorMode, CommandBus, Connectivity,
    Document, FlipAxis, HistoryLimits, LayerKind, MirrorMode, Palette, PixelCommand, PixelEdit,
    PixelEvent, PixelValue, RampAxis, Rgba8, Rotate90, SelectionMask, SelectionOp, ShapeFillMode,
    TagDirection, ToolOptions, eyedropper_cel, eyedropper_composite,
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

/// Deterministic `PIX-03` event-log replay parity hash across Human + Agent batch bursts,
/// atomic single-keystroke undo, redo, abort, compaction, and full `replay_events` verification.
///
/// Used by Tier 3 Sim to verify bit-exact native == `wasm32-unknown-unknown` event replay parity.
pub fn command_bus_replay_parity_hash() -> [u8; 32] {
    let initial_doc =
        Document::new(CanvasSize::new(32, 32).expect("32x32"), ColorMode::Rgba32).expect("doc");
    let limits = HistoryLimits::new(8, true).expect("limits");
    let mut bus = CommandBus::new(initial_doc.clone(), limits).expect("bus");
    let mut events: Vec<PixelEvent> = Vec::new();

    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");
    let agent = ActorId::agent("sim-agent-01").expect("agent");

    // 1. Human base strokes.
    events.push(
        bus.execute(
            ActorId::Human,
            None,
            PixelCommand::SetWrap {
                wrap_x: true,
                wrap_y: true,
            },
        )
        .expect("wrap"),
    );
    events.push(
        bus.execute(
            ActorId::Human,
            None,
            PixelCommand::PaintPixels {
                layer_id: layer0,
                frame_id: frame0,
                pixels: vec![
                    PixelEdit {
                        x: 0,
                        y: 0,
                        value: PixelValue::Rgba(Rgba8::new(200, 100, 50, 255)),
                    },
                    PixelEdit {
                        x: -1,
                        y: -1,
                        value: PixelValue::Rgba(Rgba8::new(50, 150, 250, 255)),
                    },
                ],
            },
        )
        .expect("human paint"),
    );

    // 2. Agent batch 1 (committed, undone, then redone).
    let (b1, ev) = bus
        .begin_batch(agent.clone(), "agent-layer-burst")
        .expect("b1");
    events.push(ev);
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::AddLayer {
                name: "glow".to_string(),
                kind: LayerKind::Image,
                parent: None,
            },
        )
        .expect("add layer"),
    );
    let glow = *bus.doc().root_layers().last().expect("glow layer");
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::SetLayerBlendMode {
                layer_id: glow,
                blend_mode: BlendMode::Add,
            },
        )
        .expect("blend"),
    );
    for i in 0..8i32 {
        events.push(
            bus.execute(
                agent.clone(),
                Some(b1),
                PixelCommand::SetPixel {
                    layer_id: glow,
                    frame_id: frame0,
                    x: i * 3,
                    y: i * 2 + 1,
                    value: PixelValue::Rgba(Rgba8::new(40, 80, 160, 200)),
                },
            )
            .expect("agent px"),
        );
    }
    events.push(bus.commit_batch(agent.clone(), b1).expect("commit b1"));

    // 3. Agent batch 2 (aborted cleanly).
    let (b2, ev) = bus.begin_batch(agent.clone(), "aborted-draft").expect("b2");
    events.push(ev);
    events.push(
        bus.execute(
            agent.clone(),
            Some(b2),
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: 10,
                y: 10,
                value: PixelValue::Rgba(Rgba8::new(255, 0, 0, 255)),
            },
        )
        .expect("draft px"),
    );
    events.push(bus.abort_batch(agent.clone(), b2).expect("abort b2"));

    // 4. Undo agent batch 1 atomically, then redo it, then trigger history compaction.
    events.push(bus.undo(ActorId::Human).expect("undo b1"));
    events.push(bus.redo(ActorId::Human).expect("redo b1"));
    for i in 0..10i32 {
        events.push(
            bus.execute(
                ActorId::Human,
                None,
                PixelCommand::SetPixel {
                    layer_id: layer0,
                    frame_id: frame0,
                    x: i + 4,
                    y: 20,
                    value: PixelValue::Rgba(Rgba8::new((i * 20) as u8, 220, 90, 255)),
                },
            )
            .expect("compact px"),
        );
    }

    // 5. Replay the entire event log from scratch and verify bit-exact match.
    let replayed =
        CommandBus::replay_events(initial_doc, limits, &events).expect("replay must succeed");
    assert_eq!(replayed.doc(), bus.doc());

    let live_hash = bus.state_hash().expect("live hash");
    let replayed_hash = replayed.state_hash().expect("replayed hash");
    assert_eq!(live_hash, replayed_hash);
    replayed_hash
}

/// Deterministic `PIX-05` scripted tool-chain replay hash exercising all drawing, selection,
/// transform, and palette tools across `Rgba32` and `Indexed8` documents via [`CommandBus`].
///
/// Used by Tier 3 Sim to verify bit-exact native == `wasm32-unknown-unknown` parity.
pub fn toolset_replay_parity_hash() -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();

    // 1. Rgba32 wrapped canvas tool-chain through CommandBus + full event replay.
    let initial_rgba =
        Document::new(CanvasSize::new(32, 32).expect("32x32"), ColorMode::Rgba32).expect("doc");
    let limits = HistoryLimits::new(32, true).expect("limits");
    let mut bus = CommandBus::new(initial_rgba.clone(), limits).expect("bus");
    let mut events: Vec<PixelEvent> = Vec::new();
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");
    let agent = ActorId::agent("pix05-sim").expect("agent");

    events.push(
        bus.execute(
            ActorId::Human,
            None,
            PixelCommand::SetWrap {
                wrap_x: true,
                wrap_y: true,
            },
        )
        .expect("wrap"),
    );

    let (b1, ev) = bus
        .begin_batch(agent.clone(), "pix05-tool-chain")
        .expect("b1");
    events.push(ev);

    // Pixel-perfect pencil with quad mirror crossing canvas edge.
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::DrawPencil {
                layer_id: layer0,
                frame_id: frame0,
                points: vec![(-2, 1), (-1, 1), (-1, 2), (0, 2), (0, 3), (3, 6)],
                pixel_perfect: true,
                fill: BrushFill::Solid(PixelValue::Rgba(Rgba8::new(220, 60, 80, 255))),
                options: ToolOptions {
                    mirror: MirrorMode::Quad {
                        axis_x: None,
                        axis_y: None,
                    },
                    selection: None,
                },
            },
        )
        .expect("pencil"),
    );

    // Crisp rect outline + filled midpoint ellipse with Bayer 4x4 dither.
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::DrawRect {
                layer_id: layer0,
                frame_id: frame0,
                x0: 4,
                y0: 4,
                x1: 27,
                y1: 27,
                mode: ShapeFillMode::Outline,
                fill: BrushFill::Solid(PixelValue::Rgba(Rgba8::new(40, 200, 120, 255))),
                options: ToolOptions::default(),
            },
        )
        .expect("rect"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::DrawEllipse {
                layer_id: layer0,
                frame_id: frame0,
                x0: 8,
                y0: 8,
                x1: 23,
                y1: 23,
                mode: ShapeFillMode::Filled,
                fill: BrushFill::BayerDither {
                    matrix: BayerMatrix::Bayer4x4,
                    primary: PixelValue::Rgba(Rgba8::new(240, 210, 80, 255)),
                    secondary: PixelValue::Rgba(Rgba8::new(60, 90, 200, 255)),
                    density: 140,
                },
                options: ToolOptions::default(),
            },
        )
        .expect("ellipse"),
    );

    // Lasso selection clipped flood fill + Bayer 8x8 ramp line.
    let mut sel =
        SelectionMask::from_lasso(bus.doc().size(), &[(2, 2), (30, 2), (16, 30)], true, true);
    let sub = SelectionMask::from_rect(bus.doc().size(), 12, 12, 6, 6, true, true);
    sel.combine(&sub, SelectionOp::Subtract).expect("sub");

    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::FloodFill {
                layer_id: layer0,
                frame_id: frame0,
                x: 6,
                y: 6,
                connectivity: Connectivity::Four,
                tolerance: 0,
                fill: BrushFill::BayerRamp {
                    matrix: BayerMatrix::Bayer8x8,
                    ramp: vec![
                        PixelValue::Rgba(Rgba8::new(20, 30, 70, 255)),
                        PixelValue::Rgba(Rgba8::new(90, 140, 210, 255)),
                        PixelValue::Rgba(Rgba8::new(220, 240, 255, 255)),
                    ],
                    axis: RampAxis::Diagonal,
                    start: 4,
                    end: 48,
                },
                options: ToolOptions {
                    mirror: MirrorMode::None,
                    selection: Some(sel.clone()),
                },
            },
        )
        .expect("flood"),
    );

    // Bresenham line + eraser stroke + transforms (flip, rot90, cyclic tile-offset).
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::DrawLine {
                layer_id: layer0,
                frame_id: frame0,
                x0: -4,
                y0: 15,
                x1: 35,
                y1: 15,
                fill: BrushFill::Solid(PixelValue::Rgba(Rgba8::WHITE)),
                options: ToolOptions::default(),
            },
        )
        .expect("line"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::DrawEraser {
                layer_id: layer0,
                frame_id: frame0,
                points: vec![(14, 14), (15, 14), (15, 15), (16, 15)],
                pixel_perfect: true,
                options: ToolOptions::default(),
            },
        )
        .expect("eraser"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::FlipCel {
                layer_id: layer0,
                frame_id: frame0,
                axis: FlipAxis::Horizontal,
                selection: None,
            },
        )
        .expect("flip"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::RotateCel90 {
                layer_id: layer0,
                frame_id: frame0,
                rotation: Rotate90::Cw90,
                selection: None,
            },
        )
        .expect("rot90"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(b1),
            PixelCommand::TileOffsetCel {
                layer_id: layer0,
                frame_id: frame0,
                dx: 11,
                dy: -7,
                selection: None,
            },
        )
        .expect("tile offset"),
    );
    events.push(bus.commit_batch(agent, b1).expect("commit b1"));

    // Verify eyedropper + magic wand read consistency and full replay parity.
    let sampled = eyedropper_cel(bus.doc(), layer0, frame0, -5, 40).expect("eyedropper");
    let comp_sampled = eyedropper_composite(bus.doc(), 0, -5, 40).expect("comp eyedropper");
    let wand = SelectionMask::from_magic_wand(
        bus.doc(),
        layer0,
        frame0,
        10,
        10,
        Connectivity::Eight,
        true,
        16,
    )
    .expect("wand");
    hasher.update(&comp_sampled.to_bytes());
    hasher.update(&wand.selected_count().to_le_bytes());
    if let PixelValue::Rgba(c) = sampled {
        hasher.update(&c.to_bytes());
    }

    let replayed = CommandBus::replay_events(initial_rgba, limits, &events).expect("replay");
    assert_eq!(replayed.doc(), bus.doc());
    hasher.update(&replayed.state_hash().expect("rgba state hash"));

    // 2. Indexed8 palette swap, remap, and Bayer 2x2 quantize parity.
    let mut idx_doc =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed8).expect("doc");
    idx_doc
        .set_palette_entry(1, Rgba8::new(240, 30, 30, 255))
        .expect("p1");
    idx_doc
        .set_palette_entry(2, Rgba8::new(30, 240, 60, 255))
        .expect("p2");
    idx_doc
        .set_palette_entry(3, Rgba8::new(40, 80, 240, 255))
        .expect("p3");
    let il = idx_doc.root_layers()[0];
    let if0 = idx_doc.frame_id(0).expect("f0");
    let mut idx_bus = CommandBus::new(idx_doc, limits).expect("idx bus");
    idx_bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::DrawRect {
                layer_id: il,
                frame_id: if0,
                x0: 0,
                y0: 0,
                x1: 15,
                y1: 15,
                mode: ShapeFillMode::Filled,
                fill: BrushFill::BayerRamp {
                    matrix: BayerMatrix::Bayer2x2,
                    ramp: vec![
                        PixelValue::Index(1),
                        PixelValue::Index(2),
                        PixelValue::Index(3),
                    ],
                    axis: RampAxis::Horizontal,
                    start: 0,
                    end: 15,
                },
                options: ToolOptions::default(),
            },
        )
        .expect("idx ramp");
    idx_bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::PaletteSwap {
                index_a: 1,
                index_b: 3,
                remap_pixels: true,
            },
        )
        .expect("swap");
    let mut mapping: Vec<u8> = (0u8..=255).collect();
    mapping[2] = 3;
    idx_bus
        .execute(ActorId::Human, None, PixelCommand::PaletteRemap { mapping })
        .expect("remap");
    let target_pal = Palette::new(
        ColorMode::Indexed8,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(255, 0, 0, 255),
            Rgba8::new(0, 0, 255, 255),
        ],
        Some(0),
    )
    .expect("target pal");
    idx_bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::PaletteQuantize {
                target_palette: target_pal,
                dither: Some(BayerMatrix::Bayer2x2),
            },
        )
        .expect("quantize");
    hasher.update(&idx_bus.state_hash().expect("idx hash"));

    *hasher.finalize().as_bytes()
}

/// Deterministic `PIX-07` Tier 3 Sim scenario: exercises integer-ms timeline playback across
/// `Forward`, `Reverse`, and `PingPong` tags, live frame deletion, `u64::MAX` delta wrapping,
/// and multi-frame onion-skin compositing, returning a single cross-target BLAKE3 digest.
pub fn timeline_playback_parity_hash() -> [u8; 32] {
    use crate::{OnionSkinConfig, OnionSkinPlacement, TimelinePlayer, composite_onion_skin_in_tag};

    let mut doc =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32).expect("doc");
    let layer = doc.root_layers()[0];
    doc.set_frame_duration(0, 60).expect("d0");
    let f0 = doc.frame_id(0).expect("f0");
    let f1 = doc.add_frame(80).expect("f1");
    let f2 = doc.add_frame(120).expect("f2");
    let f3 = doc.add_frame(40).expect("f3");
    let f4 = doc.add_frame(100).expect("f4");

    let frames_and_colors = [
        (f0, Rgba8::new(255, 64, 64, 255)),
        (f1, Rgba8::new(64, 255, 64, 255)),
        (f2, Rgba8::new(64, 64, 255, 255)),
        (f3, Rgba8::new(255, 255, 64, 255)),
        (f4, Rgba8::new(255, 64, 255, 255)),
    ];
    for (idx, (fid, color)) in frames_and_colors.iter().enumerate() {
        let x = (idx as i32) * 2 + 2;
        doc.set_pixel(layer, *fid, x, 4, PixelValue::Rgba(*color))
            .expect("px1");
        doc.set_pixel(layer, *fid, 8, 8, PixelValue::Rgba(*color))
            .expect("px2");
    }

    doc.add_tag("fwd", 0, 3, TagDirection::Forward)
        .expect("fwd");
    doc.add_tag("rev", 1, 4, TagDirection::Reverse)
        .expect("rev");
    doc.add_tag("pp", 0, 4, TagDirection::PingPong).expect("pp");

    let mut hasher = blake3::Hasher::new();
    let mut player = TimelinePlayer::new();
    let onion_behind = OnionSkinConfig::default();
    let onion_front = OnionSkinConfig {
        prev_frames: 2,
        next_frames: 2,
        loop_range: true,
        placement: OnionSkinPlacement::InFront,
        ..OnionSkinConfig::default()
    };

    for (tag_name, deltas) in [
        ("fwd", &[30u64, 40, 150, 999, u64::MAX][..]),
        ("rev", &[50u64, 70, 200, 1_234, 80][..]),
        ("pp", &[60u64, 80, 120, 40, 100, 100, 40, 120, 500][..]),
    ] {
        player.set_tag(&doc, Some(tag_name)).expect("set tag");
        player.play();
        for &d in deltas {
            let tick = player.advance_ms(&doc, d);
            hasher.update(&(tick.frame_index as u64).to_le_bytes());
            hasher.update(&(tick.sequence_pos as u64).to_le_bytes());
            hasher.update(&tick.loops_completed.to_le_bytes());
            hasher.update(&player.accumulated_ms().to_le_bytes());
            let frame_buf = player
                .render_current_frame(&doc, Some(&onion_behind))
                .expect("render behind");
            hasher.update(&frame_buf.blake3_hash());
        }
        let front_buf =
            composite_onion_skin_in_tag(&doc, player.frame_index(), Some(tag_name), &onion_front)
                .expect("render front");
        hasher.update(&front_buf.blake3_hash());
    }

    // Live frame deletion during active playback.
    player.set_tag(&doc, Some("pp")).expect("set pp");
    player.play();
    let _ = player.advance_ms(&doc, 300);
    doc.remove_frame(2).expect("remove frame 2");
    let post_del = player.advance_ms(&doc, 150);
    hasher.update(&(post_del.frame_index as u64).to_le_bytes());
    hasher.update(&post_del.loops_completed.to_le_bytes());
    let final_buf = player
        .render_current_frame(&doc, Some(&onion_behind))
        .expect("final render");
    hasher.update(&final_buf.blake3_hash());

    *hasher.finalize().as_bytes()
}
