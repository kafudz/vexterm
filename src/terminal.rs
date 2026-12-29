use std::collections::VecDeque;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::config;

mod csi;
mod osc;
mod print;
mod screen;
mod selection;
mod sgr;

#[doc(hidden)]
pub use csi::decode_sixel;

pub use screen::*;
pub use selection::*;
pub use sgr::*;

pub const MAX_COMBINING_MARKS_PER_CELL: usize = config::MAX_GRAPHEME_EXTENSIONS_PER_CELL;
const MAX_GRAPHEME_UTF8_BYTES: usize = (1 + MAX_COMBINING_MARKS_PER_CELL) * 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// Xterm mouse tracking modes supported by the terminal frontend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseTracking {
    #[default]
    Disabled,
    X10,
    Normal,
    ButtonEvent,
    AnyEvent,
}

/// Clipboard selection addressed by OSC 52.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardSelection {
    Clipboard,
    Primary,
}

/// Window operations requested by a child through `CSI … t`, serviced by
/// the app (which owns the window). Reports are answered through the PTY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowRequest {
    /// `CSI 8;rows;cols t`: resize the text area to rows×cols characters.
    ResizeChars { rows: u16, cols: u16 },
    /// `CSI 4;height;width t`: resize the window to height×width pixels.
    ResizePixels { height: u32, width: u32 },
    /// `CSI 11 t`: report window state.
    ReportState,
    /// `CSI 13 t`: report window position.
    ReportPosition,
    /// `CSI 14 t`: report text-area size in pixels.
    ReportSizePixels,
    /// `CSI 18 t`: report text-area size in characters.
    ReportSizeChars,
    /// `CSI 19 t`: report character size including decorations.
    ReportSizeCharsWithDecorations,
}

/// A decoded sixel image anchored at a viewport cell. Pixels are straight
/// RGBA, row-major; the renderer blits them 1:1 at the anchor cell.
#[derive(Clone, Debug)]
pub struct SixelImage {
    pub pixels: Vec<[u8; 4]>,
    pub width: usize,
    pub height: usize,
    pub col: usize,
    pub row: usize,
}

/// Bounded clipboard work requested by a child process through OSC 52.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardRequest {
    Set {
        selection: ClipboardSelection,
        text: String,
    },
    Get {
        selection: ClipboardSelection,
    },
}

#[derive(Clone, Debug)]
pub struct Terminal {
    cols: usize,
    rows: usize,
    primary: Screen,
    alternate: Option<Screen>,
    use_alternate: bool,
    history: VecDeque<HistoryLine>,
    style: Style,
    saved_style: Style,
    saved_auto_wrap: bool,
    saved_origin_mode: bool,
    title: String,
    cursor_visible: bool,
    cursor_shape: CursorShape,
    cursor_blinking: bool,
    /// DEC/ANSI mode flags (see `Modes`).
    modes: Modes,
    last_char: Option<char>,
    view_offset: usize,
    responses: Vec<Vec<u8>>,
    response_bytes: usize,
    clipboard_requests: VecDeque<ClipboardRequest>,
    /// OSC 4/10/11 colour overrides (instance state, cleared by reset()).
    palette_overrides: PaletteOverrides,
    window_requests: VecDeque<WindowRequest>,
    /// Default foreground/background (configurable; OSC 10/11 overrides
    /// still win via palette_overrides).
    default_fg: Rgb,
    default_bg: Rgb,
    /// Per-session scrollback line retaining limit (configurable, also
    /// bounded by the global cell budget).
    history_line_limit: usize,
    /// DEC printer emulation state.
    printer: PrinterState,
    /// Sixel image state.
    sixel: SixelState,
}

/// DEC/ANSI mode flags, grouped from the former flat `Terminal` fields.
#[derive(Clone, Copy, Debug, Default)]
struct Modes {
    app_cursor_keys: bool,
    origin_mode: bool,
    auto_wrap: bool,
    mouse_tracking: MouseTracking,
    mouse_sgr: bool,
    bracketed_paste: bool,
    focus_reporting: bool,
    newline_mode: bool,
    /// ANSI mode 4 (IRM): printed characters shift existing text right.
    insert_mode: bool,
    /// DEC private mode 5 (DECSCNM): whole-screen reverse video.
    reverse_video: bool,
    allow_alt_screen: bool,
}

impl Modes {
    fn new() -> Self {
        Self {
            auto_wrap: true,
            allow_alt_screen: true,
            ..Self::default()
        }
    }
}

