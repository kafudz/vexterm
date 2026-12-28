use super::super::*;

#[test]
fn rustybuzz_shapes_and_rasterizes_a_combining_grapheme() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let Some((_, glyphs)) = renderer.shape_cluster("e\u{0301}") else {
        panic!("an installed fallback font should shape a base-plus-mark cluster");
    };
    assert!(!glyphs.is_empty());
    assert!(glyphs.iter().all(|glyph| glyph.glyph_id != 0));
    let (cell_width, cell_height) = renderer.cell_size();
    let mut pixels = vec![0_u32; cell_width.saturating_mul(cell_height)];
    let color = Rgb::new(240, 240, 240);
    let baseline_offset = renderer.baseline_offset;
    let rendered = renderer.draw_shaped_cluster(
        "e\u{0301}",
        ShapedRenderTarget {
            bounds: GlyphBounds {
                x: 0,
                y: 0,
                width: cell_width,
                height: cell_height,
            },
            pixels: &mut pixels,
            width: cell_width,
            height: cell_height,
            color,
            italic: false,
            bold: false,
            baseline_offset,
        },
    );
    assert!(
        rendered,
        "the installed font should rasterize the shaped glyph run"
    );
    assert!(
        pixels.iter().any(|pixel| *pixel != 0),
        "the shaped glyph should produce visible pixels"
    );
}

#[test]
fn rustybuzz_shapes_and_rasterizes_a_run_across_adjacent_cells() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let Some((_, glyphs)) = renderer.shape_run("office") else {
        panic!("an installed fallback font should shape a bounded text run");
    };
    assert!(!glyphs.is_empty());
    assert!(glyphs.len() <= MAX_SHAPED_GLYPHS_PER_RUN);
    let (cell_width, cell_height) = renderer.cell_size();
    let run_width = cell_width.saturating_mul("office".chars().count());
    let baseline_offset = renderer.baseline_offset;
    let mut pixels = vec![0_u32; run_width.saturating_mul(cell_height)];
    let rendered = renderer.draw_shaped_run(
        "office",
        ShapedRenderTarget {
            bounds: GlyphBounds {
                x: 0,
                y: 0,
                width: run_width,
                height: cell_height,
            },
            pixels: &mut pixels,
            width: run_width,
            height: cell_height,
            color: Rgb::new(240, 240, 240),
            italic: false,
            bold: false,
            baseline_offset,
        },
    );
    assert!(rendered, "the adjacent-cell run should be rasterized");
    assert!(pixels.iter().any(|pixel| *pixel != 0));
}

#[test]
fn shaped_run_collection_stops_at_style_selection_and_special_boundaries() {
    let mut line = vec![Cell::blank(); 6];
    for (cell, ch) in line.iter_mut().zip("abcdef".chars()) {
        cell.ch = ch;
    }
    let first_style = line[0].style;
    line[3].style.bold = true;
    let run = collect_shaped_run(&line, line.len(), 0, 0, first_style, false, None, None)
        .expect("the first three cells form a run");
    assert_eq!(run.0, 3);
    assert_eq!(run.1.as_str(), "abc");

    line[3].style = first_style;
    line[3].ch = '─';
    let run = collect_shaped_run(&line, line.len(), 0, 0, first_style, false, None, None)
        .expect("the text before a box glyph forms a run");
    assert_eq!(run.0, 3);
    assert_eq!(run.1.as_str(), "abc");

    let selected_cell = Selection::new((1, 0), (1, 0));
    assert!(
        collect_shaped_run(
            &line,
            line.len(),
            0,
            0,
            first_style,
            false,
            Some(selected_cell),
            None,
        )
        .is_none(),
        "a run must stop before a selection boundary"
    );

    let long_line = vec![Cell::new('x', first_style, false); MAX_SHAPED_RUN_BYTES + 8];
    let bounded = collect_shaped_run(
        &long_line,
        long_line.len(),
        0,
        0,
        first_style,
        false,
        None,
        None,
    )
    .expect("the first bounded portion forms a run");
    assert_eq!(bounded.0, MAX_SHAPED_RUN_BYTES);
    assert_eq!(bounded.1.len(), MAX_SHAPED_RUN_BYTES);

    let multibyte_line = vec![Cell::new('€', first_style, false); MAX_SHAPED_RUN_BYTES];
    let multibyte = collect_shaped_run(
        &multibyte_line,
        multibyte_line.len(),
        0,
        0,
        first_style,
        false,
        None,
        None,
    )
    .expect("multi-byte UTF-8 run should remain valid and bounded");
    assert_eq!(multibyte.0, MAX_SHAPED_RUN_BYTES / 3);
    assert_eq!(multibyte.1.len(), (MAX_SHAPED_RUN_BYTES / 3) * 3);
    assert_eq!(
        multibyte.1.as_str().chars().count(),
        MAX_SHAPED_RUN_BYTES / 3
    );
}

#[test]
fn rect_selection_highlights_only_the_rectangle() {
    let cell = Cell::blank();
    let rect = Some(((2, 0), (4, 2)));
    // Inside the block on every covered row.
    assert!(cell_is_selected(None, rect, 0, 2, &cell));
    assert!(cell_is_selected(None, rect, 1, 3, &cell));
    assert!(cell_is_selected(None, rect, 2, 4, &cell));
    // Outside the block horizontally or vertically.
    assert!(!cell_is_selected(None, rect, 1, 1, &cell));
    assert!(!cell_is_selected(None, rect, 1, 5, &cell));
    assert!(!cell_is_selected(None, rect, 3, 3, &cell));
    // The rectangle takes precedence over a linear selection.
    let linear = Selection::new((0, 0), (7, 0));
    assert!(!cell_is_selected(Some(linear), rect, 0, 0, &cell));
    assert!(cell_is_selected(Some(linear), rect, 0, 3, &cell));
    // Shaped runs stop at the rectangle boundary.
    let mut line = vec![Cell::blank(); 6];
    for (c, ch) in line.iter_mut().zip("abcdef".chars()) {
        c.ch = ch;
    }
    let style = line[0].style;
    let run = collect_shaped_run(&line, 6, 1, 0, style, false, None, Some(((2, 0), (4, 2))))
        .expect("cells before the block form a run");
    assert_eq!(run.0, 2);
    assert_eq!(run.1.as_str(), "ab");
}

#[test]
fn colr_affine_composes_and_inverts() {
    // Rotate 90° CCW, then translate by (10, 20).
    let rotate = ColrAffine {
        a: 0.0,
        b: -1.0,
        c: 1.0,
        d: 0.0,
        e: 10.0,
        f: 20.0,
    };
    assert_eq!(rotate.apply(1.0, 2.0), (12.0, 19.0));
    let inverse = rotate.invert().expect("rotation is invertible");
    let (x, y) = inverse.apply(12.0, 19.0);
    assert!(
        (x - 1.0).abs() < 1e-6 && (y - 2.0).abs() < 1e-6,
        "roundtrip {:?}",
        (x, y)
    );
    let composed = ColrAffine::IDENTITY.mul(rotate);
    assert_eq!(composed.apply(1.0, 2.0), (12.0, 19.0));
    assert!(ColrAffine {
        a: 0.0,
        b: 0.0,
        c: 0.0,
        d: 0.0,
        e: 0.0,
        f: 0.0
    }
    .invert()
    .is_none());
}

