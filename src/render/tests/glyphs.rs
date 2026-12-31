use super::super::*;

#[test]
fn glyph_cache_fifo_eviction_removes_one_old_entry_not_the_whole_cache() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    for index in 0..MAX_GLYPH_CACHE_ENTRIES {
        let ch = char::from_u32(0x1000 + index as u32).expect("valid test scalar");
        let key = GlyphCacheKey::Scalar(ch);
        renderer.glyph_cache.insert(
            key,
            GlyphBitmap {
                xmin: 0,
                ymin: 0,
                advance_width: 1.0,
                width: 1,
                height: 1,
                bitmap: vec![255],
            },
        );
        renderer.glyph_cache_order.push_back(key);
        renderer.glyph_cache_bytes = renderer.glyph_cache_bytes.saturating_add(1);
    }
    let oldest = GlyphCacheKey::Scalar(char::from_u32(0x1000).unwrap());
    let newest = GlyphCacheKey::Scalar(
        char::from_u32(0x1000 + (MAX_GLYPH_CACHE_ENTRIES - 1) as u32).unwrap(),
    );
    renderer.make_glyph_cache_room(1);
    assert!(!renderer.glyph_cache.contains_key(&oldest));
    assert!(renderer.glyph_cache.contains_key(&newest));
    assert_eq!(renderer.glyph_cache.len(), MAX_GLYPH_CACHE_ENTRIES - 1);
    assert_eq!(renderer.glyph_cache_bytes, MAX_GLYPH_CACHE_ENTRIES - 1);
}

#[test]
fn shaped_cache_fifo_eviction_preserves_recent_insertions() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    for index in 0..MAX_SHAPED_CACHE_ENTRIES {
        let key = format!("cache-entry-{index}");
        renderer.shaped_cache.insert(key.clone(), None);
        renderer.shaped_cache_order.push_back((false, key));
    }
    renderer.make_shaped_cache_room();
    assert!(!renderer.shaped_cache.contains_key("cache-entry-0"));
    assert!(renderer.shaped_cache.contains_key("cache-entry-511"));
    assert_eq!(renderer.shaped_cache.len(), MAX_SHAPED_CACHE_ENTRIES - 1);
}

#[test]
fn hinted_glyph_rasterizes_within_bounds() {
    let paths = find_fonts(None);
    if paths.is_empty() {
        return;
    }
    let Ok((fonts, _, _, _)) = load_fonts(&paths, config::FONT_SIZE) else {
        return;
    };
    let mut context = ScaleContext::new();
    let glyph = hinted_glyph(&mut context, &fonts[0].data, 'M', config::FONT_SIZE);
    assert!(glyph.width > 0 && glyph.height > 0);
    assert_eq!(glyph.bitmap.len(), glyph.width.saturating_mul(glyph.height));
    assert!(glyph.advance_width.is_finite() && glyph.advance_width > 0.0);
}

#[test]
fn hinted_glyph_space_is_blank_with_advance() {
    // Space has no outline: swash yields no mask, so the result must be a
    // blank bitmap carrying the space advance (previously produced by the
    // fontdue fallback raster).
    let paths = find_fonts(None);
    if paths.is_empty() {
        return;
    }
    let Ok((fonts, _, _, _)) = load_fonts(&paths, config::FONT_SIZE) else {
        return;
    };
    let mut context = ScaleContext::new();
    let glyph = hinted_glyph(&mut context, &fonts[0].data, ' ', config::FONT_SIZE);
    assert_eq!(glyph.width, 0);
    assert_eq!(glyph.height, 0);
    assert!(glyph.bitmap.is_empty());
    assert!(glyph.advance_width.is_finite() && glyph.advance_width > 0.0);
}

#[test]
fn synthesized_notdef_is_a_visible_box_with_advance() {
    let glyph = synthesized_notdef(8.0, 14.0);
    assert!(glyph.width >= 2 && glyph.height >= 2);
    assert_eq!(glyph.bitmap.len(), glyph.width * glyph.height);
    assert_eq!(glyph.advance_width, 8.0);
    // Hollow box: corners covered, center empty.
    assert_eq!(glyph.bitmap[0], 255);
    let center = (glyph.height / 2) * glyph.width + glyph.width / 2;
    assert_eq!(glyph.bitmap[center], 0);
}

