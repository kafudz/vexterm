use super::super::*;

#[test]
fn snapped_raster_size_gives_whole_pixel_advance_at_every_size() {
    let paths = find_fonts(None);
    if paths.is_empty() {
        return;
    }
    let Ok((fonts, _, _, _)) = load_fonts(&paths, config::FONT_SIZE) else {
        return;
    };
    let font = &fonts[0].font;
    let mut size = config::MIN_FONT_SIZE;
    while size <= config::MAX_FONT_SIZE {
        let snapped = snapped_raster_size(font, size);
        assert!(
            (snapped - size).abs() <= size * 0.15,
            "size {size} -> {snapped}"
        );
        let advance = font.metrics('M', snapped).advance_width;
        assert!(
            (advance - advance.round()).abs() < 0.01,
            "advance {advance} at {size}"
        );
        size += config::FONT_SIZE_STEP;
    }
}

#[test]
fn snapping_is_bounded_for_degenerate_font_advances() {
    // Tiny advances would otherwise multiply the requested size by a huge
    // factor; invalid metrics leave the size unchanged.
    assert_eq!(snapped_size_for_advance(15.0, 1e-6), 15.0 * 1.15);
    assert_eq!(snapped_size_for_advance(15.0, 1.4), 15.0 * 0.85);
    assert_eq!(snapped_size_for_advance(15.0, 0.0), 15.0);
    assert_eq!(snapped_size_for_advance(15.0, -1.0), 15.0);
    assert_eq!(snapped_size_for_advance(15.0, f32::NAN), 15.0);
    assert_eq!(snapped_size_for_advance(15.0, f32::INFINITY), 15.0);
    assert!(snapped_size_for_advance(f32::NAN, 9.0).is_nan());
}

#[test]
fn bold_companion_names_prefer_bold_then_semibold() {
    assert_eq!(
        bold_companion_names("JetBrainsMonoNerdFontMono-Regular.ttf"),
        vec![
            "JetBrainsMonoNerdFontMono-Bold.ttf".to_owned(),
            "JetBrainsMonoNerdFontMono-SemiBold.ttf".to_owned(),
        ]
    );
    assert_eq!(
        bold_companion_names("DejaVuSansMono.ttf")[0],
        "DejaVuSansMono-Bold.ttf"
    );
    assert_eq!(
        italic_companion_names("DejaVuSansMono.ttf", false),
        vec!["DejaVuSansMono-Italic.ttf", "DejaVuSansMono-Oblique.ttf"]
    );
    assert_eq!(
        italic_companion_names("X-Regular.ttf", true)[0],
        "X-BoldItalic.ttf"
    );
    assert!(italic_companion_names("X-Bold.ttf", false).is_empty());
}

#[test]
fn bold_companion_is_none_for_non_regular_or_missing_files() {
    use std::path::Path;
    assert!(load_bold_companion(Path::new("/nonexistent/Foo-Regular.ttf")).is_none());
    assert!(load_bold_companion(Path::new("/nonexistent/Foo.ttf")).is_none());
}

#[test]
fn jetbrains_nerd_regular_detection_skips_bold_and_proportional() {
    use std::path::Path;
    assert!(is_jetbrains_nerd_regular(Path::new(
        "/f/JetBrainsMonoNerdFontMono-Regular.ttf"
    )));
    assert!(is_jetbrains_nerd_regular(Path::new(
        "/f/JetBrainsMonoNLNerdFont-Regular.ttf"
    )));
    assert!(!is_jetbrains_nerd_regular(Path::new(
        "/f/JetBrainsMonoNerdFontMono-Bold.ttf"
    )));
    assert!(!is_jetbrains_nerd_regular(Path::new(
        "/f/JetBrainsMonoNerdFontPropo-Regular.ttf"
    )));
}