fn assert_rgba(actual: [f32; 4], expected: [f32; 4]) {
    for (index, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
        assert!(
            (a - e).abs() < 1e-4,
            "channel {index}: expected {expected:?}, got {actual:?}"
        );
    }
}

#[test]
fn colr_gradient_stops_interpolate_and_extend() {
    use ttf_parser::colr::GradientExtend;
    let stops = vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])];
    assert_eq!(ColrFill::stop_color(&stops, 0.5), [0.5, 0.0, 0.5, 1.0]);
    assert_eq!(ColrFill::stop_color(&stops, -1.0), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(ColrFill::stop_color(&stops, 2.0), [0.0, 0.0, 1.0, 1.0]);
    assert_rgba(
        ColrFill::color_line(&stops, 1.25, GradientExtend::Repeat),
        [0.75, 0.0, 0.25, 1.0],
    );
    assert_rgba(
        ColrFill::color_line(&stops, 1.25, GradientExtend::Reflect),
        [0.25, 0.0, 0.75, 1.0],
    );
    assert_rgba(
        ColrFill::color_line(&stops, -0.5, GradientExtend::Pad),
        [1.0, 0.0, 0.0, 1.0],
    );

    // Stop offsets may lie outside [0, 1]; the extend interval is the stops'
    // own [min offset, max offset], not [0, 1].
    let wide = vec![(0.2, [1.0, 0.0, 0.0, 1.0]), (1.5, [0.0, 0.0, 1.0, 1.0])];
    // t = 0.5 is 0.3/1.3 along the defined interval, not clamped or remapped.
    let f = 0.3_f32 / 1.3;
    assert_rgba(
        ColrFill::color_line(&wide, 0.5, GradientExtend::Pad),
        [1.0 - f, 0.0, f, 1.0],
    );
    assert_rgba(
        ColrFill::color_line(&wide, 0.0, GradientExtend::Pad),
        [1.0, 0.0, 0.0, 1.0],
    );
    assert_rgba(
        ColrFill::color_line(&wide, 2.0, GradientExtend::Pad),
        [0.0, 0.0, 1.0, 1.0],
    );
    assert_rgba(
        ColrFill::color_line(&wide, 0.5 + 1.3, GradientExtend::Repeat),
        [1.0 - f, 0.0, f, 1.0],
    );
    // Reflect: interval [0.2, 1.5], period 2.6; t = 2.6 reflects around
    // 1.5 to position 0.4 (0.2 past the start of the interval).
    let r = 0.2_f32 / 1.3;
    assert_rgba(
        ColrFill::color_line(&wide, 2.6, GradientExtend::Reflect),
        [1.0 - r, 0.0, r, 1.0],
    );

    // Duplicate offsets: first stop below the offset, last at/above it.
    let dup = vec![(0.5, [1.0, 0.0, 0.0, 1.0]), (0.5, [0.0, 0.0, 1.0, 1.0])];
    assert_rgba(ColrFill::stop_color(&dup, 0.4), [1.0, 0.0, 0.0, 1.0]);
    assert_rgba(ColrFill::stop_color(&dup, 0.5), [0.0, 0.0, 1.0, 1.0]);
    // All stops at one offset: pad uses first below and last above; repeat
    // and reflect are ill-formed and render nothing.
    assert_rgba(
        ColrFill::color_line(&dup, 0.4, GradientExtend::Pad),
        [1.0, 0.0, 0.0, 1.0],
    );
    assert_rgba(
        ColrFill::color_line(&dup, 0.5, GradientExtend::Pad),
        [0.0, 0.0, 1.0, 1.0],
    );
    assert_rgba(
        ColrFill::color_line(&dup, 0.5, GradientExtend::Repeat),
        [0.0; 4],
    );
    assert_rgba(
        ColrFill::color_line(&dup, 0.5, GradientExtend::Reflect),
        [0.0; 4],
    );
}

#[test]
fn colr_linear_gradient_uses_rotation_point_p2() {
    use ttf_parser::colr::GradientExtend;
    let stops = vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])];
    // p0=(0,0), p1=(10,0), p2=(10,10): projection direction rotates 45°, so
    // points differing by (5,5) (parallel to p0-p2) share a color.
    let fill = ColrFill::Linear {
        stops: stops.clone(),
        x0: 0.0,
        y0: 0.0,
        wx: 10.0,
        wy: 10.0,
        denom: 100.0,
        extend: GradientExtend::Pad,
    };
    let a = fill.color_at(5.0, 0.0);
    let b = fill.color_at(10.0, 5.0);
    assert_rgba(a, [0.5, 0.0, 0.5, 1.0]);
    assert_rgba(b, [0.5, 0.0, 0.5, 1.0]);
    // Projection along p0-p1 is still pinned by p1: p=(0,10) differs from
    // p0 by (0,10), giving t = -1 with pad clamping to the first stop.
    assert_rgba(fill.color_at(0.0, 10.0), [1.0, 0.0, 0.0, 1.0]);
    // Ill-formed (p0 == p2): denom zero renders nothing (transparent).
    let degenerate = ColrFill::Linear {
        stops,
        x0: 0.0,
        y0: 0.0,
        wx: 0.0,
        wy: 0.0,
        denom: 0.0,
        extend: GradientExtend::Pad,
    };
    assert_rgba(degenerate.color_at(3.0, 4.0), [0.0; 4]);
}

#[test]
fn colr_radial_gradient_focal_points_and_unpainted_regions() {
    // Concentric circles: t is the linear radius parameter.
    let t = radial_parameter(0.0, 0.0, 1.0, 0.0, 0.0, 11.0, 6.0, 0.0)
        .expect("point lies on the concentric family");
    assert!((t - 0.5).abs() < 1e-6, "t = {t}");

    // Offset inner circle (focal point): the point at the outer center lies
    // on the largest-omega circle at omega = 1/6, not omega = 0.
    let t = radial_parameter(2.0, 0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0)
        .expect("focal-point gradient paints inside the outer circle");
    assert!((t - 1.0 / 6.0).abs() < 1e-5, "t = {t}");
    let fill = ColrFill::Radial {
        stops: vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])],
        x0: 2.0,
        y0: 0.0,
        r0: 0.0,
        x1: 0.0,
        y1: 0.0,
        r1: 10.0,
        extend: ttf_parser::colr::GradientExtend::Pad,
    };
    assert_rgba(fill.color_at(0.0, 0.0), [5.0 / 6.0, 0.0, 1.0 / 6.0, 1.0]);

    // Equal radii with offset centers form a strip. A point on the strip
    // lies on two circles and the largest omega wins (0.75, not 0.25).
    let t =
        radial_parameter(0.0, 0.0, 1.0, 4.0, 0.0, 1.0, 2.0, 0.0).expect("point inside the strip");
    assert!((t - 0.75).abs() < 1e-6, "largest omega should win, got {t}");
    // Outside the strip is unpainted (transparent).
    assert_eq!(
        radial_parameter(0.0, 0.0, 1.0, 4.0, 0.0, 1.0, 2.0, 2.0),
        None
    );
    assert_eq!(
        ColrFill::Radial {
            stops: vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])],
            x0: 0.0,
            y0: 0.0,
            r0: 1.0,
            x1: 4.0,
            y1: 0.0,
            r1: 1.0,
            extend: ttf_parser::colr::GradientExtend::Pad,
        }
        .color_at(2.0, 2.0),
        [0.0; 4]
    );
    // Identical circles paint nothing.
    assert_eq!(
        radial_parameter(1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 4.0, 2.0),
        None
    );
}

