//! Row, fallback-range and shaped-run rendering.

use super::*;

impl Renderer {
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
        let border = self.border_px();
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
        let border = self.border_px();
        let y = border.saturating_add(row.saturating_mul(self.cell_height));
        let mut col = 0_usize;

        while col < limit {
            let Some(cell) = line.get(col) else {
                break;
            };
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
            let x = self
                .border_px()
                .saturating_add(col.saturating_mul(self.cell_width));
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
        let x = self
            .border_px()
            .saturating_add(start_col.saturating_mul(cell_width));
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
            let cell_x = self
                .border_px()
                .saturating_add(col.saturating_mul(cell_width));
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
}
