//! Font discovery and loading: candidate chains, face parsing, CJK/color-emoji
//! font selection, and the hinted scalar rasterizer used by shaping.

use super::*;

pub(super) struct FontFace {
    pub(super) path: PathBuf,
    pub(super) font: Font,
    pub(super) data: Arc<[u8]>,
}

pub(super) struct ColorEmojiFace {
    pub(super) data: Arc<[u8]>,
    pub(super) offset: u32,
    pub(super) key: SwashCacheKey,
    pub(super) units_per_em: u16,
}

impl ColorEmojiFace {
    pub(super) fn font_ref(&self) -> SwashFontRef<'_> {
        SwashFontRef {
            data: self.data.as_ref(),
            offset: self.offset,
            key: self.key,
        }
    }
}

pub(super) struct CjkFontFace {
    pub(super) path: PathBuf,
    pub(super) data: Arc<[u8]>,
    pub(super) offset: u32,
    pub(super) key: SwashCacheKey,
    pub(super) collection_index: u32,
    pub(super) units_per_em: u16,
}

impl CjkFontFace {
    pub(super) fn font_ref(&self) -> SwashFontRef<'_> {
        SwashFontRef {
            data: self.data.as_ref(),
            offset: self.offset,
            key: self.key,
        }
    }
}

/// Hinted rasterization by scalar. Missing scalars render glyph 0
/// (`.notdef`) rather than being delegated to another rasterizer.
/// Swash is the only rasterizer in vexterm; fontdue is retained solely for
/// font parsing/metrics (`has_glyph`, advances, line metrics). When swash
/// cannot produce a mask for a glyph the font actually has (color,
/// bitmap or oversized outlines), the result is a visible `.notdef`
/// substitute - glyph 0's outline when it has one, otherwise a
/// synthesized box - so missing symbols never silently vanish. Scalars
/// mapping to glyph 0 (absent from the font) take the same path.
/// Legitimately empty glyphs (space and other whitespace/control
/// scalars) stay blank.
pub(super) fn hinted_glyph(
    context: &mut ScaleContext,
    data: &[u8],
    ch: char,
    size: f32,
) -> GlyphBitmap {
    let Some(font_ref) = SwashFontRef::from_index(data, 0) else {
        return blank_glyph(0.0);
    };
    // Glyph 0 is `.notdef`: render it for scalars the font lacks.
    let glyph_id = font_ref.charmap().map(ch);
    if let Some(glyph) = hinted_glyph_bitmap(context, &font_ref, glyph_id, size) {
        return glyph;
    }
    if glyph_id != 0 && glyph_is_legitimately_empty(context, &font_ref, glyph_id, size) {
        return blank_glyph(advance_of(&font_ref, glyph_id, size));
    }
    visible_notdef(context, &font_ref, glyph_id, size)
}

/// Whether `glyph_id` has no outline at all, as opposed to an outline
/// swash could not rasterize as a mask. Whitespace glyphs are empty in
/// every well-formed font; control/format scalars have no glyphs.
fn glyph_is_legitimately_empty(
    context: &mut ScaleContext,
    font_ref: &SwashFontRef<'_>,
    glyph_id: u16,
    size: f32,
) -> bool {
    if !size.is_finite() || size <= 0.0 {
        return true; // nothing sensible to draw at this size
    }
    // No outline at all (space, format controls): scale_outline fails or
    // yields zero layers/points. An outline with points that swash could
    // not rasterize as a mask is NOT legitimately empty.
    let mut scaler = context.builder(*font_ref).size(size).hint(false).build();
    match scaler.scale_outline(glyph_id) {
        // Space and format controls carry a degenerate layer with zero
        // points; color/oversized glyphs have real point bounds.
        Some(outline) => {
            let b = outline.bounds();
            b.width() <= 0.0 || b.height() <= 0.0
        }
        None => true,
    }
}

/// Visible substitute for a glyph swash cannot rasterize: glyph 0's
/// `.notdef` outline when the font provides one, else a synthesized
/// hollow box sized to the glyph's advance. Keeps the requested glyph's
/// advance so cell layout is unchanged.
pub(super) fn visible_notdef(
    context: &mut ScaleContext,
    font_ref: &SwashFontRef<'_>,
    glyph_id: u16,
    size: f32,
) -> GlyphBitmap {
    let advance = advance_of(font_ref, glyph_id, size);
    if glyph_id != 0 {
        if let Some(mut notdef) = hinted_glyph_bitmap(context, font_ref, 0, size) {
            notdef.advance_width = advance;
            return notdef;
        }
    }
    synthesized_notdef(advance, size)
}

