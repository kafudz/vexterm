use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(feature = "renderer-profile")]
use std::time::Instant;

use fontdue::{Font, FontSettings};
use swash::scale::{
    image::{Content as SwashContent, Image as SwashImage},
    Render as SwashRender, ScaleContext, Source as SwashSource, StrikeWith,
};
use swash::{CacheKey as SwashCacheKey, FontRef as SwashFontRef};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::config;
use crate::terminal::{
    indexed_color, Cell, Color, CursorShape, PaletteOverrides, Rgb, Selection, Style, Terminal,
    UnderlineStyle, COLOR_SLOTS,
};

mod bidi;
mod cell;
mod colr;
mod draw;
mod fallback;
mod font;
mod frame;
mod glyphs;
mod line;
mod overlay;
mod shaping;
mod special;

use bidi::*;
use colr::*;
use draw::*;
use font::*;
use special::*;

/// Inclusive rectangular (block) selection as
/// `((min_col, min_row), (max_col, max_row))` in viewport coordinates.
/// When present it takes precedence over the linear `Selection`.
pub type RectSelection = ((usize, usize), (usize, usize));

const MAX_SHAPED_CLUSTER_BYTES: usize = (1 + config::MAX_GRAPHEME_EXTENSIONS_PER_CELL) * 4;
const MAX_SHAPED_GLYPHS_PER_CLUSTER: usize = 32;
const MAX_SHAPED_RUN_BYTES: usize = 64;
const MAX_SHAPED_GLYPHS_PER_RUN: usize = 64;
const MAX_SHAPED_CACHE_ENTRIES: usize = 512;
const MAX_COLOR_SHAPED_CACHE_ENTRIES: usize = 128;
const MAX_GLYPH_CACHE_ENTRIES: usize = 4_096;
const MAX_GLYPH_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_GLYPH_BITMAP_DIMENSION: usize = 128;

#[cfg(feature = "renderer-profile")]
const PROFILE_REPORT_INTERVAL_FRAMES: u64 = 300;

const MAX_COLOR_EMOJI_CLUSTER_BYTES: usize = MAX_SHAPED_CLUSTER_BYTES;
const MAX_COLOR_EMOJI_GLYPHS: usize = 32;

#[derive(Clone)]
struct GlyphBitmap {
    xmin: i32,
    ymin: i32,
    advance_width: f32,
    width: usize,
    height: usize,
    bitmap: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShapedGlyph {
    glyph_id: u16,
    x_advance: i32,
    x_offset: i32,
    y_offset: i32,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum GlyphCacheKey {
    Scalar(char),
    BoldScalar(char),
    ItalicScalar { ch: char, bold: bool },
    Indexed { face_index: usize, glyph_id: u16 },
    IndexedBold { glyph_id: u16 },
}

struct CellRenderTarget<'a> {
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    selected: bool,
    blink_on: bool,
}

#[derive(Clone, Copy)]
struct GlyphBounds {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

#[derive(Clone, Copy)]
struct GlyphDrawStyle {
    color: Rgb,
    italic: bool,
    clip_left: usize,
    clip_right: usize,
    clip_top: usize,
    clip_bottom: usize,
}

struct ShapedRenderTarget<'a> {
    bounds: GlyphBounds,
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    color: Rgb,
    italic: bool,
    bold: bool,
    baseline_offset: usize,
}

struct RowRenderTarget<'a> {
    line: &'a [Cell],
    row: usize,
    cols: usize,
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    selection: Option<Selection>,
    rect_selection: Option<RectSelection>,
    blink_on: bool,
}

struct FallbackRangeTarget<'a> {
    line: &'a [Cell],
    start_col: usize,
    end_col: usize,
    row: usize,
    y: usize,
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    selection: Option<Selection>,
    rect_selection: Option<RectSelection>,
    blink_on: bool,
}

struct ShapedRunTarget<'a> {
    line: &'a [Cell],
    start_col: usize,
    end_col: usize,
    text: &'a str,
    y: usize,
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    selected: bool,
}

