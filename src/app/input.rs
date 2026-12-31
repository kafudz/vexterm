//! Keyboard/mouse input: shortcut resolution, key remapping, WM-chord
//! filtering, selection gestures and mouse reporting.

use super::*;

impl VextermApp {
    pub(super) fn input(&mut self, event: KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        // Defense in depth: events arriving around focus transitions (just
        // before Focused(false) / after Focused(true) resync) must not be
        // typed mid-workspace-switch.
        if !self.focused {
            return;
        }
        // Modifier and lock keys generate their own key events. They are not
        // terminal input: falling through would clear the active selection
        // while the user is still reaching for Ctrl+Shift+C/V, leaving nothing
        // to copy by the time the letter arrives.
        if is_modifier_key(&event.logical_key) {
            return;
        }

        // Window-manager chords must never reach the child. Super+key is
        // dwm's workspace/window switching; when focus lands on this window
        // mid-chord, the digit/letter can be delivered with SUPER active
        // (and the digit completing the chord is not always grabbed before
        // focus moves), which would otherwise be typed into the shell.
        // Alt+Tab gets the same treatment for switchers that bind it.
        if is_wm_chord(&event.logical_key, self.modifiers) {
            return;
        }

        // Ctrl+Shift+C/V are terminal-local shortcuts: they must never reach
        // the child as ^C/^V. Consume them even on auto-repeat, but only act
        // on the initial press so holding the key does not spam the clipboard.
        if let Some(shortcut) = clipboard_shortcut(&event, self.modifiers) {
            if !event.repeat {
                match shortcut {
                    ClipboardShortcut::Copy => self.copy_selection_to_clipboard(),
                    ClipboardShortcut::Paste => self.paste_clipboard(),
                }
            }
            return;
        }

        if !event.repeat {
            // st defaults: Ctrl+Shift+PgUp/PgDn/Home zoom, Ctrl+Shift+Y pastes PRIMARY.
            if self.modifiers.control_key()
                && self.modifiers.shift_key()
                && !self.modifiers.alt_key()
                && !self.modifiers.super_key()
            {
                match &event.logical_key {
                    Key::Named(NamedKey::PageUp) => {
                        self.change_font_size(Some(config::FONT_SIZE_STEP));
                        return;
                    }
                    Key::Named(NamedKey::PageDown) => {
                        self.change_font_size(Some(-config::FONT_SIZE_STEP));
                        return;
                    }
                    Key::Named(NamedKey::Home) => {
                        self.change_font_size(None);
                        return;
                    }
                    Key::Character(text) if text.as_str().eq_ignore_ascii_case("y") => {
                        self.paste_primary();
                        return;
                    }
                    Key::Character(text) if text.as_str().eq_ignore_ascii_case("f") => {
                        self.toggle_search();
                        return;
                    }
                    _ => {}
                }
            }
            if self.modifiers.control_key() && !self.modifiers.alt_key() {
                match &event.logical_key {
                    Key::Character(text) if text.as_str() == "+" || text.as_str() == "=" => {
                        self.change_font_size(Some(config::FONT_SIZE_STEP));
                        return;
                    }
                    Key::Character(text) if text.as_str() == "-" => {
                        self.change_font_size(Some(-config::FONT_SIZE_STEP));
                        return;
                    }
                    Key::Character(text) if text.as_str() == "0" => {
                        self.change_font_size(None);
                        return;
                    }
                    _ => {}
                }
            }
            if self.modifiers.shift_key()
                && matches!(&event.logical_key, Key::Named(NamedKey::Insert))
            {
                self.paste_primary();
                return;
            }
        }

        // Scrollback search consumes keys while active (typing edits the
        // query instead of reaching the child).
        if self.search_active {
            self.search_key(&event);
            return;
        }

        if self.modifiers.shift_key() {
            match &event.logical_key {
                Key::Named(NamedKey::PageUp) => {
                    let page = self.terminal.rows().saturating_sub(1) as isize;
                    self.terminal.scroll_view(page);
                    self.selection = None;
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::PageDown) => {
                    let page = self.terminal.rows().saturating_sub(1) as isize;
                    self.terminal.scroll_view(-page);
                    self.selection = None;
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::Home) => {
                    self.terminal.scroll_view(isize::MAX);
                    self.selection = None;
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::End) => {
                    self.terminal.scroll_to_bottom();
                    self.selection = None;
                    self.request_redraw();
                    return;
                }
                _ => {}
            }
        }

        // Configured key remaps (VEXTERM_KEYMAP) run after the built-in
        // shortcuts above, so copy/paste/zoom/scroll always win.
        let remapped = remapped_key_bytes(&event, self.modifiers);
        self.selection = None;
        self.autoscroll_direction = None;
        if self.terminal.scroll_to_bottom() {
            self.request_redraw();
        }
        if let Some(bytes) =
            remapped.or_else(|| key_bytes(&event, self.modifiers, self.terminal.app_cursor_keys()))
        {
            self.write_child(bytes);
        }
    }