/// A hollow rectangle, 1px strokes (min 2px box), as a coverage mask.
/// Sits on the baseline like a `.notdef` box of cap height ~0.7em.
pub(super) fn synthesized_notdef(advance_width: f32, size: f32) -> GlyphBitmap {
    let advance = if advance_width.is_finite() && advance_width > 0.0 {
        advance_width
    } else if size.is_finite() && size > 0.0 {
        size * 0.6
    } else {
        0.0
    };
    let size = if size.is_finite() && size > 0.0 {
        size
    } else {
        0.0
    };
    let width = (advance.round() as usize).clamp(2, MAX_GLYPH_BITMAP_DIMENSION);
    let height = ((size * 0.7).round() as usize).clamp(2, MAX_GLYPH_BITMAP_DIMENSION);
    let mut bitmap = vec![0u8; width * height];
    for y in 0..height {
        for x in 0..width {
            if y == 0 || x == 0 || y == height - 1 || x == width - 1 {
                bitmap[y * width + x] = 255;
            }
        }
    }
    GlyphBitmap {
        xmin: 0,
        ymin: 0,
        advance_width: advance,
        width,
        height,
        bitmap,
    }
}

/// Hinted rasterization by glyph id, for shaped runs whose glyphs come from
/// rustybuzz rather than a scalar char. Sharing the scalar path's hinting
/// keeps shaped and unshaped text equally sharp. Glyphs whose outline
/// exists but cannot be rasterized as a mask get the visible `.notdef`
/// substitute (see [`hinted_glyph`]); outline-less glyphs (spaces,
/// ZWJ/ZWNJ, combining marks are handled by shaping clusters) stay blank.
pub(super) fn hinted_glyph_id(
    context: &mut ScaleContext,
    data: &[u8],
    glyph_id: u16,
    size: f32,
) -> GlyphBitmap {
    let Some(font_ref) = SwashFontRef::from_index(data, 0) else {
        return blank_glyph(0.0);
    };
    if let Some(glyph) = hinted_glyph_bitmap(context, &font_ref, glyph_id, size) {
        return glyph;
    }
    if glyph_is_legitimately_empty(context, &font_ref, glyph_id, size) {
        return blank_glyph(advance_of(&font_ref, glyph_id, size));
    }
    visible_notdef(context, &font_ref, glyph_id, size)
}

fn advance_of(font_ref: &SwashFontRef<'_>, glyph_id: u16, size: f32) -> f32 {
    let advance = font_ref
        .glyph_metrics(&[])
        .scale(size)
        .advance_width(glyph_id);
    if advance.is_finite() && advance > 0.0 {
        advance
    } else {
        0.0
    }
}

fn blank_glyph(advance_width: f32) -> GlyphBitmap {
    GlyphBitmap {
        xmin: 0,
        ymin: 0,
        advance_width,
        width: 0,
        height: 0,
        bitmap: Vec::new(),
    }
}

pub(super) fn hinted_glyph_bitmap(
    context: &mut ScaleContext,
    font_ref: &SwashFontRef<'_>,
    glyph_id: u16,
    size: f32,
) -> Option<GlyphBitmap> {
    if !size.is_finite() || size <= 0.0 {
        return None;
    }
    let advance_width = font_ref
        .glyph_metrics(&[])
        .scale(size)
        .advance_width(glyph_id);
    if !advance_width.is_finite() {
        return None;
    }
    let mut scaler = context.builder(*font_ref).size(size).hint(true).build();
    let image = SwashRender::new(&[SwashSource::Outline]).render(&mut scaler, glyph_id)?;
    if image.content != SwashContent::Mask {
        return None;
    }
    let width = usize::try_from(image.placement.width).ok()?;
    let height = usize::try_from(image.placement.height).ok()?;
    if width == 0
        || height == 0
        || width > MAX_GLYPH_BITMAP_DIMENSION
        || height > MAX_GLYPH_BITMAP_DIMENSION
        || image.data.len() != width.checked_mul(height)?
        || image.data.len() > MAX_GLYPH_CACHE_BYTES
    {
        return None;
    }
    let ymin = image
        .placement
        .top
        .checked_sub(i32::try_from(height).ok()?)?;
    Some(GlyphBitmap {
        xmin: image.placement.left,
        ymin,
        advance_width,
        width,
        height,
        bitmap: image.data,
    })
}

