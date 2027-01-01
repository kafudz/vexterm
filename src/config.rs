//! User-facing defaults migrated from the supplied `st` configuration.
pub const APP_NAME: &str = "vexterm";
pub const TERM: &str = "vexterm-256color";
pub const DEFAULT_SHELL: &str = "/bin/sh";
pub const DEFAULT_COLS: usize = 80;
pub const DEFAULT_ROWS: usize = 24;
/* static int borderpx = 15; internal gap between window edge and text grid */
/* (upstream st default is 2) */
pub const BORDER_PX: usize = 15;
// 15 px gives an exact 9.0 px advance for JetBrains Mono (0.6 em), so cells
// have no wasted fractional gap between letters.
pub const FONT_SIZE: f32 = 15.0;
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 32.0;
pub const FONT_SIZE_STEP: f32 = 1.0;
pub const CURSOR_BLINK_INTERVAL_MS: u64 = 500;

/// First set environment variable among `names`. Call sites pass the
/// `VEXTERM_*` spelling only.
pub fn env_first(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| std::env::var(name).ok())
}

pub fn env_first_os(names: &[&str]) -> Option<std::ffi::OsString> {
    names.iter().find_map(std::env::var_os)
}
/// Minimum time between presented frames (~60 Hz). PTY-driven redraws are
/// coalesced to this interval so a chatty child cannot burn the CPU by
/// forcing one present per output batch.
pub const MIN_FRAME_INTERVAL_MS: u64 = 16;
pub const TAB_WIDTH: usize = 8;
/// st's `worddelimiters`: characters that act as word separators for
/// double-click selection. `VEXTERM_WORD_DELIMITERS`  overrides at runtime.
pub const WORD_DELIMITERS: &str = " !\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
/// st: doubleclicktimeout / tripleclicktimeout.
pub const DOUBLE_CLICK_TIMEOUT_MS: u64 = 300;
pub const TRIPLE_CLICK_TIMEOUT_MS: u64 = 600;
pub const MAX_COLS: usize = 512;
pub const MAX_ROWS: usize = 256;
pub const MAX_SCROLLBACK: usize = 10_000;
pub const MAX_SCROLLBACK_CELLS: usize = 1_000_000;
pub const MAX_INPUT_CHUNK: usize = 16 * 1024;
/// PTY-written input backlog bound. The event thread never blocks on a
/// full queue: once this is exceeded, further input is dropped (and
/// reported) instead of freezing the UI when the child stops reading.
pub const MAX_INPUT_QUEUE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_GRAPHEME_EXTENSIONS_PER_CELL: usize = 8;
pub const MAX_PASTE_BYTES: usize = 512 * 1024;
pub const MAX_OUTPUT_QUEUE_BYTES: usize = 1024 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
pub const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_TOTAL_FONT_BYTES: u64 = 64 * 1024 * 1024;
/// Loaded fallback faces. Kept above the combined primary + discovered +
/// monospace-fallback candidate count so broad-coverage faces (e.g. DejaVu
/// Sans Mono, which carries Hebrew/Arabic) are not crowded out of the chain.
pub const MAX_FONT_FACES: usize = 16;
pub const MAX_FONT_PATH_CANDIDATES: usize = 96;
pub const MAX_FONT_DISCOVERY_ENTRIES: usize = 1_024;
pub const MAX_DISCOVERED_FONT_CANDIDATES: usize = 64;
pub const MAX_AUTO_NERD_FONT_FACES: usize = 3;
pub const MAX_COLOR_EMOJI_FONTS: usize = 8;
pub const MAX_COLOR_EMOJI_FONT_PATH_BYTES: usize = 4 * 1024;
pub const MIN_COLOR_EMOJI_UNITS_PER_EM: u16 = 16;
pub const MAX_COLOR_EMOJI_UNITS_PER_EM: u16 = 16_384;
pub const MAX_COLOR_EMOJI_FONT_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_TOTAL_COLOR_EMOJI_FONT_BYTES: u64 = 48 * 1024 * 1024;
pub const MAX_COLOR_GLYPH_CACHE_ENTRIES: usize = 256;
pub const MAX_COLOR_GLYPH_CACHE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_COLOR_GLYPH_DIMENSION: usize = 128;
pub const MAX_CJK_FONT_PATH_BYTES: usize = 4 * 1024;
pub const MAX_CJK_FONT_BYTES: u64 = 48 * 1024 * 1024;
pub const MIN_CJK_UNITS_PER_EM: u16 = 16;
pub const MAX_CJK_UNITS_PER_EM: u16 = 16_384;
pub const MAX_CJK_GLYPH_DIMENSION: usize = 128;
pub const MAX_CJK_GLYPH_CACHE_ENTRIES: usize = 256;
pub const MAX_CJK_GLYPH_MISS_ENTRIES: usize = 512;
pub const MAX_CJK_GLYPH_CACHE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_FONT_SEARCH_DEPTH: usize = 2;
pub const MAX_CSI_PARAMS: usize = 32;
pub const MAX_CSI_SUBPARAMS: usize = 8;
pub const MAX_OSC_BYTES: usize = 64 * 1024;
pub const MAX_OSC52_BYTES: usize = 48 * 1024 - 8;
pub const MAX_CLIPBOARD_REQUESTS: usize = 8;
pub const MAX_WINDOW_REQUESTS: usize = 16;
/// Upper bound for spooled printer output held in memory before flushing.
pub const MAX_PRINTER_BYTES: usize = 512 * 1024;
/// Upper bound for the on-disk printer spool file. DEC printer output is
/// child-controlled, so without a file-side cap a program could append
/// forever (the default spool lives in `$XDG_RUNTIME_DIR`, often tmpfs).
pub const MAX_PRINTER_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Upper bound for one REP (`CSI Ps b`) graphic-repeat expansion. A repeat
/// count is a single small sequence, so an uncapped 65535 would amplify a
/// few input bytes into tens of thousands of cell writes on the UI thread.
pub const MAX_REP_COUNT: usize = 4096;
/// Upper bound for one dimension of a child-requested window pixel resize
/// (`CSI 4;h;w t`): u16 parameters would otherwise reach the window
/// manager as 65535px requests.
pub const MAX_WINDOW_PIXEL_DIMENSION: u32 = 16_384;
/// Bounds for decoded sixel images (payload, dimensions, pixels, count).
pub const MAX_SIXEL_PAYLOAD_BYTES: usize = 256 * 1024;
pub const MAX_SIXEL_DIMENSION: usize = 1024;
pub const MAX_SIXEL_PIXELS: usize = 512 * 512;
pub const MAX_SIXEL_IMAGES: usize = 4;
/// Bounds for `VEXTERM_KEYMAP`  entries (key-remap config).
pub const MAX_KEY_REMAPS: usize = 64;
pub const MAX_KEY_REMAP_BYTES: usize = 64;
pub const MAX_CSI_VALUE: u16 = 65_535;
// Pastel theme on a near-black blue-grey background: soft foreground
// #d7dce1, background #121314, cursor #6cb6ff, and a desaturated pastel
// ANSI palette (every entry stays light enough to read comfortably on
// #121314). Palette entry 0 is slightly lighter than the background so
// "black" cells remain distinguishable from the terminal background.
pub const BACKGROUND: (u8, u8, u8) = (0x12, 0x13, 0x14);
pub const FOREGROUND: (u8, u8, u8) = (0xd7, 0xdc, 0xe1);
pub const CURSOR: (u8, u8, u8) = (0x6c, 0xb6, 0xff);