#[test]
fn missing_scalar_renders_visible_notdef_not_blank() {
    // A scalar absent from the primary font maps to glyph 0; if that
    // cannot be rasterized either, the substitute must still be visible
    // rather than silently blank.
    let paths = find_fonts(None);
    if paths.is_empty() {
        return;
    }
    let Ok((fonts, _, _, _)) = load_fonts(&paths, config::FONT_SIZE) else {
        return;
    };
    let mut context = ScaleContext::new();
    // U+10FFFE (unassigned plane-16 codepoint) is absent from any font.
    let glyph = hinted_glyph(
        &mut context,
        &fonts[0].data,
        '\u{10FFFE}',
        config::FONT_SIZE,
    );
    assert!(
        glyph.width > 0 && glyph.height > 0 && !glyph.bitmap.is_empty(),
        "missing scalar must render a visible substitute"
    );
}

#[test]
fn parse_face_rejects_crafted_ttc_header_without_panicking() {
    // Regression (found by the colr fuzzer): a crafted TTC header trips a
    // ttf-parser debug_assert in Face::parse. Parsing must yield None,
    // not propagate the panic into the render loop.
    assert!(parse_face(b"ttcfoOTTOTTO").is_none());
    assert!(parse_face(b"").is_none());
    assert!(parse_face(b"not a font at all").is_none());
}

#[test]
fn glyph_cache_bitmap_budget_is_bounded() {
    assert_eq!(MAX_GLYPH_CACHE_ENTRIES, 4_096);
    assert_eq!(MAX_GLYPH_CACHE_BYTES, 8 * 1024 * 1024);
    assert_eq!(MAX_GLYPH_BITMAP_DIMENSION, 128);
    const { assert!(MAX_GLYPH_CACHE_BYTES >= MAX_GLYPH_BITMAP_DIMENSION * MAX_GLYPH_BITMAP_DIMENSION) }
}

#[test]
fn cjk_region_names_select_expected_noto_collection_faces() {
    assert_eq!(cjk_collection_index_from_region("jp"), Some(0));
    assert_eq!(cjk_collection_index_from_region("kr"), Some(1));
    assert_eq!(cjk_collection_index_from_region("sc"), Some(2));
    assert_eq!(cjk_collection_index_from_region("tc"), Some(3));
    assert_eq!(cjk_collection_index_from_region("hk"), Some(4));
    assert_eq!(cjk_collection_index_from_region("unknown"), None);
}

#[test]
fn cjk_locale_mapping_handles_language_and_region_tags() {
    assert_eq!(cjk_collection_index_for_locale("ja_JP.UTF-8"), 0);
    assert_eq!(cjk_collection_index_for_locale("ko-KR"), 1);
    assert_eq!(cjk_collection_index_for_locale("zh_CN.UTF-8"), 2);
    assert_eq!(cjk_collection_index_for_locale("zh_TW.UTF-8"), 3);
    assert_eq!(cjk_collection_index_for_locale("zh_HK.UTF-8"), 4);
    assert_eq!(cjk_collection_index_for_locale("en_US.UTF-8"), 2);
}

#[test]
fn cjk_font_advance_is_scaled_to_the_terminal_cell_span() {
    assert!((cjk_cell_x_scale(18, 14.0) - (18.0 / 14.0)).abs() < 0.001);
    assert_eq!(cjk_cell_x_scale(18, 0.0), 1.0);
    assert_eq!(cjk_cell_x_scale(18, f32::NAN), 1.0);
    assert_eq!(cjk_cell_x_scale(18, 100.0), 0.5);
    assert_eq!(cjk_cell_x_scale(18, 1.0), 2.0);
}

#[test]
fn scaled_cjk_glyph_origin_scales_the_side_bearing() {
    let glyph = GlyphBitmap {
        xmin: 1,
        ymin: 0,
        advance_width: 14.0,
        width: 12,
        height: 12,
        bitmap: vec![255; 144],
    };
    assert_eq!(glyph_origin_x_scaled(10, 18, &glyph, 1.25), 11);
}

#[test]
fn cjk_scalar_classifier_covers_han_kana_hangul_and_compatibility_forms() {
    for ch in ['漢', 'あ', 'カ', '한', 'ㄱ', '，', 'Ａ', '𠀀', '𪛖', '𱍐'] {
        assert!(is_cjk_scalar(ch), "{ch:?} should use the CJK fallback");
    }
    for ch in ['A', 'é', '🙂', '\u{e0b0}'] {
        assert!(!is_cjk_scalar(ch), "{ch:?} should not use the CJK fallback");
    }
}

