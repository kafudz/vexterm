//! Screen storage: cells, grapheme tails, wide-pair repair and line erasure.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
    pub wide_dummy: bool,
    pub(super) width: u8,
    pub(super) cluster_tail: [char; MAX_COMBINING_MARKS_PER_CELL],
    pub(super) cluster_len: u8,
    /// Number of leading scalars in `cluster_tail` that are UAX #9 format
    /// controls emitted before this cell's base scalar (zero-width).
    pub(super) prefix_len: u8,
}

impl Cell {
    pub fn new(ch: char, style: Style, wide_dummy: bool) -> Self {
        let width = if wide_dummy {
            0
        } else {
            UnicodeWidthChar::width(ch).unwrap_or(1).clamp(1, 2) as u8
        };
        Self {
            ch,
            style,
            wide_dummy,
            width,
            cluster_tail: ['\0'; MAX_COMBINING_MARKS_PER_CELL],
            cluster_len: 0,
            prefix_len: 0,
        }
    }

    pub fn blank() -> Self {
        Self::new(
            ' ',
            Style {
                fg: Color::DefaultFg,
                bg: Color::DefaultBg,
                underline_color: None,
                bold: false,
                faint: false,
                italic: false,
                underline: UnderlineStyle::None,
                overline: false,
                blink: false,
                reverse: false,
                invisible: false,
                strike: false,
            },
            false,
        )
    }

    /// Display width is stored on the lead cell so variation selectors and
    /// emoji presentation sequences can widen a grapheme after its base scalar.
    pub fn display_width(&self) -> usize {
        if self.wide_dummy {
            0
        } else {
            usize::from(self.width).clamp(1, 2)
        }
    }

    /// Scalars following the grapheme's base, kept inline and bounded.
    pub fn grapheme_tail(&self) -> &[char] {
        let len = usize::from(self.cluster_len).min(MAX_COMBINING_MARKS_PER_CELL);
        let start = usize::from(self.prefix_len).min(len);
        &self.cluster_tail[start..len]
    }

    /// Leading UAX #9 format controls emitted before this cell's base scalar.
    /// They sit in the same inline storage but are hidden from shaping/drawing.
    pub fn bidi_prefix(&self) -> &[char] {
        let end = usize::from(self.prefix_len).min(MAX_COMBINING_MARKS_PER_CELL);
        &self.cluster_tail[..end]
    }

    /// Compatibility accessor retained for existing consumers and tests.
    pub fn combining_marks(&self) -> &[char] {
        self.grapheme_tail()
    }

    pub(super) fn push_grapheme_scalar(&mut self, scalar: char) -> bool {
        let index = usize::from(self.cluster_len);
        if index >= MAX_COMBINING_MARKS_PER_CELL || usize::from(self.prefix_len) > index {
            return false;
        }
        self.cluster_tail[index] = scalar;
        self.cluster_len += 1;
        true
    }

    /// Insert a zero-width UAX #9 control before this cell's base scalar.
    /// Existing grapheme-tail scalars are shifted right to keep the prefix
    /// region contiguous.
    pub(super) fn push_prefix_scalar(&mut self, scalar: char) -> bool {
        let boundary = usize::from(self.prefix_len);
        let len = usize::from(self.cluster_len);
        if len >= MAX_COMBINING_MARKS_PER_CELL || boundary > len {
            return false;
        }
        let mut index = len;
        while index > boundary {
            self.cluster_tail[index] = self.cluster_tail[index - 1];
            index -= 1;
        }
        self.cluster_tail[boundary] = scalar;
        self.prefix_len += 1;
        self.cluster_len += 1;
        true
    }

    /// Carry the leading bidi controls of an overwritten cell onto the new
    /// cell written at the same column (so a control emitted at the start of
    /// a line survives printing the first visible character there).
    pub(super) fn copy_prefix_from(&mut self, other: &Cell) {
        let len = usize::from(other.prefix_len).min(MAX_COMBINING_MARKS_PER_CELL);
        self.cluster_tail[..len].copy_from_slice(&other.cluster_tail[..len]);
        self.prefix_len = len as u8;
        self.cluster_len = len as u8;
    }