    pub(super) fn start_selection(&mut self) {
        let point = self.mouse_cell();
        let now = Instant::now();
        let click_count = self
            .last_click
            .filter(|(at, previous, count)| {
                // st: 300 ms for the second click, 600 ms for the third.
                let timeout = if *count >= 2 {
                    config::TRIPLE_CLICK_TIMEOUT_MS
                } else {
                    config::DOUBLE_CLICK_TIMEOUT_MS
                };
                now.duration_since(*at) <= Duration::from_millis(timeout)
                    && previous.1 == point.1
                    && previous.0.abs_diff(point.0) <= 1
            })
            .map(|(_, _, count)| count.saturating_add(1).min(3))
            .unwrap_or(1);
        self.last_click = Some((now, point, click_count));
        self.selection_mode = if block_selection_requested(self.modifiers) {
            // Alt+drag (st) or Ctrl+Shift+drag makes a rectangular (block)
            // selection, latched for the whole drag even if the chord keys
            // are released mid-gesture.
            SelectionMode::Rectangular
        } else {
            match click_count {
                2 => SelectionMode::Word,
                3.. => SelectionMode::Line,
                _ => SelectionMode::Character,
            }
        };
        self.selection_anchor = (point.0, point.1 as isize);
        self.selection_active = self.selection_anchor;
        // A plain click only arms a drag: selecting the pressed cell at once
        // highlights it like a second cursor and overwrites PRIMARY on
        // release. Word and line clicks select immediately.
        self.selection = match self.selection_mode {
            SelectionMode::Word | SelectionMode::Line => Some(self.selection_for_point(point)),
            SelectionMode::Character | SelectionMode::Rectangular => None,
        };
        self.selection_dragging = true;
        self.autoscroll_direction = None;
        self.request_redraw();
    }

    pub(super) fn selection_for_point(&self, point: (usize, usize)) -> Selection {
        // The anchor row may be outside the viewport while drag-scrolling.
        // Clamp only for the visible/copyable portion.
        let anchor = visible_selection_anchor(
            self.selection_anchor,
            self.terminal.cols(),
            self.terminal.rows(),
        );
        selection_for_gesture(&self.terminal, anchor, point, self.selection_mode)
    }

    pub(super) fn update_selection(&mut self) {
        if !self.selection_dragging {
            return;
        }
        let point = self.mouse_cell();
        let active = (point.0, point.1 as isize);
        if !drag_selects(self.selection.is_some(), self.selection_anchor, active) {
            return;
        }
        self.selection_active = active;
        self.selection = Some(self.selection_for_point(point));
        self.request_redraw();
    }

    pub(super) fn finish_selection(&mut self) {
        if !self.selection_dragging {
            return;
        }
        self.selection_dragging = false;
        self.autoscroll_direction = None;
        self.copy_selection_to_primary();
        if self.behavior_copy_on_select() {
            self.copy_selection_to_clipboard();
        }
        self.request_redraw();
    }

