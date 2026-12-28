//! Text printing: grapheme-cluster extension, combining marks, and the
//! basic cursor motions (CR/BS/tab/LF/RI) driven by the parser.

use super::*;

/// Zero-width UAX #9 formatting characters (ALM, LRM/RLM, LRE..RLO, isolates).
pub(super) fn is_bidi_format_control(ch: char) -> bool {
    matches!(
        ch as u32,
        0x061c | 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069
    )
}

impl Terminal {
    pub fn put_char(&mut self, ch: char) {
        // REP repeats the last graphic character received, including
        // zero-width combining scalars: `a` + U+0308 + REP repeats the
        // combining mark (stacking onto the a cell), not the base `a` in
        // new cells. Record every scalar here, before any early return.
        self.last_char = Some(ch);
        if self.printer.transparent {
            let mut buf = [0u8; 4];
            self.printer_push(ch.encode_utf8(&mut buf));
        }
        if self.try_extend_grapheme_scalar(ch) {
            return;
        }
        let requested_width = match UnicodeWidthChar::width(ch) {
            Some(0) => {
                self.put_combining_mark(ch);
                return;
            }
            Some(w) => w.clamp(1, 2),
            None => 1,
        };
        let cols = self.cols;
        let auto_wrap = self.modes.auto_wrap;
        let mut do_wrap = false;
        let width;
        {
            let screen = self.screen_mut();
            if auto_wrap && screen.wrap_pending {
                screen.wrap_pending = false;
                screen.col = 0;
                do_wrap = true;
            }
            width = if !auto_wrap && screen.col.saturating_add(requested_width) > cols {
                1
            } else {
                requested_width
            };
            if auto_wrap && !do_wrap && screen.col.saturating_add(width) > cols {
                screen.col = 0;
                do_wrap = true;
            }
        }
        if do_wrap {
            // The filled line now continues on the next row (for reflow).
            let filled_row = self.screen().row;
            if let Some(slot) = self.screen_mut().wrapped.get_mut(filled_row) {
                *slot = true;
            }
            self.linefeed();
        }

        let style = self.style;
        let insert_mode = self.modes.insert_mode;
        let screen = self.screen_mut();
        let row = screen.row;
        let col = screen.col.min(cols - 1);

        // FIX: clamp effective width to remaining columns so a width-2
        // character at the last column never creates an orphan lead cell
        // without its wide_dummy partner.
        let effective_width = width.min(cols.saturating_sub(col));

        if let Some(line) = screen.lines.get_mut(row) {
            let blank = Cell::new(' ', erase_style(style), false);
            if insert_mode && !do_wrap {
                // IRM: shift existing cells right by the printed width,
                // dropping whatever falls off the right edge (like ICH).
                let len = line.len().min(cols);
                let shift = effective_width.min(len.saturating_sub(col));
                if shift > 0 {
                    line[col..len].rotate_right(shift);
                    line[col..col + shift].fill(blank);
                    normalize_wide_cells(line, blank);
                }
            }
            let previous = line.get(col).copied();
            clear_wide_pair_at(line, col, blank);
            if effective_width == 2 && col + 1 < cols {
                clear_wide_pair_at(line, col + 1, blank);
            }
            if let Some(cell) = line.get_mut(col) {
                let rendered_ch = if effective_width < requested_width {
                    '\u{fffd}'
                } else {
                    ch
                };
                *cell = Cell::new(rendered_ch, style, false);
                if let Some(previous) = previous.as_ref() {
                    cell.copy_prefix_from(previous);
                }
            }
            if effective_width == 2 && col + 1 < cols {
                if let Some(cell) = line.get_mut(col + 1) {
                    *cell = Cell::new(' ', style, true);
                }
            }
        }

        if auto_wrap && col + effective_width >= cols {
            screen.col = cols - 1;
            screen.wrap_pending = true;
        } else {
            screen.col = (col + effective_width).min(cols - 1);
            screen.wrap_pending = false;
        }
    }