pub(super) fn cjk_collection_index_from_region(region: &str) -> Option<u32> {
    // Accept both POSIX (`zh_CN`) and BCP-47 (`zh-CN`) separators.
    match region
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-")
        .as_str()
    {
        "jp" | "ja" | "ja-jp" => Some(0),
        "kr" | "ko" | "ko-kr" => Some(1),
        "sc" | "cn" | "sg" | "zh-cn" | "zh-sg" | "hans" => Some(2),
        "tc" | "tw" | "zh-tw" | "hant" => Some(3),
        "hk" | "zh-hk" => Some(4),
        _ => None,
    }
}

pub(super) fn cjk_collection_index_for_locale(locale: &str) -> u32 {
    // POSIX uses `_` (ja_JP); BCP-47 uses `-` (ja-JP). Normalize BOTH.
    let normalized = locale
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .replace(['-', '_'], " ")
        .to_ascii_lowercase();
    let mut parts = normalized.split_whitespace();
    let language = parts.next().unwrap_or_default();
    let region = parts.next().unwrap_or_default();
    match language {
        "ja" => 0,
        "ko" => 1,
        "zh" if region == "hk" || region == "mo" => 4,
        "zh" if region == "tw" || region == "hant" => 3,
        "zh" => 2,
        _ => 2,
    }
}

pub(super) fn selected_cjk_collection_index() -> u32 {
    if let Some(region) = config::env_first_os(&["VEXTERM_CJK_REGION"]) {
        if let Some(index) = region.to_str().and_then(cjk_collection_index_from_region) {
            return index;
        }
    }
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|locale| !locale.trim().is_empty())
        .map(|locale| cjk_collection_index_for_locale(&locale))
        .unwrap_or(2)
}

pub(super) fn find_cjk_font_paths(region_index: u32) -> Vec<PathBuf> {
    let source_han_count = config::SOURCE_HAN_CJK_FONT_CANDIDATES
        .iter()
        .map(|paths| paths.len())
        .sum::<usize>();
    let mut candidates = Vec::with_capacity(
        config::CJK_FONT_CANDIDATES
            .len()
            .saturating_add(source_han_count)
            .saturating_add(1),
    );

    if let Some(path) = config::env_first_os(&["VEXTERM_CJK_FONT"]) {
        let path = PathBuf::from(path);
        if path.as_os_str().as_encoded_bytes().len() <= config::MAX_CJK_FONT_PATH_BYTES {
            candidates.push(path);
        }
    }

    candidates.extend(
        config::CJK_FONT_CANDIDATES
            .iter()
            .take(5)
            .map(PathBuf::from),
    );
    let selected = usize::try_from(region_index)
        .ok()
        .filter(|index| *index < config::SOURCE_HAN_CJK_FONT_CANDIDATES.len())
        .unwrap_or(2);
    candidates.extend(
        config::SOURCE_HAN_CJK_FONT_CANDIDATES[selected]
            .iter()
            .map(PathBuf::from),
    );
    candidates.extend(
        config::CJK_FONT_CANDIDATES
            .iter()
            .skip(5)
            .map(PathBuf::from),
    );
    for (index, paths) in config::SOURCE_HAN_CJK_FONT_CANDIDATES.iter().enumerate() {
        if index != selected {
            candidates.extend(paths.iter().map(PathBuf::from));
        }
    }

    let mut result = Vec::with_capacity(candidates.len());
    for path in candidates {
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if path.is_file() && !result.contains(&path) {
            result.push(path);
        }
    }
    result
}

pub(super) fn valid_cjk_units_per_em(units_per_em: u16) -> bool {
    (config::MIN_CJK_UNITS_PER_EM..=config::MAX_CJK_UNITS_PER_EM).contains(&units_per_em)
}

pub(super) fn is_font_collection(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension.to_ascii_lowercase().as_str(), "ttc" | "otc"))
}