#[test]
fn arch_noto_cjk_font_path_is_a_default_candidate() {
    assert!(config::CJK_FONT_CANDIDATES
        .iter()
        .any(|path| { path == &"/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc" }));
    const { assert!(config::MAX_CJK_FONT_BYTES >= 32 * 1024 * 1024) }
    assert!(config::SOURCE_HAN_CJK_FONT_CANDIDATES[2]
        .iter()
        .any(|path| path.ends_with("SourceHanSansCN-Regular.otf")));
    assert!(config::CJK_FONT_CANDIDATES
        .iter()
        .any(|path| path.ends_with("wqy-microhei.ttc")));
}

#[test]
fn cjk_font_rasterizes_a_han_glyph_when_optional_font_is_installed() {
    let paths = find_cjk_font_paths(2);
    if paths.is_empty() {
        return;
    }
    let Some(cjk) = load_cjk_font(&paths, 2) else {
        panic!("an installed Noto CJK font should load a supported collection face");
    };
    let (glyph_id, advance_width) = {
        let face = rustybuzz::Face::from_slice(cjk.data.as_ref(), cjk.collection_index)
            .expect("validated CJK face should remain parseable");
        let glyph_id = face
            .glyph_index('漢')
            .expect("CJK font should contain Han glyph");
        let advance = face.glyph_hor_advance(glyph_id).unwrap_or(cjk.units_per_em);
        (
            glyph_id.0,
            f32::from(advance) * 14.0 / f32::from(cjk.units_per_em),
        )
    };
    let mut context = ScaleContext::new();
    let mut scaler = context
        .builder(cjk.font_ref())
        .size(14.0)
        .hint(true)
        .build();
    let image = SwashRender::new(&[SwashSource::Outline])
        .render(&mut scaler, glyph_id)
        .expect("CJK outline should rasterize");
    assert_eq!(image.content, SwashContent::Mask);
    assert!(image.placement.width > 0 && image.placement.height > 0);
    assert!(advance_width.is_finite() && advance_width > 0.0);
    assert!(image.data.iter().any(|coverage| *coverage > 0));
}

#[test]
fn grapheme_format_controls_are_not_rasterized_as_standalone_glyphs() {
    for control in ['\u{200c}', '\u{200d}', '\u{fe0f}', '\u{e0020}', '\u{e0100}'] {
        assert!(is_grapheme_format_control(control));
    }
    assert!(!is_grapheme_format_control('\u{301}'));
    assert!(!is_grapheme_format_control('🏻'));
    assert!(!is_grapheme_format_control('🇮'));
}

#[test]
fn classifies_dec_and_unicode_box_drawing_glyphs() {
    assert_eq!(
        classify_special_glyph('─'),
        Some(SpecialGlyph::Box {
            connections: EAST | WEST,
            stroke: BoxStroke::Light
        })
    );
    assert_eq!(
        classify_special_glyph('╬'),
        Some(SpecialGlyph::Box {
            connections: NORTH | EAST | SOUTH | WEST,
            stroke: BoxStroke::Double
        })
    );
    assert_eq!(
        classify_special_glyph('┏'),
        Some(SpecialGlyph::Box {
            connections: SOUTH | EAST,
            stroke: BoxStroke::Heavy
        })
    );
    assert_eq!(
        classify_special_glyph('\u{e0a0}'),
        Some(SpecialGlyph::PowerlineBranch)
    );
    // Rounded Starship separators (E0B4-E0B7): elliptical wedge
    // profile, solid (E0B4/E0B6) or thin arc (E0B5/E0B7).
    assert_eq!(
        classify_special_glyph('\u{e0b4}'),
        Some(SpecialGlyph::PowerlineRoundedRight { filled: true })
    );
    assert_eq!(
        classify_special_glyph('\u{e0b5}'),
        Some(SpecialGlyph::PowerlineRoundedRight { filled: false })
    );
    assert_eq!(
        classify_special_glyph('\u{e0b6}'),
        Some(SpecialGlyph::PowerlineRoundedLeft { filled: true })
    );
    assert_eq!(
        classify_special_glyph('\u{e0b7}'),
        Some(SpecialGlyph::PowerlineRoundedLeft { filled: false })
    );
}