/// DEC printer emulation state: auto-print lines on linefeed (`CSI ?5i`),
/// transparent pass-through (`CSI 4i`), and the bounded spool drained by
/// the app to the printer file.
#[derive(Clone, Debug, Default)]
struct PrinterState {
    auto: bool,
    transparent: bool,
    output: String,
}

/// Sixel state: placed images plus the renderer cell height used to
/// advance the cursor past in-stream images.
#[derive(Clone, Debug)]
struct SixelState {
    images: Vec<SixelImage>,
    cell_height_px: usize,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.clamp(2, config::MAX_COLS);
        let rows = rows.clamp(2, config::MAX_ROWS);
        Self {
            cols,
            rows,
            primary: Screen::new(cols, rows),
            alternate: None,
            use_alternate: false,
            history: VecDeque::with_capacity(config::MAX_SCROLLBACK.min(1024)),
            style: Style::default(),
            saved_style: Style::default(),
            saved_auto_wrap: true,
            saved_origin_mode: false,
            title: config::APP_NAME.to_owned(),
            cursor_visible: true,
            cursor_shape: CursorShape::Block,
            cursor_blinking: true,
            modes: Modes::new(),
            last_char: None,
            view_offset: 0,
            responses: Vec::new(),
            response_bytes: 0,
            clipboard_requests: VecDeque::with_capacity(config::MAX_CLIPBOARD_REQUESTS),
            palette_overrides: [None; COLOR_SLOTS],
            default_fg: Rgb::new(
                config::FOREGROUND.0,
                config::FOREGROUND.1,
                config::FOREGROUND.2,
            ),
            default_bg: Rgb::new(
                config::BACKGROUND.0,
                config::BACKGROUND.1,
                config::BACKGROUND.2,
            ),
            history_line_limit: config::MAX_SCROLLBACK,
            window_requests: VecDeque::with_capacity(config::MAX_WINDOW_REQUESTS),
            printer: PrinterState::default(),
            sixel: SixelState {
                images: Vec::new(),
                cell_height_px: (config::FONT_SIZE * 1.38).ceil() as usize,
            },
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }
    pub fn rows(&self) -> usize {
        self.rows
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }
    pub fn cursor_shape(&self) -> CursorShape {
        self.cursor_shape
    }
    pub fn cursor_blinking(&self) -> bool {
        self.cursor_blinking
    }
    pub fn app_cursor_keys(&self) -> bool {
        self.modes.app_cursor_keys
    }
    pub fn mouse_tracking(&self) -> MouseTracking {
        self.modes.mouse_tracking
    }
    pub fn bracketed_paste(&self) -> bool {
        self.modes.bracketed_paste
    }
    /// DECSET 1004: the application asked for focus-in/out reports.
    pub fn focus_reporting(&self) -> bool {
        self.modes.focus_reporting
    }
    /// ANSI mode 20 (LNM): line feed also performs a carriage return.
    pub fn newline_mode(&self) -> bool {
        self.modes.newline_mode
    }
    /// ANSI mode 4 (IRM): insert mode.
    #[allow(dead_code)]
    pub fn insert_mode(&self) -> bool {
        self.modes.insert_mode
    }
    /// DEC private mode 5 (DECSCNM): whole-screen reverse video.
    pub fn reverse_video(&self) -> bool {
        self.modes.reverse_video
    }
    /// st's `-a`: when false the alternate screen modes are ignored.
    pub fn set_allow_alt_screen(&mut self, allow: bool) {
        self.modes.allow_alt_screen = allow;
    }
    /// Colour currently used for the default background (OSC 11 aware).
    pub fn default_background(&self) -> Rgb {
        self.resolve_color(Color::DefaultBg)
    }
    /// Colour currently used for the default foreground (OSC 10 aware).
    pub fn default_foreground(&self) -> Rgb {
        self.resolve_color(Color::DefaultFg)
    }
    pub fn view_offset(&self) -> usize {
        self.view_offset
    }

    /// Returns a row from the current viewport, including bounded scrollback.
    /// The active alternate screen never exposes primary-screen history.
    pub fn display_line(&self, row: usize) -> Option<&[Cell]> {
        if row >= self.rows {
            return None;
        }
        self.display_line_at(row as isize)
    }

    /// Returns a line addressed by a viewport-relative row. Unlike
    /// `display_line`, the row may lie outside the visible viewport: negative
    /// rows address older history above it and rows past the bottom address
    /// newer content below it. This lets a drag selection keep growing while
    /// the viewport auto-scrolls.
    fn display_line_at(&self, row: isize) -> Option<&[Cell]> {
        if self.use_alternate {
            let row = usize::try_from(row).ok()?;
            return self.alternate.as_ref()?.lines.get(row).map(Vec::as_slice);
        }
        let base = self.history.len() as isize - self.view_offset as isize;
        let index = usize::try_from(base.checked_add(row)?).ok()?;
        if index < self.history.len() {
            self.history.get(index).map(|entry| entry.cells.as_slice())
        } else {
            self.primary
                .lines
                .get(index - self.history.len())
                .map(Vec::as_slice)
        }
    }

