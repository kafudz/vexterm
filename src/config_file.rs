//! Persistent user configuration (`config.toml`).
//!
//! Load order and precedence:
//!   compile-time defaults < config file < `VEXTERM_*` environment < CLI flags
//!
//! The file is optional: a missing file means defaults. A file that fails
//! to parse or validate is rejected as a whole (the caller falls back to
//! defaults at startup, or keeps the previous configuration on reload) —
//! partially-valid configuration is never applied. Files that are not
//! regular files owned by the current user, or that are group/world
//! writable, are refused: a writable config could otherwise smuggle a
//! hostile `shell` into the next launch.

use serde::Deserialize;
use std::path::PathBuf;
use std::time::SystemTime;

use crate::config;
use crate::terminal::Rgb;

/// Highest config schema version this build understands.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VextermConfig {
    pub terminal: TerminalConfig,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub colors: ColorsConfig,
    pub behavior: BehaviorConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalConfig {
    /// Shell program (absolute path). `None` = `$SHELL` env, else `/bin/sh`.
    pub shell: Option<String>,
    /// Scrollback lines retained per session.
    pub scrollback: usize,
    /// `"block"` | `"underline"` | `"bar"` (case-insensitive).
    pub cursor_style: String,
    pub cursor_blink: bool,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            shell: None,
            scrollback: config::MAX_SCROLLBACK,
            cursor_style: "block".to_owned(),
            cursor_blink: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontConfig {
    /// Font family name, fontconfig pattern, or path (like `vexterm -f`).
    pub family: Option<String>,
    /// Logical point size; validated against MIN/MAX_FONT_SIZE.
    pub size: f32,
    /// Bold face: filesystem path or fontconfig pattern.
    pub bold: Option<String>,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: None,
            size: config::FONT_SIZE,
            bold: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WindowConfig {
    /// Initial window pixel width (used only without `-g`).
    pub width: Option<u32>,
    /// Initial window pixel height (used only without `-g`).
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColorsConfig {
    /// `#rrggbb` (or `#rgb`); `None` = built-in theme.
    pub background: Option<String>,
    /// `#rrggbb` (or `#rgb`); `None` = built-in theme.
    pub foreground: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BehaviorConfig {
    /// Copy the selection to CLIPBOARD on mouse release.
    pub copy_on_select: bool,
    /// Require a second close request within a few seconds to quit.
    pub confirm_close: bool,
}

/// Serde mirror of the on-disk format. All sections/fields optional so a
/// partial file merges over defaults; unknown fields are ignored (with
/// the schema-version gate below providing forward compatibility).
#[derive(Debug, Deserialize, Default)]
struct RawConfig {
    version: Option<u32>,
    #[serde(default)]
    terminal: RawTerminal,
    #[serde(default)]
    font: RawFont,
    #[serde(default)]
    window: RawWindow,
    #[serde(default)]
    colors: RawColors,
    #[serde(default)]
    behavior: RawBehavior,
}

#[derive(Debug, Deserialize, Default)]
struct RawTerminal {
    shell: Option<String>,
    scrollback: Option<usize>,
    cursor_style: Option<String>,
    cursor_blink: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawFont {
    family: Option<String>,
    size: Option<f32>,
    bold: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawWindow {
    width: Option<u32>,
    height: Option<u32>,
}

#[derive(Debug, Deserialize, Default)]
struct RawColors {
    background: Option<String>,
    foreground: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawBehavior {
    copy_on_select: Option<bool>,
    confirm_close: Option<bool>,
}

/// A loaded configuration plus where it came from. `modified` is the
/// file's mtime at load time (None when the file did not exist), used by
/// the app's reload poller.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub path: PathBuf,
    pub config: VextermConfig,
    pub modified: Option<SystemTime>,
}

#[derive(Debug)]
pub enum ConfigError {
    /// Unreadable / unsafe file (permissions, not a regular file, ...).
    Io(String),
    /// TOML syntax or validation failures (all of them, joined).
    Invalid(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(message) => write!(f, "{message}"),
            ConfigError::Invalid(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Default config path: `$VEXTERM_CONFIG`, else
/// `$XDG_CONFIG_HOME/vexterm/config.toml`, else `~/.config/vexterm/config.toml`.
pub fn config_path() -> PathBuf {
    if let Some(path) = std::env::var_os("VEXTERM_CONFIG") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("vexterm/config.toml");
        }
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| std::ffi::OsString::from("."));
    PathBuf::from(home).join(".config/vexterm/config.toml")
}

/// Loads the config at `path`. A missing file yields defaults (no error).
/// An existing file must pass the permission checks, parse, migrate, and
/// validate, or the whole load fails.
pub fn load_from(path: &std::path::Path) -> Result<LoadedConfig, ConfigError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LoadedConfig {
                path: path.to_path_buf(),
                config: VextermConfig::default(),
                modified: None,
            });
        }
        Err(error) => {
            return Err(ConfigError::Io(format!(
                "could not stat config {}: {error}",
                path.display()
            )));
        }
    };
    if !metadata.is_file() {
        return Err(ConfigError::Io(format!(
            "config {} is not a regular file",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(ConfigError::Io(format!(
                "config {} is owned by another user; refusing to load it",
                path.display()
            )));
        }
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err(ConfigError::Io(format!(
                "config {} is group/world writable; refusing to load it \
                 (chmod 0600 recommended)",
                path.display()
            )));
        }
    }
    let text = std::fs::read_to_string(path).map_err(|error| {
        ConfigError::Io(format!("could not read config {}: {error}", path.display()))
    })?;
    let config = parse_config(&text)?;
    Ok(LoadedConfig {
        path: path.to_path_buf(),
        config,
        modified: metadata.modified().ok(),
    })
}

/// Parses and validates config text (the testable core of `load_from`).
pub fn parse_config(text: &str) -> Result<VextermConfig, ConfigError> {
    let raw: RawConfig = toml::from_str(text)
        .map_err(|error| ConfigError::Invalid(format!("invalid TOML: {error}")))?;
    migrate(raw.version)?;
    let mut config = VextermConfig::default();
    config.terminal.shell = raw.terminal.shell;
    if let Some(scrollback) = raw.terminal.scrollback {
        config.terminal.scrollback = scrollback;
    }
    if let Some(style) = raw.terminal.cursor_style {
        config.terminal.cursor_style = style;
    }
    if let Some(blink) = raw.terminal.cursor_blink {
        config.terminal.cursor_blink = blink;
    }
    config.font.family = raw.font.family;
    if let Some(size) = raw.font.size {
        config.font.size = size;
    }
    config.font.bold = raw.font.bold;
    config.window = WindowConfig {
        width: raw.window.width,
        height: raw.window.height,
    };
    config.colors = ColorsConfig {
        background: raw.colors.background,
        foreground: raw.colors.foreground,
    };
    config.behavior = BehaviorConfig {
        copy_on_select: raw.behavior.copy_on_select.unwrap_or(false),
        confirm_close: raw.behavior.confirm_close.unwrap_or(false),
    };
    config.validate()?;
    Ok(config)
}

/// Schema migration gate. Files without a `version` key are treated as
/// the current version (the format was introduced at v1, so absence
/// means a hand-written current file); anything newer than this build
/// understands is rejected rather than misapplied.
fn migrate(version: Option<u32>) -> Result<u32, ConfigError> {
    match version {
        None | Some(0) | Some(1) => Ok(CONFIG_SCHEMA_VERSION),
        Some(newer) => Err(ConfigError::Invalid(format!(
            "config schema version {newer} is newer than supported \
             ({CONFIG_SCHEMA_VERSION}); upgrade vexterm or remove the version key"
        ))),
    }
}

impl VextermConfig {
    /// Validates every field; collects all problems into one error.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let mut problems: Vec<String> = Vec::new();
        if !self.font.size.is_finite()
            || !(config::MIN_FONT_SIZE..=config::MAX_FONT_SIZE).contains(&self.font.size)
        {
            problems.push(format!(
                "font.size {} is outside the supported range {}..={}",
                self.font.size,
                config::MIN_FONT_SIZE,
                config::MAX_FONT_SIZE
            ));
        }
        if self.terminal.scrollback > 1_000_000 {
            problems.push(format!(
                "terminal.scrollback {} exceeds the 1000000 line maximum",
                self.terminal.scrollback
            ));
        }
        if !matches!(
            self.terminal.cursor_style.to_ascii_lowercase().as_str(),
            "block" | "underline" | "bar"
        ) {
            problems.push(format!(
                "terminal.cursor_style {:?} must be \"block\", \"underline\", or \"bar\"",
                self.terminal.cursor_style
            ));
        }
        if let Some(shell) = &self.terminal.shell {
            if shell.is_empty() || !std::path::Path::new(shell).is_absolute() {
                problems.push(format!("terminal.shell {shell:?} must be an absolute path"));
            }
        }
        for (name, dimension) in [
            ("window.width", self.window.width),
            ("window.height", self.window.height),
        ] {
            if let Some(value) = dimension {
                if !(80..=16_384).contains(&value) {
                    problems.push(format!(
                        "{name} {value} is outside the supported range 80..=16384"
                    ));
                }
            }
        }
        for (name, value) in [
            ("colors.background", &self.colors.background),
            ("colors.foreground", &self.colors.foreground),
        ] {
            if let Some(spec) = value {
                if parse_hex_color(spec).is_none() {
                    problems.push(format!(
                        "{name} {spec:?} must be a #rrggbb or #rgb hex color"
                    ));
                }
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(ConfigError::Invalid(format!(
                "invalid configuration: {}",
                problems.join("; ")
            )))
        }
    }

    /// Parsed default foreground color, if configured.
    pub fn foreground_rgb(&self) -> Option<Rgb> {
        self.colors.foreground.as_deref().and_then(parse_hex_color)
    }

    /// Parsed default background color, if configured.
    pub fn background_rgb(&self) -> Option<Rgb> {
        self.colors.background.as_deref().and_then(parse_hex_color)
    }

    /// Cursor style name (validated) mapped to the terminal enum value
    /// by the caller via `cursor_style_name`.
    pub fn cursor_style_name(&self) -> &str {
        &self.terminal.cursor_style
    }
}

/// Parses `#rrggbb` / `#rgb` (with or without '#') into RGB.
pub fn parse_hex_color(spec: &str) -> Option<Rgb> {
    let hex = spec.strip_prefix('#').unwrap_or(spec);
    let channel = |s: &str| u8::from_str_radix(s, 16).ok();
    match hex.len() {
        6 => Some(Rgb::new(
            channel(&hex[0..2])?,
            channel(&hex[2..4])?,
            channel(&hex[4..6])?,
        )),
        3 => {
            let mut chars = hex.chars();
            let expand = |c: char| -> Option<u8> {
                let value = c.to_digit(16)? as u8;
                Some(value * 16 + value)
            };
            Some(Rgb::new(
                expand(chars.next()?)?,
                expand(chars.next()?)?,
                expand(chars.next()?)?,
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(label: &str, mode: u32, content: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "vexterm-config-test-{}-{unique}-{label}.toml",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, content).expect("write config");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .expect("chmod config");
        }
        path
    }

    #[test]
    fn missing_file_yields_defaults() {
        let path = std::env::temp_dir().join("vexterm-config-test-definitely-missing-xyz.toml");
        let _ = std::fs::remove_file(&path);
        let loaded = load_from(&path).expect("missing file is defaults");
        assert_eq!(loaded.config, VextermConfig::default());
        assert!(loaded.modified.is_none());
    }

    #[test]
    fn full_file_parses_and_partial_fields_merge_over_defaults() {
        let config = parse_config(
            "[terminal]\nshell = \"/bin/zsh\"\nscrollback = 500\ncursor_style = \"Bar\"\n\
             cursor_blink = false\n[font]\nsize = 18.5\n\
             [window]\nwidth = 1100\nheight = 700\n\
             [colors]\nbackground = \"#000000\"\nforeground = \"#d8dee9\"\n\
             [behavior]\ncopy_on_select = true\nconfirm_close = true\n",
        )
        .expect("valid config");
        assert_eq!(config.terminal.shell.as_deref(), Some("/bin/zsh"));
        assert_eq!(config.terminal.scrollback, 500);
        assert_eq!(config.font.size, 18.5);
        assert_eq!(config.window.width, Some(1100));
        assert_eq!(config.background_rgb(), Some(Rgb::new(0, 0, 0)));
        assert_eq!(config.foreground_rgb(), Some(Rgb::new(0xd8, 0xde, 0xe9)));
        assert!(config.behavior.copy_on_select && config.behavior.confirm_close);
        // Untouched sections keep defaults.
        assert_eq!(config.font.family, None);
    }

    #[test]
    fn invalid_values_are_rejected() {
        for (text, needle) in [
            ("[font]\nsize = 100.0\n", "font.size"),
            ("[font]\nsize = 1.0\n", "font.size"),
            ("[terminal]\ncursor_style = \"crosshair\"\n", "cursor_style"),
            ("[terminal]\nshell = \"relative/sh\"\n", "terminal.shell"),
            ("[window]\nwidth = 10\n", "window.width"),
            ("[colors]\nbackground = \"banana\"\n", "colors.background"),
            ("version = 99\n", "schema version"),
            ("[terminal\n", "invalid TOML"),
        ] {
            let error = parse_config(text).expect_err("must reject");
            assert!(
                error.to_string().contains(needle),
                "{text:?} error {error} lacks {needle:?}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn writable_config_is_refused() {
        let path = temp_config("writable", 0o666, "[font]\nsize = 14.0\n");
        let error = load_from(&path).expect_err("world-writable config must be refused");
        assert!(error.to_string().contains("writable"), "{error}");
        let _ = std::fs::remove_file(&path);

        let path = temp_config("private", 0o600, "[font]\nsize = 14.0\n");
        let loaded = load_from(&path).expect("private config loads");
        assert_eq!(loaded.config.font.size, 14.0);
        assert!(loaded.modified.is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hex_color_forms_parse() {
        assert_eq!(parse_hex_color("#a1b2c3"), Some(Rgb::new(0xa1, 0xb2, 0xc3)));
        assert_eq!(parse_hex_color("#abc"), Some(Rgb::new(0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex_color("112233"), Some(Rgb::new(0x11, 0x22, 0x33)));
        assert_eq!(parse_hex_color("#12"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
        assert_eq!(parse_hex_color(""), None);
    }
}