    /// Scrolls the viewport while a selection drag is in progress without
    /// dropping the selection. The anchor follows the cell it started on so
    /// the gesture can extend beyond the visible screen; the active end stays
    /// under the pointer. Returns false when the viewport could not move.
    pub(super) fn scroll_selection_view(&mut self, lines: isize) -> bool {
        let old_offset = self.terminal.view_offset();
        if !self.terminal.scroll_view(lines) {
            return false;
        }
        let new_offset = self.terminal.view_offset();
        let delta = new_offset as isize - old_offset as isize;
        // Keep the anchor attached to the same text. Do not clamp: the
        // gesture may continue past the viewport and be clipped when drawn.
        self.selection_anchor.1 = self.selection_anchor.1.saturating_add(delta);
        true
    }

    pub(super) fn autoscroll_tick(&mut self) {
        if !self.selection_dragging {
            self.autoscroll_direction = None;
            return;
        }
        let Some(direction) = self.autoscroll_direction else {
            return;
        };
        if !self.scroll_selection_view(direction) {
            self.autoscroll_direction = None;
            return;
        }
        let active_row = if direction > 0 {
            0
        } else {
            self.terminal.rows() - 1
        };
        let point = (self.mouse_cell().0, active_row);
        self.selection_active = (point.0, point.1 as isize);
        self.selection = Some(self.selection_for_point(point));
        self.request_redraw();
    }

    pub(super) fn mouse_cell(&self) -> (usize, usize) {
        let (cell_width, cell_height) = self.renderer.cell_size();
        let border = self.renderer.border_px() as f64;
        let x = (self.cursor_position.0 - border).max(0.0);
        let y = (self.cursor_position.1 - border).max(0.0);
        let col = (x / cell_width.max(1) as f64).floor() as usize;
        let row = (y / cell_height.max(1) as f64).floor() as usize;
        (
            col.min(self.terminal.cols() - 1),
            row.min(self.terminal.rows() - 1),
        )
    }

    pub(super) fn mouse_modifiers(&self, button: u8) -> u8 {
        button | mouse_modifier_bits(self.modifiers)
    }

    pub(super) fn send_mouse_report(&mut self, code: u8, release: bool, motion: bool) {
        let (col, row) = self.mouse_cell();
        if let Some(report) =
            self.terminal
                .report_mouse(self.mouse_modifiers(code), col, row, release, motion)
        {
            self.write_child(report);
        }
    }

    pub(super) fn mouse_button(&mut self, state: ElementState, button: MouseButton) {
        if button == MouseButton::Left && state == ElementState::Released && self.selection_dragging
        {
            self.finish_selection();
            return;
        }
        let tracking = self.terminal.mouse_tracking();
        // Shift (and Alt for the left button, to start a block selection)
        // force local selection handling even when the application enabled
        // mouse reporting.
        let local_handling = tracking == MouseTracking::Disabled
            || self.modifiers.shift_key()
            || (self.modifiers.alt_key() && button == MouseButton::Left);
        if !local_handling {
            let Some(code) = mouse_button_code(button) else {
                return;
            };
            let index = code as usize;
            let Some(&was_pressed) = self.pressed_mouse_buttons.get(index) else {
                return;
            };
            let is_pressed = state == ElementState::Pressed;
            self.pressed_mouse_buttons[index] = is_pressed;
            if was_pressed == is_pressed {
                return;
            }
            match tracking {
                MouseTracking::X10 if state == ElementState::Pressed => {
                    self.send_mouse_report(code, false, false)
                }
                MouseTracking::X10 => {}
                _ => self.send_mouse_report(code, state == ElementState::Released, false),
            }
            return;
        }
        match (button, state) {
            (MouseButton::Left, ElementState::Pressed) => self.start_selection(),
            (MouseButton::Left, ElementState::Released) => self.finish_selection(),
            (MouseButton::Middle, ElementState::Pressed) => self.paste_primary(),
            _ => {}
        }
    }

    pub(super) fn mouse_motion(&mut self) {
        if self.selection_dragging {
            self.update_selection();
            return;
        }
        let tracking = self.terminal.mouse_tracking();
        if self.modifiers.shift_key() {
            return;
        }
        let code = self
            .pressed_mouse_buttons
            .iter()
            .position(|pressed| *pressed)
            .map(|index| index as u8);
        match tracking {
            MouseTracking::ButtonEvent if code.is_some() => {
                self.send_mouse_report(code.unwrap_or(3), false, true)
            }
            MouseTracking::AnyEvent => self.send_mouse_report(code.unwrap_or(3), false, true),
            _ => {}
        }
    }

