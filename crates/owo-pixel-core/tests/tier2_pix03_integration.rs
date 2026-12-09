use owo_pixel_core::{
    ActorId, BlendMode, CanvasSize, ColorMode, CommandBus, CoreError, DirtyRect, Document,
    HistoryLimits, LayerKind, PixelCommand, PixelEdit, PixelEvent, PixelEventKind, PixelValue,
    Rgba8,
};

#[test]
fn multi_command_agent_batch_reverts_atomically_while_preserving_human_history() {
    let doc = Document::new(CanvasSize::new(32, 32).expect("32x32"), ColorMode::Rgba32)
        .expect("rgba32 doc");
    let mut bus = CommandBus::new(doc.clone(), HistoryLimits::default()).expect("bus");
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");
    let mut log: Vec<PixelEvent> = Vec::new();

    // 1. Human paints two standalone strokes (2 undo steps).
    let human_color_1 = PixelValue::Rgba(Rgba8::new(255, 200, 0, 255));
    let human_color_2 = PixelValue::Rgba(Rgba8::new(0, 220, 120, 255));
    log.push(
        bus.execute(
            ActorId::Human,
            None,
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: 1,
                y: 1,
                value: human_color_1,
            },
        )
        .expect("human 1"),
    );
    let after_human_1_hash = bus.doc().composite_frame_hash(0).expect("h1 hash");

    log.push(
        bus.execute(
            ActorId::Human,
            None,
            PixelCommand::SetPixel {
                layer_id: layer0,
                frame_id: frame0,
                x: 2,
                y: 2,
                value: human_color_2,
            },
        )
        .expect("human 2"),
    );
    let after_human_2_doc = bus.doc().clone();
    let after_human_2_hash = bus.doc().composite_frame_hash(0).expect("h2 hash");
    assert_eq!(bus.undo_len(), 2);

    // 2. Agent opens a batch and streams 4 live commands (layer + pixels + blend).
    let agent = ActorId::agent("agent-painter-1").expect("agent");
    let (batch_id, start_ev) = bus
        .begin_batch(agent.clone(), "paint roof highlights")
        .expect("begin agent batch");
    assert_eq!(start_ev.actor, agent);
    assert_eq!(start_ev.batch_id, Some(batch_id));
    log.push(start_ev);

    let ev_a1 = bus
        .execute(
            agent.clone(),
            Some(batch_id),
            PixelCommand::AddLayer {
                name: "agent_highlights".to_string(),
                kind: LayerKind::Image,
                parent: None,
            },
        )
        .expect("agent add layer");
    assert_eq!(ev_a1.dirty_rect, None);
    log.push(ev_a1);

    let agent_layer = *bus.doc().root_layers().last().expect("agent layer");

    let ev_a2 = bus
        .execute(
            agent.clone(),
            Some(batch_id),
            PixelCommand::PaintPixels {
                layer_id: agent_layer,
                frame_id: frame0,
                pixels: vec![
                    PixelEdit {
                        x: 10,
                        y: 12,
                        value: PixelValue::Rgba(Rgba8::new(255, 64, 64, 255)),
                    },
                    PixelEdit {
                        x: 14,
                        y: 15,
                        value: PixelValue::Rgba(Rgba8::new(255, 128, 64, 255)),
                    },
                ],
            },
        )
        .expect("agent paint");
    assert_eq!(
        ev_a2.dirty_rect,
        Some(DirtyRect {
            x: 10,
            y: 12,
            w: 5,
            h: 4
        })
    );
    log.push(ev_a2);

    let ev_a3 = bus
        .execute(
            agent.clone(),
            Some(batch_id),
            PixelCommand::SetPixel {
                layer_id: agent_layer,
                frame_id: frame0,
                x: 20,
                y: 8,
                value: PixelValue::Rgba(Rgba8::new(255, 255, 255, 180)),
            },
        )
        .expect("agent sparkle");
    assert_eq!(
        ev_a3.dirty_rect,
        Some(DirtyRect {
            x: 20,
            y: 8,
            w: 1,
            h: 1
        })
    );
    log.push(ev_a3);

    let ev_a4 = bus
        .execute(
            agent.clone(),
            Some(batch_id),
            PixelCommand::SetLayerBlendMode {
                layer_id: agent_layer,
                blend_mode: BlendMode::Screen,
            },
        )
        .expect("agent blend");
    log.push(ev_a4);

    let commit_ev = bus
        .commit_batch(agent.clone(), batch_id)
        .expect("commit agent batch");
    assert_eq!(
        commit_ev.dirty_rect,
        Some(DirtyRect {
            x: 10,
            y: 8,
            w: 11,
            h: 8
        })
    );
    assert!(matches!(
        commit_ev.kind,
        PixelEventKind::BatchCommitted {
            command_count: 4,
            ..
        }
    ));
    log.push(commit_ev);

    let after_agent_hash = bus.doc().composite_frame_hash(0).expect("agent hash");
    assert_ne!(after_agent_hash, after_human_2_hash);
    assert_eq!(bus.undo_len(), 3); // 2 human + 1 collapsed agent batch

    // 3. Single Human Cmd+Z reverts ALL 4 agent commands atomically while preserving both Human steps.
    let undo_ev = bus.undo(ActorId::Human).expect("single undo");
    assert_eq!(undo_ev.actor, ActorId::Human);
    assert_eq!(undo_ev.batch_id, Some(batch_id));
    assert_eq!(
        undo_ev.dirty_rect,
        Some(DirtyRect {
            x: 10,
            y: 8,
            w: 11,
            h: 8
        })
    );
    assert!(matches!(
        undo_ev.kind,
        PixelEventKind::Undone {
            command_count: 4,
            ..
        }
    ));
    assert_eq!(bus.doc(), &after_human_2_doc);
    assert_eq!(
        bus.doc().composite_frame_hash(0).expect("post-undo hash"),
        after_human_2_hash
    );
    assert_eq!(bus.undo_len(), 2);
    log.push(undo_ev);

    // 4. Redo restores entire 4-command agent batch bit-identically.
    let redo_ev = bus.redo(ActorId::Human).expect("redo");
    assert_eq!(
        bus.doc().composite_frame_hash(0).expect("post-redo hash"),
        after_agent_hash
    );
    log.push(redo_ev);

    // 5. Two undos step back through agent batch, then Human stroke 2, leaving Human stroke 1 intact.
    log.push(bus.undo(ActorId::Human).expect("undo agent again"));
    log.push(bus.undo(ActorId::Human).expect("undo human 2"));
    assert_eq!(
        bus.doc().composite_frame_hash(0).expect("h1 restored"),
        after_human_1_hash
    );
    assert_eq!(bus.undo_len(), 1);

    // 6. Replaying the entire recorded event log reproduces bit-exact document & bus state.
    let replayed =
        CommandBus::replay_events(doc, HistoryLimits::default(), &log).expect("replay succeeds");
    assert_eq!(replayed.doc(), bus.doc());
    assert_eq!(
        replayed.state_hash().expect("replayed hash"),
        bus.state_hash().expect("live hash")
    );
}

