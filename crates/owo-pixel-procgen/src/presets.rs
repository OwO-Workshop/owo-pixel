//! All 8 deterministic toroidal retro biome presets (`rock`, `sand`, `mud`,
//! `snow`, `ice`, `wood`, `brick`, `foliage`) with 4-bit (16-color) and
//! 8-bit (256-color) PS1/N64 CLUT palettes.

use alloc::vec::Vec;

use owo_pixel_core::{
    ColorMode, MAX_CANVAS_DIM, MAX_PALETTE_INDEXED4, MAX_PALETTE_INDEXED8, Palette, PixelBuffer,
    Rgba8, Rgba32Buffer,
};

use crate::dither::{BayerMatrix, quantize_rgb_to_clut, quantize_rgba_buffer};
use crate::noise::{
    FractalConfig, FractalMode, NoiseKind, ToroidalPeriod, pixel_to_toroidal, sample_fractal,
    sample_noise,
};
use crate::rng::{ChaCha8Rng, hash_lattice_2d, mix64};
use crate::{I16F16, ProcgenError};

/// The 8 canonical retro biome texture presets for OwO Pixel / OwO Engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BiomePreset {
    Rock,
    Sand,
    Mud,
    Snow,
    Ice,
    Wood,
    Brick,
    Foliage,
}

impl BiomePreset {
    /// All 8 presets in canonical deterministic order.
    pub const ALL: [Self; 8] = [
        Self::Rock,
        Self::Sand,
        Self::Mud,
        Self::Snow,
        Self::Ice,
        Self::Wood,
        Self::Brick,
        Self::Foliage,
    ];