#[test]
fn nerd_and_powerline_font_discovery_filters_supported_font_files() {
    use std::path::Path;
    assert!(is_nerd_or_powerline_font_path(Path::new(
        "/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"
    )));
    assert!(is_nerd_or_powerline_font_path(Path::new(
        "/fonts/PowerlineSymbols.otf"
    )));
    assert!(is_nerd_or_powerline_font_path(Path::new(
        "/fonts/SymbolsNerdFont-Regular.TTF"
    )));
    assert!(is_nerd_or_powerline_font_path(Path::new(
        "/fonts/MesloLGS NF Regular.ttf"
    )));
    assert!(!is_nerd_or_powerline_font_path(Path::new(
        "/fonts/DejaVuSansMono.ttf"
    )));
    assert!(!is_nerd_or_powerline_font_path(Path::new(
        "/fonts/JetBrainsMonoNerdFont-Regular.pfb"
    )));
}

#[test]
fn jetbrains_mono_nerd_font_is_the_default_primary_face() {
    use std::path::Path;
    let first = config::PRIMARY_FONT_CANDIDATES
        .first()
        .map(|path| Path::new(path).file_name().and_then(|name| name.to_str()));
    assert_eq!(
        first.flatten(),
        Some("JetBrainsMonoNerdFontMono-Regular.ttf")
    );
    assert!(config::PRIMARY_FONT_CANDIDATES
        .iter()
        .any(|path| path.ends_with("JetBrainsMonoNerdFont-Regular.ttf")));
}

#[test]
fn discovered_jetbrains_prefers_the_mono_variant() {
    let paths = vec![
        PathBuf::from("/fonts/JetBrainsMonoNerdFont-Regular.ttf"),
        PathBuf::from("/fonts/JetBrainsMonoNerdFontMono-Bold.ttf"),
        PathBuf::from("/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"),
    ];
    assert_eq!(
        preferred_jetbrains_nerd(&paths).map(|path| path.as_path()),
        Some(paths[2].as_path())
    );
    // Without a Mono face, any JetBrainsMono Nerd regular still wins
    // over unrelated fonts.
    let without_mono = vec![
        PathBuf::from("/fonts/FiraCodeNerdFontMono-Regular.ttf"),
        PathBuf::from("/fonts/JetBrainsMonoNerdFont-Regular.ttf"),
    ];
    assert_eq!(
        preferred_jetbrains_nerd(&without_mono).map(|path| path.as_path()),
        Some(without_mono[1].as_path())
    );
}

#[test]
fn blend_rounds_to_the_nearest_value() {
    // 128 at coverage 1/255 over black rounds to 1; truncation would give 0
    // and thin every anti-aliased stem.
    let dst = Rgb::new(0, 0, 0).packed();
    assert_eq!(
        blend(dst, Rgb::new(128, 128, 128), 1),
        Rgb::new(1, 1, 1).packed()
    );
    // Endpoints.
    assert_eq!(blend(dst, Rgb::new(9, 9, 9), 0), dst);
    assert_eq!(
        blend(dst, Rgb::new(9, 8, 7), 255),
        Rgb::new(9, 8, 7).packed()
    );
}

#[test]
fn font_fallback_preference_selects_mono_regular_before_proportional_bold() {
    use std::path::Path;
    let preferred = font_path_preference(Path::new("/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"));
    let patched_proportional =
        font_path_preference(Path::new("/fonts/JetBrainsMonoNerdFont-Regular.ttf"));
    let proportional_bold = font_path_preference(Path::new("/fonts/SomeNerdFont-Bold.ttf"));
    let classic_powerline = font_path_preference(Path::new("/fonts/PowerlineSymbols.otf"));
    assert!(preferred < patched_proportional);
    assert!(patched_proportional < proportional_bold);
    assert!(proportional_bold < classic_powerline);
}