#[test]
fn colr_sweep_gradient_angles_and_inversion() {
    use ttf_parser::colr::GradientExtend;
    let stops = vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])];
    // Sweep 110°..230°: pad red below, blue above, 0.5 at 170°.
    let fill = ColrFill::Sweep {
        stops: stops.clone(),
        cx: 0.0,
        cy: 0.0,
        start: 110.0,
        span: 120.0,
        extend: GradientExtend::Pad,
    };
    let angle_point = |deg: f32| -> (f32, f32) {
        let rad = deg.to_radians();
        (rad.cos(), rad.sin())
    };
    let (x, y) = angle_point(90.0);
    assert_rgba(fill.color_at(x, y), [1.0, 0.0, 0.0, 1.0]);
    let (x, y) = angle_point(170.0);
    assert_rgba(fill.color_at(x, y), [0.5, 0.0, 0.5, 1.0]);
    let (x, y) = angle_point(300.0);
    assert_rgba(fill.color_at(x, y), [0.0, 0.0, 1.0, 1.0]);

    // start > end inverts the color line direction (clockwise progression).
    let inverted = ColrFill::Sweep {
        stops,
        cx: 0.0,
        cy: 0.0,
        start: 210.0,
        span: -100.0,
        extend: GradientExtend::Pad,
    };
    let (x, y) = angle_point(300.0);
    assert_rgba(inverted.color_at(x, y), [1.0, 0.0, 0.0, 1.0]);
    let (x, y) = angle_point(160.0);
    assert_rgba(inverted.color_at(x, y), [0.5, 0.0, 0.5, 1.0]);
    let (x, y) = angle_point(110.0);
    assert_rgba(inverted.color_at(x, y), [0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn colr_composite_modes_cover_porter_duff_and_blends() {
    use ttf_parser::colr::CompositeMode as M;
    let src = [0.5, 0.0, 0.0, 0.5];
    let dst = [0.0, 0.25, 0.0, 0.5];
    let check = |mode: M, expected: [f32; 4]| {
        assert_rgba(composite_layers(dst, src, mode), expected);
    };
    check(M::Clear, [0.0, 0.0, 0.0, 0.0]);
    check(M::Source, [0.5, 0.0, 0.0, 0.5]);
    check(M::Destination, [0.0, 0.25, 0.0, 0.5]);
    check(M::SourceOver, [0.5, 0.125, 0.0, 0.75]);
    check(M::DestinationOver, [0.25, 0.25, 0.0, 0.75]);
    check(M::SourceIn, [0.25, 0.0, 0.0, 0.25]);
    check(M::DestinationIn, [0.0, 0.125, 0.0, 0.25]);
    check(M::SourceOut, [0.25, 0.0, 0.0, 0.25]);
    check(M::DestinationOut, [0.0, 0.125, 0.0, 0.25]);
    check(M::SourceAtop, [0.25, 0.125, 0.0, 0.5]);
    check(M::DestinationAtop, [0.25, 0.125, 0.0, 0.5]);
    check(M::Xor, [0.25, 0.125, 0.0, 0.5]);
    check(M::Plus, [0.5, 0.25, 0.0, 1.0]);

    // Semi-transparent premultiplied blend math (W3C Compositing 1).
    check(M::Multiply, [0.25, 0.125, 0.0, 0.75]);
    check(M::Screen, [0.5, 0.25, 0.0, 0.75]);

    // Opaque blends match the W3C formulas exactly.
    let backdrop = [0.25, 0.5, 0.75, 1.0];
    let source = [0.8, 0.2, 0.6, 1.0];
    let blend = |mode: M, expected: [f32; 3]| {
        assert_rgba(
            composite_layers(backdrop, source, mode),
            [expected[0], expected[1], expected[2], 1.0],
        );
    };
    blend(M::Multiply, [0.2, 0.1, 0.45]);
    blend(M::Screen, [0.85, 0.6, 0.9]);
    blend(M::Darken, [0.25, 0.2, 0.6]);
    blend(M::Lighten, [0.8, 0.5, 0.75]);
    blend(M::ColorDodge, [1.0, 0.625, 1.0]);
    blend(M::ColorBurn, [0.0625, 0.0, 0.583333]);
    blend(M::HardLight, [0.7, 0.2, 0.8]);
    blend(M::Overlay, [0.4, 0.2, 0.8]);
    blend(M::SoftLight, [0.4, 0.35, 0.773205]);
    blend(M::Difference, [0.55, 0.3, 0.15]);
    blend(M::Exclusion, [0.65, 0.5, 0.45]);
    blend(M::Hue, [0.765833, 0.265833, 0.599167]);
    blend(M::Saturation, [0.2095, 0.5095, 0.8095]);
    blend(M::Color, [0.8285, 0.2285, 0.6285]);
    blend(M::Luminosity, [0.2215, 0.4715, 0.7215]);

    // Transparent source leaves the backdrop unchanged under blend modes.
    for mode in [
        M::Multiply,
        M::Screen,
        M::SoftLight,
        M::Hue,
        M::Saturation,
        M::Color,
        M::Luminosity,
    ] {
        assert_eq!(
            composite_layers(backdrop, [0.0; 4], mode),
            backdrop,
            "{mode:?} with zero-alpha source"
        );
    }
    // Blending over a transparent backdrop yields the source unchanged.
    for mode in [M::Multiply, M::Screen, M::SoftLight, M::Hue, M::Luminosity] {
        assert_rgba(composite_layers([0.0; 4], source, mode), source);
    }
}

#[test]
fn bidi_visual_order_reverses_rtl_runs_and_rtl_base_lines() {
    let line_from = |text: &str| -> Vec<Cell> {
        let mut line = vec![Cell::blank(); 16];
        for (cell, ch) in line.iter_mut().zip(text.chars()) {
            cell.ch = ch;
        }
        line
    };
    // Hebrew run inside LTR text reverses in place.
    let line = line_from("ab שלום cd");
    let starts: Vec<usize> = bidi_visual_order(&line, 11).iter().map(|u| u.0).collect();
    assert_eq!(starts, vec![0, 1, 2, 6, 5, 4, 3, 7, 8, 9, 10]);
    assert_eq!(bidi_visual_col(&line, 11, 3), 6);
    assert_eq!(bidi_visual_col(&line, 11, 0), 0);
    // RTL paragraph: the LTR run keeps its internal order (level 2) and
    // moves to the visual left, followed by the reversed Hebrew run.
    let line = line_from("שלום abc");
    let starts: Vec<usize> = bidi_visual_order(&line, 8).iter().map(|u| u.0).collect();
    assert_eq!(starts, vec![5, 6, 7, 4, 3, 2, 1, 0]);
    // Pure LTR is the identity.
    let line = line_from("plain text");
    let starts: Vec<usize> = bidi_visual_order(&line, 10).iter().map(|u| u.0).collect();
    assert_eq!(starts, (0..10).collect::<Vec<_>>());
    assert!(!line_needs_bidi(&line, 10));
    assert!(line_needs_bidi(&line_from("aשלום"), 5));
}

#[test]
fn bidi_explicit_embeddings_overrides_isolates_and_controls() {
    let mut term = Terminal::new(10, 2);
    // RLO ... PDF forces the LTR letters into reverse visual order.
    for ch in "a \u{202E}abc\u{202C} b".chars() {
        term.put_char(ch);
    }
    let line = term.line(0).expect("row 0");
    let order: Vec<usize> = bidi_visual_order(line, 7).iter().map(|u| u.0).collect();
    assert_eq!(order, vec![0, 1, 4, 3, 2, 5, 6]);
    assert_eq!(line[1].grapheme_tail(), &['\u{202E}']);
    assert_eq!(line[4].grapheme_tail(), &['\u{202C}']);

    // A leading control is kept as a cell prefix, survives printing the
    // first base scalar, and is applied to that scalar too.
    let mut term = Terminal::new(8, 2);
    for ch in "\u{202E}abc\u{202C} x".chars() {
        term.put_char(ch);
    }
    let line = term.line(0).expect("row 0");
    assert_eq!(line[0].bidi_prefix(), &['\u{202E}']);
    assert_eq!(line[0].ch, 'a');
    let order: Vec<usize> = bidi_visual_order(line, 5).iter().map(|u| u.0).collect();
    assert_eq!(order, vec![2, 1, 0, 3, 4]);

    // Isolate: the Hebrew run inside LRI/PDI reverses in place without
    // disturbing the surrounding LTR text.
    let mut term = Terminal::new(12, 2);
    for ch in "a \u{2067}שלום\u{2069} b".chars() {
        term.put_char(ch);
    }
    let line = term.line(0).expect("row 0");
    let order: Vec<usize> = bidi_visual_order(line, 8).iter().map(|u| u.0).collect();
    assert_eq!(order, vec![0, 1, 5, 4, 3, 2, 6, 7]);

    // RTL base line: brackets resolve to an odd level and mirror (UAX #9 L4).
    let mut term = Terminal::new(10, 2);
    for ch in "ש(abc)".chars() {
        term.put_char(ch);
    }
    let line = term.line(0).expect("row 0");
    let bidi = BidiLine::new(line, 6);
    assert!(bidi.has_rtl());
    let paren = line.iter().position(|cell| cell.ch == '(').expect("paren");
    assert!(bidi.is_rtl(paren));
    assert_eq!(
        unicode_bidi_mirroring::get_mirrored('('),
        Some(')'),
        "mirroring table must provide the opening bracket pair"
    );
    // Hidden controls must not leak into grapheme tails drawn as marks.
    assert!(is_grapheme_format_control('\u{202E}'));
    assert!(is_grapheme_format_control('\u{2069}'));
}

#[test]
fn bidi_visual_order_keeps_wide_units_intact() {
    let mut line = vec![Cell::blank(); 8];
    let style = line[0].style;
    line[0] = Cell::new('界', style, false);
    line[1] = Cell::new(' ', style, true);
    for (cell, ch) in line[2..].iter_mut().zip("שלום".chars()) {
        cell.ch = ch;
    }
    let order = bidi_visual_order(&line, 6);
    assert!(order.contains(&(0, 2)), "wide unit split: {order:?}");
    assert!(
        !order.iter().any(|u| u.0 == 1),
        "dummy became a unit: {order:?}"
    );
    // LTR base (the CJK char is first strong): wide unit stays at the
    // left edge; the first logical Hebrew char lands at visual col 5.
    assert_eq!(bidi_visual_col(&line, 6, 0), 0);
    assert_eq!(bidi_visual_col(&line, 6, 2), 5);
}

#[test]
fn rtl_line_renders_and_prefix_control_invalidates_row_cache() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let mut term = Terminal::new(6, 2);
    for ch in "abc".chars() {
        term.put_char(ch);
    }
    let (cell_w, cell_h) = renderer.cell_size();
    let width = cell_w * 6 + config::BORDER_PX * 2;
    let height = cell_h * 2 + config::BORDER_PX * 2;
    let mut first = vec![0u32; width * height];
    let _ = renderer.render(&term, &mut first, width, height, None, None, true);

    // Without touching any cell scalar, insert RLO as a leading prefix on
    // cell 0: the row becomes visually reversed, so its cache hash must
    // change and the RTL render path must repaint row 0.
    term.carriage_return();
    term.put_char('\u{202E}');
    assert_eq!(term.line(0).expect("row 0")[0].bidi_prefix(), &['\u{202E}']);
    assert_eq!(term.line(0).expect("row 0")[0].ch, 'a');
    let mut second = vec![0u32; width * height];
    let damage = renderer.render(&term, &mut second, width, height, None, None, true);
    assert!(
        damage
            .iter()
            .any(|&(y0, _)| y0 < config::BORDER_PX + cell_h),
        "prefix-only bidi change must damage row 0: {damage:?}"
    );
    assert_ne!(first, second, "RTL reordering should change the row pixels");
}

#[test]
fn shaped_bitmap_horizontal_scaling_stays_inside_run_bounds() {
    let glyph = GlyphBitmap {
        xmin: 0,
        ymin: 0,
        advance_width: 4.0,
        width: 4,
        height: 3,
        bitmap: vec![255; 12],
    };
    let mut pixels = vec![0_u32; 12 * 5];
    draw_bitmap_scaled_x(
        &mut pixels,
        12,
        5,
        2,
        1,
        &glyph,
        ScaledGlyphDrawStyle {
            draw: GlyphDrawStyle {
                color: Rgb::new(240, 240, 240),
                italic: false,
                clip_left: 4,
                clip_right: 9,
                clip_top: 1,
                clip_bottom: 4,
            },
            x_scale: 1.5,
        },
    );
    for (index, pixel) in pixels.iter().enumerate() {
        if *pixel != 0 {
            let x = index % 12;
            let y = index / 12;
            assert!((4..9).contains(&x));
            assert!((1..4).contains(&y));
        }
    }
    assert!(pixels.iter().any(|pixel| *pixel != 0));
}

#[test]
fn shaped_glyph_origin_applies_font_offsets_and_shared_baseline() {
    let glyph = GlyphBitmap {
        xmin: -1,
        ymin: -3,
        advance_width: 8.0,
        width: 5,
        height: 7,
        bitmap: vec![255; 35],
    };
    let origin = shaped_glyph_origin(
        GlyphBounds {
            x: 10,
            y: 5,
            width: 16,
            height: 20,
        },
        17.0,
        0.01,
        1.0,
        5.0,
        ShapedGlyph {
            glyph_id: 12,
            x_advance: 500,
            x_offset: 50,
            y_offset: 100,
        },
        &glyph,
    );
    assert_eq!(origin, Some((15, 12)));
}

#[test]
fn shaped_glyph_origin_rejects_non_finite_positions() {
    let glyph = GlyphBitmap {
        xmin: 0,
        ymin: 0,
        advance_width: 8.0,
        width: 4,
        height: 4,
        bitmap: vec![255; 16],
    };
    assert_eq!(
        shaped_glyph_origin(
            GlyphBounds {
                x: 0,
                y: 0,
                width: 8,
                height: 16
            },
            10.0,
            f32::NAN,
            1.0,
            0.0,
            ShapedGlyph {
                glyph_id: 1,
                x_advance: 1,
                x_offset: 0,
                y_offset: 0
            },
            &glyph,
        ),
        None,
    );
}

#[test]
fn shaped_cluster_limits_are_derived_from_the_fixed_cell_grapheme_budget() {
    assert_eq!(MAX_SHAPED_CLUSTER_BYTES, 36);
    assert_eq!(MAX_SHAPED_GLYPHS_PER_CLUSTER, 32);
    assert_eq!(MAX_SHAPED_RUN_BYTES, 64);
    assert_eq!(MAX_SHAPED_GLYPHS_PER_RUN, 64);
    assert_eq!(MAX_SHAPED_CACHE_ENTRIES, 512);
}

#[test]
fn emoji_candidate_detection_respects_text_presentation_selector() {
    assert!(is_color_emoji_candidate('🔥', &[]));
    assert!(is_color_emoji_candidate('❤', &['\u{fe0f}']));
    assert!(!is_color_emoji_candidate('❤', &['\u{fe0e}']));
    assert!(is_color_emoji_candidate('7', &['\u{fe0f}', '\u{20e3}']));
    assert!(is_color_emoji_candidate('#', &['\u{20e3}']));
    assert!(!is_color_emoji_candidate('A', &[]));
}

#[test]
fn color_emoji_font_metrics_are_restricted_to_open_type_units_per_em_range() {
    assert!(
        (config::MIN_COLOR_EMOJI_UNITS_PER_EM..=config::MAX_COLOR_EMOJI_UNITS_PER_EM)
            .contains(&2048)
    );
    assert!(!valid_color_emoji_units_per_em(0));
    assert!(!valid_color_emoji_units_per_em(15));
    assert!(valid_color_emoji_units_per_em(16));
    assert!(valid_color_emoji_units_per_em(16_384));
}

#[test]
fn arch_noto_color_emoji_path_is_a_default_candidate() {
    assert!(
        config::COLOR_EMOJI_FONT_CANDIDATES.contains(&"/usr/share/fonts/noto/NotoColorEmoji.ttf")
    );
    assert!(config::MAX_COLOR_EMOJI_FONTS >= config::COLOR_EMOJI_FONT_CANDIDATES.len());
}

#[test]
fn color_glyph_conversion_rejects_malformed_or_oversized_images() {
    let malformed = SwashImage {
        source: SwashSource::ColorBitmap(StrikeWith::BestFit),
        content: SwashContent::Color,
        placement: swash::zeno::Placement {
            left: 0,
            top: 8,
            width: 2,
            height: 2,
        },
        data: vec![255; 15],
    };
    assert!(color_glyph_bitmap_from_image(malformed).is_none());

    let oversized = SwashImage {
        source: SwashSource::ColorBitmap(StrikeWith::BestFit),
        content: SwashContent::Color,
        placement: swash::zeno::Placement {
            left: 0,
            top: 8,
            width: (config::MAX_COLOR_GLYPH_DIMENSION + 1) as u32,
            height: 1,
        },
        data: vec![0; (config::MAX_COLOR_GLYPH_DIMENSION + 1) * 4],
    };
    assert!(color_glyph_bitmap_from_image(oversized).is_none());
}

#[test]
fn color_glyph_conversion_tracks_source_alpha_representation() {
    let bitmap = SwashImage {
        source: SwashSource::ColorBitmap(StrikeWith::BestFit),
        content: SwashContent::Color,
        placement: swash::zeno::Placement {
            left: -1,
            top: 9,
            width: 1,
            height: 1,
        },
        data: vec![255, 0, 0, 128],
    };
    let bitmap = color_glyph_bitmap_from_image(bitmap).expect("valid color bitmap");
    assert!(!bitmap.premultiplied);
    assert_eq!(
        (bitmap.left, bitmap.top, bitmap.width, bitmap.height),
        (-1, 9, 1, 1)
    );

    let outline = SwashImage {
        source: SwashSource::ColorOutline(0),
        content: SwashContent::Color,
        placement: swash::zeno::Placement {
            left: 0,
            top: 8,
            width: 1,
            height: 1,
        },
        data: vec![128, 0, 0, 128],
    };
    let outline = color_glyph_bitmap_from_image(outline).expect("valid color outline");
    assert!(outline.premultiplied);
}

#[test]
fn color_alpha_composition_handles_straight_and_premultiplied_pixels() {
    let background = Rgb::new(0, 0, 255).packed();
    let straight = blend_color_rgba(background, [255, 0, 0, 128], false, 255);
    let premultiplied = blend_color_rgba(background, [128, 0, 0, 128], true, 255);
    assert_eq!(straight, premultiplied);
    assert_eq!(straight, Rgb::new(128, 0, 127).packed());
    assert_eq!(
        blend_color_rgba(background, [255, 0, 0, 255], false, 0),
        background
    );
}

#[test]
fn color_emoji_rasterization_uses_installed_optional_font_when_available() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    if renderer.color_emoji_fonts.is_empty() {
        return;
    }
    let text = "🔥";
    let Some((_, glyphs)) = renderer.shape_color_emoji(text) else {
        return;
    };
    assert!(!glyphs.is_empty());
    let (cell_width, cell_height) = renderer.cell_size();
    let span = cell_width.saturating_mul(2);
    let mut pixels = vec![0_u32; span.saturating_mul(cell_height)];
    let rendered = renderer.draw_color_emoji_cluster(
        text,
        ColorEmojiRenderTarget {
            bounds: GlyphBounds {
                x: 0,
                y: 0,
                width: span,
                height: cell_height,
            },
            pixels: &mut pixels,
            width: span,
            height: cell_height,
            opacity: 255,
        },
    );
    assert!(
        rendered,
        "the optional color emoji font should rasterize the fire glyph"
    );
    let colors: std::collections::HashSet<u32> =
        pixels.iter().copied().filter(|pixel| *pixel != 0).collect();
    assert!(
        colors.len() > 1,
        "a color emoji should preserve multiple colors"
    );
}

