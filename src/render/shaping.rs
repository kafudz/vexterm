//! Text shaping (rustybuzz) and glyph cache lookups shared by the cell
//! renderer: scalar/bold/indexed glyphs and shaped clusters/runs.

use super::*;

/// Defensive fallback for cache lookup; the entry is always populated above
/// before this can be used, so it only avoids a panic path in release builds.
fn empty_glyph_bitmap() -> GlyphBitmap {
    GlyphBitmap {
        xmin: 0,
        ymin: 0,
        advance_width: 0.0,
        width: 0,
        height: 0,
        bitmap: Vec::new(),
    }
}
impl Renderer {
    pub(super) fn shape_cluster(&mut self, text: &str) -> Option<(usize, Arc<[ShapedGlyph]>)> {
        self.shape_text(
            text,
            MAX_SHAPED_CLUSTER_BYTES,
            MAX_SHAPED_GLYPHS_PER_CLUSTER,
            false,
        )
    }

    pub(super) fn shape_run(&mut self, text: &str) -> Option<(usize, Arc<[ShapedGlyph]>)> {
        self.shape_text(text, MAX_SHAPED_RUN_BYTES, MAX_SHAPED_GLYPHS_PER_RUN, true)
    }

    pub(super) fn shape_text(
        &mut self,
        text: &str,
        max_bytes: usize,
        max_glyphs: usize,
        run_cache: bool,
    ) -> Option<(usize, Arc<[ShapedGlyph]>)> {
        if text.is_empty() || text.len() > max_bytes || text.chars().count() < 2 {
            return None;
        }

        let cached = if run_cache {
            self.shaped_run_cache.get(text)
        } else {
            self.shaped_cache.get(text)
        };
        if let Some(cached) = cached {
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.shaped_hits = self.profile.shaped_hits.saturating_add(1);
            }
            return cached
                .as_ref()
                .map(|(face_index, glyphs)| (*face_index, Arc::clone(glyphs)));
        }

        #[cfg(feature = "renderer-profile")]
        {
            self.profile.shaped_misses = self.profile.shaped_misses.saturating_add(1);
        }

