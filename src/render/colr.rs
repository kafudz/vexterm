//! COLRv1 paint-graph rasterization (ttf-parser painter) and color-glyph
//! bitmap conversion for COLRv0/CBDT glyphs returned by swash.

use super::*;
mod composite;
mod emoji;
mod painter;

pub(in crate::render) use composite::*;
pub(in crate::render) use emoji::*;
pub(in crate::render) use painter::*;

#[derive(Clone)]
pub(in crate::render) struct ColorGlyphBitmap {
    pub(in crate::render) left: i32,
    pub(in crate::render) top: i32,
    pub(in crate::render) width: usize,
    pub(in crate::render) height: usize,
    pub(in crate::render) rgba: Vec<u8>,
    pub(in crate::render) premultiplied: bool,
}

pub(in crate::render) fn color_glyph_bitmap_from_image(
    image: SwashImage,
) -> Option<ColorGlyphBitmap> {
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
pub(in crate::render) struct ColrAffine {
    pub(in crate::render) a: f32,
    pub(in crate::render) b: f32,
    pub(in crate::render) c: f32,
    pub(in crate::render) d: f32,
    pub(in crate::render) e: f32,
    pub(in crate::render) f: f32,
}

impl ColrAffine {
    pub(in crate::render) const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub(in crate::render) fn from_ttf(transform: &ttf_parser::Transform) -> Self {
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
    pub(in crate::render) fn mul(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    pub(in crate::render) fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    pub(in crate::render) fn invert(self) -> Option<Self> {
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

pub(in crate::render) struct ColrOutline {
    mask: Vec<u8>,
    width: usize,
    height: usize,
    left: i32,
    top: i32,
    mask_scale: f32,
    inverse: Option<ColrAffine>,
}

#[derive(Clone)]
pub(in crate::render) enum ColrFill {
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
    pub(in crate::render) fn color_at(&self, fx: f32, fy: f32) -> [f32; 4] {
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
    pub(in crate::render) fn color_line(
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

    pub(in crate::render) fn stop_color(stops: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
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
pub(in crate::render) fn radial_parameter(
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

pub(in crate::render) fn colr_stops(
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

pub(in crate::render) fn sample_mask_bilinear(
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
        let index = (j as usize)
            .checked_mul(width)
            .and_then(|row| row.checked_add(i as usize));
        index
            .and_then(|index| mask.get(index))
            .map_or(0.0, |coverage| f32::from(*coverage) / 255.0)
    };
    if !x.is_finite() || !y.is_finite() {
        return 0.0;
    }
    let gx = x - 0.5;
    let gy = y - 0.5;
    // Saturating casts/adds: a crafted transform can produce coordinates
    // far outside the mask (huge finite values saturate the i32 cast, and
    // x0 + 1 must not overflow at i32::MAX).
    let x0 = gx.floor().clamp(i32::MIN as f32, i32::MAX as f32 - 1.0) as i32;
    let y0 = gy.floor().clamp(i32::MIN as f32, i32::MAX as f32 - 1.0) as i32;
    let fx = gx - x0 as f32;
    let fy = gy - y0 as f32;
    get(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + get(x0.saturating_add(1), y0) * fx * (1.0 - fy)
        + get(x0, y0.saturating_add(1)) * (1.0 - fx) * fy
        + get(x0.saturating_add(1), y0.saturating_add(1)) * fx * fy
}