#[test]
fn font_size_is_rounded_and_clamped() {
    assert_eq!(normalize_font_size(14.4), Some(14.0));
    assert_eq!(normalize_font_size(7.0), Some(config::MIN_FONT_SIZE));
    assert_eq!(normalize_font_size(99.0), Some(config::MAX_FONT_SIZE));
    assert_eq!(normalize_font_size(f32::NAN), None);
    assert_eq!(normalize_font_size(f32::INFINITY), None);
}

// NEW TEST: blend() does not overflow with maximum alpha and channel values
#[test]
fn blend_does_not_overflow_u16_range() {
    // Old code: 255*255 + 255*255 = 130050 > u16::MAX (65535)
    // This would have produced incorrect results with u16 arithmetic.
    let dst = Rgb::new(255, 255, 255).packed();
    let src = Rgb::new(255, 255, 255);
    let result = blend(dst, src, 255);
    assert_eq!(result, Rgb::new(255, 255, 255).packed());

    let dst = Rgb::new(0, 0, 0).packed();
    let src = Rgb::new(255, 255, 255);
    let result = blend(dst, src, 255);
    assert_eq!(result, Rgb::new(255, 255, 255).packed());

    let dst = Rgb::new(128, 64, 32).packed();
    let src = Rgb::new(200, 100, 50);
    let result = blend(dst, src, 128);
    // Verify no wraparound: result channels should be between min and max of inputs
    let r = (result >> 16) & 0xff;
    let g = (result >> 8) & 0xff;
    let b = result & 0xff;
    assert!(
        (128..=200).contains(&r),
        "r={r} should be between 128 and 200"
    );
    assert!(
        (64..=100).contains(&g),
        "g={g} should be between 64 and 100"
    );
    assert!((32..=50).contains(&b), "b={b} should be between 32 and 50");
}

