# Configuration

VexTerm reads an optional TOML configuration file. Compile-time defaults
apply when the file is missing; `VEXTERM_*` environment variables and CLI
flags override file values (see precedence below).

## File location

1. `$VEXTERM_CONFIG` (if set)
2. `$XDG_CONFIG_HOME/vexterm/config.toml`
3. `~/.config/vexterm/config.toml`

Example `~/.config/vexterm/config.toml`:

```toml
version = 1

[terminal]
shell = "/bin/zsh"
scrollback = 10000
cursor_style = "block"
cursor_blink = true

[font]
family = "JetBrainsMono Nerd Font Mono"
size = 14.0
bold = "JetBrainsMono Nerd Font Mono"

[window]
width = 1100
height = 700

[colors]
background = "#121314"
foreground = "#d8dee9"

[behavior]
copy_on_select = false
confirm_close = true
```

## Settings

| Key | Type | Default | Notes |
| --- | --- | --- | --- |
| `version` | integer | 1 | Schema version. Missing = current. Newer than supported = file refused. |
| `terminal.shell` | string (absolute path) | `$SHELL`, else `/bin/sh` | Relative paths are rejected. Precedence: `-e`/command args > `VEXTERM_SHELL` > this > `$SHELL`. |
| `terminal.scrollback` | integer 0..=1000000 | 10000 | Lines retained per session; the global cell budget (1M cells) still applies. |
| `terminal.cursor_style` | `"block"`/`"underline"`/`"bar"` | `"block"` | Power-on cursor shape; DECSCUSR overrides at runtime. |
| `terminal.cursor_blink` | bool | `true` | Power-on cursor blink. |
| `font.family` | string | auto-detected | Fontconfig pattern or path, same syntax as `-f`. Precedence: `-f` > `VEXTERM_FONT` > this. |
| `font.size` | float 8.0..=32.0 | 15.0 | Logical points. Precedence: `-f` spec size > this. |
| `font.bold` | string | auto-detected companion | Path or fontconfig pattern for the bold face. |
| `window.width` / `window.height` | integer 80..=16384 | derived from cols×rows | Initial window pixels; only used without `-g` geometry. |
| `colors.background` / `colors.foreground` | `#rrggbb` or `#rgb` | built-in theme | Default colors; OSC 10/11 overrides still win. |
| `behavior.copy_on_select` | bool | `false` | Copy selection to CLIPBOARD on mouse release (PRIMARY is always updated). |
| `behavior.confirm_close` | bool | `false` | First close request arms a 3 s window (title prompt); a second exits. |

Unknown keys/sections are ignored. Every field is optional; missing
fields keep their defaults.

## Validation and file safety

The whole file is validated before anything is applied — a file with any
invalid value (font size out of range, non-absolute shell, bad color
string, bad cursor style, dimensions out of range, TOML syntax error,
newer schema version) is rejected and the previous/default configuration
is kept, with the reason printed to stderr. The file must be a regular
file owned by the current user and must not be group/world writable
(`chmod 0600` recommended); otherwise it is refused. A missing file is
not an error.

## Reload

The file's mtime is polled about once a second. On change, the file is
reloaded and validated; on success the runtime-safe subset is applied
immediately:

- `font.size`
- `terminal.cursor_style`, `terminal.cursor_blink`
- `colors.background`, `colors.foreground`
- `terminal.scrollback`
- `behavior.*`

Structural settings require a restart: `font.family`, `font.bold`,
`terminal.shell`, `window.width`/`height`. An invalid edit keeps the
previous configuration and shows a title alert until fixed.

## Search

`Ctrl+Shift+F` opens scrollback search: type to filter (case-insensitive,
combining-mark aware), `Enter`/`F3` next match, `Shift+F3` previous,
`Esc`/`Ctrl+C` cancels and restores the prior selection, toggling the
shortcut off keeps the highlighted match as the selection. The current
match is highlighted via the normal selection rendering and the viewport
scrolls to it; the window title shows `Search: <query> (i/n)` while active.

## Environment variables (unchanged, still highest precedence)

`VEXTERM_FONT`, `VEXTERM_SHELL`, `VEXTERM_CONFIG`, `VEXTERM_OSC52`,
`VEXTERM_PRINTER_FILE`, `VEXTERM_KEYMAP`, `VEXTERM_CJK_FONT`,
`VEXTERM_CJK_REGION`, `VEXTERM_COLOR_EMOJI_FONT`, `VEXTERM_BOLD_FONT`,
`VEXTERM_FALLBACK_FONTS`, `VEXTERM_WORD_DELIMITERS`, `VEXTERM_PROFILE`
(update-time stats to stderr every 600 output batches).
