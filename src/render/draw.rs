//! Free drawing/bidi helpers shared by the cell renderer: bidi visual
//! ordering, selection tests, shaped-run collection, and the bitmap /
//! rect / underline / cursor primitives.

use super::*;

pub(super) fn cell_is_selected(
    selection: Option<Selection>,
    rect_selection: Option<RectSelection>,
    row: usize,
    col: usize,
    cell: &Cell,
) -> bool {
    if let Some(((min_col, min_row), (max_col, max_row))) = rect_selection {
        let in_row = row >= min_row && row <= max_row;
        let in_col = (col >= min_col && col <= max_col)
            || (cell.display_width() > 1
                && col.saturating_add(1) >= min_col
                && col.saturating_add(1) <= max_col);
        return in_row && in_col;
    }
    selection
        .map(|range| {
            range.contains(row, col)
                || (cell.display_width() > 1 && range.contains(row, col.saturating_add(1)))
        })
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_shaped_run(
    line: &[Cell],
    limit: usize,
    row: usize,
    start_col: usize,
    style: Style,
    selected: bool,
    selection: Option<Selection>,
    rect_selection: Option<RectSelection>,
) -> Option<(usize, ShapedRunText)> {
    if start_col >= limit {
        return None;
    }
    let mut text = ShapedRunText::new();
    let mut col = start_col;
    let mut cell_count = 0_usize;

    while col < limit {
        let cell = line.get(col)?;
        if cell.wide_dummy
            || cell.style != style
            || cell_is_selected(selection, rect_selection, row, col, cell) != selected
            || classify_special_glyph(cell.ch).is_some()
            || is_grapheme_format_control(cell.ch)
            || cell
                .grapheme_tail()
                .iter()
                .any(|ch| is_grapheme_format_control(*ch))
        {
            break;
        }
        let additional_bytes = cell.ch.len_utf8().saturating_add(
            cell.grapheme_tail()
                .iter()
                .map(|ch| ch.len_utf8())
                .sum::<usize>(),
        );
        if text.len().saturating_add(additional_bytes) > MAX_SHAPED_RUN_BYTES {
            break;
        }
        if !text.push_char(cell.ch) || !cell.grapheme_tail().iter().all(|ch| text.push_char(*ch)) {
            break;
        }
        cell_count = cell_count.saturating_add(1);
        col = col.saturating_add(cell.display_width().clamp(1, 2));
    }
    (cell_count >= 2 && text.as_str().chars().count() >= 2).then_some((col, text))
}

pub(super) fn is_grapheme_format_control(ch: char) -> bool {
    is_bidi_control(ch)
        || matches!(ch as u32,
            0x200c..=0x200d |
            0xfe00..=0xfe0f |
            0xe0020..=0xe007f |
            0xe0100..=0xe01ef)
}

pub(super) fn line_thickness(cell_height: usize) -> usize {
    (cell_height / 16).max(1)
}

/// Faux-bold smear distance in pixels, proportional to the cell width.
pub(super) fn bold_offset(cell_width: usize) -> isize {
    (cell_width / 9).max(1) as isize
}

pub(super) fn draw_underline(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    color: Rgb,
    style: UnderlineStyle,
) {
    let GlyphBounds {
        x,
        y,
        width: span,
        height: cell_height,
    } = bounds;
    let t = line_thickness(cell_height);
    let base_y = y.saturating_add(cell_height.saturating_sub(t + 1));
    match style {
        UnderlineStyle::None => {}
        UnderlineStyle::Single => draw_rect(pixels, width, height, x, base_y, span, t, color),
        UnderlineStyle::Double => {
            draw_rect(pixels, width, height, x, base_y, span, t, color);
            draw_rect(
                pixels,
                width,
                height,
                x,
                base_y.saturating_sub(2 * t + 1),
                span,
                t,
                color,
            );
        }
        UnderlineStyle::Curly => {
            let lower = base_y;
            let upper = base_y.saturating_sub(t + 1);
            let half = 2 * t;
            for offset in 0..span {
                let py = if offset % (2 * half) < half {
                    lower
                } else {
                    upper
                };
                draw_rect(
                    pixels,
                    width,
                    height,
                    x.saturating_add(offset),
                    py,
                    1,
                    t,
                    color,
                );
            }
        }
        UnderlineStyle::Dotted => {
            for offset in (0..span).step_by(2 * t) {
                draw_rect(
                    pixels,
                    width,
                    height,
                    x.saturating_add(offset),
                    base_y,
                    t,
                    t,
                    color,
                );
            }
        }
        UnderlineStyle::Dashed => {
            for offset in (0..span).step_by(5 * t) {
                draw_rect(
                    pixels,
                    width,
                    height,
                    x.saturating_add(offset),
                    base_y,
                    (3 * t).min(span.saturating_sub(offset)),
                    t,
                    color,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(super) fn draw_rect(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    rect_width: usize,
    rect_height: usize,
    color: Rgb,
) {
    if width == 0 || height == 0 || rect_width == 0 || rect_height == 0 {
        return;
    }
    let right = x.saturating_add(rect_width).min(width);
    let bottom = y.saturating_add(rect_height).min(height);
    if x >= right || y >= bottom {
        return;
    }
    let packed = color.packed();
    for py in y..bottom {
        let Some(row_start) = py.checked_mul(width) else {
            continue;
        };
        let Some(start) = row_start.checked_add(x) else {
            continue;
        };
        let Some(end) = row_start.checked_add(right) else {
            continue;
        };
        if let Some(row) = pixels.get_mut(start..end) {
            row.fill(packed);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_cursor_block(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    rect_width: usize,
    rect_height: usize,
    color: Rgb,
) {
    if width == 0 || height == 0 {
        return;
    }
    let right = x.saturating_add(rect_width).min(width);
    let bottom = y.saturating_add(rect_height).min(height);
    if x >= right || y >= bottom {
        return;
    }
    for py in y..bottom {
        for px in x..right {
            let Some(index) = py.checked_mul(width).and_then(|row| row.checked_add(px)) else {
                continue;
            };
            if let Some(pixel) = pixels.get_mut(index) {
                *pixel = blend(*pixel, color, 112);
            }
        }
    }
}

pub(super) fn calculate_baseline_offset(cell_height: usize, ascent: f32, descent: f32) -> usize {
    if cell_height == 0
        || !ascent.is_finite()
        || !descent.is_finite()
        || ascent <= 0.0
        || descent > 0.0
    {
        return 0;
    }
    let line_height = ascent - descent;
    if !line_height.is_finite() || line_height <= 0.0 {
        return 0;
    }
    let cell_height_f32 = cell_height as f32;
    let leading = (cell_height_f32 - line_height).max(0.0);
    (leading.mul_add(0.5, ascent))
        .round()
        .clamp(0.0, cell_height_f32) as usize
}

/// Like `shaped_glyph_origin`, but only the pen position and shaping offsets
/// are spread over the cell grid; the glyph's own left bearing stays unscaled
/// because the bitmap is drawn at its native width.
pub(super) fn tracked_glyph_origin(
    bounds: GlyphBounds,
    baseline: f32,
    scale: f32,
    x_scale: f32,
    pen_x: f32,
    position: ShapedGlyph,
    glyph: &GlyphBitmap,
) -> Option<(isize, isize)> {
    if !baseline.is_finite()
        || !scale.is_finite()
        || scale <= 0.0
        || !x_scale.is_finite()
        || x_scale <= 0.0
        || !pen_x.is_finite()
    {
        return None;
    }
    let x =
        bounds.x as f32 + pen_x + position.x_offset as f32 * scale * x_scale + glyph.xmin as f32;
    let y = baseline - position.y_offset as f32 * scale - glyph.ymin as f32 - glyph.height as f32;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some((x.round() as isize, y.round() as isize))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn shaped_glyph_origin(
    bounds: GlyphBounds,
    baseline: f32,
    scale: f32,
    x_scale: f32,
    pen_x: f32,
    position: ShapedGlyph,
    glyph: &GlyphBitmap,
) -> Option<(isize, isize)> {
    if !baseline.is_finite()
        || !scale.is_finite()
        || scale <= 0.0
        || !x_scale.is_finite()
        || x_scale <= 0.0
        || !pen_x.is_finite()
    {
        return None;
    }
    let x =
        bounds.x as f32 + pen_x + (position.x_offset as f32 * scale + glyph.xmin as f32) * x_scale;
    let y = baseline - position.y_offset as f32 * scale - glyph.ymin as f32 - glyph.height as f32;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some((x.round() as isize, y.round() as isize))
}

pub(super) fn glyph_origin_x(cell_x: usize, span: usize, glyph: &GlyphBitmap) -> isize {
    let advance = if glyph.advance_width.is_finite() {
        glyph.advance_width.max(0.0).min(span as f32).round() as usize
    } else {
        glyph.width.min(span)
    };
    let centered = span.saturating_sub(advance) / 2;
    isize::try_from(cell_x)
        .unwrap_or(isize::MAX)
        .saturating_add(isize::try_from(centered).unwrap_or(isize::MAX))
        .saturating_add(glyph.xmin as isize)
}

pub(super) fn cjk_cell_x_scale(span: usize, advance_width: f32) -> f32 {
    if span == 0 || !advance_width.is_finite() || advance_width <= 0.0 {
        return 1.0;
    }
    (span as f32 / advance_width).clamp(0.5, 2.0)
}

pub(super) fn glyph_origin_x_scaled(
    cell_x: usize,
    span: usize,
    glyph: &GlyphBitmap,
    x_scale: f32,
) -> isize {
    if !x_scale.is_finite() || x_scale <= 0.0 {
        return glyph_origin_x(cell_x, span, glyph);
    }
    let advance = (glyph.advance_width.max(0.0) * x_scale).clamp(0.0, span as f32);
    let centered = ((span as f32 - advance) / 2.0).round() as isize;
    let bearing = (glyph.xmin as f32 * x_scale).round() as isize;
    isize::try_from(cell_x)
        .unwrap_or(isize::MAX)
        .saturating_add(centered)
        .saturating_add(bearing)
}

pub(super) fn glyph_origin_y(cell_y: usize, baseline_offset: usize, glyph: &GlyphBitmap) -> isize {
    isize::try_from(cell_y)
        .unwrap_or(isize::MAX)
        .saturating_add(isize::try_from(baseline_offset).unwrap_or(isize::MAX))
        .saturating_sub(glyph.ymin as isize)
        .saturating_sub(isize::try_from(glyph.height).unwrap_or(isize::MAX))
}

// Blending uses u32 arithmetic: dst*inverse + src*alpha can reach
// 255*255 + 255*255 = 130,050, which overflows u16. The +127 rounds to the
// nearest value instead of truncating, which otherwise systematically
// darkened every anti-aliased glyph edge by up to one LSB.
//
// Coverage is used as the blend factor unmodified, matching FreeType-based
// terminals: lifting it thickens stems and makes a font look heavier than
// the same face elsewhere.
#[inline(always)]
pub(super) fn blend(destination: u32, source: Rgb, alpha: u8) -> u32 {
    let alpha = u32::from(alpha);
    let inverse = 255_u32 - alpha;
    let mix = |dst: u8, src: u8| -> u8 {
        ((dst as u32 * inverse + src as u32 * alpha + 127) / 255) as u8
    };
    let dr = ((destination >> 16) & 0xff) as u8;
    let dg = ((destination >> 8) & 0xff) as u8;
    let db = (destination & 0xff) as u8;
    Rgb::new(mix(dr, source.r), mix(dg, source.g), mix(db, source.b)).packed()
}

pub(super) fn draw_bitmap(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: isize,
    y: isize,
    glyph: &GlyphBitmap,
    style: GlyphDrawStyle,
) {
    if width == 0 || height == 0 {
        return;
    }
    let base = style.color;
    let clip_left = style.clip_left.min(width);
    let clip_right = style.clip_right.min(width);
    let clip_top = style.clip_top.min(height);
    let clip_bottom = style.clip_bottom.min(height);
    if clip_left >= clip_right || clip_top >= clip_bottom {
        return;
    }

    for gy in 0..glyph.height {
        let py = y.saturating_add(isize::try_from(gy).unwrap_or(isize::MAX));
        if py < 0 {
            continue;
        }
        let Ok(py) = usize::try_from(py) else {
            continue;
        };
        if py >= clip_bottom {
            break;
        }
        if py < clip_top {
            continue;
        }

        // Synthetic slant in quarter pixels, split between two columns so
        // the sheared edge stays smooth instead of stepping every 4 rows.
        let slant4 = if style.italic {
            glyph.height.saturating_sub(1).saturating_sub(gy)
        } else {
            0
        };
        let (slant, fraction) = (slant4 / 4, (slant4 % 4) as u32);
        let row_start = gy.saturating_mul(glyph.width);
        let at = |gx: usize| {
            u32::from(
                glyph
                    .bitmap
                    .get(row_start.saturating_add(gx))
                    .copied()
                    .unwrap_or(0),
            )
        };

        for gx in 0..glyph.width.saturating_add(usize::from(fraction > 0)) {
            let px = x
                .saturating_add(isize::try_from(slant).unwrap_or(isize::MAX))
                .saturating_add(isize::try_from(gx).unwrap_or(isize::MAX));
            if px < 0 {
                continue;
            }
            let Ok(px) = usize::try_from(px) else {
                continue;
            };
            if px >= clip_right {
                break;
            }
            if px < clip_left {
                continue;
            }

            let here = if gx < glyph.width { at(gx) } else { 0 };
            let coverage = if fraction == 0 {
                here
            } else {
                let left = if gx > 0 { at(gx - 1) } else { 0 };
                (here * (4 - fraction) + left * fraction + 2) / 4
            };
            let coverage = coverage.min(255) as u8;
            if coverage == 0 {
                continue;
            }

            let Some(index) = py.checked_mul(width).and_then(|row| row.checked_add(px)) else {
                continue;
            };
            if let Some(pixel) = pixels.get_mut(index) {
                *pixel = blend(*pixel, base, coverage);
            }
        }
    }
}

pub(super) fn draw_bitmap_scaled_x(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    x: isize,
    y: isize,
    glyph: &GlyphBitmap,
    scaled_style: ScaledGlyphDrawStyle,
) {
    let ScaledGlyphDrawStyle {
        draw: style,
        x_scale,
    } = scaled_style;
    if !x_scale.is_finite() || x_scale <= 0.0 {
        return;
    }
    let x_scale = x_scale.clamp(0.5, 2.0);
    if (x_scale - 1.0).abs() <= f32::EPSILON {
        draw_bitmap(pixels, width, height, x, y, glyph, style);
        return;
    }
    if width == 0 || height == 0 || glyph.width == 0 || glyph.height == 0 {
        return;
    }
    let scaled_width_f = glyph.width as f32 * x_scale;
    if !scaled_width_f.is_finite() || scaled_width_f <= 0.0 {
        return;
    }
    let scaled_width = scaled_width_f.ceil().min(usize::MAX as f32) as usize;
    let clip_left = style.clip_left.min(width);
    let clip_right = style.clip_right.min(width);
    let clip_top = style.clip_top.min(height);
    let clip_bottom = style.clip_bottom.min(height);
    if clip_left >= clip_right || clip_top >= clip_bottom {
        return;
    }

    for source_y in 0..glyph.height {
        let py = y.saturating_add(isize::try_from(source_y).unwrap_or(isize::MAX));
        if py < 0 {
            continue;
        }
        let Ok(py) = usize::try_from(py) else {
            continue;
        };
        if py >= clip_bottom {
            break;
        }
        if py < clip_top {
            continue;
        }

        let slant = if style.italic {
            ((glyph.height.saturating_sub(1).saturating_sub(source_y) / 4) as f32 * x_scale)
                .round()
                .clamp(0.0, isize::MAX as f32) as isize
        } else {
            0
        };

        for dest_x in 0..scaled_width {
            let px = x
                .saturating_add(slant)
                .saturating_add(isize::try_from(dest_x).unwrap_or(isize::MAX));
            if px < 0 {
                continue;
            }
            let Ok(px) = usize::try_from(px) else {
                continue;
            };
            if px >= clip_right {
                break;
            }
            if px < clip_left {
                continue;
            }

            let source_x = ((dest_x as f32) / x_scale)
                .floor()
                .clamp(0.0, glyph.width.saturating_sub(1) as f32)
                as usize;
            let Some(&coverage) = glyph.bitmap.get(
                source_y
                    .saturating_mul(glyph.width)
                    .saturating_add(source_x),
            ) else {
                continue;
            };
            if coverage == 0 {
                continue;
            }

            let Some(index) = py.checked_mul(width).and_then(|row| row.checked_add(px)) else {
                continue;
            };
            if let Some(pixel) = pixels.get_mut(index) {
                *pixel = blend(*pixel, style.color, coverage);
            }
        }
    }
}
