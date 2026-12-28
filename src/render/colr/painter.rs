//! `ttf_parser` painter that rasterizes a COLRv1 glyph.

use super::*;

/// Bounded COLRv1 painter over a fixed canvas: the glyph origin sits at
/// `(origin_x, origin_y)`, font units scale by `raster_size / units_per_em`
/// with the y axis flipped. Supports solid/linear/radial/sweep fills with
/// the COLRv1 color-line extend modes, the three-point linear rotation
/// point, the WHATWG two-circle radial gradient with focal points, transform
/// and clip stacks, and all PaintComposite Porter-Duff and blend modes.
const MAX_PAINTER_CLIP_DEPTH: usize = 16;
const MAX_PAINTER_LAYER_DEPTH: usize = 16;
const MAX_PAINTER_TRANSFORM_DEPTH: usize = 64;
/// Total bytes of live layer buffers. At a 512px canvas one layer is
/// 512*512*16 = 4 MiB of f32 pixels, so the depth cap alone would allow
/// ~64 MiB transiently for one glyph; the byte budget bounds it instead.
const MAX_PAINTER_LAYER_BYTES: usize = 4 * 1024 * 1024;

pub(in crate::render) struct ColrPainter<'a> {
    context: &'a mut ScaleContext,
    font_ref: SwashFontRef<'a>,
    units_per_em: f32,
    raster_size: f32,
    width: usize,
    height: usize,
    origin_x: usize,
    origin_y: usize,
    current: ColrAffine,
    transform_stack: Vec<ColrAffine>,
    skipped_transforms: usize,
    layer_bytes: usize,
    clips: Vec<Vec<u8>>,
    skipped_clips: usize,
    layers: Vec<(Vec<[f32; 4]>, ttf_parser::colr::CompositeMode)>,
    skipped_layers: usize,
    outline: Option<ColrOutline>,
}

