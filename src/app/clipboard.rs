//! Clipboard operations: selection text extraction for copy, CLIPBOARD and
//! PRIMARY paste, OSC 52 servicing, printer spool flushing.

use super::*;

impl VextermApp {
    pub(super) fn ensure_clipboard(&mut self) -> bool {
        if self.clipboard.is_none() {
            self.clipboard = Clipboard::new().ok();
        }
        self.clipboard.is_some()
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        self.selection?;
        let anchor = self.selection_anchor;
        let active = self.selection_active;
        if self.selection_mode == SelectionMode::Rectangular {
            let text = self.terminal.selection_text_rect(anchor, active);
            return if text.is_empty() { None } else { Some(text) };
        }
        let (start, end) = match self.selection_mode {
            SelectionMode::Character => (anchor, active),
            SelectionMode::Word => {
                let (anchor_start, anchor_end) = self.terminal.word_bounds_at(anchor);
                let (active_start, active_end) = self.terminal.word_bounds_at(active);
                if (anchor.1, anchor.0) <= (active.1, active.0) {
                    (anchor_start, active_end)
                } else {
                    (active_start, anchor_end)
                }
            }
            SelectionMode::Line => (
                (0, anchor.1),
                (self.terminal.cols().saturating_sub(1), active.1),
            ),
            // Handled by the rectangular branch above.
            SelectionMode::Rectangular => (anchor, active),
        };
        let (start, end) = if (start.1, start.0) <= (end.1, end.0) {
            (start, end)
        } else {
            (end, start)
        };
        let text = if start.1 >= 0 && end.1 < self.terminal.rows() as isize {
            let selection = Selection::new((start.0, start.1 as usize), (end.0, end.1 as usize));
            self.terminal.selection_text(selection)
        } else {
            self.terminal.selection_text_range(start, end)
        };
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// The on-screen rectangle for an Alt-drag block selection, clipped to
    /// the viewport. Copying uses the full signed anchor/active range via
    /// `selection_text_rect`, so scrolled-off rows are still included.
    pub(super) fn visible_selection_rect(&self) -> Option<RectSelection> {
        if self.selection_mode != SelectionMode::Rectangular || self.selection.is_none() {
            return None;
        }
        let max_col = self.terminal.cols().saturating_sub(1);
        let max_row = self.terminal.rows().saturating_sub(1) as isize;
        let (a_col, a_row) = self.selection_anchor;
        let (b_col, b_row) = self.selection_active;
        Some((
            (
                a_col.min(b_col).min(max_col),
                a_row.min(b_row).clamp(0, max_row) as usize,
            ),
            (
                a_col.max(b_col).min(max_col),
                a_row.max(b_row).clamp(0, max_row) as usize,
            ),
        ))
    }

    pub(super) fn copy_selection_to_primary(&mut self) {
        let Some(text) = self.selected_text() else {
            return;
        };
        if !self.ensure_clipboard() {
            return;
        }
        if let Some(clipboard) = self.clipboard.as_mut() {
            if let Err(error) = clipboard
                .set()
                .clipboard(LinuxClipboardKind::Primary)
                .text(text)
            {
                eprintln!("vexterm: primary selection copy failed: {error}");
            }
        }
    }

    pub(super) fn copy_selection_to_clipboard(&mut self) {
        let Some(text) = self.selected_text() else {
            return;
        };
        if !self.ensure_clipboard() {
            return;
        }
        if let Some(clipboard) = self.clipboard.as_mut() {
            if let Err(error) = clipboard.set_text(text) {
                eprintln!("vexterm: clipboard copy failed: {error}");
            }
        }
    }

    pub(super) fn paste_clipboard(&mut self) {
        if !self.ensure_clipboard() {
            return;
        }
        let text = self
            .clipboard
            .as_mut()
            .and_then(|clipboard| clipboard.get_text().ok());
        if let Some(text) = text {
            self.paste_text(&text);
        }
    }

    pub(super) fn paste_primary(&mut self) {
        if !self.ensure_clipboard() {
            return;
        }
        let text = self.clipboard.as_mut().and_then(|clipboard| {
            clipboard
                .get()
                .clipboard(LinuxClipboardKind::Primary)
                .text()
                .ok()
        });
        if let Some(text) = text {
            self.paste_text(&text);
        }
    }

    pub(super) fn process_osc52_requests(&mut self) {
        for request in self.terminal.take_clipboard_requests() {
            match request {
                ClipboardRequest::Set { selection, text } if self.osc52_policy.allows_write() => {
                    if !self.ensure_clipboard() {
                        continue;
                    }
                    let Some(clipboard) = self.clipboard.as_mut() else {
                        continue;
                    };
                    let result = match selection {
                        ClipboardSelection::Clipboard => clipboard.set_text(text),
                        ClipboardSelection::Primary => clipboard
                            .set()
                            .clipboard(LinuxClipboardKind::Primary)
                            .text(text),
                    };
                    if let Err(error) = result {
                        eprintln!("vexterm: OSC 52 clipboard write failed: {error}");
                    }
                }
                ClipboardRequest::Get { selection } if self.osc52_policy.allows_read() => {
                    let text = if self.ensure_clipboard() {
                        self.clipboard
                            .as_mut()
                            .and_then(|clipboard| match selection {
                                ClipboardSelection::Clipboard => clipboard.get_text().ok(),
                                ClipboardSelection::Primary => clipboard
                                    .get()
                                    .clipboard(LinuxClipboardKind::Primary)
                                    .text()
                                    .ok(),
                            })
                    } else {
                        None
                    };
                    self.write_child(osc52_response(
                        selection,
                        text.as_deref().unwrap_or_default(),
                    ));
                }
                ClipboardRequest::Get { selection } => {
                    self.write_child(osc52_response(selection, ""));
                }
                ClipboardRequest::Set { .. } => {}
            }
        }
    }

    /// Appends drained DEC-printer output to the printer file.
    ///
    /// The default location is `$XDG_RUNTIME_DIR/vexterm-printer.log` (per-user,
    /// mode 0700 by spec) falling back to `/tmp`. The file is opened with
    /// `O_NOFOLLOW` and mode 0600 so a pre-planted symlink in a shared
    /// directory cannot redirect terminal output (screen text) into another
    /// user's file; a symlink at the path makes the open fail instead.
    pub(super) fn flush_printer_output(&mut self) {
        let output = self.terminal.take_printer_output();
        if output.is_empty() {
            return;
        }
        let path = config::env_first_os(&["VEXTERM_PRINTER_FILE"])
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| match std::env::var_os("XDG_RUNTIME_DIR") {
                Some(dir) if !dir.is_empty() => {
                    std::path::PathBuf::from(dir).join("vexterm-printer.log")
                }
                _ => std::path::PathBuf::from("/tmp/vexterm-printer.log"),
            });
        use std::io::Write;
        match open_printer_file(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(output.as_bytes()) {
                    eprintln!("vexterm: printer write failed: {error}");
                    // stderr is invisible inside a terminal: also surface it
                    // in the window title (shown by the window manager bar).
                    self.alert_title(format!("vexterm: printer write failed: {error}"));
                }
            }
            Err(error) => {
                eprintln!(
                    "vexterm: could not open printer file {}: {error}",
                    path.to_string_lossy()
                );
                self.alert_title(format!(
                    "vexterm: printer file {}: {error}",
                    path.to_string_lossy()
                ));
            }
        }
    }

    pub(super) fn paste_text(&mut self, text: &str) {
        let (bytes, truncated) = bounded_paste_payload(text, self.terminal.bracketed_paste());
        if truncated {
            eprintln!(
                "vexterm: paste truncated to {} bytes",
                config::MAX_PASTE_BYTES
            );
            self.alert_title(format!(
                "vexterm: paste truncated to {} bytes",
                config::MAX_PASTE_BYTES
            ));
        }
        if bytes.is_empty() {
            return;
        }
        self.selection = None;
        self.autoscroll_direction = None;
        self.terminal.scroll_to_bottom();
        self.write_child(bytes);
        self.request_redraw();
    }
}