#[test]
fn nerd_font_discovery_finds_nested_user_font_directories() {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "vexterm-font-discovery-{}-{nonce}",
        std::process::id()
    ));
    let nested = root.join("patched").join("nerd-fonts");
    assert!(fs::create_dir_all(&nested).is_ok());
    let nerd_font = nested.join("CaskaydiaCoveNerdFontMono-Regular.ttf");
    let ordinary_font = nested.join("DejaVuSansMono.ttf");
    assert!(fs::write(&nerd_font, b"font candidate").is_ok());
    assert!(fs::write(&ordinary_font, b"ordinary font").is_ok());
    let discovered = discover_nerd_fonts(std::slice::from_ref(&root));
    assert!(discovered.contains(&nerd_font));
    assert!(!discovered.contains(&ordinary_font));
    fs::remove_dir_all(root).expect("temporary font discovery directory should be removable");
}

#[test]
fn nerd_font_and_powerline_icon_fallbacks_are_prioritized_before_generic_symbols() {
    assert!(config::PRIMARY_FONT_CANDIDATES
        .iter()
        .any(|path| path.contains("NerdFont")));
    assert!(config::MONOSPACE_FALLBACK_CANDIDATES
        .iter()
        .any(|path| path.contains("DejaVu")));
    assert!(config::SYMBOL_FONT_CANDIDATES
        .iter()
        .any(|path| path.contains("Symbols")));
}

#[test]
fn baseline_offset_centers_primary_font_line_metrics_in_the_cell() {
    assert_eq!(calculate_baseline_offset(20, 12.0, -4.0), 14);
    assert_eq!(calculate_baseline_offset(16, 12.0, -4.0), 12);
    assert_eq!(calculate_baseline_offset(20, f32::NAN, f32::INFINITY), 0);
    assert_eq!(calculate_baseline_offset(20, -12.0, -4.0), 0);
    assert_eq!(calculate_baseline_offset(20, 12.0, 4.0), 0);
    assert_eq!(calculate_baseline_offset(0, 12.0, -4.0), 0);
}

#[test]
fn glyph_positions_use_shared_baseline_and_fallback_side_bearings() {
    let glyph = GlyphBitmap {
        xmin: -1,
        ymin: -3,
        advance_width: 8.0,
        width: 5,
        height: 7,
        bitmap: vec![255; 35],
    };
    assert_eq!(glyph_origin_x(10, 12, &glyph), 11);
    assert_eq!(glyph_origin_y(5, 12, &glyph), 13);
}

#[test]
fn glyph_bitmap_clips_to_cell_even_with_negative_font_bearings() {
    let glyph = GlyphBitmap {
        xmin: -2,
        ymin: -2,
        advance_width: 8.0,
        width: 10,
        height: 10,
        bitmap: vec![255; 100],
    };
    let color = Rgb::new(240, 240, 240);
    let mut pixels = vec![0_u32; 12 * 12];
    draw_bitmap(
        &mut pixels,
        12,
        12,
        -2,
        -2,
        &glyph,
        GlyphDrawStyle {
            color,
            italic: false,
            clip_left: 3,
            clip_right: 8,
            clip_top: 4,
            clip_bottom: 9,
        },
    );
    for (index, pixel) in pixels.iter().enumerate() {
        if *pixel == color.packed() {
            let x = index % 12;
            let y = index / 12;
            assert!((3..8).contains(&x));
            assert!((4..9).contains(&y));
        }
    }
    assert!(pixels.iter().any(|pixel| *pixel == color.packed()));
}

#[test]
#[cfg(target_os = "linux")]
fn font_open_refuses_fifo_without_blocking() {
    // A FIFO swapped in after the metadata check must not block startup:
    // the nonblocking open sees it is not a regular file and gives up.
    let path = std::env::temp_dir().join(format!("vexterm-font-fifo-test-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let status = std::process::Command::new("mkfifo").arg(&path).status();
    let Ok(status) = status else { return };
    if !status.success() {
        return;
    }
    let start = std::time::Instant::now();
    assert!(open_font_file(&path).is_none(), "FIFO must be refused");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "opening a FIFO font path must not block"
    );
    let _ = std::fs::remove_file(&path);
}
