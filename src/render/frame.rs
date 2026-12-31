//! Whole-frame rendering and per-row damage hashing.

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

        let border = self.border_px();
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
            damage.push((y, y.saturating_add(self.cell_height).min(height)));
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
            damage.push((y, y.saturating_add(self.cell_height).min(height)));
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
            damage.push((y, y.saturating_add(self.cell_height).min(height)));
            let cursor = Rgb::new(config::CURSOR.0, config::CURSOR.1, config::CURSOR.2);

            let shape = self.focused.then(|| terminal.cursor_shape());
            match shape {
                // Unfocused: a hollow box, as in st, kitty and alacritty.
                None => {
                    let line = (self.scale().round() as usize).max(1);
                    let right = x.saturating_add(span.saturating_sub(line));
                    let bottom = y.saturating_add(self.cell_height.saturating_sub(line));
                    for (rx, ry, rw, rh) in [
                        (x, y, span, line),
                        (x, bottom, span, line),
                        (x, y, line, self.cell_height),
                        (right, y, line, self.cell_height),
                    ] {
                        draw_rect(pixels, width, height, rx, ry, rw, rh, cursor);
                    }
                }
                Some(CursorShape::Block) => {
                    draw_cursor_block(pixels, width, height, x, y, span, self.cell_height, cursor)
                }
                Some(CursorShape::Underline) => draw_rect(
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
                Some(CursorShape::Bar) => draw_rect(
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
            if self
                .profile
                .frames
                .is_multiple_of(PROFILE_REPORT_INTERVAL_FRAMES)
            {
                self.report_renderer_profile("interval");
            }
        }
        damage
    }
}