    /// Canonical short preset identifier.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Rock => "rock",
            Self::Sand => "sand",
            Self::Mud => "mud",
            Self::Snow => "snow",
            Self::Ice => "ice",
            Self::Wood => "wood",
            Self::Brick => "brick",
            Self::Foliage => "foliage",
        }
    }

    /// Parse a preset name (accepts `"rock"`, `".rock"`, and `.owo-spec` aliases).
    pub fn parse(name: &str) -> Option<Self> {
        let normalized = name.strip_prefix('.').unwrap_or(name);
        match normalized {
            "rock" | "red_rock_canyon" => Some(Self::Rock),
            "sand" | "desert_dunes" => Some(Self::Sand),
            "mud" | "alpine_mud_forest" => Some(Self::Mud),
            "snow" | "glacier_ridge" => Some(Self::Snow),
            "ice" => Some(Self::Ice),
            "wood" | "weathered_wood" => Some(Self::Wood),
            "brick" | "cobblestone_masonry" => Some(Self::Brick),
            "foliage" | "retro_foliage" => Some(Self::Foliage),
            _ => None,
        }
    }

    /// Curated 16-color PS1/N64 CLUT stops (darkest to brightest) for this biome.
    pub const fn clut16_stops(self) -> [Rgba8; 16] {
        match self {
            Self::Rock => [
                Rgba8::new(34, 21, 18, 255),
                Rgba8::new(50, 29, 23, 255),
                Rgba8::new(66, 37, 28, 255),
                Rgba8::new(82, 46, 33, 255),
                Rgba8::new(99, 55, 38, 255),
                Rgba8::new(116, 65, 44, 255),
                Rgba8::new(134, 76, 51, 255),
                Rgba8::new(150, 88, 58, 255),
                Rgba8::new(166, 100, 67, 255),
                Rgba8::new(181, 113, 77, 255),
                Rgba8::new(195, 127, 89, 255),
                Rgba8::new(207, 142, 103, 255),
                Rgba8::new(218, 158, 118, 255),
                Rgba8::new(228, 174, 136, 255),
                Rgba8::new(237, 192, 156, 255),
                Rgba8::new(246, 212, 180, 255),
            ],
            Self::Sand => [
                Rgba8::new(92, 68, 38, 255),
                Rgba8::new(110, 83, 46, 255),
                Rgba8::new(128, 98, 55, 255),
                Rgba8::new(145, 113, 65, 255),
                Rgba8::new(161, 128, 76, 255),
                Rgba8::new(176, 142, 87, 255),
                Rgba8::new(190, 156, 98, 255),
                Rgba8::new(203, 169, 110, 255),
                Rgba8::new(214, 181, 123, 255),
                Rgba8::new(224, 193, 136, 255),
                Rgba8::new(232, 204, 150, 255),
                Rgba8::new(239, 214, 164, 255),
                Rgba8::new(244, 223, 178, 255),
                Rgba8::new(248, 232, 194, 255),
                Rgba8::new(252, 240, 210, 255),
                Rgba8::new(255, 248, 228, 255),
            ],
            Self::Mud => [
                Rgba8::new(24, 20, 14, 255),
                Rgba8::new(35, 28, 19, 255),
                Rgba8::new(47, 37, 24, 255),
                Rgba8::new(60, 46, 30, 255),
                Rgba8::new(72, 56, 36, 255),
                Rgba8::new(84, 65, 42, 255),
                Rgba8::new(96, 75, 48, 255),
                Rgba8::new(108, 85, 55, 255),
                Rgba8::new(118, 95, 62, 255),
                Rgba8::new(124, 105, 66, 255),
                Rgba8::new(112, 110, 62, 255),
                Rgba8::new(96, 112, 58, 255),
                Rgba8::new(84, 118, 56, 255),
                Rgba8::new(98, 132, 66, 255),
                Rgba8::new(122, 148, 82, 255),
                Rgba8::new(150, 168, 106, 255),
            ],
            Self::Snow => [
                Rgba8::new(108, 126, 154, 255),
                Rgba8::new(122, 140, 168, 255),
                Rgba8::new(136, 154, 180, 255),
                Rgba8::new(150, 168, 192, 255),
                Rgba8::new(164, 180, 204, 255),
                Rgba8::new(178, 192, 214, 255),
                Rgba8::new(190, 204, 224, 255),
                Rgba8::new(202, 214, 232, 255),
                Rgba8::new(212, 224, 238, 255),
                Rgba8::new(222, 232, 244, 255),
                Rgba8::new(230, 238, 248, 255),
                Rgba8::new(237, 243, 251, 255),
                Rgba8::new(243, 247, 253, 255),
                Rgba8::new(248, 251, 254, 255),
                Rgba8::new(252, 254, 255, 255),
                Rgba8::new(255, 255, 255, 255),
            ],
            Self::Ice => [
                Rgba8::new(18, 42, 74, 255),
                Rgba8::new(26, 58, 96, 255),
                Rgba8::new(36, 76, 118, 255),
                Rgba8::new(48, 95, 140, 255),
                Rgba8::new(62, 114, 160, 255),
                Rgba8::new(78, 134, 180, 255),
                Rgba8::new(96, 152, 196, 255),
                Rgba8::new(116, 170, 210, 255),
                Rgba8::new(136, 188, 222, 255),
                Rgba8::new(156, 204, 232, 255),
                Rgba8::new(176, 218, 240, 255),
                Rgba8::new(194, 229, 246, 255),
                Rgba8::new(212, 238, 250, 255),
                Rgba8::new(228, 246, 253, 255),
                Rgba8::new(242, 252, 255, 255),
                Rgba8::new(252, 255, 255, 255),
            ],
            Self::Wood => [
                Rgba8::new(38, 24, 14, 255),
                Rgba8::new(52, 33, 19, 255),
                Rgba8::new(67, 43, 25, 255),
                Rgba8::new(82, 53, 31, 255),
                Rgba8::new(97, 64, 38, 255),
                Rgba8::new(112, 75, 45, 255),
                Rgba8::new(127, 86, 52, 255),
                Rgba8::new(141, 98, 60, 255),
                Rgba8::new(155, 110, 69, 255),
                Rgba8::new(168, 122, 79, 255),
                Rgba8::new(180, 135, 90, 255),
                Rgba8::new(191, 148, 102, 255),
                Rgba8::new(202, 161, 115, 255),
                Rgba8::new(212, 174, 129, 255),
                Rgba8::new(222, 188, 145, 255),
                Rgba8::new(233, 204, 164, 255),
            ],
            Self::Brick => [
                Rgba8::new(42, 38, 36, 255),
                Rgba8::new(62, 58, 54, 255),
                Rgba8::new(84, 78, 72, 255),
                Rgba8::new(108, 100, 92, 255),
                Rgba8::new(96, 36, 28, 255),
                Rgba8::new(114, 44, 34, 255),
                Rgba8::new(130, 52, 40, 255),
                Rgba8::new(146, 60, 46, 255),
                Rgba8::new(160, 69, 52, 255),
                Rgba8::new(174, 79, 60, 255),
                Rgba8::new(186, 90, 68, 255),
                Rgba8::new(198, 102, 78, 255),
                Rgba8::new(208, 116, 90, 255),
                Rgba8::new(218, 132, 104, 255),
                Rgba8::new(228, 152, 124, 255),
                Rgba8::new(238, 176, 150, 255),
            ],
            Self::Foliage => [
                Rgba8::new(16, 34, 18, 255),
                Rgba8::new(22, 46, 22, 255),
                Rgba8::new(29, 59, 26, 255),
                Rgba8::new(37, 73, 31, 255),
                Rgba8::new(46, 88, 36, 255),
                Rgba8::new(56, 104, 41, 255),
                Rgba8::new(67, 120, 47, 255),
                Rgba8::new(79, 136, 53, 255),
                Rgba8::new(92, 152, 60, 255),
                Rgba8::new(107, 168, 67, 255),
                Rgba8::new(124, 182, 75, 255),
                Rgba8::new(142, 196, 85, 255),
                Rgba8::new(161, 209, 98, 255),
                Rgba8::new(180, 221, 114, 255),
                Rgba8::new(200, 232, 134, 255),
                Rgba8::new(220, 242, 160, 255),
            ],
        }
    }

    /// Build the canonical CLUT `Palette` for this preset and `ColorMode`.
    ///
    /// Reserves index `0` as `Rgba8::TRANSPARENT` (`transparent_index: Some(0)`) for indexed modes
    /// so subsequent sparse cel painting and `palette_quantize` always have a valid empty index.
    pub fn palette(self, mode: ColorMode) -> Palette {
        let stops = self.clut16_stops();
        match mode {
            ColorMode::Indexed4 => {
                let mut entries = Vec::with_capacity(MAX_PALETTE_INDEXED4);
                entries.push(Rgba8::TRANSPARENT);
                for idx in 0..(MAX_PALETTE_INDEXED4 - 1) {
                    let t = I16F16::from_bits(((idx as i32) << 16) / 14);
                    entries.push(sample_ramp(&stops, t));
                }
                debug_assert_eq!(entries.len(), MAX_PALETTE_INDEXED4);
                Palette::new(ColorMode::Indexed4, entries, Some(0))
                    .unwrap_or_else(|_| Palette::default_for_mode(ColorMode::Indexed4))
            }
            ColorMode::Indexed8 => {
                let mut entries = Vec::with_capacity(MAX_PALETTE_INDEXED8);
                entries.push(Rgba8::TRANSPARENT);
                for idx in 0..(MAX_PALETTE_INDEXED8 - 1) {
                    let t = I16F16::from_bits(((idx as i32) << 16) / 254);
                    entries.push(sample_ramp(&stops, t));
                }
                debug_assert_eq!(entries.len(), MAX_PALETTE_INDEXED8);
                Palette::new(ColorMode::Indexed8, entries, Some(0))
                    .unwrap_or_else(|_| Palette::default_for_mode(ColorMode::Indexed8))
            }
            ColorMode::Rgba32 => Palette::default_for_mode(ColorMode::Rgba32),
        }
    }

    /// Default Bayer dither strength (in RGB channel units) tuned for this preset.
    const fn dither_strength(self, mode: ColorMode) -> u8 {
        match mode {
            ColorMode::Indexed4 => match self {
                Self::Snow | Self::Sand => 14,
                Self::Foliage | Self::Rock => 22,
                _ => 18,
            },
            ColorMode::Indexed8 => 6,
            ColorMode::Rgba32 => 0,
        }
    }
}