// NEW TEST: blend with alpha=0 returns destination unchanged
#[test]
fn blend_zero_alpha_returns_destination() {
    let dst = Rgb::new(10, 20, 30).packed();
    let src = Rgb::new(200, 100, 50);
    assert_eq!(blend(dst, src, 0), dst);
}

// NEW TEST: blend with alpha=255 returns source color
#[test]
fn blend_full_alpha_returns_source() {
    let dst = Rgb::new(10, 20, 30).packed();
    let src = Rgb::new(200, 100, 50);
    assert_eq!(blend(dst, src, 255), src.packed());
}
#[test]
fn cjk_locale_mapping_accepts_posix_underscore_and_bcp47_hyphen() {
    assert_eq!(cjk_collection_index_for_locale("ja_JP.UTF-8"), 0);
    assert_eq!(cjk_collection_index_for_locale("ja-JP"), 0);
    assert_eq!(cjk_collection_index_for_locale("ko_KR.UTF-8"), 1);
    assert_eq!(cjk_collection_index_for_locale("zh_HK.UTF-8"), 4);
    assert_eq!(cjk_collection_index_for_locale("zh_Hant_TW.UTF-8"), 3);
    assert_eq!(cjk_collection_index_for_locale("zh_Hans_CN.UTF-8"), 2);
    assert_eq!(cjk_collection_index_for_locale("ja_JP.eucJP@modifier"), 0);
    assert_eq!(cjk_collection_index_from_region("ja_JP"), Some(0));
    assert_eq!(cjk_collection_index_from_region("zh_TW"), Some(3));
}
#[test]
fn decoration_thickness_scales_with_cell_height() {
    assert_eq!(line_thickness(12), 1);
    assert_eq!(line_thickness(20), 1);
    assert_eq!(line_thickness(32), 2);
    assert_eq!(line_thickness(64), 4);
    assert_eq!(bold_offset(5), 1);
    assert_eq!(bold_offset(9), 1);
    assert_eq!(bold_offset(19), 2);
}

