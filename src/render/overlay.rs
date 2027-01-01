//! IME preedit, colour/style resolution and colour-emoji clusters.

use super::*;

impl Renderer {
    pub fn render_preedit(
        &mut self,
        terminal: &Terminal,
        text: &str,
        pixels: &mut [u32],
        width: usize,
        height: usize,
    ) {
        if text.is_empty() || terminal.view_offset() != 0 {
            return;
        }
        const MAX_PREEDIT_GRAPHEMES: usize = 128;
        let (cursor_col, row) = terminal.cursor();
        if row >= terminal.rows() || cursor_col >= terminal.cols() {
            return;
        }
        let border = self.border_px();
        let y = border.saturating_add(row.saturating_mul(self.cell_height));
        if y >= height {
            return;
        }
        let mut col = cursor_col;
        let cell_height = self.cell_height;
        let baseline_offset = self.baseline_offset;
        let underline = Rgb::new(config::CURSOR.0, config::CURSOR.1, config::CURSOR.2);
        let foreground = self.resolve_color(Color::DefaultFg);

        for grapheme in text.graphemes(true).take(MAX_PREEDIT_GRAPHEMES) {
            if col >= terminal.cols() {
                break;
            }
            let cell_span = UnicodeWidthStr::width(grapheme).clamp(1, 2);
            let span = self.cell_width.saturating_mul(cell_span);
            let x = border.saturating_add(col.saturating_mul(self.cell_width));
            if x >= width {
                break;
            }

            if let Some(base) = grapheme.chars().find(|ch| {
                UnicodeWidthChar::width(*ch).unwrap_or(0) > 0 && !is_grapheme_format_control(*ch)
            }) {
                let bounds = GlyphBounds {
                    x,
                    y,
                    width: span,
                    height: cell_height,
                };
                let shaped = self.draw_fallback_cluster(
                    grapheme,
                    ShapedRenderTarget {
                        bounds,
                        pixels: &mut *pixels,
                        width,
                        height,
                        color: foreground,
                        italic: false,
                        bold: false,
                        baseline_offset,
                    },
                ) || grapheme.chars().count() > 1
                    && self.draw_shaped_cluster(
                        grapheme,
                        ShapedRenderTarget {
                            bounds,
                            pixels: &mut *pixels,
                            width,
                            height,
                            color: foreground,
                            italic: false,
                            bold: false,
                            baseline_offset,
                        },
                    );

                if !shaped {
                    if !render_special_glyph(base, pixels, width, height, bounds, foreground) {
                        let glyph_style = GlyphDrawStyle {
                            color: foreground,
                            italic: false,
                            clip_left: x,
                            clip_right: x.saturating_add(span),
                            clip_top: y,
                            clip_bottom: y.saturating_add(cell_height),
                        };
                        if let Some(glyph) = self.cjk_glyph(base) {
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
                        } else {
                            let glyph = self.glyph(base);
                            let gx = glyph_origin_x(x, span, glyph);
                            let gy = glyph_origin_y(y, baseline_offset, glyph);
                            draw_bitmap(pixels, width, height, gx, gy, glyph, glyph_style);
                        }
                    }
                    for mark in grapheme.chars().filter(|ch| {
                        UnicodeWidthChar::width(*ch) == Some(0) && !is_grapheme_format_control(*ch)
                    }) {
                        let glyph = self.glyph(mark);
                        let gx = x.saturating_add(span.saturating_sub(glyph.width.min(span)) / 2);
                        let gy = glyph_origin_y(y, baseline_offset, glyph);
                        draw_bitmap(
                            pixels,
                            width,
                            height,
                            isize::try_from(gx).unwrap_or(isize::MAX),
                            gy,
                            glyph,
                            GlyphDrawStyle {
                                color: foreground,
                                italic: false,
                                clip_left: x,
                                clip_right: x.saturating_add(span),
                                clip_top: y,
                                clip_bottom: y.saturating_add(cell_height),
                            },
                        );
                    }
                }
            }

            let thickness = line_thickness(self.cell_height);
            let underline_y = y.saturating_add(self.cell_height.saturating_sub(thickness + 1));
            draw_rect(
                pixels,
                width,
                height,
                x,
                underline_y,
                span,
                thickness,
                underline,
            );
            col = col.saturating_add(cell_span);
        }
    }

    /// Effective frame fill color: the default foreground under DECSCNM.
    pub(crate) fn frame_background(&self) -> Rgb {
        if self.screen_reverse {
            self.resolve_color(Color::DefaultFg)
        } else {
            self.resolve_color(Color::DefaultBg)
        }
    }