    pub(super) fn mouse_wheel(&mut self, delta: MouseScrollDelta) {
        let delta_lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64,
            MouseScrollDelta::PixelDelta(position) => {
                position.y / self.renderer.cell_size().1.max(1) as f64
            }
        };
        if !delta_lines.is_finite() || delta_lines == 0.0 {
            return;
        }
        self.wheel_accumulator = (self.wheel_accumulator + delta_lines).clamp(-64.0, 64.0);
        let whole_lines = self.wheel_accumulator.trunc() as isize;
        if whole_lines == 0 {
            return;
        }
        self.wheel_accumulator -= whole_lines as f64;
        let steps = whole_lines.clamp(-16, 16);
        if self.selection_dragging {
            // Drag-scroll: keep the selection alive while the wheel walks
            // through history, so text spanning multiple screens can be
            // selected and copied in one gesture. An explicit local drag
            // takes precedence over application mouse reporting.
            if self.scroll_selection_view(steps.saturating_mul(3)) {
                let point = self.mouse_cell();
                self.selection_active = (point.0, point.1 as isize);
                self.selection = Some(self.selection_for_point(point));
                self.request_redraw();
            }
        } else if self.terminal.mouse_tracking() != MouseTracking::Disabled
            && !self.modifiers.shift_key()
        {
            let code = if steps > 0 { 64 } else { 65 };
            for _ in 0..steps.unsigned_abs() {
                self.send_mouse_report(code, false, false);
            }
        } else if self.terminal.scroll_view(steps.saturating_mul(3)) {
            self.selection = None;
            self.request_redraw();
        }
    }
}

/// Whether pointer motion during a press yields a selection: either one
/// already exists, or the pointer has left the pressed cell.
pub(super) fn drag_selects(selected: bool, anchor: (usize, isize), active: (usize, isize)) -> bool {
    selected || active != anchor
}

pub(super) fn visible_selection_anchor(
    anchor: (usize, isize),
    cols: usize,
    rows: usize,
) -> (usize, usize) {
    (
        anchor.0.min(cols.saturating_sub(1)),
        anchor.1.clamp(0, rows.saturating_sub(1) as isize) as usize,
    )
}

pub(super) fn selection_for_gesture(
    terminal: &Terminal,
    anchor: (usize, usize),
    point: (usize, usize),
    mode: SelectionMode,
) -> Selection {
    match mode {
        SelectionMode::Character => Selection::new(anchor, point),
        SelectionMode::Word => {
            let (anchor_start, anchor_end) = terminal.word_bounds(anchor);
            let (point_start, point_end) = terminal.word_bounds(point);
            if (anchor.1, anchor.0) <= (point.1, point.0) {
                Selection::new(anchor_start, point_end)
            } else {
                Selection::new(anchor_end, point_start)
            }
        }
        SelectionMode::Line => {
            let anchor_row = anchor.1.min(terminal.rows() - 1);
            let point_row = point.1.min(terminal.rows() - 1);
            if anchor_row <= point_row {
                Selection::new((0, anchor_row), (terminal.cols() - 1, point_row))
            } else {
                Selection::new((terminal.cols() - 1, anchor_row), (0, point_row))
            }
        }
        // Stored as a normalized corner-to-corner Selection; the renderer
        // draws the rectangle from `visible_selection_rect`, and copying
        // uses the signed anchor/active range. This placeholder keeps
        // `selection` Some so the gesture stays alive while dragging.
        SelectionMode::Rectangular => Selection::new(
            (anchor.0.min(point.0), anchor.1.min(point.1)),
            (anchor.0.max(point.0), anchor.1.max(point.1)),
        ),
    }
}

/// xterm mouse modifier bits (shift=4, meta/alt=8, control=16).
pub(super) fn mouse_modifier_bits(modifiers: ModifiersState) -> u8 {
    (if modifiers.shift_key() { 4 } else { 0 })
        | (if modifiers.alt_key() { 8 } else { 0 })
        | (if modifiers.control_key() { 16 } else { 0 })
}

