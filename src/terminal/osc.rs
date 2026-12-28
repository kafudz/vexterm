//! OSC handling (colors, title queries), device responses, and mouse
//! report encoding.

use super::*;

impl Terminal {
    pub fn report_mouse(
        &self,
        code: u8,
        col: usize,
        row: usize,
        release: bool,
        motion: bool,
    ) -> Option<Vec<u8>> {
        if self.modes.mouse_tracking == MouseTracking::Disabled {
            return None;
        }
        let code = if motion { code | 32 } else { code };
        if self.modes.mouse_sgr {
            let final_byte = if release { b'm' } else { b'M' };
            Some(
                format!(
                    "\x1b[<{};{};{}{}",
                    code,
                    col.saturating_add(1),
                    row.saturating_add(1),
                    final_byte as char,
                )
                .into_bytes(),
            )
        } else {
            let legacy_code = if release { 3 | (code & 0x1c) } else { code };
            Some(vec![
                0x1b,
                b'[',
                b'M',
                legacy_code.saturating_add(32),
                col.min(222) as u8 + 33,
                row.min(222) as u8 + 33,
            ])
        }
    }

    pub fn set_title(&mut self, title: &str) {
        // Drop C0/C1/DEL controls and UAX #9 bidi format controls: a title
        // is shown by the window manager, where embedding RLO/isolates
        // could visually reorder spoofed text.
        let cleaned: String = title
            .chars()
            .filter(|c| !c.is_control() && !super::print::is_bidi_format_control(*c))
            .take(256)
            .collect();
        if !cleaned.is_empty() {
            self.title = cleaned;
        }
    }

    /// Primary device attributes / DECID. Matches st's default `vtiden`.
    pub fn identify(&mut self) {
        self.push_response(b"\x1b[?6c");
    }

    /// DECALN: fill the screen with `E` (alignment test). Per VT510,
    /// DECALN also resets the scrolling margins to the full screen and
    /// homes the cursor.
    pub fn decaln(&mut self) {
        let rows = self.rows;
        let screen = self.screen_mut();
        for line in &mut screen.lines {
            for cell in line.iter_mut() {
                *cell = Cell::new('E', Style::default(), false);
            }
        }
        screen.scroll_top = 0;
        screen.scroll_bottom = rows.saturating_sub(1);
        screen.row = 0;
        screen.col = 0;
        screen.wrap_pending = false;
        screen.wrapped.iter_mut().for_each(|slot| *slot = false);
    }

    /// OSC 4/104/10/11/12/110/111 colour queries, changes and resets.
    /// `rest` is the payload after `<command>;`. Replies end with BEL when the
    /// request did, otherwise with ST (as st does).
    pub fn osc_color(&mut self, command: u16, rest: &[u8], bel: bool) {
        let text = String::from_utf8_lossy(rest);
        match command {
            4 => {
                let mut parts = text.split(';');
                while let (Some(index), Some(spec)) = (parts.next(), parts.next()) {
                    let Ok(index) = index.trim().parse::<usize>() else {
                        continue;
                    };
                    if index > 255 {
                        continue;
                    }
                    if spec == "?" {
                        let rgb = self.resolve_color(Color::Indexed(index as u8));
                        self.osc_color_reply(&format!("4;{index}"), rgb, bel);
                    } else if let Some(rgb) = parse_color_spec(spec) {
                        self.palette_overrides[index] = Some(rgb);
                    }
                }
            }
            104 => {
                if text.trim().is_empty() {
                    self.palette_overrides[..256].fill(None);
                } else {
                    for index in text
                        .split(';')
                        .filter_map(|part| part.trim().parse::<usize>().ok())
                    {
                        if index < 256 {
                            self.palette_overrides[index] = None;
                        }
                    }
                }
            }
            10 | 11 => {
                let spec = text.split(';').next().unwrap_or("");
                if spec == "?" {
                    let color = if command == 10 {
                        Color::DefaultFg
                    } else {
                        Color::DefaultBg
                    };
                    self.osc_color_reply(&command.to_string(), self.resolve_color(color), bel);
                } else if let Some(rgb) = parse_color_spec(spec) {
                    let slot = if command == 10 {
                        COLOR_SLOT_FG
                    } else {
                        COLOR_SLOT_BG
                    };
                    self.palette_overrides[slot] = Some(rgb);
                }
            }
            12 => {
                if text.split(';').next() == Some("?") {
                    let (r, g, b) = config::CURSOR;
                    self.osc_color_reply("12", Rgb::new(r, g, b), bel);
                }
            }
            110 => self.palette_overrides[COLOR_SLOT_FG] = None,
            111 => self.palette_overrides[COLOR_SLOT_BG] = None,
            _ => {}
        }
    }

    pub(super) fn osc_color_reply(&mut self, prefix: &str, rgb: Rgb, bel: bool) {
        let terminator = if bel { "\x07" } else { "\x1b\\" };
        let reply = format!(
            "\x1b]{prefix};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}{terminator}",
            r = rgb.r,
            g = rgb.g,
            b = rgb.b,
        );
        self.push_response(reply.as_bytes());
    }

    pub fn push_response(&mut self, response: &[u8]) {
        if response.len() <= 128
            && self.response_bytes.saturating_add(response.len()) <= config::MAX_RESPONSE_BYTES
        {
            self.responses.push(response.to_vec());
            self.response_bytes += response.len();
        }
    }

    pub fn take_responses(&mut self) -> Vec<Vec<u8>> {
        self.response_bytes = 0;
        std::mem::take(&mut self.responses)
    }
}