#[test]
fn thick_underline_stays_inside_its_cell_at_large_sizes() {
    let color = Rgb::new(1, 2, 3);
    let (w, h) = (40, 64);
    let mut pixels = vec![0_u32; w * h];
    draw_underline(
        &mut pixels,
        w,
        h,
        GlyphBounds {
            x: 0,
            y: 0,
            width: 19,
            height: 64,
        },
        color,
        UnderlineStyle::Single,
    );
    let rows: Vec<usize> = (0..h)
        .filter(|row| pixels[row * w..(row + 1) * w].contains(&color.packed()))
        .collect();
    assert_eq!(rows.len(), line_thickness(64));
    assert!(rows.iter().all(|row| *row < 64));
    assert_eq!(*rows.last().unwrap(), 62);
}

#[test]
fn tracked_glyph_origin_keeps_bearing_unscaled_but_spreads_pen() {
    let glyph = GlyphBitmap {
        xmin: 2,
        ymin: 0,
        advance_width: 8.0,
        width: 6,
        height: 10,
        bitmap: vec![255; 60],
    };
    let position = ShapedGlyph {
        glyph_id: 1,
        x_advance: 0,
        x_offset: 0,
        y_offset: 0,
    };
    let bounds = GlyphBounds {
        x: 10,
        y: 0,
        width: 18,
        height: 20,
    };
    let (x, _) = tracked_glyph_origin(bounds, 14.0, 1.0, 1.1, 9.0, position, &glyph).unwrap();
    // 10 (cell) + 9 (pen) + 2 (native bearing); the bearing is not x1.1.
    assert_eq!(x, 21);
}

#[test]
fn box_stroke_weight_scales_with_cell_width() {
    let color = Rgb::new(9, 9, 9);
    let count = |cell_w: usize| {
        let h = cell_w * 2;
        let mut pixels = vec![0_u32; cell_w * h];
        assert!(render_special_glyph(
            '│',
            &mut pixels,
            cell_w,
            h,
            GlyphBounds {
                x: 0,
                y: 0,
                width: cell_w,
                height: h
            },
            color,
        ));
        pixels.iter().filter(|p| **p == color.packed()).count() / h
    };
    assert_eq!(count(9), 1);
    assert!(count(19) >= 2);
}

