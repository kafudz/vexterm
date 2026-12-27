//! Stateless byte-level helpers: base64, OSC targets, DEC special graphics.

use crate::terminal::ClipboardSelection;

/// OSC numbers handled by `Terminal::osc_color`.
pub(super) fn osc_color_command(command: &[u8]) -> Option<u16> {
    let number: u16 = std::str::from_utf8(command).ok()?.parse().ok()?;
    matches!(number, 4 | 10 | 11 | 12 | 104 | 110 | 111).then_some(number)
}

pub(super) fn parse_clipboard_selection(target: &[u8]) -> Option<ClipboardSelection> {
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
    if !remainder.is_empty() {
        return None;
    }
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

pub(super) fn base64_value(byte: u8) -> Option<u8> {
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
pub(super) fn map_dec_special(byte: u8, enabled: bool) -> char {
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
