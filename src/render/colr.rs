//! COLRv1 paint-graph rasterization (ttf-parser painter) and color-glyph
//! bitmap conversion for COLRv0/CBDT glyphs returned by swash.

use super::*;

#[derive(Clone)]
pub(super) struct ColorGlyphBitmap {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) rgba: Vec<u8>,
    pub(super) premultiplied: bool,
}

pub(super) fn color_glyph_bitmap_from_image(image: SwashImage) -> Option<ColorGlyphBitmap> {
    if image.content != SwashContent::Color {
        return None;
    }
    let width = usize::try_from(image.placement.width).ok()?;
    let height = usize::try_from(image.placement.height).ok()?;
    if width == 0
        || height == 0
        || width > config::MAX_COLOR_GLYPH_DIMENSION
        || height > config::MAX_COLOR_GLYPH_DIMENSION
    {
        return None;
    }
    let expected_len = width.checked_mul(height)?.checked_mul(4)?;
    if image.data.len() != expected_len || expected_len > config::MAX_COLOR_GLYPH_CACHE_BYTES {
        return None;
    }
    let premultiplied = matches!(image.source, SwashSource::ColorOutline(_));
    Some(ColorGlyphBitmap {
        left: image.placement.left,
        top: image.placement.top,
        width,
        height,
        rgba: image.data,
        premultiplied,
    })
}

/// Affine map between font units and canvas pixels: `x' = a*x + c*y + e`,
/// `y' = b*x + d*y + f`.
#[derive(Clone, Copy)]
pub(super) struct ColrAffine {
    pub(super) a: f32,
    pub(super) b: f32,
    pub(super) c: f32,
    pub(super) d: f32,
    pub(super) e: f32,
    pub(super) f: f32,
}

impl ColrAffine {
    pub(super) const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub(super) fn from_ttf(transform: &ttf_parser::Transform) -> Self {
        Self {
            a: transform.a,
            b: transform.b,
            c: transform.c,
            d: transform.d,
            e: transform.e,
            f: transform.f,
        }
    }

    /// `self` applied after `other`.
    pub(super) fn mul(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    pub(super) fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    pub(super) fn invert(self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        Some(Self {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            e: (self.c * self.f - self.d * self.e) * inv,
            f: (self.b * self.e - self.a * self.f) * inv,
        })
    }
}

pub(super) struct ColrOutline {
    mask: Vec<u8>,
    width: usize,
    height: usize,
    left: i32,
    top: i32,
    mask_scale: f32,
    inverse: Option<ColrAffine>,
}

#[derive(Clone)]
pub(super) enum ColrFill {
    Solid([f32; 4]),
    Linear {
        stops: Vec<(f32, [f32; 4])>,
        x0: f32,
        y0: f32,
        /// Rotation vector p2 - p0: colors project parallel to it.
        wx: f32,
        wy: f32,
        /// `cross(p1 - p0, p2 - p0)`; zero means the gradient is ill-formed.
        denom: f32,
        extend: ttf_parser::colr::GradientExtend,
    },
    Radial {
        stops: Vec<(f32, [f32; 4])>,
        x0: f32,
        y0: f32,
        r0: f32,
        x1: f32,
        y1: f32,
        r1: f32,
        extend: ttf_parser::colr::GradientExtend,
    },
    Sweep {
        stops: Vec<(f32, [f32; 4])>,
        cx: f32,
        cy: f32,
        start: f32,
        span: f32,
        extend: ttf_parser::colr::GradientExtend,
    },
}

impl ColrFill {
    pub(super) fn color_at(&self, fx: f32, fy: f32) -> [f32; 4] {
        use ttf_parser::colr::GradientExtend;
        match self {
            Self::Solid(color) => *color,
            Self::Linear {
                stops,
                x0,
                y0,
                wx,
                wy,
                denom,
                extend,
            } => {
                if !denom.is_finite() || denom.abs() <= f32::EPSILON {
                    return [0.0; 4];
                }
                let t = ((fx - x0) * wy - (fy - y0) * wx) / denom;
                Self::color_line(stops, t, *extend)
            }
            Self::Radial {
                stops,
                x0,
                y0,
                r0,
                x1,
                y1,
                r1,
                extend,
            } => {
                let Some(t) = radial_parameter(*x0, *y0, *r0, *x1, *y1, *r1, fx, fy) else {
                    return [0.0; 4];
                };
                Self::color_line(stops, t, *extend)
            }
            Self::Sweep {
                stops,
                cx,
                cy,
                start,
                span,
                extend,
            } => {
                if span.abs() <= f32::EPSILON {
                    if matches!(extend, GradientExtend::Repeat | GradientExtend::Reflect) {
                        return [0.0; 4];
                    }
                    return Self::color_line(stops, 0.0, *extend);
                }
                // COLRv1 sweep angles: counter-clockwise degrees from +x,
                // sampled over [0, 360).
                let angle = (fy - cy).atan2(fx - cx).to_degrees().rem_euclid(360.0);
                let t = (angle - start) / span;
                Self::color_line(stops, t, *extend)
            }
        }
    }