// FIX: replaced `?` inside the for-loop body with `continue` so that a
// failed usize::try_from on one collection index does not abort the
// entire function; it now tries the remaining indices.
/// Opens a font file without ever blocking on a FIFO/device that replaced
/// a regular file after the caller's metadata check: the open uses
/// `O_NONBLOCK` (a no-op for regular files) and the opened handle's own
/// metadata must still be a regular file.
pub(super) fn open_font_file(path: &std::path::Path) -> Option<std::fs::File> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .ok()?
    };
    #[cfg(not(unix))]
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    Some(file)
}

pub(super) fn load_cjk_font(paths: &[PathBuf], preferred_index: u32) -> Option<CjkFontFace> {
    for path in paths {
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        let file_len = metadata.len();
        if !metadata.is_file() || file_len == 0 || file_len > config::MAX_CJK_FONT_BYTES {
            continue;
        }
        let Some(file) = open_font_file(path) else {
            continue;
        };
        let read_limit = config::MAX_CJK_FONT_BYTES.saturating_add(1);
        let capacity = file_len.min(config::MAX_CJK_FONT_BYTES) as usize;
        let mut bytes = Vec::with_capacity(capacity);
        if file.take(read_limit).read_to_end(&mut bytes).is_err()
            || bytes.is_empty()
            || bytes.len() as u64 > config::MAX_CJK_FONT_BYTES
        {
            continue;
        }
        let data: Arc<[u8]> = Arc::from(bytes.into_boxed_slice());
        let mut indices = Vec::with_capacity(5);
        indices.push(preferred_index);
        if is_font_collection(path) {
            for index in 0..5_u32 {
                if !indices.contains(&index) {
                    indices.push(index);
                }
            }
        } else if preferred_index != 0 {
            indices.push(0);
        }

        for collection_index in indices {
            let Ok(collection_index_usize) = usize::try_from(collection_index) else {
                continue; // FIX: was `?` which exited the entire function
            };
            let (offset, key, units_per_em, glyph_count) = {
                let Some(font) = SwashFontRef::from_index(data.as_ref(), collection_index_usize)
                else {
                    continue;
                };
                let metrics = font.metrics(&[]);
                (
                    font.offset,
                    font.key,
                    metrics.units_per_em,
                    metrics.glyph_count,
                )
            };
            if !valid_cjk_units_per_em(units_per_em) || glyph_count == 0 {
                continue;
            }
            let Some(face) = rustybuzz::Face::from_slice(data.as_ref(), collection_index) else {
                continue;
            };
            if face.glyph_index('漢').is_none() {
                continue;
            }
            return Some(CjkFontFace {
                path: path.clone(),
                data: Arc::clone(&data),
                offset,
                key,
                collection_index,
                units_per_em,
            });
        }
    }
    None
}

pub(super) fn is_cjk_scalar(ch: char) -> bool {
    matches!(ch as u32,
        0x2e80..=0x2eff |
        0x2f00..=0x2fdf |
        0x3000..=0x303f |
        0x3040..=0x30ff |
        0x3100..=0x312f |
        0x3130..=0x318f |
        0x31a0..=0x31bf |
        0x31c0..=0x31ef |
        0x31f0..=0x31ff |
        0x3200..=0x32ff |
        0x3300..=0x33ff |
        0x3400..=0x4dbf |
        0x4e00..=0x9fff |
        0xa960..=0xa97f |
        0xac00..=0xd7af |
        0xd7b0..=0xd7ff |
        0xf900..=0xfaff |
        0xfe30..=0xfe4f |
        0xff00..=0xffef |
        0x1aff0..=0x1afff |
        0x1b000..=0x1b16f |
        0x20000..=0x2a6df |
        0x2a700..=0x2b73f |
        0x2b740..=0x2b81f |
        0x2b820..=0x2ceaf |
        0x2ceb0..=0x2ebef |
        0x2ebf0..=0x2ee5d |
        0x2f800..=0x2fa1f |
        0x30000..=0x3134f |
        0x31350..=0x323af)
}

