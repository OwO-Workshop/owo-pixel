//! Tier 1 (Unit, < 1 s) tests for `owo-pixel-procgen` (PIX-06).
//!
//! Covers I16F16 fixed-point math, SplitMix64/ChaCha8Rng determinism,
//! exact toroidal lattice wrap periodicity across all noise primitives
//! and fractal combinators, Bayer 2x2/4x4/8x8 threshold invariants,
//! and integer RGB CLUT quantization.

use owo_pixel_core::{
    CanvasSize, ColorMode, Document, LayerKind, Palette, PixelValue, Rgba8, Rgba32Buffer,
    palette_quantize,
};
use owo_pixel_procgen::{
    BayerMatrix, BiomePreset, ChaCha8Rng, FractalConfig, FractalMode, I16F16, MAX_TOROIDAL_PERIOD,
    NoiseKind, ProcgenError, SplitMix64, ToroidalPeriod, generate_preset_with_palette,
    pixel_to_toroidal, quantize_rgb_to_clut, quantize_rgba_buffer, sample_fractal, sample_noise,
    sample_worley, wrap_toroidal,
};

#[test]
fn fixed_point_arithmetic_is_exact_and_saturating() {
    assert_eq!(I16F16::ONE.to_bits(), 65_536);
    assert_eq!(I16F16::HALF.to_bits(), 32_768);
    assert_eq!(
        I16F16::from_int(3).mul(I16F16::from_int(4)),
        I16F16::from_int(12)
    );
    assert_eq!(
        I16F16::from_int(3).mul(I16F16::HALF),
        I16F16::from_bits(98_304)
    );
    assert_eq!(I16F16::from_int(-5).abs(), I16F16::from_int(5));
    assert_eq!(I16F16::from_int(4).sqrt(), I16F16::from_int(2));
    assert_eq!(I16F16::ONE.sqrt(), I16F16::ONE);
    assert_eq!(I16F16::ZERO.sqrt(), I16F16::ZERO);
    assert_eq!(I16F16::from_int(-1).sqrt(), I16F16::ZERO);

    // Division by zero fails closed with None instead of panicking.
    assert_eq!(I16F16::ONE.checked_div(I16F16::ZERO), None);
    assert_eq!(
        I16F16::from_int(7).checked_div(I16F16::from_int(2)),
        Some(I16F16::from_bits(229_376))
    );

    // Saturation on overflow never panics.
    assert_eq!(I16F16::MAX.saturating_add(I16F16::ONE), I16F16::MAX);
    assert_eq!(I16F16::MIN.saturating_sub(I16F16::ONE), I16F16::MIN);
    assert_eq!(I16F16::MAX.mul(I16F16::MAX), I16F16::MAX);

    // Quintic fade boundary conditions.
    assert_eq!(I16F16::fade(I16F16::ZERO), I16F16::ZERO);
    assert_eq!(I16F16::fade(I16F16::HALF), I16F16::HALF);
    assert_eq!(I16F16::fade(I16F16::ONE), I16F16::ONE);
}

#[test]
fn rng_splitmix64_and_chacha8_are_deterministic_and_seed_sensitive() {
    let mut sm_a = SplitMix64::new(0xDEAD_BEEF_CAFE_BABE);
    let mut sm_b = SplitMix64::new(0xDEAD_BEEF_CAFE_BABE);
    let mut sm_c = SplitMix64::new(0xDEAD_BEEF_CAFE_BABF);
    for _ in 0..32 {
        assert_eq!(sm_a.next_u64(), sm_b.next_u64());
    }
    assert_ne!(
        SplitMix64::new(0xDEAD_BEEF_CAFE_BABE).next_u64(),
        sm_c.next_u64()
    );

    let mut cc_a = ChaCha8Rng::seed_from_u64(42);
    let mut cc_b = ChaCha8Rng::seed_from_u64(42);
    let mut cc_c = ChaCha8Rng::seed_from_u64(43);
    let seq_a: Vec<u32> = (0..64).map(|_| cc_a.next_u32()).collect();
    let seq_b: Vec<u32> = (0..64).map(|_| cc_b.next_u32()).collect();
    let seq_c: Vec<u32> = (0..64).map(|_| cc_c.next_u32()).collect();
    assert_eq!(seq_a, seq_b);
    assert_ne!(seq_a, seq_c);
}

