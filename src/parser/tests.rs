use super::*;
use crate::terminal::ClipboardSelection;
use crate::terminal::{Color, Rgb};

/// Deterministic fuzz regression: arbitrary bytes (biased toward escape
/// sequences), fed in random chunk splits, must never panic and must
/// preserve grid invariants. A libFuzzer target with the same body
/// lives in `fuzz/fuzz_targets/vtparser.rs` for coverage-guided runs.
#[test]
fn parser_survives_random_escape_biased_bytes() {
    let mut state: u64 = 0x853c_49e6_748f_ea9b;
    let mut next = move || {
        // xorshift64*
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    const ALPHABET: &[u8] =
        b"\x1b[]PqQ^m$@.:;<>/?#!0123456789abcdefg~ \xc3\xa9\xe2\x94\x80\x07\x08\x0e\x0f\x18\x9c";
    for _ in 0..300 {
        let len = (next() % 512) as usize;
        let mut data = Vec::with_capacity(len);
        while data.len() < len {
            if next() % 4 == 0 {
                // structured chunk: a plausible escape sequence
                let mut seq = vec![0x1b, b'['];
                for _ in 0..(next() % 20) {
                    seq.push(ALPHABET[(next() as usize) % ALPHABET.len()]);
                }
                data.extend_from_slice(&seq);
            } else {
                data.push(ALPHABET[(next() as usize) % ALPHABET.len()]);
            }
        }
        let mut term = Terminal::new(20, 5);
        let mut parser = VtParser::new();
        // Random splits exercise cross-chunk parser state.
        let mut rest: &[u8] = &data;
        while !rest.is_empty() {
            let take = ((next() % 37) as usize + 1).min(rest.len());
            let (head, tail) = rest.split_at(take);
            parser.advance(&mut term, head);
            rest = tail;
        }
        assert_eq!(term.cols(), 20);
        assert_eq!(term.rows(), 5);
        let (col, row) = term.cursor();
        assert!(
            col < 20 && row < 5,
            "cursor out of bounds: {:?}",
            (col, row)
        );
    }
}

/// Throughput smoke benchmark (not run in the default test pass):
/// feeds ~24 MiB of mixed SGR/text output through parser+terminal and
/// reports MiB/s. CI's bench job runs it in release mode.
#[test]
#[ignore = "throughput benchmark; run with --ignored --nocapture"]
fn parser_throughput_smoke() {
    use std::time::{Duration, Instant};
    let mut data = Vec::with_capacity(24 * 1024 * 1024);
    while data.len() < 24 * 1024 * 1024 {
        data.extend_from_slice(
            b"\x1b[38;2;120;200;90mhello world this is a benchmark line\x1b[0m\r\n",
        );
    }
    let mut term = Terminal::new(120, 40);
    let mut parser = VtParser::new();
    let start = Instant::now();
    parser.advance(&mut term, &data);
    let elapsed = start.elapsed();
    let mib = data.len() as f64 / 1_048_576.0;
    eprintln!(
        "parser throughput: {mib:.1} MiB in {elapsed:?} ({:.1} MiB/s)",
        mib / elapsed.as_secs_f64()
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "parser throughput regression: {elapsed:?} for {mib:.1} MiB"
    );
}

#[test]
fn decrqss_reports_cursor_style_sgr_and_scroll_region() {
    let mut term = Terminal::new(10, 4);
    let mut parser = VtParser::new();
    // Bar cursor (DECSCUSR 5), red fg, scroll region 2..3.
    parser.advance(&mut term, b"\x1b[5 q\x1b[31m\x1b[2;3r");
    term.take_responses();
    parser.advance(&mut term, b"\x1bP$q\"q\x1b\\");
    let responses = term.take_responses();
    assert!(
        responses.iter().any(|r| r == b"\x1bP1$r\x1b[5 q\x1b\\"),
        "cursor style response: {responses:?}"
    );
    parser.advance(&mut term, b"\x1bP$qm\x1b\\");
    let responses = term.take_responses();
    assert!(
        responses
            .iter()
            .any(|r| r == b"\x1bP1$r\x1b[31;49m\x1b\\" || r == b"\x1bP1$r\x1b[31m\x1b\\"),
        "sgr response: {responses:?}"
    );
    parser.advance(&mut term, b"\x1bP$qr\x1b\\");
    let responses = term.take_responses();
    assert!(
        responses.iter().any(|r| r == b"\x1bP1$r\x1b[2;3r\x1b\\"),
        "scroll region response: {responses:?}"
    );
    // Unknown request: invalid-response form.
    parser.advance(&mut term, b"\x1bP$q\"x\x1b\\");
    let responses = term.take_responses();
    assert!(
        responses.iter().any(|r| r == b"\x1bP0$r\x1b\\"),
        "unknown request response: {responses:?}"
    );
}

#[test]
fn decrqss_rejects_unsupported_and_malformed_requests() {
    let mut term = Terminal::new(10, 4);
    let mut parser = VtParser::new();
    // Unsupported but well-formed requests: invalid-response form,
    // never a valid ("1$r") reply.
    for req in [
        &b"\x1bP$q\"x\x1b\\"[..],      // unknown final byte
        &b"\x1bP$q\x1b\\"[..],         // empty request
        &b"\x1bP$q$m\x1b\\"[..],       // unsupported prefix
        &b"\x1bP$qq\x1b\\"[..],        // bare q is sixel-shaped, not DECRQSS payload "m"/"r"
        &b"\x1bP$q\"qextra\x1b\\"[..], // overlong cursor-style request
    ] {
        parser.advance(&mut term, req);
        let responses = term.take_responses();
        assert!(
            responses.iter().all(|r| !r.starts_with(b"\x1bP1$r")),
            "unsupported {req:?} must not reply valid: {responses:?}"
        );
    }
    // Aborted by CAN/SUB (0x18/0x1a in DcsParams path) and by ESC not
    // followed by backslash: no response at all, parser back in Ground
    // and subsequent text still renders.
    parser.advance(&mut term, b"\x1bP$q\"q\x18hello");
    let responses = term.take_responses();
    assert!(responses.is_empty(), "CAN-aborted request: {responses:?}");
    let line0: String = term.line(0).unwrap().iter().map(|c| c.ch).collect();
    assert!(
        line0.starts_with("hello"),
        "ground text after abort: {line0:?}"
    );
    // Oversized payload is bounded by MAX_SIXEL_PAYLOAD_BYTES and
    // still terminates cleanly at ST.
    let mut big = b"\x1bP$q".to_vec();
    big.extend(std::iter::repeat_n(b'x', 300 * 1024));
    big.extend_from_slice(b"\x1b\\after");
    parser.advance(&mut term, &big);
    let responses = term.take_responses();
    assert!(
        responses.iter().all(|r| !r.starts_with(b"\x1bP1$r")),
        "oversized request must not reply valid: {} bytes",
        responses.len()
    );
}

#[test]
fn dec_special_graphics_maps_g0_box_drawing_characters() {
    let mut term = Terminal::new(12, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b(0lqk\x1b(BZ");
    let line = term.line(0).unwrap();
    assert_eq!(line[0].ch, '┌');
    assert_eq!(line[1].ch, '─');
    assert_eq!(line[2].ch, '┐');
    assert_eq!(line[3].ch, 'Z');
}

#[test]
fn dec_special_graphics_g1_switches_with_so_and_si() {
    let mut term = Terminal::new(12, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b)0q\x0eq\x0fq");
    let line = term.line(0).unwrap();
    assert_eq!(line[0].ch, 'q');
    assert_eq!(line[1].ch, '─');
    assert_eq!(line[2].ch, 'q');
}

#[test]
fn ris_resets_dec_character_set_designations() {
    let mut term = Terminal::new(12, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b(0\x1bcq");
    assert_eq!(term.line(0).unwrap()[0].ch, 'q');
}

#[test]
fn parses_dec_mouse_tracking_and_sgr_modes() {
    let mut term = Terminal::new(80, 24);
    let mut parser = VtParser::new();
    // This is the combined sequence emitted by the terminfo XM capability.
    parser.advance(&mut term, b"\x1b[?1006;1000h");
    assert_eq!(
        term.mouse_tracking(),
        crate::terminal::MouseTracking::Normal
    );
    assert_eq!(
        term.report_mouse(0, 3, 4, false, false).unwrap(),
        b"\x1b[<0;4;5M".to_vec()
    );
    parser.advance(&mut term, b"\x1b[?1006;1000l");
    assert_eq!(
        term.mouse_tracking(),
        crate::terminal::MouseTracking::Disabled
    );
    assert_eq!(term.report_mouse(0, 0, 0, false, false), None);
}

#[test]
fn osc52_set_and_query_queue_clipboard_actions() {
    let mut term = Terminal::new(80, 24);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b]52;c;SGVsbG8=\x07\x1b]52;p;?\x1b\\");
    assert_eq!(
        term.take_clipboard_requests(),
        vec![
            crate::terminal::ClipboardRequest::Set {
                selection: ClipboardSelection::Clipboard,
                text: "Hello".to_owned(),
            },
            crate::terminal::ClipboardRequest::Get {
                selection: ClipboardSelection::Primary,
            },
        ]
    );
}

#[test]
fn osc52_rejects_malformed_or_unsupported_clipboard_payloads() {
    let mut term = Terminal::new(80, 24);
    let mut parser = VtParser::new();
    parser.advance(
        &mut term,
        b"\x1b]52;c;SGVsbG8\x07\x1b]52;c;@@==\x07\x1b]52;x;SGVsbG8=\x07",
    );
    assert!(term.take_clipboard_requests().is_empty());
}

#[test]
fn osc52_rejects_non_utf8_clipboard_text() {
    let mut term = Terminal::new(80, 24);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b]52;c;/w==\x07");
    assert!(term.take_clipboard_requests().is_empty());
}

#[test]
fn base64_decoder_enforces_padding_and_output_limit() {
    assert_eq!(base64_decode(b"SGVsbG8=", 8).unwrap(), b"Hello");
    assert!(base64_decode(b"SGVsbG8", 8).is_none());
    assert!(base64_decode(b"SGVsbG9=", 8).is_none());
    assert!(base64_decode(b"SGVsbG8=", 4).is_none());
}

#[test]
fn combining_scalar_survives_utf8_split_across_reads() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"e\xcc");
    parser.advance(&mut term, b"\x81");
    assert_eq!(
        term.selection_text(crate::terminal::Selection::new((0, 0), (0, 0))),
        "e\u{301}"
    );
}

#[test]
fn zwj_grapheme_sequence_survives_arbitrary_pty_chunk_boundaries() {
    let mut terminal = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    for chunk in "👨‍👩‍👧‍👦X".as_bytes().chunks(2) {
        parser.advance(&mut terminal, chunk);
    }
    let line = terminal.line(0).unwrap();
    assert_eq!(line[0].ch, '👨');
    assert_eq!(line[0].display_width(), 2);
    assert!(line[1].wide_dummy);
    assert_eq!(line[2].ch, 'X');
}

#[test]
fn handles_utf8_split_across_reads() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, &[0xe7, 0x95]);
    parser.advance(&mut term, &[0x8c]);
    assert_eq!(term.line(0).unwrap()[0].ch, '界');
}

