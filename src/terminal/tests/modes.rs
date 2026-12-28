use super::super::*;
use crate::parser::VtParser;

#[test]
fn color_specs_parse_hash_and_rgb_forms() {
    assert_eq!(parse_color_spec("#ff8000"), Some(Rgb::new(255, 128, 0)));
    assert_eq!(parse_color_spec("#f80"), Some(Rgb::new(255, 136, 0)));
    assert_eq!(
        parse_color_spec("rgb:ff/80/00"),
        Some(Rgb::new(255, 128, 0))
    );
    assert_eq!(
        parse_color_spec("rgb:ffff/8080/0000"),
        Some(Rgb::new(255, 128, 0))
    );
    assert_eq!(parse_color_spec("rgb:f/8/0"), Some(Rgb::new(255, 136, 0)));
    assert_eq!(parse_color_spec("#12"), None);
    assert_eq!(parse_color_spec("rgb:ff/80"), None);
    assert_eq!(parse_color_spec("rgb:gg/00/00"), None);
    assert_eq!(parse_color_spec("red"), None);
}

#[test]
fn osc_4_and_10_queries_reply_with_st_style_rgb_and_matching_terminator() {
    let mut term = Terminal::new(8, 2);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"\x1b]4;1;?\x07");
    let reply = term.take_responses().concat();
    let text = String::from_utf8(reply).unwrap();
    assert!(text.starts_with("\x1b]4;1;rgb:"), "{text:?}");
    assert!(text.ends_with('\x07'));
    parser.advance(&mut term, b"\x1b]10;?\x1b\\");
    let text = String::from_utf8(term.take_responses().concat()).unwrap();
    assert!(text.starts_with("\x1b]10;rgb:"), "{text:?}");
    assert!(text.ends_with("\x1b\\"));
}

#[test]
fn decid_reports_st_identity_and_decaln_fills_with_e() {
    let mut term = Terminal::new(4, 2);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"\x1bZ\x1b[c");
    let replies = term.take_responses();
    assert_eq!(replies, vec![b"\x1b[?6c".to_vec(), b"\x1b[?6c".to_vec()]);
    parser.advance(&mut term, b"\x1b#8");
    assert!(term.line(1).unwrap().iter().all(|cell| cell.ch == 'E'));
}

#[test]
fn cht_rep_lnm_focus_and_alt_screen_switch_follow_st() {
    let mut term = Terminal::new(20, 3);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"a\x1b[3b");
    let line = term.line(0).unwrap();
    assert!(line[..4].iter().all(|cell| cell.ch == 'a'));
    parser.advance(&mut term, b"\r\x1b[2I");
    assert_eq!(term.cursor().0, 16);
    parser.advance(&mut term, b"\x1b[?1004h");
    assert!(term.focus_reporting());
    parser.advance(&mut term, b"\x1b[20h");
    assert!(term.newline_mode());
    parser.advance(&mut term, b"\x1b[20l");
    assert!(!term.newline_mode());
    term.set_allow_alt_screen(false);
    parser.advance(&mut term, b"\x1b[?1049h");
    assert!(!term.use_alternate);
}

#[test]
fn sgr_supports_double_underline_overline_and_underline_color() {
    let mut term = Terminal::new(8, 2);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"\x1b[1;21;53;58;5;196mX");
    let styled = term.line(0).unwrap()[0].style;
    assert!(styled.bold);
    assert_eq!(styled.underline, UnderlineStyle::Double);
    assert!(styled.overline);
    assert_eq!(styled.underline_color, Some(Color::Indexed(196)));
    parser.advance(&mut term, b"\x1b[3;58;2;10;20;30mZ");
    let truecolor = term.line(0).unwrap()[1].style;
    assert!(truecolor.italic);
    assert_eq!(
        truecolor.underline_color,
        Some(Color::Rgb(Rgb::new(10, 20, 30)))
    );
    parser.advance(&mut term, b"\x1b[4mW");
    assert_eq!(
        term.line(0).unwrap()[2].style.underline,
        UnderlineStyle::Single
    );
    parser.advance(&mut term, b"\x1b[22;24;55;59mY");
    let reset = term.line(0).unwrap()[3].style;
    assert!(!reset.bold);
    assert_eq!(reset.underline, UnderlineStyle::None);
    assert!(!reset.overline);
    assert_eq!(reset.underline_color, None);
}

