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
                    match result {
                        Ok(()) => {
                            // A child program overwriting the user's
                            // clipboard (especially PRIMARY, which a later
                            // middle-click pastes into the shell) must not
                            // happen silently: surface it like other
                            // security-relevant events.
                            let what = match selection {
                                ClipboardSelection::Clipboard => "clipboard",
                                ClipboardSelection::Primary => "primary selection",
                            };
                            eprintln!("vexterm: OSC 52 wrote the {what}");
                            self.alert_title(format!("vexterm: OSC 52 wrote the {what}"));
                        }
                        Err(error) => {
                            eprintln!("vexterm: OSC 52 clipboard write failed: {error}");
                        }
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
        let path = printer_file_path_from(
            config::env_first_os(&["VEXTERM_PRINTER_FILE"]),
            std::env::var_os("XDG_RUNTIME_DIR"),
        );
        match open_printer_file(&path) {
            Ok(file) => {
                self.printer_open_warned = false;
                match append_printer_output_with_cap(&file, &output, config::MAX_PRINTER_FILE_BYTES)
                {
                    Ok(written) if written < output.len() => {
                        eprintln!(
                            "vexterm: printer file size limit ({} bytes) reached;                              dropped {} spooled bytes",
                            config::MAX_PRINTER_FILE_BYTES,
                            output.len() - written
                        );
                        self.alert_title("vexterm: printer file size limit reached".to_owned());
                    }
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!("vexterm: printer write failed: {error}");
                        // stderr is invisible inside a terminal: also surface it
                        // in the window title (shown by the window manager bar).
                        self.alert_title(format!("vexterm: printer write failed: {error}"));
                    }
                }
            }
            Err(error) => {
                if !self.printer_open_warned {
                    self.printer_open_warned = true;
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

/// Resolves the printer spool path from the override and XDG runtime dir
/// values. A relative `XDG_RUNTIME_DIR` is ignored (the spec requires an
/// absolute path): honoring one would spool screen text into whatever
/// directory the terminal happened to be launched from.
pub(super) fn printer_file_path_from(
    override_path: Option<std::ffi::OsString>,
    xdg_runtime_dir: Option<std::ffi::OsString>,
) -> std::path::PathBuf {
    if let Some(path) = override_path {
        return std::path::PathBuf::from(path);
    }
    match xdg_runtime_dir {
        Some(dir) if !std::path::Path::new(&dir).is_absolute() => {
            std::path::PathBuf::from("/tmp/vexterm-printer.log")
        }
        Some(dir) => std::path::PathBuf::from(dir).join("vexterm-printer.log"),
        None => std::path::PathBuf::from("/tmp/vexterm-printer.log"),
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
        #[cfg(unix)]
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

/// Appends `output` to the printer file without letting the file grow
/// past `cap` bytes. DEC printer output is generated by the child
/// program, so the in-memory spool bound alone does not stop a program
/// from appending to the spool file forever (the default location is in
/// `$XDG_RUNTIME_DIR`, frequently tmpfs). Returns the bytes written; a
/// short write at a UTF-8 boundary means the cap was reached.
pub(super) fn append_printer_output_with_cap(
    mut file: &std::fs::File,
    output: &str,
    cap: u64,
) -> std::io::Result<usize> {
    use std::io::Write;
    let current = file.metadata()?.len();
    let room = cap.saturating_sub(current);
    let room = usize::try_from(room).unwrap_or(usize::MAX);
    let mut end = output.len().min(room);
    while end > 0 && !output.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &output[..end];
    file.write_all(prefix.as_bytes())?;
    Ok(prefix.len())
}

/// Opens the `-o` session-log file with the same hardening as the printer
/// spool: created mode 0600, `O_NOFOLLOW` (a pre-planted symlink cannot
/// redirect truncation onto a victim file), regular files must be owned
/// by the current user, and non-regular files are refused — except
/// character devices such as `/dev/null`, which stay usable as a sink.
/// The file is truncated like st's `-o` log.
pub fn open_private_log_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        #[cfg(unix)]
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
        if metadata.file_type().is_char_device() {
            return Ok(file);
        }
        if !metadata.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "session log path is not a regular file",
            ));
        }
        if metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "session log file is owned by another user",
            ));
        }
        if metadata.permissions().mode() & 0o077 != 0 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
    }
    #[cfg(not(unix))]
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "session log path is not a regular file",
        ));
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

/// Sanitizes pasted text (strips ESC and C0/C1/DEL controls, keeping tab
/// and newline; unbracketed paste converts LF to CR) and returns the
/// payload plus whether the input was truncated to
/// `config::MAX_PASTE_BYTES` (after sanitization), so callers can surface
/// the truncation instead of silently dropping the tail.
pub(super) fn bounded_paste_payload(text: &str, bracketed: bool) -> (Vec<u8>, bool) {
    // Sanitize in a single streaming pass that stops at the byte cap
    // instead of materializing a second full-size copy of what may be a
    // very large clipboard selection (the clipboard read itself already
    // allocated one copy). Whole chars are accumulated, so the result is
    // the same char-boundary-truncated prefix the two-pass version built.
    let mut sanitized = String::new();
    let mut truncated = false;
    for ch in text.chars() {
        let mapped = match ch {
            '\t' => Some('\t'),
            '\n' => Some(if bracketed { '\n' } else { '\r' }),
            _ if !ch.is_control() => Some(ch),
            _ => None,
        };
        let Some(mapped) = mapped else { continue };
        let needed = mapped.len_utf8();
        if sanitized.len() + needed > config::MAX_PASTE_BYTES {
            truncated = true;
            break;
        }
        sanitized.push(mapped);
    }
    // Anything left unexamined after an early stop also means truncation
    // only if it would have survived sanitization; the loop above already
    // flagged the first char that did not fit, which is equivalent.
    if sanitized.is_empty() {
        return (Vec::new(), truncated);
    }
    let mut bytes =
        Vec::with_capacity(
            sanitized
                .len()
                .saturating_add(if bracketed { 12 } else { 0 }),
        );
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    bytes.extend_from_slice(sanitized.as_bytes());
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
    (bytes, truncated)
}
