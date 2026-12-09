//! Aseprite-compatible sprite-sheet JSON & `owo-buddies.json` (16x16 2-color OwO Spec) emitter.

use std::collections::BTreeSet;
use std::path::Path;

use owo_pixel_core::{BlendMode, ColorMode, Document, LayerId, LayerKind, TagDirection};

use crate::IoError;
use crate::fs::write_atomic_batch;
use crate::json::{JsonValue, format_rgb_hex};
use crate::png::{
    SpriteSheetGeometry, SpriteSheetLayout, compute_spritesheet_geometry, encode_png_rgba,
    encode_spritesheet_png,
};

/// Required logical grid width/height for `OwO Spec` `16x16` OwO Buddy sprites.
pub const OWO_BUDDY_LOGICAL_SIZE: u16 = 16;
/// Required animation poses per OwO Buddy character.
pub const OWO_BUDDY_POSE_COUNT: usize = 4;
/// Required frames per pose for an OwO Buddy character.
pub const OWO_BUDDY_FRAMES_PER_POSE: usize = 8;
/// Required total frame count (`4 * 8 = 32`) for an OwO Buddy document.
pub const OWO_BUDDY_TOTAL_FRAMES: usize = OWO_BUDDY_POSE_COUNT * OWO_BUDDY_FRAMES_PER_POSE;
/// Strict maximum opaque colors per frame in `owo-buddies.json`.
pub const OWO_BUDDY_MAX_COLORS_PER_FRAME: usize = 2;

/// Keyframe placement for an Aseprite-compatible sprite-sheet slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteSliceKey {
    pub frame: usize,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub pivot: Option<(i32, i32)>,
}

/// Named region slice emitted under `meta.slices` in Aseprite-compatible JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteSlice {
    pub name: String,
    pub color: String,
    pub keys: Vec<SpriteSliceKey>,
}

/// Options for Aseprite-compatible sprite-sheet JSON emission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsepriteJsonOptions {
    /// Image filename written into `meta.image` (e.g. `"hero.png"`).
    pub image_name: String,
    /// Prefix used for deterministic per-frame names (e.g. `"hero"` -> `"hero 0.opix"`).
    pub sheet_name: String,
    /// Sprite-sheet packing layout matching the accompanying PNG.
    pub layout: SpriteSheetLayout,
    /// Optional slice metadata emitted under `meta.slices`.
    pub slices: Vec<SpriteSlice>,
}

impl Default for AsepriteJsonOptions {
    fn default() -> Self {
        Self {
            image_name: String::from("sheet.png"),
            sheet_name: String::from("sprite"),
            layout: SpriteSheetLayout::HorizontalStrip,
            slices: Vec::new(),
        }
    }
}