    /// Returns true when the currently displayed viewport contains blinking text.
    /// The caller uses this only to decide whether an event-driven timer is needed.
    pub fn has_visible_blinking_text(&self) -> bool {
        (0..self.rows).any(|row| {
            self.display_line(row).is_some_and(|line| {
                line.iter()
                    .any(|cell| !cell.wide_dummy && cell.style.blink && !cell.style.invisible)
            })
        })
    }

    /// Text of one viewport row with trailing blanks trimmed.
    fn line_text(&self, row: usize) -> String {
        let mut text = String::new();
        if let Some(line) = self.display_line(row) {
            for cell in line.iter() {
                if !cell.wide_dummy {
                    text.push(cell.ch);
                    text.extend(cell.combining_marks().iter().copied());
                }
            }
        }
        while text.ends_with(' ') {
            text.pop();
        }
        text
    }

    fn printer_push(&mut self, text: &str) {
        let room = config::MAX_PRINTER_BYTES.saturating_sub(self.printer.output.len());
        if room == 0 {
            return;
        }
        let mut end = text.len().min(room);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.printer.output.push_str(&text[..end]);
    }

    /// `CSI 5i` (MC5): spool the current screen to the printer output.
    pub fn print_screen_now(&mut self) {
        // Building each line costs a full row scan; skip the work entirely
        // once the spool is full instead of allocating lines to discard.
        if self.printer.output.len() >= config::MAX_PRINTER_BYTES {
            return;
        }
        for row in 0..self.rows {
            let line = self.line_text(row);
            self.printer_push(&line);
            self.printer_push("\n");
        }
    }

    fn print_current_line(&mut self) {
        if self.printer.output.len() >= config::MAX_PRINTER_BYTES {
            return;
        }
        let row = self.screen().row;
        let line = self.line_text(row);
        self.printer_push(&line);
        self.printer_push("\n");
    }

    /// Drains spooled printer output for the app to write to the printer
    /// file (`VEXTERM_PRINTER_FILE`, default `/tmp/vexterm-printer.log`).
    pub fn take_printer_output(&mut self) -> String {
        std::mem::take(&mut self.printer.output)
    }

    pub fn set_cell_height_px(&mut self, cell_height_px: usize) {
        if cell_height_px > 0 {
            self.sixel.cell_height_px = cell_height_px;
        }
    }

    /// Decodes a sixel payload (the bytes between the `q` introducer and
    /// ST) and places it immediately at the cursor, in-stream, so text
    /// following the image in the same output chunk lands below it.
    pub fn sixel_image(&mut self, payload: &[u8]) {
        if let Some(image) = decode_sixel(payload) {
            self.place_sixel(image);
        }
    }

    /// Anchors the image at the cursor and moves the cursor below it
    /// (carriage return + linefeeds, scrolling at the bottom as needed).
    pub fn place_sixel(&mut self, mut image: SixelImage) {
        let (col, row) = self.cursor();
        image.col = col;
        image.row = row;
        let down = image
            .height
            .div_ceil(self.sixel.cell_height_px.max(1))
            .min(self.rows);
        self.sixel.images.push(image);
        if self.sixel.images.len() > config::MAX_SIXEL_IMAGES {
            self.sixel.images.remove(0);
        }
        self.carriage_return();
        for _ in 0..down {
            self.linefeed();
        }
    }

    pub fn images(&self) -> &[SixelImage] {
        &self.sixel.images
    }

    #[allow(dead_code)]
    pub fn printer_auto(&self) -> bool {
        self.printer.auto
    }
    #[allow(dead_code)]
    pub fn printer_transparent(&self) -> bool {
        self.printer.transparent
    }

    fn request_window(&mut self, request: WindowRequest) {
        if self.window_requests.len() < config::MAX_WINDOW_REQUESTS {
            self.window_requests.push_back(request);
        }
    }

    pub fn take_window_requests(&mut self) -> VecDeque<WindowRequest> {
        std::mem::take(&mut self.window_requests)
    }

    pub fn request_clipboard_set(&mut self, selection: ClipboardSelection, text: String) {
        if self.clipboard_requests.len() < config::MAX_CLIPBOARD_REQUESTS {
            self.clipboard_requests
                .push_back(ClipboardRequest::Set { selection, text });
        }
    }