#[test]
fn sgr_21_sets_double_underline_without_clearing_bold_or_faint() {
    let mut term = Terminal::new(8, 2);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"\x1b[1;2;21mX");
    let style = term.line(0).unwrap()[0].style;
    assert!(style.bold);
    assert!(style.faint);
    assert_eq!(style.underline, UnderlineStyle::Double);
    parser.advance(&mut term, b"\x1b[22mY");
    let style = term.line(0).unwrap()[1].style;
    assert!(!style.bold);
    assert!(!style.faint);
    assert_eq!(style.underline, UnderlineStyle::Double);
}

#[test]
fn visible_blinking_text_is_detected_for_event_driven_redraw() {
    let mut term = Terminal::new(8, 2);
    let mut parser = crate::parser::VtParser::new();
    assert!(!term.has_visible_blinking_text());
    parser.advance(&mut term, b"\x1b[5mX");
    assert!(term.has_visible_blinking_text());
    term.reset();
    assert!(!term.has_visible_blinking_text());
    parser.advance(&mut term, b"\x1b[5;8mY");
    assert!(!term.has_visible_blinking_text());
}

#[test]
fn combining_marks_attach_to_previous_cell_and_survive_selection() {
    let mut term = Terminal::new(8, 2);
    term.put_char('e');
    term.put_char('\u{301}');
    let cell = term.line(0).unwrap()[0];
    assert_eq!(cell.ch, 'e');
    assert_eq!(cell.combining_marks(), &['\u{301}']);
    assert_eq!(
        term.selection_text(Selection::new((0, 0), (0, 0))),
        "e\u{301}"
    );
    assert_eq!(term.cursor(), (1, 0));
}

#[test]
fn combining_mark_at_right_margin_without_autowrap_stays_with_last_cell() {
    let mut term = Terminal::new(4, 2);
    term.set_mode(true, 7, false);
    term.move_cursor(0, 3);
    term.put_char('x');
    term.put_char('\u{301}');
    let cell = term.line(0).unwrap()[3];
    assert_eq!(cell.ch, 'x');
    assert_eq!(cell.combining_marks(), &['\u{301}']);
}

#[test]
fn combining_mark_attaches_to_wide_glyph_base_not_dummy_cell() {
    let mut term = Terminal::new(8, 2);
    term.put_char('界');
    term.put_char('\u{301}');
    let line = term.line(0).unwrap();
    assert_eq!(line[0].ch, '界');
    assert_eq!(line[0].combining_marks(), &['\u{301}']);
    assert!(line[1].wide_dummy);
    assert_eq!(
        term.selection_text(Selection::new((0, 0), (1, 0))),
        "界\u{301}"
    );
}

#[test]
fn leading_combining_mark_uses_dotted_circle_base() {
    let mut term = Terminal::new(8, 2);
    term.put_char('\u{301}');
    let cell = term.line(0).unwrap()[0];
    assert_eq!(cell.ch, '\u{25cc}');
    assert_eq!(cell.combining_marks(), &['\u{301}']);
}

#[test]
fn grapheme_extension_count_is_bounded_and_reset_on_overwrite() {
    let mut term = Terminal::new(8, 2);
    term.put_char('a');
    for mark in [
        '\u{300}', '\u{301}', '\u{302}', '\u{303}', '\u{304}', '\u{305}', '\u{306}', '\u{307}',
        '\u{308}', '\u{309}',
    ] {
        term.put_char(mark);
    }
    assert_eq!(
        term.line(0).unwrap()[0].combining_marks().len(),
        MAX_COMBINING_MARKS_PER_CELL
    );
    term.move_cursor(0, 0);
    term.put_char('b');
    assert!(term.line(0).unwrap()[0].combining_marks().is_empty());
}

#[test]
fn zwj_family_emoji_is_kept_in_one_wide_cell_and_selection_preserves_sequence() {
    let mut term = Terminal::new(8, 2);
    let family = "👨‍👩‍👧‍👦";
    for scalar in family.chars().chain(std::iter::once('X')) {
        term.put_char(scalar);
    }
    let line = term.line(0).unwrap();
    assert_eq!(line[0].ch, '👨');
    assert_eq!(line[0].display_width(), 2);
    assert!(line[1].wide_dummy);
    assert_eq!(line[2].ch, 'X');
    assert_eq!(
        term.selection_text(Selection::new((0, 0), (2, 0))),
        format!("{family}X")
    );
    assert_eq!(term.cursor(), (3, 0));
}

