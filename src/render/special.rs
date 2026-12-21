//! Procedural glyphs: box-drawing, block, quadrant, braille and powerline
//! shapes drawn directly instead of taken from a font. Also holds the
//! shared decoration primitives (underline/overline/strike rects).

use super::*;

pub(super) const NORTH: u8 = 0b0001;
pub(super) const EAST: u8 = 0b0010;
pub(super) const SOUTH: u8 = 0b0100;
pub(super) const WEST: u8 = 0b1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoxStroke {
    Light,
    Heavy,
    Double,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SpecialGlyph {
    Box {
        connections: u8,
        stroke: BoxStroke,
    },
    UpperHalf,
    UpperEighth,
    LowerEighths(u8),
    LeftEighths(u8),
    RightHalf,
    RightEighth,
    Shade(u8),
    Quadrants(u8),
    Diagonal {
        rising: bool,
    },
    PowerlineBranch,
    PowerlineRight {
        filled: bool,
    },
    PowerlineLeft {
        filled: bool,
    },
    /// Rounded wedge (U+E0B4/E0B6): elliptical leading edge instead of
    /// the straight triangle of E0B0/E0B2, matching Starship presets.
    PowerlineRoundedRight,
    PowerlineRoundedLeft,
    Braille(u8),
}

pub(super) fn classify_special_glyph(ch: char) -> Option<SpecialGlyph> {
    let light = match ch {
        '─' => Some(EAST | WEST),
        '│' => Some(NORTH | SOUTH),
        '┌' => Some(SOUTH | EAST),
        '┐' => Some(SOUTH | WEST),
        '└' => Some(NORTH | EAST),
        '┘' => Some(NORTH | WEST),
        '├' => Some(NORTH | EAST | SOUTH),
        '┤' => Some(NORTH | SOUTH | WEST),
        '┬' => Some(EAST | SOUTH | WEST),
        '┴' => Some(NORTH | EAST | WEST),
        '┼' => Some(NORTH | EAST | SOUTH | WEST),
        _ => None,
    };
    if let Some(connections) = light {
        return Some(SpecialGlyph::Box {
            connections,
            stroke: BoxStroke::Light,
        });
    }

    let heavy = match ch {
        '━' => Some(EAST | WEST),
        '┃' => Some(NORTH | SOUTH),
        '┏' => Some(SOUTH | EAST),
        '┓' => Some(SOUTH | WEST),
        '┗' => Some(NORTH | EAST),
        '┛' => Some(NORTH | WEST),
        '┣' => Some(NORTH | EAST | SOUTH),
        '┫' => Some(NORTH | SOUTH | WEST),
        '┳' => Some(EAST | SOUTH | WEST),
        '┻' => Some(NORTH | EAST | WEST),
        '╋' => Some(NORTH | EAST | SOUTH | WEST),
        _ => None,
    };
    if let Some(connections) = heavy {
        return Some(SpecialGlyph::Box {
            connections,
            stroke: BoxStroke::Heavy,
        });
    }

    let double = match ch {
        '═' => Some(EAST | WEST),
        '║' => Some(NORTH | SOUTH),
        '╔' => Some(SOUTH | EAST),
        '╗' => Some(SOUTH | WEST),
        '╚' => Some(NORTH | EAST),
        '╝' => Some(NORTH | WEST),
        '╠' => Some(NORTH | EAST | SOUTH),
        '╣' => Some(NORTH | SOUTH | WEST),
        '╦' => Some(EAST | SOUTH | WEST),
        '╩' => Some(NORTH | EAST | WEST),
        '╬' => Some(NORTH | EAST | SOUTH | WEST),
        _ => None,
    };
    if let Some(connections) = double {
        return Some(SpecialGlyph::Box {
            connections,
            stroke: BoxStroke::Double,
        });
    }

    match ch {
        '\u{2800}'..='\u{28ff}' => Some(SpecialGlyph::Braille((ch as u32 - 0x2800) as u8)),
        '▀' => Some(SpecialGlyph::UpperHalf),
        '▁' => Some(SpecialGlyph::LowerEighths(1)),
        '▂' => Some(SpecialGlyph::LowerEighths(2)),
        '▃' => Some(SpecialGlyph::LowerEighths(3)),
        '▄' => Some(SpecialGlyph::LowerEighths(4)),
        '▅' => Some(SpecialGlyph::LowerEighths(5)),
        '▆' => Some(SpecialGlyph::LowerEighths(6)),
        '▇' => Some(SpecialGlyph::LowerEighths(7)),
        '█' => Some(SpecialGlyph::LowerEighths(8)),
        '▉' => Some(SpecialGlyph::LeftEighths(7)),
        '▊' => Some(SpecialGlyph::LeftEighths(6)),
        '▋' => Some(SpecialGlyph::LeftEighths(5)),
        '▌' => Some(SpecialGlyph::LeftEighths(4)),
        '▍' => Some(SpecialGlyph::LeftEighths(3)),
        '▎' => Some(SpecialGlyph::LeftEighths(2)),
        '▏' => Some(SpecialGlyph::LeftEighths(1)),
        '▐' => Some(SpecialGlyph::RightHalf),
        '░' => Some(SpecialGlyph::Shade(1)),
        '▒' => Some(SpecialGlyph::Shade(2)),
        '▓' => Some(SpecialGlyph::Shade(3)),
        '▔' => Some(SpecialGlyph::UpperEighth),
        '▕' => Some(SpecialGlyph::RightEighth),
        '▖' => Some(SpecialGlyph::Quadrants(0b0100)),
        '▗' => Some(SpecialGlyph::Quadrants(0b1000)),
        '▘' => Some(SpecialGlyph::Quadrants(0b0001)),
        '▙' => Some(SpecialGlyph::Quadrants(0b1101)),
        '▚' => Some(SpecialGlyph::Quadrants(0b1001)),
        '▛' => Some(SpecialGlyph::Quadrants(0b0111)),
        '▜' => Some(SpecialGlyph::Quadrants(0b1011)),
        '▝' => Some(SpecialGlyph::Quadrants(0b0010)),
        '▞' => Some(SpecialGlyph::Quadrants(0b0110)),
        '▟' => Some(SpecialGlyph::Quadrants(0b1110)),
        '╱' => Some(SpecialGlyph::Diagonal { rising: true }),
        '╲' => Some(SpecialGlyph::Diagonal { rising: false }),
        '╳' => Some(SpecialGlyph::Diagonal { rising: true }),
        '\u{e0a0}' => Some(SpecialGlyph::PowerlineBranch),
        '\u{e0b0}' => Some(SpecialGlyph::PowerlineRight { filled: true }),
        '\u{e0b1}' => Some(SpecialGlyph::PowerlineRight { filled: false }),
        '\u{e0b2}' => Some(SpecialGlyph::PowerlineLeft { filled: true }),
        '\u{e0b3}' => Some(SpecialGlyph::PowerlineLeft { filled: false }),
        // Rounded separators (Starship powerline presets): elliptical
        // wedge profile, not the straight E0B0..E0B3 triangle.
        '\u{e0b4}' => Some(SpecialGlyph::PowerlineRoundedRight),
        '\u{e0b5}' => Some(SpecialGlyph::PowerlineRight { filled: false }),
        '\u{e0b6}' => Some(SpecialGlyph::PowerlineRoundedLeft),
        '\u{e0b7}' => Some(SpecialGlyph::PowerlineLeft { filled: false }),
        _ => None,
    }
}

pub(super) fn render_special_glyph(
    ch: char,
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    color: Rgb,
) -> bool {
    let Some(shape) = classify_special_glyph(ch) else {
        return false;
    };
    let GlyphBounds {
        x,
        y,
        width: cell_width,
        height: cell_height,
    } = bounds;
    if width == 0 || height == 0 || cell_width == 0 || cell_height == 0 {
        return true;
    }

    match shape {
        SpecialGlyph::Box {
            connections,
            stroke,
        } => {
            // Scale strokes with the cell so box drawing keeps its weight at
            // every font size (9 px cell: 1/2 px; 19 px cell: 2/4 px).
            let light = (cell_width / 8).max(1);
            let thickness = match stroke {
                BoxStroke::Light => light,
                BoxStroke::Heavy => (light * 2).max(2),
                BoxStroke::Double => light,
            };
            let offset = if stroke == BoxStroke::Double {
                (light + 1) as isize
            } else {
                0_isize
            };
            let center_x = x.saturating_add(cell_width / 2);
            let center_y = y.saturating_add(cell_height / 2);

            for direction in [NORTH, EAST, SOUTH, WEST] {
                if connections & direction == 0 {
                    continue;
                }
                let offsets = if stroke == BoxStroke::Double {
                    [-offset, offset]
                } else {
                    [0, 0]
                };
                let offset_count = if stroke == BoxStroke::Double { 2 } else { 1 };

                for &parallel in offsets.iter().take(offset_count) {
                    if direction == NORTH || direction == SOUTH {
                        let stroke_x = center_x
                            .saturating_add_signed(parallel)
                            .saturating_sub(thickness / 2);
                        let (stroke_y, stroke_h) = if direction == NORTH {
                            (y, center_y.saturating_sub(y).saturating_add(thickness / 2))
                        } else {
                            (
                                center_y,
                                y.saturating_add(cell_height).saturating_sub(center_y),
                            )
                        };
                        draw_rect(
                            pixels, width, height, stroke_x, stroke_y, thickness, stroke_h, color,
                        );
                    } else {
                        let stroke_y = center_y
                            .saturating_add_signed(parallel)
                            .saturating_sub(thickness / 2);
                        let (stroke_x, stroke_w) = if direction == WEST {
                            (x, center_x.saturating_sub(x).saturating_add(thickness / 2))
                        } else {
                            (
                                center_x,
                                x.saturating_add(cell_width).saturating_sub(center_x),
                            )
                        };
                        draw_rect(
                            pixels, width, height, stroke_x, stroke_y, stroke_w, thickness, color,
                        );
                    }
                }
            }
        }
        SpecialGlyph::UpperHalf => draw_rect(
            pixels,
            width,
            height,
            x,
            y,
            cell_width,
            cell_height / 2,
            color,
        ),
        SpecialGlyph::UpperEighth => {
            let block_height = cell_height.div_ceil(8).max(1);
            draw_rect(pixels, width, height, x, y, cell_width, block_height, color);
        }
        SpecialGlyph::LowerEighths(eighths) => {
            let block_height = cell_height.saturating_mul(usize::from(eighths)).div_ceil(8);
            draw_rect(
                pixels,
                width,
                height,
                x,
                y.saturating_add(cell_height.saturating_sub(block_height)),
                cell_width,
                block_height,
                color,
            );
        }
        SpecialGlyph::LeftEighths(eighths) => {
            let block_width = cell_width.saturating_mul(usize::from(eighths)).div_ceil(8);
            draw_rect(pixels, width, height, x, y, block_width, cell_height, color);
        }
        SpecialGlyph::RightHalf => draw_rect(
            pixels,
            width,
            height,
            x.saturating_add(cell_width / 2),
            y,
            cell_width - cell_width / 2,
            cell_height,
            color,
        ),
        SpecialGlyph::RightEighth => {
            let block_width = cell_width.div_ceil(8).max(1);
            draw_rect(
                pixels,
                width,
                height,
                x.saturating_add(cell_width.saturating_sub(block_width)),
                y,
                block_width,
                cell_height,
                color,
            );
        }
        SpecialGlyph::Shade(level) => {
            // U+2591..2593 are 25% / 50% / 75% coverage. Blend the
            // foreground over whatever the cell background already put in
            // the frame, uniformly across the cell, as kitty/ghostty/foot do.
            // (A position-based stipple whose period is wider than a cell
            // collapses into a diagonal wedge, which broke the `░▒▓` lead-in
            // of Starship presets such as tokyo-night.)
            let alpha: u32 = match level {
                1 => 64,
                2 => 128,
                _ => 192,
            };
            let inverse = 255 - alpha;
            let mix = |dst: u32, src: u8| (dst * inverse + u32::from(src) * alpha + 127) / 255;
            let right = x.saturating_add(cell_width).min(width);
            let bottom = y.saturating_add(cell_height).min(height);
            for py in y.min(height)..bottom {
                let Some(row_start) = py.checked_mul(width) else {
                    continue;
                };
                for px in x.min(width)..right {
                    let Some(pixel) = row_start
                        .checked_add(px)
                        .and_then(|index| pixels.get_mut(index))
                    else {
                        continue;
                    };
                    let r = mix((*pixel >> 16) & 0xff, color.r);
                    let g = mix((*pixel >> 8) & 0xff, color.g);
                    let b = mix(*pixel & 0xff, color.b);
                    *pixel = Rgb::new(r as u8, g as u8, b as u8).packed();
                }
            }
        }
        SpecialGlyph::Quadrants(mask) => {
            let left_width = cell_width.div_ceil(2);
            let right_width = cell_width.saturating_sub(left_width);
            let top_height = cell_height.div_ceil(2);
            let bottom_height = cell_height.saturating_sub(top_height);
            if mask & 0b0001 != 0 {
                draw_rect(pixels, width, height, x, y, left_width, top_height, color);
            }
            if mask & 0b0010 != 0 {
                draw_rect(
                    pixels,
                    width,
                    height,
                    x.saturating_add(left_width),
                    y,
                    right_width,
                    top_height,
                    color,
                );
            }
            if mask & 0b0100 != 0 {
                draw_rect(
                    pixels,
                    width,
                    height,
                    x,
                    y.saturating_add(top_height),
                    left_width,
                    bottom_height,
                    color,
                );
            }
            if mask & 0b1000 != 0 {
                draw_rect(
                    pixels,
                    width,
                    height,
                    x.saturating_add(left_width),
                    y.saturating_add(top_height),
                    right_width,
                    bottom_height,
                    color,
                );
            }
        }
        SpecialGlyph::Diagonal { rising } => {
            draw_diagonal(pixels, width, height, bounds, color, rising);
            if ch == '╳' {
                draw_diagonal(pixels, width, height, bounds, color, false);
            }
        }
        SpecialGlyph::PowerlineBranch => {
            draw_powerline_branch(pixels, width, height, bounds, color);
        }
        SpecialGlyph::PowerlineRight { filled } => {
            draw_powerline(pixels, width, height, bounds, color, true, filled);
        }
        SpecialGlyph::PowerlineLeft { filled } => {
            draw_powerline(pixels, width, height, bounds, color, false, filled);
        }
        SpecialGlyph::PowerlineRoundedRight => {
            draw_powerline_rounded(pixels, width, height, bounds, color, true);
        }
        SpecialGlyph::PowerlineRoundedLeft => {
            draw_powerline_rounded(pixels, width, height, bounds, color, false);
        }
        SpecialGlyph::Braille(mask) => {
            draw_braille(pixels, width, height, bounds, color, mask);
        }
    }
    true
}

pub(super) fn draw_braille(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    color: Rgb,
    mask: u8,
) {
    let GlyphBounds {
        x,
        y,
        width: cell_width,
        height: cell_height,
    } = bounds;
    if mask == 0 || cell_width == 0 || cell_height == 0 {
        return;
    }

    const DOTS: [(usize, usize); 8] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (1, 0),
        (1, 1),
        (1, 2),
        (0, 3),
        (1, 3),
    ];

    let dot_width = (cell_width / 4).clamp(1, 2);
    let dot_height = (cell_height / 8).clamp(1, 2);

    for (bit, (column, row)) in DOTS.into_iter().enumerate() {
        if mask & (1_u8 << bit) == 0 {
            continue;
        }
        let center_x = x.saturating_add(cell_width.saturating_mul(column * 2 + 1) / 4);
        let center_y = y.saturating_add(cell_height.saturating_mul(row * 2 + 1) / 8);
        draw_rect(
            pixels,
            width,
            height,
            center_x.saturating_sub(dot_width / 2),
            center_y.saturating_sub(dot_height / 2),
            dot_width,
            dot_height,
            color,
        );
    }
}