#[test]
fn software_renderer_draws_box_lines_without_font_glyphs() {
    let mut pixels = vec![0_u32; 16 * 16];
    let drawn = render_special_glyph(
        '│',
        &mut pixels,
        16,
        16,
        GlyphBounds {
            x: 4,
            y: 0,
            width: 8,
            height: 16,
        },
        Rgb::new(255, 255, 255),
    );
    assert!(drawn);
    assert!(pixels.contains(&0x00ff_ffff));
    assert_eq!(pixels[8 * 16 + 8], 0x00ff_ffff);
}

#[test]
fn software_renderer_handles_powerline_and_block_glyphs() {
    let color = Rgb::new(20, 40, 60);
    for glyph in [
        '█', '▌', '▒', '▙', '╱', '╳', '\u{e0a0}', '\u{e0b0}', '\u{e0b1}', '\u{e0b2}', '\u{e0b3}',
    ] {
        let mut pixels = vec![0_u32; 16 * 16];
        assert!(render_special_glyph(
            glyph,
            &mut pixels,
            16,
            16,
            GlyphBounds {
                x: 4,
                y: 0,
                width: 8,
                height: 16
            },
            color
        ));
        if matches!(glyph, '░' | '▒' | '▓' | '\u{e0b1}' | '\u{e0b3}') {
            // Shades and thin anti-aliased strokes are blended, so they need
            // not contain a solid fg pixel.
            assert!(
                pixels.iter().any(|&px| px != 0),
                "glyph {glyph:?} produced no pixels"
            );
        } else {
            assert!(
                pixels.contains(&color.packed()),
                "glyph {glyph:?} produced no pixels"
            );
        }
    }
}

#[test]
fn powerline_branch_fallback_stays_inside_its_cell() {
    let color = Rgb::new(90, 180, 230);
    let mut pixels = vec![0_u32; 20 * 24];
    assert!(render_special_glyph(
        '\u{e0a0}',
        &mut pixels,
        20,
        24,
        GlyphBounds {
            x: 6,
            y: 3,
            width: 8,
            height: 16
        },
        color,
    ));
    let mut colored_pixels = 0;
    for (index, pixel) in pixels.iter().enumerate() {
        if *pixel == color.packed() {
            colored_pixels += 1;
            let x = index % 20;
            let y = index / 20;
            assert!((6..14).contains(&x));
            assert!((3..19).contains(&y));
        }
    }
    assert!(colored_pixels > 0);
}

#[test]
fn software_renderer_draws_braille_dot_masks() {
    let color = Rgb::new(80, 160, 240);
    let mut pixels = vec![0_u32; 16 * 20];
    assert_eq!(
        classify_special_glyph('\u{2801}'),
        Some(SpecialGlyph::Braille(1))
    );
    assert_eq!(
        classify_special_glyph('\u{28ff}'),
        Some(SpecialGlyph::Braille(255))
    );
    assert!(render_special_glyph(
        '\u{28ff}',
        &mut pixels,
        16,
        20,
        GlyphBounds {
            x: 4,
            y: 2,
            width: 8,
            height: 16
        },
        color,
    ));
    assert!(pixels.contains(&color.packed()));
    assert!(
        pixels
            .iter()
            .filter(|pixel| **pixel == color.packed())
            .count()
            >= 8
    );
    let mut blank = vec![0_u32; 16 * 20];
    assert!(render_special_glyph(
        '\u{2800}',
        &mut blank,
        16,
        20,
        GlyphBounds {
            x: 4,
            y: 2,
            width: 8,
            height: 16
        },
        color,
    ));
    assert!(blank.iter().all(|pixel| *pixel == 0));
}

#[test]
fn underline_styles_render_distinct_patterns_and_clip_to_surface() {
    let color = Rgb::new(240, 200, 80);
    let mut counts = Vec::new();
    for style in [
        UnderlineStyle::Single,
        UnderlineStyle::Double,
        UnderlineStyle::Curly,
        UnderlineStyle::Dotted,
        UnderlineStyle::Dashed,
    ] {
        let mut pixels = vec![0_u32; 12 * 12];
        draw_underline(
            &mut pixels,
            12,
            12,
            GlyphBounds {
                x: 8,
                y: 0,
                width: 20,
                height: 12,
            },
            color,
            style,
        );
        let count = pixels
            .iter()
            .filter(|pixel| **pixel == color.packed())
            .count();
        assert!(count > 0, "underline style {style:?} drew no pixels");
        counts.push(count);
    }
    counts.sort_unstable();
    counts.dedup();
    assert!(
        counts.len() >= 3,
        "underline patterns were not visually distinct"
    );
}

