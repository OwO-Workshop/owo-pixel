//! JSON parameter parsing, validation, and formatting helpers for `PixelEngine`.

use owo_pixel_core::{
    ActorId, BayerMatrix as CoreBayerMatrix, BlendMode, BrushFill, ColorMode, Indexed4Buffer,
    Indexed8Buffer, LayerId, MirrorMode, Palette, PixelBuffer, PixelValue, Rgba8, Rgba32Buffer,
    SelectionOp, ShapeFillMode,
};
use serde_json::{Map, Value};

use crate::error::DaemonError;

use super::{MAX_BATCH_EDITS, MAX_LABEL_OR_REASON_BYTES};

pub(super) fn validate_doc_id(id: &str) -> Result<(), DaemonError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(DaemonError::InvalidParams(format!(
            "invalid doc_id '{id}' (must be 1..=64 ASCII [a-zA-Z0-9_-])"
        )));
    }
    Ok(())
}

/// Fail-closed actor parser: rejects non-string values and defaults omitted `actor` to agent.
pub(super) fn parse_actor(args: &Map<String, Value>) -> Result<ActorId, DaemonError> {
    match args.get("actor") {
        None => Ok(ActorId::agent("default")?),
        Some(Value::String(raw)) => {
            if raw == "human" {
                Ok(ActorId::Human)
            } else {
                let session = raw.strip_prefix("agent:").unwrap_or(raw);
                Ok(ActorId::agent(session)?)
            }
        }
        Some(_) => Err(DaemonError::InvalidParams(
            "actor must be a string ('human' or 'agent:<id>')".into(),
        )),
    }
}

pub(super) fn optional_bounded_str(
    args: &Map<String, Value>,
    key: &str,
    default: &str,
) -> Result<String, DaemonError> {
    let val = match args.get(key) {
        None => return Ok(default.to_owned()),
        Some(Value::String(s)) => s,
        Some(_) => {
            return Err(DaemonError::InvalidParams(format!(
                "{key} must be a string"
            )));
        }
    };
    if val.len() > MAX_LABEL_OR_REASON_BYTES || val.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(DaemonError::InvalidParams(format!(
            "{key} must be <= {MAX_LABEL_OR_REASON_BYTES} bytes with no ASCII control characters"
        )));
    }
    Ok(val.clone())
}

pub(super) fn format_actor(actor: &ActorId) -> String {
    match actor {
        ActorId::Human => "human".to_owned(),
        ActorId::Agent(id) => format!("agent:{id}"),
    }
}

pub(super) fn parse_color_mode(raw: &str) -> Result<ColorMode, DaemonError> {
    match raw {
        "rgba32" => Ok(ColorMode::Rgba32),
        "indexed4" => Ok(ColorMode::Indexed4),
        "indexed8" => Ok(ColorMode::Indexed8),
        other => Err(DaemonError::InvalidParams(format!(
            "unsupported color_mode '{other}'"
        ))),
    }
}

pub(super) fn format_color_mode(mode: ColorMode) -> &'static str {
    match mode {
        ColorMode::Rgba32 => "rgba32",
        ColorMode::Indexed4 => "indexed4",
        ColorMode::Indexed8 => "indexed8",
    }
}

pub(super) fn parse_blend_mode(raw: &str) -> Result<BlendMode, DaemonError> {
    match raw {
        "normal" => Ok(BlendMode::Normal),
        "multiply" => Ok(BlendMode::Multiply),
        "screen" => Ok(BlendMode::Screen),
        "overlay" => Ok(BlendMode::Overlay),
        "add" => Ok(BlendMode::Add),
        "subtract" => Ok(BlendMode::Subtract),
        other => Err(DaemonError::InvalidParams(format!(
            "unsupported blend_mode '{other}' (expected normal|multiply|screen|overlay|add|subtract)"
        ))),
    }
}

pub(super) fn format_blend_mode(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Normal => "normal",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Overlay => "overlay",
        BlendMode::Add => "add",
        BlendMode::Subtract => "subtract",
    }
}