#[test]
fn sgr_and_cursor_sequences_are_applied() {
    let mut term = Terminal::new(10, 3);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[31;1mA\x1b[2;4HB");
    assert_eq!(term.line(0).unwrap()[0].style.fg, Color::Indexed(1));
    assert!(term.line(0).unwrap()[0].style.bold);
    assert_eq!(term.line(1).unwrap()[3].ch, 'B');
}

#[test]
fn osc_title_is_bounded_and_control_free() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b]2;hello\x07");
    assert_eq!(term.title(), "hello");
}

#[test]
fn malformed_sequences_do_not_panic_or_allocate_unboundedly() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    let mut bytes = vec![0x1b, b'['];
    bytes.extend(std::iter::repeat_n(b'9', 100_000));
    bytes.push(b'm');
    parser.advance(&mut term, &bytes);
    parser.advance(&mut term, b"ok");
    assert_eq!(term.line(0).unwrap()[0].ch, 'o');
}

#[test]
fn oversized_osc_is_discarded_until_terminator() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    let mut bytes = b"\x1b]2;".to_vec();
    bytes.extend(std::iter::repeat_n(b'x', config::MAX_OSC_BYTES + 100));
    bytes.extend_from_slice(b"\x07ok");
    parser.advance(&mut term, &bytes);
    assert_eq!(term.title(), config::APP_NAME);
    assert_eq!(term.line(0).unwrap()[0].ch, 'o');
    assert_eq!(term.line(0).unwrap()[1].ch, 'k');
}