    pub(super) fn cluster_with_scalar(
        &self,
        scalar: char,
    ) -> Option<([u8; MAX_GRAPHEME_UTF8_BYTES], usize)> {
        if usize::from(self.cluster_len) >= MAX_COMBINING_MARKS_PER_CELL {
            return None;
        }
        let mut bytes = [0_u8; MAX_GRAPHEME_UTF8_BYTES];
        let mut len = 0_usize;
        if !append_utf8_scalar(&mut bytes, &mut len, self.ch) {
            return None;
        }
        for &part in self.grapheme_tail() {
            if !append_utf8_scalar(&mut bytes, &mut len, part) {
                return None;
            }
        }
        if !append_utf8_scalar(&mut bytes, &mut len, scalar) {
            return None;
        }
        let text = std::str::from_utf8(&bytes[..len]).ok()?;
        (text.graphemes(true).count() == 1).then_some((bytes, len))
    }
}

pub(super) fn append_utf8_scalar(
    output: &mut [u8; MAX_GRAPHEME_UTF8_BYTES],
    len: &mut usize,
    scalar: char,
) -> bool {
    let mut encoded = [0_u8; 4];
    let bytes = scalar.encode_utf8(&mut encoded).as_bytes();
    let Some(end) = len.checked_add(bytes.len()) else {
        return false;
    };
    if end > output.len() {
        return false;
    }
    output[*len..end].copy_from_slice(bytes);
    *len = end;
    true
}

/// One scrollback line with its reflow wrap flag attached — a single
/// structure instead of parallel history/flag deques that can desync.
#[derive(Clone, Debug)]
pub(super) struct HistoryLine {
    pub(super) cells: Vec<Cell>,
    pub(super) wrapped: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Screen {
    pub(super) lines: Vec<Vec<Cell>>,
    pub(super) col: usize,
    pub(super) row: usize,
    pub(super) saved_col: usize,
    pub(super) saved_row: usize,
    pub(super) scroll_top: usize,
    pub(super) scroll_bottom: usize,
    pub(super) wrap_pending: bool,
    pub(super) tab_stops: Vec<bool>,
    /// Per line: this line was autowrapped into the next one. Used to
    /// reflow logical lines on resize instead of truncating them.
    pub(super) wrapped: Vec<bool>,
}

impl Screen {
    pub(super) fn new(cols: usize, rows: usize) -> Self {
        let mut tab_stops = vec![false; cols];
        for col in (config::TAB_WIDTH..cols).step_by(config::TAB_WIDTH) {
            tab_stops[col] = true;
        }
        Self {
            lines: vec![vec![Cell::blank(); cols]; rows],
            col: 0,
            row: 0,
            saved_col: 0,
            saved_row: 0,
            scroll_top: 0,
            scroll_bottom: rows.saturating_sub(1),
            wrap_pending: false,
            tab_stops,
            wrapped: vec![false; rows],
        }
    }

    /// Plain truncate/pad resize (alternate screen): full-screen apps
    /// redraw on SIGWINCH, so reflowing them is unnecessary.
    pub(super) fn resize_truncate(&mut self, cols: usize, rows: usize) {
        for line in &mut self.lines {
            line.resize(cols, Cell::blank());
            normalize_wide_cells(line, Cell::blank());
        }
        self.lines.truncate(rows);
        self.wrapped.truncate(rows);
        while self.lines.len() < rows {
            self.lines.push(vec![Cell::blank(); cols]);
            self.wrapped.push(false);
        }
        self.finish_resize(cols, rows);
    }