pub(super) fn draw_diagonal(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    color: Rgb,
    rising: bool,
) {
    let GlyphBounds {
        x,
        y,
        width: cell_width,
        height: cell_height,
    } = bounds;
    let steps = cell_width.max(cell_height).max(1);
    for step in 0..steps {
        let px = x.saturating_add(cell_width.saturating_mul(step) / steps);
        let vertical = cell_height.saturating_mul(step) / steps;
        let py = if rising {
            y.saturating_add(cell_height.saturating_sub(1).saturating_sub(vertical))
        } else {
            y.saturating_add(vertical)
        };
        draw_rect(pixels, width, height, px, py, 1, 1, color);
    }
}

pub(super) fn draw_powerline_branch(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    color: Rgb,
) {
    let GlyphBounds {
        x,
        y,
        width: cell_width,
        height: cell_height,
    } = bounds;
    if cell_width < 3 || cell_height < 5 {
        return;
    }
    let center_x = x.saturating_add(cell_width / 2);
    let top_y = y.saturating_add(cell_height / 4);
    let middle_y = y.saturating_add(cell_height / 2);
    let bottom_y = y.saturating_add(cell_height.saturating_mul(3) / 4);
    let left_x = x.saturating_add(cell_width / 3);
    let node_radius = (cell_width.min(cell_height) / 10).clamp(1, 2);

    draw_rect(
        pixels,
        width,
        height,
        center_x,
        top_y,
        1,
        bottom_y.saturating_sub(top_y).saturating_add(1),
        color,
    );
    draw_rect(
        pixels,
        width,
        height,
        left_x,
        middle_y,
        center_x.saturating_sub(left_x).saturating_add(1),
        1,
        color,
    );
    for (node_x, node_y) in [(center_x, top_y), (left_x, middle_y), (center_x, bottom_y)] {
        let diameter = node_radius.saturating_mul(2).saturating_add(1);
        let node_left = node_x.saturating_sub(node_radius);
        let node_top = node_y.saturating_sub(node_radius);
        for offset_y in 0..diameter {
            for offset_x in 0..diameter {
                let dx = offset_x as isize - node_radius as isize;
                let dy = offset_y as isize - node_radius as isize;
                if dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
                    <= (node_radius as isize).saturating_mul(node_radius as isize)
                {
                    draw_rect(
                        pixels,
                        width,
                        height,
                        node_left.saturating_add(offset_x),
                        node_top.saturating_add(offset_y),
                        1,
                        1,
                        color,
                    );
                }
            }
        }
    }
}