pub(super) fn parse_pixel_value(
    obj: &Map<String, Value>,
    mode: ColorMode,
) -> Result<PixelValue, DaemonError> {
    match mode {
        ColorMode::Indexed4 | ColorMode::Indexed8 => Ok(PixelValue::Index(req_u8(obj, "index")?)),
        ColorMode::Rgba32 => Ok(PixelValue::Rgba(parse_rgba_field(obj, "rgba")?)),
    }
}

pub(super) fn parse_rgba_field(obj: &Map<String, Value>, key: &str) -> Result<Rgba8, DaemonError> {
    let val = obj
        .get(key)
        .ok_or_else(|| DaemonError::InvalidParams(format!("{key} must be [r, g, b, a]")))?;
    parse_rgba_value(val)
}

pub(super) fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, DaemonError> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing string field '{key}'")))
}

pub(super) fn req_u8(obj: &Map<String, Value>, key: &str) -> Result<u8, DaemonError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing u8 field '{key}'")))
}

pub(super) fn req_u16(obj: &Map<String, Value>, key: &str) -> Result<u16, DaemonError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing u16 field '{key}'")))
}

pub(super) fn req_u32(obj: &Map<String, Value>, key: &str) -> Result<u32, DaemonError> {
    obj.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing u32 field '{key}'")))
}

pub(super) fn req_u32_default(
    obj: &Map<String, Value>,
    key: &str,
    default: u32,
) -> Result<u32, DaemonError> {
    match obj.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| DaemonError::InvalidParams(format!("invalid u32 field '{key}'"))),
    }
}

pub(super) fn req_i32(obj: &Map<String, Value>, key: &str) -> Result<i32, DaemonError> {
    obj.get(key)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing i32 field '{key}'")))
}

pub(super) fn req_bool(obj: &Map<String, Value>, key: &str) -> Result<bool, DaemonError> {
    obj.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| DaemonError::InvalidParams(format!("missing bool field '{key}'")))
}

/// Validate an absolute target path for Pillar 5 privileged writes (`baseline_overwrite`,
/// `export_outside_workspace`, `config_write`), rejecting `..`, NUL/control chars, relative
/// paths, missing parent directories, and symlinks.
pub(super) fn parse_mirror_mode(args: &Map<String, Value>) -> Result<MirrorMode, DaemonError> {
    match args.get("mirror_mode") {
        None => Ok(MirrorMode::None),
        Some(Value::String(s)) => match s.as_str() {
            "none" => Ok(MirrorMode::None),
            "x" => Ok(MirrorMode::Horizontal { axis_x: None }),
            "y" => Ok(MirrorMode::Vertical { axis_y: None }),
            "quad" => Ok(MirrorMode::Quad {
                axis_x: None,
                axis_y: None,
            }),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid mirror_mode '{other}' (expected 'none', 'x', 'y', or 'quad')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams(
            "mirror_mode must be a string ('none', 'x', 'y', or 'quad')".into(),
        )),
    }
}

pub(super) fn parse_optional_secondary_value(
    args: &Map<String, Value>,
    color_mode: ColorMode,
) -> Result<Option<PixelValue>, DaemonError> {
    match color_mode {
        ColorMode::Rgba32 => match args.get("secondary_rgba") {
            None => Ok(None),
            Some(_) => Ok(Some(PixelValue::Rgba(parse_rgba_field(
                args,
                "secondary_rgba",
            )?))),
        },
        ColorMode::Indexed4 | ColorMode::Indexed8 => match args.get("secondary_index") {
            None => Ok(None),
            Some(v) => {
                let idx = v
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "secondary_index must be an integer 0..=255".into(),
                        )
                    })?;
                Ok(Some(PixelValue::Index(idx)))
            }
        },
    }
}

pub(super) fn parse_selection_combine_mode(
    args: &Map<String, Value>,
) -> Result<SelectionOp, DaemonError> {
    match args.get("mode") {
        None => Ok(SelectionOp::Replace),
        Some(Value::String(s)) => match s.as_str() {
            "replace" => Ok(SelectionOp::Replace),
            "add" => Ok(SelectionOp::Add),
            "subtract" => Ok(SelectionOp::Subtract),
            "intersect" => Ok(SelectionOp::Intersect),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid selection mode '{other}' (expected 'replace', 'add', 'subtract', or 'intersect')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams("mode must be a string".into())),
    }
}

