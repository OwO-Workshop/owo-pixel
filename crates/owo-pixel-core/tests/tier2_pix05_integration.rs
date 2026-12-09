use owo_pixel_core::{
    ActorId, BayerMatrix, BrushFill, CanvasSize, ColorMode, CommandBus, Connectivity, Document,
    FlipAxis, HistoryLimits, MirrorMode, PixelCommand, PixelEvent, PixelValue, Rgba8, Rotate90,
    SelectionMask, ShapeFillMode, ToolOptions, draw_ellipse, draw_line, draw_pencil, draw_rect,
    eyedropper_cel, flood_fill, tile_offset_cel,
};

fn rgba(r: u8, g: u8, b: u8) -> PixelValue {
    PixelValue::Rgba(Rgba8::new(r, g, b, 255))
}

#[test]
fn tile_wrap_strokes_primitives_and_flood_fill_have_zero_seam_artifacts() {
    // Compare a shape/stroke/fill drawn across the (0,0)/(15,15) toroidal seam against
    // the exact same operations drawn in the canvas interior and shifted by (+8, +8).
    let size = CanvasSize::new(16, 16).expect("16x16");

    let mut seam_doc = Document::new(size, ColorMode::Rgba32).expect("seam doc");
    seam_doc.set_wrap(true, true);
    let sl = seam_doc.root_layers()[0];
    let sf = seam_doc.frame_id(0).expect("f0");

    let mut interior_doc = Document::new(size, ColorMode::Rgba32).expect("interior doc");
    interior_doc.set_wrap(true, true);
    let il = interior_doc.root_layers()[0];
    let if0 = interior_doc.frame_id(0).expect("f0");

    let wall = BrushFill::Solid(rgba(20, 40, 60));
    let fill = BrushFill::Solid(rgba(220, 140, 40));
    let line_c = BrushFill::Solid(rgba(40, 220, 160));

    // Seam doc: 7x7 rect outline centered across the (15,15)-(0,0) corner: (-3,-3)..=(3,3)
    draw_rect(
        &mut seam_doc,
        sl,
        sf,
        -3,
        -3,
        3,
        3,
        ShapeFillMode::Outline,
        &wall,
        &ToolOptions::default(),
    )
    .expect("seam rect");
    // Flood fill inside the wrapped rect from (-1, -1) -> must fill across both X and Y seams!
    flood_fill(
        &mut seam_doc,
        sl,
        sf,
        -1,
        -1,
        Connectivity::Four,
        0,
        &fill,
        &ToolOptions::default(),
    )
    .expect("seam flood");
    // Diagonal wrapped pencil stroke crossing x=15->0 and y=15->0.
    draw_pencil(
        &mut seam_doc,
        sl,
        sf,
        &[
            (-2, -2),
            (-1, -2),
            (-1, -1),
            (0, -1),
            (0, 0),
            (1, 0),
            (1, 1),
        ],
        true,
        &line_c,
        &ToolOptions::default(),
    )
    .expect("seam pencil");

    // Interior doc: identical operations offset by (+8, +8), then tile_offset_cel(-8, -8).
    draw_rect(
        &mut interior_doc,
        il,
        if0,
        5,
        5,
        11,
        11,
        ShapeFillMode::Outline,
        &wall,
        &ToolOptions::default(),
    )
    .expect("interior rect");
    flood_fill(
        &mut interior_doc,
        il,
        if0,
        7,
        7,
        Connectivity::Four,
        0,
        &fill,
        &ToolOptions::default(),
    )
    .expect("interior flood");
    draw_pencil(
        &mut interior_doc,
        il,
        if0,
        &[(6, 6), (7, 6), (7, 7), (8, 7), (8, 8), (9, 8), (9, 9)],
        true,
        &line_c,
        &ToolOptions::default(),
    )
    .expect("interior pencil");
    tile_offset_cel(&mut interior_doc, il, if0, -8, -8, None).expect("shift to seam");

    assert_eq!(
        seam_doc.composite_frame_hash(0).expect("seam hash"),
        interior_doc.composite_frame_hash(0).expect("interior hash"),
        "wrapped stroke/rect/flood-fill must be bit-identical to interior + cyclic tile offset"
    );

    // Also verify wrapped Bresenham line and midpoint ellipse wrap across edges cleanly.
    draw_line(
        &mut seam_doc,
        sl,
        sf,
        14,
        2,
        18,
        2,
        &BrushFill::Solid(rgba(255, 0, 255)),
        &ToolOptions::default(),
    )
    .expect("wrapped line");
    assert_eq!(
        eyedropper_cel(&seam_doc, sl, sf, 0, 2).expect("wrapped x=0"),
        rgba(255, 0, 255)
    );
    assert_eq!(
        eyedropper_cel(&seam_doc, sl, sf, 2, 2).expect("wrapped x=2"),
        rgba(255, 0, 255)
    );

    draw_ellipse(
        &mut seam_doc,
        sl,
        sf,
        13,
        13,
        18,
        18,
        ShapeFillMode::Filled,
        &BrushFill::Solid(rgba(10, 250, 10)),
        &ToolOptions::default(),
    )
    .expect("wrapped ellipse");
    assert_eq!(
        eyedropper_cel(&seam_doc, sl, sf, 0, 0).expect("ellipse wrap center"),
        rgba(10, 250, 10)
    );
}