/// Emit canonical Aseprite-compatible sprite-sheet JSON (`frames`, `meta.frameTags`, `layers`, `slices`).
pub fn encode_aseprite_json(
    doc: &Document,
    options: &AsepriteJsonOptions,
) -> Result<(String, SpriteSheetGeometry), IoError> {
    let geom = compute_spritesheet_geometry(doc, options.layout)?;

    let frames_json: Vec<JsonValue> = geom
        .frames
        .iter()
        .map(|rect| {
            let filename = format!("{} {}.opix", options.sheet_name, rect.frame_index);
            JsonValue::obj(vec![
                ("filename", JsonValue::str(filename)),
                (
                    "frame",
                    JsonValue::obj(vec![
                        ("x", JsonValue::Uint(u64::from(rect.x))),
                        ("y", JsonValue::Uint(u64::from(rect.y))),
                        ("w", JsonValue::Uint(u64::from(rect.w))),
                        ("h", JsonValue::Uint(u64::from(rect.h))),
                    ]),
                ),
                ("rotated", JsonValue::Bool(false)),
                ("trimmed", JsonValue::Bool(false)),
                (
                    "spriteSourceSize",
                    JsonValue::obj(vec![
                        ("x", JsonValue::Uint(0)),
                        ("y", JsonValue::Uint(0)),
                        ("w", JsonValue::Uint(u64::from(rect.w))),
                        ("h", JsonValue::Uint(u64::from(rect.h))),
                    ]),
                ),
                (
                    "sourceSize",
                    JsonValue::obj(vec![
                        ("w", JsonValue::Uint(u64::from(rect.w))),
                        ("h", JsonValue::Uint(u64::from(rect.h))),
                    ]),
                ),
                ("duration", JsonValue::Uint(u64::from(rect.duration_ms))),
            ])
        })
        .collect();

    let frame_tags_json: Vec<JsonValue> = doc
        .tags()
        .iter()
        .map(|tag| {
            let dir = match tag.direction {
                TagDirection::Forward => "forward",
                TagDirection::Reverse => "reverse",
                TagDirection::PingPong => "pingpong",
            };
            JsonValue::obj(vec![
                ("name", JsonValue::str(tag.name.as_str())),
                ("from", JsonValue::Uint(tag.from_frame as u64)),
                ("to", JsonValue::Uint(tag.to_frame as u64)),
                ("direction", JsonValue::str(dir)),
            ])
        })
        .collect();

    let mut layers_json = Vec::new();
    collect_layers_json(doc, doc.root_layers(), &mut layers_json);

    let slices_json: Vec<JsonValue> = options
        .slices
        .iter()
        .map(|slice| {
            let keys_json: Vec<JsonValue> = slice
                .keys
                .iter()
                .map(|k| {
                    let mut fields = vec![
                        ("frame", JsonValue::Uint(k.frame as u64)),
                        (
                            "bounds",
                            JsonValue::obj(vec![
                                ("x", JsonValue::Int(i64::from(k.x))),
                                ("y", JsonValue::Int(i64::from(k.y))),
                                ("w", JsonValue::Uint(u64::from(k.w))),
                                ("h", JsonValue::Uint(u64::from(k.h))),
                            ]),
                        ),
                    ];
                    if let Some((px, py)) = k.pivot {
                        fields.push((
                            "pivot",
                            JsonValue::obj(vec![
                                ("x", JsonValue::Int(i64::from(px))),
                                ("y", JsonValue::Int(i64::from(py))),
                            ]),
                        ));
                    }
                    JsonValue::obj(fields)
                })
                .collect();
            JsonValue::obj(vec![
                ("name", JsonValue::str(slice.name.as_str())),
                ("color", JsonValue::str(slice.color.as_str())),
                ("keys", JsonValue::Array(keys_json)),
            ])
        })
        .collect();

    let format_str = match doc.color_mode() {
        ColorMode::Indexed4 => "I4",
        ColorMode::Indexed8 => "I8",
        ColorMode::Rgba32 => "RGBA8888",
    };

    let root = JsonValue::obj(vec![
        ("frames", JsonValue::Array(frames_json)),
        (
            "meta",
            JsonValue::obj(vec![
                (
                    "app",
                    JsonValue::str("https://github.com/OwO-Workshop/owo-pixel"),
                ),
                ("version", JsonValue::str(env!("CARGO_PKG_VERSION"))),
                ("image", JsonValue::str(options.image_name.as_str())),
                ("format", JsonValue::str(format_str)),
                (
                    "size",
                    JsonValue::obj(vec![
                        ("w", JsonValue::Uint(u64::from(geom.sheet_width))),
                        ("h", JsonValue::Uint(u64::from(geom.sheet_height))),
                    ]),
                ),
                ("scale", JsonValue::str("1")),
                ("frameTags", JsonValue::Array(frame_tags_json)),
                ("layers", JsonValue::Array(layers_json)),
                ("slices", JsonValue::Array(slices_json)),
            ]),
        ),
    ]);

    Ok((root.to_pretty_string(), geom))
}

/// Atomically export both an Aseprite-compatible sprite-sheet PNG and its JSON metadata.
pub fn export_aseprite_spritesheet_atomic(
    png_path: &Path,
    json_path: &Path,
    doc: &Document,
    options: &AsepriteJsonOptions,
    confined_root: Option<&Path>,
) -> Result<SpriteSheetGeometry, IoError> {
    let (png_bytes, geom) = encode_spritesheet_png(doc, options.layout)?;
    let (json_text, _) = encode_aseprite_json(doc, options)?;
    write_atomic_batch(
        &[(png_path, &png_bytes), (json_path, json_text.as_bytes())],
        confined_root,
    )?;
    Ok(geom)
}

