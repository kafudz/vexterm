use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arboard::{Clipboard, GetExtLinux, LinuxClipboardKind, SetExtLinux};
use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, OwnedDisplayHandle};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::config;
use crate::config_file::LoadedConfig;
use crate::parser::VtParser;
use crate::pty::{PtySession, UiEvent};
use crate::render::{RectSelection, Renderer};
use crate::terminal::{
    ClipboardRequest, ClipboardSelection, CursorShape, MouseTracking, SearchMatch, Selection,
    Terminal, WindowRequest,
};

mod clipboard;
pub use clipboard::open_private_log_file;
mod input;
mod window;

#[doc(hidden)]
pub use input::parse_key_remaps;
pub use window::cursor_shape_from_name;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionMode {
    Character,
    Word,
    Line,
    Rectangular,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Osc52Policy {
    Disabled,
    Write,
    ReadWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipboardShortcut {
    Copy,
    Paste,
}

impl Osc52Policy {
    fn from_environment() -> Self {
        match config::env_first(&["VEXTERM_OSC52"]).as_deref() {
            Some("write") => Self::Write,
            Some("read-write") => Self::ReadWrite,
            _ => Self::Disabled,
        }
    }
    fn allows_write(self) -> bool {
        matches!(self, Self::Write | Self::ReadWrite)
    }
    fn allows_read(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

/// Window-manager facing options from st's `-c`, `-n`, `-g` and `-w` flags.
#[derive(Clone, Debug, Default)]
pub struct WindowOptions {
    /// WM_CLASS class (`-c`).
    pub class: Option<String>,
    /// WM_CLASS instance (`-n`).
    pub name: Option<String>,
    /// Initial window position from `-g ...+X+Y`.
    pub position: Option<(i32, i32)>,
    /// X11 window id to embed into (`-w`).
    pub embed: Option<u32>,
}

fn apply_window_options(attributes: WindowAttributes, options: &WindowOptions) -> WindowAttributes {
    let mut attributes = attributes;
    #[cfg(target_os = "linux")]
    {
        use winit::platform::x11::WindowAttributesExtX11;
        let general = options
            .class
            .clone()
            .unwrap_or_else(|| config::APP_NAME.to_owned());
        let instance = options
            .name
            .clone()
            .unwrap_or_else(|| config::APP_NAME.to_owned());
        attributes = attributes.with_name(general, instance);
        if let Some(parent) = options.embed {
            attributes = attributes.with_embed_parent_window(parent);
        }
    }
    if let Some((x, y)) = options.position {
        attributes = attributes.with_position(PhysicalPosition::new(x, y));
    }
    attributes
}

pub struct VextermApp {
    window_options: WindowOptions,
    context: Context<OwnedDisplayHandle>,
    window: Option<Arc<Window>>,
    surface: Option<Surface<OwnedDisplayHandle, Arc<Window>>>,
    renderer: Renderer,
    terminal: Terminal,
    parser: VtParser,
    pty: PtySession,
    modifiers: ModifiersState,
    cursor_position: (f64, f64),
    pressed_mouse_buttons: [bool; 3],
    wheel_accumulator: f64,
    selection: Option<Selection>,
    selection_dragging: bool,
    // The anchor and active ends are viewport-relative like `Selection`, but
    // their rows are signed so drag-scroll can keep extending beyond the
    // visible screen. The drawn selection is clipped to the viewport; copying
    // uses the full range.
    selection_anchor: (usize, isize),
    selection_active: (usize, isize),
    selection_mode: SelectionMode,
    last_click: Option<(Instant, (usize, usize), u8)>,
    autoscroll_direction: Option<isize>,
    clipboard: Option<Clipboard>,
    osc52_policy: Osc52Policy,
    exit_message: Option<String>,
    focused: bool,
    cursor_blink_on: bool,
    next_cursor_blink: Instant,
    ime_preedit: Option<String>,
    // Frame pacing: coalesce PTY-driven redraws to ~60 Hz.
    last_frame: Instant,
    /// Last grid sync (resize reflow is expensive with full scrollback);
    /// drag-resize events are coalesced to at most one sync per frame.
    last_sync: Instant,
    pending_resize: Option<(u32, u32)>,
    /// Set once the X11 window attributes have been accepted.
    x11_configured: bool,
    /// Transient alert title (dropped input, recovered panics, printer /
    /// paste failures) shown instead of the terminal's real title for a
    /// few seconds. Kept separate from `terminal.title()`: the child's
    /// title (including a `-t` initial title) is never overwritten, child
    /// title updates during the alert window are picked up on expiry,
    /// and the real title is restored automatically afterwards.
    title_alert: Option<(String, Instant)>,
    redraw_pending: bool,
    // Cached viewport blink scan; refreshed once per frame instead of on
    // every event-loop iteration.
    blink_text_present: bool,
    // After a zoom we ask the window for a new pixel size (preserving the
    // grid). Tiling window managers ignore that request, so no `Resized`
    // event ever re-derives cols/rows from the new cell size and the PTY
    // would keep reporting the old geometry. This records (deadline, pixel
    // size before the zoom): if the deadline passes with the size unchanged,
    // the grid is re-synced to the current window size.
    zoom_resync: Option<(Instant, PhysicalSize<u32>)>,
    /// Persistent configuration (file + load mtime) for behavior flags and
    /// runtime reload of safe settings. None until main installs it.
    loaded_config: Option<LoadedConfig>,
    last_config_poll: Instant,
    /// Scrollback search state (Ctrl+Shift+F).
    search_active: bool,
    search_query: String,
    search_matches: Vec<SearchMatch>,
    search_current: Option<usize>,
    search_status: String,
    saved_selection: (
        Option<Selection>,
        (usize, isize),
        (usize, isize),
        SelectionMode,
    ),
    /// confirm_close arming: first close request arms, second exits.
    close_armed_at: Option<Instant>,
    /// Update-time profiling (VEXTERM_PROFILE): parser advance time is
    /// accumulated separately from renderer time so the two costs can be
    /// told apart in logs.
    profile_enabled: bool,
    profile_batches: u64,
    profile_update_ns: u64,
    profile_update_max_ns: u64,
    /// Printer-file open failures are reported once until a flush succeeds
    /// again; a child flooding printer sequences against a broken path
    /// must not pace a syscall + log + title update per chunk.
    printer_open_warned: bool,
}

/// Drops an expired title alert. Split out so expiry semantics (alert
/// never touches the terminal's stored title; the child's latest title
/// wins after expiry) can be unit-tested without a window.
pub(super) fn expire_title_alert(alert: &mut Option<(String, Instant)>) {
    if alert
        .as_ref()
        .is_some_and(|(_, until)| Instant::now() >= *until)
    {
        *alert = None;
    }
}

impl VextermApp {
    pub fn new(
        context: Context<OwnedDisplayHandle>,
        renderer: Renderer,
        terminal: Terminal,
        pty: PtySession,
    ) -> Self {
        Self {
            window_options: WindowOptions::default(),
            context,
            window: None,
            surface: None,
            renderer,
            terminal,
            parser: VtParser::new(),
            pty,
            modifiers: ModifiersState::empty(),
            cursor_position: (0.0, 0.0),
            pressed_mouse_buttons: [false; 3],
            wheel_accumulator: 0.0,
            selection: None,
            selection_dragging: false,
            selection_anchor: (0, 0),
            selection_active: (0, 0),
            selection_mode: SelectionMode::Character,
            last_click: None,
            autoscroll_direction: None,
            clipboard: Clipboard::new().ok(),
            osc52_policy: Osc52Policy::from_environment(),
            exit_message: None,
            focused: true,
            cursor_blink_on: true,
            next_cursor_blink: Instant::now()
                + Duration::from_millis(config::CURSOR_BLINK_INTERVAL_MS),
            ime_preedit: None,
            last_frame: Instant::now(),
            last_sync: Instant::now(),
            pending_resize: None,
            x11_configured: false,
            title_alert: None,
            redraw_pending: false,
            blink_text_present: false,
            zoom_resync: None,
            printer_open_warned: false,
            loaded_config: None,
            last_config_poll: Instant::now(),
            search_active: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_current: None,
            search_status: String::new(),
            saved_selection: (None, (0, 0), (0, 0), SelectionMode::Character),
            close_armed_at: None,
            profile_enabled: std::env::var_os("VEXTERM_PROFILE").is_some_and(|v| !v.is_empty()),
            profile_batches: 0,
            profile_update_ns: 0,
            profile_update_max_ns: 0,
        }
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Stops resize blinking on X11. By default a window has "forget" bit
    /// gravity: every resize discards its whole contents and shows the bare
    /// background until the next frame arrives. North-west gravity keeps the
    /// old pixels in place, and the background pixel fills only the newly
    /// exposed strips.
    ///
    /// Returns false if the server rejected the request so the caller can
    /// retry: this uses its own connection, which can overtake winit's
    /// window creation. True off X11, where there is nothing to do.
    fn configure_x11_window(window: &Window, rgb: (u8, u8, u8)) -> bool {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt, Gravity};

        let Ok(handle) = window.window_handle() else {
            return false;
        };
        let id = match handle.as_raw() {
            RawWindowHandle::Xlib(h) => h.window as u32,
            RawWindowHandle::Xcb(h) => h.window.get(),
            _ => return true,
        };
        let (r, g, b) = rgb;
        let pixel = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        let Ok((conn, _)) = x11rb::connect(None) else {
            return false;
        };
        conn.change_window_attributes(
            id,
            &ChangeWindowAttributesAux::new()
                .background_pixel(pixel)
                .bit_gravity(Gravity::NORTH_WEST),
        )
        // Round trip, so a BadWindow is seen instead of dropped.
        .is_ok_and(|cookie| cookie.check().is_ok())
    }

    /// FIX (CPU): coalesce output-driven redraws to the frame interval.
    /// Immediate user-driven redraws (mouse, resize, blink) still call
    /// `request_redraw` directly; `draw()` clears the pending flag.
    fn request_redraw_coalesced(&mut self) {
        self.redraw_pending = true;
        if self.last_frame.elapsed() >= Duration::from_millis(config::MIN_FRAME_INTERVAL_MS) {
            self.redraw_pending = false;
            self.request_redraw();
        }
    }

    /// Applies the X11 window attributes if that has not succeeded yet.
    pub(super) fn ensure_x11_configured(&mut self) {
        if self.x11_configured {
            return;
        }
        if let Some(window) = &self.window {
            let bg = self.renderer.frame_background();
            self.x11_configured = Self::configure_x11_window(window, (bg.r, bg.g, bg.b));
        }
    }

    fn send_responses(&mut self) {
        for response in self.terminal.take_responses() {
            self.write_child(response);
        }
    }

    /// Writes to the child, surfacing dropped input (child not reading
    /// stdin and the bounded queue full) in the window title rather than
    /// only on invisible stderr.
    pub(super) fn write_child(&mut self, bytes: Vec<u8>) {
        let dropped = self.pty.write(bytes);
        if dropped > 0 {
            self.alert_title(format!(
                "vexterm: dropped {dropped} input bytes (child not reading stdin)"
            ));
        }
    }

    /// Sets a transient alert title for 3 seconds. The alert lives in
    /// its own field - never in the terminal's title state - so it
    /// cannot clobber the child's title (or a `-t` initial title), and
    /// the real title is restored when the alert expires.
    pub(super) fn alert_title(&mut self, title: String) {
        self.title_alert = Some((title, Instant::now() + Duration::from_secs(3)));
        if let Some(window) = &self.window {
            if let Some((alert, _)) = &self.title_alert {
                window.set_title(alert);
            }
        }
    }

    /// The title the window should show right now: the active alert if
    /// one is unexpired, otherwise the terminal's real title. Expired
    /// alerts are dropped here so the real title is restored.
    pub(super) fn effective_title(&mut self) -> &str {
        expire_title_alert(&mut self.title_alert);
        if self.search_active {
            return &self.search_status;
        }
        match &self.title_alert {
            Some((alert, _)) => alert,
            None => self.terminal.title(),
        }
    }

    /// Installs the startup-loaded configuration (behavior flags +
    /// runtime-reload baseline).
    pub fn set_loaded_config(&mut self, loaded: LoadedConfig) {
        self.loaded_config = Some(loaded);
    }

    pub(super) fn behavior_copy_on_select(&self) -> bool {
        self.loaded_config
            .as_ref()
            .is_some_and(|loaded| loaded.config.behavior.copy_on_select)
    }

    pub(super) fn behavior_confirm_close(&self) -> bool {
        self.loaded_config
            .as_ref()
            .is_some_and(|loaded| loaded.config.behavior.confirm_close)
    }

    /// Applies `-c/-n/-g/-w` before the window is created.
    pub fn set_window_options(&mut self, options: WindowOptions) {
        self.window_options = options;
    }
}

#[cfg(test)]
mod tests;