pub const ANSI_PALETTE: [(u8, u8, u8); 16] = [
    (0x24, 0x27, 0x31),
    (0xee, 0x86, 0x9b),
    (0x9e, 0xd3, 0xa6),
    (0xe9, 0xcf, 0x8f),
    (0x8f, 0xb8, 0xea),
    (0xd0, 0xa5, 0xe8),
    (0x93, 0xd6, 0xd6),
    (0xd7, 0xdc, 0xe1),
    (0x6b, 0x72, 0x80),
    (0xff, 0xa8, 0xb8),
    (0xbc, 0xeb, 0xc4),
    (0xf7, 0xe3, 0xac),
    (0xb3, 0xd2, 0xf7),
    (0xe2, 0xc2, 0xf7),
    (0xb0, 0xec, 0xec),
    (0xf4, 0xf7, 0xfa),
];

pub const PRIMARY_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNLNerdFontMono-Regular.ttf",
    "/usr/share/fonts/nerd-fonts/JetBrainsMonoNerdFontMono-Regular.ttf",
    "/usr/share/fonts/truetype/nerd-fonts/JetBrainsMonoNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/VictorMonoNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/VictorMonoNerdFont-Regular.ttf",
    "/usr/share/fonts/truetype/victor-mono/VictorMonoNerdFont-Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
    "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
];

