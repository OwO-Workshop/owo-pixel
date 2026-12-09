//! Tier 2 (Integration, 1-5 s) tests for `owo-pixel-procgen` (PIX-06).
//!
//! Verifies all 8 biome presets pass toroidal edge-seam continuity and
//! 64x64 / 128x128 Indexed4 (16-color) / Indexed8 (256-color) CLUT budget gates.

use owo_pixel_core::{
    ColorMode, MAX_PALETTE_INDEXED4, MAX_PALETTE_INDEXED8, PixelBuffer, PixelValue, Rgba8,
};
use owo_pixel_procgen::{BayerMatrix, BiomePreset, generate_preset};

fn rgb_l1_diff(a: Rgba8, b: Rgba8) -> u64 {
    u64::from(a.r.abs_diff(b.r)) + u64::from(a.g.abs_diff(b.g)) + u64::from(a.b.abs_diff(b.b))
}

#[test]
fn all_eight_presets_parse_and_meet_clut_budgets_at_64x64_and_128x128() {
    assert_eq!(BiomePreset::ALL.len(), 8);

    for (alias, expected) in [
        ("rock", BiomePreset::Rock),
        (".rock", BiomePreset::Rock),
        ("red_rock_canyon", BiomePreset::Rock),
        (".sand", BiomePreset::Sand),
        ("desert_dunes", BiomePreset::Sand),
        (".mud", BiomePreset::Mud),
        ("alpine_mud_forest", BiomePreset::Mud),
        (".snow", BiomePreset::Snow),
        ("glacier_ridge", BiomePreset::Snow),
        (".ice", BiomePreset::Ice),
        (".wood", BiomePreset::Wood),
        ("weathered_wood", BiomePreset::Wood),
        (".brick", BiomePreset::Brick),
        ("cobblestone_masonry", BiomePreset::Brick),
        (".foliage", BiomePreset::Foliage),
        ("retro_foliage", BiomePreset::Foliage),
    ] {
        assert_eq!(BiomePreset::parse(alias), Some(expected), "alias {alias}");
    }

    for preset in BiomePreset::ALL {
        // 64x64 Indexed4 (16-color CLUT)
        let tex64 = generate_preset(
            preset,
            0x2026_0006,
            64,
            64,
            ColorMode::Indexed4,
            BayerMatrix::Bayer4x4,
        )
        .expect("64x64 Indexed4 preset generation succeeds");

        assert_eq!(tex64.buffer.width(), 64);
        assert_eq!(tex64.buffer.height(), 64);
        assert_eq!(tex64.buffer.color_mode(), ColorMode::Indexed4);
        assert!(tex64.palette.entries().len() <= MAX_PALETTE_INDEXED4);

        let mut used4 = [false; MAX_PALETTE_INDEXED4];
        for y in 0..64 {
            for x in 0..64 {
                match tex64.buffer.get_pixel(x, y).expect("in-bounds") {
                    PixelValue::Index(idx) => {
                        assert!(usize::from(idx) < tex64.palette.entries().len());
                        used4[usize::from(idx)] = true;
                    }
                    PixelValue::Rgba(_) => panic!("expected Indexed4 pixel"),
                }
            }
        }
        let distinct4 = used4.iter().filter(|&&b| b).count();
        assert!(
            distinct4 >= 4,
            "preset {:?} Indexed4 used only {distinct4} distinct colors",
            preset
        );

        // 128x128 Indexed8 (256-color CLUT)
        let tex128 = generate_preset(
            preset,
            0x2026_0006,
            128,
            128,
            ColorMode::Indexed8,
            BayerMatrix::Bayer8x8,
        )
        .expect("128x128 Indexed8 preset generation succeeds");

        assert_eq!(tex128.buffer.width(), 128);
        assert_eq!(tex128.buffer.height(), 128);
        assert_eq!(tex128.buffer.color_mode(), ColorMode::Indexed8);
        assert!(tex128.palette.entries().len() <= MAX_PALETTE_INDEXED8);

        let mut used8 = [false; MAX_PALETTE_INDEXED8];
        for y in 0..128 {
            for x in 0..128 {
                match tex128.buffer.get_pixel(x, y).expect("in-bounds") {
                    PixelValue::Index(idx) => {
                        assert!(usize::from(idx) < tex128.palette.entries().len());
                        used8[usize::from(idx)] = true;
                    }
                    PixelValue::Rgba(_) => panic!("expected Indexed8 pixel"),
                }
            }
        }
        let distinct8 = used8.iter().filter(|&&b| b).count();
        assert!(
            distinct8 >= 16,
            "preset {:?} Indexed8 used only {distinct8} distinct colors",
            preset
        );
    }
}