struct ShapedRunText {
    bytes: [u8; MAX_SHAPED_RUN_BYTES],
    len: usize,
}

impl ShapedRunText {
    fn new() -> Self {
        Self {
            bytes: [0; MAX_SHAPED_RUN_BYTES],
            len: 0,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn push_char(&mut self, ch: char) -> bool {
        let mut encoded = [0_u8; 4];
        let bytes = ch.encode_utf8(&mut encoded).as_bytes();
        let Some(end) = self.len.checked_add(bytes.len()) else {
            return false;
        };
        let Some(destination) = self.bytes.get_mut(self.len..end) else {
            return false;
        };
        destination.copy_from_slice(bytes);
        self.len = end;
        true
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or_default()
    }
}

#[derive(Clone, Copy)]
struct ScaledGlyphDrawStyle {
    draw: GlyphDrawStyle,
    x_scale: f32,
}

struct ColorEmojiRenderTarget<'a> {
    bounds: GlyphBounds,
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    opacity: u8,
}

#[cfg(feature = "renderer-profile")]
#[derive(Clone, Copy, Default)]
struct RendererProfile {
    frames: u64,
    render_ns_total: u64,
    render_ns_max: u64,
    /// Time inside rustybuzz shaping (cache-miss path) vs glyph
    /// rasterization (cache-miss path), so shaping and raster cost can
    /// be told apart from overall frame time.
    shaping_ns_total: u64,
    raster_ns_total: u64,
    rendered_cells: u64,
    shaped_runs: u64,
    fallback_runs: u64,
    glyph_hits: u64,
    glyph_misses: u64,
    glyph_evictions: u64,
    shaped_hits: u64,
    shaped_misses: u64,
    shaped_evictions: u64,
    cjk_hits: u64,
    cjk_misses: u64,
    cjk_negative_hits: u64,
    cjk_evictions: u64,
    color_glyph_hits: u64,
    color_glyph_misses: u64,
    color_glyph_evictions: u64,
    color_shape_hits: u64,
    color_shape_misses: u64,
    color_shape_evictions: u64,
}

#[cfg(feature = "renderer-profile")]
impl RendererProfile {
    fn report(&self, reason: &str) {
        let frames = self.frames.max(1);
        let average_us = self.render_ns_total / frames / 1_000;
        let max_us = self.render_ns_max / 1_000;
        let glyph_lookups = self.glyph_hits.saturating_add(self.glyph_misses).max(1);
        let shaped_lookups = self.shaped_hits.saturating_add(self.shaped_misses).max(1);
        let cjk_lookups = self.cjk_hits.saturating_add(self.cjk_misses).max(1);
        let color_lookups = self
            .color_glyph_hits
            .saturating_add(self.color_glyph_misses)
            .max(1);
        eprintln!(
            "vexterm profile ({reason}): frames={frames}, render_avg={average_us}us, render_max={max_us}us, cells={}, shaped_runs={}, fallback_runs={}",
            self.rendered_cells, self.shaped_runs, self.fallback_runs
        );
        eprintln!(
            "vexterm profile breakdown: shaping_avg={}us, raster_avg={}us (per frame, cache-miss paths)",
            self.shaping_ns_total / frames / 1_000,
            self.raster_ns_total / frames / 1_000
        );
        eprintln!(
            "vexterm profile caches: glyph_hit={:.1}% ({}/{}), shaped_hit={:.1}% ({}/{}), CJK_hit={:.1}% ({}/{}), color_glyph_hit={:.1}% ({}/{}), color_shape_hit={:.1}% ({}/{}), evictions glyph={} shaped={} CJK={} color={}",
            self.glyph_hits as f64 * 100.0 / glyph_lookups as f64,
            self.glyph_hits, glyph_lookups,
            self.shaped_hits as f64 * 100.0 / shaped_lookups as f64,
            self.shaped_hits, shaped_lookups,
            self.cjk_hits as f64 * 100.0 / cjk_lookups as f64,
            self.cjk_hits, cjk_lookups,
            self.color_glyph_hits as f64 * 100.0 / color_lookups as f64,
            self.color_glyph_hits, color_lookups,
            self.color_shape_hits as f64 * 100.0 / self.color_shape_hits.saturating_add(self.color_shape_misses).max(1) as f64,
            self.color_shape_hits, self.color_shape_hits.saturating_add(self.color_shape_misses),
            self.glyph_evictions, self.shaped_evictions, self.cjk_evictions,
            self.color_glyph_evictions.saturating_add(self.color_shape_evictions)
        );
        if self.cjk_negative_hits > 0 {
            eprintln!(
                "vexterm profile CJK negative-cache hits={}",
                self.cjk_negative_hits
            );
        }
    }
}

/// CPU rasterizer with bounded glyph, grapheme, and text-run shaping caches.
type ShapedCache = HashMap<String, Option<(usize, Arc<[ShapedGlyph]>)>>;

pub struct Renderer {
    /// Per-frame snapshot of the terminal's OSC palette overrides.
    palette: PaletteOverrides,
    fonts: Vec<FontFace>,
    /// Real Bold face matching the primary font, when installed.
    bold_font: Option<FontFace>,
    italic_font: Option<FontFace>,
    /// An unfocused window draws the cursor as an outline.
    focused: bool,
    bold_italic_font: Option<FontFace>,
    color_emoji_fonts: Vec<ColorEmojiFace>,
    cjk_font: Option<CjkFontFace>,
    fallback: fallback::Fallback,
    cjk_glyph_cache: HashMap<char, GlyphBitmap>,
    cjk_glyph_cache_order: VecDeque<char>,
    cjk_glyph_cache_bytes: usize,
    cjk_missing_glyphs: HashSet<char>,
    cjk_missing_glyph_order: VecDeque<char>,
    swash_context: ScaleContext,
    color_glyph_cache: HashMap<(usize, u16), Option<ColorGlyphBitmap>>,
    color_glyph_cache_order: VecDeque<(usize, u16)>,
    color_glyph_cache_bytes: usize,
    color_shaped_cache: ShapedCache,
    color_shaped_cache_order: VecDeque<String>,
    /// Requested logical size (what Ctrl +/- steps through).
    font_size: f32,
    /// Logical-to-physical scale factor from the window (HiDPI / fractional
    /// scaling). Fonts and the frame border are rasterized at
    /// `font_size * scale` / `BORDER_PX * scale` physical pixels.
    scale: f64,
    /// Size actually rasterized: `font_size * scale` nudged so the cell
    /// advance is a whole number of pixels, keeping every size equally crisp.
    raster_size: f32,
    cell_width: usize,
    cell_height: usize,
    baseline_offset: usize,
    glyph_cache: HashMap<GlyphCacheKey, GlyphBitmap>,
    glyph_cache_order: VecDeque<GlyphCacheKey>,
    /// CLOCK second-chance flags: glyphs touched since the last eviction
    /// sweep survive one sweep (flag cleared + requeued) instead of being
    /// evicted purely by insertion order.
    glyph_cache_referenced: std::collections::HashSet<GlyphCacheKey>,
    glyph_cache_bytes: usize,
    shaped_cache_order: VecDeque<(bool, String)>,
    shaped_cache: ShapedCache,
    shaped_run_cache: ShapedCache,
    // DECSCNM (whole-screen reverse video) state for the frame being drawn.
    screen_reverse: bool,
    /// Per-row pixel cache for damage tracking: rows whose content hash is
    /// unchanged since the last frame are blitted from here instead of
    /// being re-rasterized.
    row_cache: Vec<Vec<u32>>,
    row_hashes: Vec<Option<u64>>,
    row_cache_width: usize,
    prev_palette: PaletteOverrides,
    prev_reverse: bool,
    /// Background packed into the previous frame's fill; a change
    /// damages the whole frame.
    prev_frame_background: Option<Rgb>,
    /// Cursor row (terminal row index) drawn on the previous frame.
    /// The cursor is painted after the row cache snapshot and is not
    /// in the row content hash, so forgetting this row when the cursor
    /// moves leaves a ghost block on damage-uploading backends.
    prev_cursor_row: Option<usize>,
    /// Sixel image spans (y_start, y_end in pixels, pre-clamp) drawn on
    /// the previous frame, for the same reason: a moved/removed image
    /// must re-damage its old span.
    prev_sixel_spans: Vec<(usize, usize)>,
    /// Previous surface (width, height) actually drawn. Any change
    /// forces a full-frame damage and invalidates overlay bands:
    /// slack/border pixels outside the grid are not covered by row
    /// bands, and damage-uploading backends (X11 shm_put_image,
    /// Wayland buffer damage) would leave newly exposed pixels at
    /// their initial (black) window contents - visible as black bars
    /// on top/bottom after a resize.
    prev_surface_size: (usize, usize),
    #[cfg(feature = "renderer-profile")]
    profile: RendererProfile,
}

impl Renderer {
    pub fn new(
        explicit_font: Option<&std::path::Path>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let font_paths = find_fonts(explicit_font);
        if font_paths.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "No supported TTF font found. Install JetBrainsMono Nerd Font, DejaVu Sans Mono, or set VEXTERM_FONT.",
            ).into());
        }
        // The CJK collection is large and the emoji face is optional: read them
        // on worker threads while the primary fonts load so a terminal spawned
        // from a launcher shows its window sooner.
        let cjk_region = selected_cjk_collection_index();
        let (loaded, color_emoji_fonts, cjk_font) = std::thread::scope(|scope| {
            let emoji = scope.spawn(|| load_color_emoji_fonts(&find_color_emoji_fonts()));
            let cjk = scope.spawn(|| load_cjk_font(&find_cjk_font_paths(cjk_region), cjk_region));
            let loaded = load_fonts(&font_paths, config::FONT_SIZE);
            (
                loaded,
                emoji.join().unwrap_or_default(),
                cjk.join().unwrap_or(None),
            )
        });
        let (fonts, cell_width, cell_height, baseline_offset) = loaded?;

        if let Some(primary) = fonts.first() {
            eprintln!("vexterm: primary font: {}", primary.path.display());
        }

        if let Some(face) = cjk_font.as_ref() {
            eprintln!("vexterm: CJK fallback font: {}", face.path.display());
        } else {
            eprintln!(
                "vexterm: CJK fallback font not found; install noto-fonts-cjk, a Source Han CJK regional font, or set VEXTERM_CJK_FONT"
            );
        }

        let raster_size = fonts.first().map_or(config::FONT_SIZE, |primary| {
            snapped_raster_size(&primary.font, config::FONT_SIZE)
        });
        let bold_font = fonts
            .first()
            .and_then(|primary| load_bold_companion(&primary.path));
        if let Some(face) = bold_font.as_ref() {
            eprintln!("vexterm: bold font: {}", face.path.display());
        }
        let italic_font = fonts
            .first()
            .and_then(|primary| load_italic_companion(&primary.path, false));
        let bold_italic_font = fonts
            .first()
            .and_then(|primary| load_italic_companion(&primary.path, true));
        if let Some(face) = italic_font.as_ref() {
            eprintln!("vexterm: italic font: {}", face.path.display());
        }

        let base_faces = fonts.len();
        Ok(Self {
            palette: [None; COLOR_SLOTS],
            fonts,
            bold_font,
            italic_font,
            bold_italic_font,
            focused: true,
            color_emoji_fonts,
            cjk_font,
            fallback: fallback::Fallback::new(base_faces),
            cjk_glyph_cache: HashMap::with_capacity(config::MAX_CJK_GLYPH_CACHE_ENTRIES),
            cjk_glyph_cache_order: VecDeque::with_capacity(config::MAX_CJK_GLYPH_CACHE_ENTRIES),
            cjk_glyph_cache_bytes: 0,
            cjk_missing_glyphs: HashSet::with_capacity(config::MAX_CJK_GLYPH_MISS_ENTRIES),
            cjk_missing_glyph_order: VecDeque::with_capacity(config::MAX_CJK_GLYPH_MISS_ENTRIES),
            swash_context: ScaleContext::new(),
            color_glyph_cache: HashMap::with_capacity(config::MAX_COLOR_GLYPH_CACHE_ENTRIES),
            color_glyph_cache_order: VecDeque::with_capacity(config::MAX_COLOR_GLYPH_CACHE_ENTRIES),
            color_glyph_cache_bytes: 0,
            color_shaped_cache: HashMap::with_capacity(MAX_COLOR_SHAPED_CACHE_ENTRIES),
            color_shaped_cache_order: VecDeque::with_capacity(MAX_COLOR_SHAPED_CACHE_ENTRIES),
            font_size: config::FONT_SIZE,
            scale: 1.0,
            raster_size,
            cell_width,
            cell_height,
            baseline_offset,
            glyph_cache: HashMap::with_capacity(MAX_GLYPH_CACHE_ENTRIES),
            glyph_cache_order: VecDeque::with_capacity(MAX_GLYPH_CACHE_ENTRIES),
            glyph_cache_referenced: std::collections::HashSet::new(),
            glyph_cache_bytes: 0,
            shaped_cache_order: VecDeque::with_capacity(MAX_SHAPED_CACHE_ENTRIES),
            shaped_cache: HashMap::with_capacity(MAX_SHAPED_CACHE_ENTRIES / 2),
            shaped_run_cache: HashMap::with_capacity(MAX_SHAPED_CACHE_ENTRIES / 2),
            screen_reverse: false,
            row_cache: Vec::new(),
            row_hashes: Vec::new(),
            row_cache_width: 0,
            prev_palette: [None; COLOR_SLOTS],
            prev_reverse: false,
            prev_frame_background: None,
            prev_cursor_row: None,
            prev_sixel_spans: Vec::new(),
            prev_surface_size: (0, 0),
            #[cfg(feature = "renderer-profile")]
            profile: RendererProfile::default(),
        })
    }

    /// Forgets the previous frame's damage baseline: the next
    /// `render()` reports full-height damage. Used when the window is
    /// re-exposed (uncovered/restacked by the WM/compositor): the X
    /// server has already discarded the exposed region's contents,
    /// and without a full re-upload a damage-tracking compositor
    /// (e.g. rwm's) keeps showing stale/black pixmap pixels there
    /// even though our own frame is unchanged.
    pub fn force_full_damage(&mut self) {
        self.prev_surface_size = (usize::MAX, usize::MAX);
        self.prev_frame_background = None;
        self.prev_cursor_row = None;
        self.prev_sixel_spans.clear();
        self.row_hashes.iter_mut().for_each(|h| *h = None);
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    pub fn cell_size(&self) -> (usize, usize) {
        (self.cell_width, self.cell_height)
    }
    pub fn font_size(&self) -> f32 {
        self.font_size
    }
    pub fn scale(&self) -> f64 {
        self.scale
    }
    /// Physical-pixel border around the grid, scaled with the display DPI.
    pub fn border_px(&self) -> usize {
        (config::BORDER_PX as f64 * self.scale)
            .round()
            .clamp(1.0, 1024.0) as usize
    }

    pub fn set_font_size(
        &mut self,
        requested: f32,
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let Some(size) = normalize_font_size(requested) else {
            return Ok(false);
        };
        if (size - self.font_size).abs() < f32::EPSILON {
            return Ok(false);
        }
        self.reload_fonts(size)?;
        self.font_size = size;
        Ok(true)
    }

    /// Updates the HiDPI/fractional scale factor, re-rasterizing the font
    /// set and border. The logical font size is preserved, so a scale change
    /// keeps the same grid and window layout while rendering sharper, larger
    /// physical cells.
    pub fn set_scale(
        &mut self,
        requested: f64,
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let Some(scale) = normalize_scale(requested) else {
            return Ok(false);
        };
        if (scale - self.scale).abs() < 1e-4 {
            return Ok(false);
        }
        let previous = self.scale;
        self.scale = scale;
        if let Err(error) = self.reload_fonts(self.font_size) {
            self.scale = previous;
            return Err(error);
        }
        Ok(true)
    }

    fn reload_fonts(
        &mut self,
        logical_size: f32,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let raster_request = logical_size * self.scale as f32;
        let paths: Vec<PathBuf> = self
            .fonts
            .iter()
            .take(self.fallback.base_faces)
            .map(|face| face.path.clone())
            .collect();
        let (fonts, cell_width, cell_height, baseline_offset) = load_fonts(&paths, raster_request)?;
        self.raster_size = fonts.first().map_or(raster_request, |primary| {
            snapped_raster_size(&primary.font, raster_request)
        });
        self.fallback.reset(fonts.len());
        self.fonts = fonts;
        self.cell_width = cell_width;
        self.cell_height = cell_height;
        self.baseline_offset = baseline_offset;
        self.force_full_damage();
        self.glyph_cache.clear();
        self.glyph_cache_order.clear();
        self.glyph_cache_referenced.clear();
        self.glyph_cache_bytes = 0;
        self.row_cache.clear();
        self.row_hashes.clear();
        self.row_cache_width = 0;
        self.cjk_glyph_cache.clear();
        self.cjk_glyph_cache_order.clear();
        self.cjk_glyph_cache_bytes = 0;
        self.cjk_missing_glyphs.clear();
        self.cjk_missing_glyph_order.clear();
        self.shaped_cache.clear();
        self.shaped_run_cache.clear();
        self.shaped_cache_order.clear();
        self.color_glyph_cache.clear();
        self.color_glyph_cache_order.clear();
        self.color_glyph_cache_bytes = 0;
        self.color_shaped_cache.clear();
        self.color_shaped_cache_order.clear();
        Ok(())
    }

    /// Replaces the bold companion face (config `font.bold`). Clears the
    /// glyph cache because bold glyphs are cached by glyph id.
    pub fn set_bold_font(&mut self, path: &std::path::Path) -> bool {
        match load_font_face(path.to_path_buf()) {
            Some(face) => {
                self.bold_font = Some(face);
                self.glyph_cache.clear();
                self.glyph_cache_order.clear();
                self.glyph_cache_referenced.clear();
                self.glyph_cache_bytes = 0;
                self.force_full_damage();
                true
            }
            None => false,
        }
    }

    #[cfg(feature = "renderer-profile")]
    fn report_renderer_profile(&self, reason: &str) {
        self.profile.report(reason);
        eprintln!(
            "vexterm profile cache occupancy: glyph={}/{} entries, {}/{} bytes; shaped={}/{} entries; CJK={}/{} entries, {}/{} bytes; color={}/{} entries, {}/{} bytes; color_shapes={}/{} entries",
            self.glyph_cache.len(), MAX_GLYPH_CACHE_ENTRIES,
            self.glyph_cache_bytes, MAX_GLYPH_CACHE_BYTES,
            self.shaped_cache.len().saturating_add(self.shaped_run_cache.len()), MAX_SHAPED_CACHE_ENTRIES,
            self.cjk_glyph_cache.len(), config::MAX_CJK_GLYPH_CACHE_ENTRIES,
            self.cjk_glyph_cache_bytes, config::MAX_CJK_GLYPH_CACHE_BYTES,
            self.color_glyph_cache.len(), config::MAX_COLOR_GLYPH_CACHE_ENTRIES,
            self.color_glyph_cache_bytes, config::MAX_COLOR_GLYPH_CACHE_BYTES,
            self.color_shaped_cache.len(), MAX_COLOR_SHAPED_CACHE_ENTRIES
        );
    }
}

#[cfg(feature = "renderer-profile")]
impl Drop for Renderer {
    fn drop(&mut self) {
        if self.profile.frames > 0
            && !self
                .profile
                .frames
                .is_multiple_of(PROFILE_REPORT_INTERVAL_FRAMES)
        {
            self.report_renderer_profile("shutdown");
        }
    }
}

#[cfg(test)]
mod tests;