pub(super) fn parse_vertex(val: &Value) -> Result<(i32, i32), DaemonError> {
    if let Some(arr) = val.as_array()
        && arr.len() == 2
        && let (Some(x), Some(y)) = (
            arr[0].as_i64().and_then(|v| i32::try_from(v).ok()),
            arr[1].as_i64().and_then(|v| i32::try_from(v).ok()),
        )
    {
        return Ok((x, y));
    }
    if let Some(obj) = val.as_object() {
        return Ok((req_i32(obj, "x")?, req_i32(obj, "y")?));
    }
    Err(DaemonError::InvalidParams(
        "each lasso vertex must be [x, y] or {x, y} with integer coordinates".into(),
    ))
}

pub(super) fn opt_bool_default(
    obj: &Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, DaemonError> {
    match obj.get(key) {
        None => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(DaemonError::InvalidParams(format!(
            "{key} must be a boolean"
        ))),
    }
}

pub(super) fn opt_i32_default(
    obj: &Map<String, Value>,
    key: &str,
    default: i32,
) -> Result<i32, DaemonError> {
    match obj.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| DaemonError::InvalidParams(format!("{key} must be an i32"))),
    }
}

pub(super) fn opt_str_default<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
    default: &'a str,
) -> Result<&'a str, DaemonError> {
    match obj.get(key) {
        None => Ok(default),
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) => Err(DaemonError::InvalidParams(format!(
            "{key} must be a string"
        ))),
    }
}

pub(super) fn parse_optional_parent_id(
    args: &Map<String, Value>,
) -> Result<Option<LayerId>, DaemonError> {
    match args.get("parent_id") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let raw = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n >= 1)
                .ok_or_else(|| {
                    DaemonError::InvalidParams("parent_id must be a positive integer".into())
                })?;
            Ok(Some(LayerId(raw)))
        }
    }
}

pub(super) fn parse_points_array(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Vec<(i32, i32)>, DaemonError> {
    let raw = args
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| DaemonError::InvalidParams(format!("{key} must be an array of points")))?;
    if raw.is_empty() {
        return Err(DaemonError::InvalidParams(format!(
            "{key} must contain at least one point"
        )));
    }
    if raw.len() > MAX_BATCH_EDITS {
        return Err(DaemonError::LimitExceeded {
            kind: "draw_tool_points",
            limit: MAX_BATCH_EDITS,
            requested: raw.len(),
        });
    }
    let mut pts = Vec::with_capacity(raw.len());
    for item in raw {
        pts.push(parse_vertex(item)?);
    }
    Ok(pts)
}

pub(super) fn parse_brush_fill(
    args: &Map<String, Value>,
    mode: ColorMode,
) -> Result<BrushFill, DaemonError> {
    let primary = parse_pixel_value(args, mode)?;
    let dither = parse_optional_core_bayer(args, "dither_mode")?;
    match dither {
        None => Ok(BrushFill::Solid(primary)),
        Some(matrix) => {
            let density = match args.get("dither_density") {
                None => 128u8,
                Some(v) => v
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "dither_density must be an integer 0..=255".into(),
                        )
                    })?,
            };
            let secondary = parse_optional_secondary_value(args, mode)?.unwrap_or(match mode {
                ColorMode::Rgba32 => PixelValue::Rgba(Rgba8::TRANSPARENT),
                ColorMode::Indexed4 | ColorMode::Indexed8 => PixelValue::Index(0),
            });
            Ok(BrushFill::BayerDither {
                matrix,
                primary,
                secondary,
                density,
            })
        }
    }
}

pub(super) fn parse_shape_fill_mode(
    args: &Map<String, Value>,
) -> Result<ShapeFillMode, DaemonError> {
    match args.get("shape_mode") {
        None => Ok(ShapeFillMode::Outline),
        Some(Value::String(s)) => match s.as_str() {
            "outline" => Ok(ShapeFillMode::Outline),
            "filled" => Ok(ShapeFillMode::Filled),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid shape_mode '{other}' (expected 'outline' or 'filled')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams(
            "shape_mode must be 'outline' or 'filled'".into(),
        )),
    }
}