impl<'a> ColrPainter<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::render) fn new(
        context: &'a mut ScaleContext,
        font_ref: SwashFontRef<'a>,
        units_per_em: f32,
        raster_size: f32,
        width: usize,
        height: usize,
        origin_x: usize,
        origin_y: usize,
    ) -> Self {
        Self {
            context,
            font_ref,
            units_per_em,
            raster_size,
            width,
            height,
            origin_x,
            origin_y,
            current: ColrAffine::IDENTITY,
            transform_stack: Vec::new(),
            skipped_transforms: 0,
            layer_bytes: width.saturating_mul(height).saturating_mul(16),
            clips: Vec::new(),
            skipped_clips: 0,
            layers: vec![(
                vec![[0.0; 4]; width * height],
                ttf_parser::colr::CompositeMode::SourceOver,
            )],
            skipped_layers: 0,
            outline: None,
        }
    }

    pub(in crate::render) fn canvas_transform(&self, user: ColrAffine) -> ColrAffine {
        let scale = self.raster_size / self.units_per_em;
        let flip = ColrAffine {
            a: scale,
            b: 0.0,
            c: 0.0,
            d: -scale,
            e: self.origin_x as f32,
            f: self.origin_y as f32,
        };
        flip.mul(user)
    }

    pub(in crate::render) fn outline_alpha(
        &self,
        outline: &ColrOutline,
        cx: usize,
        cy: usize,
    ) -> f32 {
        let Some(inverse) = outline.inverse else {
            return 0.0;
        };
        let (fx, fy) = inverse.apply(cx as f32 + 0.5, cy as f32 + 0.5);
        sample_mask_bilinear(
            &outline.mask,
            outline.width,
            outline.height,
            fx * outline.mask_scale - outline.left as f32,
            outline.top as f32 - fy * outline.mask_scale,
        )
    }

    pub(in crate::render) fn fill(&mut self, fill: ColrFill) {
        if self.skipped_layers > 0 {
            // Drop any outline from this skipped subtree so it cannot be
            // reused by a later sibling paint.
            self.outline = None;
            return;
        }
        let Some(outline) = self.outline.take() else {
            return;
        };
        let current_inverse = self.canvas_transform(self.current).invert();
        let mut coverage = vec![0.0f32; self.width * self.height];
        for cy in 0..self.height {
            for cx in 0..self.width {
                let idx = cy * self.width + cx;
                let mut alpha = self.outline_alpha(&outline, cx, cy);
                if alpha <= 0.0 {
                    continue;
                }
                for clip in &self.clips {
                    alpha *= f32::from(clip[idx]) / 255.0;
                    if alpha <= 0.0 {
                        break;
                    }
                }
                coverage[idx] = alpha;
            }
        }
        self.outline = Some(outline);
        let Some(layer) = self.layers.last_mut().map(|(buffer, _)| buffer) else {
            return;
        };
        for cy in 0..self.height {
            for cx in 0..self.width {
                let idx = cy * self.width + cx;
                let cov = coverage[idx];
                if cov <= 0.0 {
                    continue;
                }
                let (fx, fy) = current_inverse
                    .map(|inv| inv.apply(cx as f32 + 0.5, cy as f32 + 0.5))
                    .unwrap_or((0.0, 0.0));
                let color = fill.color_at(fx, fy);
                let ea = color[3] * cov;
                if ea <= 0.0 {
                    continue;
                }
                let dst = &mut layer[idx];
                let keep = 1.0 - ea;
                dst[0] = color[0] * ea + dst[0] * keep;
                dst[1] = color[1] * ea + dst[1] * keep;
                dst[2] = color[2] * ea + dst[2] * keep;
                dst[3] = ea + dst[3] * keep;
            }
        }
    }

    pub(in crate::render) fn finish(mut self) -> Option<ColorGlyphBitmap> {
        while self.layers.len() > 1 {
            ttf_parser::colr::Painter::pop_layer(&mut self);
        }
        let buffer = &self.layers.first()?.0;
        let (mut min_x, mut min_y) = (self.width, self.height);
        let (mut max_x, mut max_y) = (0usize, 0usize);
        for cy in 0..self.height {
            for cx in 0..self.width {
                if buffer[cy * self.width + cx][3] > 0.004 {
                    min_x = min_x.min(cx);
                    max_x = max_x.max(cx);
                    min_y = min_y.min(cy);
                    max_y = max_y.max(cy);
                }
            }
        }
        if min_x > max_x {
            return None;
        }
        let width = max_x - min_x + 1;
        let height = max_y - min_y + 1;
        if width > 512 || height > 512 || width * height > config::MAX_SIXEL_PIXELS {
            return None;
        }
        let mut rgba = Vec::with_capacity(width * height * 4);
        for cy in min_y..=max_y {
            for cx in min_x..=max_x {
                let px = buffer[cy * self.width + cx];
                let a = px[3].clamp(0.0, 1.0);
                let channel = |pre: f32| -> u8 {
                    if a <= 0.0 {
                        0
                    } else {
                        ((pre / a).clamp(0.0, 1.0) * 255.0).round() as u8
                    }
                };
                rgba.extend_from_slice(&[
                    channel(px[0]),
                    channel(px[1]),
                    channel(px[2]),
                    (a * 255.0).round() as u8,
                ]);
            }
        }
        Some(ColorGlyphBitmap {
            left: min_x as i32 - self.origin_x as i32,
            top: self.origin_y as i32 - min_y as i32,
            width,
            height,
            rgba,
            premultiplied: false,
        })
    }
}

