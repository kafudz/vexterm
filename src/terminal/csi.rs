//! CSI dispatch: mode setting (DEC/ANSI), the main CSI final-byte handler,
//! and sixel payload decoding.

use super::*;

impl Terminal {
    /// Answers a DECRQSS request (`DCS $q <request> ST`): supported requests
    /// (`"q` cursor style, `m` SGR attributes, `r` scroll region) reply
    /// `DCS 1$r <current setting> ST`; anything else replies `DCS 0$r ST`.
    pub fn decrqss_response(&mut self, request: &[u8]) {
        let response = match request {
            b"\"q" => format!("\x1bP1$r\x1b[{} q\x1b\\", self.decscusr_code()),
            b"m" => format!("\x1bP1$r\x1b[{}m\x1b\\", self.sgr_report()),
            b"r" => {
                let top = self.screen().scroll_top + 1;
                let bottom = self.screen().scroll_bottom + 1;
                format!("\x1bP1$r\x1b[{top};{bottom}r\x1b\\")
            }
            _ => "\x1bP0$r\x1b\\".to_owned(),
        };
        self.push_response(response.as_bytes());
    }

    fn decscusr_code(&self) -> u16 {
        match (self.cursor_shape, self.cursor_blinking) {
            (CursorShape::Block, true) => 1,
            (CursorShape::Block, false) => 2,
            (CursorShape::Underline, true) => 3,
            (CursorShape::Underline, false) => 4,
            (CursorShape::Bar, true) => 5,
            (CursorShape::Bar, false) => 6,
        }
    }

    fn sgr_report(&self) -> String {
        let style = self.style;
        let mut codes: Vec<String> = Vec::new();
        if style.bold {
            codes.push("1".into());
        }
        if style.faint {
            codes.push("2".into());
        }
        if style.italic {
            codes.push("3".into());
        }
        match style.underline {
            UnderlineStyle::Single => codes.push("4".into()),
            UnderlineStyle::Double => codes.push("21".into()),
            UnderlineStyle::Curly => codes.push("4:3".into()),
            UnderlineStyle::Dotted => codes.push("4:4".into()),
            UnderlineStyle::Dashed => codes.push("4:5".into()),
            UnderlineStyle::None => {}
        }
        if style.blink {
            codes.push("5".into());
        }
        if style.reverse {
            codes.push("7".into());
        }
        if style.invisible {
            codes.push("8".into());
        }
        if style.strike {
            codes.push("9".into());
        }
        if style.overline {
            codes.push("53".into());
        }
        fn color_codes(codes: &mut Vec<String>, fg: bool, color: Color) {
            let (idx_base, rgb_base, default_code) = if fg {
                (30, "38", "39")
            } else {
                (40, "48", "49")
            };
            match color {
                Color::DefaultFg | Color::DefaultBg => codes.push(default_code.into()),
                Color::Indexed(i) if i < 8 => codes.push((idx_base + i).to_string()),
                Color::Indexed(i) if i < 16 => codes.push((idx_base + 60 + i - 8).to_string()),
                Color::Indexed(i) => codes.push(format!("{rgb_base};5;{i}")),
                Color::Rgb(rgb) => {
                    codes.push(format!("{rgb_base};2;{};{};{}", rgb.r, rgb.g, rgb.b));
                }
            }
        }
        color_codes(&mut codes, true, style.fg);
        color_codes(&mut codes, false, style.bg);
        if let Some(color) = style.underline_color {
            match color {
                Color::Indexed(i) => codes.push(format!("58;5;{i}")),
                Color::Rgb(rgb) => codes.push(format!("58;2;{};{};{}", rgb.r, rgb.g, rgb.b)),
                Color::DefaultFg | Color::DefaultBg => {}
            }
        }
        if codes.is_empty() {
            "0".to_owned()
        } else {
            codes.join(";")
        }
    }