        // Runs are stretched over the cell grid, which only suits the fixed
        // candidate faces; on-demand faces are drawn cell by cell.
        for face_index in 0..self.fallback.base_faces.min(self.fonts.len()) {
            let data = Arc::clone(&self.fonts[face_index].data);
            let Some(face) = rustybuzz::Face::from_slice(&data, 0) else {
                continue;
            };
            let units_per_em = face.units_per_em();
            if units_per_em <= 0 {
                continue;
            }
            let mut buffer = rustybuzz::UnicodeBuffer::new();
            buffer.push_str(text);
            buffer.guess_segment_properties();
            #[cfg(feature = "renderer-profile")]
            let shape_started = std::time::Instant::now();
            let shaped = rustybuzz::shape(&face, &[], buffer);
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.shaping_ns_total = self.profile.shaping_ns_total.saturating_add(
                    shape_started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
                );
            }
            let infos = shaped.glyph_infos();
            let positions = shaped.glyph_positions();
            if infos.is_empty()
                || infos.len() != positions.len()
                || infos.len() > max_glyphs
                || infos.iter().any(|info| info.glyph_id == 0)
            {
                continue;
            }
            let mut glyphs = Vec::with_capacity(infos.len());
            for (info, position) in infos.iter().zip(positions.iter()) {
                let Ok(glyph_id) = u16::try_from(info.glyph_id) else {
                    glyphs.clear();
                    break;
                };
                glyphs.push(ShapedGlyph {
                    glyph_id,
                    x_advance: position.x_advance,
                    x_offset: position.x_offset,
                    y_offset: position.y_offset,
                });
            }
            if glyphs.is_empty() || glyphs.len() != infos.len() {
                continue;
            }
            let glyphs: Arc<[ShapedGlyph]> = Arc::from(glyphs.into_boxed_slice());
            self.insert_shaped_cache(text, Some((face_index, Arc::clone(&glyphs))), run_cache);
            return Some((face_index, glyphs));
        }
        self.insert_shaped_cache(text, None, run_cache);
        None
    }

    pub(super) fn insert_shaped_cache(
        &mut self,
        text: &str,
        value: Option<(usize, Arc<[ShapedGlyph]>)>,
        run_cache: bool,
    ) {
        self.make_shaped_cache_room();
        let key = text.to_owned();
        let queue_key = key.clone();
        let cache = if run_cache {
            &mut self.shaped_run_cache
        } else {
            &mut self.shaped_cache
        };
        cache.insert(key, value);
        self.shaped_cache_order.push_back((run_cache, queue_key));
    }

    pub(super) fn make_shaped_cache_room(&mut self) {
        while self
            .shaped_cache
            .len()
            .saturating_add(self.shaped_run_cache.len())
            >= MAX_SHAPED_CACHE_ENTRIES
        {
            let Some((run_cache, key)) = self.shaped_cache_order.pop_front() else {
                self.shaped_cache.clear();
                self.shaped_run_cache.clear();
                break;
            };
            let removed = if run_cache {
                self.shaped_run_cache.remove(&key).is_some()
            } else {
                self.shaped_cache.remove(&key).is_some()
            };
            #[cfg(feature = "renderer-profile")]
            if removed {
                self.profile.shaped_evictions = self.profile.shaped_evictions.saturating_add(1);
            }
            #[cfg(not(feature = "renderer-profile"))]
            let _ = removed;
        }
    }

    pub(super) fn draw_shaped_cluster(
        &mut self,
        text: &str,
        target: ShapedRenderTarget<'_>,
    ) -> bool {
        self.draw_shaped_text(text, target, false)
    }

    pub(super) fn draw_shaped_run(&mut self, text: &str, target: ShapedRenderTarget<'_>) -> bool {
        self.draw_shaped_text(text, target, true)
    }

    pub(super) fn draw_shaped_text(
        &mut self,
        text: &str,
        target: ShapedRenderTarget<'_>,
        run_cache: bool,
    ) -> bool {
        let ShapedRenderTarget {
            bounds,
            pixels,
            width,
            height,
            color,
            italic,
            bold,
            baseline_offset,
        } = target;

        // Italic text comes from the real italic face when there is one. Its
        // glyph ids differ from the regular face's, so ASCII skips shaping
        // and is drawn per cell; other scripts keep shaping and are slanted.
        if italic && text.is_ascii() && self.italic_face(bold).is_some() {
            return false;
        }

        let shaped = if run_cache {
            self.shape_run(text)
        } else {
            self.shape_cluster(text)
        };
        let Some((face_index, glyphs)) = shaped else {
            return false;
        };
        let Some(face) = self.fonts.get(face_index) else {
            return false;
        };
        // Bold shaped text draws from the real SemiBold/Bold companion when
        // one is loaded (same-family glyph ids carry over); the faux-bold
        // double strike below is only for when there is none.
        let use_bold_face = bold && self.bold_font.is_some();
        // Shaping ran on the regular face. Where the bold face numbers a
        // character's glyph differently (DejaVu does for some symbols), its
        // ids cannot be reused: draw those cells by character instead.
        if use_bold_face
            && self.bold_font.as_ref().is_some_and(|bold| {
                text.chars()
                    .any(|ch| bold.font.lookup_glyph_index(ch) != face.font.lookup_glyph_index(ch))
            })
        {
            return false;
        }
        let units_per_em = if use_bold_face {
            self.bold_font
                .as_ref()
                .map(|bold| bold.font.units_per_em())
                .unwrap_or_else(|| face.font.units_per_em())
        } else {
            face.font.units_per_em()
        };
        if !units_per_em.is_finite() || units_per_em <= 0.0 {
            return false;
        }
        let scale = self.raster_size / units_per_em;
        if !scale.is_finite() || scale <= 0.0 {
            return false;
        }

        let total_advance = glyphs.iter().fold(0_i64, |sum, glyph| {
            sum.saturating_add(i64::from(glyph.x_advance))
        });
        let total_advance_px = total_advance as f32 * scale;
        let natural_width = total_advance_px.abs();
        if !total_advance_px.is_finite()
            || !natural_width.is_finite()
            || natural_width <= f32::EPSILON
        {
            return false;
        }

        // Spread glyph *positions* over the cell grid, but never stretch the
        // rasterized bitmaps: cell_width is ceil(advance), so for most font
        // sizes the run is a few percent wider than the font's natural
        // advance and resampling every glyph made shaped text blurry and
        // visibly different from single-cell text.
        let x_scale = (bounds.width as f32 / natural_width).clamp(0.5, 2.0);
        if !x_scale.is_finite() || x_scale <= 0.0 {
            return false;
        }
        let bold_dx = bold_offset(self.cell_width);

        let scaled_advance = natural_width * x_scale;
        let mut pen_x = if total_advance_px < 0.0 {
            scaled_advance
        } else {
            0.0
        };
        let baseline = bounds.y as f32 + baseline_offset as f32;
        let clip_right = bounds.x.saturating_add(bounds.width);
        let clip_bottom = bounds.y.saturating_add(bounds.height);

        for shaped_glyph in glyphs.iter() {
            let glyph = if use_bold_face {
                self.glyph_index_bold(shaped_glyph.glyph_id)
            } else {
                self.glyph_index(face_index, shaped_glyph.glyph_id)
            };
            let Some((gx, gy)) = tracked_glyph_origin(
                bounds,
                baseline,
                scale,
                x_scale,
                pen_x,
                *shaped_glyph,
                glyph,
            ) else {
                return false;
            };
            let draw_style = GlyphDrawStyle {
                color,
                italic,
                clip_left: bounds.x,
                clip_right,
                clip_top: bounds.y,
                clip_bottom,
            };
            draw_bitmap(pixels, width, height, gx, gy, glyph, draw_style);
            if bold && !use_bold_face {
                draw_bitmap(
                    pixels,
                    width,
                    height,
                    gx.saturating_add(bold_dx),
                    gy,
                    glyph,
                    draw_style,
                );
            }
            pen_x += shaped_glyph.x_advance as f32 * scale * x_scale;
        }
        true
    }

    pub(super) fn shape_color_emoji(&mut self, text: &str) -> Option<(usize, Arc<[ShapedGlyph]>)> {
        if text.is_empty()
            || text.len() > MAX_COLOR_EMOJI_CLUSTER_BYTES
            || !is_color_emoji_candidate_text(text)
        {
            return None;
        }
        if let Some(cached) = self.color_shaped_cache.get(text) {
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.color_shape_hits = self.profile.color_shape_hits.saturating_add(1);
            }
            return cached
                .as_ref()
                .map(|(face_index, glyphs)| (*face_index, Arc::clone(glyphs)));
        }

        #[cfg(feature = "renderer-profile")]
        {
            self.profile.color_shape_misses = self.profile.color_shape_misses.saturating_add(1);
        }

        let mut result = None;
        for (face_index, face_slot) in self.color_emoji_fonts.iter().enumerate() {
            let data = Arc::clone(&face_slot.data);
            let Some(face) = rustybuzz::Face::from_slice(&data, 0) else {
                continue;
            };
            let units_per_em = face.units_per_em();
            if units_per_em == 0 {
                continue;
            }
            let mut buffer = rustybuzz::UnicodeBuffer::new();
            buffer.push_str(text);
            buffer.guess_segment_properties();
            #[cfg(feature = "renderer-profile")]
            let shape_started = std::time::Instant::now();
            let shaped = rustybuzz::shape(&face, &[], buffer);
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.shaping_ns_total = self.profile.shaping_ns_total.saturating_add(
                    shape_started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
                );
            }
            let infos = shaped.glyph_infos();
            let positions = shaped.glyph_positions();
            if infos.is_empty()
                || infos.len() != positions.len()
                || infos.len() > MAX_COLOR_EMOJI_GLYPHS
                || infos.iter().any(|info| info.glyph_id == 0)
            {
                continue;
            }
            let mut glyphs = Vec::with_capacity(infos.len());
            for (info, position) in infos.iter().zip(positions.iter()) {
                let Ok(glyph_id) = u16::try_from(info.glyph_id) else {
                    glyphs.clear();
                    break;
                };
                glyphs.push(ShapedGlyph {
                    glyph_id,
                    x_advance: position.x_advance,
                    x_offset: position.x_offset,
                    y_offset: position.y_offset,
                });
            }
            if glyphs.len() == infos.len() && !glyphs.is_empty() {
                result = Some((face_index, Arc::from(glyphs.into_boxed_slice())));
                break;
            }
        }

        self.make_color_shaped_cache_room();
        let key = text.to_owned();
        self.color_shaped_cache.insert(key.clone(), result.clone());
        self.color_shaped_cache_order.push_back(key);
        result
    }

    pub(super) fn make_color_shaped_cache_room(&mut self) {
        while self.color_shaped_cache.len() >= MAX_COLOR_SHAPED_CACHE_ENTRIES {
            let Some(key) = self.color_shaped_cache_order.pop_front() else {
                self.color_shaped_cache.clear();
                break;
            };
            let removed = self.color_shaped_cache.remove(&key).is_some();
            #[cfg(feature = "renderer-profile")]
            if removed {
                self.profile.color_shape_evictions =
                    self.profile.color_shape_evictions.saturating_add(1);
            }
            #[cfg(not(feature = "renderer-profile"))]
            let _ = removed;
        }
    }

    pub(super) fn has_bold_glyph(&self, ch: char) -> bool {
        self.bold_font
            .as_ref()
            .is_some_and(|face| face.font.has_glyph(ch))
    }

    /// Rasterizes `ch` from the real Bold face. Callers must check
    /// `has_bold_glyph` first; otherwise this falls back to the primary face.
    pub(super) fn glyph_bold(&mut self, ch: char) -> &GlyphBitmap {
        let key = GlyphCacheKey::BoldScalar(ch);
        if self.glyph_cache.contains_key(&key) {
            self.glyph_cache_referenced.insert(key);
        }
        if !self.glyph_cache.contains_key(&key) {
            let font_size = self.raster_size;
            #[cfg(feature = "renderer-profile")]
            let raster_started = std::time::Instant::now();
            let glyph = match self
                .bold_font
                .as_ref()
                .or_else(|| self.fonts.first())
                .map(|face| Arc::clone(&face.data))
            {
                Some(face_data) => hinted_glyph(&mut self.swash_context, &face_data, ch, font_size),
                None => empty_glyph_bitmap(),
            };
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.raster_ns_total = self.profile.raster_ns_total.saturating_add(
                    raster_started
                        .elapsed()
                        .as_nanos()
                        .min(u128::from(u64::MAX)) as u64,
                );
            }
            self.make_glyph_cache_room(glyph.bitmap.len());
            self.glyph_cache_bytes = self.glyph_cache_bytes.saturating_add(glyph.bitmap.len());
            self.glyph_cache.insert(key, glyph);
            self.glyph_cache_order.push_back(key);
            self.glyph_cache_referenced.insert(key);
        }
        self.glyph_cache
            .entry(key)
            .or_insert_with(empty_glyph_bitmap)
    }

    fn italic_face(&self, bold: bool) -> Option<&FontFace> {
        if bold {
            self.bold_italic_font.as_ref()
        } else {
            self.italic_font.as_ref()
        }
    }

    pub(super) fn has_italic_glyph(&self, ch: char, bold: bool) -> bool {
        self.italic_face(bold)
            .is_some_and(|face| face.font.has_glyph(ch))
    }

    /// Rasterizes `ch` from the real italic face. Callers must check
    /// `has_italic_glyph` first.
    pub(super) fn glyph_italic(&mut self, ch: char, bold: bool) -> &GlyphBitmap {
        let key = GlyphCacheKey::ItalicScalar { ch, bold };
        if !self.glyph_cache.contains_key(&key) {
            let font_size = self.raster_size;
            let glyph = match self.italic_face(bold).map(|face| Arc::clone(&face.data)) {
                Some(data) => hinted_glyph(&mut self.swash_context, &data, ch, font_size),
                None => empty_glyph_bitmap(),
            };
            self.make_glyph_cache_room(glyph.bitmap.len());
            self.glyph_cache_bytes = self.glyph_cache_bytes.saturating_add(glyph.bitmap.len());
            self.glyph_cache.insert(key, glyph);
            self.glyph_cache_order.push_back(key);
        }
        self.glyph_cache_referenced.insert(key);
        self.glyph_cache
            .entry(key)
            .or_insert_with(empty_glyph_bitmap)
    }

    pub(super) fn glyph(&mut self, ch: char) -> &GlyphBitmap {
        let key = GlyphCacheKey::Scalar(ch);
        if self.glyph_cache.contains_key(&key) {
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.glyph_hits = self.profile.glyph_hits.saturating_add(1);
            }
            self.glyph_cache_referenced.insert(key);
        } else {
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.glyph_misses = self.profile.glyph_misses.saturating_add(1);
            }
            self.ensure_glyph_coverage(ch);
            let face_index = self
                .fonts
                .iter()
                .position(|face| face.font.has_glyph(ch))
                .unwrap_or(0);
            let font_size = self.raster_size;
            #[cfg(feature = "renderer-profile")]
            let raster_started = std::time::Instant::now();
            let glyph = match self.fonts.get(face_index) {
                Some(face) => {
                    let face_data = Arc::clone(&face.data);
                    hinted_glyph(&mut self.swash_context, &face_data, ch, font_size)
                }
                None => empty_glyph_bitmap(),
            };
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.raster_ns_total = self.profile.raster_ns_total.saturating_add(
                    raster_started
                        .elapsed()
                        .as_nanos()
                        .min(u128::from(u64::MAX)) as u64,
                );
            }
            self.make_glyph_cache_room(glyph.bitmap.len());
            self.glyph_cache_bytes = self.glyph_cache_bytes.saturating_add(glyph.bitmap.len());
            self.glyph_cache.insert(key, glyph);
            self.glyph_cache_order.push_back(key);
            self.glyph_cache_referenced.insert(key);
        }
        self.glyph_cache
            .entry(key)
            .or_insert_with(empty_glyph_bitmap)
    }

    pub(super) fn glyph_index(&mut self, face_index: usize, glyph_id: u16) -> &GlyphBitmap {
        // Key by the face actually rasterized so out-of-range indices cannot
        // create duplicate cache entries that disagree with the clamped lookup.
        let face_index = face_index.min(self.fonts.len().saturating_sub(1));
        let key = GlyphCacheKey::Indexed {
            face_index,
            glyph_id,
        };
        if self.glyph_cache.contains_key(&key) {
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.glyph_hits = self.profile.glyph_hits.saturating_add(1);
            }
            self.glyph_cache_referenced.insert(key);
        } else {
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.glyph_misses = self.profile.glyph_misses.saturating_add(1);
            }
            let font_size = self.raster_size;
            #[cfg(feature = "renderer-profile")]
            let raster_started = std::time::Instant::now();
            let glyph = match self.fonts.get(face_index) {
                Some(face) => {
                    let face_data = Arc::clone(&face.data);
                    hinted_glyph_id(&mut self.swash_context, &face_data, glyph_id, font_size)
                }
                None => empty_glyph_bitmap(),
            };
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.raster_ns_total = self.profile.raster_ns_total.saturating_add(
                    raster_started
                        .elapsed()
                        .as_nanos()
                        .min(u128::from(u64::MAX)) as u64,
                );
            }
            self.make_glyph_cache_room(glyph.bitmap.len());
            self.glyph_cache_bytes = self.glyph_cache_bytes.saturating_add(glyph.bitmap.len());
            self.glyph_cache.insert(key, glyph);
            self.glyph_cache_order.push_back(key);
            self.glyph_cache_referenced.insert(key);
        }
        self.glyph_cache
            .entry(key)
            .or_insert_with(empty_glyph_bitmap)
    }

    /// Glyph from the real SemiBold/Bold companion face by glyph id.
    /// Shaping produces ids from the regular face; companions of the same
    /// family share glyph-id mapping, so ids carry over. Callers must check
    /// `bold_font.is_some()` first (falls back to the primary face).
    pub(super) fn glyph_index_bold(&mut self, glyph_id: u16) -> &GlyphBitmap {
        let key = GlyphCacheKey::IndexedBold { glyph_id };
        if self.glyph_cache.contains_key(&key) {
            self.glyph_cache_referenced.insert(key);
        }
        if !self.glyph_cache.contains_key(&key) {
            let font_size = self.raster_size;
            #[cfg(feature = "renderer-profile")]
            let raster_started = std::time::Instant::now();
            let glyph = match self
                .bold_font
                .as_ref()
                .or_else(|| self.fonts.first())
                .map(|face| Arc::clone(&face.data))
            {
                Some(face_data) => {
                    hinted_glyph_id(&mut self.swash_context, &face_data, glyph_id, font_size)
                }
                None => empty_glyph_bitmap(),
            };
            #[cfg(feature = "renderer-profile")]
            {
                self.profile.raster_ns_total = self.profile.raster_ns_total.saturating_add(
                    raster_started
                        .elapsed()
                        .as_nanos()
                        .min(u128::from(u64::MAX)) as u64,
                );
            }
            self.make_glyph_cache_room(glyph.bitmap.len());
            self.glyph_cache_bytes = self.glyph_cache_bytes.saturating_add(glyph.bitmap.len());
            self.glyph_cache.insert(key, glyph);
            self.glyph_cache_order.push_back(key);
            self.glyph_cache_referenced.insert(key);
        }
        self.glyph_cache
            .entry(key)
            .or_insert_with(empty_glyph_bitmap)
    }

    pub(super) fn make_glyph_cache_room(&mut self, additional_bytes: usize) {
        while self.glyph_cache.len() >= MAX_GLYPH_CACHE_ENTRIES
            || self.glyph_cache_bytes.saturating_add(additional_bytes) > MAX_GLYPH_CACHE_BYTES
        {
            let Some(oldest) = self.glyph_cache_order.pop_front() else {
                self.glyph_cache.clear();
                self.glyph_cache_referenced.clear();
                self.glyph_cache_bytes = 0;
                break;
            };
            // CLOCK second chance: a glyph touched since the last sweep
            // survives this one (flag cleared, moved to the back).
            if self.glyph_cache_referenced.remove(&oldest) {
                self.glyph_cache_order.push_back(oldest);
                continue;
            }
            if let Some(glyph) = self.glyph_cache.remove(&oldest) {
                self.glyph_cache_bytes = self.glyph_cache_bytes.saturating_sub(glyph.bitmap.len());
                #[cfg(feature = "renderer-profile")]
                {
                    self.profile.glyph_evictions = self.profile.glyph_evictions.saturating_add(1);
                }
            }
        }
    }
}