    /// Resolves a colour through this frame's palette snapshot (OSC
    /// overrides live on the Terminal; see `terminal::sgr`).
    pub(super) fn resolve_color(&self, color: Color) -> Rgb {
        match color {
            Color::DefaultFg => self.palette[crate::terminal::COLOR_SLOT_FG].unwrap_or_else(|| {
                Rgb::new(
                    config::FOREGROUND.0,
                    config::FOREGROUND.1,
                    config::FOREGROUND.2,
                )
            }),
            Color::DefaultBg => self.palette[crate::terminal::COLOR_SLOT_BG].unwrap_or_else(|| {
                Rgb::new(
                    config::BACKGROUND.0,
                    config::BACKGROUND.1,
                    config::BACKGROUND.2,
                )
            }),
            Color::Rgb(rgb) => rgb,
            Color::Indexed(index) => {
                self.palette[usize::from(index)].unwrap_or_else(|| indexed_color(index))
            }
        }
    }

    pub(super) fn resolve_style(&self, style: Style) -> (Rgb, Rgb) {
        let mut fg = self.resolve_color(style.fg);
        let mut bg = self.resolve_color(style.bg);
        if style.reverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        if self.screen_reverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        if style.faint {
            // Dim toward the cell background rather than toward black, so
            // faint text stays legible on non-black and reversed cells.
            let mid = |a: u8, b: u8| -> u8 { ((u16::from(a) + u16::from(b)) / 2) as u8 };
            fg = Rgb::new(mid(fg.r, bg.r), mid(fg.g, bg.g), mid(fg.b, bg.b));
        }
        (fg, bg)
    }

    pub(super) fn draw_color_emoji_cluster(
        &mut self,
        text: &str,
        target: ColorEmojiRenderTarget<'_>,
    ) -> bool {
        let ColorEmojiRenderTarget {
            bounds,
            pixels,
            width,
            height,
            opacity,
        } = target;
        let Some((face_index, glyphs)) = self.shape_color_emoji(text) else {
            return false;
        };
        let Some(face) = self.color_emoji_fonts.get(face_index) else {
            return false;
        };
        let units_per_em = f32::from(face.units_per_em);
        if !units_per_em.is_finite() || units_per_em <= 0.0 {
            return false;
        }
        let scale = self.raster_size / units_per_em;
        if !scale.is_finite() || scale <= 0.0 {
            return false;
        }

        for glyph in glyphs.iter() {
            if self.color_glyph(face_index, glyph.glyph_id).is_none() {
                return false;
            }
        }

        let total_advance = glyphs.iter().fold(0_i64, |sum, glyph| {
            sum.saturating_add(i64::from(glyph.x_advance))
        });
        let advance_px = total_advance as f32 * scale;
        if !advance_px.is_finite() || advance_px.abs() <= f32::EPSILON {
            return false;
        }
        let x_scale = (bounds.width as f32 / advance_px.abs()).clamp(0.5, 2.0);
        if !x_scale.is_finite() || x_scale <= 0.0 {
            return false;
        }
        let mut pen_x = if advance_px < 0.0 {
            advance_px.abs() * x_scale
        } else {
            0.0
        };
        let baseline = bounds.y as f32 + self.baseline_offset as f32;

        let mut placements = Vec::with_capacity(glyphs.len());
        for shaped_glyph in glyphs.iter() {
            let Some(bitmap) = self
                .color_glyph_cache
                .get(&(face_index, shaped_glyph.glyph_id))
                .and_then(Option::as_ref)
            else {
                return false;
            };
            let x = bounds.x as f32
                + pen_x
                + shaped_glyph.x_offset as f32 * scale
                + bitmap.left as f32 * x_scale;
            let y = baseline - shaped_glyph.y_offset as f32 * scale - bitmap.top as f32;
            if !x.is_finite() || !y.is_finite() {
                return false;
            }
            placements.push((
                shaped_glyph.glyph_id,
                x.round() as isize,
                y.round() as isize,
            ));
            pen_x += shaped_glyph.x_advance as f32 * scale * x_scale;
        }

        for (glyph_id, x, y) in placements {
            let Some(bitmap) = self
                .color_glyph_cache
                .get(&(face_index, glyph_id))
                .and_then(Option::as_ref)
            else {
                return false;
            };
            draw_color_glyph_bitmap(
                pixels, width, height, bounds, x, y, bitmap, x_scale, opacity,
            );
        }
        true
    }
}
