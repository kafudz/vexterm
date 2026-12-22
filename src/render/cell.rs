//! Frame and cell rendering: drawing lines/cells into the pixel buffer,
//! shaped-run drawing, color-emoji/CJK glyph rasterization and caching.

use super::*;

fn mix_color(hash: &mut u64, color: Color) {
    let tag = match color {
        Color::DefaultFg => 0xf0,
        Color::DefaultBg => 0xb0,
        Color::Indexed(i) => 0x1000 + u64::from(i),
        Color::Rgb(rgb) => 0x2000_0000 + u64::from(rgb.packed()),
    };
    *hash ^= tag;
    *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
}

/// FNV-1a hash of everything that determines a rendered row: cell scalars,
/// grapheme tails, styles, selection coverage, and blink state for
/// blinking cells. Palette/reverse changes invalidate via the caller's
/// snapshot comparison, so they are not folded in here.
fn mix_hash(hash: &mut u64, value: u64) {
    *hash ^= value;
    *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
}

fn row_content_hash(
    line: &[Cell],
    row: usize,
    selection: Option<Selection>,
    rect_selection: Option<RectSelection>,
    blink_on: bool,
) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for (col, cell) in line.iter().enumerate() {
        mix_hash(&mut hash, u64::from(cell.ch as u32));
        if cell.wide_dummy {
            mix_hash(&mut hash, 0xd0);
        }
        mix_color(&mut hash, cell.style.fg);
        mix_color(&mut hash, cell.style.bg);
        if let Some(color) = cell.style.underline_color {
            mix_color(&mut hash, color);
        }
        let mut flags: u64 = 0;
        if cell.style.bold {
            flags |= 1;
        }
        if cell.style.faint {
            flags |= 2;
        }
        if cell.style.italic {
            flags |= 4;
        }
        if cell.style.reverse {
            flags |= 16;
        }
        if cell.style.invisible {
            flags |= 32;
        }
        if cell.style.strike {
            flags |= 64;
        }
        if cell.style.overline {
            flags |= 128;
        }
        if cell.style.blink {
            flags |= if blink_on { 256 } else { 512 };
        }
        mix_hash(&mut hash, flags);
        mix_hash(
            &mut hash,
            match cell.style.underline {
                UnderlineStyle::None => 0,
                UnderlineStyle::Single => 1,
                UnderlineStyle::Double => 2,
                UnderlineStyle::Curly => 3,
                UnderlineStyle::Dotted => 4,
                UnderlineStyle::Dashed => 5,
            },
        );
        for mark in cell.grapheme_tail() {
            mix_hash(&mut hash, u64::from(*mark as u32) ^ 0x7000);
        }
        for control in cell.bidi_prefix() {
            mix_hash(&mut hash, u64::from(*control as u32) ^ 0x7100);
        }
        if cell_is_selected(selection, rect_selection, row, col, cell) {
            mix_hash(&mut hash, 0x5e1e_c700);
        }
    }
    hash
}