pub(super) fn find_color_emoji_fonts() -> Vec<PathBuf> {
    let mut candidates = Vec::with_capacity(config::MAX_COLOR_EMOJI_FONTS + 1);
    if let Some(path) = config::env_first_os(&["VEXTERM_COLOR_EMOJI_FONT"]) {
        let path = PathBuf::from(path);
        if path.as_os_str().as_encoded_bytes().len() <= config::MAX_COLOR_EMOJI_FONT_PATH_BYTES {
            candidates.push(path);
        }
    }
    candidates.extend(
        config::COLOR_EMOJI_FONT_CANDIDATES
            .iter()
            .map(PathBuf::from),
    );

    let mut result = Vec::new();
    for path in candidates {
        if result.len() >= config::MAX_COLOR_EMOJI_FONTS {
            break;
        }
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if path.is_file() && !result.contains(&path) {
            result.push(path);
        }
    }
    result
}

pub(super) fn valid_color_emoji_units_per_em(units_per_em: u16) -> bool {
    (config::MIN_COLOR_EMOJI_UNITS_PER_EM..=config::MAX_COLOR_EMOJI_UNITS_PER_EM)
        .contains(&units_per_em)
}

pub(super) fn load_color_emoji_fonts(paths: &[PathBuf]) -> Vec<ColorEmojiFace> {
    let mut fonts = Vec::with_capacity(paths.len().min(config::MAX_COLOR_EMOJI_FONTS));
    let mut total_bytes = 0_u64;

    for path in paths {
        if fonts.len() >= config::MAX_COLOR_EMOJI_FONTS {
            break;
        }
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        let file_len = metadata.len();
        if !metadata.is_file()
            || file_len == 0
            || file_len > config::MAX_COLOR_EMOJI_FONT_BYTES
            || file_len > config::MAX_TOTAL_COLOR_EMOJI_FONT_BYTES.saturating_sub(total_bytes)
        {
            continue;
        }
        let Some(file) = open_font_file(path) else {
            continue;
        };
        let limit = file_len.min(config::MAX_COLOR_EMOJI_FONT_BYTES);
        let mut bytes = Vec::with_capacity(limit as usize);
        if file.take(limit).read_to_end(&mut bytes).is_err() {
            continue;
        }
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if bytes.is_empty() {
            continue;
        }
        let data: Arc<[u8]> = Arc::from(bytes.into_boxed_slice());
        let (offset, key, units_per_em, glyph_count) = {
            let Some(font) = SwashFontRef::from_index(data.as_ref(), 0) else {
                continue;
            };
            let metrics = font.metrics(&[]);
            (
                font.offset,
                font.key,
                metrics.units_per_em,
                metrics.glyph_count,
            )
        };
        if !valid_color_emoji_units_per_em(units_per_em) || glyph_count == 0 {
            continue;
        }
        fonts.push(ColorEmojiFace {
            data,
            offset,
            key,
            units_per_em,
        });
    }
    fonts
}

pub(super) fn normalize_font_size(requested: f32) -> Option<f32> {
    if requested.is_finite() {
        Some(
            requested
                .round()
                .clamp(config::MIN_FONT_SIZE, config::MAX_FONT_SIZE),
        )
    } else {
        None
    }
}

/// Validates a window scale factor. Non-finite or absurd values fall back
/// to ignoring the update rather than producing unbounded glyph sizes.
pub(super) fn normalize_scale(requested: f64) -> Option<f64> {
    if requested.is_finite() && requested > 0.0 {
        Some(requested.clamp(0.25, 8.0))
    } else {
        None
    }
}

/// Nudges `size` so the primary font's advance width becomes a whole number
/// of pixels (e.g. JetBrains Mono at 14 px: 8.4 -> 8.0). Fractional advances
/// otherwise leave uneven gaps or clipped glyphs, so some sizes looked
/// sharper than others. The change is at most half a pixel of advance.
pub(super) fn snapped_raster_size(font: &Font, size: f32) -> f32 {
    if !size.is_finite() || size <= 0.0 {
        return size;
    }
    snapped_size_for_advance(size, font.metrics('M', size).advance_width)
}

pub(super) fn snapped_size_for_advance(size: f32, advance: f32) -> f32 {
    if !advance.is_finite() || advance <= 0.0 {
        return size;
    }
    let snapped = size * advance.round().max(1.0) / advance;
    if snapped.is_finite() && snapped > 0.0 {
        // Snapping only corrects the fractional advance; a malformed font
        // with a near-zero advance must not inflate raster_size and glyph
        // allocations (e.g. 15px -> 15,000,000px).
        snapped.clamp(size * 0.85, size * 1.15)
    } else {
        size
    }
}

pub(super) type LoadedFonts = (Vec<FontFace>, usize, usize, usize);

