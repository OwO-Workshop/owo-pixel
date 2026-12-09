use owo_pixel_core::{
    ActorId, BlendMode, CanvasSize, ColorMode, CommandBus, Document, DocumentLimits, HistoryLimits,
    LayerId, LayerKind, PixelCommand, PixelEdit, PixelEvent, PixelValue, Rgba8, TagDirection,
};

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn range(&mut self, max: usize) -> usize {
        if max == 0 {
            return 0;
        }
        (self.next() as usize) % max
    }
}

fn collect_all_layer_ids(doc: &Document) -> Vec<LayerId> {
    let mut out = Vec::new();
    let mut stack: Vec<LayerId> = doc.root_layers().to_vec();
    while let Some(id) = stack.pop() {
        out.push(id);
        if let Some(layer) = doc.layer(id) {
            stack.extend_from_slice(layer.children());
        }
    }
    out
}

fn run_bus_fuzz(mode: ColorMode, seed: u64, ops: usize, max_undo_batches: usize) {
    let mut rng = XorShift64(seed);
    let doc_limits = DocumentLimits::new(32, 32, 16, 16).expect("doc limits");
    let mut initial_doc =
        Document::new_with_limits(CanvasSize::new(16, 16).expect("16x16"), mode, doc_limits)
            .expect("doc");

    if mode != ColorMode::Rgba32 {
        let max_idx = if mode == ColorMode::Indexed4 { 16 } else { 32 };
        for i in 1..max_idx {
            initial_doc
                .set_palette_entry(
                    i as u8,
                    Rgba8::new((i * 17) as u8, (i * 31) as u8, (i * 47) as u8, 255),
                )
                .expect("palette");
        }
    }

    let hist_limits = HistoryLimits::new(max_undo_batches, true).expect("hist limits");
    let mut bus = CommandBus::new(initial_doc.clone(), hist_limits).expect("bus");
    let mut event_log: Vec<PixelEvent> = Vec::new();

    let actors = [
        ActorId::Human,
        ActorId::agent("agent-alpha").expect("alpha"),
        ActorId::agent("agent-beta").expect("beta"),
    ];
    let blend_modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Add,
        BlendMode::Subtract,
    ];
    let directions = [
        TagDirection::Forward,
        TagDirection::Reverse,
        TagDirection::PingPong,
    ];

    let mut active_batch: Option<(ActorId, owo_pixel_core::BatchId)> = None;

    for step in 0..ops {
        let actor = actors[rng.range(actors.len())].clone();
        let op = rng.range(16);

        let before_doc = bus.doc().clone();
        let before_rev = bus.revision();
        let before_undo = bus.undo_len();
        let before_redo = bus.redo_len();

        let res: Result<PixelEvent, _> = match op {
            0 => {
                // Begin batch if none open
                match bus.begin_batch(actor.clone(), format!("batch_{step}")) {
                    Ok((bid, ev)) => {
                        active_batch = Some((actor, bid));
                        Ok(ev)
                    }
                    Err(e) => Err(e),
                }
            }
            1 => {
                // Commit open batch
                if let Some((owner, bid)) = active_batch.clone() {
                    let commit_actor = if rng.range(4) == 0 { actor } else { owner };
                    let r = bus.commit_batch(commit_actor, bid);
                    if r.is_ok() {
                        active_batch = None;
                    }
                    r
                } else {
                    bus.commit_batch(actor, owo_pixel_core::BatchId(999_999))
                }
            }
            2 => {
                // Abort open batch
                if let Some((owner, bid)) = active_batch.clone() {
                    let abort_actor = if rng.range(4) == 0 { actor } else { owner };
                    let r = bus.abort_batch(abort_actor, bid);
                    if r.is_ok() {
                        active_batch = None;
                    }
                    r
                } else {
                    bus.abort_batch(actor, owo_pixel_core::BatchId(999_999))
                }
            }
            3 | 4 => {
                // Undo
                let r = bus.undo(actor);
                if r.is_ok() {
                    active_batch = None;
                }
                r
            }
            5 => {
                // Redo
                let r = bus.redo(actor);
                if r.is_ok() {
                    active_batch = None;
                }
                r
            }
            _ => {
                // Build a random PixelCommand
                let layers = collect_all_layer_ids(bus.doc());
                let lid = if layers.is_empty() {
                    LayerId(0)
                } else {
                    layers[rng.range(layers.len())]
                };
                let fid = bus.doc().frames()[rng.range(bus.doc().frames().len())].id;
                let value = match mode {
                    ColorMode::Indexed4 => PixelValue::Index(rng.range(18) as u8),
                    ColorMode::Indexed8 => PixelValue::Index(rng.range(40) as u8),
                    ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::new(
                        rng.next() as u8,
                        rng.next() as u8,
                        rng.next() as u8,
                        rng.next() as u8,
                    )),
                };
                let cmd = match rng.range(12) {
                    0..=2 => PixelCommand::SetPixel {
                        layer_id: lid,
                        frame_id: fid,
                        x: (rng.range(24) as i32) - 4,
                        y: (rng.range(24) as i32) - 4,
                        value,
                    },
                    3 | 4 => {
                        let count = rng.range(5);
                        let mut pixels = Vec::with_capacity(count);
                        for _ in 0..count {
                            pixels.push(PixelEdit {
                                x: (rng.range(20) as i32) - 2,
                                y: (rng.range(20) as i32) - 2,
                                value,
                            });
                        }
                        PixelCommand::PaintPixels {
                            layer_id: lid,
                            frame_id: fid,
                            pixels,
                        }
                    }
                    5 => PixelCommand::AddLayer {
                        name: format!("l_{step}"),
                        kind: if rng.range(4) == 0 {
                            LayerKind::Group
                        } else {
                            LayerKind::Image
                        },
                        parent: if rng.range(2) == 0 { None } else { Some(lid) },
                    },
                    6 => PixelCommand::RemoveLayer { layer_id: lid },
                    7 => PixelCommand::SetLayerOpacity {
                        layer_id: lid,
                        opacity: rng.next() as u8,
                    },
                    8 => PixelCommand::SetLayerBlendMode {
                        layer_id: lid,
                        blend_mode: blend_modes[rng.range(blend_modes.len())],
                    },
                    9 => PixelCommand::AddFrame {
                        duration_ms: ((rng.range(200) + 1) as u32),
                    },
                    10 => {
                        let fcount = bus.doc().frames().len();
                        let a = rng.range(fcount);
                        let b = rng.range(fcount);
                        PixelCommand::AddTag {
                            name: format!("t_{}", rng.range(8)),
                            from_frame: a.min(b),
                            to_frame: a.max(b),
                            direction: directions[rng.range(directions.len())],
                        }
                    }
                    _ => PixelCommand::SetWrap {
                        wrap_x: rng.range(2) == 0,
                        wrap_y: rng.range(2) == 0,
                    },
                };

                // Either execute inside active batch or standalone.
                let (exec_actor, target_batch) = if let Some((owner, bid)) = active_batch.clone() {
                    if rng.range(3) != 0 {
                        (owner, Some(bid))
                    } else {
                        (actor, None)
                    }
                } else {
                    (actor, None)
                };

                let r = bus.execute(exec_actor, target_batch, cmd);
                if r.is_ok() && target_batch.is_none() {
                    active_batch = None;
                }
                r
            }
        };

        match res {
            Ok(ev) => {
                // Validate DirtyRect bounds whenever present.
                if let Some(dr) = ev.dirty_rect {
                    assert!(dr.w > 0 && dr.h > 0);
                    assert!(
                        u32::from(dr.x) + u32::from(dr.w) <= u32::from(bus.doc().size().width())
                    );
                    assert!(
                        u32::from(dr.y) + u32::from(dr.h) <= u32::from(bus.doc().size().height())
                    );
                }
                event_log.push(ev);
            }
            Err(_) => {
                // Transactional guarantee: error must leave bus state completely unchanged.
                assert_eq!(bus.doc(), &before_doc);
                assert_eq!(bus.revision(), before_rev);
                assert_eq!(bus.undo_len(), before_undo);
                assert_eq!(bus.redo_len(), before_redo);
            }
        }

        // Core history & document invariants must hold after EVERY op.
        assert!(bus.undo_len() <= max_undo_batches);
        assert!(bus.redo_len() <= max_undo_batches);
        if step % 100 == 0 {
            bus.doc()
                .validate_invariants()
                .expect("doc invariants hold during fuzzing");
        }
    }

    bus.doc()
        .validate_invariants()
        .expect("final doc invariants hold");

    // Full deterministic replay of the recorded fuzz event log must match bit-identically.
    let replayed = CommandBus::replay_events(initial_doc, hist_limits, &event_log)
        .expect("fuzz event log replays cleanly");
    assert_eq!(replayed.doc(), bus.doc());
    assert_eq!(
        replayed.state_hash().expect("replayed hash"),
        bus.state_hash().expect("live hash")
    );
}

#[test]
fn fuzz_12k_command_undo_redo_interleavings() {
    run_bus_fuzz(ColorMode::Rgba32, 0xC0DE_0003_1111_2222, 4_000, 12);
    run_bus_fuzz(ColorMode::Indexed4, 0xC0DE_0003_3333_4444, 4_000, 8);
    run_bus_fuzz(ColorMode::Indexed8, 0xC0DE_0003_5555_6666, 4_000, 16);
}
