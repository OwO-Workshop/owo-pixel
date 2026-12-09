use owo_pixel_core::{
    ActorId, BatchId, BlendMode, CanvasSize, ColorMode, CommandBus, CoreError,
    DEFAULT_MAX_UNDO_BATCHES, DirtyRect, Document, HistoryLimits, LayerKind, MAX_UNDO_BATCHES,
    MIN_UNDO_BATCHES, Palette, PixelBuffer, PixelCommand, PixelEdit, PixelEventKind, PixelValue,
    Rgba8, TagDirection,
};

fn make_rgba_bus(max_undo_batches: usize) -> CommandBus {
    let doc = Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32)
        .expect("rgba32 doc");
    let limits = HistoryLimits::new(max_undo_batches, true).expect("valid history limits");
    CommandBus::new(doc, limits).expect("command bus")
}

#[test]
fn history_limits_and_actor_id_fail_closed() {
    assert_eq!(MIN_UNDO_BATCHES, 1);
    assert_eq!(MAX_UNDO_BATCHES, 500);
    assert_eq!(DEFAULT_MAX_UNDO_BATCHES, 100);

    assert!(matches!(
        HistoryLimits::new(0, true),
        Err(CoreError::LimitExceeded {
            kind: "max_undo_batches",
            ..
        })
    ));
    assert!(matches!(
        HistoryLimits::new(MAX_UNDO_BATCHES + 1, true),
        Err(CoreError::LimitExceeded {
            kind: "max_undo_batches",
            ..
        })
    ));
    assert!(HistoryLimits::new(1, true).is_ok());
    assert!(HistoryLimits::new(MAX_UNDO_BATCHES, false).is_ok());

    assert_eq!(ActorId::agent(""), Err(CoreError::InvalidActorId));
    assert_eq!(ActorId::agent("bad\0id"), Err(CoreError::InvalidActorId));
    assert_eq!(ActorId::agent("bad\nid"), Err(CoreError::InvalidActorId));
    let long = "a".repeat(129);
    assert_eq!(ActorId::agent(long), Err(CoreError::InvalidActorId));
    let ok_agent = ActorId::agent("agent-sess-42").expect("valid agent id");
    assert!(ok_agent.is_agent());
    assert!(!ok_agent.is_human());
    assert!(ActorId::Human.is_human());
}

#[test]
fn command_undo_redo_round_trip_restores_bit_exact_blake3_hash() {
    let mut bus = make_rgba_bus(64);
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");
    let red = PixelValue::Rgba(Rgba8::new(220, 40, 60, 255));
    let blue = PixelValue::Rgba(Rgba8::new(30, 80, 240, 200));

    let palette = Palette::new(
        ColorMode::Rgba32,
        vec![Rgba8::TRANSPARENT, Rgba8::new(10, 20, 30, 255)],
        Some(0),
    )
    .expect("palette");

    let mut cel_buf =
        PixelBuffer::new_empty(ColorMode::Rgba32, 3, 2, bus.doc().palette()).expect("buf");
    cel_buf.set_pixel(1, 0, red).expect("px");

    let commands = vec![
        PixelCommand::SetPixel {
            layer_id: layer0,
            frame_id: frame0,
            x: 3,
            y: 4,
            value: red,
        },
        PixelCommand::PaintPixels {
            layer_id: layer0,
            frame_id: frame0,
            pixels: vec![
                PixelEdit {
                    x: 1,
                    y: 2,
                    value: blue,
                },
                PixelEdit {
                    x: 7,
                    y: 9,
                    value: red,
                },
            ],
        },
        PixelCommand::SetLayerOpacity {
            layer_id: layer0,
            opacity: 180,
        },
        PixelCommand::SetLayerBlendMode {
            layer_id: layer0,
            blend_mode: BlendMode::Multiply,
        },
        PixelCommand::SetLayerVisible {
            layer_id: layer0,
            visible: false,
        },
        PixelCommand::SetLayerVisible {
            layer_id: layer0,
            visible: true,
        },
        PixelCommand::SetCelOpacity {
            layer_id: layer0,
            frame_id: frame0,
            opacity: 200,
        },
        PixelCommand::AddFrame { duration_ms: 120 },
        PixelCommand::AddTag {
            name: "walk".to_string(),
            from_frame: 0,
            to_frame: 1,
            direction: TagDirection::PingPong,
        },
        PixelCommand::AddLayer {
            name: "fg".to_string(),
            kind: LayerKind::Image,
            parent: None,
        },
        PixelCommand::PutCel {
            layer_id: layer0,
            frame_id: frame0,
            x: 2,
            y: 2,
            buffer: cel_buf,
        },
        PixelCommand::SetPalette { palette },
        PixelCommand::SetPaletteEntry {
            index: 2,
            color: Rgba8::new(100, 150, 200, 255),
        },
        PixelCommand::SetWrap {
            wrap_x: true,
            wrap_y: false,
        },
        PixelCommand::RemoveCel {
            layer_id: layer0,
            frame_id: frame0,
        },
    ];

    for cmd in commands {
        let before_doc = bus.doc().clone();
        let before_hash = bus.doc().composite_frame_hash(0).expect("before hash");

        let applied = bus
            .execute(ActorId::Human, None, cmd)
            .expect("command applies");
        assert!(matches!(
            applied.kind,
            PixelEventKind::CommandApplied { .. }
        ));
        assert_eq!(applied.actor, ActorId::Human);

        let after_doc = bus.doc().clone();
        let after_hash = bus.doc().composite_frame_hash(0).expect("after hash");

        let undone = bus.undo(ActorId::Human).expect("undo succeeds");
        assert!(matches!(undone.kind, PixelEventKind::Undone { .. }));
        assert_eq!(bus.doc(), &before_doc);
        assert_eq!(
            bus.doc().composite_frame_hash(0).expect("undone hash"),
            before_hash
        );

        let redone = bus.redo(ActorId::Human).expect("redo succeeds");
        assert!(matches!(redone.kind, PixelEventKind::Redone { .. }));
        assert_eq!(bus.doc(), &after_doc);
        assert_eq!(
            bus.doc().composite_frame_hash(0).expect("redone hash"),
            after_hash
        );
    }
}