pub(super) fn load_fonts(
    paths: &[PathBuf],
    size: f32,
) -> Result<LoadedFonts, Box<dyn std::error::Error + Send + Sync>> {
    let mut fonts = Vec::with_capacity(paths.len().min(config::MAX_FONT_FACES));
    let mut total_bytes_read = 0_u64;

    for path in paths {
        if fonts.len() >= config::MAX_FONT_FACES {
            break;
        }
        let metadata = match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata,
            _ => continue,
        };
        let file_len = metadata.len();
        if file_len == 0 || file_len > config::MAX_FONT_BYTES {
            continue;
        }
        let remaining_budget = config::MAX_TOTAL_FONT_BYTES.saturating_sub(total_bytes_read);
        if remaining_budget == 0 {
            break;
        }
        if file_len > remaining_budget {
            continue;
        }
        let file = match open_font_file(path) {
            Some(file) => file,
            None if fonts.is_empty() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("font file could not be opened: {}", path.display()),
                )
                .into())
            }
            None => continue,
        };
        let read_limit = file_len.min(config::MAX_FONT_BYTES).min(remaining_budget);
        let mut bytes = Vec::with_capacity(read_limit as usize);
        let read_result = file.take(read_limit).read_to_end(&mut bytes);
        total_bytes_read = total_bytes_read.saturating_add(bytes.len() as u64);
        if let Err(error) = read_result {
            if fonts.is_empty() {
                return Err(error.into());
            }
            continue;
        }
        if bytes.is_empty() {
            continue;
        }
        let data: Arc<[u8]> = Arc::from(bytes.into_boxed_slice());
        let font = match Font::from_bytes(Arc::clone(&data), FontSettings::default()) {
            Ok(font) => font,
            Err(_) if fonts.is_empty() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("primary font could not be parsed: {}", path.display()),
                )
                .into());
            }
            Err(_) => continue,
        };
        fonts.push(FontFace {
            path: path.clone(),
            font,
            data,
        });
    }

    let Some(primary) = fonts.first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No usable TrueType font could be loaded",
        )
        .into());
    };

    let size = snapped_raster_size(&primary.font, size);
    let metrics = primary.font.metrics('M', size);
    let advance_width = if metrics.advance_width.is_finite() {
        metrics.advance_width
    } else {
        8.0
    };
    // Small fonts (8-10 px) used to be forced to an 8 px minimum cell, which
    // made them look loosely spaced; only guard against degenerate metrics.
    let cell_width = advance_width.round().clamp(3.0, 96.0) as usize;

    let (ascent, descent) = primary
        .font
        .horizontal_line_metrics(size)
        .filter(|line| {
            line.ascent.is_finite()
                && line.descent.is_finite()
                && line.ascent > 0.0
                && line.descent <= 0.0
        })
        .map(|line| (line.ascent, line.descent))
        .unwrap_or((size * 0.8, -(size * 0.2)));

    let natural_height = (ascent - descent).max(1.0);
    let cell_height = (size * 1.38)
        .ceil()
        .max(natural_height.ceil())
        .clamp(8.0, 128.0) as usize;
    let baseline_offset = calculate_baseline_offset(cell_height, ascent, descent);

    Ok((fonts, cell_width, cell_height, baseline_offset))
}

/// Weights tried for bold text: the family's Bold, as other terminals use,
/// then SemiBold.
pub(super) const BOLD_WEIGHT_NAMES: [&str; 2] = ["Bold", "SemiBold"];

/// Candidate file names for a styled sibling of a regular font file:
/// `X-Regular.ttf` -> `X-<style>.ttf`, and `X.ttf` -> `X-<style>.ttf`.
/// A name that already carries a style has no siblings.
fn style_names(regular_name: &str, styles: &[&str]) -> Vec<String> {
    if regular_name.contains("Regular") {
        return styles
            .iter()
            .map(|style| regular_name.replacen("Regular", style, 1))
            .collect();
    }
    let Some((stem, extension)) = regular_name.rsplit_once('.') else {
        return Vec::new();
    };
    if ["Bold", "Italic", "Oblique", "Light", "Medium", "Thin"]
        .iter()
        .any(|style| stem.contains(style))
    {
        return Vec::new();
    }
    styles
        .iter()
        .map(|style| format!("{stem}-{style}.{extension}"))
        .collect()
}