/// Options for `owo-buddies.json` (`16x16` 2-color OwO Spec buddy) export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwoBuddyOptions {
    pub slug: String,
    pub label: String,
    pub color_token: String,
    pub strip_path: String,
    /// Integer nearest-neighbor upscale factor (`4` produces canonical `@4x` `64x64` Retina cells).
    pub upscale_factor: u32,
}

impl Default for OwoBuddyOptions {
    fn default() -> Self {
        Self {
            slug: String::from("custom_buddy"),
            label: String::from("Custom Buddy"),
            color_token: String::from("brand.starlight"),
            strip_path: String::from("strips/custom_buddy.png"),
            upscale_factor: 4,
        }
    }
}

/// Result of validating a document against `OwO Spec` `16x16` 2-color OwO Buddy invariants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwoBuddyValidation {
    pub signature_hex: String,
    pub accent_hex: String,
    pub frame_count: usize,
}

/// Validate strict `OwO Spec` `16x16` 2-color OwO Buddy invariants:
/// - Canvas is `16x16`
/// - Document has exactly `32` frames (`4` poses x `8` frames)
/// - Every frame contains only fully transparent (`a == 0`) or fully opaque (`a == 255`) pixels
/// - Every frame contains at most `2` distinct opaque RGB colors
pub fn validate_owo_buddy(doc: &Document) -> Result<OwoBuddyValidation, IoError> {
    if doc.size().width() != OWO_BUDDY_LOGICAL_SIZE || doc.size().height() != OWO_BUDDY_LOGICAL_SIZE
    {
        return Err(IoError::ExportValidation {
            reason: "owo_buddy_requires_16x16_canvas",
        });
    }
    if doc.frames().len() != OWO_BUDDY_TOTAL_FRAMES {
        return Err(IoError::ExportValidation {
            reason: "owo_buddy_requires_32_frames",
        });
    }

    let mut global_colors: BTreeSet<[u8; 3]> = BTreeSet::new();
    for frame_idx in 0..OWO_BUDDY_TOTAL_FRAMES {
        let buf = doc.composite_frame(frame_idx)?;
        let mut frame_colors: BTreeSet<[u8; 3]> = BTreeSet::new();
        for &px in buf.as_bytes().as_chunks::<4>().0 {
            let alpha = px[3];
            if alpha == 0 {
                continue;
            }
            if alpha != 255 {
                return Err(IoError::ExportValidation {
                    reason: "owo_buddy_forbids_semi_transparent_pixels",
                });
            }
            let rgb = [px[0], px[1], px[2]];
            frame_colors.insert(rgb);
            if frame_colors.len() > OWO_BUDDY_MAX_COLORS_PER_FRAME {
                return Err(IoError::ExportValidation {
                    reason: "owo_buddy_exceeds_2_colors_per_frame",
                });
            }
            global_colors.insert(rgb);
        }
    }

    let white = [255u8, 255, 255];
    let signature_rgb = global_colors
        .iter()
        .copied()
        .find(|&rgb| rgb != white)
        .unwrap_or(white);
    let accent_rgb = if global_colors.contains(&white) {
        white
    } else {
        global_colors
            .iter()
            .copied()
            .find(|&rgb| rgb != signature_rgb)
            .unwrap_or(white)
    };

    Ok(OwoBuddyValidation {
        signature_hex: format_rgb_hex(signature_rgb[0], signature_rgb[1], signature_rgb[2]),
        accent_hex: format_rgb_hex(accent_rgb[0], accent_rgb[1], accent_rgb[2]),
        frame_count: OWO_BUDDY_TOTAL_FRAMES,
    })
}