    /// Maps a gradient parameter through the color line's extend mode.
    /// The extend interval is the stops' own `[min offset, max offset]`, not
    /// `[0, 1]` (COLRv1 stops may lie anywhere in `[-2, 2)`).
    pub(super) fn color_line(
        stops: &[(f32, [f32; 4])],
        t: f32,
        extend: ttf_parser::colr::GradientExtend,
    ) -> [f32; 4] {
        use ttf_parser::colr::GradientExtend;
        let Some(&(first_offset, first_color)) = stops.first() else {
            return [0.0; 4];
        };
        let (last_offset, last_color) =
            stops.last().copied().unwrap_or((first_offset, first_color));
        let span = last_offset - first_offset;
        if span <= f32::EPSILON {
            return match extend {
                GradientExtend::Pad => {
                    if t < first_offset {
                        first_color
                    } else {
                        last_color
                    }
                }
                // All stops at one offset with repeat/reflect is ill-formed.
                GradientExtend::Repeat | GradientExtend::Reflect => [0.0; 4],
            };
        }
        let mapped = if !t.is_finite() {
            if t > 0.0 {
                last_offset
            } else {
                first_offset
            }
        } else {
            match extend {
                GradientExtend::Pad => t.clamp(first_offset, last_offset),
                GradientExtend::Repeat => first_offset + (t - first_offset).rem_euclid(span),
                GradientExtend::Reflect => {
                    let period = 2.0 * span;
                    let m = (t - first_offset).rem_euclid(period);
                    first_offset + if m > span { period - m } else { m }
                }
            }
        };
        Self::stop_color(stops, mapped)
    }

    pub(super) fn stop_color(stops: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
        let Some(first) = stops.first() else {
            return [0.0; 4];
        };
        if t < first.0 {
            return first.1;
        }
        // Duplicate offsets: the first stop in font order applies below the
        // offset, the last applies at or above it. Since stops are stable
        // sorted by offset, the rightmost stop with `offset <= t` gives the
        // color at/above the offset and the left end of the next segment.
        let index = stops.partition_point(|&(offset, _)| offset <= t);
        let index = index.saturating_sub(1);
        let (o0, c0) = stops[index];
        let Some(&(o1, c1)) = stops.get(index + 1) else {
            return c0;
        };
        let span = o1 - o0;
        if span <= f32::EPSILON {
            return c1;
        }
        let f = ((t - o0) / span).clamp(0.0, 1.0);
        [
            c0[0] + (c1[0] - c0[0]) * f,
            c0[1] + (c1[1] - c0[1]) * f,
            c0[2] + (c1[2] - c0[2]) * f,
            c0[3] + (c1[3] - c0[3]) * f,
        ]
    }
}

/// Solves the COLRv1 two-circle radial gradient (the OpenType spec follows
/// WHATWG Canvas `createRadialGradient()`): the color at a point is the
/// parameter `omega` of the first circle in the sweep from `omega = +inf`
/// downwards that passes through the point, where
/// `c(omega) = c0 + omega * (c1 - c0)` and `r(omega) = r0 + omega * (r1 - r0)`.
/// The largest valid `omega` (with `r(omega) > 0`) therefore wins, which is
/// what produces focal-point gradients when the start circle is offset.
/// Returns `None` when the point lies on no drawn circle (unpainted cone /
/// strip exterior).
#[allow(clippy::too_many_arguments)]
pub(super) fn radial_parameter(
    x0: f32,
    y0: f32,
    r0: f32,
    x1: f32,
    y1: f32,
    r1: f32,
    px: f32,
    py: f32,
) -> Option<f32> {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let dr = r1 - r0;
    if dx == 0.0 && dy == 0.0 && dr == 0.0 {
        return None; // identical circles: nothing is painted
    }
    let vx = px - x0;
    let vy = py - y0;
    let a = dx * dx + dy * dy - dr * dr;
    let b = -2.0 * (vx * dx + vy * dy + r0 * dr);
    let c = vx * vx + vy * vy - r0 * r0;
    let scale = (dx * dx + dy * dy + dr * dr + r0 * r0 + vx * vx + vy * vy).max(1.0);
    let eps = 1e-9 * scale;
    let mut best: Option<f32> = None;
    let mut consider = |omega: f32| {
        if omega.is_finite() && r0 + omega * dr > 0.0 {
            best = Some(match best {
                Some(current) => current.max(omega),
                None => omega,
            });
        }
    };
    if a.abs() <= eps {
        if b.abs() > eps {
            consider(-c / b);
        } else if c.abs() <= eps {
            // The point lies on every circle (the cone apex / focal point):
            // the sweep starts at the end of the color line.
            if dr > 0.0 {
                return Some(f32::INFINITY);
            }
            if dr < 0.0 {
                return Some(-r0 / dr);
            }
            return None;
        }
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            let root = disc.sqrt();
            consider((-b + root) / (2.0 * a));
            consider((-b - root) / (2.0 * a));
        }
    }
    best
}

