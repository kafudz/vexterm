//! Colours and SGR: Rgb/Color/Style types, SGR attribute handling, OSC
//! colour overrides and palette resolution.

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn packed(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    DefaultFg,
    DefaultBg,
    Indexed(u8),
    Rgb(Rgb),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnderlineStyle {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Option<Color>,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub underline: UnderlineStyle,
    pub overline: bool,
    pub blink: bool,
    pub reverse: bool,
    pub invisible: bool,
    pub strike: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fg: Color::DefaultFg,
            bg: Color::DefaultBg,
            underline_color: None,
            bold: false,
            faint: false,
            italic: false,
            underline: UnderlineStyle::None,
            overline: false,
            blink: false,
            reverse: false,
            invisible: false,
            strike: false,
        }
    }
}

impl Terminal {
    pub(super) fn sgr_with_subparams(
        &mut self,
        params: &[Option<u16>],
        colon_params: &[Option<Vec<Option<u16>>>],
    ) {
        if params.is_empty() {
            self.style = Style::default();
            return;
        }
        let mut i = 0;
        while i < params.len() {
            let n = params[i].unwrap_or(0);
            if let Some(parts) = colon_params
                .get(i)
                .and_then(Option::as_ref)
                .filter(|parts| parts.len() > 1)
            {
                match n {
                    4 => {
                        self.style.underline = match parts.get(1).and_then(|v| *v).unwrap_or(0) {
                            1 => UnderlineStyle::Single,
                            2 => UnderlineStyle::Double,
                            3 => UnderlineStyle::Curly,
                            4 => UnderlineStyle::Dotted,
                            5 => UnderlineStyle::Dashed,
                            _ => UnderlineStyle::None,
                        };
                    }
                    38 | 48 | 58 => {
                        if let Some(color) = parse_colon_color(parts) {
                            self.set_sgr_color(n, color);
                        }
                    }
                    _ => {}
                }
                i += 1;
                continue;
            }
            match n {
                0 => self.style = Style::default(),
                1 => self.style.bold = true,
                2 => self.style.faint = true,
                3 => self.style.italic = true,
                4 => self.style.underline = UnderlineStyle::Single,
                5 | 6 => self.style.blink = true,
                7 => self.style.reverse = true,
                8 => self.style.invisible = true,
                9 => self.style.strike = true,
                21 => self.style.underline = UnderlineStyle::Double,
                22 => {
                    self.style.bold = false;
                    self.style.faint = false;
                }
                23 => self.style.italic = false,
                24 => self.style.underline = UnderlineStyle::None,
                25 => self.style.blink = false,
                27 => self.style.reverse = false,
                28 => self.style.invisible = false,
                29 => self.style.strike = false,
                53 => self.style.overline = true,
                55 => self.style.overline = false,
                59 => self.style.underline_color = None,
                30..=37 => self.style.fg = Color::Indexed((n - 30) as u8),
                39 => self.style.fg = Color::DefaultFg,
                40..=47 => self.style.bg = Color::Indexed((n - 40) as u8),
                49 => self.style.bg = Color::DefaultBg,
                90..=97 => self.style.fg = Color::Indexed((n - 90 + 8) as u8),
                100..=107 => self.style.bg = Color::Indexed((n - 100 + 8) as u8),
                38 | 48 | 58 => {
                    if let Some(mode) = params.get(i + 1).and_then(|v| *v) {
                        let color = match mode {
                            5 => params
                                .get(i + 2)
                                .and_then(|v| *v)
                                .map(|v| Color::Indexed(v.min(255) as u8)),
                            2 => {
                                let r = params.get(i + 2).and_then(|v| *v);
                                let g = params.get(i + 3).and_then(|v| *v);
                                let b = params.get(i + 4).and_then(|v| *v);
                                match (r, g, b) {
                                    (Some(r), Some(g), Some(b)) => Some(Color::Rgb(Rgb::new(
                                        r.min(255) as u8,
                                        g.min(255) as u8,
                                        b.min(255) as u8,
                                    ))),
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        if let Some(color) = color {
                            self.set_sgr_color(n, color);
                        }
                        i += if mode == 5 {
                            2
                        } else if mode == 2 {
                            4
                        } else {
                            1
                        };
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    pub(super) fn set_sgr_color(&mut self, code: u16, color: Color) {
        match code {
            38 => self.style.fg = color,
            48 => self.style.bg = color,
            58 => self.style.underline_color = Some(color),
            _ => {}
        }
    }

    pub fn palette_overrides(&self) -> PaletteOverrides {
        self.palette_overrides
    }

    pub fn resolve_color(&self, color: Color) -> Rgb {
        match color {
            Color::DefaultFg => self.palette_overrides[COLOR_SLOT_FG].unwrap_or(self.default_fg),
            Color::DefaultBg => self.palette_overrides[COLOR_SLOT_BG].unwrap_or(self.default_bg),
            Color::Rgb(rgb) => rgb,
            Color::Indexed(index) => {
                self.palette_overrides[usize::from(index)].unwrap_or_else(|| indexed_color(index))
            }
        }
    }
}

/// Parses ISO colon-form extended colors.
pub(super) fn parse_colon_color(parts: &[Option<u16>]) -> Option<Color> {
    match parts.get(1).and_then(|value| *value)? {
        5 if parts.len() == 3 => parts
            .get(2)
            .and_then(|value| *value)
            .map(|index| Color::Indexed(index.min(255) as u8)),
        2 => {
            let rgb_start = match parts.len() {
                5 => 2,
                6 if matches!(parts.get(2).copied(), Some(None) | Some(Some(0))) => 3,
                _ => return None,
            };
            let (r, g, b) = (
                parts.get(rgb_start).and_then(|value| *value)?,
                parts.get(rgb_start + 1).and_then(|value| *value)?,
                parts.get(rgb_start + 2).and_then(|value| *value)?,
            );
            Some(Color::Rgb(Rgb::new(
                r.min(255) as u8,
                g.min(255) as u8,
                b.min(255) as u8,
            )))
        }
        _ => None,
    }
}

/// Slots 0..=255 are the indexed palette; the two extra slots hold the
/// default foreground and background overridden through OSC 10/11.
pub const COLOR_SLOT_FG: usize = 256;
pub const COLOR_SLOT_BG: usize = 257;
pub const COLOR_SLOTS: usize = 258;

/// Per-terminal OSC 4/10/11 colour overrides, stored on the `Terminal`
/// (not process-global statics) so `reset()` clears them and independent
/// terminals/tests cannot interfere. The renderer snapshots this per frame.
pub type PaletteOverrides = [Option<Rgb>; COLOR_SLOTS];

/// Parses an X11/xterm colour spec: `#rgb`, `#rrggbb`, `#rrrgggbbb`,
/// `#rrrrggggbbbb` or `rgb:r/g/b` with 1-4 hex digits per component.
pub(super) fn parse_color_spec(spec: &str) -> Option<Rgb> {
    pub(super) fn component(hex: &str) -> Option<u8> {
        if hex.is_empty() || hex.len() > 4 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        let max = (1u32 << (4 * hex.len())) - 1;
        Some(((value * 255 + max / 2) / max) as u8)
    }
    let spec = spec.trim();
    if let Some(body) = spec.strip_prefix('#') {
        if body.is_empty() || body.len() % 3 != 0 || body.len() > 12 || !body.is_ascii() {
            return None;
        }
        let width = body.len() / 3;
        return Some(Rgb::new(
            component(&body[..width])?,
            component(&body[width..2 * width])?,
            component(&body[2 * width..])?,
        ));
    }
    let body = spec.strip_prefix("rgb:")?;
    let mut parts = body.split('/');
    let (r, g, b) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    Some(Rgb::new(component(r)?, component(g)?, component(b)?))
}

pub fn indexed_color(index: u8) -> Rgb {
    if index < 16 {
        let (r, g, b) = config::ANSI_PALETTE[index as usize];
        return Rgb::new(r, g, b);
    }
    if index < 232 {
        let n = index - 16;
        let levels = [0, 95, 135, 175, 215, 255];
        let r = levels[(n / 36) as usize];
        let g = levels[((n % 36) / 6) as usize];
        let b = levels[(n % 6) as usize];
        return Rgb::new(r, g, b);
    }
    let gray = 8 + (index - 232) * 10;
    Rgb::new(gray, gray, gray)
}