#[test]
fn shade_rendering_clips_to_the_pixel_surface() {
    let mut pixels = vec![0_u32; 8 * 8];
    let color = Rgb::new(10, 20, 30);
    assert!(render_special_glyph(
        '▓',
        &mut pixels,
        8,
        8,
        GlyphBounds {
            x: 6,
            y: 6,
            width: 8,
            height: 8
        },
        color,
    ));
    // Only the 2x2 overlap with the surface is touched, and it is blended
    // (75%) over the zeroed background rather than overwritten.
    let blended = Rgb::new(8, 15, 23).packed();
    assert_eq!(pixels.iter().filter(|&&px| px == blended).count(), 4);
    assert_eq!(pixels.iter().filter(|&&px| px != 0).count(), 4);
    assert_eq!(pixels.len(), 64);
}

#[test]
fn shade_glyphs_blend_uniformly_across_the_whole_cell() {
    // Regression: the Tokyo Night Starship preset starts with `░▒▓`. The old
    // position-based stipple had a period wider than a cell, so each shade
    // cell came out as one big diagonal wedge instead of an even tint.
    let background = Rgb::new(26, 27, 38);
    let foreground = Rgb::new(163, 174, 210);
    let (cell_w, cell_h) = (10, 21);
    let mut last_red = background.r;
    for (glyph, alpha) in [('░', 64_u32), ('▒', 128), ('▓', 192)] {
        // Place the cell at an offset that is not a multiple of anything
        // special, and surround it with background to catch spill-over.
        let (w, h) = (cell_w * 3, cell_h * 2);
        let mut pixels = vec![background.packed(); w * h];
        assert!(render_special_glyph(
            glyph,
            &mut pixels,
            w,
            h,
            GlyphBounds {
                x: cell_w + 3,
                y: 7,
                width: cell_w,
                height: cell_h
            },
            foreground,
        ));
        let mix = |dst: u8, src: u8| {
            ((u32::from(dst) * (255 - alpha) + u32::from(src) * alpha + 127) / 255) as u8
        };
        let expected = Rgb::new(
            mix(background.r, foreground.r),
            mix(background.g, foreground.g),
            mix(background.b, foreground.b),
        )
        .packed();
        for py in 0..h {
            for px in 0..w {
                let inside = (cell_w + 3..cell_w + 3 + cell_w).contains(&px)
                    && (7..7 + cell_h).contains(&py);
                let pixel = pixels[py * w + px];
                if inside {
                    assert_eq!(
                        pixel, expected,
                        "{glyph} pixel ({px},{py}) is not an even tint"
                    );
                } else {
                    assert_eq!(pixel, background.packed(), "{glyph} spilled to ({px},{py})");
                }
            }
        }
        let red = ((expected >> 16) & 0xff) as u8;
        assert!(
            red > last_red,
            "{glyph} must be lighter than the previous shade"
        );
        last_red = red;
    }
}

#[test]
fn italic_bitmap_slants_upper_rows_without_writing_outside_the_surface() {
    let mut pixels = vec![0_u32; 12 * 12];
    let glyph = GlyphBitmap {
        xmin: 0,
        ymin: 0,
        advance_width: 2.0,
        width: 2,
        height: 8,
        bitmap: vec![255; 16],
    };
    let color = Rgb::new(240, 240, 240);
    draw_bitmap(
        &mut pixels,
        12,
        12,
        2,
        2,
        &glyph,
        GlyphDrawStyle {
            color,
            italic: true,
            clip_left: 0,
            clip_right: 4,
            clip_top: 0,
            clip_bottom: 12,
        },
    );
    // The top row is shifted 1.75px: its first column gets a quarter.
    assert_eq!(pixels[2 * 12 + 3], blend(0, color, 64));
    assert_eq!(pixels[9 * 12 + 2], color.packed());
    assert_eq!(pixels[2 * 12 + 2], 0);
    assert_eq!(pixels[2 * 12 + 4], 0);
    assert_eq!(pixels.len(), 144);
}