/// Opens the printer spool file without following symlinks, creates it
/// privately (0600), and refuses pre-existing files that are not regular
/// files owned by the current user. A pre-existing file owned by the
/// current user is tightened to 0600 before writing. In a shared directory
/// like `/tmp`, an attacker could otherwise pre-create a readable file (or
/// FIFO/hardlink) and receive screen text written by the terminal via DEC
/// printer output.
pub(super) fn open_printer_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        // O_NOFOLLOW refuses a symlink at the path; O_NONBLOCK keeps a
        // pre-planted FIFO in a shared directory from blocking the UI thread
        // during open (the metadata check below then rejects it). The flag
        // values differ per architecture, so take them from libc instead of
        // hardcoding constants. Both are no-ops for a regular file.
        #[cfg(target_os = "linux")]
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "printer path is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // An attacker can pre-create a private-looking file in /tmp owned by
        // themselves; only append when the inode belongs to our effective
        // user.
        if metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "printer file is owned by another user",
            ));
        }
        // `mode(0600)` only applies when creating a file; tighten an
        // existing own file (e.g. one left by an older version) via fchmod on
        // the open descriptor so there is no path race.
        if metadata.permissions().mode() & 0o077 != 0 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(file)
}

pub(super) fn osc52_response(selection: ClipboardSelection, text: &str) -> Vec<u8> {
    let mut end = text.len().min(config::MAX_OSC52_BYTES);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    let input = text.get(..end).unwrap_or_default().as_bytes();
    let encoded = crate::parser::base64_encode(input);
    let mut response = Vec::with_capacity(encoded.len().saturating_add(16));
    response.extend_from_slice(b"\x1b]52;");
    response.push(match selection {
        ClipboardSelection::Clipboard => b'c',
        ClipboardSelection::Primary => b'p',
    });
    response.push(b';');
    response.extend_from_slice(&encoded);
    response.extend_from_slice(b"\x1b\\");
    response
}