#[test]
fn unchanged_rows_are_served_from_cache_and_mutations_invalidate() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let mut term = Terminal::new(10, 3);
    for ch in "hello".chars() {
        term.put_char(ch);
    }
    let (cell_w, cell_h) = renderer.cell_size();
    let width = cell_w * 10 + config::BORDER_PX * 2;
    let height = cell_h * 3 + config::BORDER_PX * 2;
    let mut first = vec![0u32; width * height];
    let damage1 = renderer.render(&term, &mut first, width, height, None, None, true);
    assert!(renderer.row_hashes.iter().any(|hash| hash.is_some()));
    // First frame: background + every row damaged (full repaint).
    assert!(
        damage1.contains(&(0, height)),
        "first frame must damage all: {damage1:?}"
    );

    // Second frame with no changes: served from cache, identical pixels,
    // and only the cursor cell's band is damaged.
    let mut second = vec![0u32; width * height];
    let damage2 = renderer.render(&term, &mut second, width, height, None, None, true);
    assert_eq!(first, second);
    assert!(
        damage2.len() <= 1,
        "unchanged frame should damage at most the cursor band: {damage2:?}"
    );

    // Mutating row 0 re-renders it; untouched rows stay identical.
    term.put_char('X');
    let mut third = vec![0u32; width * height];
    let damage3 = renderer.render(&term, &mut third, width, height, None, None, true);
    assert_ne!(first, third);
    assert!(
        damage3
            .iter()
            .any(|&(y0, _)| y0 < config::BORDER_PX + cell_h),
        "mutated row 0 must be in damage bands: {damage3:?}"
    );
    let row0_start = config::BORDER_PX * width;
    let row2_start = (config::BORDER_PX + cell_h * 2) * width;
    assert_ne!(
        &first[row0_start..row0_start + width],
        &third[row0_start..row0_start + width]
    );
    assert_eq!(
        &first[row2_start..row2_start + width],
        &third[row2_start..row2_start + width]
    );
}

#[test]
fn cursor_move_damages_previous_cursor_row() {
    // Regression: the damage list only covered the cursor's new row, so
    // damage-uploading backends (X11 shm / Wayland) left a ghost block
    // on the old row after a cursor-addressing move (e.g. ESC[6;1H).
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let mut term = Terminal::new(10, 8);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"hello");
    let (cell_w, cell_h) = renderer.cell_size();
    let width = cell_w * 10 + config::BORDER_PX * 2;
    let height = cell_h * 8 + config::BORDER_PX * 2;
    let mut frame = vec![0u32; width * height];
    let _ = renderer.render(&term, &mut frame, width, height, None, None, true);
    let old_row_band_y = config::BORDER_PX; // cursor starts on row 0
                                            // Move cursor to row 5 (1-based 6), column 0; no text changes.
    parser.advance(&mut term, b"\x1b[6;1H");
    let damage = renderer.render(&term, &mut frame, width, height, None, None, true);
    let new_band_y = config::BORDER_PX + cell_h * 5;
    let covers = |y: usize| damage.iter().any(|&(a, b)| a <= y && y < b);
    assert!(
        covers(new_band_y),
        "new cursor row must be damaged: {damage:?}"
    );
    assert!(
        covers(old_row_band_y),
        "previous cursor row must be damaged (ghost cursor): {damage:?}"
    );
}

#[test]
fn sixel_removal_damages_previous_span() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let mut term = Terminal::new(10, 4);
    let (cell_w, cell_h) = renderer.cell_size();
    let width = cell_w * 10 + config::BORDER_PX * 2;
    let height = cell_h * 4 + config::BORDER_PX * 2;
    let mut frame = vec![0u32; width * height];
    term.place_sixel(crate::terminal::SixelImage {
        col: 0,
        row: 1,
        width: 8,
        height: 8,
        pixels: vec![[255, 0, 0, 255]; 64],
    });
    let _ = renderer.render(&term, &mut frame, width, height, None, None, true);
    // Remove the image (e.g. screen clear / scroll): span must re-damage.
    let mut term2 = Terminal::new(10, 4);
    let _ = &mut term2;
    // Terminal has no public image-removal; emulate via reset.
    term.reset();
    let damage = renderer.render(&term, &mut frame, width, height, None, None, true);
    let span_y = config::BORDER_PX + cell_h;
    assert!(
        damage.iter().any(|&(a, b)| a <= span_y && span_y < b),
        "previous sixel span must be damaged: {damage:?}"
    );
}

#[test]
fn surface_resize_damages_full_frame_including_slack() {
    // Regression: border/slack pixels outside the grid are not covered
    // by row bands; damage-only presenters (X11 shm_put_image, Wayland)
    // left them black - visible top/bottom black bars. Both growing
    // and shrinking the surface must damage the full height and fill
    // every slack pixel with the frame background.
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let term = Terminal::new(10, 3);
    let (cell_w, cell_h) = renderer.cell_size();
    let border = config::BORDER_PX;
    let bg = renderer.frame_background().packed();

    let check_frame = |pixels: &[u32], width: usize, height: usize| {
        // Top border, bottom slack, and right slack all carry the fill.
        assert!(pixels[..width].iter().all(|&px| px == bg), "top band");
        let bottom = height - 1;
        assert!(
            pixels[bottom * width..(bottom + 1) * width]
                .iter()
                .all(|&px| px == bg),
            "bottom band"
        );
        let right = border + cell_w * 10;
        assert!(
            (0..height).all(|y| (right..width).all(|x| pixels[y * width + x] == bg)),
            "right slack"
        );
    };

    // 1) Initial frame at a slack size (window does not divide evenly).
    let (w1, h1) = (cell_w * 10 + border * 2 + 7, cell_h * 3 + border * 2 + 11);
    let mut frame1 = vec![0u32; w1 * h1];
    let damage1 = renderer.render(&term, &mut frame1, w1, h1, None, None, true);
    assert!(damage1.contains(&(0, h1)), "first frame: {damage1:?}");
    check_frame(&frame1, w1, h1);

    // 2) Grow: newly exposed slack must be fully damaged and filled.
    let (w2, h2) = (w1 + 7, h1 + 11);
    let mut frame2 = vec![0u32; w2 * h2];
    let damage2 = renderer.render(&term, &mut frame2, w2, h2, None, None, true);
    assert!(
        damage2.contains(&(0, h2)),
        "grow must damage full height: {damage2:?}"
    );
    check_frame(&frame2, w2, h2);

    // 3) Shrink below the original size: still full damage, no stale
    //    bands from the larger geometry leak into the smaller frame.
    let (w3, h3) = (cell_w * 10 + border * 2, cell_h * 3 + border * 2);
    let mut frame3 = vec![0u32; w3 * h3];
    let damage3 = renderer.render(&term, &mut frame3, w3, h3, None, None, true);
    assert!(
        damage3.contains(&(0, h3)),
        "shrink must damage full height: {damage3:?}"
    );
    assert!(
        damage3.iter().all(|&(_, b)| b <= h3),
        "bands must fit the shrunk surface: {damage3:?}"
    );
    check_frame(&frame3, w3, h3);
}

#[test]
fn force_full_damage_after_expose_reuploads_everything() {
    // Regression (rwm refresh -> dark surface): after the WM/compositor
    // re-exposes the window, an unchanged frame must still upload the
    // full height, or damage-tracking compositors keep showing the
    // discarded (black) region.
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let term = Terminal::new(10, 3);
    let (cell_w, cell_h) = renderer.cell_size();
    let border = config::BORDER_PX;
    let (width, height) = (cell_w * 10 + border * 2, cell_h * 3 + border * 2);
    let mut frame = vec![0u32; width * height];
    let _ = renderer.render(&term, &mut frame, width, height, None, None, true);
    // Unchanged frame: damage is at most the cursor band.
    let steady = renderer.render(&term, &mut frame, width, height, None, None, true);
    assert!(
        steady.len() <= 1,
        "steady frame should damage at most cursor: {steady:?}"
    );
    // Expose (uncover/restack): next frame must re-upload everything.
    renderer.force_full_damage();
    let exposed = renderer.render(&term, &mut frame, width, height, None, None, true);
    assert!(
        exposed.contains(&(0, height)),
        "post-expose frame must damage full height: {exposed:?}"
    );
    // And it settles back to steady-state damage afterwards.
    let after = renderer.render(&term, &mut frame, width, height, None, None, true);
    assert!(
        after.len() <= 1,
        "frame after expose should settle: {after:?}"
    );
}

