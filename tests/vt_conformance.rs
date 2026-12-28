//! Automated VT sequence conformance matrices.
//!
//! These tests drive the real byte parser into the real terminal state for
//! each family of control sequences (CSI, OSC, DCS, APC/PM/SOS), DEC/ANSI
//! mode transitions, cursor save/restore, scroll regions, SGR/charsets and
//! mouse/focus/paste mode reporting. They are deliberately deterministic and
//! independent of windowing, so the same expectations run on every platform.

use vexterm::config;
use vexterm::parser::VtParser;
use vexterm::terminal::{
    ClipboardRequest, ClipboardSelection, Color, CursorShape, MouseTracking, Rgb, Terminal,
    UnderlineStyle,
};

fn fresh(cols: usize, rows: usize) -> (Terminal, VtParser) {
    (Terminal::new(cols, rows), VtParser::new())
}

fn feed(term: &mut Terminal, parser: &mut VtParser, bytes: &[u8]) {
    parser.advance(term, bytes);
}

fn line(term: &Terminal, row: usize) -> String {
    term.line(row)
        .unwrap_or(&[])
        .iter()
        .map(|cell| cell.ch)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn raw_line(term: &Terminal, row: usize) -> String {
    term.line(row)
        .unwrap_or(&[])
        .iter()
        .map(|cell| cell.ch)
        .collect()
}

fn fill_rows(term: &mut Terminal, parser: &mut VtParser, text: &str) {
    for (row, ch) in text.chars().enumerate() {
        let seq = format!("\x1b[{};1H{}", row + 1, ch);
        feed(term, parser, seq.as_bytes());
    }
}

// ---------------------------------------------------------------------------
// CSI matrices
// ---------------------------------------------------------------------------

#[test]
fn csi_cursor_addressing_and_movement_matrix() {
    let (mut term, mut parser) = fresh(12, 6);
    feed(&mut term, &mut parser, b"\x1b[3;5H");
    assert_eq!(term.cursor(), (4, 2));
    feed(&mut term, &mut parser, b"\x1b[2A");
    assert_eq!(term.cursor(), (4, 0));
    feed(&mut term, &mut parser, b"\x1b[4B");
    assert_eq!(term.cursor(), (4, 4));
    feed(&mut term, &mut parser, b"\x1b[3C");
    assert_eq!(term.cursor(), (7, 4));
    feed(&mut term, &mut parser, b"\x1b[2D");
    assert_eq!(term.cursor(), (5, 4));
    feed(&mut term, &mut parser, b"\x1b[2E");
    assert_eq!(term.cursor(), (0, 5));
    feed(&mut term, &mut parser, b"\x1b[2F");
    assert_eq!(term.cursor(), (0, 3));
    feed(&mut term, &mut parser, b"\x1b[5G");
    assert_eq!(term.cursor(), (4, 3));
    feed(&mut term, &mut parser, b"\x1b[4d");
    assert_eq!(term.cursor(), (4, 3));
    feed(&mut term, &mut parser, b"\x1b[6d");
    assert_eq!(term.cursor(), (4, 5));
    feed(&mut term, &mut parser, b"\x1b[3`");
    assert_eq!(term.cursor(), (2, 5));
    feed(&mut term, &mut parser, b"\x1b[2;3f");
    assert_eq!(term.cursor(), (2, 1));
    // Defaults and clamping.
    feed(&mut term, &mut parser, b"\x1b[H");
    assert_eq!(term.cursor(), (0, 0));
    feed(&mut term, &mut parser, b"\x1b[0;0H");
    assert_eq!(term.cursor(), (0, 0));
    feed(&mut term, &mut parser, b"\x1b[99;99H");
    assert_eq!(term.cursor(), (11, 5));
    feed(&mut term, &mut parser, b"\x1b[3;3H\x1b[0A\x1b[0C");
    assert_eq!(term.cursor(), (3, 1));
}

#[test]
fn csi_erase_display_and_line_matrix() {
    let (mut term, mut parser) = fresh(6, 2);
    feed(&mut term, &mut parser, b"abcdef\r\n123456");
    feed(&mut term, &mut parser, b"\x1b[1;4H\x1b[K");
    assert_eq!(raw_line(&term, 0), "abc   ");
    assert_eq!(raw_line(&term, 1), "123456");

    feed(&mut term, &mut parser, b"\x1b[1;1Habcdef\x1b[1;4H\x1b[1K");
    assert_eq!(raw_line(&term, 0), "    ef");

    feed(&mut term, &mut parser, b"\x1b[2K");
    assert_eq!(raw_line(&term, 0), "      ");

    // ED 0: from cursor to end of screen (current row + rows below).
    feed(
        &mut term,
        &mut parser,
        b"\x1b[1;1Habcdef\x1b[2;1H123456\x1b[1;3H\x1b[0J",
    );
    assert_eq!(raw_line(&term, 0), "ab    ");
    assert_eq!(raw_line(&term, 1), "      ");

    // ED 1: from start of screen through cursor.
    feed(&mut term, &mut parser, b"\x1b[1;1Habcdef\x1b[2;1H123456");
    feed(&mut term, &mut parser, b"\x1b[1;3H\x1b[1J");
    assert_eq!(raw_line(&term, 0), "   def");
    assert_eq!(raw_line(&term, 1), "123456");

    // ED 2: whole screen.
    feed(&mut term, &mut parser, b"\x1b[2J");
    assert!(raw_line(&term, 0).trim().is_empty());
    assert!(raw_line(&term, 1).trim().is_empty());
}

#[test]
fn csi_erase_scrollback_and_ignored_parameters() {
    let (mut term, mut parser) = fresh(4, 2);
    feed(&mut term, &mut parser, b"A\r\nB\r\nC");
    assert!(term.scroll_view(1));
    feed(&mut term, &mut parser, b"\x1b[3J");
    assert!(!term.scroll_view(1), "ED 3 must clear scrollback");
    // Invalid ED/EL selectors are no-ops and leave text alone.
    feed(&mut term, &mut parser, b"\x1b[1;1Hok\x1b[9J\x1b[9K");
    assert_eq!(line(&term, 0), "ok");
}

#[test]
fn csi_insert_delete_erase_and_repeat_matrix() {
    let (mut term, mut parser) = fresh(6, 3);
    // ICH: insert 2 blanks at column 2 (0-based), dropping the right edge.
    feed(&mut term, &mut parser, b"abcdef\x1b[1;3H\x1b[2@");
    assert_eq!(raw_line(&term, 0), "ab  cd");
    // DCH: delete 2 cells starting at column 1.
    feed(&mut term, &mut parser, b"\x1b[1;1Habcdef\x1b[1;2H\x1b[2P");
    assert_eq!(raw_line(&term, 0), "adef  ");
    // ECH: blank 3 cells starting at column 2 without shifting.
    feed(&mut term, &mut parser, b"\x1b[1;1Habcdef\x1b[1;3H\x1b[3X");
    assert_eq!(raw_line(&term, 0), "ab   f");
    // REP repeats the last graphic character count times.
    feed(&mut term, &mut parser, b"\x1b[2;1Hx\x1b[4b");
    assert_eq!(line(&term, 1), "xxxxx");
    // Zero/default counts are one cell; oversized counts clamp.
    feed(&mut term, &mut parser, b"\x1b[3;1Habcdef\x1b[3;1H\x1b[0@");
    assert_eq!(raw_line(&term, 2), " abcde");
}

#[test]
fn csi_tabulation_and_alignment_matrix() {
    let (mut term, mut parser) = fresh(24, 3);
    feed(&mut term, &mut parser, b"\x1b[3I");
    assert_eq!(term.cursor(), (23, 0));
    feed(&mut term, &mut parser, b"\x1b[Z");
    assert_eq!(term.cursor(), (16, 0));
    feed(&mut term, &mut parser, b"\x1b[1;3H\x1bH\x1b[1;1H\t");
    assert_eq!(term.cursor(), (2, 0));
    feed(&mut term, &mut parser, b"\x1b[3g");
    feed(&mut term, &mut parser, b"\x1b[1;1H\t");
    assert_eq!(term.cursor(), (23, 0));
    let (mut term, mut parser) = fresh(4, 2);
    feed(&mut term, &mut parser, b"\x1b[31m\x1b#8");
    assert!(term.line(0).unwrap().iter().all(|cell| cell.ch == 'E'));
    assert!(term.line(1).unwrap().iter().all(|cell| cell.ch == 'E'));
    assert_eq!(term.line(0).unwrap()[0].style.fg, Color::DefaultFg);
}

// ---------------------------------------------------------------------------
// OSC matrices
// ---------------------------------------------------------------------------

#[test]
fn osc_title_terminators_and_sanitising_matrix() {
    let (mut term, mut parser) = fresh(10, 2);
    feed(&mut term, &mut parser, b"\x1b]0;zero\x07");
    assert_eq!(term.title(), "zero");
    feed(&mut term, &mut parser, b"\x1b]2;two\x1b\\");
    assert_eq!(term.title(), "two");
    // C1 ST (0x9c) terminates OSC too, both in Ground and pending-ESC.
    feed(&mut term, &mut parser, b"\x1b]2;c1\x9c");
    assert_eq!(term.title(), "c1");
    feed(&mut term, &mut parser, b"\x1b]2;pending\x1b\x9c");
    assert_eq!(term.title(), "pending");
    // Control characters are removed; empty titles do not clear the title.
    feed(&mut term, &mut parser, b"\x1b]2;bad\x1b[31mtitle\x07");
    assert_eq!(term.title(), "bad[31mtitle");
    feed(&mut term, &mut parser, b"\x1b]2;\x07");
    assert_eq!(term.title(), "bad[31mtitle");
    // Unknown OSC commands are ignored and terminate cleanly.
    feed(&mut term, &mut parser, b"\x1b]99;ignored\x1b\\ok");
    assert_eq!(line(&term, 0), "ok");
    // Bounded title length.
    let long = "x".repeat(400);
    feed(
        &mut term,
        &mut parser,
        format!("\x1b]2;{long}\x07").as_bytes(),
    );
    assert_eq!(term.title().chars().count(), 256);
}

#[test]
fn osc_palette_queries_overrides_and_resets_matrix() {
    let (mut term, mut parser) = fresh(10, 2);
    // BEL-terminated query replies with BEL; ST replies with ST.
    feed(&mut term, &mut parser, b"\x1b]4;1;?\x07");
    let reply = String::from_utf8(term.take_responses().concat()).unwrap();
    assert!(reply.starts_with("\x1b]4;1;rgb:"), "{reply:?}");
    assert!(reply.ends_with('\x07'));
    feed(&mut term, &mut parser, b"\x1b]10;?\x1b\\");
    let reply = String::from_utf8(term.take_responses().concat()).unwrap();
    assert!(reply.starts_with("\x1b]10;rgb:"), "{reply:?}");
    assert!(reply.ends_with("\x1b\\"));
    feed(&mut term, &mut parser, b"\x1b]11;?\x07\x1b]12;?\x07");
    let replies = term.take_responses();
    assert_eq!(replies.len(), 2);
    assert!(replies[0].starts_with(b"\x1b]11;rgb:"));
    assert!(replies[1].starts_with(b"\x1b]12;rgb:"));

    // OSC 4 set/query, palette reset, and multiple indices in one OSC.
    feed(
        &mut term,
        &mut parser,
        b"\x1b]4;1;#ff0000;2;rgb:00/80/ff\x07",
    );
    feed(&mut term, &mut parser, b"\x1b]4;1;?\x07");
    let reply = String::from_utf8(term.take_responses().concat()).unwrap();
    assert!(reply.contains("rgb:ffff/0000/0000"), "{reply:?}");
    feed(&mut term, &mut parser, b"\x1b]4;2;?\x1b\\");
    let reply = String::from_utf8(term.take_responses().concat()).unwrap();
    assert!(reply.contains("rgb:0000/8080/ffff"), "{reply:?}");
    feed(&mut term, &mut parser, b"\x1b]104;1\x07");
    assert_eq!(term.resolve_color(Color::Indexed(1)), {
        // Default ANSI palette entry 1 is restored.
        vexterm::terminal::indexed_color(1)
    });
    feed(&mut term, &mut parser, b"\x1b]4;2;?\x07");
    let reply = String::from_utf8(term.take_responses().concat()).unwrap();
    assert!(reply.contains("rgb:0000/8080/ffff"));
    feed(&mut term, &mut parser, b"\x1b]104\x07");
    assert_eq!(
        term.resolve_color(Color::Indexed(2)),
        vexterm::terminal::indexed_color(2)
    );

    // OSC 10/11 overrides and 110/111 resets; invalid specs ignored.
    let default_fg = term.default_foreground();
    let default_bg = term.default_background();
    feed(
        &mut term,
        &mut parser,
        b"\x1b]10;#123456\x07\x1b]11;rgb:aa/bb/cc\x07",
    );
    assert_eq!(term.default_foreground(), Rgb::new(0x12, 0x34, 0x56));
    assert_eq!(term.default_background(), Rgb::new(0xaa, 0xbb, 0xcc));
    feed(&mut term, &mut parser, b"\x1b]10;not-a-color\x07");
    assert_eq!(term.default_foreground(), Rgb::new(0x12, 0x34, 0x56));
    feed(&mut term, &mut parser, b"\x1b]110\x07\x1b]111\x07");
    assert_eq!(term.default_foreground(), default_fg);
    assert_eq!(term.default_background(), default_bg);
    assert!(term.take_responses().is_empty());
}

#[test]
fn osc52_clipboard_matrix_and_ignored_payloads() {
    let (mut term, mut parser) = fresh(10, 2);
    feed(&mut term, &mut parser, b"\x1b]52;c;SGVsbG8=\x07");
    feed(&mut term, &mut parser, b"\x1b]52;p;?\x1b\\");
    assert_eq!(
        term.take_clipboard_requests(),
        vec![
            ClipboardRequest::Set {
                selection: ClipboardSelection::Clipboard,
                text: "Hello".to_owned(),
            },
            ClipboardRequest::Get {
                selection: ClipboardSelection::Primary,
            },
        ]
    );
    // Malformed base64, non-UTF-8, unknown selection and invalid padding.
    feed(
        &mut term,
        &mut parser,
        b"\x1b]52;c;@@==\x07\x1b]52;c;/w==\x07\x1b]52;x;SGVsbG8=\x07\x1b]52;c;SGVsbG8\x07",
    );
    assert!(term.take_clipboard_requests().is_empty());
}

// ---------------------------------------------------------------------------
// DCS / APC / PM / SOS matrices
// ---------------------------------------------------------------------------

#[test]
fn decrqss_status_report_matrix() {
    let (mut term, mut parser) = fresh(10, 4);
    feed(&mut term, &mut parser, b"\x1b[5 q\x1b[31m\x1b[2;3r");
    term.take_responses();
    for (request, expected) in [
        (&b"\x1bP$q\"q\x1b\\"[..], &b"\x1bP1$r\x1b[5 q\x1b\\"[..]),
        (&b"\x1bP$qm\x9c"[..], &b"\x1bP1$r\x1b[31;49m\x1b\\"[..]),
        (&b"\x1bP$qr\x1b\\"[..], &b"\x1bP1$r\x1b[2;3r\x1b\\"[..]),
    ] {
        feed(&mut term, &mut parser, request);
        let responses = term.take_responses();
        assert!(
            responses.iter().any(|response| response == expected),
            "{request:?} -> {responses:?}, wanted {expected:?}"
        );
    }
    // Unknown/malformed requests answer with the invalid form, never a valid one.
    for request in [
        &b"\x1bP$q\"x\x1b\\"[..],
        &b"\x1bP$q\x1b\\"[..],
        &b"\x1bP$q$m\x1b\\"[..],
        &b"\x1bP$q\x1b\x9c"[..],
    ] {
        feed(&mut term, &mut parser, request);
        let responses = term.take_responses();
        assert!(
            responses.iter().all(|r| r == b"\x1bP0$r\x1b\\"),
            "{responses:?}"
        );
    }
}

#[test]
fn dcs_apc_pm_sos_are_ignored_without_leaking_payload_or_text() {
    let (mut term, mut parser) = fresh(20, 3);
    // Non-sixel DCS, APC, PM and SOS all consume their payload through ST
    // (ESC backslash or C1 ST) and then resume normal text.
    feed(
        &mut term,
        &mut parser,
        b"\x1bP1$rignored\x1b\\A\x1b_apc payload\x1b\\B\x1b^pm payload\x9cC\x1b_Xsos\x1b\\D",
    );
    assert_eq!(line(&term, 0), "ABCD");
    // CAN and SUB abort each string type and following text renders.
    for (open, abort) in [
        (&b"\x1b_hidden"[..], 0x18u8),
        (&b"\x1b^hidden"[..], 0x1au8),
        (&b"\x1bXhidden"[..], 0x18u8),
        (&b"\x1bPignored"[..], 0x1au8),
    ] {
        let (mut term, mut parser) = fresh(20, 2);
        feed(&mut term, &mut parser, open);
        feed(&mut term, &mut parser, &[abort]);
        feed(&mut term, &mut parser, b"shown");
        assert_eq!(line(&term, 0), "shown", "abort for {open:?}");
    }
}

#[test]
fn sixel_dcs_places_image_and_advances_text_below_it() {
    let (mut term, mut parser) = fresh(10, 10);
    term.set_cell_height_px(20);
    feed(&mut term, &mut parser, b"\x1bPq#1;2;100;0;0#1~~\x1b\\after");
    assert_eq!(term.images().len(), 1);
    let image = &term.images()[0];
    assert_eq!(
        (image.col, image.row, image.width, image.height),
        (0, 0, 2, 6)
    );
    assert_eq!(line(&term, 1), "after");
    assert_eq!(term.cursor(), (5, 1));
    // Truncated or oversized sixel payloads are safely dropped.
    let (mut term, mut parser) = fresh(10, 10);
    let mut payload = b"\x1bPq".to_vec();
    payload.extend(std::iter::repeat_n(b'~', 300 * 1024));
    payload.extend_from_slice(b"\x1b\\ok");
    feed(&mut term, &mut parser, &payload);
    assert!(term.images().is_empty());
    assert_eq!(line(&term, 0), "ok");
}

// ---------------------------------------------------------------------------
// DEC private and ANSI mode transitions
// ---------------------------------------------------------------------------

#[test]
fn dec_private_mode_transitions_and_reset_matrix() {
    let (mut term, mut parser) = fresh(10, 4);
    feed(&mut term, &mut parser, b"\x1b[?1h");
    assert!(term.app_cursor_keys());
    feed(&mut term, &mut parser, b"\x1b[?1l");
    assert!(!term.app_cursor_keys());

    feed(&mut term, &mut parser, b"\x1b[?5h");
    assert!(term.reverse_video());
    feed(&mut term, &mut parser, b"\x1b[?5l");
    assert!(!term.reverse_video());

    feed(&mut term, &mut parser, b"\x1b[?25l");
    assert!(!term.cursor_visible());
    feed(&mut term, &mut parser, b"\x1b[?25h");
    assert!(term.cursor_visible());

    feed(&mut term, &mut parser, b"\x1b[?1004h\x1b[?2004h");
    assert!(term.focus_reporting());
    assert!(term.bracketed_paste());
    feed(&mut term, &mut parser, b"\x1b[?1004l\x1b[?2004l");
    assert!(!term.focus_reporting());
    assert!(!term.bracketed_paste());

    // Mouse tracking modes are mutually exclusive; disabling a mode that is
    // not active leaves the active mode alone.
    feed(&mut term, &mut parser, b"\x1b[?9h");
    assert_eq!(term.mouse_tracking(), MouseTracking::X10);
    feed(&mut term, &mut parser, b"\x1b[?1000h\x1b[?9l");
    assert_eq!(term.mouse_tracking(), MouseTracking::Normal);
    feed(&mut term, &mut parser, b"\x1b[?1002h\x1b[?1000l");
    assert_eq!(term.mouse_tracking(), MouseTracking::ButtonEvent);
    feed(&mut term, &mut parser, b"\x1b[?1003h");
    assert_eq!(term.mouse_tracking(), MouseTracking::AnyEvent);
    feed(&mut term, &mut parser, b"\x1b[?1006;1003l");
    assert_eq!(term.mouse_tracking(), MouseTracking::Disabled);
    // Combined multi-parameter set and reset.
    feed(&mut term, &mut parser, b"\x1b[?1006;1000;1004;2004h");
    assert_eq!(term.mouse_tracking(), MouseTracking::Normal);
    assert!(term.focus_reporting());
    assert!(term.bracketed_paste());
    assert_eq!(
        term.report_mouse(0, 0, 0, false, false).unwrap(),
        b"\x1b[<0;1;1M".to_vec()
    );
    feed(&mut term, &mut parser, b"\x1b[?1006;1000;1004;2004l");
    assert_eq!(term.mouse_tracking(), MouseTracking::Disabled);
    assert_eq!(term.report_mouse(0, 0, 0, false, false), None);

    // Cursor styles 0..6 and invalid style leave shape unchanged.
    for (code, shape, blink) in [
        (1u16, CursorShape::Block, true),
        (2, CursorShape::Block, false),
        (3, CursorShape::Underline, true),
        (4, CursorShape::Underline, false),
        (5, CursorShape::Bar, true),
        (6, CursorShape::Bar, false),
    ] {
        feed(&mut term, &mut parser, format!("\x1b[{code} q").as_bytes());
        assert_eq!(term.cursor_shape(), shape, "DECSCUSR {code}");
        assert_eq!(term.cursor_blinking(), blink, "DECSCUSR {code}");
    }
    feed(&mut term, &mut parser, b"\x1b[5 q\x1b[99 q");
    assert_eq!(term.cursor_shape(), CursorShape::Bar);
    feed(&mut term, &mut parser, b"\x1b[0 q");
    assert_eq!(term.cursor_shape(), CursorShape::Block);
    assert!(term.cursor_blinking());

    // Unknown private modes are ignored, including private 4.
    feed(&mut term, &mut parser, b"\x1b[?4h\x1b[?9999h");
    assert!(!term.insert_mode());

    // RIS resets every mode, palette override, title, alt screen and style.
    feed(
        &mut term,
        &mut parser,
        b"\x1b[?1h\x1b[?5h\x1b[?6h\x1b[?7l\x1b[?25l\x1b[?1004h\x1b[?2004h\x1b[?1049h\x1b[31mT\x1b]2;title\x07",
    );
    feed(&mut term, &mut parser, b"\x1bc");
    assert!(!term.app_cursor_keys());
    assert!(!term.reverse_video());
    assert!(term.cursor_visible());
    assert!(!term.focus_reporting());
    assert!(!term.bracketed_paste());
    assert_eq!(term.mouse_tracking(), MouseTracking::Disabled);
    assert_eq!(term.title(), vexterm::config::APP_NAME);
    assert_eq!(term.line(0).unwrap()[0].ch, ' ');
    assert_eq!(term.cursor(), (0, 0));
}

#[test]
fn ansi_modes_insert_newline_and_deccolm_sequences() {
    let (mut term, mut parser) = fresh(10, 3);
    feed(&mut term, &mut parser, b"\x1b[4h");
    assert!(term.insert_mode());
    feed(&mut term, &mut parser, b"abc\x1b[1;1HX");
    assert_eq!(line(&term, 0), "Xabc");
    feed(&mut term, &mut parser, b"\x1b[4l");
    assert!(!term.insert_mode());
    feed(&mut term, &mut parser, b"\x1b[1;2HY");
    assert_eq!(line(&term, 0), "XYbc");

    feed(&mut term, &mut parser, b"\x1b[20h");
    assert!(term.newline_mode());
    feed(&mut term, &mut parser, b"\x1b[2;1H\x1b[31m\n");
    assert_eq!(term.cursor(), (0, 2));
    assert_eq!(line(&term, 0), "XYbc");
    assert_eq!(line(&term, 1), "");
    feed(&mut term, &mut parser, b"\x1b[20l");
    assert!(!term.newline_mode());

    // Unknown ANSI and private modes do not disturb state.
    feed(&mut term, &mut parser, b"\x1b[999h\x1b[?999h");
    assert_eq!(term.cursor(), (0, 2));

    // DECCOLM (private mode 3) clears, resets margins and homes even on reset.
    feed(&mut term, &mut parser, b"\x1b[2;3r\x1b[5;5Htext\x1b[?3h");
    assert_eq!(term.cursor(), (0, 0));
    assert!(raw_line(&term, 2).trim().is_empty());
    feed(&mut term, &mut parser, b"\x1b[3;1H\n");
    assert_eq!(term.cursor(), (0, 2));
}

#[test]
fn alternate_screen_modes_47_1047_1048_1049_matrix() {
    let (mut term, mut parser) = fresh(8, 3);
    feed(&mut term, &mut parser, b"P\x1b[2;4H");
    feed(&mut term, &mut parser, b"\x1b[?47hA\x1b[?47l");
    assert_eq!(line(&term, 0), "P");
    feed(&mut term, &mut parser, b"\x1b[?47h");
    assert_eq!(line(&term, 0), "A");
    feed(&mut term, &mut parser, b"\x1b[?47l");

    // 1047 clears alternate screen on re-entry and restores primary cursor.
    feed(&mut term, &mut parser, b"\x1b[?1047hB\x1b[?1047l");
    feed(&mut term, &mut parser, b"\x1b[?1047h");
    assert_eq!(line(&term, 0), "");
    feed(&mut term, &mut parser, b"\x1b[?1047l");

    // 1048 saves/restores cursor without switching screens.
    feed(&mut term, &mut parser, b"\x1b[?1048h\x1b[1;1H\x1b[?1048l");
    assert_eq!(term.cursor(), (3, 1));

    // 1049 saves primary state and restores it (including saved modes).
    feed(
        &mut term,
        &mut parser,
        b"\x1b[?1h\x1b[?1049h\x1b[?1lALT\x1b[?1049l",
    );
    assert_eq!(line(&term, 0), "P");
    assert_eq!(term.cursor(), (3, 1));
    // DECSC saves cursor/style/charsets/wrap/origin, not DECCKM.
    assert!(!term.app_cursor_keys());
    // Repeated set/reset of 1049 is idempotent.
    feed(
        &mut term,
        &mut parser,
        b"\x1b[?1049hONE\x1b[?1049hTWO\x1b[?1049l",
    );
    assert_eq!(line(&term, 0), "P");
}

// ---------------------------------------------------------------------------
// Cursor save/restore and scrolling regions
// ---------------------------------------------------------------------------

#[test]
fn decsc_decrc_and_csi_su_restore_cursor_style_modes_and_origin() {
    let (mut term, mut parser) = fresh(8, 6);
    feed(&mut term, &mut parser, b"\x1b[2;4r");
    feed(&mut term, &mut parser, b"\x1b[?6h");
    feed(&mut term, &mut parser, b"\x1b[2;8H");
    assert_eq!(term.cursor(), (7, 2));
    feed(&mut term, &mut parser, b"\x1b[31m\x1b[?7l\x1b7");
    feed(&mut term, &mut parser, b"\x1b[0m\x1b[?7h\x1b[?6l\x1b[1;1H");
    assert_eq!(term.cursor(), (0, 0));
    feed(&mut term, &mut parser, b"\x1b8");
    assert_eq!(term.cursor(), (7, 2));
    // Style restored: writing at the restored cell keeps red foreground.
    feed(&mut term, &mut parser, b"xy");
    // Auto-wrap restored as disabled: 'y' overwrote 'x' at the right margin
    // instead of wrapping to the next row.
    assert_eq!(raw_line(&term, 2), "       y");
    assert_eq!(raw_line(&term, 3), "        ");
    assert_eq!(term.line(2).unwrap()[7].style.fg, Color::Indexed(1));
    assert_eq!(term.cursor(), (7, 2));
    // Origin mode restored as enabled: CUP is relative to the scroll top.
    feed(&mut term, &mut parser, b"\x1b[1;1H");
    assert_eq!(term.cursor(), (0, 1));

    // CSI s / CSI u follow the same save/restore semantics.
    feed(&mut term, &mut parser, b"\x1b[?6h");
    feed(&mut term, &mut parser, b"\x1b[2;4H\x1b[1;3H\x1b[s");
    feed(&mut term, &mut parser, b"\x1b[?6l\x1b[1;1H\x1b[u");
    assert_eq!(term.cursor(), (2, 1));
    feed(&mut term, &mut parser, b"\x1b[1;1H");
    assert_eq!(term.cursor(), (0, 1), "origin mode restored by CSI u");
}

#[test]
fn scroll_region_linefeed_reverse_index_and_region_ops_matrix() {
    // LF at the bottom margin scrolls only the region.
    let (mut term, mut parser) = fresh(5, 5);
    fill_rows(&mut term, &mut parser, "abcde");
    feed(&mut term, &mut parser, b"\x1b[2;4r\x1b[2;1H1\r\n2\r\n3\r\n");
    assert_eq!(line(&term, 0), "a");
    assert_eq!(line(&term, 1), "2");
    assert_eq!(line(&term, 2), "3");
    assert_eq!(line(&term, 3), "");
    assert_eq!(line(&term, 4), "e");

    // RI at the top margin scrolls the region down.
    let (mut term, mut parser) = fresh(5, 5);
    fill_rows(&mut term, &mut parser, "abcde");
    feed(&mut term, &mut parser, b"\x1b[2;4r\x1b[2;1H\x1bM");
    assert_eq!(line(&term, 0), "a");
    assert_eq!(line(&term, 1), "");
    assert_eq!(line(&term, 2), "b");
    assert_eq!(line(&term, 3), "c");
    assert_eq!(line(&term, 4), "e");

    // SU/SD scroll the region regardless of cursor row.
    let (mut term, mut parser) = fresh(5, 5);
    fill_rows(&mut term, &mut parser, "abcde");
    feed(&mut term, &mut parser, b"\x1b[2;4r\x1b[2S");
    assert_eq!(line(&term, 0), "a");
    assert_eq!(line(&term, 1), "d");
    assert_eq!(line(&term, 2), "");
    assert_eq!(line(&term, 3), "");
    assert_eq!(line(&term, 4), "e");
    feed(&mut term, &mut parser, b"\x1b[1T");
    assert_eq!(line(&term, 1), "");
    assert_eq!(line(&term, 2), "d");

    // IL/DL only operate when the cursor is inside the region.
    let (mut term, mut parser) = fresh(5, 5);
    fill_rows(&mut term, &mut parser, "abcde");
    feed(&mut term, &mut parser, b"\x1b[2;4r\x1b[1;1H\x1b[2L");
    assert_eq!(
        [
            line(&term, 0),
            line(&term, 1),
            line(&term, 2),
            line(&term, 3),
            line(&term, 4)
        ],
        ["a", "b", "c", "d", "e"],
        "IL above the top margin must be a no-op"
    );
    feed(&mut term, &mut parser, b"\x1b[5;1H\x1b[2M");
    assert_eq!(
        [
            line(&term, 0),
            line(&term, 1),
            line(&term, 2),
            line(&term, 3),
            line(&term, 4)
        ],
        ["a", "b", "c", "d", "e"],
        "DL below the bottom margin must be a no-op"
    );
    feed(&mut term, &mut parser, b"\x1b[2;1H\x1b[1L");
    assert_eq!(line(&term, 0), "a");
    assert_eq!(line(&term, 1), "");
    assert_eq!(line(&term, 2), "b");
    assert_eq!(line(&term, 3), "c");
    assert_eq!(line(&term, 4), "e");
    let (mut term, mut parser) = fresh(5, 5);
    fill_rows(&mut term, &mut parser, "abcde");
    feed(&mut term, &mut parser, b"\x1b[2;4r\x1b[3;1H\x1b[1M");
    assert_eq!(line(&term, 0), "a");
    assert_eq!(line(&term, 1), "b");
    assert_eq!(line(&term, 2), "d");
    assert_eq!(line(&term, 3), "");
    assert_eq!(line(&term, 4), "e");

    // Invalid margins reset to the full screen; DECSTBM homes the cursor.
    let (mut term, mut parser) = fresh(5, 5);
    fill_rows(&mut term, &mut parser, "abcde");
    feed(&mut term, &mut parser, b"\x1b[2;4r\x1b[3;3H\x1b[4;1r");
    assert_eq!(term.cursor(), (0, 0));
    feed(&mut term, &mut parser, b"\x1b[5;1H\n");
    assert_eq!(line(&term, 4), "");
    assert_eq!(line(&term, 0), "b");
}

#[test]
fn origin_mode_and_scroll_region_cursor_reporting_matrix() {
    let (mut term, mut parser) = fresh(10, 6);
    feed(&mut term, &mut parser, b"\x1b[2;4r\x1b[?6h");
    assert_eq!(term.cursor(), (0, 1));
    feed(&mut term, &mut parser, b"\x1b[1;1H");
    assert_eq!(term.cursor(), (0, 1));
    feed(&mut term, &mut parser, b"\x1b[2;3H");
    assert_eq!(term.cursor(), (2, 2));
    feed(&mut term, &mut parser, b"\x1b[99;99H");
    assert_eq!(term.cursor(), (9, 3));
    feed(&mut term, &mut parser, b"\x1b[2B");
    assert_eq!(term.cursor(), (9, 3));
    term.take_responses();
    feed(&mut term, &mut parser, b"\x1b[6n");
    assert_eq!(term.take_responses(), vec![b"\x1b[3;10R".to_vec()]);
    feed(&mut term, &mut parser, b"\x1b[?6n");
    assert_eq!(term.take_responses(), vec![b"\x1b[?3;10R".to_vec()]);
    feed(&mut term, &mut parser, b"\x1b[?6l");
    assert_eq!(term.cursor(), (0, 0));
    feed(&mut term, &mut parser, b"\x1b[2;3H");
    assert_eq!(term.cursor(), (2, 1));
}

// ---------------------------------------------------------------------------
// SGR and charset matrices
// ---------------------------------------------------------------------------

#[test]
fn sgr_matrix_attributes_colors_and_reset() {
    let (mut term, mut parser) = fresh(12, 2);
    feed(&mut term, &mut parser, b"\x1b[1;2;3;4;5;7;8;9;53;31;44mX");
    let style = term.line(0).unwrap()[0].style;
    assert!(style.bold && style.faint && style.italic && style.blink);
    assert!(style.reverse && style.invisible && style.strike && style.overline);
    assert_eq!(style.underline, UnderlineStyle::Single);
    assert_eq!(style.fg, Color::Indexed(1));
    assert_eq!(style.bg, Color::Indexed(4));
    feed(
        &mut term,
        &mut parser,
        b"\x1b[22;23;24;25;27;28;29;39;49;55;59mY",
    );
    let style = term.line(0).unwrap()[1].style;
    assert!(!style.bold && !style.faint && !style.italic && !style.blink);
    assert!(!style.reverse && !style.invisible && !style.strike && !style.overline);
    assert_eq!(style.underline, UnderlineStyle::None);
    assert_eq!(style.fg, Color::DefaultFg);
    assert_eq!(style.bg, Color::DefaultBg);
    feed(
        &mut term,
        &mut parser,
        b"\x1b[21mD\x1b[4:3mC\x1b[4:4mO\x1b[4:5mH",
    );
    assert_eq!(
        term.line(0).unwrap()[2].style.underline,
        UnderlineStyle::Double
    );
    assert_eq!(
        term.line(0).unwrap()[3].style.underline,
        UnderlineStyle::Curly
    );
    assert_eq!(
        term.line(0).unwrap()[4].style.underline,
        UnderlineStyle::Dotted
    );
    assert_eq!(
        term.line(0).unwrap()[5].style.underline,
        UnderlineStyle::Dashed
    );
    feed(
        &mut term,
        &mut parser,
        b"\x1b[38;2;10;20;30;48;5;200;58;2;1;2;3;4;9mT",
    );
    let style = term.line(0).unwrap()[6].style;
    assert_eq!(style.fg, Color::Rgb(Rgb::new(10, 20, 30)));
    assert_eq!(style.bg, Color::Indexed(200));
    assert_eq!(style.underline_color, Some(Color::Rgb(Rgb::new(1, 2, 3))));
    assert_eq!(style.underline, UnderlineStyle::Single);
    feed(&mut term, &mut parser, b"\x1b[0mZ");
    assert_eq!(term.line(0).unwrap()[7].style, Default::default());
    // Colon color forms and overlong colon subparameters.
    feed(&mut term, &mut parser, b"\x1b[38:2::12:34:56;48:5:7mQ");
    let style = term.line(0).unwrap()[8].style;
    assert_eq!(style.fg, Color::Rgb(Rgb::new(12, 34, 56)));
    assert_eq!(style.bg, Color::Indexed(7));
    feed(
        &mut term,
        &mut parser,
        b"\x1b[4:1:2:3:4:5:6:7:8mW\x1b[4:3mV",
    );
    assert_eq!(
        term.line(0).unwrap()[9].style.underline,
        UnderlineStyle::None
    );
    assert_eq!(
        term.line(0).unwrap()[10].style.underline,
        UnderlineStyle::Curly
    );
    // Private-prefixed modifyOtherKeys must not be treated as SGR.
    feed(&mut term, &mut parser, b"\x1b[0m\x1b[>4;1mU");
    assert_eq!(
        term.line(0).unwrap()[9].style.underline,
        UnderlineStyle::None
    );
    assert_eq!(
        term.line(0).unwrap()[10].style.underline,
        UnderlineStyle::Curly
    );
    // U was written after reset, so it keeps the default style.
    assert_eq!(term.line(0).unwrap()[11].style, Default::default());
}

#[test]
fn dec_special_graphics_and_readline_markers_matrix() {
    let (mut term, mut parser) = fresh(24, 3);
    feed(&mut term, &mut parser, b"\x1b(0lqk\x1b(BZ\x1b)0q\x0eq\x0fq");
    assert_eq!(line(&term, 0), "┌─┐Zq─q");
    // DECSC/DECRC restores G0/G1/GL designations and SO/SI switch them.
    feed(&mut term, &mut parser, b"\x1b[2;1H\x1b(0\x1b7\x1b(B\x1b8q");
    assert_eq!(line(&term, 1), "─");
    // Readline wrappers around SGR are consumed, but literal markers print.
    let (mut term, mut parser) = fresh(40, 2);
    feed(
        &mut term,
        &mut parser,
        b"\\[\x1b[38;2;1;2;3m\\]prompt\\[\x1b[0m\\] \\[x\\]",
    );
    assert_eq!(line(&term, 0), "prompt \\[x\\]");
    assert_eq!(
        term.line(0).unwrap()[0].style.fg,
        Color::Rgb(Rgb::new(1, 2, 3))
    );
}

// ---------------------------------------------------------------------------
// Mouse, focus and bracketed paste protocol mode interactions
// ---------------------------------------------------------------------------

#[test]
fn mouse_focus_and_brackets_modes_do_not_leak_into_sequence_parsing() {
    let (mut term, mut parser) = fresh(20, 4);
    feed(
        &mut term,
        &mut parser,
        b"\x1b[?1004h\x1b[200~paste\x1b[201~\x1b[?2004h\x1b[?1006;1000h",
    );
    assert!(term.focus_reporting());
    assert!(term.bracketed_paste());
    assert_eq!(line(&term, 0), "paste");
    assert_eq!(term.mouse_tracking(), MouseTracking::Normal);
    // Reports encode 1-based coordinates and modifier bits from the app.
    assert_eq!(
        term.report_mouse(0, 4, 2, false, false).unwrap(),
        b"\x1b[<0;5;3M".to_vec()
    );
    assert_eq!(
        term.report_mouse(28, 4, 2, true, false).unwrap(),
        b"\x1b[<28;5;3m".to_vec()
    );
    assert_eq!(
        term.report_mouse(3, 4, 2, false, true).unwrap(),
        b"\x1b[<35;5;3M".to_vec()
    );
    feed(&mut term, &mut parser, b"\x1b[?1006;1000l");
    assert_eq!(term.report_mouse(0, 4, 2, false, false), None);
    // Mode sequences remain parser-level commands, not visible text.
    assert_eq!(
        raw_line(&term, 0),
        "paste               ".chars().take(20).collect::<String>()
    );
}

#[test]
fn rep_repeats_last_scalar_including_combining_marks() {
    // REP repeats the preceding graphic character: after `a` + U+0308 the
    // last character is the combining mark, so REP stacks more marks onto
    // the same cell (bounded by the per-cell grapheme cap) instead of
    // printing new `a` cells.
    let (mut term, mut parser) = fresh(20, 3);
    feed(&mut term, &mut parser, b"a\xcc\x88\x1b[8b");
    let cells = term.line(0).expect("row 0");
    assert_eq!(cells[0].ch, 'a');
    assert_eq!(
        cells[0].combining_marks().len(),
        config::MAX_GRAPHEME_EXTENSIONS_PER_CELL
    );
    assert_eq!(cells[1].ch, ' ', "REP must not print new base cells");
    assert_eq!(term.cursor(), (1, 0));

    // After a tab, REP of the combining mark still merges into the last
    // cell and does not advance the cursor.
    let (mut term, mut parser) = fresh(20, 3);
    feed(&mut term, &mut parser, b"e\xcc\x81\t\x1b[9b");
    assert_eq!(term.cursor(), (8, 0));
    assert_eq!(line(&term, 0).trim_end(), "e");
    assert_eq!(term.line(0).expect("row 0")[0].ch, 'e');
}

#[test]
fn decaln_fills_screen_homes_cursor_and_resets_margins() {
    let (mut term, mut parser) = fresh(10, 5);
    // Shrink the scroll region, move away from home, then DECALN.
    feed(&mut term, &mut parser, b"\x1b[2;3rabc\x1b#8");
    assert_eq!(term.cursor(), (0, 0), "DECALN homes the cursor");
    for row in 0..term.rows() {
        assert!(
            term.line(row).expect("row").iter().all(|c| c.ch == 'E'),
            "row {row} must be all E"
        );
    }
    // Margins were reset: a linefeed on row 3 (the old region bottom)
    // now advances instead of scrolling the old 2..3 region.
    feed(&mut term, &mut parser, b"\x1b[3;1H\n");
    assert_eq!(term.cursor(), (0, 3));
    // And a linefeed on the last row scrolls the full screen.
    feed(&mut term, &mut parser, b"\x1b[5;1HX\n");
    // The LF at the last row scrolls the (now full-screen) region up:
    // the X line moved to row 4 (index 3) and the last row is blank.
    assert_eq!(line(&term, 3), "XEEEEEEEEE");
    assert_eq!(line(&term, 4), "");
}

#[test]
fn decrqpm_mode_reports_track_modes_and_unknowns() {
    let (mut term, mut parser) = fresh(10, 4);
    feed(&mut term, &mut parser, b"\x1b[?1004h\x1b[?2004h\x1b[4h");
    // DEC private reports: set (1), reset (2), unrecognized (0), in order
    // for a multi-mode query.
    feed(&mut term, &mut parser, b"\x1b[?1004;1006;9999$p");
    assert_eq!(
        term.take_responses(),
        vec![
            b"\x1b[?1004;1$y".to_vec(),
            b"\x1b[?1006;2$y".to_vec(),
            b"\x1b[?9999;0$y".to_vec(),
        ]
    );
    // Resetting a mode flips its report.
    feed(&mut term, &mut parser, b"\x1b[?1004l\x1b[?1004$p");
    assert_eq!(term.take_responses(), vec![b"\x1b[?1004;2$y".to_vec()]);
    // ANSI-mode reports have no `?` prefix.
    feed(&mut term, &mut parser, b"\x1b[4$p\x1b[20$p");
    assert_eq!(
        term.take_responses(),
        vec![b"\x1b[4;1$y".to_vec(), b"\x1b[20;2$y".to_vec()]
    );
    // Mouse tracking modes are mutually exclusive in reports too.
    feed(&mut term, &mut parser, b"\x1b[?1002h\x1b[?1000$p");
    assert_eq!(term.take_responses(), vec![b"\x1b[?1000;2$y".to_vec()]);
    feed(&mut term, &mut parser, b"\x1b[?1000h\x1b[?1000$p");
    assert_eq!(term.take_responses(), vec![b"\x1b[?1000;1$y".to_vec()]);
}