pub(super) fn bold_companion_names(regular_name: &str) -> Vec<String> {
    style_names(regular_name, &BOLD_WEIGHT_NAMES)
}

pub(super) fn italic_companion_names(regular_name: &str, bold: bool) -> Vec<String> {
    if bold {
        style_names(
            regular_name,
            &["BoldItalic", "BoldOblique", "SemiBoldItalic"],
        )
    } else {
        style_names(regular_name, &["Italic", "Oblique"])
    }
}

/// The italic (or bold italic) sibling of the primary font, if installed.
pub(super) fn load_italic_companion(regular: &std::path::Path, bold: bool) -> Option<FontFace> {
    let name = regular.file_name()?.to_str()?;
    italic_companion_names(name, bold)
        .into_iter()
        .find_map(|candidate| load_font_face(regular.with_file_name(candidate)))
}

/// Reads one font file with the same size limits as the regular faces.
/// The read itself is bounded with `take()` (like the other font loaders)
/// so a file that grows between the metadata check and the read cannot
/// be pulled in whole.
pub(super) fn load_font_face(path: PathBuf) -> Option<FontFace> {
    use std::io::Read;
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > config::MAX_FONT_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    open_font_file(&path)?
        .take(config::MAX_FONT_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > config::MAX_FONT_BYTES {
        return None;
    }
    let data: Arc<[u8]> = Arc::from(bytes.into_boxed_slice());
    let font = Font::from_bytes(Arc::clone(&data), FontSettings::default()).ok()?;
    Some(FontFace { path, font, data })
}

/// Finds the bold face for the primary font: `VEXTERM_BOLD_FONT` first, then
/// the SemiBold/Bold sibling of a `...Regular...` primary file.
pub(super) fn load_bold_companion(regular: &std::path::Path) -> Option<FontFace> {
    if let Some(explicit) = config::env_first_os(&["VEXTERM_BOLD_FONT"]).map(PathBuf::from) {
        if let Some(face) = load_font_face(explicit) {
            return Some(face);
        }
    }
    let name = regular.file_name()?.to_str()?;
    bold_companion_names(name)
        .into_iter()
        .find_map(|candidate| load_font_face(regular.with_file_name(candidate)))
}

pub(super) fn find_fonts(explicit_font: Option<&std::path::Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    let mut search_dirs: Vec<PathBuf> =
        config::FONT_SEARCH_DIRS.iter().map(PathBuf::from).collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        search_dirs.push(home.join(".local/share/fonts"));
        search_dirs.push(home.join(".fonts"));
    }
    let discovered = discover_nerd_fonts(&search_dirs);

    let explicit_primary = explicit_font
        .map(PathBuf::from)
        .or_else(|| config::env_first_os(&["VEXTERM_FONT"]).map(PathBuf::from));
    if let Some(path) = explicit_primary.filter(|path| path.is_file()) {
        candidates.push(path);
    } else if let Some(path) = config::PRIMARY_FONT_CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .or_else(|| {
            // JetBrainsMono Nerd Font installed in a non-standard location
            // (user fonts, /usr/share/fonts/nerd-fonts, ...); the Mono
            // variant is preferred so icon glyphs share the text advance.
            preferred_jetbrains_nerd(&discovered).cloned()
        })
    {
        candidates.push(path);
    }

    if let Some(paths) = config::env_first_os(&["VEXTERM_FALLBACK_FONTS"]) {
        candidates
            .extend(std::env::split_paths(&paths).take(config::MAX_DISCOVERED_FONT_CANDIDATES));
    }

    candidates.extend(
        discovered
            .into_iter()
            .take(config::MAX_AUTO_NERD_FONT_FACES),
    );
    candidates.extend(
        config::MONOSPACE_FALLBACK_CANDIDATES
            .iter()
            .map(PathBuf::from),
    );
    candidates.extend(config::SYMBOL_FONT_CANDIDATES.iter().map(PathBuf::from));

    let mut fonts = Vec::with_capacity(config::MAX_FONT_PATH_CANDIDATES);
    for path in candidates {
        if fonts.len() >= config::MAX_FONT_PATH_CANDIDATES {
            break;
        }
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if path.is_file() && !fonts.contains(&path) {
            fonts.push(path);
        }
    }
    fonts
}