/// Output of a deterministic procedural texture generation pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedTexture {
    pub preset: BiomePreset,
    pub seed: u64,
    pub dither: BayerMatrix,
    pub palette: Palette,
    pub buffer: PixelBuffer,
}

impl GeneratedTexture {
    /// Deterministic BLAKE3 digest over `(preset, width, height, mode, palette, raw buffer bytes)`.
    pub fn blake3_hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(self.preset.id().as_bytes());
        hasher.update(&self.buffer.width().to_le_bytes());
        hasher.update(&self.buffer.height().to_le_bytes());
        let mode_byte: u8 = match self.buffer.color_mode() {
            ColorMode::Indexed4 => 4,
            ColorMode::Indexed8 => 8,
            ColorMode::Rgba32 => 32,
        };
        hasher.update(&[mode_byte]);
        for entry in self.palette.entries() {
            hasher.update(&entry.to_bytes());
        }
        match &self.buffer {
            PixelBuffer::Indexed4(b) => {
                hasher.update(b.as_packed_bytes());
            }
            PixelBuffer::Indexed8(b) => {
                hasher.update(b.as_bytes());
            }
            PixelBuffer::Rgba32(b) => {
                hasher.update(b.as_bytes());
            }
        }
        *hasher.finalize().as_bytes()
    }
}

