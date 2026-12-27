use crate::config;
use crate::terminal::Terminal;

mod codec;
#[cfg(test)]
mod tests;

pub use codec::base64_decode;
pub(crate) use codec::base64_encode;
use codec::{map_dec_special, osc_color_command, parse_clipboard_selection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Csi,
    Osc,
    OscEscape,
    IgnoredOsc,
    IgnoredOscEscape,
    IgnoredString,
    IgnoredStringEscape,
    /// After `ESC P` (DCS): collecting introducer parameters until `q`
    /// (sixel) or another final byte (string ignored as before).
    DcsParams,
    /// Inside a sixel payload.
    Sixel,
    SixelEscape,
    /// Inside a DECRQSS request payload (`DCS $q ... ST`).
    Decrqss,
    DecrqssEscape,
    CharsetG0,
    CharsetG1,
    /// After `ESC #` (DEC line attributes / DECALN).
    Hash,
    /// After `ESC % * + - . /`: one more byte belongs to the sequence.
    EscapeIgnore,
    /// Saw `\` in Ground, waiting to see whether `[` (open marker) or
    /// `]` (close marker) follows. See `in_readline_ignore`.
    ReadlineBackslash,
    /// Saw `\[` in Ground: it is a readline open marker only if an ESC
    /// comes next (Starship wraps every escape sequence, nothing else).
    ReadlineOpen,
}

/// Bounded VT-style byte parser. It accepts arbitrary PTY chunk boundaries,
/// validates UTF-8 before creating `char`s, and caps CSI/OSC allocations.
pub struct VtParser {
    state: State,
    utf8: Vec<u8>,
    utf8_expected: usize,
    params: Vec<Option<u16>>,
    // Colon-separated CSI subparameters are retained per top-level parameter.
    // The first item mirrors `params` for existing CSI dispatch paths.
    colon_params: Vec<Option<Vec<Option<u16>>>>,
    current_subparams: Vec<Option<u16>>,
    current_has_colon: bool,
    current_param: u32,
    has_current_param: bool,
    private_prefix: Option<u8>,
    intermediates: Vec<u8>,
    csi_overflow: bool,
    osc: Vec<u8>,
    sixel: Vec<u8>,
    sixel_overflow: bool,
    dcs_dollar: bool,
    g0_dec_special: bool,
    g1_dec_special: bool,
    use_g1: bool,
    /// G0, G1 and GL as last saved by DECSC.
    saved_charsets: (bool, bool, bool),
    /// Between a GNU readline open marker (`\[`, immediately followed by
    /// an escape sequence) and its close marker (`\]`). Starship's bash
    /// integration wraps every non-printing run in these markers in `PS1`;
    /// when prompt bytes reach the terminal outside readline's redisplay
    /// path (first draw, subshells, `starship prompt` in scripts) rendering
    /// the markers literally would garble the prompt. Only the marker
    /// tokens are consumed: text is never hidden, and `\[`/`\]` that do not
    /// wrap an escape sequence (LaTeX, regexes, markdown) print normally.
    in_readline_ignore: bool,
}

impl Default for VtParser {
    fn default() -> Self {
        Self::new()
    }
}