#[test]
fn regional_indicator_pair_is_one_flag_grapheme() {
    let mut term = Terminal::new(8, 2);
    let flag = "🇮🇩";
    for scalar in flag.chars().chain(std::iter::once('A')) {
        term.put_char(scalar);
    }
    let line = term.line(0).unwrap();
    assert_eq!(line[0].ch, '🇮');
    assert_eq!(line[0].grapheme_tail(), &['🇩']);
    assert!(line[1].wide_dummy);
    assert_eq!(line[2].ch, 'A');
    assert_eq!(term.selection_text(Selection::new((0, 0), (2, 0))), "🇮🇩A");
}

#[test]
fn emoji_variation_selector_expands_single_cell_to_wide_grapheme() {
    let mut term = Terminal::new(8, 2);
    term.put_char('©');
    assert_eq!(term.line(0).unwrap()[0].display_width(), 1);
    term.put_char('\u{fe0f}');
    assert_eq!(term.line(0).unwrap()[0].display_width(), 2);
    assert!(term.line(0).unwrap()[1].wide_dummy);
    term.put_char('!');
    assert_eq!(term.line(0).unwrap()[2].ch, '!');
    assert_eq!(
        term.selection_text(Selection::new((0, 0), (2, 0))),
        "©\u{fe0f}!"
    );
}

#[test]
fn emoji_variation_selector_at_right_margin_does_not_create_orphan_wide_cell() {
    let mut term = Terminal::new(4, 2);
    term.set_mode(true, 7, false);
    term.move_cursor(0, 3);
    term.put_char('©');
    term.put_char('\u{fe0f}');
    let line = term.line(0).unwrap();
    assert_eq!(line[3].ch, '©');
    assert_eq!(line[3].display_width(), 1);
    assert!(!line[3].wide_dummy);
    assert_eq!(
        term.selection_text(Selection::new((3, 0), (3, 0))),
        "©\u{fe0f}"
    );
}

#[test]
fn hangul_jamo_sequence_is_one_grapheme_cluster() {
    // Escapes are mandatory: paste can NFC-normalize L+V+T into 한.
    let jamo = "\u{1112}\u{1161}\u{11ab}";
    assert_eq!(jamo.chars().count(), 3, "test input must stay decomposed");
    let mut term = Terminal::new(8, 2);
    for scalar in jamo.chars().chain(std::iter::once('!')) {
        term.put_char(scalar);
    }
    let line = term.line(0).unwrap();
    assert_eq!(line[0].ch, '\u{1112}');
    assert_eq!(line[0].grapheme_tail(), &['\u{1161}', '\u{11ab}']);
    assert_eq!(line[0].display_width(), 2);
    assert!(line[1].wide_dummy);
    assert_eq!(line[2].ch, '!');
    assert_eq!(
        term.selection_text(Selection::new((0, 0), (2, 0))),
        format!("{jamo}!")
    );
}

#[test]
fn non_extending_scalar_starts_a_new_grapheme_cell() {
    let mut term = Terminal::new(8, 2);
    term.put_char('A');
    term.put_char('B');
    assert_eq!(term.line(0).unwrap()[0].grapheme_tail(), &[]);
    assert_eq!(term.line(0).unwrap()[1].ch, 'B');
    assert_eq!(term.cursor(), (2, 0));
}

#[test]
fn decscusr_selects_cursor_shape_and_blink_policy() {
    let mut term = Terminal::new(8, 2);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"\x1b[2 q");
    assert_eq!(term.cursor_shape(), CursorShape::Block);
    assert!(!term.cursor_blinking());
    parser.advance(&mut term, b"\x1b[3 q");
    assert_eq!(term.cursor_shape(), CursorShape::Underline);
    assert!(term.cursor_blinking());
    parser.advance(&mut term, b"\x1b[6 q");
    assert_eq!(term.cursor_shape(), CursorShape::Bar);
    assert!(!term.cursor_blinking());
    parser.advance(&mut term, b"\x1b[9 q");
    assert_eq!(term.cursor_shape(), CursorShape::Bar);
    assert!(!term.cursor_blinking());
    term.reset();
    assert_eq!(term.cursor_shape(), CursorShape::Block);
    assert!(term.cursor_blinking());
}

