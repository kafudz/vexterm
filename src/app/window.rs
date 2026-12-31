//! Window/frame handling: sizing, drawing, ApplicationHandler glue and
//! `CSI …t` window-operation servicing.

use super::*;

/// Physical window size needed to display the current grid at the given
/// cell metrics and total horizontal/vertical border margins. `border` is
/// the sum of left+right / top+bottom margins (border_px * 2). Pure so the
/// HiDPI "same grid, larger physical size" behavior is unit-testable.
pub(super) fn desired_window_size_for(
    cols: usize,
    rows: usize,
    cell_width: usize,
    cell_height: usize,
    border: usize,
) -> PhysicalSize<u32> {
    let width = cols.saturating_mul(cell_width).saturating_add(border);
    let height = rows.saturating_mul(cell_height).saturating_add(border);
    PhysicalSize::new(
        u32::try_from(width).unwrap_or(u32::MAX),
        u32::try_from(height).unwrap_or(u32::MAX),
    )
}

/// PTY pixel dimensions for a cols x rows grid at the given cell
/// metrics: cols * cell_width x rows * cell_height. Pure so the
/// HiDPI scale-change pixel update is unit-testable.
pub(super) fn pty_pixel_size_for(
    cols: usize,
    rows: usize,
    cell_width: usize,
    cell_height: usize,
) -> (u32, u32) {
    let width = cols.saturating_mul(cell_width).min(u32::MAX as usize) as u32;
    let height = rows.saturating_mul(cell_height).min(u32::MAX as usize) as u32;
    (width, height)
}