impl ttf_parser::colr::Painter<'_> for ColrPainter<'_> {
    fn outline_glyph(&mut self, glyph_id: ttf_parser::GlyphId) {
        let glyph_id = glyph_id.0;
        let mask_scale = self.raster_size / self.units_per_em;
        let outline = 'build: {
            let mut scaler = self
                .context
                .builder(self.font_ref)
                .size(self.raster_size)
                .hint(false)
                .build();
            let Some(image) =
                SwashRender::new(&[SwashSource::Outline]).render(&mut scaler, glyph_id)
            else {
                break 'build None;
            };
            if image.content != SwashContent::Mask {
                break 'build None;
            }
            let width = usize::try_from(image.placement.width).unwrap_or(0);
            let height = usize::try_from(image.placement.height).unwrap_or(0);
            if width == 0
                || height == 0
                || width > 512
                || height > 512
                || width.checked_mul(height) != Some(image.data.len())
            {
                break 'build None;
            }
            let transform = self.canvas_transform(self.current);
            Some(ColrOutline {
                mask: image.data,
                width,
                height,
                left: image.placement.left,
                top: image.placement.top,
                mask_scale,
                inverse: transform.invert(),
            })
        };
        self.outline = outline;
    }

    fn paint(&mut self, paint: ttf_parser::colr::Paint<'_>) {
        use ttf_parser::colr::Paint;
        let fill = match paint {
            Paint::Solid(color) => ColrFill::Solid([
                f32::from(color.red) / 255.0,
                f32::from(color.green) / 255.0,
                f32::from(color.blue) / 255.0,
                f32::from(color.alpha) / 255.0,
            ]),
            Paint::LinearGradient(g) => {
                // p2 rotates the projection direction: colors are constant
                // along lines parallel to p0-p2, and p1 pins stop offset 1.
                let wx = g.x2 - g.x0;
                let wy = g.y2 - g.y0;
                let dx = g.x1 - g.x0;
                let dy = g.y1 - g.y0;
                let denom = dx * wy - dy * wx;
                let scale = (wx * wx + wy * wy).sqrt() * (dx * dx + dy * dy).sqrt();
                let denom = if scale <= f32::EPSILON || denom.abs() <= 1e-6 * scale {
                    0.0
                } else {
                    denom
                };
                ColrFill::Linear {
                    stops: colr_stops(g.stops(0, &[])),
                    x0: g.x0,
                    y0: g.y0,
                    wx,
                    wy,
                    denom,
                    extend: g.extend,
                }
            }
            Paint::RadialGradient(g) => ColrFill::Radial {
                stops: colr_stops(g.stops(0, &[])),
                x0: g.x0,
                y0: g.y0,
                r0: g.r0,
                x1: g.x1,
                y1: g.y1,
                r1: g.r1,
                extend: g.extend,
            },
            Paint::SweepGradient(g) => {
                let span = g.end_angle - g.start_angle;
                ColrFill::Sweep {
                    stops: colr_stops(g.stops(0, &[])),
                    cx: g.center_x,
                    cy: g.center_y,
                    start: g.start_angle,
                    span,
                    extend: g.extend,
                }
            }
        };
        self.fill(fill);
    }

    fn push_clip(&mut self) {
        if self.clips.len() >= MAX_PAINTER_CLIP_DEPTH {
            self.skipped_clips = self.skipped_clips.saturating_add(1);
            return;
        }
        let mut mask = vec![0u8; self.width * self.height];
        if let Some(outline) = &self.outline {
            for cy in 0..self.height {
                for cx in 0..self.width {
                    mask[cy * self.width + cx] =
                        (self.outline_alpha(outline, cx, cy) * 255.0).round() as u8;
                }
            }
        }
        self.clips.push(mask);
    }

    fn push_clip_box(&mut self, clip_box: ttf_parser::colr::ClipBox) {
        if self.clips.len() >= MAX_PAINTER_CLIP_DEPTH {
            self.skipped_clips = self.skipped_clips.saturating_add(1);
            return;
        }
        let inverse = self.canvas_transform(self.current).invert();
        let mut mask = vec![0u8; self.width * self.height];
        if let Some(inverse) = inverse {
            for cy in 0..self.height {
                for cx in 0..self.width {
                    let (fx, fy) = inverse.apply(cx as f32 + 0.5, cy as f32 + 0.5);
                    if fx >= clip_box.x_min
                        && fx <= clip_box.x_max
                        && fy >= clip_box.y_min
                        && fy <= clip_box.y_max
                    {
                        mask[cy * self.width + cx] = 255;
                    }
                }
            }
        }
        self.clips.push(mask);
    }

    fn pop_clip(&mut self) {
        if self.skipped_clips > 0 {
            self.skipped_clips -= 1;
            return;
        }
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: ttf_parser::colr::CompositeMode) {
        let layer_bytes = self
            .width
            .saturating_mul(self.height)
            .saturating_mul(size_of::<[f32; 4]>());
        if self.layers.len() >= MAX_PAINTER_LAYER_DEPTH
            || self.layer_bytes.saturating_add(layer_bytes) > MAX_PAINTER_LAYER_BYTES
        {
            self.skipped_layers = self.skipped_layers.saturating_add(1);
            return;
        }
        self.layer_bytes = self.layer_bytes.saturating_add(layer_bytes);
        self.layers
            .push((vec![[0.0; 4]; self.width * self.height], mode));
    }

    fn pop_layer(&mut self) {
        if self.skipped_layers > 0 {
            self.skipped_layers -= 1;
            return;
        }
        let Some((top, mode)) = self.layers.pop() else {
            return;
        };
        self.layer_bytes = self
            .layer_bytes
            .saturating_sub(top.len().saturating_mul(size_of::<[f32; 4]>()));
        let Some((dst, _)) = self.layers.last_mut() else {
            return;
        };
        for idx in 0..dst.len() {
            dst[idx] = composite_layers(dst[idx], top[idx], mode);
        }
    }

    fn push_transform(&mut self, transform: ttf_parser::Transform) {
        if self.transform_stack.len() >= MAX_PAINTER_TRANSFORM_DEPTH {
            self.skipped_transforms = self.skipped_transforms.saturating_add(1);
            return;
        }
        self.transform_stack.push(self.current);
        self.current = self.current.mul(ColrAffine::from_ttf(&transform));
    }

    fn pop_transform(&mut self) {
        if self.skipped_transforms > 0 {
            self.skipped_transforms -= 1;
            return;
        }
        self.current = self.transform_stack.pop().unwrap_or(ColrAffine::IDENTITY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painter_caps_transform_depth_and_layer_bytes() {
        let paths = crate::render::font::find_fonts(None);
        if paths.is_empty() {
            return;
        }
        let Ok((fonts, _, _, _)) = crate::render::font::load_fonts(&paths, config::FONT_SIZE)
        else {
            return;
        };
        let Some(font_ref) = SwashFontRef::from_index(&fonts[0].data, 0) else {
            return;
        };
        let mut context = ScaleContext::new();
        // 512px canvas: one layer already consumes the whole byte budget,
        // so further pushes must be skipped instead of allocating ~64 MiB.
        let mut painter = ColrPainter::new(
            &mut context,
            font_ref,
            1000.0,
            config::FONT_SIZE,
            512,
            512,
            0,
            0,
        );
        use ttf_parser::colr::Painter as _;
        for _ in 0..200 {
            painter.push_transform(ttf_parser::Transform::default());
        }
        assert!(painter.transform_stack.len() <= MAX_PAINTER_TRANSFORM_DEPTH);
        assert!(painter.skipped_transforms > 0);
        for _ in 0..20 {
            painter.push_layer(ttf_parser::colr::CompositeMode::SourceOver);
        }
        assert_eq!(painter.layers.len(), 1, "byte budget must cap layer stack");
        assert!(painter.skipped_layers > 0);
        // Pops stay balanced: skipped pushes absorb pops without touching
        // the live layers/transforms below them.
        for _ in 0..20 {
            painter.pop_layer();
        }
        assert_eq!(painter.layers.len(), 1);
    }
}