pub(super) fn mouse_button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Back | MouseButton::Forward | MouseButton::Other(_) => None,
    }
}

/// Whether a drag starting with these modifiers should be a rectangular
/// (block) selection: Alt+drag is st's gesture, and Ctrl+Shift+drag is the
/// alternative for window managers that grab Alt+click themselves (stock
/// dwm binds Mod1+Button1 to movemouse, so the press never reaches the
/// terminal). Pure modifier state decides; the mode then latches for the drag.
pub(super) fn block_selection_requested(modifiers: ModifiersState) -> bool {
    modifiers.alt_key() || (modifiers.control_key() && modifiers.shift_key())
}

/// Key-remap configuration (`VEXTERM_KEYMAP` ): `;`-separated
/// `Key=sequence` entries, where Key is a named key (`F9`, `PageDown`,
/// `Delete`, ...) or a single character, and sequence supports the escapes
/// `\e \n \r \t \0 \\ \xNN`. Named-key remaps apply with any modifiers;
/// character remaps only apply to plain typing (no Ctrl/Alt), so built-in
/// control chords are never shadowed. Parsed once, bounded by
/// `config::MAX_KEY_REMAPS` / `MAX_KEY_REMAP_BYTES`.
pub(super) fn key_remaps() -> &'static std::collections::HashMap<String, Vec<u8>> {
    static CACHE: std::sync::OnceLock<std::collections::HashMap<String, Vec<u8>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        config::env_first(&["VEXTERM_KEYMAP"])
            .map(|spec| parse_key_remaps(&spec))
            .unwrap_or_default()
    })
}

#[doc(hidden)]
pub fn parse_key_remaps(spec: &str) -> std::collections::HashMap<String, Vec<u8>> {
    let mut map = std::collections::HashMap::new();
    for entry in spec.split(';') {
        if map.len() >= config::MAX_KEY_REMAPS {
            break;
        }
        let Some((key, sequence)) = entry.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        if let Some(bytes) = parse_escape_sequence(sequence.trim()) {
            map.insert(key.to_owned(), bytes);
        }
    }
    map
}

pub(super) fn parse_escape_sequence(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                'e' => out.push(0x1b),
                'n' => out.push(b'\n'),
                'r' => out.push(b'\r'),
                't' => out.push(b'\t'),
                '0' => out.push(0),
                '\\' => out.push(b'\\'),
                'x' => {
                    let hi = chars.next()?.to_digit(16)?;
                    let lo = chars.next()?.to_digit(16)?;
                    out.push(((hi << 4) | lo) as u8);
                }
                other => {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                }
            }
        } else {
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
        if out.len() > config::MAX_KEY_REMAP_BYTES {
            return None;
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub(super) fn remap_lookup(
    map: &std::collections::HashMap<String, Vec<u8>>,
    logical: &Key,
    control: bool,
    alt: bool,
) -> Option<Vec<u8>> {
    match logical {
        Key::Named(named) => map.get(&format!("{named:?}")).cloned(),
        Key::Character(text) if !control && !alt && text.chars().count() == 1 => {
            map.get(text.as_str()).cloned()
        }
        _ => None,
    }
}

pub(super) fn remapped_key_bytes(event: &KeyEvent, modifiers: ModifiersState) -> Option<Vec<u8>> {
    let map = key_remaps();
    if map.is_empty() {
        return None;
    }
    remap_lookup(
        map,
        &event.logical_key,
        modifiers.control_key(),
        modifiers.alt_key(),
    )
}

/// True for chords owned by the window manager: anything with Super held
/// (dwm workspace/window switching), and Alt+Tab. These are consumed
/// silently so WM keystrokes never leak into the shell as text.
pub(super) fn is_wm_chord(key: &Key, modifiers: ModifiersState) -> bool {
    modifiers.super_key() || (modifiers.alt_key() && matches!(key, Key::Named(NamedKey::Tab)))
}

/// True for keys that only alter modifier/lock state. These produce
/// `KeyboardInput` events but must not be treated as typed input.
pub(super) fn is_modifier_key(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::CapsLock
                | NamedKey::Control
                | NamedKey::Fn
                | NamedKey::FnLock
                | NamedKey::Hyper
                | NamedKey::Meta
                | NamedKey::NumLock
                | NamedKey::ScrollLock
                | NamedKey::Shift
                | NamedKey::Super
                | NamedKey::Symbol
                | NamedKey::SymbolLock
        )
    )
}