pub const MONOSPACE_FALLBACK_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/TTF/FiraCodeNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/FiraCodeNerdFont-Regular.ttf",
    "/usr/share/fonts/TTF/MesloLGS NF Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
    "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/liberation2/LiberationMono-Regular.ttf",
];

pub const COLOR_EMOJI_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/opentype/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/TTF/NotoColorEmoji.ttf",
    "/usr/local/share/fonts/NotoColorEmoji.ttf",
    // COLRv1 paint-graph fonts (rendered by the ttf-parser painter fallback).
    "/usr/share/fonts/TTF/TwemojiMozilla.ttf",
    "/usr/share/fonts/truetype/twemoji/TwemojiMozilla.ttf",
    "/usr/local/share/fonts/TwemojiMozilla.ttf",
];

pub const CJK_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/TTF/NotoSansCJK-Regular.ttc",
    "/usr/local/share/fonts/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "/usr/local/share/fonts/wqy-microhei.ttc",
];

pub const SOURCE_HAN_CJK_FONT_CANDIDATES: [&[&str]; 5] = [
    &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansJP-Regular.otf"],
    &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansKR-Regular.otf"],
    &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansCN-Regular.otf"],
    &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansTW-Regular.otf"],
    &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansHK-Regular.otf"],
];

pub const SYMBOL_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/TTF/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
    "/usr/share/fonts/TTF/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    // Script coverage the monospace chain lacks (Hebrew/Arabic for the
    // bidirectional renderer); loaded as glyph fallbacks only.
    "/usr/share/fonts/TTF/CaskaydiaCoveNerdFont-Regular.ttf",
    "/usr/share/fonts/TTF/CaskaydiaCoveNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/CousineNerdFontMono-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansHebrew-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansArabic-Regular.ttf",
    "/usr/share/fonts/noto/NotoNaskhArabic-Regular.ttf",
];

/// Bounds for the on-demand system font fallback.
pub const MAX_FALLBACK_FACES: usize = 64;
pub const MAX_FALLBACK_FONT_BYTES: u64 = 96 * 1024 * 1024;
pub const MAX_FALLBACK_ATTEMPTS: usize = 4;
pub const MAX_FALLBACK_MISSES: usize = 4096;
pub const MAX_FONT_LIST_BYTES: u64 = 16 * 1024 * 1024;

pub const FONT_SEARCH_DIRS: &[&str] = &[
    "/usr/share/fonts/nerd-fonts",
    "/usr/share/fonts/truetype/nerd-fonts",
    "/usr/share/fonts/TTF",
    "/usr/share/fonts/opentype",
    "/usr/share/fonts/truetype",
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    // Fedora/NixOS-style system locations (Arch paths above stay first).
    "/run/current-system/sw/share/fonts",
    "/nix/var/nix/profiles/default/share/fonts",
];
