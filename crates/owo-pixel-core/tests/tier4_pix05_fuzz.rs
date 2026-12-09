use owo_pixel_core::{
    BayerMatrix, BrushFill, CanvasSize, ColorMode, Connectivity, Document, FlipAxis, MirrorMode,
    Palette, PixelValue, RampAxis, Rgba8, Rotate90, SelectionMask, SelectionOp, ShapeFillMode,
    ToolOptions, bresenham_line, draw_ellipse, draw_eraser, draw_line, draw_pencil, draw_rect,
    eyedropper_cel, flip_cel, flood_fill, palette_quantize, palette_remap, palette_swap,
    pixel_perfect_stroke, rotate_cel_90, tile_offset_cel,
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

    fn next_i32_wild(&mut self) -> i32 {
        match self.next_u64() % 12 {
            0 => i32::MIN,
            1 => i32::MAX,
            2 => -1,
            3 => 0,
            4 => 16,
            5 => -50_000,
            6 => 50_000,
            _ => (self.next_u64() as i32) % 48 - 16,
        }
    }

    fn next_i32_local(&mut self) -> i32 {
        ((self.next_u64() as i32) % 40) - 12
    }
}

#[test]
fn fuzz_20k_oob_coords_zero_area_marquees_and_cyclic_offsets_never_panic() {
    let mut rng = SplitMix64(0x5049_5830_355F_4655);
    let modes = [ColorMode::Indexed4, ColorMode::Indexed8, ColorMode::Rgba32];

    for (m_idx, &mode) in modes.iter().enumerate() {
        let size = CanvasSize::new(16, 16).expect("16x16");
        let mut doc = Document::new(size, mode).expect("doc");
        if mode != ColorMode::Rgba32 {
            doc.set_palette_entry(1, Rgba8::new(255, 64, 32, 255))
                .expect("p1");
            doc.set_palette_entry(2, Rgba8::new(32, 200, 128, 255))
                .expect("p2");
            doc.set_palette_entry(3, Rgba8::new(64, 96, 255, 255))
                .expect("p3");
        }
        let layer = doc.root_layers()[0];
        let frame = doc.frame_id(0).expect("f0");
        let mut active_sel: Option<SelectionMask> = None;

        // 7,000 ops per mode = 21,000 total deterministic fuzz operations.
        for step in 0..7_000usize {
            let wrap_x = (rng.next_u64() & 1) == 0;
            let wrap_y = (rng.next_u64() & 1) == 0;
            doc.set_wrap(wrap_x, wrap_y);

            let val = match mode {
                ColorMode::Indexed4 => PixelValue::Index((rng.next_u64() % 18) as u8),
                ColorMode::Indexed8 => PixelValue::Index((rng.next_u64() % 256) as u8),
                ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::new(
                    rng.next_u64() as u8,
                    (rng.next_u64() >> 8) as u8,
                    (rng.next_u64() >> 16) as u8,
                    (rng.next_u64() >> 24) as u8,
                )),
            };
            let matrix = match rng.next_u64() % 3 {
                0 => BayerMatrix::Bayer2x2,
                1 => BayerMatrix::Bayer4x4,
                _ => BayerMatrix::Bayer8x8,
            };
            let fill = match rng.next_u64() % 3 {
                0 => BrushFill::Solid(val),
                1 => BrushFill::BayerDither {
                    matrix,
                    primary: val,
                    secondary: doc.empty_pixel_value().unwrap_or(val),
                    density: (rng.next_u64() & 0xFF) as u8,
                },
                _ => BrushFill::BayerRamp {
                    matrix,
                    ramp: if rng.next_u64().is_multiple_of(16) {
                        Vec::new() // exercise EmptyRamp fail-closed path
                    } else {
                        vec![val, doc.empty_pixel_value().unwrap_or(val)]
                    },
                    axis: match rng.next_u64() % 3 {
                        0 => RampAxis::Horizontal,
                        1 => RampAxis::Vertical,
                        _ => RampAxis::Diagonal,
                    },
                    start: rng.next_i32_wild(),
                    end: rng.next_i32_wild(),
                },
            };
            let mirror = match rng.next_u64() % 4 {
                0 => MirrorMode::None,
                1 => MirrorMode::Horizontal {
                    axis_x: if (rng.next_u64() & 1) == 0 {
                        None
                    } else {
                        Some(rng.next_i32_wild())
                    },
                },
                2 => MirrorMode::Vertical {
                    axis_y: if (rng.next_u64() & 1) == 0 {
                        None
                    } else {
                        Some(rng.next_i32_wild())
                    },
                },
                _ => MirrorMode::Quad {
                    axis_x: None,
                    axis_y: None,
                },
            };
            let opts = ToolOptions {
                mirror,
                selection: active_sel.clone(),
            };

            match rng.next_u64() % 15 {
                0 => {
                    let pts = vec![
                        (rng.next_i32_local(), rng.next_i32_local()),
                        (rng.next_i32_local(), rng.next_i32_local()),
                        (rng.next_i32_local(), rng.next_i32_local()),
                    ];
                    let _ = pixel_perfect_stroke(&pts);
                    let _ = draw_pencil(&mut doc, layer, frame, &pts, true, &fill, &opts);
                }
                1 => {
                    let pts = vec![
                        (rng.next_i32_wild(), rng.next_i32_wild()),
                        (rng.next_i32_wild(), rng.next_i32_wild()),
                    ];
                    let _ = draw_eraser(&mut doc, layer, frame, &pts, (step & 1) == 0, &opts);
                }
                2 => {
                    let _ = eyedropper_cel(
                        &doc,
                        layer,
                        frame,
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                    );
                }
                3 => {
                    let x0 = rng.next_i32_wild();
                    let y0 = rng.next_i32_wild();
                    let x1 = rng.next_i32_wild();
                    let y1 = rng.next_i32_wild();
                    let _ = bresenham_line(x0, y0, x1, y1);
                    let _ = draw_line(&mut doc, layer, frame, x0, y0, x1, y1, &fill, &opts);
                }
                4 => {
                    let mode_s = if (rng.next_u64() & 1) == 0 {
                        ShapeFillMode::Outline
                    } else {
                        ShapeFillMode::Filled
                    };
                    let _ = draw_rect(
                        &mut doc,
                        layer,
                        frame,
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                        mode_s,
                        &fill,
                        &opts,
                    );
                }
                5 => {
                    let mode_s = if (rng.next_u64() & 1) == 0 {
                        ShapeFillMode::Outline
                    } else {
                        ShapeFillMode::Filled
                    };
                    let _ = draw_ellipse(
                        &mut doc,
                        layer,
                        frame,
                        rng.next_i32_local(),
                        rng.next_i32_local(),
                        rng.next_i32_local(),
                        rng.next_i32_local(),
                        mode_s,
                        &fill,
                        &opts,
                    );
                }
                6 => {
                    let conn = if (rng.next_u64() & 1) == 0 {
                        Connectivity::Four
                    } else {
                        Connectivity::Eight
                    };
                    let _ = flood_fill(
                        &mut doc,
                        layer,
                        frame,
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                        conn,
                        (rng.next_u64() % 32) as u8,
                        &fill,
                        &opts,
                    );
                }
                7 => {
                    // Zero-area, negative-width, and OOB rect marquees.
                    let w = match rng.next_u64() % 4 {
                        0 => 0,
                        1 => -5,
                        _ => (rng.next_u64() % 20) as i32,
                    };
                    let h = match rng.next_u64() % 4 {
                        0 => 0,
                        1 => -3,
                        _ => (rng.next_u64() % 20) as i32,
                    };
                    let mask = SelectionMask::from_rect(
                        size,
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                        w,
                        h,
                        wrap_x,
                        wrap_y,
                    );
                    if let Some(prev) = active_sel.as_mut() {
                        let op = match rng.next_u64() % 4 {
                            0 => SelectionOp::Replace,
                            1 => SelectionOp::Add,
                            2 => SelectionOp::Subtract,
                            _ => SelectionOp::Intersect,
                        };
                        let _ = prev.combine(&mask, op);
                    } else {
                        active_sel = Some(mask);
                    }
                }
                8 => {
                    // Degenerate (<3) and wild-coordinate lasso polygons.
                    let n = (rng.next_u64() % 6) as usize;
                    let verts: Vec<(i32, i32)> = (0..n)
                        .map(|_| (rng.next_i32_wild(), rng.next_i32_wild()))
                        .collect();
                    active_sel = Some(SelectionMask::from_lasso(size, &verts, wrap_x, wrap_y));
                }
                9 => {
                    let conn = if (rng.next_u64() & 1) == 0 {
                        Connectivity::Four
                    } else {
                        Connectivity::Eight
                    };
                    if let Ok(m) = SelectionMask::from_magic_wand(
                        &doc,
                        layer,
                        frame,
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                        conn,
                        (rng.next_u64() & 1) == 0,
                        (rng.next_u64() % 16) as u8,
                    ) {
                        active_sel = Some(m);
                    }
                }
                10 => {
                    let axis = if (rng.next_u64() & 1) == 0 {
                        FlipAxis::Horizontal
                    } else {
                        FlipAxis::Vertical
                    };
                    let _ = flip_cel(&mut doc, layer, frame, axis, active_sel.as_ref());
                }
                11 => {
                    let rot = match rng.next_u64() % 3 {
                        0 => Rotate90::Cw90,
                        1 => Rotate90::Ccw90,
                        _ => Rotate90::Rot180,
                    };
                    let _ = rotate_cel_90(&mut doc, layer, frame, rot, active_sel.as_ref());
                }
                12 => {
                    // Extreme cyclic tile-offsets including i32::MIN / i32::MAX.
                    let _ = tile_offset_cel(
                        &mut doc,
                        layer,
                        frame,
                        rng.next_i32_wild(),
                        rng.next_i32_wild(),
                        active_sel.as_ref(),
                    );
                }
                13 => {
                    let a = (rng.next_u64() % 20) as u8;
                    let b = (rng.next_u64() % 20) as u8;
                    let _ = palette_swap(&mut doc, a, b, (rng.next_u64() & 1) == 0);
                    let map = vec![0u8, 1, 2, 1];
                    let _ = palette_remap(&mut doc, &map);
                }
                _ => {
                    active_sel = None;
                    let pal = Palette::new(
                        ColorMode::Indexed4,
                        vec![
                            Rgba8::TRANSPARENT,
                            Rgba8::new(255, 0, 0, 255),
                            Rgba8::new(0, 255, 0, 255),
                            Rgba8::new(0, 0, 255, 255),
                        ],
                        Some(0),
                    )
                    .expect("pal");
                    let _ = palette_quantize(&mut doc, pal, Some(matrix));
                }
            }

            if step % 500 == 0 {
                doc.validate_invariants().unwrap_or_else(|e| {
                    panic!("invariants broken on mode {m_idx} step {step}: {e:?}")
                });
            }
        }

        doc.validate_invariants()
            .unwrap_or_else(|e| panic!("final invariants broken on mode {m_idx}: {e:?}"));
    }
}