/// Generate a deterministic toroidal biome texture using the preset's built-in CLUT palette.
pub fn generate_preset(
    preset: BiomePreset,
    seed: u64,
    width: u16,
    height: u16,
    mode: ColorMode,
    dither: BayerMatrix,
) -> Result<GeneratedTexture, ProcgenError> {
    let palette = preset.palette(mode);
    generate_preset_with_palette(preset, seed, width, height, mode, &palette, dither)
}

/// Generate a deterministic toroidal biome texture quantized against a caller-provided `Palette`.
pub fn generate_preset_with_palette(
    preset: BiomePreset,
    seed: u64,
    width: u16,
    height: u16,
    mode: ColorMode,
    palette: &Palette,
    dither: BayerMatrix,
) -> Result<GeneratedTexture, ProcgenError> {
    if width == 0 || height == 0 || width > MAX_CANVAS_DIM || height > MAX_CANVAS_DIM {
        return Err(ProcgenError::InvalidDimensions { width, height });
    }
    if mode != ColorMode::Rgba32 {
        let _ = quantize_rgb_to_clut(Rgba8::BLACK, palette, mode)?;
    }

    // Derive per-layer sub-seeds deterministically via ChaCha8Rng.
    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ preset_domain_tag(preset));
    let s0 = rng.next_u64();
    let s1 = rng.next_u64();

    let stops = preset.clut16_stops();
    let mut rgba = Rgba32Buffer::new_filled(width, height, Rgba8::BLACK)?;

    for py in 0..height {
        for px in 0..width {
            let value = eval_preset_pixel(preset, s0, s1, px, py, width, height)?;
            let color = sample_ramp(&stops, value);
            rgba.set(px, py, color)?;
        }
    }

    let strength = preset.dither_strength(mode);
    let buffer = quantize_rgba_buffer(&rgba, palette, mode, dither, strength)?;

    Ok(GeneratedTexture {
        preset,
        seed,
        dither,
        palette: palette.clone(),
        buffer,
    })
}

const fn preset_domain_tag(preset: BiomePreset) -> u64 {
    match preset {
        BiomePreset::Rock => 0x524F_434B_0000_0001,
        BiomePreset::Sand => 0x5341_4E44_0000_0002,
        BiomePreset::Mud => 0x4D55_4400_0000_0003,
        BiomePreset::Snow => 0x534E_4F57_0000_0004,
        BiomePreset::Ice => 0x4943_4500_0000_0005,
        BiomePreset::Wood => 0x574F_4F44_0000_0006,
        BiomePreset::Brick => 0x4252_4943_4B00_0007,
        BiomePreset::Foliage => 0x464F_4C49_4147_0008,
    }
}

fn sample_ramp(stops: &[Rgba8; 16], t: I16F16) -> Rgba8 {
    let clamped = t.clamp_unit().to_bits() as u32;
    if clamped >= I16F16::ONE.to_bits() as u32 {
        return stops[15];
    }
    let scaled = clamped * 15; // [0, 15 << 16)
    let idx = (scaled >> 16) as usize;
    let frac = (scaled & 0xFFFF) as i32;
    let a = stops[idx];
    let b = stops[idx + 1];
    let lerp_ch = |c0: u8, c1: u8| -> u8 {
        let diff = i32::from(c1) - i32::from(c0);
        let v = i32::from(c0) + ((diff * frac + 32_768) >> 16);
        v.clamp(0, 255) as u8
    };
    Rgba8::new(lerp_ch(a.r, b.r), lerp_ch(a.g, b.g), lerp_ch(a.b, b.b), 255)
}