    pub fn request_clipboard_get(&mut self, selection: ClipboardSelection) {
        if self.clipboard_requests.len() < config::MAX_CLIPBOARD_REQUESTS {
            self.clipboard_requests
                .push_back(ClipboardRequest::Get { selection });
        }
    }

    pub fn take_clipboard_requests(&mut self) -> Vec<ClipboardRequest> {
        self.clipboard_requests.drain(..).collect()
    }

    /// Scrolls the viewport by line count. Positive values move into history;
    /// negative values move toward the live bottom of the terminal.
    pub fn scroll_view(&mut self, lines: isize) -> bool {
        if self.use_alternate || self.history.is_empty() || lines == 0 {
            return false;
        }
        let old = self.view_offset;
        self.view_offset = self
            .view_offset
            .saturating_add_signed(lines)
            .min(self.history.len());
        self.view_offset != old
    }

    pub fn scroll_to_bottom(&mut self) -> bool {
        let changed = self.view_offset != 0;
        self.view_offset = 0;
        changed
    }

    fn screen(&self) -> &Screen {
        if self.use_alternate {
            self.alternate.as_ref().unwrap_or(&self.primary)
        } else {
            &self.primary
        }
    }

    fn screen_mut(&mut self) -> &mut Screen {
        if self.use_alternate {
            self.alternate.as_mut().unwrap_or(&mut self.primary)
        } else {
            &mut self.primary
        }
    }

    pub fn line(&self, row: usize) -> Option<&[Cell]> {
        self.screen().lines.get(row).map(Vec::as_slice)
    }

    /// Verifies the grid, cursor and scrollback invariants documented in
    /// `docs/invariants.md`. Cheap enough (linear in the grid) for tests and
    /// debug builds; returns a description of the first violation found.
    pub fn check_invariants(&self) -> Result<(), String> {
        let screens = std::iter::once(("primary", &self.primary))
            .chain(self.alternate.as_ref().map(|screen| ("alternate", screen)));
        for (name, screen) in screens {
            let fail = |what: String| Err(format!("{name} screen: {what}"));
            if screen.lines.len() != self.rows {
                return fail(format!(
                    "{} lines for {} rows",
                    screen.lines.len(),
                    self.rows
                ));
            }
            if screen.wrapped.len() != self.rows {
                return fail(format!(
                    "wrapped has {} entries for {} rows",
                    screen.wrapped.len(),
                    self.rows
                ));
            }
            if screen.tab_stops.len() != self.cols {
                return fail(format!(
                    "{} tab stops for {} cols",
                    screen.tab_stops.len(),
                    self.cols
                ));
            }
            if screen.row >= self.rows || screen.col >= self.cols {
                return fail(format!(
                    "cursor ({}, {}) outside {}x{}",
                    screen.col, screen.row, self.cols, self.rows
                ));
            }
            if screen.saved_row >= self.rows || screen.saved_col >= self.cols {
                return fail(format!(
                    "saved cursor ({}, {}) outside {}x{}",
                    screen.saved_col, screen.saved_row, self.cols, self.rows
                ));
            }
            if screen.scroll_top > screen.scroll_bottom || screen.scroll_bottom >= self.rows {
                return fail(format!(
                    "scroll region {}..={} for {} rows",
                    screen.scroll_top, screen.scroll_bottom, self.rows
                ));
            }
            for (row, line) in screen.lines.iter().enumerate() {
                if line.len() != self.cols {
                    return fail(format!(
                        "row {row} has {} cells for {} cols",
                        line.len(),
                        self.cols
                    ));
                }
                if let Err(what) = check_line(line) {
                    return fail(format!("row {row}: {what}"));
                }
            }
        }
        if self.view_offset > self.history.len() {
            return Err(format!(
                "view offset {} beyond {} history lines",
                self.view_offset,
                self.history.len()
            ));
        }
        if self.history.len() > self.history_limit_for_cols(self.cols) {
            return Err(format!(
                "{} history lines exceed the limit {}",
                self.history.len(),
                self.history_line_limit
            ));
        }
        for (index, entry) in self.history.iter().enumerate() {
            if let Err(what) = check_line(&entry.cells) {
                return Err(format!("history line {index}: {what}"));
            }
        }
        Ok(())
    }