#[test]
fn renderer_scale_factor_preserves_logical_font_and_scales_cells_and_border() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let logical = renderer.font_size();
    let (base_w, base_h) = renderer.cell_size();
    let base_border = renderer.border_px();
    assert_eq!(base_border, config::BORDER_PX);
    assert_eq!(renderer.scale(), 1.0);

    assert!(renderer.set_scale(2.0).unwrap());
    assert_eq!(renderer.font_size(), logical);
    assert_eq!(renderer.scale(), 2.0);
    assert_eq!(renderer.border_px(), config::BORDER_PX * 2);
    let (w2, h2) = renderer.cell_size();
    assert!(
        w2 >= base_w * 2 - 1 && w2 <= base_w * 2 + 3,
        "scaled cell width {w2} vs base {base_w}"
    );
    assert!(
        h2 >= base_h * 2 - 1 && h2 <= base_h * 2 + 3,
        "scaled cell height {h2} vs base {base_h}"
    );
    // Fractional scale rounds the border and reloads a distinct raster size.
    assert!(renderer.set_scale(1.5).unwrap());
    assert_eq!(
        renderer.border_px(),
        (config::BORDER_PX as f64 * 1.5).round() as usize
    );
    assert!(!renderer.set_scale(1.5).unwrap());
    assert!(!renderer.set_scale(f64::NAN).unwrap());
    assert!(!renderer.set_scale(f64::INFINITY).unwrap());
    assert!(!renderer.set_scale(0.0).unwrap());
    // Invalid scale updates leave the previous valid scale untouched.
    assert_eq!(renderer.scale(), 1.5);

    // Restoring scale 1.0 returns to the original cell metrics.
    assert!(renderer.set_scale(1.0).unwrap());
    assert_eq!(renderer.cell_size(), (base_w, base_h));
    assert_eq!(renderer.border_px(), config::BORDER_PX);
    assert_eq!(normalize_scale(1e9), Some(8.0));
    assert_eq!(normalize_scale(-1.0), None);
}

#[test]
fn glyph_cache_clock_gives_touched_entries_a_second_chance() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    renderer.glyph_cache.clear();
    renderer.glyph_cache_order.clear();
    renderer.glyph_cache_referenced.clear();
    renderer.glyph_cache_bytes = 0;
    let scalar = |i: u32| char::from_u32(0x10000 + i).expect("scalar");
    for i in 0..MAX_GLYPH_CACHE_ENTRIES as u32 {
        let key = GlyphCacheKey::Scalar(scalar(i));
        renderer.glyph_cache.insert(
            key,
            GlyphBitmap {
                xmin: 0,
                ymin: 0,
                advance_width: 0.0,
                width: 0,
                height: 0,
                bitmap: Vec::new(),
            },
        );
        renderer.glyph_cache_order.push_back(key);
    }
    // Touch the two oldest entries through the normal hit path.
    let _ = renderer.glyph(scalar(0));
    let _ = renderer.glyph(scalar(1));
    // Inserting a new glyph at capacity must evict untouched entries,
    // not the touched head of the queue (CLOCK second chance).
    let _ = renderer.glyph(scalar(0x1_0000));
    assert!(
        renderer
            .glyph_cache
            .contains_key(&GlyphCacheKey::Scalar(scalar(0))),
        "touched entry must survive the sweep"
    );
    assert!(
        renderer
            .glyph_cache
            .contains_key(&GlyphCacheKey::Scalar(scalar(1))),
        "touched entry must survive the sweep"
    );
    assert!(
        !renderer
            .glyph_cache
            .contains_key(&GlyphCacheKey::Scalar(scalar(2))),
        "oldest untouched entry must be evicted"
    );
    assert!(renderer.glyph_cache.len() <= MAX_GLYPH_CACHE_ENTRIES);
}

#[test]
fn renders_at_max_font_size_and_max_scale() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    assert!(renderer
        .set_font_size(config::MAX_FONT_SIZE)
        .expect("set size"));
    assert!(renderer.set_scale(8.0).expect("set scale"));
    let mut term = Terminal::new(10, 3);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(
        &mut term,
        b"Big \xe4\xb8\x96\xe7\x95\x8c text\r\nsecond line",
    );
    let (cell_w, cell_h) = renderer.cell_size();
    let border = renderer.border_px();
    let (width, height) = (cell_w * 10 + border * 2, cell_h * 3 + border * 2);
    let mut pixels = vec![0u32; width * height];
    let damage = renderer.render(&term, &mut pixels, width, height, None, None, true);
    assert!(damage.contains(&(0, height)), "damage: {damage:?}");
    let bg = renderer.frame_background().packed();
    assert!(
        pixels.iter().any(|&px| px != bg),
        "large-font frame must contain drawn glyphs"
    );
}

/// Render throughput smoke benchmark (not run in the default pass):
/// renders alternating full frames at a typical 80x24 size and reports
/// frames/s. CI's bench job runs it in release mode.
#[test]
#[ignore = "render throughput benchmark; run with --ignored --nocapture"]
fn render_throughput_smoke() {
    use std::time::{Duration, Instant};
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let mut term = Terminal::new(80, 24);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(
        &mut term,
        b"the quick brown fox jumps over the lazy dog 0123456789\r\n"
            .repeat(24)
            .as_slice(),
    );
    let (cell_w, cell_h) = renderer.cell_size();
    let border = renderer.border_px();
    let (width, height) = (cell_w * 80 + border * 2, cell_h * 24 + border * 2);
    let mut pixels = vec![0u32; width * height];
    let frames = 60;
    let start = Instant::now();
    for i in 0..frames {
        // Alternate a cell each frame so row caches cannot skip all work.
        let seq = format!(
            "\x1b[{};{}H{}",
            1 + (i % 24),
            1 + (i % 80),
            (b'a' + (i % 26) as u8) as char
        );
        parser.advance(&mut term, seq.as_bytes());
        let _ = renderer.render(&term, &mut pixels, width, height, None, None, true);
    }
    let elapsed = start.elapsed();
    eprintln!(
        "render throughput: {frames} frames of 80x24 in {elapsed:?} ({:.0} fps)",
        frames as f64 / elapsed.as_secs_f64()
    );
    assert!(
        elapsed < Duration::from_secs(30),
        "render throughput regression: {elapsed:?} for {frames} frames"
    );
}