#[test]
fn abort_batch_and_uncollapsed_agent_mode_work_deterministically() {
    let doc = Document::new(CanvasSize::new(16, 16).expect("16x16"), ColorMode::Indexed4)
        .expect("idx4 doc");
    let limits = HistoryLimits::new(16, false).expect("uncollapsed limits");
    let mut bus = CommandBus::new(doc.clone(), limits).expect("bus");
    let layer0 = bus.doc().root_layers()[0];
    let frame0 = bus.doc().frame_id(0).expect("f0");
    let agent = ActorId::agent("agent-uncollapsed").expect("agent");

    // Start batch, apply 2 commands, then abort -> rolls back both commands & uncollapsed undo entries.
    let before_abort = bus.doc().clone();
    let (b1, _) = bus.begin_batch(agent.clone(), "aborted burst").expect("b1");
    bus.execute(
        agent.clone(),
        Some(b1),
        PixelCommand::SetPixel {
            layer_id: layer0,
            frame_id: frame0,
            x: 1,
            y: 1,
            value: PixelValue::Index(1),
        },
    )
    .expect("p1");
    bus.execute(
        agent.clone(),
        Some(b1),
        PixelCommand::SetPixel {
            layer_id: layer0,
            frame_id: frame0,
            x: 2,
            y: 2,
            value: PixelValue::Index(2),
        },
    )
    .expect("p2");
    // Uncollapsed steps stay buffered in OpenBatch until commit so abort never evicts prior history.
    assert_eq!(bus.undo_len(), 0);

    bus.abort_batch(agent.clone(), b1).expect("abort b1");
    assert_eq!(bus.doc(), &before_abort);
    assert_eq!(bus.undo_len(), 0);
    assert_eq!(bus.open_batch_id(), None);

    // Uncollapsed committed batch lets Human undo one agent command at a time.
    let (b2, _) = bus.begin_batch(agent.clone(), "step burst").expect("b2");
    bus.execute(
        agent.clone(),
        Some(b2),
        PixelCommand::SetPixel {
            layer_id: layer0,
            frame_id: frame0,
            x: 3,
            y: 3,
            value: PixelValue::Index(1),
        },
    )
    .expect("s1");
    let after_first = bus.doc().clone();
    bus.execute(
        agent.clone(),
        Some(b2),
        PixelCommand::SetPixel {
            layer_id: layer0,
            frame_id: frame0,
            x: 4,
            y: 4,
            value: PixelValue::Index(2),
        },
    )
    .expect("s2");
    bus.commit_batch(agent, b2).expect("commit b2");
    assert_eq!(bus.undo_len(), 2);

    bus.undo(ActorId::Human).expect("undo s2");
    assert_eq!(bus.doc(), &after_first);
    bus.undo(ActorId::Human).expect("undo s1");
    assert_eq!(bus.doc(), &before_abort);
    assert_eq!(bus.undo(ActorId::Human), Err(CoreError::NothingToUndo));
}