/// Composites a premultiplied RGBA `src` layer onto premultiplied `dst` using
/// one of the 28 COLRv1 CompositeMode values (W3C Compositing and Blending
/// Level 1, the spec's reference for PaintComposite).
pub(super) fn composite_layers(
    dst: [f32; 4],
    src: [f32; 4],
    mode: ttf_parser::colr::CompositeMode,
) -> [f32; 4] {
    use ttf_parser::colr::CompositeMode as M;
    let sa = src[3].clamp(0.0, 1.0);
    let da = dst[3].clamp(0.0, 1.0);
    let over = |top: [f32; 4], bottom: [f32; 4]| -> [f32; 4] {
        let keep = 1.0 - top[3].clamp(0.0, 1.0);
        [
            top[0] + bottom[0] * keep,
            top[1] + bottom[1] * keep,
            top[2] + bottom[2] * keep,
            top[3] + bottom[3] * keep,
        ]
    };
    let scale = |color: [f32; 4], k: f32| -> [f32; 4] {
        [color[0] * k, color[1] * k, color[2] * k, color[3] * k]
    };
    let add = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        [
            (a[0] + b[0]).clamp(0.0, 1.0),
            (a[1] + b[1]).clamp(0.0, 1.0),
            (a[2] + b[2]).clamp(0.0, 1.0),
            (a[3] + b[3]).clamp(0.0, 1.0),
        ]
    };
    match mode {
        M::Clear => [0.0; 4],
        M::Source => src,
        M::Destination => dst,
        M::SourceOver => over(src, dst),
        M::DestinationOver => over(dst, src),
        M::SourceIn => scale(src, da),
        M::DestinationIn => scale(dst, sa),
        M::SourceOut => scale(src, 1.0 - da),
        M::DestinationOut => scale(dst, 1.0 - sa),
        M::SourceAtop => add(scale(src, da), scale(dst, 1.0 - sa)),
        M::DestinationAtop => add(scale(dst, sa), scale(src, 1.0 - da)),
        M::Xor => add(scale(src, 1.0 - da), scale(dst, 1.0 - sa)),
        M::Plus => add(src, dst),
        M::Screen
        | M::Overlay
        | M::Darken
        | M::Lighten
        | M::ColorDodge
        | M::ColorBurn
        | M::HardLight
        | M::SoftLight
        | M::Difference
        | M::Exclusion
        | M::Multiply
        | M::Hue
        | M::Saturation
        | M::Color
        | M::Luminosity => {
            if sa <= 0.0 {
                return dst;
            }
            let cs = [src[0] / sa, src[1] / sa, src[2] / sa];
            let cb = if da > 0.0 {
                [dst[0] / da, dst[1] / da, dst[2] / da]
            } else {
                [0.0; 3]
            };
            let blended = blend_color(cb, cs, mode);
            let w_src = sa * (1.0 - da);
            let w_blend = sa * da;
            let w_dst = (1.0 - sa) * da;
            let mut out = [0.0; 4];
            for index in 0..3 {
                out[index] = (w_src * cs[index] + w_blend * blended[index] + w_dst * cb[index])
                    .clamp(0.0, 1.0);
            }
            out[3] = (sa + da * (1.0 - sa)).clamp(0.0, 1.0);
            out
        }
    }
}

