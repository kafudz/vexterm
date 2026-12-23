//! COLRv1 composite and blend modes.

/// Composites a premultiplied RGBA `src` layer onto premultiplied `dst` using
/// one of the 28 COLRv1 CompositeMode values (W3C Compositing and Blending
/// Level 1, the spec's reference for PaintComposite).
pub(in crate::render) fn composite_layers(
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