#[test]
fn scrollback_viewport_shows_history_and_returns_to_live_screen() {
    let mut term = Terminal::new(2, 2);
    for ch in ['A', 'B', 'C'] {
        term.put_char(ch);
        term.carriage_return();
        term.linefeed();
    }
    assert_eq!(term.history.len(), 2);
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'C');
    assert!(term.scroll_view(1));
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'B');
    assert!(term.scroll_view(1));
    assert_eq!(term.view_offset(), 2);
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'A');
    assert!(term.scroll_to_bottom());
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'C');
    assert!(!term.scroll_to_bottom());
}

#[test]
fn scrollback_viewport_stays_anchored_when_new_output_arrives() {
    let mut term = Terminal::new(2, 2);
    for ch in ['A', 'B', 'C'] {
        term.put_char(ch);
        term.carriage_return();
        term.linefeed();
    }
    term.scroll_view(2);
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'A');
    term.put_char('D');
    term.carriage_return();
    term.linefeed();
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'A');
}

#[test]
fn bracketed_paste_mode_tracks_dec_private_mode_2004() {
    let mut term = Terminal::new(80, 24);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(&mut term, b"\x1b[?2004h");
    assert!(term.bracketed_paste());
    parser.advance(&mut term, b"\x1b[?2004l");
    assert!(!term.bracketed_paste());
    parser.advance(&mut term, b"\x1b[?2004h\x1bc");
    assert!(!term.bracketed_paste());
}

#[test]
fn selection_text_extracts_viewport_text_and_omits_wide_dummy_cells() {
    let mut term = Terminal::new(8, 2);
    for ch in "hello".chars() {
        term.put_char(ch);
    }
    term.carriage_return();
    term.linefeed();
    for ch in "界!".chars() {
        term.put_char(ch);
    }
    let selection = Selection::new((1, 0), (2, 1));
    assert_eq!(term.selection_text(selection), "ello\n界!");
}

#[test]
fn selection_text_rect_extracts_the_same_columns_from_every_row() {
    let mut term = Terminal::new(6, 3);
    for (row, text) in ["abcdef", "ghijkl", "mnopqr"].iter().enumerate() {
        for ch in text.chars() {
            term.put_char(ch);
        }
        if row < 2 {
            term.carriage_return();
            term.linefeed();
        }
    }
    assert_eq!(term.selection_text_rect((1, 0), (3, 2)), "bcd\nhij\nnop");
    // Endpoint order does not matter.
    assert_eq!(term.selection_text_rect((3, 2), (1, 0)), "bcd\nhij\nnop");
    // A single-column block.
    assert_eq!(term.selection_text_rect((4, 0), (4, 2)), "e\nk\nq");
}

#[test]
fn selection_text_rect_includes_scrollback_rows() {
    let mut term = Terminal::new(4, 2);
    for ch in ['A', 'B', 'C'] {
        term.put_char(ch);
        term.carriage_return();
        term.linefeed();
    }
    // At the bottom (feeding already leaves the viewport there), rows
    // -2..0 span the scrolled-off line plus the visible ones (same
    // addressing as selection_text_range).
    term.scroll_to_bottom();
    assert_eq!(term.selection_text_rect((0, -2), (1, 0)), "A\nB\nC");
}

#[test]
fn full_line_selection_trims_trailing_cell_padding() {
    let mut term = Terminal::new(8, 2);
    for ch in "abc".chars() {
        term.put_char(ch);
    }
    let selection = Selection::new((0, 0), (7, 0));
    assert_eq!(term.selection_text(selection), "abc");
}

#[test]
fn extended_selection_copies_rows_outside_the_visible_viewport() {
    let mut term = Terminal::new(4, 2);
    for ch in ['A', 'B', 'C'] {
        term.put_char(ch);
        term.carriage_return();
        term.linefeed();
    }
    // Scroll into history: only A and B are visible, C is below the
    // viewport but remains part of an extended drag selection.
    assert!(term.scroll_view(2));
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'A');
    assert_eq!(term.display_line(1).unwrap()[0].ch, 'B');
    assert_eq!(term.selection_text_range((0, 0), (0, 2)), "A\nB\nC");
    assert_eq!(term.word_bounds_at((0, 2)), ((0, 2), (0, 2)));

    // The same addressing works above the live screen: at offset zero,
    // negative rows refer to the newest scrollback lines.
    assert!(term.scroll_to_bottom());
    assert_eq!(term.selection_text_range((0, -2), (0, 0)), "A\nB\nC");
}