    /// Append a scalar when Unicode grapheme segmentation says it belongs to
    /// the previously printed cell. The temporary UTF-8 buffer is stack-backed,
    /// so this hot path performs no per-character heap allocation.
    fn try_extend_grapheme_scalar(&mut self, scalar: char) -> bool {
        // ASCII printable characters cannot extend the previous grapheme; this
        // keeps the overwhelmingly common ASCII output path allocation- and
        // segmentation-free.
        if scalar.is_ascii() {
            return false;
        }
        let auto_wrap = self.modes.auto_wrap;
        let cols = self.cols;
        // A stale wrap_pending flag must never override auto-wrap mode.
        let wrap_pending = self.screen().wrap_pending && auto_wrap;
        // At the left margin there is no preceding printed cell. Preserve the
        // dotted-circle behavior for leading combining/format scalars.
        if !wrap_pending && self.screen().col == 0 && UnicodeWidthChar::width(scalar) == Some(0) {
            return false;
        }

        let (row, col) = {
            let screen = self.screen();
            let wrap_pending = screen.wrap_pending && auto_wrap;
            let at_right_margin_without_wrap = !auto_wrap && screen.col == cols.saturating_sub(1);
            let mut col = if wrap_pending || at_right_margin_without_wrap {
                screen.col
            } else {
                screen.col.saturating_sub(1)
            };
            let Some(line) = screen.lines.get(screen.row) else {
                return false;
            };
            if line.get(col).is_some_and(|cell| cell.wide_dummy) {
                col = col.saturating_sub(1);
            }
            if line.get(col).is_none_or(|cell| cell.wide_dummy) {
                return false;
            }
            (screen.row, col)
        };

        let (bytes, len, old_width) = {
            let Some(cell) = self.screen().lines.get(row).and_then(|line| line.get(col)) else {
                return false;
            };
            let Some((bytes, len)) = cell.cluster_with_scalar(scalar) else {
                return false;
            };
            (bytes, len, cell.display_width())
        };

        let Ok(cluster) = std::str::from_utf8(&bytes[..len]) else {
            return false;
        };
        let requested_width = UnicodeWidthStr::width(cluster).clamp(1, 2);
        let mut new_width = old_width.max(requested_width);
        let fallback_style = self.style;
        let screen = self.screen_mut();
        let cursor_col = screen.col;
        let wrap_pending = screen.wrap_pending && auto_wrap;

        let can_expand = new_width > old_width
            && col.saturating_add(1) < cols
            && !wrap_pending
            && cursor_col == col.saturating_add(old_width);

        if new_width > old_width && !can_expand {
            // Do not steal an unrelated cell or create a wide glyph beyond the
            // right margin. Preserve the complete grapheme as a one-cell cluster.
            new_width = old_width;
        }

        {
            let Some(line) = screen.lines.get_mut(row) else {
                return false;
            };
            let style = line
                .get(col)
                .map(|cell| cell.style)
                .unwrap_or(fallback_style);
            if can_expand {
                clear_wide_pair_at(line, col + 1, Cell::new(' ', erase_style(style), false));
            }
            let Some(cell) = line.get_mut(col) else {
                return false;
            };
            if !cell.push_grapheme_scalar(scalar) {
                return false;
            }
            cell.width = new_width as u8;
            if can_expand {
                if let Some(dummy) = line.get_mut(col + 1) {
                    *dummy = Cell::new(' ', style, true);
                }
            }
        }

        if can_expand {
            if auto_wrap && col.saturating_add(new_width) >= cols {
                screen.col = cols.saturating_sub(1);
                screen.wrap_pending = true;
            } else {
                screen.col = col.saturating_add(new_width).min(cols.saturating_sub(1));
                screen.wrap_pending = false;
            }
        }
        true
    }

    fn put_combining_mark(&mut self, mark: char) {
        // UAX #9 format controls are zero-width and invisible: they never
        // produce a dotted circle and are kept in the cell's bidi prefix
        // (at the start of a row, before the first visible base scalar) or
        // in the preceding cell's tail (mid-row, where they logically sit).
        let bidi_control = is_bidi_format_control(mark);
        let auto_wrap = self.modes.auto_wrap;
        let cols = self.cols;
        let needs_dotted_circle = !bidi_control && {
            let screen = self.screen();
            !(screen.wrap_pending && auto_wrap) && screen.col == 0
        };
        if needs_dotted_circle {
            self.put_char('\u{25cc}');
            // The recursive call recorded the dotted circle; the last
            // graphic character received is still the combining mark.
            self.last_char = Some(mark);
        }
        let screen = self.screen_mut();
        let wrap_pending = screen.wrap_pending && auto_wrap;
        let row = screen.row;
        if bidi_control && !wrap_pending && screen.col == 0 {
            if let Some(cell) = screen.lines.get_mut(row).and_then(|line| line.get_mut(0)) {
                let _ = cell.push_prefix_scalar(mark);
            }
            return;
        }
        let at_right_margin_without_wrap = !auto_wrap && screen.col == cols.saturating_sub(1);
        let mut col = if wrap_pending || at_right_margin_without_wrap {
            screen.col
        } else {
            screen.col.saturating_sub(1)
        };
        if let Some(line) = screen.lines.get(row) {
            if line.get(col).map(|cell| cell.wide_dummy).unwrap_or(false) {
                col = col.saturating_sub(1);
            }
        }
        if let Some(cell) = screen.lines.get_mut(row).and_then(|line| line.get_mut(col)) {
            let _ = cell.push_grapheme_scalar(mark);
        }
    }