/// Emit canonical `owo-buddies.json` metadata after enforcing `16x16` 2-color OwO Buddy invariants.
pub fn encode_owo_buddy_json(
    doc: &Document,
    options: &OwoBuddyOptions,
) -> Result<(String, OwoBuddyValidation), IoError> {
    if options.upscale_factor == 0 || options.upscale_factor > 16 {
        return Err(IoError::ExportValidation {
            reason: "owo_buddy_invalid_upscale_factor",
        });
    }
    if options.slug.trim().is_empty() {
        return Err(IoError::ExportValidation {
            reason: "owo_buddy_empty_slug",
        });
    }

    let validation = validate_owo_buddy(doc)?;
    let logical = u32::from(OWO_BUDDY_LOGICAL_SIZE);
    let frame_size = logical * options.upscale_factor;
    let strip_width = frame_size * (OWO_BUDDY_FRAMES_PER_POSE as u32);
    let strip_height = frame_size * (OWO_BUDDY_POSE_COUNT as u32);

    let default_pose_slugs = ["typing", "waving", "snoozing", "alarmed"];
    let mut poses_json = Vec::with_capacity(OWO_BUDDY_POSE_COUNT);
    for (row, &default_slug) in default_pose_slugs.iter().enumerate() {
        let start_frame = row * OWO_BUDDY_FRAMES_PER_POSE;
        let end_frame = start_frame + OWO_BUDDY_FRAMES_PER_POSE - 1;
        let pose_slug = doc
            .tags()
            .iter()
            .find(|t| t.from_frame == start_frame && t.to_frame == end_frame)
            .map_or(default_slug, |t| t.name.as_str());
        let duration_ms = doc
            .frames()
            .get(start_frame)
            .map_or(125u32, |f| f.duration_ms);
        poses_json.push(JsonValue::obj(vec![
            ("slug", JsonValue::str(pose_slug)),
            ("row", JsonValue::Uint(row as u64)),
            (
                "frameCount",
                JsonValue::Uint(OWO_BUDDY_FRAMES_PER_POSE as u64),
            ),
            ("frameDurationMs", JsonValue::Uint(u64::from(duration_ms))),
        ]));
    }

    let root = JsonValue::obj(vec![
        ("schemaVersion", JsonValue::str("2.1.0")),
        ("brand", JsonValue::str("The OwO Line")),
        ("style", JsonValue::str("two-color-pincer-line")),
        ("generator", JsonValue::str("owo-pixel")),
        ("logical_grid_size", JsonValue::Uint(u64::from(logical))),
        (
            "upscale_factor",
            JsonValue::Uint(u64::from(options.upscale_factor)),
        ),
        (
            "max_colors_per_frame",
            JsonValue::Uint(OWO_BUDDY_MAX_COLORS_PER_FRAME as u64),
        ),
        (
            "grid",
            JsonValue::obj(vec![
                ("logicalSize", JsonValue::Uint(u64::from(logical))),
                (
                    "upscaleFactor",
                    JsonValue::Uint(u64::from(options.upscale_factor)),
                ),
                ("frameSize", JsonValue::Uint(u64::from(frame_size))),
                (
                    "framesPerPose",
                    JsonValue::Uint(OWO_BUDDY_FRAMES_PER_POSE as u64),
                ),
                ("poseCount", JsonValue::Uint(OWO_BUDDY_POSE_COUNT as u64)),
                ("stripWidth", JsonValue::Uint(u64::from(strip_width))),
                ("stripHeight", JsonValue::Uint(u64::from(strip_height))),
                ("scaling", JsonValue::str("nearest-neighbor")),
                ("background", JsonValue::str("transparent-rgba")),
                (
                    "maxColorsPerFrame",
                    JsonValue::Uint(OWO_BUDDY_MAX_COLORS_PER_FRAME as u64),
                ),
            ]),
        ),
        (
            "sheet",
            JsonValue::obj(vec![
                ("path", JsonValue::str(options.strip_path.as_str())),
                ("width", JsonValue::Uint(u64::from(strip_width))),
                ("height", JsonValue::Uint(u64::from(strip_height))),
                ("columns", JsonValue::Uint(OWO_BUDDY_FRAMES_PER_POSE as u64)),
                ("rows", JsonValue::Uint(OWO_BUDDY_POSE_COUNT as u64)),
                (
                    "rowsPerCharacter",
                    JsonValue::Uint(OWO_BUDDY_POSE_COUNT as u64),
                ),
            ]),
        ),
        ("poses", JsonValue::Array(poses_json)),
        (
            "characters",
            JsonValue::Array(vec![JsonValue::obj(vec![
                ("index", JsonValue::Uint(0)),
                ("slug", JsonValue::str(options.slug.as_str())),
                ("label", JsonValue::str(options.label.as_str())),
                ("colorToken", JsonValue::str(options.color_token.as_str())),
                (
                    "colorHex",
                    JsonValue::str(validation.signature_hex.as_str()),
                ),
                ("accentHex", JsonValue::str(validation.accent_hex.as_str())),
                ("stripPath", JsonValue::str(options.strip_path.as_str())),
                ("sheetRowOffset", JsonValue::Uint(0)),
                ("sheetYOffsetPx", JsonValue::Uint(0)),
            ])]),
        ),
    ]);

    Ok((root.to_pretty_string(), validation))
}