#[test]
fn selection_bounds_are_direction_independent() {
    let forward = Selection::new((1, 0), (4, 2));
    let reverse = Selection::new((4, 2), (1, 0));
    assert_eq!(forward.bounds(), reverse.bounds());
    assert!(forward.contains(1, 0));
    assert!(forward.contains(2, 3));
    assert!(!forward.contains(2, 5));
}

#[test]
fn word_bounds_snap_to_unicode_words_and_punctuation_runs() {
    let mut term = Terminal::new(16, 2);
    for ch in "hello, 世界!".chars() {
        term.put_char(ch);
    }
    assert_eq!(term.word_bounds((2, 0)), ((0, 0), (4, 0)));
    // ',' and ' ' are both configured delimiters (st semantics), so the
    // delimiter run spans both cells.
    assert_eq!(term.word_bounds((5, 0)), ((5, 0), (6, 0)));
    assert_eq!(term.word_bounds((8, 0)), ((7, 0), (10, 0)));
}

#[test]
fn clipboard_requests_are_bounded_and_drained() {
    let mut term = Terminal::new(8, 2);
    for _ in 0..(config::MAX_CLIPBOARD_REQUESTS + 3) {
        term.request_clipboard_get(ClipboardSelection::Clipboard);
    }
    let requests = term.take_clipboard_requests();
    assert_eq!(requests.len(), config::MAX_CLIPBOARD_REQUESTS);
    assert!(term.take_clipboard_requests().is_empty());
}

#[test]
fn printer_spools_screen_transparent_stream_and_auto_print_lines() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    for ch in "hi".chars() {
        term.put_char(ch);
    }
    // CSI 5i: print the screen now.
    parser.advance(&mut term, b"\x1b[5i");
    let out = term.take_printer_output();
    assert!(out.starts_with("hi\n"), "printer output: {out:?}");
    assert!(term.take_printer_output().is_empty());
    // CSI 4i: transparent pass-through also prints to screen normally.
    parser.advance(&mut term, b"\x1b[4i");
    assert!(term.printer_transparent());
    term.put_char('x');
    assert_eq!(term.take_printer_output(), "x");
    parser.advance(&mut term, b"\x1b[4i");
    assert!(!term.printer_transparent());

    // CSI ?5i: auto-print each completed line.
    let mut term = Terminal::new(8, 2);
    parser.advance(&mut term, b"\x1b[?5i");
    assert!(term.printer_auto());
    for ch in "ab".chars() {
        term.put_char(ch);
    }
    term.linefeed();
    assert_eq!(term.take_printer_output(), "ab\n");
}