    pub fn cursor(&self) -> (usize, usize) {
        let screen = self.screen();
        (screen.col, screen.row)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.clamp(2, config::MAX_COLS);
        let rows = rows.clamp(2, config::MAX_ROWS);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        // Combined reflow: scrollback + primary screen are one logical
        // buffer. Reflowing it as a whole and re-splitting at the new
        // height means lines pushed into scrollback by a shrink come
        // back onto the screen when the window grows again (and vice
        // versa), instead of staying stranded in history.
        let history_len = self.history.len();
        let mut combined_lines: Vec<Vec<Cell>> = Vec::new();
        let mut combined_wrapped: Vec<bool> = Vec::new();
        for entry in self.history.drain(..) {
            combined_lines.push(entry.cells);
            combined_wrapped.push(entry.wrapped);
        }
        combined_lines.extend(std::mem::take(&mut self.primary.lines));
        combined_wrapped.extend(std::mem::take(&mut self.primary.wrapped));
        let cursor_in_combined = (
            history_len + self.primary.row,
            self.primary.col,
            self.primary.wrap_pending,
        );
        let saved_in_combined = (history_len + self.primary.saved_row, self.primary.saved_col);
        let (kept_lines, kept_wrapped, new_cursor, new_saved, drained) = reflow_buffer(
            combined_lines,
            combined_wrapped,
            cols,
            rows,
            Some(cursor_in_combined),
            Some(saved_in_combined),
        );
        self.primary.lines = kept_lines;
        self.primary.wrapped = kept_wrapped;
        if let Some((row, col)) = new_cursor {
            self.primary.row = row;
            self.primary.col = col;
        }
        if let Some((row, col)) = new_saved {
            self.primary.saved_row = row;
            self.primary.saved_col = col;
        }
        self.primary.finish_resize(cols, rows);
        for (line, wrapped) in drained {
            self.history.push_back(HistoryLine {
                cells: line,
                wrapped,
            });
        }
        if let Some(alt) = self.alternate.as_mut() {
            alt.resize_truncate(cols, rows);
        }
        let history_limit = self.history_limit_for_cols(cols);
        while self.history.len() > history_limit {
            self.history.pop_front();
        }
        self.view_offset = self.view_offset.min(self.history.len());
    }

    fn history_limit_for_cols(&self, cols: usize) -> usize {
        self.history_line_limit
            .min(config::MAX_SCROLLBACK_CELLS / cols.max(1))
    }

    /// Sets the per-session scrollback line limit (also still bounded by
    /// the global cell budget). Lines beyond it are dropped oldest-first.
    pub fn set_history_line_limit(&mut self, limit: usize) {
        self.history_line_limit = limit.min(config::MAX_SCROLLBACK);
        let limit = self.history_limit_for_cols(self.cols);
        while self.history.len() > limit {
            self.history.pop_front();
        }
        self.view_offset = self.view_offset.min(self.history.len());
    }

    pub fn history_line_limit(&self) -> usize {
        self.history_line_limit
    }

    pub fn default_fg(&self) -> Rgb {
        self.default_fg
    }

    pub fn default_bg(&self) -> Rgb {
        self.default_bg
    }

    /// Sets the default (non-OSC-overridden) foreground/background colors.
    pub fn set_default_colors(&mut self, fg: Rgb, bg: Rgb) {
        self.default_fg = fg;
        self.default_bg = bg;
    }

    /// Sets the power-on cursor appearance (config defaults; DECSCUSR
    /// sequences still override at runtime).
    pub fn set_cursor_defaults(&mut self, shape: CursorShape, blinking: bool) {
        self.cursor_shape = shape;
        self.cursor_blinking = blinking;
    }

    fn adjust_image_rows(&mut self, top: usize, bottom: usize, delta: isize) {
        let max_row = self.rows.saturating_sub(1) as isize;
        for image in &mut self.sixel.images {
            if image.row >= top && image.row <= bottom {
                image.row = (image.row as isize + delta).clamp(0, max_row) as usize;
            }
        }
    }