impl VtParser {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            utf8: Vec::with_capacity(4),
            utf8_expected: 0,
            params: Vec::with_capacity(8),
            colon_params: Vec::with_capacity(8),
            current_subparams: Vec::new(),
            current_has_colon: false,
            current_param: 0,
            has_current_param: false,
            private_prefix: None,
            intermediates: Vec::with_capacity(2),
            csi_overflow: false,
            osc: Vec::with_capacity(128),
            sixel: Vec::new(),
            sixel_overflow: false,
            dcs_dollar: false,
            g0_dec_special: false,
            g1_dec_special: false,
            use_g1: false,
            saved_charsets: (false, false, false),
            in_readline_ignore: false,
        }
    }

    pub fn advance(&mut self, terminal: &mut Terminal, bytes: &[u8]) {
        for &byte in bytes {
            self.advance_byte(terminal, byte);
        }
    }

    fn advance_byte(&mut self, terminal: &mut Terminal, byte: u8) {
        if self.state == State::Ground && !self.utf8.is_empty() {
            if byte & 0xc0 == 0x80 {
                self.utf8.push(byte);
                if self.utf8.len() == self.utf8_expected {
                    self.finish_utf8(terminal);
                }
                return;
            }
            self.utf8.clear();
            self.utf8_expected = 0;
            terminal.put_char('\u{fffd}');
            self.advance_byte(terminal, byte);
            return;
        }

        match self.state {
            State::Ground => self.ground(terminal, byte),
            State::ReadlineBackslash => match byte {
                b'[' => self.state = State::ReadlineOpen,
                b']' if self.in_readline_ignore => {
                    // Close marker of a wrapped escape sequence.
                    self.in_readline_ignore = false;
                    self.state = State::Ground;
                }
                _ => {
                    // Not a marker: the backslash is literal text.
                    self.in_readline_ignore = false;
                    self.state = State::Ground;
                    self.put_ascii(terminal, b'\\');
                    self.advance_byte(terminal, byte);
                }
            },
            State::ReadlineOpen => {
                if byte == 0x1b {
                    // `\[` + ESC: a real open marker. Drop the marker and
                    // let the escape sequence apply (it carries the colors).
                    self.in_readline_ignore = true;
                    self.state = State::Escape;
                } else {
                    // Plain `\[` text (e.g. a regex or LaTeX): print it.
                    self.in_readline_ignore = false;
                    self.state = State::Ground;
                    self.put_ascii(terminal, b'\\');
                    self.put_ascii(terminal, b'[');
                    self.advance_byte(terminal, byte);
                }
            }
            State::Escape => self.escape(terminal, byte),
            State::Csi => self.csi(terminal, byte),
            State::Osc => self.osc(terminal, byte),
            State::OscEscape => {
                if byte == b'\\' || byte == 0x07 || byte == 0x9c {
                    self.finish_osc(terminal, false);
                } else if matches!(byte, 0x18 | 0x1a) {
                    // CAN/SUB abort the string even after a pending ESC.
                    self.osc.clear();
                    self.state = State::Ground;
                } else if self.osc.len().saturating_add(2) <= config::MAX_OSC_BYTES {
                    self.osc.push(0x1b);
                    self.osc.push(byte);
                    self.state = State::Osc;
                } else {
                    self.osc.clear();
                    self.state = State::IgnoredOsc;
                }
            }
            State::IgnoredOsc => match byte {
                0x07 | 0x18 | 0x1a | 0x9c => self.state = State::Ground,
                0x1b => self.state = State::IgnoredOscEscape,
                _ => {}
            },
            State::IgnoredOscEscape => {
                self.state =
                    if byte == b'\\' || byte == 0x07 || byte == 0x9c || matches!(byte, 0x18 | 0x1a)
                    {
                        State::Ground
                    } else {
                        State::IgnoredOsc
                    };
            }
            State::IgnoredString => match byte {
                0x1b => self.state = State::IgnoredStringEscape,
                0x18 | 0x1a | 0x9c => self.state = State::Ground,
                _ => {}
            },
            State::IgnoredStringEscape => {
                self.state = if byte == b'\\' || byte == 0x9c || matches!(byte, 0x18 | 0x1a) {
                    State::Ground
                } else {
                    State::IgnoredString
                };
            }
            State::DcsParams => match byte {
                // '$' intermediate: DECRQSS request (`DCS $q ... ST`).
                b'$' => {
                    self.dcs_dollar = true;
                }
                // Sixel introducer: parameters (none or Pm;...;p6 etc.) end
                // at 'q' and the payload follows until ST. With '$' first
                // it is a DECRQSS request instead.
                b'q' => {
                    self.sixel.clear();
                    self.sixel_overflow = false;
                    self.state = if self.dcs_dollar {
                        State::Decrqss
                    } else {
                        State::Sixel
                    };
                }
                0x1b => self.state = State::IgnoredStringEscape,
                0x18 | 0x1a => self.state = State::Ground,
                // Parameter/intermediate bytes; anything else is a final
                // byte of a non-sixel DCS, which stays ignored.
                0x20..=0x3f => {}
                _ => self.state = State::IgnoredString,
            },
            State::Sixel | State::Decrqss => match byte {
                0x1b => {
                    self.state = if self.state == State::Sixel {
                        State::SixelEscape
                    } else {
                        State::DecrqssEscape
                    };
                }
                0x9c => {
                    if self.state == State::Sixel {
                        self.finish_sixel(terminal);
                    } else {
                        self.finish_decrqss(terminal);
                    }
                    self.state = State::Ground;
                }
                // CAN/SUB abort the string (VT500): drop the payload and
                // return to Ground so following text still renders.
                0x18 | 0x1a => {
                    self.sixel.clear();
                    self.sixel_overflow = false;
                    self.state = State::Ground;
                }
                0x00..=0x1f => {} // other C0 controls carry no sixel/DECRQSS data
                _ => {
                    if self.sixel.len() < config::MAX_SIXEL_PAYLOAD_BYTES {
                        self.sixel.push(byte);
                    } else {
                        self.sixel_overflow = true;
                    }
                }
            },
            State::SixelEscape | State::DecrqssEscape => {
                if byte == b'\\' {
                    if self.state == State::SixelEscape {
                        self.finish_sixel(terminal);
                    } else {
                        self.finish_decrqss(terminal);
                    }
                    self.state = State::Ground;
                } else if matches!(byte, 0x18 | 0x1a) {
                    // CAN/SUB abort a DCS string even while the previous ESC
                    // was being inspected as a possible ST introducer.
                    self.sixel.clear();
                    self.sixel_overflow = false;
                    self.state = State::Ground;
                } else {
                    // Not ST: the ESC was payload noise; keep both bytes, but
                    // never let the pair push the payload one byte past the cap.
                    if self.sixel.len().saturating_add(2) <= config::MAX_SIXEL_PAYLOAD_BYTES {
                        self.sixel.push(0x1b);
                        self.sixel.push(byte);
                    } else {
                        self.sixel_overflow = true;
                    }
                    self.state = if self.state == State::SixelEscape {
                        State::Sixel
                    } else {
                        State::Decrqss
                    };
                }
            }
            State::CharsetG0 => {
                self.g0_dec_special = byte == b'0';
                self.state = State::Ground;
            }
            State::CharsetG1 => {
                self.g1_dec_special = byte == b'0';
                self.state = State::Ground;
            }
            State::Hash => {
                if byte == b'8' {
                    terminal.decaln();
                }
                self.state = State::Ground;
            }
            State::EscapeIgnore => self.state = State::Ground,
        }
    }

    /// Prints one ASCII byte through the active G0/G1 charset mapping.
    fn put_ascii(&mut self, terminal: &mut Terminal, byte: u8) {
        let is_dec_special = if self.use_g1 {
            self.g1_dec_special
        } else {
            self.g0_dec_special
        };
        terminal.put_char(map_dec_special(byte, is_dec_special));
    }

    fn ground(&mut self, terminal: &mut Terminal, byte: u8) {
        // Anything other than another escape sequence or the close marker
        // ends a readline-ignore run, so a stray `\]` later is just text.
        if self.in_readline_ignore && byte >= 0x20 && byte != 0x1b && byte != b'\\' {
            self.in_readline_ignore = false;
        }
        match byte {
            0x00 | 0x07 => {}            // NUL, bell
            0x0e => self.use_g1 = true,  // SO: invoke G1 into GL
            0x0f => self.use_g1 = false, // SI: invoke G0 into GL
            0x08 => terminal.backspace(),
            0x09 => terminal.tab(),
            0x0a..=0x0c => {
                terminal.linefeed();
                // ANSI mode 20 (LNM): a line feed also returns the carriage.
                if terminal.newline_mode() {
                    terminal.carriage_return();
                }
            }
            0x0d => terminal.carriage_return(),
            b'\\' => self.state = State::ReadlineBackslash,
            0x1b => self.state = State::Escape,
            0x20..=0x7e => self.put_ascii(terminal, byte),
            0x7f => {}
            0xc2..=0xdf => self.start_utf8(byte, 2),
            0xe0..=0xef => self.start_utf8(byte, 3),
            0xf0..=0xf4 => self.start_utf8(byte, 4),
            0x80..=0xbf | 0xf5..=0xff => terminal.put_char('\u{fffd}'),
            _ => {}
        }
    }

    fn start_utf8(&mut self, byte: u8, expected: usize) {
        self.utf8.clear();
        self.utf8.push(byte);
        self.utf8_expected = expected;
    }

    fn finish_utf8(&mut self, terminal: &mut Terminal) {
        match std::str::from_utf8(&self.utf8) {
            Ok(text) => {
                for ch in text.chars() {
                    terminal.put_char(ch);
                }
            }
            Err(_) => terminal.put_char('\u{fffd}'),
        }
        self.utf8.clear();
        self.utf8_expected = 0;
    }

    fn escape(&mut self, terminal: &mut Terminal, byte: u8) {
        self.state = State::Ground;
        match byte {
            b'[' => self.begin_csi(),
            b']' => {
                self.osc.clear();
                self.state = State::Osc;
            }
            b'P' => {
                self.dcs_dollar = false;
                self.state = State::DcsParams;
            }
            b'X' | b'^' | b'_' => self.state = State::IgnoredString,
            b'D' => terminal.linefeed(), // IND
            b'E' => {
                terminal.carriage_return();
                terminal.linefeed();
            }
            b'M' => terminal.reverse_index(), // RI
            b'H' => terminal.set_tab_stop(),  // HTS
            // DECSC/DECRC also cover the character set designations.
            b'7' => {
                terminal.save_cursor();
                self.saved_charsets = (self.g0_dec_special, self.g1_dec_special, self.use_g1);
            }
            b'8' => {
                terminal.restore_cursor();
                (self.g0_dec_special, self.g1_dec_special, self.use_g1) = self.saved_charsets;
            }
            b'c' => {
                terminal.reset();
                self.g0_dec_special = false;
                self.g1_dec_special = false;
                self.use_g1 = false;
                self.saved_charsets = Default::default();
                self.utf8.clear();
                self.utf8_expected = 0;
            }
            b'Z' => terminal.identify(), // DECID
            b'#' => self.state = State::Hash,
            b'%' | b'*' | b'+' | b'-' | b'.' | b'/' => self.state = State::EscapeIgnore,
            b'(' => self.state = State::CharsetG0,
            b')' => self.state = State::CharsetG1,
            b'=' | b'>' => {}
            0x1b => self.state = State::Escape,
            0x18 | 0x1a => {}
            // Other C0 controls act immediately; the sequence continues.
            0x00..=0x1f => {
                self.ground(terminal, byte);
                self.state = State::Escape;
            }
            _ => {}
        }
    }

    fn begin_csi(&mut self) {
        self.params.clear();
        self.colon_params.clear();
        self.current_subparams.clear();
        self.current_has_colon = false;
        self.current_param = 0;
        self.has_current_param = false;
        self.private_prefix = None;
        self.intermediates.clear();
        self.csi_overflow = false;
        self.state = State::Csi;
    }

    fn csi(&mut self, terminal: &mut Terminal, byte: u8) {
        match byte {
            0x30..=0x39 if self.intermediates.is_empty() => {
                self.has_current_param = true;
                self.current_param = self
                    .current_param
                    .saturating_mul(10)
                    .saturating_add((byte - b'0') as u32)
                    .min(config::MAX_CSI_VALUE as u32);
            }
            b';' if self.intermediates.is_empty() => self.push_param(),
            b':' if self.intermediates.is_empty() => self.push_subparam(),
            b'?' | b'>'
                if self.params.is_empty()
                    && !self.has_current_param
                    && self.private_prefix.is_none() =>
            {
                self.private_prefix = Some(byte);
            }
            0x20..=0x2f => {
                if self.intermediates.len() < 4 {
                    self.intermediates.push(byte);
                } else {
                    self.csi_overflow = true;
                }
            }
            0x40..=0x7e => {
                self.finish_params();
                if !self.csi_overflow {
                    terminal.dispatch_csi_with_subparams(
                        &self.params,
                        &self.colon_params,
                        &self.intermediates,
                        self.private_prefix,
                        byte,
                    );
                }
                self.state = State::Ground;
            }
            0x18 | 0x1a => self.state = State::Ground,
            0x1b => self.state = State::Escape,
            // Other C0 controls act immediately; the sequence continues.
            0x00..=0x1f => self.ground(terminal, byte),
            _ => self.csi_overflow = true,
        }
        if self.params.len() > config::MAX_CSI_PARAMS {
            self.csi_overflow = true;
            self.params.truncate(config::MAX_CSI_PARAMS);
        }
    }

    fn push_subparam(&mut self) {
        if self.current_subparams.len() >= config::MAX_CSI_SUBPARAMS.saturating_sub(1) {
            self.csi_overflow = true;
            return;
        }
        if !self.current_has_colon {
            self.current_subparams = Vec::with_capacity(config::MAX_CSI_SUBPARAMS);
            self.current_has_colon = true;
        }
        self.current_subparams.push(if self.has_current_param {
            Some(self.current_param as u16)
        } else {
            None
        });
        self.current_param = 0;
        self.has_current_param = false;
    }

    fn push_param(&mut self) {
        if self.params.len() >= config::MAX_CSI_PARAMS {
            self.csi_overflow = true;
            return;
        }
        // Preserve colon groups only when present. Ordinary semicolon CSI
        // sequences do not allocate one nested vector per parameter.
        let last = if self.has_current_param {
            Some(self.current_param as u16)
        } else {
            None
        };
        let colon_group = if self.current_has_colon {
            let mut parts = std::mem::take(&mut self.current_subparams);
            parts.push(last);
            Some(parts)
        } else {
            None
        };
        let primary = colon_group
            .as_ref()
            .and_then(|parts| parts.first().copied())
            .unwrap_or(last);
        self.params.push(primary);
        self.colon_params.push(colon_group);
        self.current_subparams.clear();
        self.current_has_colon = false;
        self.current_param = 0;
        self.has_current_param = false;
    }

    fn finish_params(&mut self) {
        if self.has_current_param || !self.params.is_empty() || self.current_has_colon {
            self.push_param();
        }
    }

    fn osc(&mut self, terminal: &mut Terminal, byte: u8) {
        match byte {
            0x07 => self.finish_osc(terminal, true),
            0x1b => self.state = State::OscEscape,
            0x9c => self.finish_osc(terminal, false),
            0x18 | 0x1a => {
                self.osc.clear();
                self.state = State::Ground;
            }
            _ if self.osc.len() < config::MAX_OSC_BYTES => self.osc.push(byte),
            _ => {
                self.osc.clear();
                self.state = State::IgnoredOsc;
            }
        }
    }

    fn finish_decrqss(&mut self, terminal: &mut Terminal) {
        let request: &[u8] = if self.sixel_overflow {
            &[]
        } else {
            &self.sixel
        };
        terminal.decrqss_response(request);
        self.sixel.clear();
        self.sixel_overflow = false;
    }

    fn finish_sixel(&mut self, terminal: &mut Terminal) {
        if !self.sixel_overflow && !self.sixel.is_empty() {
            terminal.sixel_image(&self.sixel);
        }
        self.sixel.clear();
        self.sixel_overflow = false;
    }

    fn finish_osc(&mut self, terminal: &mut Terminal, bel: bool) {
        let mut parts = self.osc.splitn(3, |byte| *byte == b';');
        let command = parts.next().unwrap_or_default();
        let target = parts.next();
        let payload = parts.next();
        if command == b"0" || command == b"2" {
            if let Some(value) = target {
                let value = String::from_utf8_lossy(value);
                terminal.set_title(&value);
            }
        } else if let Some(number) = osc_color_command(command) {
            let rest = self
                .osc
                .get(command.len().saturating_add(1)..)
                .unwrap_or_default();
            terminal.osc_color(number, rest, bel);
        } else if command == b"52" {
            if let (Some(target), Some(payload)) = (target, payload) {
                if let Some(selection) = parse_clipboard_selection(target) {
                    if payload == b"?" {
                        terminal.request_clipboard_get(selection);
                    } else if let Some(decoded) = base64_decode(payload, config::MAX_OSC52_BYTES) {
                        if let Ok(text) = String::from_utf8(decoded) {
                            terminal.request_clipboard_set(selection, text);
                        }
                    }
                }
            }
        }
        self.osc.clear();
        self.state = State::Ground;
    }
}
