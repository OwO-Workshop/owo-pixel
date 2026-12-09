//! Tier 3 Sim cross-target BLAKE3 parity harness (`--features sim`).
//!
//! Zero sim symbols are compiled into default release builds.

use owo_pixel_core::ColorMode;

use crate::{
    BayerMatrix, BiomePreset, FractalConfig, FractalMode, I16F16, NoiseKind, ToroidalPeriod,
    generate_preset, sample_fractal, sample_noise,
};

/// Canonical BLAKE3 digest across all 8 biome presets (64x64 Indexed4 + 128x128 Indexed8)
/// and every noise primitive / fractal combinator.
///
/// Must match bit-for-bit across `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`,
/// and `wasm32-unknown-unknown`.
pub fn all_presets_parity_hash() -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();

    // 1. All 8 biome presets at 64x64 Indexed4 (Bayer4x4) and 128x128 Indexed8 (Bayer8x8).
    for (idx, preset) in BiomePreset::ALL.iter().copied().enumerate() {
        let seed = 0x5049_5830_3600_0000u64 ^ (idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);

        if let Ok(tex64) = generate_preset(
            preset,
            seed,
            64,
            64,
            ColorMode::Indexed4,
            BayerMatrix::Bayer4x4,
        ) {
            hasher.update(&tex64.blake3_hash());
        }

        if let Ok(tex128) = generate_preset(
            preset,
            seed.wrapping_add(1),
            128,
            128,
            ColorMode::Indexed8,
            BayerMatrix::Bayer8x8,
        ) {
            hasher.update(&tex128.blake3_hash());
        }
    }

    // 2. Direct noise primitives & fractal combinators on a 16x16 toroidal grid.
    if let Ok(period) = ToroidalPeriod::new(4, 4) {
        let kinds = [
            NoiseKind::Value,
            NoiseKind::Perlin,
            NoiseKind::Simplex2D,
            NoiseKind::WorleyF1,
            NoiseKind::WorleyF2,
            NoiseKind::WorleyF2MinusF1,
        ];
        for kind in kinds {
            for y in 0..16i32 {
                for x in 0..16i32 {
                    let v = sample_noise(
                        kind,
                        0xCAFE_BABE_1234_5678,
                        I16F16::from_bits(x * 16_384),
                        I16F16::from_bits(y * 16_384),
                        period,
                    );
                    hasher.update(&v.to_bits().to_le_bytes());
                }
            }
        }

        for mode in [
            FractalMode::Fbm,
            FractalMode::Ridged,
            FractalMode::Turbulence,
        ] {
            let cfg = FractalConfig {
                kind: NoiseKind::Perlin,
                mode,
                octaves: 4,
                gain: I16F16::HALF,
                base_period: period,
            };
            for y in 0..8i32 {
                for x in 0..8i32 {
                    if let Ok(v) = sample_fractal(
                        &cfg,
                        0x0123_4567_89AB_CDEF,
                        I16F16::from_bits(x * 32_768),
                        I16F16::from_bits(y * 32_768),
                    ) {
                        hasher.update(&v.to_bits().to_le_bytes());
                    }
                }
            }
        }
    }

    *hasher.finalize().as_bytes()
}