    fn scroll_up(&mut self, top: usize, bottom: usize, count: usize) {
        let count = count.max(1).min(bottom.saturating_sub(top) + 1);
        self.adjust_image_rows(top, bottom, -(count as isize));
        let cols = self.cols;
        let save_history = !self.use_alternate && top == 0 && bottom + 1 == self.rows;
        let blank = Cell::new(' ', erase_style(self.style), false);
        // One drain + one splice for the whole region instead of a
        // remove/insert pair per line (each of which memmoved the whole
        // region): a full-height scroll is O(rows) pointer moves total,
        // not O(rows * count). The removed lines' wrap flags travel with
        // them into scrollback when history is being saved.
        let removed: Vec<(Vec<Cell>, bool)> = {
            let screen = self.screen_mut();
            let end = (top + count).min(screen.lines.len());
            let removed_count = end - top;
            let flags: Vec<bool> = screen
                .wrapped
                .drain(top..end.min(screen.wrapped.len()))
                .collect();
            let mut removed_lines: Vec<Vec<Cell>> = screen.lines.drain(top..end).collect();
            let blanks: Vec<Vec<Cell>> = if save_history {
                (0..removed_count).map(|_| vec![blank; cols]).collect()
            } else {
                // Recycle the removed allocations as the new blank lines.
                removed_lines
                    .drain(..)
                    .map(|mut line| {
                        line.clear();
                        line.resize(cols, blank);
                        line
                    })
                    .collect()
            };
            // After the drain the region ends at bottom - removed_count,
            // so the blanks belong at bottom + 1 - removed_count.
            let insert_at = (bottom + 1)
                .saturating_sub(removed_count)
                .min(screen.lines.len());
            let flag_count = blanks.len();
            screen.lines.splice(insert_at..insert_at, blanks);
            screen
                .wrapped
                .splice(insert_at..insert_at, vec![false; flag_count]);
            if save_history {
                removed_lines.into_iter().zip(flags).collect()
            } else {
                Vec::new()
            }
        };
        if save_history {
            for (line, flag) in removed {
                if self.view_offset > 0 {
                    self.view_offset = self.view_offset.saturating_add(1);
                }
                self.history.push_back(HistoryLine {
                    cells: line,
                    wrapped: flag,
                });
            }
            let history_limit = self.history_limit_for_cols(cols);
            while self.history.len() > history_limit {
                self.history.pop_front();
            }
            self.view_offset = self.view_offset.min(self.history.len());
        }
    }

    fn scroll_down(&mut self, top: usize, bottom: usize, count: usize) {
        let count = count.max(1).min(bottom.saturating_sub(top) + 1);
        self.adjust_image_rows(top, bottom, count as isize);
        let cols = self.cols;
        let blank = Cell::new(' ', erase_style(self.style), false);
        // Mirror of scroll_up: drain the bottom lines once, recycle them
        // as blanks, and splice them in at the top in one memmove.
        let screen = self.screen_mut();
        let start = (bottom + 1).saturating_sub(count);
        let end = (bottom + 1).min(screen.lines.len());
        if start >= end {
            return;
        }
        let removed_count = end - start;
        let _ = screen.wrapped.drain(start..end.min(screen.wrapped.len()));
        let blanks: Vec<Vec<Cell>> = screen
            .lines
            .drain(start..end)
            .map(|mut line| {
                line.clear();
                line.resize(cols, blank);
                line
            })
            .collect();
        let insert_at = top.min(screen.lines.len());
        screen.lines.splice(insert_at..insert_at, blanks);
        screen
            .wrapped
            .splice(insert_at..insert_at, vec![false; removed_count]);
    }

    pub fn move_cursor(&mut self, row: usize, col: usize) {
        let rows = self.rows;
        let cols = self.cols;
        let screen = self.screen_mut();
        let new_row = row.min(rows - 1);
        if new_row != screen.row {
            // Jumping to another row invalidates both that row's own
            // continuation flag and the row above it (writing over a
            // continuation row breaks the join from above as well).
            if let Some(slot) = screen.wrapped.get_mut(new_row) {
                *slot = false;
            }
            if new_row > 0 {
                if let Some(slot) = screen.wrapped.get_mut(new_row - 1) {
                    *slot = false;
                }
            }
        }
        screen.row = new_row;
        screen.col = col.min(cols - 1);
        screen.wrap_pending = false;
    }

    pub fn move_cursor_relative(&mut self, dr: isize, dc: isize) {
        let rows = self.rows;
        let cols = self.cols;
        let origin_mode = self.modes.origin_mode;
        let screen = self.screen_mut();
        // xterm: moving up stops at the top margin unless the cursor starts
        // above it; moving down stops at the bottom margin unless it starts
        // below it. Origin mode always confines the cursor to the region.
        let (top, bottom) = (screen.scroll_top, screen.scroll_bottom);
        let cur = screen.row;
        let min_row = if origin_mode || cur >= top { top } else { 0 };
        let max_row = if origin_mode || cur <= bottom {
            bottom
        } else {
            rows - 1
        };
        let new_row = screen.row.saturating_add_signed(dr).clamp(min_row, max_row);
        if new_row != screen.row {
            if let Some(slot) = screen.wrapped.get_mut(new_row) {
                *slot = false;
            }
            if new_row > 0 {
                if let Some(slot) = screen.wrapped.get_mut(new_row - 1) {
                    *slot = false;
                }
            }
        }
        screen.row = new_row;
        screen.col = screen.col.saturating_add_signed(dc).min(cols - 1);
        screen.wrap_pending = false;
    }