pub(super) fn parse_optional_core_bayer(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<CoreBayerMatrix>, DaemonError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => match s.as_str() {
            "none" => Ok(None),
            "bayer2x2" => Ok(Some(CoreBayerMatrix::Bayer2x2)),
            "bayer4x4" => Ok(Some(CoreBayerMatrix::Bayer4x4)),
            "bayer8x8" => Ok(Some(CoreBayerMatrix::Bayer8x8)),
            other => Err(DaemonError::InvalidParams(format!(
                "invalid {key} '{other}' (expected 'none', 'bayer2x2', 'bayer4x4', or 'bayer8x8')"
            ))),
        },
        Some(_) => Err(DaemonError::InvalidParams(format!(
            "{key} must be a string"
        ))),
    }
}

pub(super) fn parse_rgba_value(val: &Value) -> Result<Rgba8, DaemonError> {
    let arr = val
        .as_array()
        .ok_or_else(|| DaemonError::InvalidParams("RGBA entry must be [r,g,b,a]".into()))?;
    if arr.len() != 4 {
        return Err(DaemonError::InvalidParams(
            "RGBA entry must have exactly 4 components".into(),
        ));
    }
    let mut c = [0u8; 4];
    for (idx, item) in arr.iter().enumerate() {
        c[idx] = item
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| {
                DaemonError::InvalidParams("RGBA components must be integers in 0..=255".into())
            })?;
    }
    Ok(Rgba8::new(c[0], c[1], c[2], c[3]))
}

pub(super) fn parse_palette_field(
    args: &Map<String, Value>,
    key: &str,
    mode: ColorMode,
) -> Result<Palette, DaemonError> {
    let arr = args.get(key).and_then(Value::as_array).ok_or_else(|| {
        DaemonError::InvalidParams(format!("{key} must be an array of [r,g,b,a]"))
    })?;
    if arr.is_empty() || arr.len() > 256 {
        return Err(DaemonError::InvalidParams(format!(
            "{key} must contain 1..=256 RGBA entries"
        )));
    }
    let mut entries = Vec::with_capacity(arr.len());
    for item in arr {
        entries.push(parse_rgba_value(item)?);
    }
    let transparent_index = entries.iter().position(|c| c.a == 0).map(|i| i as u8);
    Ok(Palette::new(mode, entries, transparent_index)?)
}

pub(super) fn build_cel_buffer_from_json(
    w: u16,
    h: u16,
    mode: ColorMode,
    raw_pixels: &[Value],
) -> Result<PixelBuffer, DaemonError> {
    match mode {
        ColorMode::Rgba32 => {
            let mut buf = Rgba32Buffer::new_filled(w, h, Rgba8::TRANSPARENT)?;
            for (idx, item) in raw_pixels.iter().enumerate() {
                let x = (idx % usize::from(w)) as u16;
                let y = (idx / usize::from(w)) as u16;
                buf.set(x, y, parse_rgba_value(item)?)?;
            }
            Ok(PixelBuffer::Rgba32(buf))
        }
        ColorMode::Indexed8 => {
            let mut buf = Indexed8Buffer::new_filled(w, h, 0)?;
            for (idx, item) in raw_pixels.iter().enumerate() {
                let x = (idx % usize::from(w)) as u16;
                let y = (idx / usize::from(w)) as u16;
                let p = item
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "indexed8 cel pixel must be integer 0..=255".into(),
                        )
                    })?;
                buf.set(x, y, p)?;
            }
            Ok(PixelBuffer::Indexed8(buf))
        }
        ColorMode::Indexed4 => {
            let mut buf = Indexed4Buffer::new_filled(w, h, 0)?;
            for (idx, item) in raw_pixels.iter().enumerate() {
                let x = (idx % usize::from(w)) as u16;
                let y = (idx / usize::from(w)) as u16;
                let p = item
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .filter(|&n| n < 16)
                    .ok_or_else(|| {
                        DaemonError::InvalidParams(
                            "indexed4 cel pixel must be integer 0..=15".into(),
                        )
                    })?;
                buf.set(x, y, p)?;
            }
            Ok(PixelBuffer::Indexed4(buf))
        }
    }
}
