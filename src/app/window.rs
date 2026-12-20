//! Window/frame handling: sizing, drawing, ApplicationHandler glue and
//! `CSI …t` window-operation servicing.

use super::*;

impl VextermApp {
    pub(super) fn change_font_size(&mut self, delta: Option<f32>) {
        let current_size = self.renderer.font_size();
        let requested = delta.map_or(config::FONT_SIZE, |amount| current_size + amount);
        match self.renderer.set_font_size(requested) {
            Ok(false) => return,
            Ok(true) => {}
            Err(error) => {
                eprintln!("vexterm: could not change font size: {error}");
                return;
            }
        }
        let (cell_width, cell_height) = self.renderer.cell_size();
        let width = self
            .terminal
            .cols()
            .saturating_mul(cell_width)
            .saturating_add(config::BORDER_PX.saturating_mul(2));
        let height = self
            .terminal
            .rows()
            .saturating_mul(cell_height)
            .saturating_add(config::BORDER_PX.saturating_mul(2));
        let size_before_zoom = self.window.as_ref().map(|window| window.inner_size());
        if let Some(window) = &self.window {
            let _ = window.request_inner_size(PhysicalSize::new(width as u32, height as u32));
        }
        if let Some(size) = size_before_zoom {
            self.zoom_resync = Some((Instant::now() + Duration::from_millis(150), size));
        }
        self.selection = None;
        self.selection_dragging = false;
        self.autoscroll_direction = None;
        self.request_redraw();
    }

    pub(super) fn sync_size(&mut self, width: u32, height: u32) {
        self.last_sync = Instant::now();
        let (cell_width, cell_height) = self.renderer.cell_size();
        let border = config::BORDER_PX.saturating_mul(2);
        let usable_width = (width as usize).saturating_sub(border);
        let usable_height = (height as usize).saturating_sub(border);
        let cols = (usable_width / cell_width.max(1)).clamp(2, config::MAX_COLS);
        let rows = (usable_height / cell_height.max(1)).clamp(2, config::MAX_ROWS);
        if cols != self.terminal.cols() || rows != self.terminal.rows() {
            self.selection = None;
            self.selection_dragging = false;
            self.autoscroll_direction = None;
        }
        self.terminal.resize(cols, rows);
        self.terminal.set_cell_height_px(cell_height);
        self.pty.resize(
            cols,
            rows,
            (cols.saturating_mul(cell_width)).min(u32::MAX as usize) as u32,
            (rows.saturating_mul(cell_height)).min(u32::MAX as usize) as u32,
        );
    }