#[test]
fn minimal_dirty_rect_bounds_and_transactional_failure_rollback() {
    let mut bus = make_rgba_bus(16);
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");
    let c = PixelValue::Rgba(Rgba8::new(255, 0, 128, 255));

    let ev1 = bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: 4,
                y: 5,
                value: c,
            },
        )
        .expect("set pixel");
    assert_eq!(
        ev1.dirty_rect,
        Some(DirtyRect {
            x: 4,
            y: 5,
            w: 1,
            h: 1
        })
    );

    // Repeating exact same pixel produces no visual dirty rect.
    let ev_same = bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: 4,
                y: 5,
                value: c,
            },
        )
        .expect("same pixel");
    assert_eq!(ev_same.dirty_rect, None);

    // Multi-pixel PaintPixels emits tight bounding box.
    let ev2 = bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::PaintPixels {
                layer_id: layer0,
                frame_id: frame0,
                pixels: vec![
                    PixelEdit {
                        x: 2,
                        y: 8,
                        value: c,
                    },
                    PixelEdit {
                        x: 6,
                        y: 3,
                        value: c,
                    },
                ],
            },
        )
        .expect("paint pixels");
    assert_eq!(
        ev2.dirty_rect,
        Some(DirtyRect {
            x: 2,
            y: 3,
            w: 5,
            h: 6
        })
    );

    // Failing PaintPixels midway (second pixel out-of-bounds) must leave doc, rev, and history unchanged.
    let snap_doc = bus.doc().clone();
    let snap_rev = bus.revision();
    let snap_undo = bus.undo_len();
    let err = bus.execute(
        ActorId::Human,
        None,
        PixelCommand::PaintPixels {
            layer_id: layer0,
            frame_id: frame0,
            pixels: vec![
                PixelEdit {
                    x: 0,
                    y: 0,
                    value: c,
                },
                PixelEdit {
                    x: 99,
                    y: 0,
                    value: c,
                },
            ],
        },
    );
    assert_eq!(err, Err(CoreError::OutOfBounds { x: 99, y: 0 }));
    assert_eq!(bus.doc(), &snap_doc);
    assert_eq!(bus.revision(), snap_rev);
    assert_eq!(bus.undo_len(), snap_undo);
}

#[test]
fn bounded_history_compacts_deterministically_at_max_undo_batches() {
    let mut bus = make_rgba_bus(3);
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");

    for i in 0..7u8 {
        bus.execute(
            ActorId::Human,
            None,
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: i32::from(i),
                y: 0,
                value: PixelValue::Rgba(Rgba8::new(i * 30, 10, 20, 255)),
            },
        )
        .expect("set pixel");
    }

    assert_eq!(bus.undo_len(), 3);
    assert_eq!(bus.compacted_batches(), 4);

    // Only 3 undos are possible; 4th fails closed with NothingToUndo.
    for _ in 0..3 {
        bus.undo(ActorId::Human).expect("undo");
    }
    assert_eq!(bus.undo(ActorId::Human), Err(CoreError::NothingToUndo));
    assert_eq!(bus.redo_len(), 3);
    assert_eq!(bus.undo_len(), 0);

    // Redoing all 3 restores exact final pixels.
    for _ in 0..3 {
        bus.redo(ActorId::Human).expect("redo");
    }
    assert_eq!(bus.redo(ActorId::Human), Err(CoreError::NothingToRedo));
    assert_eq!(bus.undo_len(), 3);
}