#[test]
fn toroidal_period_rejects_zero_and_wraps_all_primitives_exactly() {
    assert_eq!(
        ToroidalPeriod::new(0, 4),
        Err(ProcgenError::InvalidPeriod {
            period_x: 0,
            period_y: 4,
        })
    );
    assert_eq!(
        ToroidalPeriod::new(4, 0),
        Err(ProcgenError::InvalidPeriod {
            period_x: 4,
            period_y: 0,
        })
    );
    assert_eq!(wrap_toroidal(-1, 8), Some(7));

    let period = ToroidalPeriod::new(5, 7).expect("non-zero period is valid");
    let kinds = [
        NoiseKind::Value,
        NoiseKind::Perlin,
        NoiseKind::Simplex2D,
        NoiseKind::WorleyF1,
        NoiseKind::WorleyF2,
        NoiseKind::WorleyF2MinusF1,
    ];

    for kind in kinds {
        for sy in 0..14i32 {
            for sx in 0..10i32 {
                let x = I16F16::from_bits(sx * 21_845);
                let y = I16F16::from_bits(sy * 19_661);
                let base = sample_noise(kind, 1337, x, y, period);
                assert!(
                    base.to_bits() >= 0 && base.to_bits() <= I16F16::ONE.to_bits(),
                    "{kind:?} out of [0, 1]: {:?}",
                    base
                );

                // Exact periodicity at +/- integer multiples of (period_x, period_y).
                let x_plus = x.saturating_add(I16F16::from_int(5));
                let y_plus = y.saturating_add(I16F16::from_int(7));
                let x_minus = x.saturating_sub(I16F16::from_int(10));
                let y_minus = y.saturating_sub(I16F16::from_int(14));
                assert_eq!(
                    base,
                    sample_noise(kind, 1337, x_plus, y, period),
                    "{kind:?} +px"
                );
                assert_eq!(
                    base,
                    sample_noise(kind, 1337, x, y_plus, period),
                    "{kind:?} +py"
                );
                assert_eq!(
                    base,
                    sample_noise(kind, 1337, x_minus, y_minus, period),
                    "{kind:?} -2p"
                );
            }
        }
    }

    // Worley invariant: F1 <= F2 everywhere.
    for iy in 0..8i32 {
        for ix in 0..8i32 {
            let (f1, f2) = sample_worley(
                99,
                I16F16::from_bits(ix * 16_384),
                I16F16::from_bits(iy * 16_384),
                period,
            );
            assert!(
                f1.to_bits() <= f2.to_bits(),
                "F1 ({f1:?}) must be <= F2 ({f2:?})"
            );
        }
    }
}

#[test]
fn fractal_combinators_preserve_exact_toroidal_periodicity() {
    let period = ToroidalPeriod::new(4, 4).expect("valid period");
    let modes = [
        FractalMode::Fbm,
        FractalMode::Ridged,
        FractalMode::Turbulence,
    ];

    for mode in modes {
        let cfg = FractalConfig {
            kind: NoiseKind::Perlin,
            mode,
            octaves: 4,
            gain: I16F16::HALF,
            base_period: period,
        };
        for iy in 0..8i32 {
            for ix in 0..8i32 {
                let x = I16F16::from_bits(ix * 32_768);
                let y = I16F16::from_bits(iy * 32_768);
                let v = sample_fractal(&cfg, 777, x, y).expect("valid fractal config");
                assert!(v.to_bits() >= 0 && v.to_bits() <= I16F16::ONE.to_bits());
                let vx = sample_fractal(&cfg, 777, x.saturating_add(I16F16::from_int(4)), y)
                    .expect("valid");
                let vy = sample_fractal(&cfg, 777, x, y.saturating_add(I16F16::from_int(4)))
                    .expect("valid");
                assert_eq!(v, vx, "{mode:?} x wrap mismatch");
                assert_eq!(v, vy, "{mode:?} y wrap mismatch");
            }
        }
    }
}