    pub(super) fn draw(&mut self) {
        // Count the frame attempt even if the surface is unavailable so a
        // broken present path cannot spin the event loop.
        self.last_frame = Instant::now();
        self.redraw_pending = false;
        self.blink_text_present = self.terminal.has_visible_blinking_text();

        // Resolve before borrowing the surface mutably below.
        let rect_selection = self.visible_selection_rect();
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let mut buffer = match surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(error) => {
                eprintln!("vexterm: could not acquire render buffer: {error}");
                return;
            }
        };
        let width = buffer.width().get() as usize;
        let height = buffer.height().get() as usize;
        // A renderer panic (e.g. in COLR/sixel-adjacent drawing code) must
        // not take the session down: log and present the cleared frame.
        let mut damage: Vec<(usize, usize)> = Vec::new();
        let render_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            damage = self.renderer.render(
                &self.terminal,
                &mut buffer[..],
                width,
                height,
                self.selection,
                rect_selection,
                self.cursor_blink_on,
            );
            if let Some(preedit) = self.ime_preedit.as_deref() {
                self.renderer.render_preedit(
                    &self.terminal,
                    preedit,
                    &mut buffer[..],
                    width,
                    height,
                );
            }
        }));
        let render_ok = render_result.is_ok();
        if let Err(payload) = render_result {
            // Loud on purpose: a caught bug must stay visible in logs, not
            // silently degrade. The session survives; the defect is filed
            // via this message (payload includes the panic location text).
            eprintln!(
                "vexterm: PANIC in renderer (frame skipped, session kept alive): {}",
                panic_payload(&payload)
            );
        }
        // Present only damaged bands when the frame rendered; any
        // backend rejection falls back to a full present so output is
        // never silently lost.
        let presented = if render_ok && !damage.is_empty() && self.ime_preedit.is_none() {
            let rects: Vec<softbuffer::Rect> = damage
                .iter()
                .filter_map(|&(y0, y1)| {
                    let h = y1
                        .saturating_sub(y0)
                        .min(height.saturating_sub(y0.min(height)));
                    let w = std::num::NonZeroU32::new(width as u32)?;
                    let h = std::num::NonZeroU32::new(h as u32)?;
                    Some(softbuffer::Rect {
                        x: 0,
                        y: y0.min(height) as u32,
                        width: w,
                        height: h,
                    })
                })
                .collect();
            if rects.is_empty() {
                Ok(())
            } else {
                buffer.present_with_damage(&rects)
            }
        } else {
            buffer.present()
        };
        if let Err(error) = presented {
            eprintln!("vexterm: could not present frame: {error}");
        }
    }

    /// Services `CSI … t` window operations queued by the terminal core:
    /// reports are answered through the PTY, resizes are forwarded to the
    /// window (the resulting `Resized` event re-derives grid and PTY size;
    /// tiling window managers may ignore the request, which is fine).
    pub(super) fn process_window_requests(&mut self) {
        for request in self.terminal.take_window_requests() {
            match request {
                WindowRequest::ResizeChars { rows, cols } => {
                    let (cell_width, cell_height) = self.renderer.cell_size();
                    let border = config::BORDER_PX.saturating_mul(2);
                    let width = (cols as usize)
                        .saturating_mul(cell_width)
                        .saturating_add(border);
                    let height = (rows as usize)
                        .saturating_mul(cell_height)
                        .saturating_add(border);
                    if let Some(window) = &self.window {
                        let _ = window
                            .request_inner_size(PhysicalSize::new(width as u32, height as u32));
                    }
                }
                WindowRequest::ResizePixels { height, width } => {
                    if let Some(window) = &self.window {
                        let _ = window.request_inner_size(PhysicalSize::new(width, height));
                    }
                }
                WindowRequest::ReportState => self.write_child(b"\x1b[1t".to_vec()),
                WindowRequest::ReportPosition => {
                    let (x, y) = self
                        .window
                        .as_ref()
                        .and_then(|window| window.outer_position().ok())
                        .map(|pos| (pos.x, pos.y))
                        .unwrap_or((0, 0));
                    self.write_child(
                        format!("\x1b[4;{};{}t", y.saturating_add(1), x.saturating_add(1))
                            .into_bytes(),
                    );
                }
                WindowRequest::ReportSizePixels => {
                    let border = config::BORDER_PX.saturating_mul(2) as i32;
                    let (width, height) = self
                        .window
                        .as_ref()
                        .map(|window| {
                            let size = window.inner_size();
                            (size.width as i32 - border, size.height as i32 - border)
                        })
                        .unwrap_or((0, 0));
                    self.pty
                        .write(format!("\x1b[4;{};{}t", height.max(0), width.max(0)).into_bytes());
                }
                WindowRequest::ReportSizeChars => {
                    self.write_child(window_char_report(
                        false,
                        self.terminal.rows(),
                        self.terminal.cols(),
                    ));
                }
                WindowRequest::ReportSizeCharsWithDecorations => {
                    self.write_child(window_char_report(
                        true,
                        self.terminal.rows(),
                        self.terminal.cols(),
                    ));
                }
            }
        }
    }
}