#[test]
fn mask_sampling_survives_extreme_coordinates() {
    use super::super::colr::sample_mask_bilinear;
    let mask = [128u8; 16];
    assert_eq!(sample_mask_bilinear(&mask, 4, 4, f32::INFINITY, 0.0), 0.0);
    assert_eq!(sample_mask_bilinear(&mask, 4, 4, f32::NAN, 0.0), 0.0);
    // Finite but astronomically out of range: saturates, never panics.
    assert_eq!(sample_mask_bilinear(&mask, 4, 4, 1e30, 1e30), 0.0);
    assert_eq!(sample_mask_bilinear(&mask, 4, 4, -1e30, -1e30), 0.0);
    let mid = sample_mask_bilinear(&mask, 4, 4, 1.5, 1.5);
    assert!(mid > 0.49 && mid < 0.51, "midpoint {mid}");
}

fn separator_coverage(ch: char, width: usize, height: usize) -> Vec<u8> {
    let mut pixels = vec![0u32; width * height];
    let bounds = GlyphBounds {
        x: 0,
        y: 0,
        width,
        height,
    };
    assert!(render_special_glyph(
        ch,
        &mut pixels,
        width,
        height,
        bounds,
        Rgb::new(255, 255, 255)
    ));
    pixels.iter().map(|pixel| (pixel & 0xff) as u8).collect()
}

#[test]
fn rounded_separators_are_smooth_mirrored_half_ellipses() {
    let (w, h) = (10, 22);
    let right = separator_coverage('\u{e0b4}', w, h);
    let left = separator_coverage('\u{e0b6}', w, h);
    for row in 0..h {
        let line = &right[row * w..(row + 1) * w];
        // The flat side joins the neighbouring segment with no seam.
        assert_eq!(line[0], 255, "row {row}");
        // Coverage only falls off toward the curved edge.
        assert!(line.windows(2).all(|pair| pair[0] >= pair[1]), "{line:?}");
        for col in 0..w {
            assert_eq!(line[col], left[row * w + w - 1 - col]);
            assert_eq!(line[col], right[(h - 1 - row) * w + col]);
        }
    }
    // Widest at the middle, narrow at the tips, anti-aliased in between.
    assert!(right[11 * w + w - 1] >= 250);
    assert_eq!(right[w - 1], 0);
    assert!(right.iter().any(|&alpha| alpha > 0 && alpha < 255));
}

#[test]
fn thin_separators_are_single_chevrons_not_crosses() {
    let (w, h) = (10, 22);
    for ch in ['\u{e0b1}', '\u{e0b3}', '\u{e0b5}', '\u{e0b7}'] {
        let glyph = separator_coverage(ch, w, h);
        let points_right = matches!(ch, '\u{e0b1}' | '\u{e0b5}');
        // At the top row the stroke sits only at the flat side; a cross
        // would also touch the far side.
        let far = if points_right { w - 1 } else { 0 };
        assert_eq!(glyph[far], 0, "{ch:?}");
        let tip = if points_right { w - 1 } else { 0 };
        assert!(glyph[11 * w + tip] > 0, "{ch:?} must reach its tip");
    }
}

#[test]
fn unfocused_cursor_is_hollow() {
    let Ok(mut renderer) = Renderer::new(None) else {
        return;
    };
    let terminal = crate::terminal::Terminal::new(4, 2);
    let (cell_width, cell_height) = renderer.cell_size();
    let border = renderer.border_px();
    let (width, height) = (cell_width * 4 + 2 * border, cell_height * 2 + 2 * border);
    let cursor = Rgb::new(config::CURSOR.0, config::CURSOR.1, config::CURSOR.2).packed();
    let centre = (border + cell_height / 2) * width + border + cell_width / 2;
    let corner = border * width + border;
    // The block cursor is translucent, so compare against an empty cell.
    let empty = centre + 2 * cell_width;
    for (focused, filled) in [(true, true), (false, false)] {
        renderer.set_focused(focused);
        let mut pixels = vec![0_u32; width * height];
        renderer.render(&terminal, &mut pixels, width, height, None, None, true);
        assert_eq!(pixels[corner] == cursor, !focused);
        assert_eq!(pixels[centre] != pixels[empty], filled, "focused={focused}");
    }
}