/// Resolves Ctrl+Shift+C / Ctrl+Shift+V from the logical key first, falling
/// back to the physical key when the backend reports a control character or
/// cannot identify the key.
///
/// Matching the logical key keeps the shortcuts correct on non-QWERTY layouts
/// (on Dvorak, for example, `C` is typed on the physical `J` key), while the
/// physical fallback covers X11/Wayland/IME paths that translate the combo to
/// `\x03`/`\x16`. A printable logical character that is not C or V is
/// authoritative, so a layout that types another letter on the physical C key
/// is not misread as a copy request.
pub(super) fn clipboard_shortcut(
    event: &KeyEvent,
    modifiers: ModifiersState,
) -> Option<ClipboardShortcut> {
    clipboard_shortcut_for(&event.physical_key, &event.logical_key, modifiers)
}

pub(super) fn clipboard_shortcut_for(
    physical: &PhysicalKey,
    logical: &Key,
    modifiers: ModifiersState,
) -> Option<ClipboardShortcut> {
    if !modifiers.control_key() || !modifiers.shift_key() {
        return None;
    }
    // Leave Ctrl+Shift+Alt/Super combinations to the desktop and child apps.
    if modifiers.alt_key() || modifiers.super_key() {
        return None;
    }
    if let Key::Character(text) = logical {
        if text.chars().next().is_some_and(|ch| !ch.is_control()) {
            return shortcut_for_letter(text.chars());
        }
    }
    match physical {
        PhysicalKey::Code(KeyCode::KeyC) => Some(ClipboardShortcut::Copy),
        PhysicalKey::Code(KeyCode::KeyV) => Some(ClipboardShortcut::Paste),
        _ => None,
    }
}

pub(super) fn shortcut_for_letter(
    mut chars: impl Iterator<Item = char>,
) -> Option<ClipboardShortcut> {
    match (chars.next(), chars.next()) {
        (Some(letter), None) if letter.eq_ignore_ascii_case(&'c') => Some(ClipboardShortcut::Copy),
        (Some(letter), None) if letter.eq_ignore_ascii_case(&'v') => Some(ClipboardShortcut::Paste),
        _ => None,
    }
}