fn blend_color(cb: [f32; 3], cs: [f32; 3], mode: ttf_parser::colr::CompositeMode) -> [f32; 3] {
    use ttf_parser::colr::CompositeMode as M;
    match mode {
        M::Hue => set_lum(set_sat(cs, saturation(cb)), luminance(cb)),
        M::Saturation => set_lum(set_sat(cb, saturation(cs)), luminance(cb)),
        M::Color => set_lum(cs, luminance(cb)),
        M::Luminosity => set_lum(cb, luminance(cs)),
        _ => [
            blend_channel(cb[0], cs[0], mode),
            blend_channel(cb[1], cs[1], mode),
            blend_channel(cb[2], cs[2], mode),
        ],
    }
}

fn blend_channel(cb: f32, cs: f32, mode: ttf_parser::colr::CompositeMode) -> f32 {
    use ttf_parser::colr::CompositeMode as M;
    let screen = |a: f32, b: f32| a + b - a * b;
    match mode {
        M::Multiply => cb * cs,
        M::Screen => screen(cb, cs),
        M::Darken => cb.min(cs),
        M::Lighten => cb.max(cs),
        M::ColorDodge => {
            if cb <= 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        M::ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        M::HardLight => {
            if cs <= 0.5 {
                cb * (2.0 * cs)
            } else {
                screen(cb, 2.0 * cs - 1.0)
            }
        }
        M::Overlay => {
            if cb <= 0.5 {
                cs * (2.0 * cb)
            } else {
                screen(cs, 2.0 * cb - 1.0)
            }
        }
        M::SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 {
                    ((16.0 * cb - 12.0) * cb + 4.0) * cb
                } else {
                    cb.max(0.0).sqrt()
                };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        M::Difference => (cb - cs).abs(),
        M::Exclusion => cb + cs - 2.0 * cb * cs,
        _ => cs,
    }
}

fn luminance(color: [f32; 3]) -> f32 {
    0.3 * color[0] + 0.59 * color[1] + 0.11 * color[2]
}

fn saturation(color: [f32; 3]) -> f32 {
    color[0].max(color[1]).max(color[2]) - color[0].min(color[1]).min(color[2])
}

fn clip_color(mut color: [f32; 3]) -> [f32; 3] {
    let l = luminance(color);
    let n = color[0].min(color[1]).min(color[2]);
    let x = color[0].max(color[1]).max(color[2]);
    if n < 0.0 {
        let d = l - n;
        if d.abs() > f32::EPSILON {
            for value in &mut color {
                *value = l + (*value - l) * l / d;
            }
        }
    }
    if x > 1.0 {
        let d = x - l;
        if d.abs() > f32::EPSILON {
            for value in &mut color {
                *value = l + (*value - l) * (1.0 - l) / d;
            }
        }
    }
    color
}

fn set_lum(color: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - luminance(color);
    clip_color([color[0] + d, color[1] + d, color[2] + d])
}

fn set_sat(mut color: [f32; 3], s: f32) -> [f32; 3] {
    let mut order = [0_usize, 1, 2];
    order.sort_by(|&a, &b| color[a].total_cmp(&color[b]));
    let (min, mid, max) = (order[0], order[1], order[2]);
    if color[max] > color[min] {
        color[mid] = (color[mid] - color[min]) * s / (color[max] - color[min]);
        color[max] = s;
    } else {
        color[mid] = 0.0;
        color[max] = 0.0;
    }
    color[min] = 0.0;
    color
}

pub(super) fn colr_stops(
    stops: impl Iterator<Item = ttf_parser::colr::ColorStop>,
) -> Vec<(f32, [f32; 4])> {
    let mut collected: Vec<(f32, [f32; 4])> = stops
        .map(|stop| {
            let c = stop.color;
            (
                stop.stop_offset,
                [
                    f32::from(c.red) / 255.0,
                    f32::from(c.green) / 255.0,
                    f32::from(c.blue) / 255.0,
                    f32::from(c.alpha) / 255.0,
                ],
            )
        })
        .collect();
    collected.sort_by(|a, b| a.0.total_cmp(&b.0));
    collected
}

pub(super) fn sample_mask_bilinear(
    mask: &[u8],
    width: usize,
    height: usize,
    x: f32,
    y: f32,
) -> f32 {
    let get = |i: i32, j: i32| -> f32 {
        if i < 0 || j < 0 || i as usize >= width || j as usize >= height {
            return 0.0;
        }
        f32::from(mask[j as usize * width + i as usize]) / 255.0
    };
    let gx = x - 0.5;
    let gy = y - 0.5;
    let x0 = gx.floor() as i32;
    let y0 = gy.floor() as i32;
    let fx = gx - x0 as f32;
    let fy = gy - y0 as f32;
    get(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + get(x0 + 1, y0) * fx * (1.0 - fy)
        + get(x0, y0 + 1) * (1.0 - fx) * fy
        + get(x0 + 1, y0 + 1) * fx * fy
}

/// Bounded COLRv1 painter over a fixed canvas: the glyph origin sits at
/// `(origin_x, origin_y)`, font units scale by `raster_size / units_per_em`
/// with the y axis flipped. Supports solid/linear/radial/sweep fills with
/// the COLRv1 color-line extend modes, the three-point linear rotation
/// point, the WHATWG two-circle radial gradient with focal points, transform
/// and clip stacks, and all PaintComposite Porter-Duff and blend modes.
pub(super) struct ColrPainter<'a> {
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
    clips: Vec<Vec<u8>>,
    layers: Vec<(Vec<[f32; 4]>, ttf_parser::colr::CompositeMode)>,
    outline: Option<ColrOutline>,
}

impl<'a> ColrPainter<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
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
            clips: Vec::new(),
            layers: vec![(
                vec![[0.0; 4]; width * height],
                ttf_parser::colr::CompositeMode::SourceOver,
            )],
            outline: None,
        }
    }

    pub(super) fn canvas_transform(&self, user: ColrAffine) -> ColrAffine {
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

    pub(super) fn outline_alpha(&self, outline: &ColrOutline, cx: usize, cy: usize) -> f32 {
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

    pub(super) fn fill(&mut self, fill: ColrFill) {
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

    pub(super) fn finish(mut self) -> Option<ColorGlyphBitmap> {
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
            if width == 0 || height == 0 || width > 512 || height > 512 {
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
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: ttf_parser::colr::CompositeMode) {
        self.layers
            .push((vec![[0.0; 4]; self.width * self.height], mode));
    }

    fn pop_layer(&mut self) {
        let Some((top, mode)) = self.layers.pop() else {
            return;
        };
        let Some((dst, _)) = self.layers.last_mut() else {
            return;
        };
        for idx in 0..dst.len() {
            dst[idx] = composite_layers(dst[idx], top[idx], mode);
        }
    }

    fn push_transform(&mut self, transform: ttf_parser::Transform) {
        self.transform_stack.push(self.current);
        self.current = self.current.mul(ColrAffine::from_ttf(&transform));
    }

    fn pop_transform(&mut self) {
        self.current = self.transform_stack.pop().unwrap_or(ColrAffine::IDENTITY);
    }
}

/// Parses a face, treating an upstream panic as "not a usable font".
/// ttf-parser has `debug_assert!`s on stream offsets/lengths that crafted
/// TTC/table headers can trip in debug-assertions builds (release builds
/// return `None` cleanly); the frame-level catch_unwind in the app would
/// otherwise turn one malformed local font into a cleared frame on every
/// redraw. Only parsing is guarded: painter bugs must stay loud.
pub(super) fn parse_face(data: &[u8]) -> Option<ttf_parser::Face<'_>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ttf_parser::Face::parse(data, 0).ok()
    }))
    .ok()
    .flatten()
}