impl Renderer {
    #[allow(clippy::too_many_arguments)]
    /// Renders a frame and returns the damaged horizontal bands as
    /// `(y_start, y_end)` pixel-row ranges (end exclusive, clamped to
    /// the surface height). Bands cover rows whose content hash
    /// changed, sixel image spans, and the cursor cell. Callers present
    /// with damage when possible (see softbuffer `present_with_damage`)
    /// so unchanged regions are not re-uploaded.
    pub fn render(
        &mut self,
        terminal: &Terminal,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        selection: Option<Selection>,
        rect_selection: Option<RectSelection>,
        cursor_blink_on: bool,
    ) -> Vec<(usize, usize)> {
        #[cfg(feature = "renderer-profile")]
        let render_started = Instant::now();

        self.screen_reverse = terminal.reverse_video();
        self.palette = terminal.palette_overrides();
        if self.prev_palette != self.palette || self.prev_reverse != self.screen_reverse {
            self.row_hashes.iter_mut().for_each(|hash| *hash = None);
            self.prev_palette = self.palette;
            self.prev_reverse = self.screen_reverse;
        }
        if self.row_cache_width != width {
            self.row_cache.clear();
            self.row_hashes.clear();
            self.row_cache_width = width;
        }
        if self.prev_surface_size != (width, height) {
            // Surface resized: overlay bands from the old geometry are
            // meaningless. The full-frame damage below covers the new
            // geometry; clear stale cursor/sixel spans so they do not
            // re-damage wrong rows at the new size.
            self.prev_cursor_row = None;
            self.prev_sixel_spans.clear();
        }
        let background = self.frame_background();
        let prev_background = self.prev_frame_background;
        pixels.fill(background.packed());

        let border = config::BORDER_PX;
        let rows = terminal.rows();
        // Bands damaged this frame (pixel rows, end exclusive).
        let mut damage: Vec<(usize, usize)> = Vec::new();
        if prev_background != Some(background) || self.prev_surface_size != (width, height) {
            // Background change or surface resize affects the whole
            // frame (border/slack pixels included).
            damage.push((0, height));
        }
        // Previous frame's overlay bands: the cursor block is drawn
        // outside the row cache and excluded from row hashes, and
        // sixel spans are not part of any row's content, so a moved
        // cursor / moved-or-removed image changes pixels there without
        // any row being re-rendered. Damage those spans again.
        if let Some(prev_row) = self.prev_cursor_row {
            let y = border.saturating_add(prev_row.saturating_mul(self.cell_height));
            damage.push((y, (y + self.cell_height).min(height)));
        }
        for &(a, b) in &self.prev_sixel_spans {
            damage.push((a, b.min(height)));
        }
        self.row_cache.resize_with(rows, Vec::new);
        self.row_hashes.resize(rows, None);
        let row_stride = width.saturating_mul(self.cell_height);
        for row in 0..rows {
            let Some(line) = terminal.display_line(row) else {
                continue;
            };
            let y = border.saturating_add(row.saturating_mul(self.cell_height));
            if y >= height {
                break;
            }
            let hash = row_content_hash(line, row, selection, rect_selection, cursor_blink_on);
            let row_start = y.saturating_mul(width);
            let row_end = row_start.saturating_add(row_stride);
            let cache_hit = self.row_hashes[row] == Some(hash)
                && self.row_cache[row].len() == row_stride
                && row_end <= pixels.len();
            if cache_hit {
                pixels[row_start..row_end].copy_from_slice(&self.row_cache[row]);
                continue;
            }
            damage.push((y, (y + self.cell_height).min(height)));
            self.render_line(RowRenderTarget {
                line,
                row,
                cols: terminal.cols(),
                pixels,
                width,
                height,
                selection,
                rect_selection,
                blink_on: cursor_blink_on,
            });
            if row_end <= pixels.len() {
                self.row_cache[row].clear();
                self.row_cache[row].extend_from_slice(&pixels[row_start..row_end]);
                self.row_hashes[row] = Some(hash);
            } else {
                self.row_hashes[row] = None;
            }
        }

        // Sixel images blit over the cells they span, pixel for pixel.
        let mut cur_sixel_spans: Vec<(usize, usize)> = Vec::new();
        for image in terminal.images() {
            cur_sixel_spans.push((
                border.saturating_add(image.row.saturating_mul(self.cell_height)),
                border
                    .saturating_add(image.row.saturating_mul(self.cell_height))
                    .saturating_add(image.height),
            ));
            damage.push((
                border.saturating_add(image.row.saturating_mul(self.cell_height)),
                border
                    .saturating_add(image.row.saturating_mul(self.cell_height))
                    .saturating_add(image.height)
                    .min(height),
            ));
            let origin_x = border.saturating_add(image.col.saturating_mul(self.cell_width));
            let origin_y = border.saturating_add(image.row.saturating_mul(self.cell_height));
            for py in 0..image.height {
                let dy = origin_y.saturating_add(py);
                if dy >= height {
                    break;
                }
                let Some(row_start) = dy.checked_mul(width) else {
                    continue;
                };
                for px in 0..image.width {
                    let dx = origin_x.saturating_add(px);
                    if dx >= width {
                        break;
                    }
                    let Some(&[r, g, b, a]) = image
                        .pixels
                        .get(py.saturating_mul(image.width).saturating_add(px))
                    else {
                        continue;
                    };
                    if a == 0 {
                        continue;
                    }
                    let Some(pixel) = pixels.get_mut(row_start.saturating_add(dx)) else {
                        continue;
                    };
                    *pixel = if a == 255 {
                        Rgb::new(r, g, b).packed()
                    } else {
                        blend_color_rgba(*pixel, [r, g, b, a], false, 255)
                    };
                }
            }
        }

        let mut cur_cursor_row: Option<usize> = None;
        if terminal.cursor_visible()
            && terminal.view_offset() == 0
            && (!terminal.cursor_blinking() || cursor_blink_on)
        {
            let (mut col, row) = terminal.cursor();
            cur_cursor_row = Some(row);
            let line = terminal.line(row);
            if line
                .and_then(|line| line.get(col))
                .map(|cell| cell.wide_dummy)
                .unwrap_or(false)
            {
                col = col.saturating_sub(1);
            }
            let span = line
                .and_then(|line| line.get(col))
                .filter(|cell| !cell.wide_dummy && cell.display_width() > 1)
                .map(|_| self.cell_width.saturating_mul(2))
                .unwrap_or(self.cell_width);
            let visual_col = line
                .map(|line| bidi_visual_col(line, terminal.cols(), col))
                .unwrap_or(col);
            let x = border.saturating_add(visual_col.saturating_mul(self.cell_width));
            let y = border.saturating_add(row.saturating_mul(self.cell_height));
            damage.push((y, (y + self.cell_height).min(height)));
            let cursor = Rgb::new(config::CURSOR.0, config::CURSOR.1, config::CURSOR.2);

            match terminal.cursor_shape() {
                CursorShape::Block => {
                    draw_cursor_block(pixels, width, height, x, y, span, self.cell_height, cursor)
                }
                CursorShape::Underline => draw_rect(
                    pixels,
                    width,
                    height,
                    x,
                    y.saturating_add(
                        self.cell_height
                            .saturating_sub((self.cell_height / 10).clamp(2, 4)),
                    ),
                    span,
                    (self.cell_height / 10).clamp(2, 4),
                    cursor,
                ),
                CursorShape::Bar => draw_rect(
                    pixels,
                    width,
                    height,
                    x,
                    y,
                    (self.cell_height / 10).clamp(2, 4),
                    self.cell_height,
                    cursor,
                ),
            }
        }

        self.prev_frame_background = Some(background);
        self.prev_surface_size = (width, height);
        self.prev_cursor_row = cur_cursor_row;
        self.prev_sixel_spans = cur_sixel_spans;
        damage.retain(|&(a, b)| a < b && a < height);
        // Merge overlapping/adjacent bands (previous + current cursor
        // on the same row, sixel spans over changed rows) so presenters
        // upload each pixel row once.
        damage.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(damage.len());
        for (a, b) in damage {
            match merged.last_mut() {
                Some(last) if a <= last.1 => {
                    if b > last.1 {
                        last.1 = b;
                    }
                }
                _ => merged.push((a, b)),
            }
        }
        let damage = merged;

        #[cfg(feature = "renderer-profile")]
        {
            let elapsed_ns = render_started
                .elapsed()
                .as_nanos()
                .min(u128::from(u64::MAX)) as u64;
            self.profile.frames = self.profile.frames.saturating_add(1);
            self.profile.render_ns_total = self.profile.render_ns_total.saturating_add(elapsed_ns);
            self.profile.render_ns_max = self.profile.render_ns_max.max(elapsed_ns);
            if self.profile.frames % PROFILE_REPORT_INTERVAL_FRAMES == 0 {
                self.report_renderer_profile("interval");
            }
        }
        damage
    }