impl ApplicationHandler<UiEvent> for VextermApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (cell_width, cell_height) = self.renderer.cell_size();
        let border = config::BORDER_PX.saturating_mul(2);
        let window_width = self
            .terminal
            .cols()
            .saturating_mul(cell_width)
            .saturating_add(border);
        let window_height = self
            .terminal
            .rows()
            .saturating_mul(cell_height)
            .saturating_add(border);
        let attributes = Window::default_attributes()
            .with_title(self.terminal.title().to_owned())
            .with_inner_size(PhysicalSize::new(window_width as u32, window_height as u32))
            .with_min_inner_size(PhysicalSize::new(
                (2 * cell_width + 2 * config::BORDER_PX) as u32,
                (2 * cell_height + 2 * config::BORDER_PX) as u32,
            ));
        let attributes = apply_window_options(attributes, &self.window_options);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                eprintln!("vexterm: could not create window: {error}");
                event_loop.exit();
                return;
            }
        };
        let bg = self.renderer.frame_background();
        Self::set_x11_background(&window, (bg.r, bg.g, bg.b));
        let mut surface = match Surface::new(&self.context, window.clone()) {
            Ok(surface) => surface,
            Err(error) => {
                eprintln!("vexterm: could not create software surface: {error}");
                event_loop.exit();
                return;
            }
        };
        window.set_ime_allowed(true);
        let size = window.inner_size();
        if let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        {
            if let Err(error) = surface.resize(width, height) {
                eprintln!("vexterm: could not size software surface: {error}");
            }
        }
        self.sync_size(size.width, size.height);
        self.surface = Some(surface);
        self.window = Some(window);
        // Paint straight away instead of waiting for a queued redraw, so a
        // terminal started from a menu never shows an empty frame first.
        self.draw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.window.as_ref().map(|window| window.id()) != Some(window_id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                self.pty.terminate();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                // The window manager honored a resize (possibly our zoom
                // request): this event supersedes any pending zoom re-sync.
                self.zoom_resync = None;
                if let Some(surface) = self.surface.as_mut() {
                    if let (Some(width), Some(height)) =
                        (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                    {
                        if let Err(error) = surface.resize(width, height) {
                            eprintln!("vexterm: surface resize failed: {error}");
                        }
                    }
                }
                // Coalesce resize storms (edge dragging): the grid reflow
                // is the expensive part, surface resize is cheap and stays
                // immediate. At most one sync per frame interval; the
                // latest size is applied from about_to_wait.
                let now = Instant::now();
                if now.duration_since(self.last_sync)
                    >= Duration::from_millis(config::MIN_FRAME_INTERVAL_MS)
                {
                    self.pending_resize = None;
                    self.sync_size(size.width, size.height);
                } else {
                    self.pending_resize = Some((size.width, size.height));
                }
                self.draw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            // Synthetic presses are winit's focus-gain resync (one per
            // physically held key): state restoration, not user typing.
            // Forwarding them typed dwm chord digits/letters (still held
            // from the workspace/window switch) into the shell.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if !is_synthetic {
                    self.input(event);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_position = (position.x, position.y);
                if self.selection_dragging {
                    let top = config::BORDER_PX as f64;
                    let bottom =
                        top + self.terminal.rows() as f64 * self.renderer.cell_size().1 as f64;
                    self.autoscroll_direction = if position.y < top {
                        Some(1)
                    } else if position.y >= bottom {
                        Some(-1)
                    } else {
                        None
                    };
                    if self.autoscroll_direction.is_none() {
                        self.update_selection();
                    }
                } else {
                    self.mouse_motion();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.selection_dragging {
                    let top = config::BORDER_PX as f64;
                    let bottom =
                        top + self.terminal.rows() as f64 * self.renderer.cell_size().1 as f64;
                    let edge = self.renderer.cell_size().1 as f64;
                    self.autoscroll_direction = if self.cursor_position.1 <= top + edge {
                        Some(1)
                    } else if self.cursor_position.1 >= bottom - edge {
                        Some(-1)
                    } else {
                        None
                    };
                }
            }
            WindowEvent::CursorEntered { .. } => {
                self.autoscroll_direction = None;
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse_button(state, button),
            WindowEvent::MouseWheel { delta, .. } => self.mouse_wheel(delta),
            WindowEvent::Ime(Ime::Preedit(mut text, _)) => {
                const MAX_IME_PREEDIT_BYTES: usize = 4 * 1024;
                if text.len() > MAX_IME_PREEDIT_BYTES {
                    let mut end = MAX_IME_PREEDIT_BYTES;
                    // FIX (hardening): saturating step, consistent with paste.
                    while !text.is_char_boundary(end) {
                        end = end.saturating_sub(1);
                    }
                    text.truncate(end);
                }
                self.ime_preedit = if text.is_empty() { None } else { Some(text) };
                self.request_redraw();
            }
            WindowEvent::Ime(Ime::Commit(mut text)) => {
                self.ime_preedit = None;
                if text.len() > config::MAX_PASTE_BYTES {
                    let mut end = config::MAX_PASTE_BYTES;
                    while !text.is_char_boundary(end) {
                        end = end.saturating_sub(1);
                    }
                    text.truncate(end);
                }
                self.terminal.scroll_to_bottom();
                self.write_child(text.into_bytes());
                self.request_redraw();
            }
            WindowEvent::Ime(Ime::Enabled) => {}
            WindowEvent::Ime(Ime::Disabled) => {
                self.ime_preedit = None;
                self.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                self.draw();
                let title = self.effective_title().to_owned();
                if let Some(window) = &self.window {
                    window.set_title(&title);
                }
            }
            WindowEvent::Occluded(false) => {
                // Just became visible: the compositor needs a fresh
                // full upload of the exposed region (see
                // Renderer::force_full_damage). Occluded(true) needs
                // nothing - we simply stop being drawn.
                self.renderer.force_full_damage();
                self.request_redraw();
            }
            WindowEvent::Occluded(true) => {}
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                if focused {
                    // Workspace switches/restacks can re-expose the
                    // window without an Occluded flip (X11): force a
                    // full upload so a damage-tracking compositor
                    // refreshes the exposed region instead of leaving
                    // it dark (see Renderer::force_full_damage).
                    self.renderer.force_full_damage();
                }
                if self.terminal.focus_reporting() {
                    self.write_child(if focused {
                        b"\x1b[I".to_vec()
                    } else {
                        b"\x1b[O".to_vec()
                    });
                }
                if !focused {
                    self.ime_preedit = None;
                }
                self.cursor_blink_on = true;
                self.next_cursor_blink =
                    Instant::now() + Duration::from_millis(config::CURSOR_BLINK_INTERVAL_MS);
                if !focused {
                    self.pressed_mouse_buttons.fill(false);
                    self.finish_selection();
                    // Keys released while another window/workspace is shown
                    // never reach us, so tracked modifiers would stick
                    // (e.g. a phantom Ctrl/Super/Super affecting later keys).
                    // Winit replays held modifiers after the next focus gain.
                    self.modifiers = ModifiersState::empty();
                }
                self.request_redraw();
            }
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UiEvent) {
        match event {
            UiEvent::PtyOutputReady => {
                for bytes in self.pty.take_output() {
                    // A parser/terminal panic on malformed output must not
                    // kill the session: catch, report, and continue with
                    // whatever state the terminal was left in.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        self.parser.advance(&mut self.terminal, &bytes);
                    }));
                    if let Err(payload) = result {
                        eprintln!(
                            "vexterm: PANIC in parser on malformed output (session kept alive, state may be degraded): {}",
                            panic_payload(&payload)
                        );
                        self.alert_title(
                            "vexterm: recovered from parser panic (see stderr)".to_owned(),
                        );
                    }
                    self.send_responses();
                    self.process_osc52_requests();
                    self.process_window_requests();
                    self.flush_printer_output();
                }
                // Refresh the blink cache once per output batch, not per loop.
                self.blink_text_present = self.terminal.has_visible_blinking_text();
                let title = self.effective_title().to_owned();
                if let Some(window) = &self.window {
                    window.set_title(&title);
                }
                self.request_redraw_coalesced();
            }
            UiEvent::PtyExit(message) => {
                // The child (shell or `-e` command) is gone: close the
                // window like other terminals instead of lingering on a
                // dead session. `exiting()` still reports the status.
                self.exit_message = Some(message);
                event_loop.exit();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut next_wakeup: Option<Instant> = None;

        // Coalesced resize: apply the latest deferred size once per frame.
        if let Some((width, height)) = self.pending_resize {
            let deadline = self.last_sync + Duration::from_millis(config::MIN_FRAME_INTERVAL_MS);
            if now >= deadline {
                self.pending_resize = None;
                self.sync_size(width, height);
                self.request_redraw();
            } else {
                next_wakeup = Some(next_wakeup.map(|d| d.min(deadline)).unwrap_or(deadline));
            }
        }

        // Frame pacing: flush a coalesced output redraw at the frame deadline.
        if self.redraw_pending {
            let deadline = self.last_frame + Duration::from_millis(config::MIN_FRAME_INTERVAL_MS);
            if now >= deadline {
                self.redraw_pending = false;
                self.request_redraw();
            } else {
                next_wakeup = Some(next_wakeup.map(|d| d.min(deadline)).unwrap_or(deadline));
            }
        }

        // Zoom re-sync for tiling window managers: if the requested window
        // size never materialized (pixel size unchanged past the deadline),
        // re-derive the grid from the current pixels and the new cell size
        // so the PTY reports the new geometry (e.g. pacman then sees the
        // extra columns a zoom-out created).
        if let Some((deadline, size_before)) = self.zoom_resync {
            if should_resync_after_zoom(
                now,
                deadline,
                size_before,
                self.window.as_ref().map(|w| w.inner_size()),
            ) {
                self.zoom_resync = None;
                self.sync_size(size_before.width, size_before.height);
                self.request_redraw();
            } else if now >= deadline {
                self.zoom_resync = None;
            } else {
                next_wakeup = Some(next_wakeup.map(|d| d.min(deadline)).unwrap_or(deadline));
            }
        }

        if self.selection_dragging && self.autoscroll_direction.is_some() {
            self.autoscroll_tick();
            if self.autoscroll_direction.is_some() {
                let deadline = now + Duration::from_millis(50);
                next_wakeup = Some(next_wakeup.map(|d| d.min(deadline)).unwrap_or(deadline));
            }
        }

        // FIX (CPU): use the cached blink scan instead of rescanning the
        // viewport on every event-loop iteration.
        let should_animate_blink = self.focused
            && self.terminal.view_offset() == 0
            && ((self.terminal.cursor_visible() && self.terminal.cursor_blinking())
                || self.blink_text_present);
        if should_animate_blink {
            if now >= self.next_cursor_blink {
                self.cursor_blink_on = !self.cursor_blink_on;
                self.next_cursor_blink =
                    now + Duration::from_millis(config::CURSOR_BLINK_INTERVAL_MS);
                self.request_redraw();
            }
            next_wakeup = Some(
                next_wakeup
                    .map(|deadline| deadline.min(self.next_cursor_blink))
                    .unwrap_or(self.next_cursor_blink),
            );
        } else {
            self.cursor_blink_on = true;
        }

        if let Some(deadline) = next_wakeup {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.pty.terminate();
        if let Some(message) = &self.exit_message {
            eprintln!("vexterm: {message}");
        }
    }
}

/// Decides the deferred zoom re-sync: only when the deadline has passed
/// and the window's pixel size is still exactly what it was before the zoom
/// (a tiling WM ignored the resize request). A changed size means the WM
/// honored it and the `Resized` handler already re-synced the grid.
pub(super) fn should_resync_after_zoom(
    now: Instant,
    deadline: Instant,
    size_before: PhysicalSize<u32>,
    current: Option<PhysicalSize<u32>>,
) -> bool {
    now >= deadline && current == Some(size_before)
}

/// Renders a caught panic payload for loud logging.
fn panic_payload(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

/// `CSI 18 t` (`8;rows;cols`) / `CSI 19 t` (`9;rows;cols`) report bytes.
pub(super) fn window_char_report(with_decorations: bool, rows: usize, cols: usize) -> Vec<u8> {
    let code = if with_decorations { 9 } else { 8 };
    format!("\x1b[{code};{rows};{cols}t").into_bytes()
}