#[test]
fn command_bus_agent_tool_batch_atomic_undo_redo_and_replay() {
    let initial =
        Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32).expect("doc");
    let limits = HistoryLimits::new(16, true).expect("limits");
    let mut bus = CommandBus::new(initial.clone(), limits).expect("bus");
    let layer = bus.doc().root_layers()[0];
    let frame = bus.doc().frame_id(0).expect("f0");
    let agent = ActorId::agent("artist-agent").expect("agent");
    let mut events: Vec<PixelEvent> = Vec::new();

    let empty_hash = bus.doc().composite_frame_hash(0).expect("empty");

    let (batch, ev) = bus.begin_batch(agent.clone(), "draw-icon").expect("begin");
    events.push(ev);

    events.push(
        bus.execute(
            agent.clone(),
            Some(batch),
            PixelCommand::SetWrap {
                wrap_x: true,
                wrap_y: true,
            },
        )
        .expect("wrap"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(batch),
            PixelCommand::DrawEllipse {
                layer_id: layer,
                frame_id: frame,
                x0: 2,
                y0: 2,
                x1: 13,
                y1: 13,
                mode: ShapeFillMode::Filled,
                fill: BrushFill::BayerDither {
                    matrix: BayerMatrix::Bayer4x4,
                    primary: rgba(250, 200, 50),
                    secondary: rgba(180, 90, 20),
                    density: 128,
                },
                options: ToolOptions {
                    mirror: MirrorMode::Horizontal { axis_x: None },
                    selection: Some(SelectionMask::from_rect(
                        bus.doc().size(),
                        1,
                        1,
                        14,
                        14,
                        true,
                        true,
                    )),
                },
            },
        )
        .expect("ellipse"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(batch),
            PixelCommand::FlipCel {
                layer_id: layer,
                frame_id: frame,
                axis: FlipAxis::Vertical,
                selection: None,
            },
        )
        .expect("flip"),
    );
    events.push(
        bus.execute(
            agent.clone(),
            Some(batch),
            PixelCommand::RotateCel90 {
                layer_id: layer,
                frame_id: frame,
                rotation: Rotate90::Cw90,
                selection: None,
            },
        )
        .expect("rot90"),
    );
    events.push(bus.commit_batch(agent, batch).expect("commit"));

    let painted_hash = bus.doc().composite_frame_hash(0).expect("painted");
    assert_ne!(painted_hash, empty_hash);

    // Single Cmd+Z reverts the entire agent tool batch atomically.
    events.push(bus.undo(ActorId::Human).expect("undo"));
    assert_eq!(
        bus.doc().composite_frame_hash(0).expect("undone"),
        empty_hash
    );

    // Redo restores the exact painted hash.
    events.push(bus.redo(ActorId::Human).expect("redo"));
    assert_eq!(
        bus.doc().composite_frame_hash(0).expect("redone"),
        painted_hash
    );

    // Full event log replay matches live bus bit-for-bit.
    let replayed = CommandBus::replay_events(initial, limits, &events).expect("replay");
    assert_eq!(
        replayed.state_hash().expect("rh"),
        bus.state_hash().expect("lh")
    );
}
