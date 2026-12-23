//! Colour-emoji detection and bitmap blitting.

use super::*;

/// Parses a face, treating an upstream panic as "not a usable font".
/// ttf-parser has `debug_assert!`s on stream offsets/lengths that crafted
/// TTC/table headers can trip in debug-assertions builds (release builds
/// return `None` cleanly); the frame-level catch_unwind in the app would
/// otherwise turn one malformed local font into a cleared frame on every
/// redraw. Only parsing is guarded: painter bugs must stay loud.
pub(in crate::render) fn parse_face(data: &[u8]) -> Option<ttf_parser::Face<'_>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ttf_parser::Face::parse(data, 0).ok()
    }))
    .ok()
    .flatten()
}

pub(in crate::render) fn is_color_emoji_candidate(base: char, tail: &[char]) -> bool {
    let mut chars = std::iter::once(base).chain(tail.iter().copied());
    if chars.clone().any(|ch| ch == '\u{fe0e}') {
        return false;
    }
    let is_keycap =
        tail.contains(&'\u{20e3}') && (base.is_ascii_digit() || matches!(base, '#' | '*'));
    chars.any(is_color_emoji_scalar) || tail.contains(&'\u{fe0f}') || is_keycap
}

pub(in crate::render) fn is_color_emoji_candidate_text(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(base) = chars.next() else {
        return false;
    };
    is_color_emoji_candidate(base, &chars.collect::<Vec<_>>())
}

pub(in crate::render) fn is_color_emoji_scalar(ch: char) -> bool {
    matches!(ch as u32,
        0x2300..=0x23ff |
        0x2600..=0x27ff |
        0x2b00..=0x2bff |
        0x1f000..=0x1faff |
        0x1fc00..=0x1fffd |
        0x3297..=0x3299)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::render) fn draw_color_glyph_bitmap(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    x: isize,
    y: isize,
    glyph: &ColorGlyphBitmap,
    x_scale: f32,
    opacity: u8,
) {
    if width == 0
        || height == 0
        || glyph.width == 0
        || glyph.height == 0
        || !x_scale.is_finite()
        || x_scale <= 0.0
    {
        return;
    }
    let clip_left = bounds.x.min(width);
    let clip_right = bounds.x.saturating_add(bounds.width).min(width);
    let clip_top = bounds.y.min(height);
    let clip_bottom = bounds.y.saturating_add(bounds.height).min(height);
    if clip_left >= clip_right || clip_top >= clip_bottom {
        return;
    }
    let scaled_width_f = glyph.width as f32 * x_scale.clamp(0.5, 2.0);
    if !scaled_width_f.is_finite() || scaled_width_f <= 0.0 {
        return;
    }
    let scaled_width = scaled_width_f.ceil().min(usize::MAX as f32) as usize;
    let x_scale = x_scale.clamp(0.5, 2.0);

    for dy in 0..glyph.height {
        let py = y.saturating_add(isize::try_from(dy).unwrap_or(isize::MAX));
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

        for dx in 0..scaled_width {
            let px = x.saturating_add(isize::try_from(dx).unwrap_or(isize::MAX));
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

            // FIX: use saturating_sub to guard against glyph.width == 0
            // (already checked above, but defense-in-depth).
            let source_x =
                ((dx as f32 / x_scale).floor() as usize).min(glyph.width.saturating_sub(1));
            let Some(source_index) = dy
                .checked_mul(glyph.width)
                .and_then(|row| row.checked_add(source_x))
                .and_then(|pixel| pixel.checked_mul(4))
            else {
                continue;
            };
            let Some(rgba) = glyph.rgba.get(source_index..source_index.saturating_add(4)) else {
                continue;
            };
            let Some(index) = py.checked_mul(width).and_then(|row| row.checked_add(px)) else {
                continue;
            };
            if let Some(pixel) = pixels.get_mut(index) {
                *pixel = blend_color_rgba(
                    *pixel,
                    [rgba[0], rgba[1], rgba[2], rgba[3]],
                    glyph.premultiplied,
                    opacity,
                );
            }
        }
    }
}

#[inline(always)]
pub(in crate::render) fn blend_color_rgba(
    destination: u32,
    rgba: [u8; 4],
    premultiplied: bool,
    opacity: u8,
) -> u32 {
    let alpha = (u16::from(rgba[3]) * u16::from(opacity) + 127) / 255;
    if alpha == 0 {
        return destination;
    }
    let inverse = 255 - alpha;
    let dst = [
        ((destination >> 16) & 0xff) as u16,
        ((destination >> 8) & 0xff) as u16,
        (destination & 0xff) as u16,
    ];
    let mut out = [0_u8; 3];
    for index in 0..3 {
        let mut source = u16::from(rgba[index]);
        if !premultiplied {
            source = (source * u16::from(rgba[3]) + 127) / 255;
        }
        source = (source * u16::from(opacity) + 127) / 255;
        let channel = source + (dst[index] * inverse + 127) / 255;
        out[index] = channel.min(255) as u8;
    }
    Rgb::new(out[0], out[1], out[2]).packed()
}
