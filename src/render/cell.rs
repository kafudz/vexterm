//! Single-cell rendering.

use super::*;

impl Renderer {
    pub(super) fn render_cell(&mut self, cell: &Cell, target: CellRenderTarget<'_>) {
        let CellRenderTarget {
            pixels,
            width,
            height,
            x,
            y,
            selected,
            blink_on,
        } = target;
        let style = cell.style;
        let cell_height = self.cell_height;
        let baseline_offset = self.baseline_offset;
        let bold_dx = bold_offset(self.cell_width);
        let (mut fg, mut bg) = self.resolve_style(style);
        if selected {
            fg = Rgb::new(0xf5, 0xf7, 0xfa);
            bg = Rgb::new(0x3b, 0x5b, 0x7a);
        }
        let span = if cell.display_width() > 1 {
            self.cell_width.saturating_mul(2)
        } else {
            self.cell_width
        };

        // The frame was pre-filled with the default background, so repainting
        // identical blank cells is wasted memory bandwidth on every frame.
        let default_bg = self.frame_background();
        if selected || bg.packed() != default_bg.packed() {
            draw_rect(pixels, width, height, x, y, span, cell_height, bg);
        }

        let text_visible = !style.invisible && (!style.blink || blink_on);
        if text_visible {
            let bounds = GlyphBounds {
                x,
                y,
                width: span,
                height: cell_height,
            };
            let special_rendered = !cell.ch.is_whitespace()
                && render_special_glyph(cell.ch, pixels, width, height, bounds, fg);

            let color_emoji_rendered =
                if !special_rendered && is_color_emoji_candidate(cell.ch, cell.grapheme_tail()) {
                    let mut cluster = String::with_capacity(
                        cell.ch
                            .len_utf8()
                            .saturating_add(cell.grapheme_tail().len().saturating_mul(4)),
                    );
                    cluster.push(cell.ch);
                    // UAX #9 format controls are zero-width and invisible;
                    // keep them out of shaping/emoji text.
                    cluster.extend(
                        cell.grapheme_tail()
                            .iter()
                            .copied()
                            .filter(|ch| !is_bidi_control(*ch)),
                    );
                    self.draw_color_emoji_cluster(
                        &cluster,
                        ColorEmojiRenderTarget {
                            bounds,
                            pixels: &mut *pixels,
                            width,
                            height,
                            opacity: if style.faint { 128 } else { 255 },
                        },
                    )
                } else {
                    false
                };

            let fallback_rendered =
                !special_rendered && !color_emoji_rendered && !cell.ch.is_ascii() && {
                    let mut cluster = String::from(cell.ch);
                    cluster.extend(
                        cell.grapheme_tail()
                            .iter()
                            .copied()
                            .filter(|ch| !is_bidi_control(*ch)),
                    );
                    self.draw_fallback_cluster(
                        &cluster,
                        ShapedRenderTarget {
                            bounds,
                            pixels: &mut *pixels,
                            width,
                            height,
                            color: fg,
                            italic: style.italic,
                            bold: style.bold,
                            baseline_offset,
                        },
                    )
                };

            if !special_rendered && !color_emoji_rendered && !fallback_rendered {
                let has_drawable_tail = cell.grapheme_tail().iter().any(|ch| !is_bidi_control(*ch));
                let shaped = if !has_drawable_tail {
                    false
                } else {
                    let mut cluster = String::with_capacity(
                        cell.ch
                            .len_utf8()
                            .saturating_add(cell.grapheme_tail().len().saturating_mul(4)),
                    );
                    cluster.push(cell.ch);
                    cluster.extend(
                        cell.grapheme_tail()
                            .iter()
                            .copied()
                            .filter(|ch| !is_bidi_control(*ch)),
                    );
                    self.draw_shaped_cluster(
                        &cluster,
                        ShapedRenderTarget {
                            bounds,
                            pixels: &mut *pixels,
                            width,
                            height,
                            color: fg,
                            italic: style.italic,
                            bold: style.bold,
                            baseline_offset,
                        },
                    )
                };

                if !shaped {
                    if !cell.ch.is_whitespace() {
                        let glyph_style = GlyphDrawStyle {
                            color: fg,
                            italic: style.italic,
                            clip_left: x,
                            clip_right: x.saturating_add(span),
                            clip_top: y,
                            clip_bottom: y.saturating_add(cell_height),
                        };
                        if let Some(glyph) = self.cjk_glyph(cell.ch) {
                            let x_scale = cjk_cell_x_scale(span, glyph.advance_width);
                            let gx = glyph_origin_x_scaled(x, span, glyph, x_scale);
                            let gy = glyph_origin_y(y, baseline_offset, glyph);
                            draw_bitmap_scaled_x(
                                pixels,
                                width,
                                height,
                                gx,
                                gy,
                                glyph,
                                ScaledGlyphDrawStyle {
                                    draw: glyph_style,
                                    x_scale,
                                },
                            );
                            if style.bold {
                                draw_bitmap_scaled_x(
                                    pixels,
                                    width,
                                    height,
                                    gx.saturating_add(bold_dx),
                                    gy,
                                    glyph,
                                    ScaledGlyphDrawStyle {
                                        draw: glyph_style,
                                        x_scale,
                                    },
                                );
                            }
                        } else {
                            let real_italic =
                                style.italic && self.has_italic_glyph(cell.ch, style.bold);
                            let real_bold =
                                style.bold && (real_italic || self.has_bold_glyph(cell.ch));
                            let glyph_style = GlyphDrawStyle {
                                italic: style.italic && !real_italic,
                                ..glyph_style
                            };
                            let glyph = if real_italic {
                                self.glyph_italic(cell.ch, style.bold)
                            } else if real_bold {
                                self.glyph_bold(cell.ch)
                            } else {
                                self.glyph(cell.ch)
                            };
                            let gx = glyph_origin_x(x, span, glyph);
                            let gy = glyph_origin_y(y, baseline_offset, glyph);
                            draw_bitmap(pixels, width, height, gx, gy, glyph, glyph_style);
                            // Fake bold (double strike) only when no real Bold face exists.
                            if style.bold && !real_bold {
                                draw_bitmap(
                                    pixels,
                                    width,
                                    height,
                                    gx.saturating_add(bold_dx),
                                    gy,
                                    glyph,
                                    glyph_style,
                                );
                            }
                        }
                    }
                    for mark in cell.grapheme_tail() {
                        if is_grapheme_format_control(*mark)
                            || UnicodeWidthChar::width(*mark).unwrap_or(1) > 0
                        {
                            continue;
                        }
                        let mark_glyph = self.glyph(*mark);
                        let slant_width = if style.italic {
                            mark_glyph.height.saturating_sub(1) / 4
                        } else {
                            0
                        };
                        let mark_width = mark_glyph.width.saturating_add(slant_width);
                        let mark_x =
                            x.saturating_add(span.saturating_sub(mark_width.min(span)) / 2);
                        let mark_y = glyph_origin_y(y, baseline_offset, mark_glyph);
                        draw_bitmap(
                            pixels,
                            width,
                            height,
                            isize::try_from(mark_x).unwrap_or(isize::MAX),
                            mark_y,
                            mark_glyph,
                            GlyphDrawStyle {
                                color: fg,
                                italic: style.italic,
                                clip_left: x,
                                clip_right: x.saturating_add(span),
                                clip_top: y,
                                clip_bottom: y.saturating_add(cell_height),
                            },
                        );
                    }
                }
            }

            let underline_color = style
                .underline_color
                .map(|c| self.resolve_color(c))
                .unwrap_or(fg);
            draw_underline(
                pixels,
                width,
                height,
                GlyphBounds {
                    x,
                    y,
                    width: span,
                    height: cell_height,
                },
                underline_color,
                style.underline,
            );
            if style.overline {
                draw_rect(
                    pixels,
                    width,
                    height,
                    x,
                    y.saturating_add(1),
                    span,
                    line_thickness(cell_height),
                    fg,
                );
            }
            if style.strike {
                draw_rect(
                    pixels,
                    width,
                    height,
                    x,
                    y.saturating_add(
                        (cell_height / 2).saturating_sub(line_thickness(cell_height) / 2),
                    ),
                    span,
                    line_thickness(cell_height),
                    fg,
                );
            }
        }
    }
}