/// Strips characters that must never reach the child through a paste: ESC
/// (which would let pasted text smuggle escape sequences — including a
/// fake `ESC[201~` that ends bracketed paste early) and C0/C1/DEL controls,
/// keeping only tab and newline like xterm/VTE. Applied to every paste
/// path, bracketed or not.
pub(super) fn sanitize_paste_text(text: &str, bracketed: bool) -> String {
    // Bracketed paste keeps LF verbatim; unbracketed paste converts LF to
    // CR (xterm/VTE behaviour: CR is what shells treat as Enter).
    text.chars()
        .filter_map(|ch| match ch {
            '\t' => Some('\t'),
            '\n' => Some(if bracketed { '\n' } else { '\r' }),
            _ if !ch.is_control() => Some(ch),
            _ => None,
        })
        .collect()
}

/// Returns the paste payload and whether the input was truncated to
/// `config::MAX_PASTE_BYTES` (after sanitization), so callers can surface
/// the truncation instead of silently dropping the tail.
pub(super) fn bounded_paste_payload(text: &str, bracketed: bool) -> (Vec<u8>, bool) {
    let sanitized = sanitize_paste_text(text, bracketed);
    let truncated = sanitized.len() > config::MAX_PASTE_BYTES;
    let mut end = sanitized.len().min(config::MAX_PASTE_BYTES);
    while !sanitized.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    if end == 0 {
        return (Vec::new(), truncated);
    }
    let paste = sanitized.get(..end).unwrap_or_default();
    let mut bytes = Vec::with_capacity(paste.len().saturating_add(if bracketed { 12 } else { 0 }));
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    bytes.extend_from_slice(paste.as_bytes());
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
    (bytes, truncated)
}