    fn position_cursor(&mut self, row: usize, col: usize) {
        let rows = self.rows;
        let origin_mode = self.modes.origin_mode;
        let (top, bottom) = {
            let screen = self.screen();
            (screen.scroll_top, screen.scroll_bottom)
        };
        let actual_row = if origin_mode {
            row.saturating_add(top).min(bottom)
        } else {
            row.min(rows - 1)
        };
        self.move_cursor(actual_row, col);
    }

    pub fn set_scroll_region(&mut self, top: usize, bottom: usize) {
        let rows = self.rows;
        let origin_mode = self.modes.origin_mode;
        let screen = self.screen_mut();
        let top = top.min(rows - 1);
        let bottom = bottom.min(rows - 1);
        if top < bottom {
            screen.scroll_top = top;
            screen.scroll_bottom = bottom;
        } else {
            screen.scroll_top = 0;
            screen.scroll_bottom = rows - 1;
        }
        let new_row = if origin_mode { screen.scroll_top } else { 0 };
        if new_row != screen.row {
            if let Some(slot) = screen.wrapped.get_mut(new_row) {
                *slot = false;
            }
        }
        screen.row = new_row;
        screen.col = 0;
        screen.wrap_pending = false;
    }

    fn clear_cell_range(&mut self, row: usize, start: usize, end: usize) {
        let cols = self.cols;
        let blank = Cell::new(' ', erase_style(self.style), false);
        let screen = self.screen_mut();
        // Erasing through the right edge breaks this row's continuation
        // into the next row: without clearing the flag, resize reflow
        // would glue the erased row to whatever follows it.
        if end >= cols {
            if let Some(slot) = screen.wrapped.get_mut(row) {
                *slot = false;
            }
        }
        if let Some(line) = screen.lines.get_mut(row) {
            let start = start.min(cols).min(line.len());
            let end = end.min(cols).min(line.len());
            if start >= end {
                return;
            }
            line[start..end].fill(blank);
            // Only the edges of the erased range can split a wide pair.
            repair_wide_edges(line, start, end, blank);
        }
    }

    pub fn erase_line(&mut self, mode: u16) {
        let (col, row) = self.cursor();
        match mode {
            0 => self.clear_cell_range(row, col, self.cols),
            1 => self.clear_cell_range(row, 0, col + 1),
            2 => self.clear_cell_range(row, 0, self.cols),
            _ => {}
        }
    }

    pub fn erase_display(&mut self, mode: u16) {
        let (col, row) = self.cursor();
        match mode {
            0 => {
                self.clear_cell_range(row, col, self.cols);
                for y in row + 1..self.rows {
                    self.clear_cell_range(y, 0, self.cols);
                }
            }
            1 => {
                for y in 0..row {
                    self.clear_cell_range(y, 0, self.cols);
                }
                self.clear_cell_range(row, 0, col + 1);
            }
            2 => {
                for y in 0..self.rows {
                    self.clear_cell_range(y, 0, self.cols);
                }
            }
            3 => {
                self.history.clear();
                self.view_offset = 0;
            }
            _ => {}
        }
    }

    pub fn insert_chars(&mut self, count: usize) {
        let (col, row) = self.cursor();
        let cols = self.cols;
        let count = count.max(1).min(cols.saturating_sub(col));
        if count == 0 {
            return;
        }
        let blank = Cell::new(' ', erase_style(self.style), false);
        if let Some(line) = self.screen_mut().lines.get_mut(row) {
            let len = line.len().min(cols);
            if col >= len {
                return;
            }
            let count = count.min(len - col);
            // O(n) in-place shift; the previous per-cell Vec::insert was
            // O(n * count) and shifted the whole row once per inserted cell.
            line[col..len].rotate_right(count);
            line[col..col + count].fill(blank);
            normalize_wide_cells(line, blank);
        }
        self.screen_mut().wrap_pending = false;
    }

    pub fn delete_chars(&mut self, count: usize) {
        let (col, row) = self.cursor();
        let cols = self.cols;
        let count = count.max(1).min(cols.saturating_sub(col));
        if count == 0 {
            return;
        }
        let blank = Cell::new(' ', erase_style(self.style), false);
        if let Some(line) = self.screen_mut().lines.get_mut(row) {
            let len = line.len().min(cols);
            if col >= len {
                return;
            }
            let count = count.min(len - col);
            // Shift the tail left in place and blank the vacated right edge.
            line[col..len].rotate_left(count);
            line[len - count..len].fill(blank);
            normalize_wide_cells(line, blank);
        }
        self.screen_mut().wrap_pending = false;
    }