pub(super) fn discover_nerd_fonts(directories: &[PathBuf]) -> Vec<PathBuf> {
    let mut pending = VecDeque::new();
    let mut visited = Vec::new();

    for directory in directories {
        let Ok(path) = directory.canonicalize() else {
            continue;
        };
        if path.is_dir() && !visited.contains(&path) {
            visited.push(path.clone());
            pending.push_back((path, 0_usize));
        }
    }

    let mut scanned_entries = 0_usize;
    let mut found = Vec::new();

    while let Some((directory, depth)) = pending.pop_front() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        let mut children = Vec::new();
        for entry in entries {
            if scanned_entries >= config::MAX_FONT_DISCOVERY_ENTRIES {
                break;
            }
            scanned_entries = scanned_entries.saturating_add(1);
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            children.push((path, file_type));
        }
        children.sort_by_cached_key(|entry| entry.0.file_name().map(|name| name.to_os_string()));

        for (path, file_type) in children {
            if file_type.is_dir() {
                if depth < config::MAX_FONT_SEARCH_DEPTH {
                    if let Ok(canonical) = path.canonicalize() {
                        if canonical.is_dir() && !visited.contains(&canonical) {
                            visited.push(canonical.clone());
                            pending.push_back((canonical, depth.saturating_add(1)));
                        }
                    }
                }
            } else if (file_type.is_file() || (file_type.is_symlink() && path.is_file()))
                && is_nerd_or_powerline_font_path(&path)
            {
                found.push(path);
            }
        }
        if scanned_entries >= config::MAX_FONT_DISCOVERY_ENTRIES {
            break;
        }
    }
    found.sort_by_key(|path| font_path_preference(path));
    found.truncate(config::MAX_DISCOVERED_FONT_CANDIDATES);
    found
}

/// True for the regular-weight JetBrainsMono Nerd Font files (any width
/// variant), which are the preferred primary face.
pub(super) fn is_jetbrains_nerd_regular(path: &std::path::Path) -> bool {
    let filename = path
        .file_name()
        .and_then(|filename| filename.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    filename.contains("jetbrainsmono")
        && filename.contains("nerd")
        && !filename.contains("propo")
        && filename.contains("regular")
}

/// True for the monospace variant (`...NerdFontMono-Regular`), whose icon
/// glyphs occupy a single text cell instead of two.
pub(super) fn is_jetbrains_nerd_mono_regular(path: &std::path::Path) -> bool {
    let filename = path
        .file_name()
        .and_then(|filename| filename.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    filename.contains("jetbrainsmono")
        && filename.contains("nerdfontmono")
        && filename.contains("regular")
}

/// Picks the default JetBrainsMono Nerd Font from discovered paths: the
/// Mono regular face first, then any JetBrainsMono Nerd regular face.
pub(super) fn preferred_jetbrains_nerd(paths: &[PathBuf]) -> Option<&PathBuf> {
    paths
        .iter()
        .find(|path| is_jetbrains_nerd_mono_regular(path))
        .or_else(|| paths.iter().find(|path| is_jetbrains_nerd_regular(path)))
}

pub(super) fn is_nerd_or_powerline_font_path(path: &std::path::Path) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if !extension.eq_ignore_ascii_case("ttf") && !extension.eq_ignore_ascii_case("otf") {
        return false;
    }
    let filename = path
        .file_name()
        .and_then(|filename| filename.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    filename.contains("nerd")
        || filename.contains("powerline")
        || (filename.contains("meslo") && filename.contains("nf"))
}

pub(super) fn font_path_preference(path: &std::path::Path) -> (u8, u8, u8, String) {
    let filename = path
        .file_name()
        .and_then(|filename| filename.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let is_nerd_font =
        filename.contains("nerd") || (filename.contains("meslo") && filename.contains("nf"));
    let family_rank = if is_nerd_font { 0 } else { 1 };
    let mono_variant = filename.contains("nerdfontmono")
        || filename.contains("nerd-font-mono")
        || (filename.contains("meslo") && filename.contains("nf"));
    let width_rank = if mono_variant { 0 } else { 1 };
    let style_rank = if filename.contains("regular") || filename.contains("medium") {
        0
    } else if filename.contains("bold") || filename.contains("italic") {
        2
    } else {
        1
    };
    (family_rank, width_rank, style_rank, filename)
}