pub(super) fn is_color_emoji_candidate(base: char, tail: &[char]) -> bool {
    let mut chars = std::iter::once(base).chain(tail.iter().copied());
    if chars.clone().any(|ch| ch == '\u{fe0e}') {
        return false;
    }
    let is_keycap =
        tail.contains(&'\u{20e3}') && (base.is_ascii_digit() || matches!(base, '#' | '*'));
    chars.any(is_color_emoji_scalar) || tail.contains(&'\u{fe0f}') || is_keycap
}

pub(super) fn is_color_emoji_candidate_text(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(base) = chars.next() else {
        return false;
    };
    is_color_emoji_candidate(base, &chars.collect::<Vec<_>>())
}

pub(super) fn is_color_emoji_scalar(ch: char) -> bool {
    matches!(ch as u32,
        0x2300..=0x23ff |
        0x2600..=0x27ff |
        0x2b00..=0x2bff |
        0x1f000..=0x1faff |
        0x1fc00..=0x1fffd |
        0x3297..=0x3299)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_color_glyph_bitmap(
    pixels: &mut [u32],
    width: usize,
    height: usize,
    bounds: GlyphBounds,
    x: isize,
    y: isize,
    glyph: &ColorGlyphBitmap,
    x_scale: f32,
    opacity: u8,
) {
    if width == 0
        || height == 0
        || glyph.width == 0
        || glyph.height == 0
        || !x_scale.is_finite()
        || x_scale <= 0.0
    {
        return;
    }
    let clip_left = bounds.x.min(width);
    let clip_right = bounds.x.saturating_add(bounds.width).min(width);
    let clip_top = bounds.y.min(height);
    let clip_bottom = bounds.y.saturating_add(bounds.height).min(height);
    if clip_left >= clip_right || clip_top >= clip_bottom {
        return;
    }
    let scaled_width_f = glyph.width as f32 * x_scale.clamp(0.5, 2.0);
    if !scaled_width_f.is_finite() || scaled_width_f <= 0.0 {
        return;
    }
    let scaled_width = scaled_width_f.ceil().min(usize::MAX as f32) as usize;
    let x_scale = x_scale.clamp(0.5, 2.0);

    for dy in 0..glyph.height {
        let py = y.saturating_add(isize::try_from(dy).unwrap_or(isize::MAX));
        if py < 0 {
            continue;
        }
        let Ok(py) = usize::try_from(py) else {
            continue;
        };
        if py >= clip_bottom {
            break;
        }
        if py < clip_top {
            continue;
        }

        for dx in 0..scaled_width {
            let px = x.saturating_add(isize::try_from(dx).unwrap_or(isize::MAX));
            if px < 0 {
                continue;
            }
            let Ok(px) = usize::try_from(px) else {
                continue;
            };
            if px >= clip_right {
                break;
            }
            if px < clip_left {
                continue;
            }

            // FIX: use saturating_sub to guard against glyph.width == 0
            // (already checked above, but defense-in-depth).
            let source_x =
                ((dx as f32 / x_scale).floor() as usize).min(glyph.width.saturating_sub(1));
            let Some(source_index) = dy
                .checked_mul(glyph.width)
                .and_then(|row| row.checked_add(source_x))
                .and_then(|pixel| pixel.checked_mul(4))
            else {
                continue;
            };
            let Some(rgba) = glyph.rgba.get(source_index..source_index.saturating_add(4)) else {
                continue;
            };
            let Some(index) = py.checked_mul(width).and_then(|row| row.checked_add(px)) else {
                continue;
            };
            if let Some(pixel) = pixels.get_mut(index) {
                *pixel = blend_color_rgba(
                    *pixel,
                    [rgba[0], rgba[1], rgba[2], rgba[3]],
                    glyph.premultiplied,
                    opacity,
                );
            }
        }
    }
}

#[inline(always)]
pub(super) fn blend_color_rgba(
    destination: u32,
    rgba: [u8; 4],
    premultiplied: bool,
    opacity: u8,
) -> u32 {
    let alpha = (u16::from(rgba[3]) * u16::from(opacity) + 127) / 255;
    if alpha == 0 {
        return destination;
    }
    let inverse = 255 - alpha;
    let dst = [
        ((destination >> 16) & 0xff) as u16,
        ((destination >> 8) & 0xff) as u16,
        (destination & 0xff) as u16,
    ];
    let mut out = [0_u8; 3];
    for index in 0..3 {
        let mut source = u16::from(rgba[index]);
        if !premultiplied {
            source = (source * u16::from(rgba[3]) + 127) / 255;
        }
        source = (source * u16::from(opacity) + 127) / 255;
        let channel = source + (dst[index] * inverse + 127) / 255;
        out[index] = channel.min(255) as u8;
    }
    Rgb::new(out[0], out[1], out[2]).packed()
}