pub(super) fn draw_powerline(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    color: Rgb,
    points_right: bool,
    filled: bool,
) {
    let GlyphBounds {
        x,
        y,
        width: cell_width,
        height: cell_height,
    } = bounds;
    if cell_width == 0 || cell_height == 0 {
        return;
    }
    let middle = cell_height / 2;

    if filled {
        for row in 0..cell_height {
            let distance = row.abs_diff(middle);
            let row_width = cell_width
                .saturating_mul(cell_height.saturating_sub(distance.saturating_mul(2)))
                / cell_height;
            let row_width = row_width.clamp(1, cell_width);
            let row_x = if points_right {
                x
            } else {
                x.saturating_add(cell_width.saturating_sub(row_width))
            };
            draw_rect(
                pixels,
                width,
                height,
                row_x,
                y.saturating_add(row),
                row_width,
                1,
                color,
            );
        }
    } else {
        let steps = cell_height.max(cell_width).max(1);
        for step in 0..steps {
            let horizontal = cell_width.saturating_mul(step) / steps;
            let px = if points_right {
                x.saturating_add(horizontal)
            } else {
                x.saturating_add(cell_width.saturating_sub(1).saturating_sub(horizontal))
            };
            let vertical = cell_height.saturating_mul(step) / steps;
            draw_rect(
                pixels,
                width,
                height,
                px,
                y.saturating_add(vertical),
                1,
                1,
                color,
            );
            draw_rect(
                pixels,
                width,
                height,
                px,
                y.saturating_add(cell_height.saturating_sub(1).saturating_sub(vertical)),
                1,
                1,
                color,
            );
        }
    }
}

/// Filled rounded wedge (U+E0B4/U+E0B6): per-row width follows a
/// half-ellipse, so the leading edge curves like the font glyph's
/// pill cap instead of a straight diagonal.
pub(super) fn draw_powerline_rounded(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    color: Rgb,
    points_right: bool,
) {
    let GlyphBounds {
        x,
        y,
        width: cell_width,
        height: cell_height,
    } = bounds;
    if cell_width == 0 || cell_height == 0 {
        return;
    }
    for row in 0..cell_height {
        let t = ((row as f32 + 0.5) / cell_height as f32) * 2.0 - 1.0;
        let frac = (1.0 - t * t).max(0.0).sqrt();
        // Keep a minimum wedge (the glyph's tip is blunt, ~1/3 cell),
        // and bias the row so the flat edge sits at the cell edge.
        let row_width =
            ((cell_width as f32 * (0.35 + 0.65 * frac)).round() as usize).clamp(1, cell_width);
        let row_x = if points_right {
            x
        } else {
            x.saturating_add(cell_width.saturating_sub(row_width))
        };
        draw_rect(
            pixels,
            width,
            height,
            row_x,
            y.saturating_add(row),
            row_width,
            1,
            color,
        );
    }
}
