use crate::config;
use crate::terminal::{ClipboardSelection, Terminal};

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
                if byte == b'\\' || byte == 0x07 {
                    self.finish_osc(terminal, false);
                } else {
                    if self.osc.len().saturating_add(2) <= config::MAX_OSC_BYTES {
                        self.osc.push(0x1b);
                        self.osc.push(byte);
                        self.state = State::Osc;
                    } else {
                        self.osc.clear();
                        self.state = State::IgnoredOsc;
                    }
                }
            }
            State::IgnoredOsc => match byte {
                0x07 => self.state = State::Ground,
                0x1b => self.state = State::IgnoredOscEscape,
                _ => {}
            },
            State::IgnoredOscEscape => {
                self.state = if byte == b'\\' || byte == 0x07 {
                    State::Ground
                } else {
                    State::IgnoredOsc
                };
            }
            State::IgnoredString => {
                if byte == 0x1b {
                    self.state = State::IgnoredStringEscape;
                }
            }
            State::IgnoredStringEscape => {
                self.state = if byte == b'\\' {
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
                0x18 | 0x1a => self.state = State::Ground,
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
                } else {
                    // Not ST: the ESC was payload noise; keep both bytes.
                    if self.sixel.len() < config::MAX_SIXEL_PAYLOAD_BYTES {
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
            b'7' => terminal.save_cursor(),
            b'8' => terminal.restore_cursor(),
            b'c' => {
                terminal.reset();
                self.g0_dec_special = false;
                self.g1_dec_special = false;
                self.use_g1 = false;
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
            0x00..=0x1f => {}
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

/// OSC numbers handled by `Terminal::osc_color`.
fn osc_color_command(command: &[u8]) -> Option<u16> {
    let number: u16 = std::str::from_utf8(command).ok()?.parse().ok()?;
    matches!(number, 4 | 10 | 11 | 12 | 104 | 110 | 111).then_some(number)
}

fn parse_clipboard_selection(target: &[u8]) -> Option<ClipboardSelection> {
    if target == b"c" {
        Some(ClipboardSelection::Clipboard)
    } else if target == b"p" {
        Some(ClipboardSelection::Primary)
    } else {
        None
    }
}

/// RFC 4648 base64 encoder (standard alphabet, with padding). Lives next to
/// the decoder so OSC 52 encode/decode share one implementation.
pub(crate) fn base64_encode(input: &[u8]) -> Vec<u8> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(input.len().div_ceil(3).saturating_mul(4));
    for chunk in input.chunks(3) {
        let a = chunk[0] as usize;
        let b = chunk.get(1).copied().unwrap_or(0) as usize;
        let c = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[a >> 2]);
        out.push(TABLE[((a & 0x03) << 4) | (b >> 4)]);
        out.push(if chunk.len() > 1 {
            TABLE[((b & 0x0f) << 2) | (c >> 6)]
        } else {
            b'='
        });
        out.push(if chunk.len() > 2 {
            TABLE[c & 0x3f]
        } else {
            b'='
        });
    }
    out
}

/// Strict RFC 4648 base64 decoder. Invalid padding, non-alphabet bytes, and
/// decoded data beyond `limit` are rejected without partial clipboard updates.
#[doc(hidden)]
pub fn base64_decode(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    if input.is_empty() {
        return Some(Vec::new());
    }
    if !input.len().is_multiple_of(4) {
        return None;
    }
    let maximum = input.len().checked_div(4)?.checked_mul(3)?;
    if maximum > limit.saturating_add(2) {
        return None;
    }
    let mut output = Vec::with_capacity(maximum.min(limit));
    let (chunks, remainder) = input.as_chunks::<4>();
    debug_assert!(remainder.is_empty());
    let chunk_count = chunks.len();
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == chunk_count;
        let a = base64_value(chunk[0])? as u32;
        let b = base64_value(chunk[1])? as u32;
        let c_padding = chunk[2] == b'=';
        let d_padding = chunk[3] == b'=';
        if c_padding {
            if !last || !d_padding || (b & 0x0f) != 0 {
                return None;
            }
            output.push(((a << 2) | (b >> 4)) as u8);
        } else {
            let c = base64_value(chunk[2])? as u32;
            output.push(((a << 2) | (b >> 4)) as u8);
            output.push(((b << 4) | (c >> 2)) as u8);
            if d_padding {
                if !last || (c & 0x03) != 0 {
                    return None;
                }
            } else {
                let d = base64_value(chunk[3])? as u32;
                output.push(((c << 6) | d) as u8);
            }
        }
        if output.len() > limit {
            return None;
        }
    }
    Some(output)
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Translate the VT100 DEC Special Graphics character set (designator `0`).
/// Bytes outside the documented graphics range remain unchanged.
fn map_dec_special(byte: u8, enabled: bool) -> char {
    if !enabled {
        return byte as char;
    }
    match byte {
        b'_' => ' ',
        b'`' => '◆',
        b'a' => '▒',
        b'b' => '␉',
        b'c' => '␌',
        b'd' => '␍',
        b'e' => '␊',
        b'f' => '°',
        b'g' => '±',
        b'h' => '␤',
        b'i' => '␋',
        b'j' => '┘',
        b'k' => '┐',
        b'l' => '┌',
        b'm' => '└',
        b'n' => '┼',
        b'o' => '⎺',
        b'p' => '⎻',
        b'q' => '─',
        b'r' => '⎼',
        b's' => '⎽',
        b't' => '├',
        b'u' => '┤',
        b'v' => '┴',
        b'w' => '┬',
        b'x' => '│',
        b'y' => '≤',
        b'z' => '≥',
        b'{' => 'π',
        b'|' => '≠',
        b'}' => '£',
        b'~' => '·',
        _ => byte as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Color, Rgb};

    /// Deterministic fuzz regression: arbitrary bytes (biased toward escape
    /// sequences), fed in random chunk splits, must never panic and must
    /// preserve grid invariants. A libFuzzer target with the same body
    /// lives in `fuzz/fuzz_targets/vtparser.rs` for coverage-guided runs.
    #[test]
    fn parser_survives_random_escape_biased_bytes() {
        let mut state: u64 = 0x853c_49e6_748f_ea9b;
        let mut next = move || {
            // xorshift64*
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            state.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        const ALPHABET: &[u8] = b"\x1b[]PqQ^m$@.:;<>/?#!0123456789abcdefg~ \xc3\xa9\xe2\x94\x80\x07\x08\x0e\x0f\x18\x9c";
        for _ in 0..300 {
            let len = (next() % 512) as usize;
            let mut data = Vec::with_capacity(len);
            while data.len() < len {
                if next() % 4 == 0 {
                    // structured chunk: a plausible escape sequence
                    let mut seq = vec![0x1b, b'['];
                    for _ in 0..(next() % 20) {
                        seq.push(ALPHABET[(next() as usize) % ALPHABET.len()]);
                    }
                    data.extend_from_slice(&seq);
                } else {
                    data.push(ALPHABET[(next() as usize) % ALPHABET.len()]);
                }
            }
            let mut term = Terminal::new(20, 5);
            let mut parser = VtParser::new();
            // Random splits exercise cross-chunk parser state.
            let mut rest: &[u8] = &data;
            while !rest.is_empty() {
                let take = ((next() % 37) as usize + 1).min(rest.len());
                let (head, tail) = rest.split_at(take);
                parser.advance(&mut term, head);
                rest = tail;
            }
            assert_eq!(term.cols(), 20);
            assert_eq!(term.rows(), 5);
            let (col, row) = term.cursor();
            assert!(
                col < 20 && row < 5,
                "cursor out of bounds: {:?}",
                (col, row)
            );
        }
    }

    /// Throughput smoke benchmark (not run in the default test pass):
    /// feeds ~24 MiB of mixed SGR/text output through parser+terminal and
    /// reports MiB/s. CI's bench job runs it in release mode.
    #[test]
    #[ignore = "throughput benchmark; run with --ignored --nocapture"]
    fn parser_throughput_smoke() {
        use std::time::{Duration, Instant};
        let mut data = Vec::with_capacity(24 * 1024 * 1024);
        while data.len() < 24 * 1024 * 1024 {
            data.extend_from_slice(
                b"\x1b[38;2;120;200;90mhello world this is a benchmark line\x1b[0m\r\n",
            );
        }
        let mut term = Terminal::new(120, 40);
        let mut parser = VtParser::new();
        let start = Instant::now();
        parser.advance(&mut term, &data);
        let elapsed = start.elapsed();
        let mib = data.len() as f64 / 1_048_576.0;
        eprintln!(
            "parser throughput: {mib:.1} MiB in {elapsed:?} ({:.1} MiB/s)",
            mib / elapsed.as_secs_f64()
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "parser throughput regression: {elapsed:?} for {mib:.1} MiB"
        );
    }

    #[test]
    fn decrqss_reports_cursor_style_sgr_and_scroll_region() {
        let mut term = Terminal::new(10, 4);
        let mut parser = VtParser::new();
        // Bar cursor (DECSCUSR 5), red fg, scroll region 2..3.
        parser.advance(&mut term, b"\x1b[5 q\x1b[31m\x1b[2;3r");
        term.take_responses();
        parser.advance(&mut term, b"\x1bP$q\"q\x1b\\");
        let responses = term.take_responses();
        assert!(
            responses.iter().any(|r| r == b"\x1bP1$r\x1b[5 q\x1b\\"),
            "cursor style response: {responses:?}"
        );
        parser.advance(&mut term, b"\x1bP$qm\x1b\\");
        let responses = term.take_responses();
        assert!(
            responses
                .iter()
                .any(|r| r == b"\x1bP1$r\x1b[31;49m\x1b\\" || r == b"\x1bP1$r\x1b[31m\x1b\\"),
            "sgr response: {responses:?}"
        );
        parser.advance(&mut term, b"\x1bP$qr\x1b\\");
        let responses = term.take_responses();
        assert!(
            responses.iter().any(|r| r == b"\x1bP1$r\x1b[2;3r\x1b\\"),
            "scroll region response: {responses:?}"
        );
        // Unknown request: invalid-response form.
        parser.advance(&mut term, b"\x1bP$q\"x\x1b\\");
        let responses = term.take_responses();
        assert!(
            responses.iter().any(|r| r == b"\x1bP0$r\x1b\\"),
            "unknown request response: {responses:?}"
        );
    }

    #[test]
    fn decrqss_rejects_unsupported_and_malformed_requests() {
        let mut term = Terminal::new(10, 4);
        let mut parser = VtParser::new();
        // Unsupported but well-formed requests: invalid-response form,
        // never a valid ("1$r") reply.
        for req in [
            &b"\x1bP$q\"x\x1b\\"[..],      // unknown final byte
            &b"\x1bP$q\x1b\\"[..],         // empty request
            &b"\x1bP$q$m\x1b\\"[..],       // unsupported prefix
            &b"\x1bP$qq\x1b\\"[..],        // bare q is sixel-shaped, not DECRQSS payload "m"/"r"
            &b"\x1bP$q\"qextra\x1b\\"[..], // overlong cursor-style request
        ] {
            parser.advance(&mut term, req);
            let responses = term.take_responses();
            assert!(
                responses.iter().all(|r| !r.starts_with(b"\x1bP1$r")),
                "unsupported {req:?} must not reply valid: {responses:?}"
            );
        }
        // Aborted by CAN/SUB (0x18/0x1a in DcsParams path) and by ESC not
        // followed by backslash: no response at all, parser back in Ground
        // and subsequent text still renders.
        parser.advance(&mut term, b"\x1bP$q\"q\x18hello");
        let responses = term.take_responses();
        assert!(responses.is_empty(), "CAN-aborted request: {responses:?}");
        let line0: String = term.line(0).unwrap().iter().map(|c| c.ch).collect();
        assert!(
            line0.starts_with("hello"),
            "ground text after abort: {line0:?}"
        );
        // Oversized payload is bounded by MAX_SIXEL_PAYLOAD_BYTES and
        // still terminates cleanly at ST.
        let mut big = b"\x1bP$q".to_vec();
        big.extend(std::iter::repeat_n(b'x', 300 * 1024));
        big.extend_from_slice(b"\x1b\\after");
        parser.advance(&mut term, &big);
        let responses = term.take_responses();
        assert!(
            responses.iter().all(|r| !r.starts_with(b"\x1bP1$r")),
            "oversized request must not reply valid: {} bytes",
            responses.len()
        );
    }

    #[test]
    fn dec_special_graphics_maps_g0_box_drawing_characters() {
        let mut term = Terminal::new(12, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b(0lqk\x1b(BZ");
        let line = term.line(0).unwrap();
        assert_eq!(line[0].ch, '┌');
        assert_eq!(line[1].ch, '─');
        assert_eq!(line[2].ch, '┐');
        assert_eq!(line[3].ch, 'Z');
    }

    #[test]
    fn dec_special_graphics_g1_switches_with_so_and_si() {
        let mut term = Terminal::new(12, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b)0q\x0eq\x0fq");
        let line = term.line(0).unwrap();
        assert_eq!(line[0].ch, 'q');
        assert_eq!(line[1].ch, '─');
        assert_eq!(line[2].ch, 'q');
    }

    #[test]
    fn ris_resets_dec_character_set_designations() {
        let mut term = Terminal::new(12, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b(0\x1bcq");
        assert_eq!(term.line(0).unwrap()[0].ch, 'q');
    }

    #[test]
    fn parses_dec_mouse_tracking_and_sgr_modes() {
        let mut term = Terminal::new(80, 24);
        let mut parser = VtParser::new();
        // This is the combined sequence emitted by the terminfo XM capability.
        parser.advance(&mut term, b"\x1b[?1006;1000h");
        assert_eq!(
            term.mouse_tracking(),
            crate::terminal::MouseTracking::Normal
        );
        assert_eq!(
            term.report_mouse(0, 3, 4, false, false).unwrap(),
            b"\x1b[<0;4;5M".to_vec()
        );
        parser.advance(&mut term, b"\x1b[?1006;1000l");
        assert_eq!(
            term.mouse_tracking(),
            crate::terminal::MouseTracking::Disabled
        );
        assert_eq!(term.report_mouse(0, 0, 0, false, false), None);
    }

    #[test]
    fn osc52_set_and_query_queue_clipboard_actions() {
        let mut term = Terminal::new(80, 24);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b]52;c;SGVsbG8=\x07\x1b]52;p;?\x1b\\");
        assert_eq!(
            term.take_clipboard_requests(),
            vec![
                crate::terminal::ClipboardRequest::Set {
                    selection: ClipboardSelection::Clipboard,
                    text: "Hello".to_owned(),
                },
                crate::terminal::ClipboardRequest::Get {
                    selection: ClipboardSelection::Primary,
                },
            ]
        );
    }

    #[test]
    fn osc52_rejects_malformed_or_unsupported_clipboard_payloads() {
        let mut term = Terminal::new(80, 24);
        let mut parser = VtParser::new();
        parser.advance(
            &mut term,
            b"\x1b]52;c;SGVsbG8\x07\x1b]52;c;@@==\x07\x1b]52;x;SGVsbG8=\x07",
        );
        assert!(term.take_clipboard_requests().is_empty());
    }

    #[test]
    fn osc52_rejects_non_utf8_clipboard_text() {
        let mut term = Terminal::new(80, 24);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b]52;c;/w==\x07");
        assert!(term.take_clipboard_requests().is_empty());
    }

    #[test]
    fn base64_decoder_enforces_padding_and_output_limit() {
        assert_eq!(base64_decode(b"SGVsbG8=", 8).unwrap(), b"Hello");
        assert!(base64_decode(b"SGVsbG8", 8).is_none());
        assert!(base64_decode(b"SGVsbG9=", 8).is_none());
        assert!(base64_decode(b"SGVsbG8=", 4).is_none());
    }

    #[test]
    fn combining_scalar_survives_utf8_split_across_reads() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"e\xcc");
        parser.advance(&mut term, b"\x81");
        assert_eq!(
            term.selection_text(crate::terminal::Selection::new((0, 0), (0, 0))),
            "e\u{301}"
        );
    }

    #[test]
    fn zwj_grapheme_sequence_survives_arbitrary_pty_chunk_boundaries() {
        let mut terminal = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        for chunk in "👨‍👩‍👧‍👦X".as_bytes().chunks(2) {
            parser.advance(&mut terminal, chunk);
        }
        let line = terminal.line(0).unwrap();
        assert_eq!(line[0].ch, '👨');
        assert_eq!(line[0].display_width(), 2);
        assert!(line[1].wide_dummy);
        assert_eq!(line[2].ch, 'X');
    }

    #[test]
    fn handles_utf8_split_across_reads() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, &[0xe7, 0x95]);
        parser.advance(&mut term, &[0x8c]);
        assert_eq!(term.line(0).unwrap()[0].ch, '界');
    }

    #[test]
    fn sgr_and_cursor_sequences_are_applied() {
        let mut term = Terminal::new(10, 3);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b[31;1mA\x1b[2;4HB");
        assert_eq!(term.line(0).unwrap()[0].style.fg, Color::Indexed(1));
        assert!(term.line(0).unwrap()[0].style.bold);
        assert_eq!(term.line(1).unwrap()[3].ch, 'B');
    }

    #[test]
    fn osc_title_is_bounded_and_control_free() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b]2;hello\x07");
        assert_eq!(term.title(), "hello");
    }

    #[test]
    fn malformed_sequences_do_not_panic_or_allocate_unboundedly() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        let mut bytes = vec![0x1b, b'['];
        bytes.extend(std::iter::repeat_n(b'9', 100_000));
        bytes.push(b'm');
        parser.advance(&mut term, &bytes);
        parser.advance(&mut term, b"ok");
        assert_eq!(term.line(0).unwrap()[0].ch, 'o');
    }

    #[test]
    fn oversized_osc_is_discarded_until_terminator() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        let mut bytes = b"\x1b]2;".to_vec();
        bytes.extend(std::iter::repeat_n(b'x', config::MAX_OSC_BYTES + 100));
        bytes.extend_from_slice(b"\x07ok");
        parser.advance(&mut term, &bytes);
        assert_eq!(term.title(), config::APP_NAME);
        assert_eq!(term.line(0).unwrap()[0].ch, 'o');
        assert_eq!(term.line(0).unwrap()[1].ch, 'k');
    }

    #[test]
    fn csi_numeric_parameters_saturate_at_the_configured_limit() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b[999999999999999999999999m");
        assert_eq!(parser.params, vec![Some(config::MAX_CSI_VALUE)]);
    }

    #[test]
    fn sgr_colon_form_supports_curly_dotted_and_dashed_underline() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b[4:3mA\x1b[4:4mB\x1b[4:5mC\x1b[4:0mD");

        assert_eq!(
            term.line(0).unwrap()[0].style.underline,
            crate::terminal::UnderlineStyle::Curly
        );
        assert_eq!(
            term.line(0).unwrap()[1].style.underline,
            crate::terminal::UnderlineStyle::Dotted
        );
        assert_eq!(
            term.line(0).unwrap()[2].style.underline,
            crate::terminal::UnderlineStyle::Dashed
        );
        assert_eq!(
            term.line(0).unwrap()[3].style.underline,
            crate::terminal::UnderlineStyle::None
        );
    }

    #[test]
    fn sgr_colon_form_supports_indexed_and_truecolor_channels() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b[38:2::12:34:56;48:5:200;58:2:0:20:30:40mX");
        let style = term.line(0).unwrap()[0].style;
        assert_eq!(style.fg, Color::Rgb(Rgb::new(12, 34, 56)));
        assert_eq!(style.bg, Color::Indexed(200));
        assert_eq!(
            style.underline_color,
            Some(Color::Rgb(Rgb::new(20, 30, 40)))
        );
    }

    #[test]
    fn excessive_colon_subparameters_reject_only_the_malformed_csi() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b[4:1:2:3:4:5:6:7:8mA\x1b[4:3mB");
        assert_eq!(
            term.line(0).unwrap()[0].style.underline,
            crate::terminal::UnderlineStyle::None
        );
        assert_eq!(
            term.line(0).unwrap()[1].style.underline,
            crate::terminal::UnderlineStyle::Curly
        );
    }

    #[test]
    fn truecolor_csi_round_trip() {
        let mut term = Terminal::new(8, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b[38;2;10;20;30mX");
        assert_eq!(
            term.line(0).unwrap()[0].style.fg,
            Color::Rgb(Rgb::new(10, 20, 30))
        );
    }

    #[test]
    fn escape_hts_and_csi_tbc_control_tab_stops() {
        let mut term = Terminal::new(20, 2);
        let mut parser = VtParser::new();

        term.move_cursor(0, 3);
        parser.advance(&mut term, b"\x1bH");
        term.move_cursor(0, 0);
        term.tab();
        assert_eq!(term.cursor(), (3, 0));

        parser.advance(&mut term, b"\x1b[3g");
        term.move_cursor(0, 0);
        term.tab();
        assert_eq!(term.cursor(), (19, 0));
    }

    fn row_text(term: &Terminal, row: usize) -> String {
        term.line(row)
            .unwrap()
            .iter()
            .map(|cell| cell.ch)
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn readline_markers_around_escapes_are_consumed_and_colors_apply() {
        // What Starship's bash prompt looks like when it reaches the
        // terminal outside readline: every escape wrapped in `\[ \]`.
        let mut term = Terminal::new(40, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\\[\x1b[38;2;163;174;210m\\]ab\\[\x1b[0m\\]c");
        assert_eq!(row_text(&term, 0), "abc");
        let line = term.line(0).unwrap();
        assert_eq!(
            line[0].style.fg,
            crate::terminal::Color::Rgb(crate::terminal::Rgb::new(163, 174, 210)),
            "escape inside the markers must still take effect"
        );
        assert_eq!(line[2].style.fg, crate::terminal::Color::DefaultFg);
    }

    #[test]
    fn readline_markers_split_across_chunks_still_work() {
        let mut term = Terminal::new(40, 2);
        let mut parser = VtParser::new();
        for chunk in [&b"\\"[..], b"[", b"\x1b[1", b"m", b"\\", b"]", b"x"] {
            parser.advance(&mut term, chunk);
        }
        assert_eq!(row_text(&term, 0), "x");
        assert!(term.line(0).unwrap()[0].style.bold);
    }

    #[test]
    fn literal_backslash_brackets_in_ordinary_text_are_never_hidden() {
        // Regression: `\[ ... \]` used to swallow everything between the
        // markers (and an unterminated `\[` hid all later output).
        let mut term = Terminal::new(60, 6);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"re: \\[a-z\\]+ ok\r\n");
        parser.advance(&mut term, b"tex: \\[ x^2 \\] end\r\n");
        parser.advance(&mut term, b"open: \\[ oops\r\n");
        parser.advance(&mut term, b"next line is visible\r\n");
        parser.advance(&mut term, b"lone: \\] and \\x and \\\\[\r\n");
        assert_eq!(row_text(&term, 0), "re: \\[a-z\\]+ ok");
        assert_eq!(row_text(&term, 1), "tex: \\[ x^2 \\] end");
        assert_eq!(row_text(&term, 2), "open: \\[ oops");
        assert_eq!(row_text(&term, 3), "next line is visible");
        assert_eq!(row_text(&term, 4), "lone: \\] and \\x and \\\\[");
    }

    #[test]
    fn unterminated_readline_open_marker_does_not_hide_following_text() {
        let mut term = Terminal::new(40, 2);
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\\[\x1b[31mred then plain \\] text");
        // The open marker was real (ESC followed), but the missing close
        // marker must not suppress the text that follows.
        assert_eq!(row_text(&term, 0), "red then plain \\] text");
    }
}