    /// DECRPM (Ps $ p) value for one mode: 1 = set, 2 = reset,
    /// 0 = not recognized (not tracked by this terminal).
    fn mode_report_value(&self, private: bool, mode: u16) -> u16 {
        let tracked: Option<bool> = if !private {
            match mode {
                4 => Some(self.modes.insert_mode),
                20 => Some(self.modes.newline_mode),
                _ => None,
            }
        } else {
            match mode {
                1 => Some(self.modes.app_cursor_keys),
                5 => Some(self.modes.reverse_video),
                6 => Some(self.modes.origin_mode),
                7 => Some(self.modes.auto_wrap),
                9 => Some(self.modes.mouse_tracking == MouseTracking::X10),
                12 => Some(self.cursor_blinking),
                25 => Some(self.cursor_visible),
                47 | 1047 | 1049 => Some(self.use_alternate),
                1000 => Some(self.modes.mouse_tracking == MouseTracking::Normal),
                1002 => Some(self.modes.mouse_tracking == MouseTracking::ButtonEvent),
                1003 => Some(self.modes.mouse_tracking == MouseTracking::AnyEvent),
                1004 => Some(self.modes.focus_reporting),
                1006 => Some(self.modes.mouse_sgr),
                2004 => Some(self.modes.bracketed_paste),
                _ => None,
            }
        };
        match tracked {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        }
    }