    pub(super) fn finish_resize(&mut self, cols: usize, rows: usize) {
        let old_tab_len = self.tab_stops.len();
        self.tab_stops.resize(cols, false);
        for (col, stop) in self.tab_stops.iter_mut().enumerate().skip(old_tab_len) {
            if col > 0 && col % config::TAB_WIDTH == 0 {
                *stop = true;
            }
        }
        self.scroll_top = 0;
        self.scroll_bottom = rows.saturating_sub(1);
        self.wrap_pending = false;
        // The alternate screen is truncated, not reflowed, so a shrink can
        // leave the cursor outside the new grid.
        self.row = self.row.min(rows.saturating_sub(1));
        self.col = self.col.min(cols.saturating_sub(1));
        self.saved_row = self.saved_row.min(rows.saturating_sub(1));
        self.saved_col = self.saved_col.min(cols.saturating_sub(1));
    }
}

/// Core reflow over a combined line buffer (scrollback + screen): joins
/// autowrapped lines into logical lines, trims default-styled padding,
/// re-wraps at `cols` (never splitting a wide glyph), remaps the cursor
/// and saved cursor (given in buffer coordinates, with wrap-pending as a
/// third component), then keeps the last `max_rows` lines as the screen
/// portion. Returns `(kept_lines, kept_wrapped, cursor, saved, drained)`
/// where `drained` is the overflow prefix (line + wrapped flag pairs)
/// above the kept window, oldest first. Trailing all-blank lines beyond
/// `max_rows` are dropped instead of draining.
pub(super) type ReflowResult = (
    Vec<Vec<Cell>>,
    Vec<bool>,
    Option<(usize, usize)>,
    Option<(usize, usize)>,
    Vec<(Vec<Cell>, bool)>,
);

pub(super) fn reflow_buffer(
    lines: Vec<Vec<Cell>>,
    wrapped: Vec<bool>,
    cols: usize,
    max_rows: usize,
    cursor: Option<(usize, usize, bool)>,
    saved: Option<(usize, usize)>,
) -> ReflowResult {
    let max_rows = max_rows.max(1);
    let blank = Cell::blank();
    // Fast path: width unchanged (height-only resize). Every line already
    // has exactly `cols` cells by invariant, so reflow is the identity —
    // just re-split the buffer at the new height instead of walking and
    // re-wrapping potentially 10k lines of scrollback on every drag tick.
    if lines.first().is_some_and(|line| line.len() == cols)
        && lines.iter().all(|line| line.len() == cols)
    {
        let overflow = lines.len().saturating_sub(max_rows);
        let flags = wrapped;
        let mut iter = lines.into_iter().zip(flags);
        let drained: Vec<(Vec<Cell>, bool)> = iter.by_ref().take(overflow).collect();
        let mut kept_lines: Vec<Vec<Cell>> = Vec::with_capacity(max_rows);
        let mut kept_wrapped: Vec<bool> = Vec::with_capacity(max_rows);
        for (line, flag) in iter {
            kept_lines.push(line);
            kept_wrapped.push(flag);
        }
        while kept_lines.len() < max_rows {
            kept_lines.push(vec![blank; cols]);
            kept_wrapped.push(false);
        }
        let remap = |pos: Option<(usize, usize)>| -> Option<(usize, usize)> {
            pos.map(|(row, col)| {
                (
                    row.saturating_sub(overflow),
                    col.min(cols.saturating_sub(1)),
                )
            })
        };
        let cursor2 = cursor.map(|(row, col, _pending)| (row, col));
        return (
            kept_lines,
            kept_wrapped,
            remap(cursor2),
            remap(saved),
            drained,
        );
    }
    let mut logical_lines: Vec<Vec<Cell>> = Vec::new();
    let mut cursor_logical: Option<(usize, usize)> = None;
    let mut saved_logical: Option<(usize, usize)> = None;
    {
        let mut current: Vec<Cell> = Vec::new();
        let mut logical_idx = 0usize;
        let mut offset = 0usize; // non-dummy cells in `current` so far
        for (r, line) in lines.iter().enumerate() {
            // Drop a padding blank at the end of the previous segment when
            // this segment starts with a wide char: that blank was inserted
            // by an earlier rewrap to fill the row, not real content, and
            // keeping it would turn it into a spurious space on rejoin.
            if r > 0 && wrapped.get(r - 1).copied().unwrap_or(false) {
                let starts_wide = line
                    .iter()
                    .find(|c| !c.wide_dummy)
                    .is_some_and(|c| c.display_width() > 1);
                if starts_wide && current.last().is_some_and(|c| c.ch == ' ' && !c.wide_dummy) {
                    current.pop();
                    offset = offset.saturating_sub(1);
                }
            }
            let non_dummy_before = |upto: usize| {
                line[..upto.min(line.len())]
                    .iter()
                    .filter(|c| !c.wide_dummy)
                    .count()
            };
            if let Some((cr, cc, pending)) = cursor {
                if r == cr {
                    cursor_logical = Some((
                        logical_idx,
                        offset + non_dummy_before(cc) + usize::from(pending),
                    ));
                }
            }
            if let Some((sr, sc)) = saved {
                if r == sr {
                    saved_logical = Some((logical_idx, offset + non_dummy_before(sc)));
                }
            }
            current.extend_from_slice(line);
            offset += line.iter().filter(|c| !c.wide_dummy).count();
            let wraps = wrapped.get(r).copied().unwrap_or(false);
            if !wraps {
                logical_lines.push(std::mem::take(&mut current));
                logical_idx += 1;
                offset = 0;
            }
        }
        if !current.is_empty() {
            logical_lines.push(current);
        }
    }
    let mut new_lines: Vec<Vec<Cell>> = Vec::new();
    let mut new_wrapped: Vec<bool> = Vec::new();
    let mut new_cursor: Option<(usize, usize)> = None;
    let mut new_saved: Option<(usize, usize)> = None;
    for (li, mut logical) in logical_lines.into_iter().enumerate() {
        // Trim only default-styled padding blanks: spaces carrying a
        // background/attribute are content and must survive the resize.
        while logical.last().is_some_and(|cell| {
            cell.ch == ' ' && !cell.wide_dummy && cell.style == Style::default()
        }) {
            logical.pop();
        }
        let total_cells = logical.iter().filter(|c| !c.wide_dummy).count();
        let mut cur: Vec<Cell> = Vec::new();
        let mut placed = 0usize;
        for cell in logical {
            if cell.wide_dummy {
                cur.push(cell);
                continue;
            }
            let width = cell.display_width().clamp(1, 2);
            if cur.len() + width > cols {
                while cur.len() < cols {
                    cur.push(Cell::new(' ', erase_style(cell.style), false));
                }
                new_lines.push(std::mem::take(&mut cur));
                new_wrapped.push(true);
            }
            if cursor_logical == Some((li, placed)) {
                new_cursor = Some((new_lines.len(), cur.len()));
            }
            if saved_logical == Some((li, placed)) {
                new_saved = Some((new_lines.len(), cur.len()));
            }
            cur.push(cell);
            placed += 1;
        }
        if cursor_logical.is_some_and(|(l, off)| l == li && off >= total_cells) {
            let col = cur.len().min(cols.saturating_sub(1));
            new_cursor = Some((new_lines.len(), col));
        }
        if saved_logical.is_some_and(|(l, off)| l == li && off >= total_cells) {
            let col = cur.len().min(cols.saturating_sub(1));
            new_saved = Some((new_lines.len(), col));
        }
        while cur.len() < cols {
            cur.push(blank);
        }
        new_lines.push(cur);
        new_wrapped.push(false);
    }
    // Trailing all-blank lines are expendable padding: drop them before
    // considering overflow, so unwrapped bottom rows don't push real
    // content off the top when a line rewraps taller. Never drop a row at
    // or above the cursor or saved cursor: if the cursor sits on a blank
    // row below the text (e.g. after a final newline), dropping that row
    // clamps the cursor onto the last text row and the next character
    // overwrites real output. Rows below the lowest referenced row are
    // the only expendable ones.
    // Only the live cursor's row is an editing position that must stay
    // in the kept window. The saved cursor is a restore target, not an
    // active position: forcing its row into the window would pin stale
    // top rows on screen. It is simply remapped (and clamped if it
    // scrolled into history).
    let last_referenced = new_cursor.map(|(r, _)| r);
    while new_lines.len() > max_rows
        && last_referenced.is_none_or(|ref_row| new_lines.len() - 1 > ref_row)
        && new_lines
            .last()
            .is_some_and(|line| line.iter().all(|c| c.ch == ' ' && !c.wide_dummy))
    {
        new_lines.pop();
        new_wrapped.pop();
    }
    // The kept window ends at the lowest row that must stay on screen:
    // the last row holding content, or the cursor row if it is below
    // all content (blank row after a final newline). When reflowed
    // content is taller than the screen, older rows scroll into history
    // instead of the cursor being clamped onto the last text row (which
    // would make the next keystroke overwrite real output). Rows below
    // the window end fall outside it and drain after the prefix,
    // preserving overall buffer order.
    let last_content_row = new_lines
        .iter()
        .rposition(|line| line.iter().any(|c| c.ch != ' ' || c.wide_dummy));
    let window_end = match (last_content_row, last_referenced) {
        (Some(content), Some(cursor)) => (content + 1).max(cursor + 1),
        (Some(content), None) => content + 1,
        (None, Some(cursor)) => cursor + 1,
        (None, None) => new_lines.len().saturating_sub(max_rows),
    };
    let overflow: usize = match last_referenced {
        Some(_) => window_end.saturating_sub(max_rows).min(new_lines.len()),
        None => new_lines.len().saturating_sub(max_rows),
    };
    let keep_end = window_end.min(new_lines.len());
    let mut drained: Vec<(Vec<Cell>, bool)> = if overflow > 0 {
        let flags: Vec<bool> = new_wrapped.drain(..overflow).collect();
        new_lines.drain(..overflow).zip(flags).collect()
    } else {
        Vec::new()
    };
    let tail_from = keep_end.saturating_sub(overflow);
    if new_lines.len() > tail_from {
        let tail_flags: Vec<bool> = new_wrapped.drain(tail_from..).collect();
        let tail: Vec<(Vec<Cell>, bool)> = new_lines.drain(tail_from..).zip(tail_flags).collect();
        // All-blank tail rows are expendable padding (e.g. the unwritten
        // bottom rows of a taller screen): drop them instead of draining
        // to history, where the next combined reflow would resurrect
        // them above the real content and shift everything down.
        for (line, flag) in tail {
            if line.iter().any(|c| c.ch != ' ' || c.wide_dummy) {
                drained.push((line, flag));
            }
        }
    }
    while new_lines.len() < max_rows {
        new_lines.push(vec![blank; cols]);
        new_wrapped.push(false);
    }
    // No row clamp: the window ends at the cursor row by construction,
    // so `row - overflow` is already in range for the cursor. The saved
    // cursor may legitimately land at or above the window top after
    // scrolling; it is clamped by the caller on restore paths that need
    // screen coordinates.
    let remap = |pos: Option<(usize, usize)>| -> Option<(usize, usize)> {
        pos.map(|(row, col)| {
            (
                row.saturating_sub(overflow),
                col.min(cols.saturating_sub(1)),
            )
        })
    };
    (
        new_lines,
        new_wrapped,
        remap(new_cursor),
        remap(new_saved),
        drained,
    )
}

/// Style used for cells created by erase/delete/insert/scroll operations.
/// Like xterm and st, only the background colour is inherited (BCE); text
/// attributes such as underline, strike, overline, reverse, blink and
/// invisible must never leak onto blank cells, otherwise erased text leaves
/// stray lines or solid blocks behind.
pub(super) fn erase_style(current: Style) -> Style {
    Style {
        bg: current.bg,
        ..Style::default()
    }
}

/// Clears both halves of a wide-character pair that overlaps `col`.
/// This local operation keeps the hot character-write path O(1).
pub(super) fn clear_wide_pair_at(line: &mut [Cell], col: usize, blank: Cell) {
    if col >= line.len() {
        return;
    }
    if line[col].wide_dummy {
        let has_lead = col > 0 && !line[col - 1].wide_dummy && line[col - 1].display_width() > 1;
        line[col] = blank;
        if has_lead {
            line[col - 1] = blank;
        }
    } else if line[col].display_width() > 1 {
        line[col] = blank;
        if col + 1 < line.len() && line[col + 1].wide_dummy {
            line[col + 1] = blank;
        }
    }
}

/// Repairs split wide-character pairs after bulk edits, erases, or resizes.
/// A wide lead cell and its dummy continuation must always remain adjacent.
pub(super) fn normalize_wide_cells(line: &mut [Cell], blank: Cell) {
    let mut col = 0;
    while col < line.len() {
        if line[col].wide_dummy {
            let has_lead =
                col > 0 && !line[col - 1].wide_dummy && line[col - 1].display_width() > 1;
            if !has_lead {
                line[col] = blank;
            }
            col += 1;
            continue;
        }

        let is_wide = line[col].display_width() > 1;
        if is_wide {
            if col + 1 < line.len() && line[col + 1].wide_dummy {
                col += 2;
            } else {
                line[col] = blank;
                col += 1;
            }
        } else {
            col += 1;
        }
    }
}

/// Repairs wide pairs split by blanking `start..end`. Only the two boundaries
/// can be affected, so this is O(1) instead of a whole-line rescan.
pub(super) fn repair_wide_edges(line: &mut [Cell], start: usize, end: usize, blank: Cell) {
    // Left edge: a lead cell just before `start` lost its dummy.
    if start > 0 && start < line.len() {
        let prev = &line[start - 1];
        if !prev.wide_dummy && prev.display_width() > 1 && !line[start].wide_dummy {
            line[start - 1] = blank;
        }
    }
    // Right edge: a dummy at `end` lost its lead.
    if end < line.len() && line[end].wide_dummy {
        let has_lead = end > 0 && !line[end - 1].wide_dummy && line[end - 1].display_width() > 1;
        if !has_lead {
            line[end] = blank;
        }
    }
}