/// st/xterm encodings for cursor, editing and function keys. With Shift, Alt
/// or Ctrl the xterm modifier parameter (`1 + shift + 2*alt + 4*ctrl`) is
/// added, e.g. Ctrl+Right is `ESC [ 1 ; 5 C`. F13-F24 are Shift+F1-F12 as in st.
pub(super) fn named_key_bytes(
    key: NamedKey,
    modifiers: ModifiersState,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    let modifier = 1
        + u8::from(modifiers.shift_key())
        + 2 * u8::from(modifiers.alt_key())
        + 4 * u8::from(modifiers.control_key());
    let modified = modifier > 1;
    let cursor = |letter: char| -> Vec<u8> {
        if modified {
            format!("\x1b[1;{modifier}{letter}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        }
    };
    let tilde = |number: u8| -> Vec<u8> {
        if modified {
            format!("\x1b[{number};{modifier}~").into_bytes()
        } else {
            format!("\x1b[{number}~").into_bytes()
        }
    };
    let ss3 = |letter: char| -> Vec<u8> {
        if modified {
            format!("\x1b[1;{modifier}{letter}").into_bytes()
        } else {
            format!("\x1bO{letter}").into_bytes()
        }
    };
    let bytes = match key {
        NamedKey::ArrowUp => cursor('A'),
        NamedKey::ArrowDown => cursor('B'),
        NamedKey::ArrowRight => cursor('C'),
        NamedKey::ArrowLeft => cursor('D'),
        NamedKey::Home if modified => cursor('H'),
        NamedKey::Home if app_cursor => b"\x1bOH".to_vec(),
        NamedKey::Home => b"\x1b[H".to_vec(),
        NamedKey::End if modified => cursor('F'),
        NamedKey::End if app_cursor => b"\x1bOF".to_vec(),
        NamedKey::End => b"\x1b[4~".to_vec(),
        NamedKey::Insert => tilde(2),
        NamedKey::Delete => tilde(3),
        NamedKey::PageUp => tilde(5),
        NamedKey::PageDown => tilde(6),
        NamedKey::F1 => ss3('P'),
        NamedKey::F2 => ss3('Q'),
        NamedKey::F3 => ss3('R'),
        NamedKey::F4 => ss3('S'),
        NamedKey::F5 => tilde(15),
        NamedKey::F6 => tilde(17),
        NamedKey::F7 => tilde(18),
        NamedKey::F8 => tilde(19),
        NamedKey::F9 => tilde(20),
        NamedKey::F10 => tilde(21),
        NamedKey::F11 => tilde(23),
        NamedKey::F12 => tilde(24),
        NamedKey::F13 => b"\x1b[1;2P".to_vec(),
        NamedKey::F14 => b"\x1b[1;2Q".to_vec(),
        NamedKey::F15 => b"\x1b[1;2R".to_vec(),
        NamedKey::F16 => b"\x1b[1;2S".to_vec(),
        NamedKey::F17 => b"\x1b[15;2~".to_vec(),
        NamedKey::F18 => b"\x1b[17;2~".to_vec(),
        NamedKey::F19 => b"\x1b[18;2~".to_vec(),
        NamedKey::F20 => b"\x1b[19;2~".to_vec(),
        NamedKey::F21 => b"\x1b[20;2~".to_vec(),
        NamedKey::F22 => b"\x1b[21;2~".to_vec(),
        NamedKey::F23 => b"\x1b[23;2~".to_vec(),
        NamedKey::F24 => b"\x1b[24;2~".to_vec(),
        _ => return None,
    };
    Some(bytes)
}

pub(super) fn key_bytes(
    event: &KeyEvent,
    modifiers: ModifiersState,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    key_bytes_for(
        &event.logical_key,
        event.text.as_deref(),
        modifiers,
        app_cursor,
    )
}

/// Pure form of [`key_bytes`], split out so the full keyboard/modifier
/// reporting matrix can be unit-tested without constructing winit events.
pub(super) fn key_bytes_for(
    logical_key: &Key,
    text: Option<&str>,
    modifiers: ModifiersState,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    let control = modifiers.control_key();
    let alt = modifiers.alt_key();
    let shift = modifiers.shift_key();
    if let Key::Named(named) = logical_key {
        if let Some(bytes) = named_key_bytes(*named, modifiers, app_cursor) {
            return Some(bytes);
        }
    }
    let mut bytes = match logical_key {
        Key::Named(NamedKey::Enter) => b"\r".to_vec(),
        // Ctrl+Backspace is conventionally ^H so shells can bind it to
        // backward-kill-word; plain Backspace stays DEL (0x7f).
        Key::Named(NamedKey::Backspace) if control => vec![0x08],
        Key::Named(NamedKey::Backspace) => vec![0x7f],
        Key::Named(NamedKey::Tab) if shift => b"\x1b[Z".to_vec(),
        Key::Named(NamedKey::Tab) => b"\t".to_vec(),
        Key::Named(NamedKey::Escape) => vec![0x1b],
        Key::Character(text) if control => {
            let mut out = Vec::new();
            for ch in text.chars() {
                let code = match ch.to_ascii_uppercase() {
                    '@' | ' ' => Some(0),
                    'A'..='Z' => Some((ch.to_ascii_uppercase() as u8) - b'@'),
                    '[' => Some(0x1b),
                    '\\' => Some(0x1c),
                    ']' => Some(0x1d),
                    '^' => Some(0x1e),
                    '_' => Some(0x1f),
                    '?' => Some(0x7f),
                    _ => None,
                };
                if let Some(code) = code {
                    out.push(code);
                }
            }
            out
        }
        _ if !control => text
            .map(|text| text.as_bytes().to_vec())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    if bytes.is_empty() {
        return None;
    }
    // Delete already carries Alt in its modifier parameter; do not also
    // prefix ESC, which would send a spurious extra escape.
    if alt && !matches!(logical_key, Key::Named(NamedKey::Delete)) {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

impl VextermApp {
    /// Ctrl+Shift+F: enter search mode (saving the current selection).
    /// Toggling again keeps the highlighted match as a normal selection.
    pub(super) fn toggle_search(&mut self) {
        if self.search_active {
            self.exit_search(false);
        } else {
            self.saved_selection = (
                self.selection,
                self.selection_anchor,
                self.selection_active,
                self.selection_mode,
            );
            self.search_active = true;
            self.search_query.clear();
            self.search_matches.clear();
            self.search_current = None;
            self.update_search_status();
            self.request_redraw();
        }
    }

    fn exit_search(&mut self, restore_selection: bool) {
        self.search_active = false;
        if restore_selection {
            let (selection, anchor, active, mode) = self.saved_selection;
            self.selection = selection;
            self.selection_anchor = anchor;
            self.selection_active = active;
            self.selection_mode = mode;
        }
        self.search_query.clear();
        self.search_matches.clear();
        self.search_current = None;
        self.search_status.clear();
        self.request_redraw();
    }

    fn search_key(&mut self, event: &KeyEvent) {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.exit_search(true);
                return;
            }
            Key::Named(NamedKey::Enter) => {
                self.search_step(true);
                return;
            }
            Key::Named(NamedKey::F3) => {
                self.search_step(!self.modifiers.shift_key());
                return;
            }
            Key::Named(NamedKey::Backspace) => {
                self.search_query.pop();
                self.refresh_search();
                return;
            }
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("c") =>
            {
                self.exit_search(true);
                return;
            }
            Key::Character(text)
                if !self.modifiers.control_key()
                    && !self.modifiers.alt_key()
                    && !self.modifiers.super_key() =>
            {
                for ch in text.chars() {
                    if !ch.is_control() {
                        self.search_query.push(ch);
                    }
                }
                self.refresh_search();
            }
            _ => {}
        }
        self.request_redraw();
    }

    fn refresh_search(&mut self) {
        self.search_matches = if self.search_query.is_empty() {
            Vec::new()
        } else {
            self.terminal.search(&self.search_query)
        };
        self.search_current = if self.search_matches.is_empty() {
            None
        } else {
            Some(0)
        };
        self.highlight_search_match();
    }

    fn search_step(&mut self, forward: bool) {
        self.search_current =
            search_step_index(self.search_current, self.search_matches.len(), forward);
        self.highlight_search_match();
        self.request_redraw();
    }

    fn highlight_search_match(&mut self) {
        if let Some(index) = self.search_current {
            if let Some(found) = self.search_matches.get(index).copied() {
                let row = self.terminal.reveal_line(found.line);
                let row_usize = row.max(0) as usize;
                let last_col = (found.col + found.len.saturating_sub(1))
                    .min(self.terminal.cols().saturating_sub(1));
                self.selection_mode = SelectionMode::Character;
                self.selection_anchor = (found.col, row);
                self.selection_active = (last_col, row);
                self.selection = Some(Selection::new(
                    (found.col, row_usize),
                    (last_col, row_usize),
                ));
            }
        }
        self.update_search_status();
    }

    fn update_search_status(&mut self) {
        self.search_status = if self.search_matches.is_empty() {
            format!("Search: {} (no matches)", self.search_query)
        } else {
            format!(
                "Search: {} ({}/{})",
                self.search_query,
                self.search_current.map_or(0, |i| i + 1),
                self.search_matches.len()
            )
        };
    }
}

/// Cycles a search-match index with wraparound. Pure so the navigation
/// semantics are unit-testable without a window.
pub(super) fn search_step_index(
    current: Option<usize>,
    len: usize,
    forward: bool,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    // No current match yet: forward lands on the first match, backward
    // on the last.
    let Some(current) = current else {
        return Some(if forward { 0 } else { len - 1 });
    };
    let current = current.min(len - 1);
    Some(if forward {
        (current + 1) % len
    } else if current == 0 {
        len - 1
    } else {
        current - 1
    })
}