#[test]
fn batch_actor_mismatch_and_unknown_batch_fail_closed() {
    let mut bus = make_rgba_bus(10);
    let agent_a = ActorId::agent("agent-a").expect("agent-a");
    let agent_b = ActorId::agent("agent-b").expect("agent-b");
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");

    let (batch_id, _ev) = bus
        .begin_batch(agent_a.clone(), "draw tree")
        .expect("begin batch");

    assert_eq!(
        bus.begin_batch(agent_b.clone(), "nested"),
        Err(CoreError::BatchAlreadyOpen(batch_id))
    );

    assert_eq!(
        bus.execute(
            agent_b.clone(),
            Some(batch_id),
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: 1,
                y: 1,
                value: PixelValue::Rgba(Rgba8::new(1, 2, 3, 255)),
            }
        ),
        Err(CoreError::BatchActorMismatch { batch_id })
    );

    assert_eq!(
        bus.commit_batch(ActorId::Human, batch_id),
        Err(CoreError::BatchActorMismatch { batch_id })
    );
    assert_eq!(
        bus.commit_batch(agent_a.clone(), BatchId(999)),
        Err(CoreError::BatchNotFound(BatchId(999)))
    );

    bus.commit_batch(agent_a, batch_id).expect("commit");
}

#[test]
fn review_regressions_replay_tamper_abort_preserves_history_and_transparent_noop() {
    // 1. Non-canonical transparent pixel write onto empty canvas emits dirty_rect == None.
    let mut bus = make_rgba_bus(2);
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");
    let ev_noop = bus
        .execute(
            ActorId::Human,
            None,
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: 3,
                y: 3,
                value: PixelValue::Rgba(Rgba8::new(255, 10, 20, 0)),
            },
        )
        .expect("noop transparent");
    assert_eq!(ev_noop.dirty_rect, None);

    // 2. Aborting an uncollapsed agent batch at max_undo_batches preserves prior undo & redo stacks.
    let doc = Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Rgba32)
        .expect("rgba32 doc");
    let mut bus2 =
        CommandBus::new(doc.clone(), HistoryLimits::new(2, false).expect("limits")).expect("bus2");
    let l0 = bus2.doc().root_layers()[0];
    let f0 = bus2.doc().frame_id(0).expect("f0");
    let red = PixelValue::Rgba(Rgba8::new(255, 0, 0, 255));
    let mut log = Vec::new();
    for x in 0..2 {
        log.push(
            bus2.execute(
                ActorId::Human,
                None,
                PixelCommand::SetPixel {
                    layer_id: l0,
                    frame_id: f0,
                    x,
                    y: 0,
                    value: red,
                },
            )
            .expect("human px"),
        );
    }
    log.push(bus2.undo(ActorId::Human).expect("undo to populate redo"));
    assert_eq!(bus2.undo_len(), 1);
    assert_eq!(bus2.redo_len(), 1);
    let agent = ActorId::agent("agent-abort").expect("agent");
    let (bid, ev_start) = bus2.begin_batch(agent.clone(), "temp").expect("begin");
    log.push(ev_start);
    for x in 4..7 {
        log.push(
            bus2.execute(
                agent.clone(),
                Some(bid),
                PixelCommand::SetPixel {
                    layer_id: l0,
                    frame_id: f0,
                    x,
                    y: 4,
                    value: red,
                },
            )
            .expect("agent px"),
        );
    }
    log.push(bus2.abort_batch(agent, bid).expect("abort"));
    assert_eq!(bus2.undo_len(), 1);
    assert_eq!(bus2.redo_len(), 1);
    assert_eq!(bus2.compacted_batches(), 0);

    // 3. replay_events rejects tampered label/command_count fail-closed.
    let mut tampered = log.clone();
    if let Some(last) = tampered.first_mut() {
        last.revision = 999;
    }
    assert_eq!(
        CommandBus::replay_events(
            doc.clone(),
            HistoryLimits::new(2, false).expect("l"),
            &tampered
        )
        .unwrap_err(),
        CoreError::InvalidEventReplay
    );
    let mut tampered_label = log;
    if let Some(ev) = tampered_label
        .iter_mut()
        .find(|e| matches!(e.kind, PixelEventKind::BatchStarted { .. }))
        && let PixelEventKind::BatchStarted { label, .. } = &mut ev.kind
    {
        *label = "tampered".to_string();
    }
    // Replay still checks full event equality; verify Untampered label mismatch on Undone fails closed.
    let mut tampered_undone = tampered_label;
    if let Some(ev) = tampered_undone
        .iter_mut()
        .find(|e| matches!(e.kind, PixelEventKind::Undone { .. }))
        && let PixelEventKind::Undone { command_count, .. } = &mut ev.kind
    {
        *command_count = 42;
    }
    assert_eq!(
        CommandBus::replay_events(
            doc,
            HistoryLimits::new(2, false).expect("l"),
            &tampered_undone
        )
        .unwrap_err(),
        CoreError::InvalidEventReplay
    );
}