#[test]
fn bayer_matrices_satisfy_permutation_and_symmetry_invariants() {
    for (matrix, dim) in [
        (BayerMatrix::Bayer2x2, 2u16),
        (BayerMatrix::Bayer4x4, 4u16),
        (BayerMatrix::Bayer8x8, 8u16),
    ] {
        assert_eq!(matrix.size(), dim);
        let total = usize::from(dim) * usize::from(dim);
        let mut seen = vec![false; total];
        for y in 0..dim {
            for x in 0..dim {
                let val = matrix.threshold(x, y) as usize;
                assert!(val < total, "{matrix:?} threshold {val} >= {total}");
                assert!(!seen[val], "{matrix:?} duplicate threshold {val}");
                seen[val] = true;
                // Periodic tiling of coordinates.
                assert_eq!(matrix.threshold(x, y), matrix.threshold(x + dim, y + dim));
            }
        }
        assert!(seen.into_iter().all(|s| s));
    }
    assert_eq!(BayerMatrix::None.signed_offset(3, 5, 32), 0);
}

#[test]
fn clut_quantization_picks_nearest_opaque_and_fails_closed_on_empty() {
    let empty =
        Palette::new(ColorMode::Indexed4, vec![], None).expect("empty palette valid in core");
    assert_eq!(
        quantize_rgb_to_clut(Rgba8::WHITE, &empty, ColorMode::Indexed4),
        Err(ProcgenError::EmptyOpaquePalette)
    );

    let pal = Palette::new(
        ColorMode::Indexed4,
        vec![
            Rgba8::TRANSPARENT,
            Rgba8::new(0, 0, 0, 255),
            Rgba8::new(255, 0, 0, 255),
            Rgba8::new(0, 255, 0, 255),
            Rgba8::new(0, 0, 255, 255),
        ],
        Some(0),
    )
    .expect("valid indexed4 palette");

    // Must skip transparent index 0 and match nearest opaque entry.
    assert_eq!(
        quantize_rgb_to_clut(Rgba8::new(240, 10, 10, 255), &pal, ColorMode::Indexed4),
        Ok(2)
    );
    assert_eq!(
        quantize_rgb_to_clut(Rgba8::new(10, 250, 20, 255), &pal, ColorMode::Indexed4),
        Ok(3)
    );

    let src = Rgba32Buffer::new_filled(8, 8, Rgba8::new(128, 128, 128, 255)).expect("8x8 rgba");
    let quantized =
        quantize_rgba_buffer(&src, &pal, ColorMode::Indexed4, BayerMatrix::Bayer4x4, 16)
            .expect("quantize succeeds");
    assert_eq!(quantized.color_mode(), ColorMode::Indexed4);
    assert_eq!(quantized.width(), 8);
    assert_eq!(quantized.height(), 8);
}