    pub fn set_mode(&mut self, private: bool, mode: u16, enabled: bool) {
        if !private {
            // ANSI modes: IRM (4) and LNM (20); the others are ignored.
            match mode {
                4 => self.modes.insert_mode = enabled,
                20 => self.modes.newline_mode = enabled,
                _ => {}
            }
            return;
        }
        match mode {
            47 | 1047 | 1049 if !self.modes.allow_alt_screen => {}
            1004 => self.modes.focus_reporting = enabled,
            1 => self.modes.app_cursor_keys = enabled,
            // DECCOLM: the window keeps its width, but like a VT100 either
            // setting resets the margins, homes the cursor and clears.
            3 => {
                self.set_scroll_region(0, self.rows() - 1);
                self.erase_display(2);
            }
            6 => {
                self.modes.origin_mode = enabled;
                let home_row = if enabled { self.screen().scroll_top } else { 0 };
                self.move_cursor(home_row, 0);
            }
            7 => {
                self.modes.auto_wrap = enabled;
                if !enabled {
                    self.screen_mut().wrap_pending = false;
                }
            }
            9 => {
                if enabled {
                    self.modes.mouse_tracking = MouseTracking::X10;
                } else if self.modes.mouse_tracking == MouseTracking::X10 {
                    self.modes.mouse_tracking = MouseTracking::Disabled;
                }
            }
            25 => self.cursor_visible = enabled,
            1000 => self.set_mouse_tracking(MouseTracking::Normal, enabled),
            1002 => self.set_mouse_tracking(MouseTracking::ButtonEvent, enabled),
            1003 => self.set_mouse_tracking(MouseTracking::AnyEvent, enabled),
            1006 => self.modes.mouse_sgr = enabled,
            2004 => self.modes.bracketed_paste = enabled,
            5 => self.modes.reverse_video = enabled,
            47 => self.set_alternate_screen(enabled),
            1047 => {
                if enabled && !self.use_alternate {
                    self.view_offset = 0;
                    self.alternate = Some(Screen::new(self.cols, self.rows));
                    self.use_alternate = true;
                } else if !enabled && self.use_alternate {
                    self.use_alternate = false;
                    self.alternate = None;
                }
            }
            1048 => {
                if enabled {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            1049 => {
                if enabled && !self.use_alternate {
                    self.view_offset = 0;
                    self.save_cursor();
                    self.alternate = Some(Screen::new(self.cols, self.rows));
                    self.use_alternate = true;
                } else if !enabled && self.use_alternate {
                    self.use_alternate = false;
                    self.alternate = None;
                    self.restore_cursor();
                }
            }
            _ => {}
        }
    }

    pub(super) fn set_cursor_style(&mut self, style: u16) {
        match style {
            0 | 1 => {
                self.cursor_shape = CursorShape::Block;
                self.cursor_blinking = true;
            }
            2 => {
                self.cursor_shape = CursorShape::Block;
                self.cursor_blinking = false;
            }
            3 => {
                self.cursor_shape = CursorShape::Underline;
                self.cursor_blinking = true;
            }
            4 => {
                self.cursor_shape = CursorShape::Underline;
                self.cursor_blinking = false;
            }
            5 => {
                self.cursor_shape = CursorShape::Bar;
                self.cursor_blinking = true;
            }
            6 => {
                self.cursor_shape = CursorShape::Bar;
                self.cursor_blinking = false;
            }
            _ => {}
        }
    }

    pub(super) fn set_mouse_tracking(&mut self, mode: MouseTracking, enabled: bool) {
        if enabled {
            self.modes.mouse_tracking = mode;
        } else if self.modes.mouse_tracking == mode {
            self.modes.mouse_tracking = MouseTracking::Disabled;
        }
    }

    pub fn dispatch_csi_with_subparams(
        &mut self,
        params: &[Option<u16>],
        colon_params: &[Option<Vec<Option<u16>>>],
        intermediates: &[u8],
        private_prefix: Option<u8>,
        action: u8,
    ) {
        let value = |index: usize, default: u16| -> u16 {
            params
                .get(index)
                .and_then(|v| *v)
                .filter(|v| *v != 0)
                .unwrap_or(default)
        };
        let count = value(0, 1) as usize;
        let private = private_prefix == Some(b'?');
        // Prefixes change a sequence's meaning entirely: `CSI >4;1m` is
        // xterm modifyOtherKeys, not SGR (treating it as SGR latched
        // underline on for every following cell in opencode's TUI). The
        // '>' forms we do honor (secondary DA, `CSI > c`) are handled below.
        if private_prefix == Some(b'>') && action != b'c' {
            return;
        }

        match action {
            b'A' => self.move_cursor_relative(-(count as isize), 0),
            b'B' | b'e' => self.move_cursor_relative(count as isize, 0),
            b'C' | b'a' => self.move_cursor_relative(0, count as isize),
            b'D' => self.move_cursor_relative(0, -(count as isize)),
            b'E' => {
                self.move_cursor_relative(count as isize, 0);
                self.carriage_return();
            }
            b'F' => {
                self.move_cursor_relative(-(count as isize), 0);
                self.carriage_return();
            }
            b'G' | b'`' => {
                let row = self.cursor().1;
                self.move_cursor(row, value(0, 1).saturating_sub(1) as usize);
            }
            b'd' => {
                let col = self.cursor().0;
                self.position_cursor(value(0, 1).saturating_sub(1) as usize, col);
            }
            b'H' | b'f' => self.position_cursor(
                value(0, 1).saturating_sub(1) as usize,
                value(1, 1).saturating_sub(1) as usize,
            ),
            b'I' => {
                // CHT: cursor forward tabulation.
                for _ in 0..count.min(self.cols) {
                    self.tab();
                }
            }
            b'b' => {
                // REP: repeat the preceding graphic character. Capped so a
                // tiny sequence cannot expand into unbounded cell writes.
                if let Some(ch) = self.last_char {
                    let repetitions = count.min(config::MAX_REP_COUNT);
                    for _ in 0..repetitions {
                        self.put_char(ch);
                    }
                }
            }
            b'Z' => {
                let repetitions = count.min(self.cols);
                for _ in 0..repetitions {
                    self.back_tab();
                }
            }
            b'J' => self.erase_display(params.first().and_then(|v| *v).unwrap_or(0)),
            b'K' => self.erase_line(params.first().and_then(|v| *v).unwrap_or(0)),
            b'm' if private_prefix.is_none() => self.sgr_with_subparams(params, colon_params),
            b'r' if private_prefix.is_none() => {
                let top = value(0, 1).saturating_sub(1) as usize;
                let bottom = value(1, self.rows as u16).saturating_sub(1) as usize;
                self.set_scroll_region(top, bottom);
            }
            b's' if private_prefix.is_none() => self.save_cursor(),
            b'u' if private_prefix.is_none() => self.restore_cursor(),
            b'@' => self.insert_chars(count),
            b'P' => self.delete_chars(count),
            b'X' => self.erase_chars(count),
            b'L' => self.insert_lines(count),
            b'M' => self.delete_lines(count),
            b'S' => {
                let (top, bottom) = {
                    let s = self.screen();
                    (s.scroll_top, s.scroll_bottom)
                };
                self.scroll_up(top, bottom, count);
            }
            b'T' => {
                let (top, bottom) = {
                    let s = self.screen();
                    (s.scroll_top, s.scroll_bottom)
                };
                self.scroll_down(top, bottom, count);
            }
            b'h' | b'l' => {
                let enabled = action == b'h';
                for mode in params.iter().filter_map(|v| *v) {
                    self.set_mode(private, mode, enabled);
                }
            }
            b'n' => match params.first().and_then(|v| *v).unwrap_or(0) {
                5 => self.push_response(b"\x1b[0n"),
                6 => {
                    let (col, row) = self.cursor();
                    let report_row = if self.modes.origin_mode {
                        row.saturating_sub(self.screen().scroll_top) + 1
                    } else {
                        row + 1
                    };
                    let reply = if private {
                        format!("\x1b[?{};{}R", report_row, col + 1)
                    } else {
                        format!("\x1b[{};{}R", report_row, col + 1)
                    };
                    self.push_response(reply.as_bytes());
                }
                _ => {}
            },
            b'c' => {
                if private_prefix == Some(b'>') {
                    self.push_response(b"\x1b[>0;1;0c");
                } else {
                    self.identify();
                }
            }
            b'i' => {
                // DEC printer control. `CSI 5i` prints the screen, `CSI 4i`
                // toggles transparent pass-through, `CSI ?5i` / `?4i` toggle
                // auto-print / transparent mode (file-spooled, see app).
                match value(0, 0) {
                    5 if private => self.printer.auto = !self.printer.auto,
                    5 => self.print_screen_now(),
                    4 => self.printer.transparent = !self.printer.transparent,
                    _ => {}
                }
            }
            b't' => {
                // Window operations: reports when no resize params follow,
                // resizes for `CSI 4;h;w t` (pixels) and `CSI 8;r;c t` (chars).
                let has_resize_params = params.get(1).and_then(|v| *v).is_some();
                match value(0, 0) {
                    11 if !has_resize_params => self.request_window(WindowRequest::ReportState),
                    13 if !has_resize_params => self.request_window(WindowRequest::ReportPosition),
                    14 if !has_resize_params => {
                        self.request_window(WindowRequest::ReportSizePixels)
                    }
                    18 if !has_resize_params => self.request_window(WindowRequest::ReportSizeChars),
                    19 if !has_resize_params => {
                        self.request_window(WindowRequest::ReportSizeCharsWithDecorations)
                    }
                    4 if has_resize_params => self.request_window(WindowRequest::ResizePixels {
                        height: u32::from(value(1, 0)).min(config::MAX_WINDOW_PIXEL_DIMENSION),
                        width: u32::from(value(2, 0)).min(config::MAX_WINDOW_PIXEL_DIMENSION),
                    }),
                    8 if has_resize_params => self.request_window(WindowRequest::ResizeChars {
                        rows: value(1, 1).min(config::MAX_ROWS as u16),
                        cols: value(2, 1).min(config::MAX_COLS as u16),
                    }),
                    _ => {}
                }
            }
            b'g' => self.clear_tab_stops(params.first().and_then(|v| *v).unwrap_or(0)),
            b'p' if intermediates == &b"!"[..] => self.reset(),
            b'p' if intermediates == &b"$"[..] => {
                // DECRPM: mode report. One reply per requested mode:
                // `CSI Ps ; Pv $ y` (ANSI) or `CSI ? Ps ; Pv $ y` (DEC
                // private), Pv = 0 unrecognized / 1 set / 2 reset.
                for mode in params.iter().filter_map(|v| *v) {
                    let value = self.mode_report_value(private, mode);
                    let reply = if private {
                        format!("\x1b[?{mode};{value}$y")
                    } else {
                        format!("\x1b[{mode};{value}$y")
                    };
                    self.push_response(reply.as_bytes());
                }
            }
            b'q' if private_prefix.is_none() && intermediates == &b" "[..] => {
                self.set_cursor_style(value(0, 0))
            }
            _ => {}
        }
    }
}

/// Parses a run of `;`-separated decimal integers starting at `*i`.
pub(super) fn sixel_ints(bytes: &[u8], i: &mut usize) -> Vec<i32> {
    let mut out = Vec::new();
    let mut current: Option<i32> = None;
    let mut negative = false;
    while *i < bytes.len() {
        match bytes[*i] {
            b'0'..=b'9' => {
                let digit = i32::from(bytes[*i] - b'0');
                current = Some(
                    current
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit),
                );
                *i += 1;
            }
            b'-' => {
                if current.is_some() {
                    break;
                }
                negative = true;
                *i += 1;
            }
            b';' => {
                out.push(if negative {
                    -current.unwrap_or(0)
                } else {
                    current.unwrap_or(0)
                });
                current = None;
                negative = false;
                *i += 1;
            }
            _ => break,
        }
    }
    if let Some(value) = current {
        out.push(if negative { -value } else { value });
    }
    out
}

pub(super) fn sixel_percent(value: i32) -> u8 {
    ((value.clamp(0, 100) * 255 + 50) / 100) as u8
}

/// Decodes a sixel payload (bytes after the `q`) into an RGBA image.
/// Supports the common subset: `#n;2;r;g;b` palette definitions (percent
/// RGB), `#n` palette selection, `"` raster attributes (height hint),
/// `!count` repeats, `$` carriage return and `-` next band. Other
/// colorspaces and introducers are skipped. Returns `None` for empty,
/// oversized, or all-transparent payloads.
/// Public for the fuzz target in `fuzz/`; mounting arbitrary payloads here
/// must stay panic-free and bounded (see `config::MAX_SIXEL_*`).
pub fn decode_sixel(payload: &[u8]) -> Option<SixelImage> {
    use std::collections::HashMap;
    let mut palette: HashMap<i32, [u8; 3]> = HashMap::new();
    let mut current: Option<[u8; 3]> = None;
    let mut rows: Vec<Vec<[u8; 4]>> = Vec::new();
    let (mut x, mut y) = (0usize, 0usize);
    let mut repeat: Option<usize> = None;
    // Total pixel writes including overwrites (`$` rewinds repaints the
    // same band repeatedly): the final-area check alone bounds neither
    // decode CPU nor the transient row allocation for rejected images.
    let mut pixel_writes = 0usize;
    let mut max_row_len = 0usize;
    let write_cap = config::MAX_SIXEL_PIXELS.saturating_mul(4);
    let mut i = 0usize;
    while i < payload.len() {
        match payload[i] {
            b'#' => {
                i += 1;
                let nums = sixel_ints(payload, &mut i);
                if nums.len() >= 5 && nums[1] == 2 {
                    let color = [
                        sixel_percent(nums[2]),
                        sixel_percent(nums[3]),
                        sixel_percent(nums[4]),
                    ];
                    if (0..=4096).contains(&nums[0]) {
                        palette.insert(nums[0], color);
                    }
                    current = Some(color);
                } else if nums.len() == 1 {
                    current = Some(palette.get(&nums[0]).copied().unwrap_or([0, 0, 0]));
                }
            }
            b'"' => {
                i += 1;
                let nums = sixel_ints(payload, &mut i);
                // Raster attributes: pan;pad;horizontal_size;vertical_size.
                if let Some(&declared) = nums.get(3) {
                    if declared > 0 {
                        let target = (declared as usize).min(config::MAX_SIXEL_DIMENSION);
                        while rows.len() < target {
                            rows.push(Vec::new());
                        }
                    }
                }
            }
            b'!' => {
                i += 1;
                let nums = sixel_ints(payload, &mut i);
                repeat = nums.first().and_then(|n| usize::try_from(*n).ok());
            }
            b'$' => {
                x = 0;
                i += 1;
            }
            b'-' => {
                y += 6;
                x = 0;
                i += 1;
                if y + 6 > config::MAX_SIXEL_DIMENSION {
                    return None;
                }
            }
            byte @ 63..=126 => {
                let bits = byte - 63;
                let count = repeat.take().unwrap_or(1);
                if x.saturating_add(count) > config::MAX_SIXEL_DIMENSION {
                    return None;
                }
                if let Some(color) = current {
                    for _ in 0..count {
                        for bit in 0..6 {
                            if bits & (1 << bit) != 0 {
                                pixel_writes = pixel_writes.saturating_add(1);
                                if pixel_writes > write_cap {
                                    return None;
                                }
                                let yy = y + bit;
                                if yy >= rows.len() {
                                    rows.resize(yy + 1, Vec::new());
                                }
                                if x >= rows[yy].len() {
                                    // Transient-area cap, checked before
                                    // growing the row: rows * width may
                                    // exceed the final pixel cap while the
                                    // image is being decoded.
                                    let candidate = max_row_len.max(x + 1);
                                    if rows.len().saturating_mul(candidate) > write_cap {
                                        return None;
                                    }
                                    max_row_len = candidate;
                                    rows[yy].resize(x + 1, [0, 0, 0, 0]);
                                }
                                rows[yy][x] = [color[0], color[1], color[2], 255];
                            }
                        }
                        x += 1;
                    }
                } else {
                    x += count;
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    while rows
        .last()
        .is_some_and(|row| row.iter().all(|px| px[3] == 0))
    {
        rows.pop();
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let height = rows.len();
    if width == 0 || height == 0 || width * height > config::MAX_SIXEL_PIXELS {
        return None;
    }
    let mut pixels = Vec::with_capacity(width * height);
    for row in &rows {
        for px in 0..width {
            pixels.push(row.get(px).copied().unwrap_or([0, 0, 0, 0]));
        }
    }
    Some(SixelImage {
        pixels,
        width,
        height,
        col: 0,
        row: 0,
    })
}
