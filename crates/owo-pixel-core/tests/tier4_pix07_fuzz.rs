use owo_pixel_core::{
    AnimationTag, CanvasSize, ColorMode, Document, Frame, FrameId, MAX_ONION_SKIN_FRAMES,
    OnionSkinConfig, OnionSkinPlacement, PixelValue, Rgba8, TagDirection, TimelinePlayer,
    composite_onion_skin_in_tag,
};

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

#[test]
fn fuzz_zero_duration_overlapping_tags_and_live_frame_deletion_100k_ops() {
    let mut rng = SplitMix64(0x0007_0707_DEAD_BEEF);

    // Phase 1: 60,000 raw slice playback ops with zero-duration frames, overlapping/malformed tags,
    // empty slices, and extreme u64 deltas.
    let mut seed_doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("seed doc");
    seed_doc
        .add_tag("t0", 0, 0, TagDirection::Forward)
        .expect("t0");
    let mut slice_player = TimelinePlayer::new();
    slice_player.play();

    for op in 0..60_000u32 {
        if op % 7 == 0 {
            let _ = slice_player.set_tag(&seed_doc, Some("t0"));
        }
        let frame_count = rng.next_usize(12); // includes 0!
        let mut frames = Vec::with_capacity(frame_count);
        for i in 0..frame_count {
            let dur = match rng.next_usize(5) {
                0 => 0, // zero-duration frame!
                1 => 1,
                2 => 16,
                3 => 100,
                _ => u32::MAX,
            };
            frames.push(Frame {
                id: FrameId((i as u32) + 1),
                duration_ms: dur,
            });
        }

        // Overlapping and even intentionally out-of-range/inverted tags.
        let tag_count = rng.next_usize(5);
        let mut tags = Vec::with_capacity(tag_count);
        for t in 0..tag_count {
            let dir = match rng.next_usize(3) {
                0 => TagDirection::Forward,
                1 => TagDirection::Reverse,
                _ => TagDirection::PingPong,
            };
            tags.push(AnimationTag {
                name: format!("t{t}"),
                from_frame: rng.next_usize(15),
                to_frame: rng.next_usize(15),
                direction: dir,
            });
        }

        let delta = match rng.next_usize(6) {
            0 => 0,
            1 => 1,
            2 => rng.next_u64() % 500,
            3 => rng.next_u64() % 100_000,
            4 => u64::MAX / 2,
            _ => u64::MAX,
        };

        if op % 11 == 0 {
            slice_player.set_looping(rng.next_u64() & 1 == 0);
        }
        if op % 13 == 0 {
            slice_player.play();
        }

        let tick = slice_player.advance_frames_ms(&frames, &tags, delta);
        if frames.is_empty() {
            assert_eq!(tick.frame_index, 0);
            assert_eq!(tick.frame_id, None);
        } else {
            assert!(tick.frame_index < frames.len());
            assert_eq!(tick.frame_id, Some(frames[tick.frame_index].id));
        }
    }

    // Phase 2: 45,000 live Document playback ops interleaving frame insertion/deletion,
    // overlapping tag creation/removal, play/pause/stop/step/seek, and onion-skin compositing.
    let mut doc =
        Document::new(CanvasSize::new(8, 8).expect("8x8"), ColorMode::Rgba32).expect("new doc");
    let layer = doc.root_layers()[0];
    for _ in 0..5 {
        let fid = doc.add_frame(50).expect("add frame");
        let _ = doc.set_pixel(
            layer,
            fid,
            rng.next_usize(8) as i32,
            rng.next_usize(8) as i32,
            PixelValue::Rgba(Rgba8::new(200, 120, 80, 255)),
        );
    }

    let mut player = TimelinePlayer::new();
    player.play();
    let mut tag_counter = 0u32;

    for op in 0..45_000u32 {
        match rng.next_usize(12) {
            0..=2 => {
                let delta = match rng.next_usize(4) {
                    0 => 0,
                    1 => 1 + (rng.next_u64() % 300),
                    2 => rng.next_u64() % 50_000,
                    _ => u64::MAX,
                };
                let tick = player.advance_ms(&doc, delta);
                assert!(tick.frame_index < doc.frames().len());
            }
            3 => {
                // Live frame deletion during playback!
                if doc.frames().len() > 1 {
                    let idx = rng.next_usize(doc.frames().len());
                    let _ = doc.remove_frame(idx);
                }
                let tick = player.sync(&doc);
                assert!(tick.frame_index < doc.frames().len());
            }
            4 => {
                // Live frame insertion during playback.
                if doc.frames().len() < 16 {
                    let idx = rng.next_usize(doc.frames().len() + 1);
                    let dur = 1 + ((rng.next_u64() % 200) as u32);
                    if let Ok(fid) = doc.insert_frame(idx, dur) {
                        let _ = doc.set_pixel(
                            layer,
                            fid,
                            rng.next_usize(8) as i32,
                            rng.next_usize(8) as i32,
                            PixelValue::Rgba(Rgba8::new(100, 220, 150, 255)),
                        );
                    }
                }
            }
            5 => {
                // Overlapping tags creation.
                if doc.tags().len() < 8 {
                    let n = doc.frames().len();
                    let a = rng.next_usize(n);
                    let b = rng.next_usize(n);
                    let (from, to) = if a <= b { (a, b) } else { (b, a) };
                    let dir = match rng.next_usize(3) {
                        0 => TagDirection::Forward,
                        1 => TagDirection::Reverse,
                        _ => TagDirection::PingPong,
                    };
                    tag_counter += 1;
                    let name = format!("tag_{tag_counter}");
                    let _ = doc.add_tag(name, from, to, dir);
                }
            }
            6 => {
                // Select an existing tag or clear tag.
                if !doc.tags().is_empty() && (rng.next_u64() & 1 == 0) {
                    let idx = rng.next_usize(doc.tags().len());
                    let name = doc.tags()[idx].name.clone();
                    let _ = player.set_tag(&doc, Some(&name));
                } else {
                    let _ = player.set_tag(&doc, None);
                }
            }
            7 => {
                // Remove a tag while player might be using it.
                if !doc.tags().is_empty() {
                    let idx = rng.next_usize(doc.tags().len());
                    let name = doc.tags()[idx].name.clone();
                    let _ = doc.remove_tag(&name);
                }
                let tick = player.sync(&doc);
                assert!(tick.frame_index < doc.frames().len());
            }
            8 => {
                let tick = player.step_next(&doc);
                assert!(tick.frame_index < doc.frames().len());
            }
            9 => {
                let tick = player.step_prev(&doc);
                assert!(tick.frame_index < doc.frames().len());
            }
            10 => {
                let idx = rng.next_usize(doc.frames().len() + 2);
                let _ = player.seek_frame(&doc, idx);
                match rng.next_usize(3) {
                    0 => player.play(),
                    1 => player.pause(),
                    _ => player.stop(&doc),
                }
            }
            _ => {
                // Occasional onion-skinning composite (every ~12th op, throttled for speed).
                if op % 25 == 0 {
                    let prev_f = (rng.next_u64() % (u64::from(MAX_ONION_SKIN_FRAMES) + 3)) as u8;
                    let next_f = (rng.next_u64() % (u64::from(MAX_ONION_SKIN_FRAMES) + 3)) as u8;
                    let cfg = OnionSkinConfig {
                        prev_frames: prev_f,
                        next_frames: next_f,
                        prev_tint: Rgba8::new(64, 140, 255, 255),
                        next_tint: Rgba8::new(64, 220, 128, 255),
                        tint_strength: (rng.next_u64() % 256) as u8,
                        base_opacity: (rng.next_u64() % 256) as u8,
                        opacity_step: (rng.next_u64() % 64) as u8,
                        loop_range: rng.next_u64() & 1 == 0,
                        placement: if rng.next_u64() & 1 == 0 {
                            OnionSkinPlacement::Behind
                        } else {
                            OnionSkinPlacement::InFront
                        },
                    };
                    let idx = player.frame_index().min(doc.frames().len() - 1);
                    let res = composite_onion_skin_in_tag(&doc, idx, player.active_tag(), &cfg);
                    if prev_f > MAX_ONION_SKIN_FRAMES || next_f > MAX_ONION_SKIN_FRAMES {
                        assert!(res.is_err());
                    } else {
                        assert!(res.is_ok());
                    }
                }
            }
        }
    }

    doc.validate_invariants()
        .expect("document invariants hold after 105k fuzz ops");
}