#[test]
fn review_regressions_ramp_peak_toroidal_wrap_and_palette_precheck() {
    // Regression 1: sample_ramp at t == ONE must hit stops[15] (not snap back to stops[14]).
    for preset in BiomePreset::ALL {
        let stops = preset.clut16_stops();
        let pal8 = preset.palette(ColorMode::Indexed8);
        assert_eq!(pal8.entries().len(), 256);
        assert_eq!(pal8.transparent_index(), Some(0));
        assert_eq!(pal8.entries()[0], Rgba8::TRANSPARENT, "{preset:?} entry 0");
        assert_eq!(pal8.entries()[1], stops[0], "{preset:?} entry 1");
        assert_eq!(pal8.entries()[255], stops[15], "{preset:?} entry 255");
    }

    // Regression 2: pixel_to_toroidal wraps in i64 before i32 cast for out-of-range coords.
    let max_p = ToroidalPeriod::new(MAX_TOROIDAL_PERIOD, MAX_TOROIDAL_PERIOD).expect("max period");
    let (u, v) = pixel_to_toroidal(2, 3, 0, 1, max_p);
    assert!(u.to_bits() >= 0 && u.to_bits() < (i32::from(MAX_TOROIDAL_PERIOD) << 16));
    assert!(v.to_bits() >= 0 && v.to_bits() < (i32::from(MAX_TOROIDAL_PERIOD) << 16));

    // Regression 3: invalid palette fails closed before allocating a 2048x2048 Rgba32Buffer.
    let empty = Palette::new(ColorMode::Indexed4, vec![], None).expect("empty pal");
    assert_eq!(
        generate_preset_with_palette(
            BiomePreset::Rock,
            0,
            2048,
            2048,
            ColorMode::Indexed4,
            &empty,
            BayerMatrix::Bayer4x4,
        ),
        Err(ProcgenError::EmptyOpaquePalette)
    );
}

#[test]
fn biome_preset_palettes_keep_indexed4_and_indexed8_paintable_and_quantizable() {
    let size = CanvasSize::new(16, 16).expect("16x16");
    for mode in [ColorMode::Indexed4, ColorMode::Indexed8] {
        for preset in BiomePreset::ALL {
            let generated =
                owo_pixel_procgen::generate_preset(preset, 42, 16, 16, mode, BayerMatrix::Bayer4x4)
                    .expect("generate preset");
            assert_eq!(
                generated.palette.transparent_index(),
                Some(0),
                "{preset:?} {mode:?} must reserve transparent_index = Some(0)"
            );
            assert_eq!(generated.palette.entries()[0], Rgba8::TRANSPARENT);

            let mut doc = Document::new(size, mode).expect("doc");
            let f0 = doc.frame_id(0).expect("f0");
            doc.set_palette(generated.palette.clone()).expect("set pal");
            let l0 = doc.root_layers()[0];
            doc.put_cel(l0, f0, 0, 0, generated.buffer)
                .expect("put generated cel");

            // Adding a new layer and painting on a sparse cel must NOT fail with NoTransparentPaletteIndex.
            let l1 = doc
                .add_layer("overlay", LayerKind::Image, None)
                .expect("add layer");
            doc.set_pixel(l1, f0, 3, 4, PixelValue::Index(1))
                .expect("painting on new cel after biome preset must succeed");

            // palette_quantize must also succeed with the biome palette.
            let quant_pal = preset.palette(mode);
            palette_quantize(&mut doc, quant_pal, None)
                .expect("palette_quantize after biome preset must succeed");
        }
    }
}

#[test]
fn brick_160x18_toroidal_determinism_and_all_8_clut16_stops() {
    for preset in BiomePreset::ALL {
        let stops = preset.clut16_stops();
        assert_eq!(stops.len(), 16);
        for (i, c) in stops.iter().enumerate() {
            assert_eq!(c.a, 255, "{preset:?} stop {i} must be opaque");
        }
    }
    let a = owo_pixel_procgen::generate_preset(
        BiomePreset::Brick,
        777,
        160,
        18,
        ColorMode::Indexed4,
        BayerMatrix::Bayer4x4,
    )
    .expect("brick 160x18 a");
    let b = owo_pixel_procgen::generate_preset(
        BiomePreset::Brick,
        777,
        160,
        18,
        ColorMode::Indexed4,
        BayerMatrix::Bayer4x4,
    )
    .expect("brick 160x18 b");
    assert_eq!(a.blake3_hash(), b.blake3_hash());
    assert_eq!(a.buffer.width(), 160);
    assert_eq!(a.buffer.height(), 18);
}