/// Atomically export an `OwO Spec` `16x16` 2-color OwO Buddy strip PNG (`8x4` grid, nearest-neighbor
/// upscaled by `options.upscale_factor`) and its `owo-buddies.json` manifest.
pub fn export_owo_buddy_atomic(
    png_path: &Path,
    json_path: &Path,
    doc: &Document,
    options: &OwoBuddyOptions,
    confined_root: Option<&Path>,
) -> Result<OwoBuddyValidation, IoError> {
    let (json_text, validation) = encode_owo_buddy_json(doc, options)?;

    let scale = options.upscale_factor as usize;
    let cell = (OWO_BUDDY_LOGICAL_SIZE as usize) * scale;
    let strip_w = cell * OWO_BUDDY_FRAMES_PER_POSE;
    let strip_h = cell * OWO_BUDDY_POSE_COUNT;
    let mut sheet_rgba = vec![0u8; strip_w * strip_h * 4];

    for frame_idx in 0..OWO_BUDDY_TOTAL_FRAMES {
        let buf = doc.composite_frame(frame_idx)?;
        let raw = buf.as_bytes();
        let col = frame_idx % OWO_BUDDY_FRAMES_PER_POSE;
        let row = frame_idx / OWO_BUDDY_FRAMES_PER_POSE;
        let ox = col * cell;
        let oy = row * cell;
        let logical = OWO_BUDDY_LOGICAL_SIZE as usize;

        for ly in 0..logical {
            for lx in 0..logical {
                let src = (ly * logical + lx) * 4;
                let px = &raw[src..src + 4];
                for sy in 0..scale {
                    let dy = oy + ly * scale + sy;
                    for sx in 0..scale {
                        let dx = ox + lx * scale + sx;
                        let dst = (dy * strip_w + dx) * 4;
                        sheet_rgba[dst..dst + 4].copy_from_slice(px);
                    }
                }
            }
        }
    }

    let png_bytes = encode_png_rgba(strip_w as u32, strip_h as u32, &sheet_rgba)?;
    write_atomic_batch(
        &[(png_path, &png_bytes), (json_path, json_text.as_bytes())],
        confined_root,
    )?;
    Ok(validation)
}

fn collect_layers_json(doc: &Document, layer_ids: &[LayerId], out: &mut Vec<JsonValue>) {
    for &id in layer_ids {
        if let Some(layer) = doc.layer(id) {
            if layer.kind() == LayerKind::Image {
                let blend = match layer.blend_mode() {
                    BlendMode::Normal => "normal",
                    BlendMode::Multiply => "multiply",
                    BlendMode::Screen => "screen",
                    BlendMode::Overlay => "overlay",
                    BlendMode::Add => "addition",
                    BlendMode::Subtract => "subtract",
                };
                out.push(JsonValue::obj(vec![
                    ("name", JsonValue::str(layer.name())),
                    ("opacity", JsonValue::Uint(u64::from(layer.opacity()))),
                    ("blendMode", JsonValue::str(blend)),
                ]));
            }
            if !layer.children().is_empty() {
                collect_layers_json(doc, layer.children(), out);
            }
        }
    }
}