    pub fn erase_chars(&mut self, count: usize) {
        let (col, row) = self.cursor();
        self.clear_cell_range(row, col, col.saturating_add(count.max(1)));
    }

    pub fn insert_lines(&mut self, count: usize) {
        let (_, row) = self.cursor();
        let (top, bottom) = {
            let screen = self.screen();
            (screen.scroll_top, screen.scroll_bottom)
        };
        if row >= top && row <= bottom {
            self.scroll_down(row, bottom, count);
        }
    }

    pub fn delete_lines(&mut self, count: usize) {
        let (_, row) = self.cursor();
        let (top, bottom) = {
            let screen = self.screen();
            (screen.scroll_top, screen.scroll_bottom)
        };
        if row >= top && row <= bottom {
            self.scroll_up(row, bottom, count);
        }
    }

    pub fn save_cursor(&mut self) {
        let style = self.style;
        {
            let screen = self.screen_mut();
            screen.saved_col = screen.col;
            screen.saved_row = screen.row;
        }
        self.saved_style = style;
        self.saved_auto_wrap = self.modes.auto_wrap;
        self.saved_origin_mode = self.modes.origin_mode;
    }

    pub fn restore_cursor(&mut self) {
        let rows = self.rows;
        let cols = self.cols;
        let style = self.saved_style;
        {
            let screen = self.screen_mut();
            let new_row = screen.saved_row.min(rows - 1);
            if new_row != screen.row {
                if let Some(slot) = screen.wrapped.get_mut(new_row) {
                    *slot = false;
                }
                if new_row > 0 {
                    if let Some(slot) = screen.wrapped.get_mut(new_row - 1) {
                        *slot = false;
                    }
                }
            }
            screen.col = screen.saved_col.min(cols - 1);
            screen.row = new_row;
            screen.wrap_pending = false;
        }
        self.style = style;
        self.modes.auto_wrap = self.saved_auto_wrap;
        self.modes.origin_mode = self.saved_origin_mode;
    }

    pub fn set_alternate_screen(&mut self, enabled: bool) {
        if enabled {
            self.view_offset = 0;
        }
        if enabled && !self.use_alternate {
            if self.alternate.is_none() {
                self.alternate = Some(Screen::new(self.cols, self.rows));
            }
            self.use_alternate = true;
        } else if !enabled && self.use_alternate {
            self.use_alternate = false;
        }
    }

    pub fn reset(&mut self) {
        self.primary = Screen::new(self.cols, self.rows);
        self.alternate = None;
        self.use_alternate = false;
        self.history.clear();
        self.style = Style::default();
        self.saved_style = Style::default();
        self.saved_auto_wrap = true;
        self.saved_origin_mode = false;
        self.cursor_visible = true;
        self.cursor_shape = CursorShape::Block;
        self.cursor_blinking = true;
        self.modes.app_cursor_keys = false;
        self.modes.origin_mode = false;
        self.modes.auto_wrap = true;
        self.modes.mouse_tracking = MouseTracking::Disabled;
        self.modes.mouse_sgr = false;
        self.modes.bracketed_paste = false;
        self.modes.focus_reporting = false;
        self.modes.newline_mode = false;
        self.modes.insert_mode = false;
        self.modes.reverse_video = false;
        self.last_char = None;
        self.view_offset = 0;
        self.title = config::APP_NAME.to_owned();
        self.responses.clear();
        self.response_bytes = 0;
        self.clipboard_requests.clear();
        self.palette_overrides = [None; COLOR_SLOTS];
        self.window_requests.clear();
        self.printer.auto = false;
        self.printer.transparent = false;
        self.printer.output.clear();
        self.sixel.images.clear();
    }
}

/// Wide-cell pairing and per-cell storage bounds for one line.
fn check_line(line: &[Cell]) -> Result<(), String> {
    for (col, cell) in line.iter().enumerate() {
        if usize::from(cell.cluster_len) > MAX_COMBINING_MARKS_PER_CELL
            || cell.prefix_len > cell.cluster_len
        {
            return Err(format!(
                "col {col}: cluster {}/{}",
                cell.prefix_len, cell.cluster_len
            ));
        }
        let lead = !cell.wide_dummy && cell.display_width() == 2;
        if lead && !line.get(col + 1).is_some_and(|next| next.wide_dummy) {
            return Err(format!(
                "col {col}: wide cell {:?} without a trailing dummy",
                cell.ch
            ));
        }
        if cell.wide_dummy {
            let preceded = col > 0 && {
                let prev = &line[col - 1];
                !prev.wide_dummy && prev.display_width() == 2
            };
            if !preceded {
                return Err(format!("col {col}: orphan wide dummy"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