fn eval_preset_pixel(
    preset: BiomePreset,
    s0: u64,
    s1: u64,
    px: u16,
    py: u16,
    width: u16,
    height: u16,
) -> Result<I16F16, ProcgenError> {
    match preset {
        BiomePreset::Rock => {
            // Stratified sandstone: anisotropic ridged Perlin + Worley fracture seams.
            let p_strata = ToroidalPeriod::new(4, 8)?;
            let (u, v) = pixel_to_toroidal(px, py, width, height, p_strata);
            let strata = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Perlin,
                    mode: FractalMode::Ridged,
                    octaves: 4,
                    gain: I16F16::HALF,
                    base_period: p_strata,
                },
                s0,
                u,
                v,
            )?;
            let p_cracks = ToroidalPeriod::new(4, 4)?;
            let (cu, cv) = pixel_to_toroidal(px, py, width, height, p_cracks);
            let cracks = sample_noise(NoiseKind::WorleyF2MinusF1, s1, cu, cv, p_cracks);
            let combined = strata
                .mul(I16F16::from_bits(45_875)) // 0.70
                .saturating_add(cracks.mul(I16F16::from_bits(19_661))); // 0.30
            Ok(combined.clamp_unit())
        }
        BiomePreset::Sand => {
            // Wind-rippled dunes: stretched horizontal ripples + fine Simplex sand grain.
            let p_dune = ToroidalPeriod::new(2, 8)?;
            let (u, v) = pixel_to_toroidal(px, py, width, height, p_dune);
            let dune = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Value,
                    mode: FractalMode::Fbm,
                    octaves: 3,
                    gain: I16F16::HALF,
                    base_period: p_dune,
                },
                s0,
                u,
                v,
            )?;
            let p_grain = ToroidalPeriod::new(16, 16)?;
            let (gu, gv) = pixel_to_toroidal(px, py, width, height, p_grain);
            let grain = sample_noise(NoiseKind::Simplex2D, s1, gu, gv, p_grain);
            let combined = dune
                .mul(I16F16::from_bits(52_429)) // 0.80
                .saturating_add(grain.mul(I16F16::from_bits(13_107))); // 0.20
            Ok(combined.clamp_unit())
        }
        BiomePreset::Mud => {
            // Wet alpine loam & moss patches: fBm Simplex + Worley F1 puddles/clumps.
            let p_loam = ToroidalPeriod::new(4, 4)?;
            let (u, v) = pixel_to_toroidal(px, py, width, height, p_loam);
            let loam = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Simplex2D,
                    mode: FractalMode::Fbm,
                    octaves: 4,
                    gain: I16F16::from_bits(36_045), // 0.55
                    base_period: p_loam,
                },
                s0,
                u,
                v,
            )?;
            let p_clump = ToroidalPeriod::new(6, 6)?;
            let (cu, cv) = pixel_to_toroidal(px, py, width, height, p_clump);
            let clump = sample_noise(NoiseKind::WorleyF1, s1, cu, cv, p_clump);
            let combined = loam
                .mul(I16F16::from_bits(42_598)) // 0.65
                .saturating_add(clump.mul(I16F16::from_bits(22_938))); // 0.35
            Ok(combined.clamp_unit())
        }
        BiomePreset::Snow => {
            // Packed wind-drifted snow: smooth fBm Perlin drifts + subtle Value sparkle.
            let p_drift = ToroidalPeriod::new(3, 5)?;
            let (u, v) = pixel_to_toroidal(px, py, width, height, p_drift);
            let drift = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Perlin,
                    mode: FractalMode::Fbm,
                    octaves: 3,
                    gain: I16F16::from_bits(29_491), // 0.45
                    base_period: p_drift,
                },
                s0,
                u,
                v,
            )?;
            let p_spark = ToroidalPeriod::new(16, 16)?;
            let (su, sv) = pixel_to_toroidal(px, py, width, height, p_spark);
            let spark = sample_noise(NoiseKind::Value, s1, su, sv, p_spark);
            let combined = drift
                .mul(I16F16::from_bits(55_706)) // 0.85
                .saturating_add(spark.mul(I16F16::from_bits(9_830))); // 0.15
            Ok(combined.clamp_unit())
        }
        BiomePreset::Ice => {
            // Glacial blue ice & frost fissures: Worley F2-F1 crystalline veins + turbulence glow.
            let p_vein = ToroidalPeriod::new(4, 4)?;
            let (u, v) = pixel_to_toroidal(px, py, width, height, p_vein);
            let fissures = sample_noise(NoiseKind::WorleyF2MinusF1, s0, u, v, p_vein);
            let glow = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Simplex2D,
                    mode: FractalMode::Turbulence,
                    octaves: 4,
                    gain: I16F16::HALF,
                    base_period: p_vein,
                },
                s1,
                u,
                v,
            )?;
            // Invert fissures slightly so bright frost cracks pop over deep glacier blue.
            let crack_highlight = I16F16::ONE.saturating_sub(fissures);
            let combined = glow
                .mul(I16F16::from_bits(39_322)) // 0.60
                .saturating_add(crack_highlight.mul(I16F16::from_bits(26_214))); // 0.40
            Ok(combined.clamp_unit())
        }
        BiomePreset::Wood => {
            // Grain-aligned planks: anisotropic wood grain + 4 periodic horizontal planks.
            let p_plank = ToroidalPeriod::new(2, 4)?;
            let (_, v) = pixel_to_toroidal(px, py, width, height, p_plank);
            let plank_id = v.floor_int().rem_euclid(4);
            let plank_fy = v.fract();
            // Dark plank seam at top edge of each plank.
            if plank_fy.to_bits() < 4_096 {
                return Ok(I16F16::from_bits(4_096));
            }
            let plank_seed = mix64(s0 ^ (plank_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let p_grain = ToroidalPeriod::new(2, 12)?;
            let (gu, gv) = pixel_to_toroidal(px, py, width, height, p_grain);
            let grain = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Perlin,
                    mode: FractalMode::Turbulence,
                    octaves: 3,
                    gain: I16F16::HALF,
                    base_period: p_grain,
                },
                plank_seed,
                gu,
                gv,
            )?;
            let plank_bias =
                I16F16::from_bits(((hash_lattice_2d(s1, plank_id, 0) & 0x3FFF) as i32) + 8_192);
            let combined = grain
                .mul(I16F16::from_bits(49_152)) // 0.75
                .saturating_add(plank_bias.mul(I16F16::from_bits(16_384))); // 0.25
            Ok(combined.clamp_unit())
        }
        BiomePreset::Brick => {
            // Interlocking retro masonry: 4x4 running-bond staggered bricks (even rows => exact wrap).
            let p_grid = ToroidalPeriod::new(4, 4)?;
            let (u, v) = pixel_to_toroidal(px, py, width, height, p_grid);
            let row = v.floor_int().rem_euclid(4);
            let stagger = if (row & 1) == 1 {
                I16F16::HALF
            } else {
                I16F16::ZERO
            };
            let u_stag = u.saturating_add(stagger);
            let col = u_stag.floor_int().rem_euclid(4);
            let fx = u_stag.fract();
            let fy = v.fract();

            let p_wear = ToroidalPeriod::new(8, 8)?;
            let (wu, wv) = pixel_to_toroidal(px, py, width, height, p_wear);
            let wear = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Perlin,
                    mode: FractalMode::Fbm,
                    octaves: 3,
                    gain: I16F16::HALF,
                    base_period: p_wear,
                },
                s0,
                wu,
                wv,
            )?;

            // Mortar band uses lower 25% of palette ramp (indices 0..3).
            if fx.to_bits() < 5_243 || fy.to_bits() < 7_864 {
                return Ok(wear.mul(I16F16::from_bits(13_107))); // [0.0, 0.20]
            }

            // Brick face uses upper 75% of palette ramp (indices 4..15) with per-brick variation.
            let brick_hash = hash_lattice_2d(s1, col, row);
            let brick_tint = I16F16::from_bits((brick_hash & 0xFFFF) as i32);
            let face = I16F16::from_bits(19_661) // 0.30 base
                .saturating_add(wear.mul(I16F16::from_bits(26_214))) // 0.40 wear
                .saturating_add(brick_tint.mul(I16F16::from_bits(19_661))); // 0.30 brick variation
            Ok(face.clamp_unit())
        }
        BiomePreset::Foliage => {
            // Retro dithered leaf canopy: Worley F1 leaf clusters + turbulence canopy highlights.
            let p_leaf = ToroidalPeriod::new(6, 6)?;
            let (u, v) = pixel_to_toroidal(px, py, width, height, p_leaf);
            let leaves =
                I16F16::ONE.saturating_sub(sample_noise(NoiseKind::WorleyF1, s0, u, v, p_leaf));
            let p_canopy = ToroidalPeriod::new(4, 4)?;
            let (cu, cv) = pixel_to_toroidal(px, py, width, height, p_canopy);
            let canopy = sample_fractal(
                &FractalConfig {
                    kind: NoiseKind::Simplex2D,
                    mode: FractalMode::Turbulence,
                    octaves: 3,
                    gain: I16F16::HALF,
                    base_period: p_canopy,
                },
                s1,
                cu,
                cv,
            )?;
            let combined = leaves
                .mul(I16F16::from_bits(39_322)) // 0.60
                .saturating_add(canopy.mul(I16F16::from_bits(26_214))); // 0.40
            Ok(combined.clamp_unit())
        }
    }
}
