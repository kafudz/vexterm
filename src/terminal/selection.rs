//! Text selection extraction (linear and rectangular) and word bounds.

use super::*;

/// A linear text selection in viewport-relative (column, row) coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (usize, usize),
    pub active: (usize, usize),
}

impl Selection {
    pub const fn new(anchor: (usize, usize), active: (usize, usize)) -> Self {
        Self { anchor, active }
    }

    /// Returns normalized inclusive bounds as ((start_row, start_col), (end_row, end_col)).
    pub fn bounds(self) -> ((usize, usize), (usize, usize)) {
        let anchor = (self.anchor.1, self.anchor.0);
        let active = (self.active.1, self.active.0);
        if anchor <= active {
            (anchor, active)
        } else {
            (active, anchor)
        }
    }

    pub fn contains(self, row: usize, col: usize) -> bool {
        let (start, end) = self.bounds();
        let point = (row, col);
        point >= (start.0, start.1) && point <= (end.0, end.1)
    }
}

impl Terminal {
    /// Extracts selected text from the currently displayed viewport.
    /// Wide-character continuation cells are omitted and inter-row trailing
    /// blanks are trimmed, matching common terminal selection behavior.
    pub fn selection_text(&self, selection: Selection) -> String {
        let (start, end) = selection.bounds();
        self.selection_text_range((start.1, start.0 as isize), (end.1, end.0 as isize))
    }

    /// Inclusive `(min_row, max_row)` viewport-relative rows that address
    /// real lines (history + screen, or just the screen on the alternate
    /// buffer). Selection endpoints come from pointer coordinates and are
    /// normally clamped already; clamping here too keeps the extraction
    /// loops bounded for any caller-supplied row, including extremes.
    fn display_row_bounds(&self) -> (isize, isize) {
        if self.use_alternate {
            return (0, self.rows.saturating_sub(1) as isize);
        }
        let base = self.history.len() as isize - self.view_offset as isize;
        let min_row = base.saturating_neg();
        let max_row = (self.history.len() + self.rows) as isize - 1 - base;
        (min_row, max_row)
    }

    /// Extracts selected text between two `(column, viewport row)` endpoints.
    /// Rows may lie outside the visible viewport, so a selection that grew
    /// while drag-scrolling is copied in full rather than being clipped to the
    /// current screen.
    pub fn selection_text_range(&self, start: (usize, isize), end: (usize, isize)) -> String {
        let (start, end) = if (start.1, start.0) <= (end.1, end.0) {
            (start, end)
        } else {
            (end, start)
        };
        let (min_row, max_row) = self.display_row_bounds();
        let start_row = start.1.clamp(min_row, max_row);
        let end_row = end.1.clamp(min_row, max_row);
        let start_col = start.0.min(self.cols.saturating_sub(1));
        let end_col = end.0.min(self.cols.saturating_sub(1));
        let mut output = String::new();
        let mut wrote_line = false;
        let mut row = start_row;

        while row <= end_row {
            let Some(line) = self.display_line_at(row) else {
                row = row.saturating_add(1);
                continue;
            };
            let mut first = if row == start_row { start_col } else { 0 };
            let last = if row == end_row {
                end_col
            } else {
                self.cols - 1
            };

            if line.get(first).map(|cell| cell.wide_dummy).unwrap_or(false) {
                first = first.saturating_sub(1);
            }

            let mut row_text = String::new();
            if first <= last {
                for col in first..=last {
                    if let Some(cell) = line.get(col) {
                        if !cell.wide_dummy {
                            row_text.push(cell.ch);
                            row_text.extend(cell.combining_marks().iter().copied());
                        }
                    }
                }
                if row < end_row || (start_col == 0 && end_col == self.cols.saturating_sub(1)) {
                    while row_text.ends_with(' ') {
                        row_text.pop();
                    }
                }
            }
            if wrote_line {
                output.push('\n');
            }
            output.push_str(&row_text);
            wrote_line = true;
            row = row.saturating_add(1);
        }
        output
    }