    pub fn carriage_return(&mut self) {
        let screen = self.screen_mut();
        screen.col = 0;
        screen.wrap_pending = false;
    }

    // FIX: replaced direct indexing `screen.lines[screen.row][screen.col]`
    // with safe `.get()` to prevent a potential panic if internal state is
    // ever inconsistent (e.g. after a resize race in a future refactor).
    pub fn backspace(&mut self) {
        let screen = self.screen_mut();
        screen.col = screen.col.saturating_sub(1);
        let is_wide_dummy = screen
            .lines
            .get(screen.row)
            .and_then(|line| line.get(screen.col))
            .map(|cell| cell.wide_dummy)
            .unwrap_or(false);
        if is_wide_dummy {
            screen.col = screen.col.saturating_sub(1);
        }
        screen.wrap_pending = false;
    }

    pub fn tab(&mut self) {
        let cols = self.cols;
        let screen = self.screen_mut();
        let next = (screen.col.saturating_add(1)..cols)
            .find(|&col| screen.tab_stops.get(col).copied().unwrap_or(false))
            .unwrap_or(cols - 1);
        screen.col = next;
        screen.wrap_pending = false;
    }

    pub fn back_tab(&mut self) {
        let screen = self.screen_mut();
        let previous = (0..screen.col)
            .rev()
            .find(|&col| screen.tab_stops.get(col).copied().unwrap_or(false))
            .unwrap_or(0);
        screen.col = previous;
        screen.wrap_pending = false;
    }

    pub fn set_tab_stop(&mut self) {
        let col = self.screen().col;
        if let Some(stop) = self.screen_mut().tab_stops.get_mut(col) {
            *stop = true;
        }
    }

    pub fn clear_tab_stops(&mut self, mode: u16) {
        let col = self.screen().col;
        let screen = self.screen_mut();
        match mode {
            0 => {
                if let Some(stop) = screen.tab_stops.get_mut(col) {
                    *stop = false;
                }
            }
            3 => screen.tab_stops.fill(false),
            _ => {}
        }
    }

    pub fn linefeed(&mut self) {
        if self.printer.auto {
            self.print_current_line();
        }
        let row = self.screen().row;
        let (top, bottom) = {
            let screen = self.screen();
            (screen.scroll_top, screen.scroll_bottom)
        };
        if row == bottom {
            self.scroll_up(top, bottom, 1);
        } else {
            let rows = self.rows;
            let screen = self.screen_mut();
            let new_row = (screen.row + 1).min(rows - 1);
            if new_row != screen.row {
                // Landing on a new row invalidates its old continuation
                // flag (same rule as cursor jumps): the next line written
                // there is not a wrap continuation of what was there before.
                if let Some(slot) = screen.wrapped.get_mut(new_row) {
                    *slot = false;
                }
            }
            screen.row = new_row;
        }
        self.screen_mut().wrap_pending = false;
    }

    pub fn reverse_index(&mut self) {
        let row = self.screen().row;
        let (top, bottom) = {
            let screen = self.screen();
            (screen.scroll_top, screen.scroll_bottom)
        };
        if row == top {
            self.scroll_down(top, bottom, 1);
        } else {
            let screen = self.screen_mut();
            let new_row = screen.row.saturating_sub(1);
            if new_row != screen.row {
                if let Some(slot) = screen.wrapped.get_mut(new_row) {
                    *slot = false;
                }
            }
            screen.row = new_row;
        }
        self.screen_mut().wrap_pending = false;
    }
}