#[test]
fn all_eight_presets_pass_toroidal_edge_seam_continuity() {
    // Evaluate in Rgba32 (undithered) so seam continuity measures the true procedural field
    // without Bayer quantization noise masking or exaggerating differences.
    let w = 64u16;
    let h = 64u16;

    for preset in BiomePreset::ALL {
        let tex = generate_preset(preset, 4242, w, h, ColorMode::Rgba32, BayerMatrix::None)
            .expect("Rgba32 generation succeeds");
        let PixelBuffer::Rgba32(buf) = &tex.buffer else {
            panic!("expected Rgba32 buffer");
        };

        // Compare horizontal wrap seam (w-1 -> 0) against mean interior horizontal step.
        let mut seam_x_sum = 0u64;
        let mut interior_x_sum = 0u64;
        let mut interior_x_cnt = 0u64;
        for y in 0..h {
            seam_x_sum += rgb_l1_diff(buf.get(w - 1, y).unwrap(), buf.get(0, y).unwrap());
            for x in 0..(w - 1) {
                interior_x_sum += rgb_l1_diff(buf.get(x, y).unwrap(), buf.get(x + 1, y).unwrap());
                interior_x_cnt += 1;
            }
        }

        // Compare vertical wrap seam (h-1 -> 0) against mean interior vertical step.
        let mut seam_y_sum = 0u64;
        let mut interior_y_sum = 0u64;
        let mut interior_y_cnt = 0u64;
        for x in 0..w {
            seam_y_sum += rgb_l1_diff(buf.get(x, h - 1).unwrap(), buf.get(x, 0).unwrap());
            for y in 0..(h - 1) {
                interior_y_sum += rgb_l1_diff(buf.get(x, y).unwrap(), buf.get(x, y + 1).unwrap());
                interior_y_cnt += 1;
            }
        }

        // Integer comparison: seam_mean <= 2 * interior_mean + 8 (accounts for plank/brick mortar rows
        // landing directly on y == 0 while still catching any real toroidal seam jump).
        let seam_x_avg = seam_x_sum / u64::from(h);
        let interior_x_avg = interior_x_sum / interior_x_cnt;
        let seam_y_avg = seam_y_sum / u64::from(w);
        let interior_y_avg = interior_y_sum / interior_y_cnt;

        // Brick and Wood deliberately place mortar/plank seams on periodic quarter-grid boundaries
        // (x = 0, w/4, ... and y = 0, h/4, ...); verify the wrap seam matches the interior periodic seam.
        let ref_x_sum: u64 = (0..h)
            .map(|y| rgb_l1_diff(buf.get(w / 4 - 1, y).unwrap(), buf.get(w / 4, y).unwrap()))
            .sum();
        let ref_x_avg = ref_x_sum / u64::from(h);
        let ref_y_sum: u64 = (0..w)
            .map(|x| rgb_l1_diff(buf.get(x, h / 4 - 1).unwrap(), buf.get(x, h / 4).unwrap()))
            .sum();
        let ref_y_avg = ref_y_sum / u64::from(w);

        assert!(
            seam_x_avg <= (interior_x_avg * 2 + 12).max(ref_x_avg * 2 + 12),
            "preset {:?} X seam discontinuity: seam_x_avg={seam_x_avg}, interior_x_avg={interior_x_avg}, ref_x_avg={ref_x_avg}",
            preset
        );
        assert!(
            seam_y_avg <= (interior_y_avg * 2 + 12).max(ref_y_avg * 2 + 12),
            "preset {:?} Y seam discontinuity: seam_y_avg={seam_y_avg}, interior_y_avg={interior_y_avg}, ref_y_avg={ref_y_avg}",
            preset
        );
    }
}