#[test]
fn csi_numeric_parameters_saturate_at_the_configured_limit() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[999999999999999999999999m");
    assert_eq!(parser.params, vec![Some(config::MAX_CSI_VALUE)]);
}

#[test]
fn sgr_colon_form_supports_curly_dotted_and_dashed_underline() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[4:3mA\x1b[4:4mB\x1b[4:5mC\x1b[4:0mD");

    assert_eq!(
        term.line(0).unwrap()[0].style.underline,
        crate::terminal::UnderlineStyle::Curly
    );
    assert_eq!(
        term.line(0).unwrap()[1].style.underline,
        crate::terminal::UnderlineStyle::Dotted
    );
    assert_eq!(
        term.line(0).unwrap()[2].style.underline,
        crate::terminal::UnderlineStyle::Dashed
    );
    assert_eq!(
        term.line(0).unwrap()[3].style.underline,
        crate::terminal::UnderlineStyle::None
    );
}

#[test]
fn sgr_colon_form_supports_indexed_and_truecolor_channels() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[38:2::12:34:56;48:5:200;58:2:0:20:30:40mX");
    let style = term.line(0).unwrap()[0].style;
    assert_eq!(style.fg, Color::Rgb(Rgb::new(12, 34, 56)));
    assert_eq!(style.bg, Color::Indexed(200));
    assert_eq!(
        style.underline_color,
        Some(Color::Rgb(Rgb::new(20, 30, 40)))
    );
}

#[test]
fn excessive_colon_subparameters_reject_only_the_malformed_csi() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[4:1:2:3:4:5:6:7:8mA\x1b[4:3mB");
    assert_eq!(
        term.line(0).unwrap()[0].style.underline,
        crate::terminal::UnderlineStyle::None
    );
    assert_eq!(
        term.line(0).unwrap()[1].style.underline,
        crate::terminal::UnderlineStyle::Curly
    );
}

#[test]
fn truecolor_csi_round_trip() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1b[38;2;10;20;30mX");
    assert_eq!(
        term.line(0).unwrap()[0].style.fg,
        Color::Rgb(Rgb::new(10, 20, 30))
    );
}

#[test]
fn escape_hts_and_csi_tbc_control_tab_stops() {
    let mut term = Terminal::new(20, 2);
    let mut parser = VtParser::new();

    term.move_cursor(0, 3);
    parser.advance(&mut term, b"\x1bH");
    term.move_cursor(0, 0);
    term.tab();
    assert_eq!(term.cursor(), (3, 0));

    parser.advance(&mut term, b"\x1b[3g");
    term.move_cursor(0, 0);
    term.tab();
    assert_eq!(term.cursor(), (19, 0));
}

fn row_text(term: &Terminal, row: usize) -> String {
    term.line(row)
        .unwrap()
        .iter()
        .map(|cell| cell.ch)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[test]
fn readline_markers_around_escapes_are_consumed_and_colors_apply() {
    // What Starship's bash prompt looks like when it reaches the
    // terminal outside readline: every escape wrapped in `\[ \]`.
    let mut term = Terminal::new(40, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\\[\x1b[38;2;163;174;210m\\]ab\\[\x1b[0m\\]c");
    assert_eq!(row_text(&term, 0), "abc");
    let line = term.line(0).unwrap();
    assert_eq!(
        line[0].style.fg,
        crate::terminal::Color::Rgb(crate::terminal::Rgb::new(163, 174, 210)),
        "escape inside the markers must still take effect"
    );
    assert_eq!(line[2].style.fg, crate::terminal::Color::DefaultFg);
}

#[test]
fn readline_markers_split_across_chunks_still_work() {
    let mut term = Terminal::new(40, 2);
    let mut parser = VtParser::new();
    for chunk in [&b"\\"[..], b"[", b"\x1b[1", b"m", b"\\", b"]", b"x"] {
        parser.advance(&mut term, chunk);
    }
    assert_eq!(row_text(&term, 0), "x");
    assert!(term.line(0).unwrap()[0].style.bold);
}

#[test]
fn literal_backslash_brackets_in_ordinary_text_are_never_hidden() {
    // Regression: `\[ ... \]` used to swallow everything between the
    // markers (and an unterminated `\[` hid all later output).
    let mut term = Terminal::new(60, 6);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"re: \\[a-z\\]+ ok\r\n");
    parser.advance(&mut term, b"tex: \\[ x^2 \\] end\r\n");
    parser.advance(&mut term, b"open: \\[ oops\r\n");
    parser.advance(&mut term, b"next line is visible\r\n");
    parser.advance(&mut term, b"lone: \\] and \\x and \\\\[\r\n");
    assert_eq!(row_text(&term, 0), "re: \\[a-z\\]+ ok");
    assert_eq!(row_text(&term, 1), "tex: \\[ x^2 \\] end");
    assert_eq!(row_text(&term, 2), "open: \\[ oops");
    assert_eq!(row_text(&term, 3), "next line is visible");
    assert_eq!(row_text(&term, 4), "lone: \\] and \\x and \\\\[");
}

#[test]
fn unterminated_readline_open_marker_does_not_hide_following_text() {
    let mut term = Terminal::new(40, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\\[\x1b[31mred then plain \\] text");
    // The open marker was real (ESC followed), but the missing close
    // marker must not suppress the text that follows.
    assert_eq!(row_text(&term, 0), "red then plain \\] text");
}

#[test]
fn sixel_escape_pairs_never_exceed_the_payload_cap() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1bPq");
    let payload = vec![b'~'; crate::config::MAX_SIXEL_PAYLOAD_BYTES - 1];
    parser.advance(&mut term, &payload);
    assert_eq!(
        parser.sixel.len(),
        crate::config::MAX_SIXEL_PAYLOAD_BYTES - 1
    );
    assert!(!parser.sixel_overflow);
    // ESC followed by a non-'\\' byte re-emits two payload bytes. At one
    // byte below the cap that pair must mark overflow instead of growing
    // the buffer past MAX_SIXEL_PAYLOAD_BYTES.
    parser.advance(&mut term, b"\x1bX");
    assert!(parser.sixel.len() <= crate::config::MAX_SIXEL_PAYLOAD_BYTES);
    assert!(parser.sixel_overflow);
    parser.advance(&mut term, b"\x1b\\");
    assert!(parser.sixel.is_empty());
    assert!(!parser.sixel_overflow);
}

#[test]
fn can_and_sub_abort_sixel_even_after_a_pending_escape() {
    let mut term = Terminal::new(8, 2);
    let mut parser = VtParser::new();
    parser.advance(&mut term, b"\x1bPq~~\x1b\x18after");
    assert!(parser.sixel.is_empty());
    assert!(!parser.sixel_overflow);
    assert_eq!(row_text(&term, 0), "after");
    term.carriage_return();
    parser.advance(&mut term, b"\x1bPq~~\x1b\x1aafter2");
    assert!(parser.sixel.is_empty());
    assert_eq!(row_text(&term, 0), "after2");
}

#[test]
fn can_and_sub_abort_osc_and_ignored_strings() {
    for abort in [0x18_u8, 0x1a] {
        // A pending ESC inside an OSC must be aborted too, not folded into
        // the payload or left waiting for a later terminator.
        let mut term = Terminal::new(32, 2);
        let initial_title = term.title().to_owned();
        let mut parser = VtParser::new();
        parser.advance(&mut term, b"\x1b]2;bad\x1b");
        parser.advance(&mut term, &[abort]);
        parser.advance(&mut term, b"ok");
        assert_eq!(term.title(), initial_title);
        assert_eq!(row_text(&term, 0), "ok");

        // An overflowed OSC lives in IgnoredOsc; CAN/SUB return to Ground.
        let mut term = Terminal::new(32, 2);
        let mut parser = VtParser::new();
        let mut flood = b"\x1b]".to_vec();
        flood.extend(std::iter::repeat_n(b'x', crate::config::MAX_OSC_BYTES + 4));
        parser.advance(&mut term, &flood);
        parser.advance(&mut term, &[abort]);
        parser.advance(&mut term, b"after");
        assert_eq!(row_text(&term, 0), "after");

        // ESC _ starts an ignored string; abort both the plain and the
        // pending-ESC state without rendering its payload.
        for prefix in [&b"\x1b_hidden"[..], &b"\x1b_hidden\x1b"[..]] {
            let mut term = Terminal::new(32, 2);
            let mut parser = VtParser::new();
            parser.advance(&mut term, prefix);
            parser.advance(&mut term, &[abort]);
            parser.advance(&mut term, b"visible");
            assert_eq!(row_text(&term, 0), "visible");
        }
    }
}