    /// Scalar draw path for lines with resolved RTL levels: cells are drawn
    /// in UAX #9 visual order without shaped runs, brackets are mirrored
    /// (UAX #9 L4) at odd levels, and selection/copy stay in logical order.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_line_bidi(
        &mut self,
        line: &[Cell],
        row: usize,
        bidi: &BidiLine,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        selection: Option<Selection>,
        rect_selection: Option<RectSelection>,
        blink_on: bool,
    ) {
        let border = config::BORDER_PX;
        let y = border.saturating_add(row.saturating_mul(self.cell_height));
        let mut visual_col = 0_usize;
        for &(start, unit_width) in bidi.order() {
            let Some(cell) = line.get(start) else {
                break;
            };
            let x = border.saturating_add(visual_col.saturating_mul(self.cell_width));
            if x >= width {
                break;
            }
            let selected = cell_is_selected(selection, rect_selection, row, start, cell);
            let mut draw_cell = *cell;
            if bidi.is_rtl(start) {
                if let Some(mirrored) = unicode_bidi_mirroring::get_mirrored(draw_cell.ch) {
                    draw_cell.ch = mirrored;
                }
            }
            self.render_cell(
                &draw_cell,
                CellRenderTarget {
                    pixels: &mut *pixels,
                    width,
                    height,
                    x,
                    y,
                    selected,
                    blink_on,
                },
            );
            visual_col = visual_col.saturating_add(unit_width);
        }
    }

    pub(super) fn render_line(&mut self, target: RowRenderTarget<'_>) {
        let RowRenderTarget {
            line,
            row,
            cols,
            pixels,
            width,
            height,
            selection,
            rect_selection,
            blink_on,
        } = target;
        let limit = cols.min(line.len());
        if line_needs_bidi(line, limit) {
            let bidi = BidiLine::new(line, limit);
            if bidi.has_rtl() {
                self.render_line_bidi(
                    line,
                    row,
                    &bidi,
                    pixels,
                    width,
                    height,
                    selection,
                    rect_selection,
                    blink_on,
                );
                return;
            }
        }
        let border = config::BORDER_PX;
        let y = border.saturating_add(row.saturating_mul(self.cell_height));
        let mut col = 0_usize;

        while col < limit {
            let cell = &line[col];
            if cell.wide_dummy {
                col = col.saturating_add(1);
                continue;
            }
            let x = border.saturating_add(col.saturating_mul(self.cell_width));
            if x >= width {
                break;
            }
            let selected = cell_is_selected(selection, rect_selection, row, col, cell);

            if !cell.style.invisible && (!cell.style.blink || blink_on) {
                if let Some((end_col, text)) = collect_shaped_run(
                    line,
                    limit,
                    row,
                    col,
                    cell.style,
                    selected,
                    selection,
                    rect_selection,
                ) {
                    if end_col.saturating_sub(col) > 1 {
                        let run_text = text.as_str();
                        let rendered = self.shape_run(run_text).is_some()
                            && self.render_shaped_run(ShapedRunTarget {
                                line,
                                start_col: col,
                                end_col,
                                text: run_text,
                                y,
                                pixels: &mut *pixels,
                                width,
                                height,
                                selected,
                            });
                        if rendered {
                            #[cfg(feature = "renderer-profile")]
                            {
                                self.profile.shaped_runs =
                                    self.profile.shaped_runs.saturating_add(1);
                                self.profile.rendered_cells = self
                                    .profile
                                    .rendered_cells
                                    .saturating_add(end_col.saturating_sub(col) as u64);
                            }
                            col = end_col;
                            continue;
                        }
                        #[cfg(feature = "renderer-profile")]
                        {
                            self.profile.fallback_runs =
                                self.profile.fallback_runs.saturating_add(1);
                            self.profile.rendered_cells = self
                                .profile
                                .rendered_cells
                                .saturating_add(end_col.saturating_sub(col) as u64);
                        }
                        self.render_fallback_range(FallbackRangeTarget {
                            line,
                            start_col: col,
                            end_col,
                            row,
                            y,
                            pixels: &mut *pixels,
                            width,
                            height,
                            selection,
                            rect_selection,
                            blink_on,
                        });
                        col = end_col;
                        continue;
                    }
                }
            }

            #[cfg(feature = "renderer-profile")]
            {
                self.profile.rendered_cells = self
                    .profile
                    .rendered_cells
                    .saturating_add(cell.display_width().clamp(1, 2) as u64);
            }

            self.render_cell(
                cell,
                CellRenderTarget {
                    pixels: &mut *pixels,
                    width,
                    height,
                    x,
                    y,
                    selected,
                    blink_on,
                },
            );
            col = col.saturating_add(cell.display_width().clamp(1, 2));
        }
    }

    pub(super) fn render_fallback_range(&mut self, target: FallbackRangeTarget<'_>) {
        let FallbackRangeTarget {
            line,
            start_col,
            end_col,
            row,
            y,
            pixels,
            width,
            height,
            selection,
            rect_selection,
            blink_on,
        } = target;
        let mut col = start_col;
        while col < end_col {
            let Some(cell) = line.get(col) else {
                break;
            };
            if cell.wide_dummy {
                col = col.saturating_add(1);
                continue;
            }
            let x = config::BORDER_PX.saturating_add(col.saturating_mul(self.cell_width));
            if x >= width {
                break;
            }
            self.render_cell(
                cell,
                CellRenderTarget {
                    pixels: &mut *pixels,
                    width,
                    height,
                    x,
                    y,
                    selected: cell_is_selected(selection, rect_selection, row, col, cell),
                    blink_on,
                },
            );
            col = col.saturating_add(cell.display_width().clamp(1, 2));
        }
    }

    pub(super) fn render_shaped_run(&mut self, target: ShapedRunTarget<'_>) -> bool {
        let ShapedRunTarget {
            line,
            start_col,
            end_col,
            text,
            y,
            pixels,
            width,
            height,
            selected,
        } = target;
        let Some(first) = line.get(start_col) else {
            return false;
        };
        let style = first.style;
        let cell_width = self.cell_width;
        let cell_height = self.cell_height;
        let baseline_offset = self.baseline_offset;
        let x = config::BORDER_PX.saturating_add(start_col.saturating_mul(cell_width));
        let run_columns = end_col.saturating_sub(start_col);
        let span = run_columns.saturating_mul(cell_width);

        if span == 0 || x >= width || y >= height {
            return false;
        }

        let (foreground, background) = self.resolve_style(style);
        let foreground = if selected {
            Rgb::new(0xf5, 0xf7, 0xfa)
        } else {
            foreground
        };
        let background = if selected {
            Rgb::new(0x3b, 0x5b, 0x7a)
        } else {
            background
        };

        draw_rect(pixels, width, height, x, y, span, cell_height, background);

        let bounds = GlyphBounds {
            x,
            y,
            width: span,
            height: cell_height,
        };
        let rendered = self.draw_shaped_run(
            text,
            ShapedRenderTarget {
                bounds,
                pixels: &mut *pixels,
                width,
                height,
                color: foreground,
                italic: style.italic,
                bold: style.bold,
                baseline_offset,
            },
        );
        if !rendered {
            return false;
        }

        let mut col = start_col;
        while col < end_col {
            let Some(cell) = line.get(col) else {
                break;
            };
            let cell_columns = cell.display_width().clamp(1, 2);
            let cell_x = config::BORDER_PX.saturating_add(col.saturating_mul(cell_width));
            let cell_span = cell_columns.saturating_mul(cell_width);
            let underline_color = style
                .underline_color
                .map(|c| self.resolve_color(c))
                .unwrap_or(foreground);

            draw_underline(
                pixels,
                width,
                height,
                GlyphBounds {
                    x: cell_x,
                    y,
                    width: cell_span,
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
                    cell_x,
                    y.saturating_add(1),
                    cell_span,
                    line_thickness(cell_height),
                    foreground,
                );
            }
            if style.strike {
                draw_rect(
                    pixels,
                    width,
                    height,
                    cell_x,
                    y.saturating_add(
                        (cell_height / 2).saturating_sub(line_thickness(cell_height) / 2),
                    ),
                    cell_span,
                    line_thickness(cell_height),
                    foreground,
                );
            }
            col = col.saturating_add(cell_columns);
        }
        true
    }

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

            if !special_rendered && !color_emoji_rendered {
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
                            let real_bold = style.bold && self.has_bold_glyph(cell.ch);
                            let glyph = if real_bold {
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
                            mark_x as isize,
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
        let border = config::BORDER_PX;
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
                let shaped = grapheme.chars().count() > 1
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
                            gx as isize,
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
