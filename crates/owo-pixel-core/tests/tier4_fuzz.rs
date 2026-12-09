use owo_pixel_core::{
    BlendMode, CanvasSize, ColorMode, Document, DocumentLimits, LayerId, LayerKind, PixelValue,
    Rgba8, TagDirection,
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

fn run_fuzz_mode(mode: ColorMode, seed: u64, ops: usize) {
    let mut rng = XorShift64(seed);
    let limits = DocumentLimits::new(32, 32, 32, 32).expect("valid fuzz limits");
    let mut doc = Document::new_with_limits(CanvasSize::new(16, 16).expect("16x16"), mode, limits)
        .expect("valid doc");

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

    if mode != ColorMode::Rgba32 {
        let max_idx = if mode == ColorMode::Indexed4 { 16 } else { 32 };
        for i in 1..max_idx {
            let _ = doc.set_palette_entry(
                i as u8,
                Rgba8::new(
                    (i * 17) as u8,
                    (i * 31) as u8,
                    (i * 53) as u8,
                    if i % 4 == 0 { 160 } else { 255 },
                ),
            );
        }
    }

    for step in 0..ops {
        let layer_ids = collect_all_layer_ids(&doc);
        let frame_count = doc.frames().len();
        let op = rng.range(16);

        match op {
            // Add image or group layer under root or an existing layer (including invalid non-group).
            0 => {
                let kind = if (rng.next() & 1) == 0 {
                    LayerKind::Image
                } else {
                    LayerKind::Group
                };
                let parent = if layer_ids.is_empty() || (rng.next() & 3) == 0 {
                    None
                } else {
                    Some(layer_ids[rng.range(layer_ids.len())])
                };
                let _ = doc.add_layer(format!("L{step}"), kind, parent);
            }
            // Remove arbitrary layer.
            1 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let _ = doc.remove_layer(lid);
                }
            }
            // Reorder / reparent layer (tests cycle rejection and bounds).
            2 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let new_parent = if (rng.next() & 1) == 0 {
                        None
                    } else {
                        Some(layer_ids[rng.range(layer_ids.len())])
                    };
                    let idx = rng.range(layer_ids.len() + 2);
                    let _ = doc.reorder_layer(lid, new_parent, idx);
                }
            }
            // Mutate layer properties.
            3 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let _ = doc.set_layer_visible(lid, (rng.next() & 1) == 0);
                    let _ = doc.set_layer_locked(lid, (rng.next() & 7) == 0);
                    let _ = doc.set_layer_opacity(lid, (rng.next() & 0xFF) as u8);
                    let _ =
                        doc.set_layer_blend_mode(lid, blend_modes[rng.range(blend_modes.len())]);
                }
            }
            // Insert frame.
            4 => {
                let idx = rng.range(frame_count + 2);
                let dur = ((rng.next() % 200) as u32) + 1;
                let _ = doc.insert_frame(idx, dur);
            }
            // Remove frame.
            5 => {
                let idx = rng.range(frame_count + 1);
                let _ = doc.remove_frame(idx);
            }
            // Reorder frame.
            6 => {
                let a = rng.range(frame_count + 1);
                let b = rng.range(frame_count + 1);
                let _ = doc.reorder_frame(a, b);
            }
            // Paint pixel (including negative & out-of-bounds coordinates).
            7 | 8 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let fid = doc.frames()[rng.range(frame_count)].id;
                    let x = (rng.next() % 24) as i32 - 4;
                    let y = (rng.next() % 24) as i32 - 4;
                    let val = match mode {
                        ColorMode::Indexed4 => PixelValue::Index((rng.next() % 20) as u8),
                        ColorMode::Indexed8 => PixelValue::Index((rng.next() & 0xFF) as u8),
                        ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::new(
                            (rng.next() & 0xFF) as u8,
                            ((rng.next() >> 8) & 0xFF) as u8,
                            ((rng.next() >> 16) & 0xFF) as u8,
                            ((rng.next() >> 24) & 0xFF) as u8,
                        )),
                    };
                    let _ = doc.set_pixel(lid, fid, x, y, val);
                }
            }
            // Link cels across frames.
            9 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let f_src = doc.frames()[rng.range(frame_count)].id;
                    let f_dst = doc.frames()[rng.range(frame_count)].id;
                    let _ = doc.link_cel(lid, f_src, f_dst);
                }
            }
            // Unlink cel.
            10 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let fid = doc.frames()[rng.range(frame_count)].id;
                    let _ = doc.unlink_cel(lid, fid);
                }
            }
            // Trim cel.
            11 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let fid = doc.frames()[rng.range(frame_count)].id;
                    let _ = doc.trim_cel(lid, fid);
                }
            }
            // Remove cel.
            12 => {
                if !layer_ids.is_empty() {
                    let lid = layer_ids[rng.range(layer_ids.len())];
                    let fid = doc.frames()[rng.range(frame_count)].id;
                    let _ = doc.remove_cel(lid, fid);
                }
            }
            // Add / remove animation tag.
            13 => {
                let name = format!("t{}", rng.range(8));
                if (rng.next() & 1) == 0 {
                    let a = rng.range(frame_count + 1);
                    let b = rng.range(frame_count + 1);
                    let dir = directions[rng.range(directions.len())];
                    let _ = doc.add_tag(name, a, b, dir);
                } else {
                    let _ = doc.remove_tag(&name);
                }
            }
            // Toggle wrap_x / wrap_y.
            14 => {
                doc.set_wrap((rng.next() & 1) == 0, (rng.next() & 2) == 0);
            }
            // Composite a random frame.
            _ => {
                let fidx = rng.range(frame_count);
                let _ = doc.composite_frame(fidx).expect("valid frame composites");
            }
        }

        if step % 500 == 0 {
            doc.validate_invariants()
                .expect("document invariants must hold after every fuzz sequence");
        }
    }

    doc.validate_invariants()
        .expect("final document invariants must hold");
}

#[test]
fn tier4_fuzz_100k_ops_zero_panics_all_modes() {
    run_fuzz_mode(ColorMode::Indexed4, 0x0102_0304_0506_0708, 35_000);
    run_fuzz_mode(ColorMode::Indexed8, 0x1112_1314_1516_1718, 35_000);
    run_fuzz_mode(ColorMode::Rgba32, 0x2122_2324_2526_2728, 35_000);
}