    /// Extracts a rectangular (block) selection between two `(column,
    /// viewport row)` corners: every row between the corners contributes the
    /// same column slice, joined by newlines. Rows may lie outside the
    /// visible viewport (drag-scroll), wide-character continuation cells are
    /// omitted, and trailing blanks on each row are trimmed.
    pub fn selection_text_rect(&self, start: (usize, isize), end: (usize, isize)) -> String {
        let max_col = self.cols.saturating_sub(1);
        let lo_col = start.0.min(end.0).min(max_col);
        let hi_col = start.0.max(end.0).min(max_col);
        let (min_row, max_row) = self.display_row_bounds();
        let lo_row = start.1.min(end.1).clamp(min_row, max_row);
        let hi_row = start.1.max(end.1).clamp(min_row, max_row);
        let mut output = String::new();
        let mut wrote_line = false;
        let mut row = lo_row;
        loop {
            if let Some(line) = self.display_line_at(row) {
                let mut first = lo_col;
                if line.get(first).map(|cell| cell.wide_dummy).unwrap_or(false) {
                    first = first.saturating_sub(1);
                }
                let mut row_text = String::new();
                if first <= hi_col {
                    for col in first..=hi_col {
                        if let Some(cell) = line.get(col) {
                            if !cell.wide_dummy {
                                row_text.push(cell.ch);
                                row_text.extend(cell.combining_marks().iter().copied());
                            }
                        }
                    }
                    while row_text.ends_with(' ') {
                        row_text.pop();
                    }
                }
                if wrote_line {
                    output.push('\n');
                }
                output.push_str(&row_text);
                wrote_line = true;
            }
            if row == hi_row {
                break;
            }
            row = row.saturating_add(1);
        }
        output
    }

    /// Returns the inclusive word-like run containing a viewport cell.
    /// Characters in the configured word delimiters form their own run;
    /// alphanumeric/underscore, whitespace, and other punctuation runs are
    /// distinct classes.
    pub fn word_bounds(&self, point: (usize, usize)) -> ((usize, usize), (usize, usize)) {
        let (start, end) = self.word_bounds_at((point.0, point.1 as isize));
        ((start.0, start.1 as usize), (end.0, end.1 as usize))
    }

    /// Extended form of `word_bounds` used by drag-scroll selections. The row
    /// may lie outside the visible viewport.
    pub fn word_bounds_at(&self, point: (usize, isize)) -> ((usize, isize), (usize, isize)) {
        self.word_bounds_at_with(point, word_delimiters())
    }

    pub(super) fn word_bounds_at_with(
        &self,
        point: (usize, isize),
        delimiters: &str,
    ) -> ((usize, isize), (usize, isize)) {
        let row = point.1;
        let mut col = point.0.min(self.cols.saturating_sub(1));
        let Some(line) = self.display_line_at(row) else {
            return ((col, row), (col, row));
        };
        if line.get(col).map(|cell| cell.wide_dummy).unwrap_or(false) {
            col = col.saturating_sub(1);
        }
        let class = word_class_with(line.get(col).map(|cell| cell.ch).unwrap_or(' '), delimiters);
        let mut first = col;
        let mut last = col;

        while first > 0 && word_class_at(line, first - 1, delimiters) == class {
            first -= 1;
            if line.get(first).map(|cell| cell.wide_dummy).unwrap_or(false) {
                first = first.saturating_sub(1);
            }
        }
        while last + 1 < self.cols && word_class_at(line, last + 1, delimiters) == class {
            last += 1;
            if line.get(last).map(|cell| cell.wide_dummy).unwrap_or(false)
                && last + 1 < self.cols
                && line
                    .get(last + 1)
                    .map(|cell| cell.wide_dummy)
                    .unwrap_or(false)
            {
                last += 1;
            }
        }
        ((first, row), (last, row))
    }
}

pub(super) fn word_class_with(ch: char, delimiters: &str) -> u8 {
    if delimiters.contains(ch) {
        3
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else if ch.is_whitespace() {
        0
    } else {
        2
    }
}

pub(super) fn word_class_at(line: &[Cell], col: usize, delimiters: &str) -> u8 {
    let Some(cell) = line.get(col) else {
        return 0;
    };
    if cell.wide_dummy {
        line.get(col.saturating_sub(1))
            .map(|previous| word_class_with(previous.ch, delimiters))
            .unwrap_or(0)
    } else {
        word_class_with(cell.ch, delimiters)
    }
}

/// Effective word delimiters: `VEXTERM_WORD_DELIMITERS`  when set (an empty
/// value disables delimiter handling), else `config::WORD_DELIMITERS`.
/// Cached for the process lifetime, like the colour overrides.
pub(super) fn word_delimiters() -> &'static str {
    static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        config::env_first(&["VEXTERM_WORD_DELIMITERS"])
            .unwrap_or_else(|| config::WORD_DELIMITERS.to_owned())
    })
}