#[test]
fn window_operations_queue_bounded_requests() {
    let mut term = Terminal::new(80, 24);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[18t");
    parser.advance(&mut term, b"\x1b[8;10;40t");
    parser.advance(&mut term, b"\x1b[4;600;800t");
    let requests: Vec<_> = term.take_window_requests().into_iter().collect();
    assert_eq!(
        requests,
        vec![
            WindowRequest::ReportSizeChars,
            WindowRequest::ResizeChars { rows: 10, cols: 40 },
            WindowRequest::ResizePixels {
                height: 600,
                width: 800
            },
        ]
    );
    for _ in 0..(config::MAX_WINDOW_REQUESTS + 4) {
        parser.advance(&mut term, b"\x1b[11t");
    }
    assert_eq!(
        term.take_window_requests().len(),
        config::MAX_WINDOW_REQUESTS
    );
}

#[test]
fn sixel_payload_decodes_palette_bands_and_repeats() {
    // '!3~' repeats the full band char three times: 3 wide, 6 tall.
    let img = decode_sixel(b"#1;2;100;0;0#1!3~").expect("valid sixel");
    assert_eq!((img.width, img.height), (3, 6));
    assert!(img.pixels.iter().all(|px| *px == [255, 0, 0, 255]));
    // '$' returns to the band start; '-' advances six rows.
    let img = decode_sixel(b"#1;2;100;0;0#1~-#2;2;0;100;0#2~").expect("valid sixel");
    assert_eq!((img.width, img.height), (1, 12));
    assert_eq!(img.pixels[0], [255, 0, 0, 255]);
    assert_eq!(img.pixels[6], [0, 255, 0, 255]);
    // No palette ever selected, and empty payloads, decode to nothing.
    assert!(decode_sixel(b"~~~~").is_none());
    assert!(decode_sixel(b"").is_none());
}

#[test]
fn sixel_image_places_at_cursor_and_advances_below_it() {
    let mut term = Terminal::new(10, 10);
    term.set_cell_height_px(20);
    let mut parser = VtParser::new();
    // Text after the image in the same chunk lands below it, proving
    // placement happens in-stream at the cursor, not at drain time.
    parser.advance(&mut term, b"\x1bPq#1;2;100;0;0#1~~\x1b\\cd\n");
    assert_eq!(term.images().len(), 1);
    let image = &term.images()[0];
    assert_eq!(
        (image.col, image.row, image.width, image.height),
        (0, 0, 2, 6)
    );
    // 6px image at 20px cells: one linefeed past it, back at column 0.
    assert_eq!(term.line(1).unwrap()[0].ch, 'c');
    assert_eq!(term.cursor(), (2, 2));
}

#[test]
fn modify_other_keys_sequence_is_not_sgr() {
    // Regression: opencode/opentui sends `CSI >4;1m` (xterm
    // modifyOtherKeys) at startup. Treating it as SGR set underline on
    // the current style, underlining everything drawn afterward.
    let mut term = Terminal::new(10, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[>4;1m");
    parser.advance(&mut term, b"x");
    assert_eq!(
        term.line(0).unwrap()[0].style.underline,
        UnderlineStyle::None
    );
    // Real SGR underline still works.
    parser.advance(&mut term, b"\x1b[4m");
    parser.advance(&mut term, b"y");
    assert_eq!(
        term.line(0).unwrap()[1].style.underline,
        UnderlineStyle::Single
    );
}

#[test]
fn kitty_keyboard_query_does_not_restore_cursor() {
    // `CSI ?u` (kitty keyboard protocol query) must not be mistaken for
    // SCO save/restore cursor (`CSI u`).
    let mut term = Terminal::new(10, 3);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[3;5H");
    assert_eq!(term.cursor(), (4, 2));
    parser.advance(&mut term, b"\x1b[?u");
    assert_eq!(term.cursor(), (4, 2));
}

#[test]
fn mouse_modes_can_be_enabled_and_disabled_without_affecting_other_modes() {
    let mut term = Terminal::new(80, 24);
    term.set_mode(true, 1006, true);
    term.set_mode(true, 1002, true);
    assert_eq!(term.mouse_tracking(), MouseTracking::ButtonEvent);
    assert_eq!(
        term.report_mouse(0, 0, 0, false, false).unwrap(),
        b"\x1b[<0;1;1M".to_vec()
    );
    term.set_mode(true, 1006, false);
    assert_eq!(
        term.report_mouse(0, 0, 0, false, false).unwrap(),
        vec![0x1b, b'[', b'M', 32, 33, 33]
    );
    term.set_mode(true, 1003, true);
    term.set_mode(true, 1002, false);
    assert_eq!(term.mouse_tracking(), MouseTracking::AnyEvent);
    term.set_mode(true, 1003, false);
    assert_eq!(term.mouse_tracking(), MouseTracking::Disabled);
}

#[test]
fn mouse_tracking_modes_are_mutually_exclusive_and_report_x10() {
    let mut term = Terminal::new(80, 24);
    term.set_mode(true, 9, true);
    assert_eq!(term.mouse_tracking(), MouseTracking::X10);
    term.set_mode(true, 1000, true);
    assert_eq!(term.mouse_tracking(), MouseTracking::Normal);
    term.set_mode(true, 1000, false);
    assert_eq!(term.mouse_tracking(), MouseTracking::Disabled);
    assert_eq!(term.report_mouse(0, 4, 2, false, false), None);
}

#[test]
fn mouse_reporting_supports_legacy_and_sgr_encodings() {
    let mut term = Terminal::new(80, 24);
    term.set_mode(true, 1000, true);
    assert_eq!(
        term.report_mouse(0, 4, 2, false, false).unwrap(),
        vec![0x1b, b'[', b'M', 32, 37, 35]
    );
    assert_eq!(
        term.report_mouse(0, 4, 2, true, false).unwrap(),
        vec![0x1b, b'[', b'M', 35, 37, 35]
    );
    term.set_mode(true, 1006, true);
    assert_eq!(
        term.report_mouse(4, 4, 2, false, true).unwrap(),
        b"\x1b[<36;5;3M".to_vec()
    );
    assert_eq!(
        term.report_mouse(4, 4, 2, true, false).unwrap(),
        b"\x1b[<4;5;3m".to_vec()
    );
}

#[test]
fn mouse_coordinates_are_bounded_in_legacy_encoding() {
    let mut term = Terminal::new(512, 256);
    term.set_mode(true, 1000, true);
    let report = term
        .report_mouse(2, usize::MAX, usize::MAX, false, false)
        .unwrap();
    assert_eq!(report, vec![0x1b, b'[', b'M', 34, 255, 255]);
}

#[test]
fn alternate_screen_hides_primary_scrollback_viewport() {
    let mut term = Terminal::new(2, 2);
    for ch in ['A', 'B', 'C'] {
        term.put_char(ch);
        term.carriage_return();
        term.linefeed();
    }
    term.scroll_view(2);
    term.set_alternate_screen(true);
    assert_eq!(term.view_offset(), 0);
    assert_eq!(term.display_line(0).unwrap()[0].ch, ' ');
    assert!(!term.scroll_view(1));
    term.set_alternate_screen(false);
    assert_eq!(term.display_line(0).unwrap()[0].ch, 'C');
}

#[test]
fn dimensions_are_bounded() {
    let term = Terminal::new(usize::MAX, usize::MAX);
    assert_eq!(term.cols(), config::MAX_COLS);
    assert_eq!(term.rows(), config::MAX_ROWS);
}

#[test]
fn sixel_decoder_rejects_oversized_and_malformed_payloads() {
    assert!(decode_sixel(b"#1;2;100;0;0!1025~").is_none());
    let mut oversized = String::from("\"1;1;600;600#1;2;100;0;0");
    for _ in 0..100 {
        oversized.push_str("!600~-");
    }
    assert!(decode_sixel(oversized.as_bytes()).is_none());
    // Negative indices/repeats and truncated commands stay harmless.
    assert!(decode_sixel(b"#-1;2;999;999;999").is_none());
    assert!(decode_sixel(b"#1;2;100;0;0!-5~").is_some());
    assert!(decode_sixel(b"\"1;1;1;1").is_none());
}

#[test]
fn search_finds_matches_in_scrollback_and_screen() {
    let mut term = Terminal::new(20, 3);
    let mut parser = crate::parser::VtParser::new();
    parser.advance(
        &mut term,
        b"Hello world\r\nsecond HELLO line\r\nsay hello again\r\n",
    );
    let matches = term.search("hello");
    assert_eq!(matches.len(), 3, "matches: {matches:?}");
    assert!(matches.iter().all(|m| m.len == 5));
    assert!(matches.windows(2).all(|w| w[0].line < w[1].line));
    // No match / empty query.
    assert!(term.search("").is_empty());
    assert!(term.search("not-present").is_empty());
    // Reveal moves the viewport so the oldest match is visible and its
    // viewport row matches where the selection would be drawn.
    let row = term.reveal_line(matches[0].line);
    assert!((0..term.rows() as isize).contains(&row), "row {row}");
    assert_eq!(term.viewport_row_of_line(matches[0].line), row);
    // Combining marks are part of their cell: searching the composed
    // query finds the cluster at its base cell.
    parser.advance(&mut term, b"cafe\xcc\x81 done");
    let cluster = term.search("e\u{0301} d");
    assert_eq!(cluster.len(), 1, "cluster matches: {cluster:?}");
}

#[test]
fn history_line_limit_trims_oldest_lines() {
    let mut term = Terminal::new(10, 2);
    term.set_history_line_limit(3);
    let mut parser = crate::parser::VtParser::new();
    for i in 0..10 {
        parser.advance(&mut term, format!("line{i}\r\n").as_bytes());
    }
    assert!(
        term.history.len() <= 3,
        "history lines: {}",
        term.history.len()
    );
    assert_eq!(term.history_line_limit(), 3);
}
