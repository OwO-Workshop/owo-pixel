//! Tier 4 (Agent Fuzzing) stress & edge-case suite for `owo-pixel-procgen` (PIX-06).
//!
//! Exercises extreme seeds, 1x1 to 512x512 dimensions, invalid/degenerate palettes,
//! and 100k+ noise/fractal/dither operations with zero panics or overflows.

use owo_pixel_core::{ColorMode, Palette, Rgba8};
use owo_pixel_procgen::{
    BayerMatrix, BiomePreset, ChaCha8Rng, FractalConfig, FractalMode, I16F16, NoiseKind,
    ProcgenError, ToroidalPeriod, generate_preset, generate_preset_with_palette,
    quantize_rgb_to_clut, sample_fractal, sample_noise,
};

#[test]
fn fuzz_extreme_seeds_dimensions_and_degenerate_palettes_never_panic() {
    // 1. Invalid dimensions fail closed before allocation.
    for &(w, h) in &[
        (0u16, 0u16),
        (0, 64),
        (64, 0),
        (2049, 16),
        (16, 2049),
        (u16::MAX, u16::MAX),
    ] {
        assert_eq!(
            generate_preset(
                BiomePreset::Rock,
                0,
                w,
                h,
                ColorMode::Indexed4,
                BayerMatrix::Bayer4x4
            ),
            Err(ProcgenError::InvalidDimensions {
                width: w,
                height: h
            })
        );
    }

    // 2. Degenerate palettes: empty, all-transparent, single-color, oversized budget.
    let empty_pal = Palette::new(ColorMode::Indexed4, vec![], None).expect("empty pal");
    assert_eq!(
        generate_preset_with_palette(
            BiomePreset::Rock,
            0,
            8,
            8,
            ColorMode::Indexed4,
            &empty_pal,
            BayerMatrix::Bayer4x4
        ),
        Err(ProcgenError::EmptyOpaquePalette)
    );

    let all_trans = Palette::new(
        ColorMode::Indexed4,
        vec![Rgba8::TRANSPARENT, Rgba8::new(10, 20, 30, 0)],
        Some(0),
    )
    .expect("all-transparent pal");
    assert_eq!(
        generate_preset_with_palette(
            BiomePreset::Ice,
            u64::MAX,
            8,
            8,
            ColorMode::Indexed4,
            &all_trans,
            BayerMatrix::Bayer2x2
        ),
        Err(ProcgenError::EmptyOpaquePalette)
    );

    let single_color = Palette::new(
        ColorMode::Indexed4,
        vec![Rgba8::new(123, 45, 67, 255)],
        None,
    )
    .expect("single-color pal");
    let tex_single = generate_preset_with_palette(
        BiomePreset::Wood,
        u64::MAX,
        13,
        17,
        ColorMode::Indexed4,
        &single_color,
        BayerMatrix::Bayer8x8,
    )
    .expect("single-color palette succeeds");
    assert_eq!(tex_single.buffer.width(), 13);
    assert_eq!(tex_single.buffer.height(), 17);

    // 17-color Indexed8 palette passed to Indexed4 quantization fails closed.
    let oversized_for_4 = Palette::new(ColorMode::Indexed8, vec![Rgba8::WHITE; 17], None)
        .expect("17-color indexed8 pal");
    assert_eq!(
        quantize_rgb_to_clut(Rgba8::BLACK, &oversized_for_4, ColorMode::Indexed4),
        Err(ProcgenError::PaletteBudgetExceeded {
            max_entries: 16,
            actual: 17,
        })
    );

    // 3. Extreme seeds across 1x1 to 512x512 dimensions (including primes & non-square).
    let extreme_seeds = [
        0u64,
        1,
        2,
        u64::MAX,
        u64::MAX - 1,
        0x5555_5555_5555_5555,
        0xAAAA_AAAA_AAAA_AAAA,
    ];
    let dims: &[(u16, u16)] = &[
        (1, 1),
        (1, 7),
        (7, 1),
        (2, 3),
        (5, 5),
        (15, 17),
        (32, 32),
        (63, 65),
        (128, 128),
        (512, 512),
    ];

    for (idx, &(w, h)) in dims.iter().enumerate() {
        let preset = BiomePreset::ALL[idx % BiomePreset::ALL.len()];
        let seed = extreme_seeds[idx % extreme_seeds.len()];
        let mode = match idx % 3 {
            0 => ColorMode::Indexed4,
            1 => ColorMode::Indexed8,
            _ => ColorMode::Rgba32,
        };
        let dither = match idx % 4 {
            0 => BayerMatrix::None,
            1 => BayerMatrix::Bayer2x2,
            2 => BayerMatrix::Bayer4x4,
            _ => BayerMatrix::Bayer8x8,
        };
        let tex = generate_preset(preset, seed, w, h, mode, dither)
            .expect("valid dimension/seed must never fail");
        assert_eq!(tex.buffer.width(), w);
        assert_eq!(tex.buffer.height(), h);
    }

    // 4. 105,000+ randomized pure-integer noise/fractal/fixed-point ops with extreme coordinates.
    let mut rng = ChaCha8Rng::seed_from_u64(0xF022_0006);
    let kinds = [
        NoiseKind::Value,
        NoiseKind::Perlin,
        NoiseKind::Simplex2D,
        NoiseKind::WorleyF1,
        NoiseKind::WorleyF2,
        NoiseKind::WorleyF2MinusF1,
    ];
    let modes = [
        FractalMode::Fbm,
        FractalMode::Ridged,
        FractalMode::Turbulence,
    ];

    let mut ops = 0usize;
    for i in 0..105_000usize {
        let seed = rng.next_u64();
        let px = ((rng.next_u32() % 64) + 1) as u16;
        let py = ((rng.next_u32() % 64) + 1) as u16;
        let period = ToroidalPeriod::new(px, py).expect("1..=64 valid");
        let x = match i % 11 {
            0 => I16F16::MIN,
            1 => I16F16::MAX,
            2 => I16F16::ZERO,
            _ => I16F16::from_bits(rng.next_u32() as i32),
        };
        let y = match i % 13 {
            0 => I16F16::MAX,
            1 => I16F16::MIN,
            _ => I16F16::from_bits(rng.next_u32() as i32),
        };
        let kind = kinds[i % kinds.len()];
        if i % 4 == 0 {
            let cfg = FractalConfig {
                kind,
                mode: modes[i % modes.len()],
                octaves: ((i % 8) + 1) as u8,
                gain: rng.next_i16f16_unit(),
                base_period: period,
            };
            let v = sample_fractal(&cfg, seed, x, y).expect("valid fractal cfg");
            assert!(v.to_bits() >= 0 && v.to_bits() <= I16F16::ONE.to_bits());
        } else {
            let v = sample_noise(kind, seed, x, y, period);
            assert!(v.to_bits() >= 0 && v.to_bits() <= I16F16::ONE.to_bits());
        }
        ops += 1;
    }
    assert_eq!(ops, 105_000);
}