/// Truncate `text` to at most `max` bytes without splitting a UTF-8
/// character. Shared by IME preedit and commit handling.
pub(super) fn clamp_utf8_prefix(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

impl VextermApp {
    /// Physical window size needed to display the current grid at the
    /// renderer's current (possibly scaled) cell and border metrics.
    pub(super) fn desired_window_size(&self) -> PhysicalSize<u32> {
        let (cell_width, cell_height) = self.renderer.cell_size();
        let border = self.renderer.border_px().saturating_mul(2);
        desired_window_size_for(
            self.terminal.cols(),
            self.terminal.rows(),
            cell_width,
            cell_height,
            border,
        )
    }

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
        let border = self.renderer.border_px().saturating_mul(2);
        let width = self
            .terminal
            .cols()
            .saturating_mul(cell_width)
            .saturating_add(border);
        let height = self
            .terminal
            .rows()
            .saturating_mul(cell_height)
            .saturating_add(border);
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
        let border = self.renderer.border_px().saturating_mul(2);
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
        let (pixel_width, pixel_height) = pty_pixel_size_for(cols, rows, cell_width, cell_height);
        self.pty.resize(cols, rows, pixel_width, pixel_height);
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
        // Always present the full frame. Partial (damage-rect)
        // presents rely on every backend/compositor copying exactly
        // the rects we claim changed; with rwm's damage compositor a
        // scroll can leave a one-row-shifted stale copy of the row
        // above (segment-colored slab under the new prompt). Redraws
        // are already coalesced to ~60 Hz, so a full upload per frame
        // is cheap and removes that whole failure class. `damage` is
        // still computed (row-cache reuse depends on the same hashes)
        // but no longer drives presentation.
        let _ = (&damage, render_ok);
        let presented = buffer.present();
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
                    let border = self.renderer.border_px().saturating_mul(2);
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
                    let border = u32::try_from(self.renderer.border_px().saturating_mul(2))
                        .unwrap_or(u32::MAX);
                    let (width, height) = self
                        .window
                        .as_ref()
                        .map(|window| {
                            let size = window.inner_size();
                            (
                                size.width.saturating_sub(border),
                                size.height.saturating_sub(border),
                            )
                        })
                        .unwrap_or((0, 0));
                    self.write_child(format!("\x1b[4;{};{}t", height, width).into_bytes());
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
    pub(super) fn poll_config_reload(&mut self) {
        let Some(loaded) = &self.loaded_config else {
            return;
        };
        let path = loaded.path.clone();
        let old_modified = loaded.modified;
        let new_modified = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok();
        if new_modified == old_modified {
            return;
        }
        match crate::config_file::load_from(&path) {
            Ok(new_loaded) => {
                let config = new_loaded.config.clone();
                self.apply_runtime_config(&config);
                self.loaded_config = Some(new_loaded);
                eprintln!("vexterm: configuration reloaded from {}", path.display());
                self.alert_title("vexterm: configuration reloaded".to_owned());
            }
            Err(error) => {
                eprintln!("vexterm: config reload rejected ({error}); keeping previous");
                self.alert_title("vexterm: invalid config, keeping previous".to_owned());
            }
        }
    }

    /// Applies the runtime-safe subset of a configuration (everything
    /// except font family/bold, shell, and initial window size).
    pub(super) fn apply_runtime_config(&mut self, cfg: &crate::config_file::VextermConfig) {
        if (cfg.font.size - self.renderer.font_size()).abs() > f32::EPSILON {
            if let Err(error) = self.renderer.set_font_size(cfg.font.size) {
                eprintln!(
                    "vexterm: could not apply config font size {}: {error}",
                    cfg.font.size
                );
            }
        }
        let fg = cfg
            .foreground_rgb()
            .unwrap_or_else(|| self.terminal.default_fg());
        let bg = cfg
            .background_rgb()
            .unwrap_or_else(|| self.terminal.default_bg());
        self.terminal.set_default_colors(fg, bg);
        self.terminal.set_cursor_defaults(
            cursor_shape_from_name(&cfg.terminal.cursor_style),
            cfg.terminal.cursor_blink,
        );
        self.terminal
            .set_history_line_limit(cfg.terminal.scrollback);
        self.renderer.force_full_damage();
        self.request_redraw();
    }
}

impl ApplicationHandler<UiEvent> for VextermApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (cell_width, cell_height) = self.renderer.cell_size();
        let border = self.renderer.border_px().saturating_mul(2);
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
        // Request a logical size so winit scales the initial window on HiDPI
        // outputs. The renderer is scaled to the created window's factor
        // below, keeping the requested cols x rows grid.
        let attributes = Window::default_attributes()
            .with_title(self.terminal.title().to_owned())
            .with_inner_size(LogicalSize::new(window_width as f64, window_height as f64))
            .with_min_inner_size(LogicalSize::new(
                (2 * cell_width + border) as f64,
                (2 * cell_height + border) as f64,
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
        let scale = window.scale_factor();
        if let Err(error) = self.renderer.set_scale(scale) {
            eprintln!("vexterm: could not apply window scale factor {scale}: {error}");
        }
        // Snapped glyph cell metrics at fractional scales can be a pixel
        // larger than `logical_size * scale`; request the exact physical
        // size for the initial grid so the terminal keeps its cols x rows.
        let desired = self.desired_window_size();
        let current = window.inner_size();
        if current.width != 0 && current.height != 0 && current != desired {
            let _ = window.request_inner_size(desired);
        }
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
        self.ensure_x11_configured();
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
                if self.behavior_confirm_close() {
                    let now = Instant::now();
                    let armed = self
                        .close_armed_at
                        .is_some_and(|at| now.duration_since(at) <= Duration::from_secs(3));
                    if !armed {
                        self.close_armed_at = Some(now);
                        self.alert_title("vexterm: press close again within 3s to quit".to_owned());
                        return;
                    }
                }
                self.pty.terminate();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                self.ensure_x11_configured();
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
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                match self.renderer.set_scale(scale_factor) {
                    Ok(true) => {
                        // Fonts and border were re-rasterized at the new
                        // physical scale. Ask winit for the exact physical
                        // size that preserves the current grid instead of
                        // letting snapped fractional cell metrics reflow it.
                        let desired = self.desired_window_size();
                        let _ = inner_size_writer.request_inner_size(desired);
                        self.renderer.force_full_damage();
                        self.selection = None;
                        self.selection_dragging = false;
                        self.autoscroll_direction = None;
                        self.request_redraw();
                    }
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!("vexterm: could not apply scale factor {scale_factor}: {error}");
                    }
                }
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
                    let top = self.renderer.border_px() as f64;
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
                    let top = self.renderer.border_px() as f64;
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
                clamp_utf8_prefix(&mut text, MAX_IME_PREEDIT_BYTES);
                self.ime_preedit = if text.is_empty() { None } else { Some(text) };
                self.request_redraw();
            }
            WindowEvent::Ime(Ime::Commit(mut text)) => {
                self.ime_preedit = None;
                clamp_utf8_prefix(&mut text, config::MAX_PASTE_BYTES);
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
                self.ensure_x11_configured();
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
                self.renderer.set_focused(focused);
                if focused {
                    // Workspace switches/restacks can re-expose the
                    // window without an Occluded flip (X11): force a
                    // full upload so a damage-tracking compositor
                    // refreshes the exposed region instead of leaving
                    // it dark (see Renderer::force_full_damage).
                    self.renderer.force_full_damage();
                }
                if self.terminal.focus_reporting() {
                    self.write_child(focus_report(focused).to_vec());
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
                let update_started = self.profile_enabled.then(Instant::now);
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
                if let Some(started) = update_started {
                    let elapsed_ns = started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
                    self.profile_batches = self.profile_batches.saturating_add(1);
                    self.profile_update_ns = self.profile_update_ns.saturating_add(elapsed_ns);
                    self.profile_update_max_ns = self.profile_update_max_ns.max(elapsed_ns);
                    if self.profile_batches.is_multiple_of(600) {
                        eprintln!(
                            "vexterm profile update: batches={}, update_avg={}us, update_max={}us                              (renderer time: build with --features renderer-profile)",
                            self.profile_batches,
                            self.profile_update_ns / self.profile_batches / 1_000,
                            self.profile_update_max_ns / 1_000
                        );
                    }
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
        // Runtime config reload: stat the config file at most once a
        // second and apply only settings that are safe to change live
        // (font size, cursor defaults, colors, scrollback, behavior);
        // font family/bold/shell/window size require a restart.
        if self.loaded_config.is_some()
            && now.duration_since(self.last_config_poll) >= Duration::from_secs(1)
        {
            self.last_config_poll = now;
            self.poll_config_reload();
        }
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

/// Focus-in/focus-out report bytes for DECSET 1004.
pub(super) fn focus_report(focused: bool) -> &'static [u8] {
    if focused {
        b"\x1b[I"
    } else {
        b"\x1b[O"
    }
}

/// `CSI 18 t` (`8;rows;cols`) / `CSI 19 t` (`9;rows;cols`) report bytes.
pub(super) fn window_char_report(with_decorations: bool, rows: usize, cols: usize) -> Vec<u8> {
    let code = if with_decorations { 9 } else { 8 };
    format!("\x1b[{code};{rows};{cols}t").into_bytes()
}

/// Maps a validated config cursor-style name to the terminal enum.
pub fn cursor_shape_from_name(name: &str) -> CursorShape {
    match name.to_ascii_lowercase().as_str() {
        "underline" => CursorShape::Underline,
        "bar" => CursorShape::Bar,
        _ => CursorShape::Block,
    }
}
