//! Security regression tests: hostile/untrusted terminal output must stay
//! panic-free and resource-bounded. These drive the real parser and
//! terminal state with oversized, malformed, and adversarial sequences and
//! assert the documented `config::MAX_*` bounds hold regardless of input.

use vexterm::config;
use vexterm::parser::{base64_decode, VtParser};
use vexterm::terminal::{decode_sixel, Terminal};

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

// ---------------------------------------------------------------------------
// Hostile OSC
// ---------------------------------------------------------------------------

#[test]
fn oversized_osc_title_is_bounded_and_following_text_renders() {
    let (mut term, mut parser) = fresh(20, 3);
    let mut payload = b"\x1b]2;".to_vec();
    payload.extend(std::iter::repeat_n(b'A', 200 * 1024));
    payload.extend_from_slice(b"\x07ok");
    feed(&mut term, &mut parser, &payload);
    assert!(
        term.title().chars().count() <= 256,
        "title must stay bounded, got {} chars",
        term.title().chars().count()
    );
    assert_eq!(line(&term, 0), "ok");
}

#[test]
fn osc_title_strips_embedded_controls() {
    let (mut term, mut parser) = fresh(20, 3);
    feed(&mut term, &mut parser, b"\x1b]2;he\x01llo\x1b\\");
    assert_eq!(term.title(), "hello");
}

#[test]
fn unterminated_osc_aborts_on_can_and_sub() {
    for abort in [0x18u8, 0x1a] {
        let (mut term, mut parser) = fresh(20, 3);
        let mut payload = b"\x1b]52;c;AAAA".to_vec();
        payload.extend(std::iter::repeat_n(b'A', 4096));
        payload.push(abort);
        payload.extend_from_slice(b"shown");
        feed(&mut term, &mut parser, &payload);
        assert_eq!(line(&term, 0), "shown", "abort byte {abort:#x}");
        assert!(
            term.take_clipboard_requests().is_empty(),
            "aborted OSC 52 must not reach the clipboard"
        );
    }
}

#[test]
fn osc52_rejects_invalid_and_oversized_payloads() {
    let (mut term, mut parser) = fresh(20, 3);
    // Not valid base64 (length and alphabet).
    feed(&mut term, &mut parser, b"\x1b]52;c;!!!\x07");
    feed(&mut term, &mut parser, b"\x1b]52;c;QQ\x07");
    feed(&mut term, &mut parser, b"\x1b]52;c;QQ==QQ==\x07");
    assert!(
        term.take_clipboard_requests().is_empty(),
        "invalid base64 must not produce clipboard writes"
    );
    // Valid payload at a useful size is accepted...
    let mut payload = b"\x1b]52;c;".to_vec();
    payload.extend(std::iter::repeat_n(b"QUFB", 4000).flatten());
    payload.push(0x07);
    feed(&mut term, &mut parser, &payload);
    let requests = term.take_clipboard_requests();
    assert_eq!(requests.len(), 1);
    match &requests[0] {
        vexterm::terminal::ClipboardRequest::Set { text, .. } => {
            assert_eq!(text.len(), 12000);
            assert!(text.bytes().all(|b| b == b'A'));
        }
        other => panic!("expected clipboard set, got {other:?}"),
    }
    // ...but a decoded payload beyond the OSC 52 limit is rejected without
    // allocating the full decoded buffer first.
    assert!(base64_decode(&vec![b'A'; 65_540], config::MAX_OSC52_BYTES).is_none());
    let at_limit = base64_decode(
        &{
            let mut v = vec![b'A'; 65_526];
            v.extend_from_slice(b"==");
            v
        },
        config::MAX_OSC52_BYTES,
    )
    .expect("decoded payload exactly at the limit");
    assert_eq!(at_limit.len(), config::MAX_OSC52_BYTES);
}

#[test]
fn osc52_and_window_request_queues_are_bounded_under_flood() {
    let (mut term, mut parser) = fresh(20, 3);
    let mut flood = Vec::new();
    for _ in 0..500 {
        flood.extend_from_slice(b"\x1b]52;c;QQ==\x07\x1b[18t");
    }
    feed(&mut term, &mut parser, &flood);
    assert_eq!(
        term.take_clipboard_requests().len(),
        config::MAX_CLIPBOARD_REQUESTS
    );
    assert_eq!(
        term.take_window_requests().len(),
        config::MAX_WINDOW_REQUESTS
    );
}

// ---------------------------------------------------------------------------
// Hostile CSI / DCS
// ---------------------------------------------------------------------------

#[test]
fn csi_parameter_floods_are_capped_and_following_text_renders() {
    // Semicolon parameter flood.
    let (mut term, mut parser) = fresh(20, 3);
    let mut seq = b"\x1b[".to_vec();
    seq.extend(std::iter::repeat_n(b"1;", 5000).flatten());
    seq.extend_from_slice(b"Hab");
    feed(&mut term, &mut parser, &seq);
    // The flooded sequence overflows and is dropped; plain text still lands.
    assert!(line(&term, 0).ends_with("ab"), "line: {:?}", line(&term, 0));

    // Colon subparameter flood.
    let (mut term, mut parser) = fresh(20, 3);
    let mut seq = b"\x1b[38:2:".to_vec();
    seq.extend(std::iter::repeat_n(b"1:", 5000).flatten());
    seq.extend_from_slice(b"255mx");
    feed(&mut term, &mut parser, &seq);
    assert_eq!(line(&term, 0), "x");

    // Intermediate-byte flood.
    let (mut term, mut parser) = fresh(20, 3);
    let mut seq = b"\x1b[".to_vec();
    seq.extend(std::iter::repeat_n(b' ', 500));
    seq.extend_from_slice(b"qx");
    feed(&mut term, &mut parser, &seq);
    assert_eq!(line(&term, 0), "x");
}

#[test]
fn csi_extreme_numeric_values_clamp_without_panicking() {
    let (mut term, mut parser) = fresh(10, 4);
    feed(
        &mut term,
        &mut parser,
        b"\x1b[99999999999999999999999;99999999999999999999HX",
    );
    let (col, row) = term.cursor();
    assert!(col < term.cols() && row < term.rows());
    assert_eq!(line(&term, 3), "         X");
    // Saturating counts on edit operations stay inside the grid.
    feed(
        &mut term,
        &mut parser,
        b"\x1b[65535@\x1b[65535P\x1b[65535L\x1b[65535M\x1b[65535S\x1b[65535T",
    );
    let (col, row) = term.cursor();
    assert!(col < term.cols() && row < term.rows());
}

#[test]
fn rep_expansion_is_capped() {
    let (mut term, mut parser) = fresh(80, 24);
    feed(&mut term, &mut parser, b"x\x1b[65535b");
    // Extract every row (history + screen) through the clamped selection
    // range and count printed x cells: 1 initial + capped REP expansion.
    let all = term.selection_text_range((0, -1_000_000), (79, 1_000_000));
    let printed = all.bytes().filter(|b| *b == b'x').count();
    assert_eq!(printed, 1 + config::MAX_REP_COUNT);
}

#[test]
fn device_report_responses_are_bounded_under_query_flood() {
    let (mut term, mut parser) = fresh(20, 3);
    let flood = b"\x1b[6n".repeat(20_000);
    feed(&mut term, &mut parser, &flood);
    let total: usize = term.take_responses().iter().map(|r| r.len()).sum();
    assert!(total <= config::MAX_RESPONSE_BYTES, "responses: {total}");
    assert!(total > 0);
}

#[test]
fn sixel_decoder_bounds_hold_for_hostile_payloads() {
    let payloads: Vec<Vec<u8>> = vec![
        b"#1;2;100;0;0!999999999~".to_vec(),
        b"#1;2;100;0;0!2147483647~".to_vec(),
        b"\"1;1;999999;999999#1;2;100;0;0~".to_vec(),
        {
            let mut v = b"#1;2;100;0;0~".to_vec();
            v.extend(std::iter::repeat_n(b'-', 5000));
            v
        },
        {
            let mut v = Vec::new();
            for n in 0..5000 {
                v.extend_from_slice(format!("#{n};2;100;100;100").as_bytes());
            }
            v
        },
        b"#####!!!!\"\"\"\"$$$$".to_vec(),
        b"#1;2;100;0;0~-~-~-~-~-~-~-~-~-~-~-~-~-".to_vec(),
    ];
    for payload in &payloads {
        if let Some(image) = decode_sixel(payload) {
            assert!(image.width <= config::MAX_SIXEL_DIMENSION);
            assert!(image.height <= config::MAX_SIXEL_DIMENSION);
            assert_eq!(image.pixels.len(), image.width * image.height);
            assert!(image.pixels.len() <= config::MAX_SIXEL_PIXELS);
        }
    }
    assert!(decode_sixel(b"#1;2;100;0;0!999999999~").is_none());
    // Overwrite amplification: `$` rewinds let one small band be repainted
    // an unbounded number of times. Total pixel writes (not final area)
    // are capped, so this decodes to None instead of a valid image.
    let mut overwrite = b"#1;2;100;0;0".to_vec();
    for _ in 0..30_000 {
        overwrite.extend_from_slice(b"!1024~$");
    }
    assert!(decode_sixel(&overwrite).is_none());
    // Bands that grow the transient area far past the pixel cap are
    // rejected during decode, before allocating the full image.
    let mut bands = b"#1;2;100;0;0".to_vec();
    for _ in 0..200 {
        bands.extend_from_slice(b"!1024~-");
    }
    assert!(decode_sixel(&bands).is_none());
}

#[test]
fn csi_window_resize_dimensions_are_clamped() {
    let (mut term, mut parser) = fresh(20, 3);
    feed(
        &mut term,
        &mut parser,
        b"\x1b[8;65535;65535t\x1b[4;65535;65535t",
    );
    let requests: Vec<_> = term.take_window_requests().into_iter().collect();
    assert_eq!(
        requests,
        vec![
            vexterm::terminal::WindowRequest::ResizeChars {
                rows: config::MAX_ROWS as u16,
                cols: config::MAX_COLS as u16,
            },
            vexterm::terminal::WindowRequest::ResizePixels {
                height: config::MAX_WINDOW_PIXEL_DIMENSION,
                width: config::MAX_WINDOW_PIXEL_DIMENSION,
            },
        ]
    );
}

#[test]
fn osc_title_strips_bidi_format_controls() {
    let (mut term, mut parser) = fresh(20, 3);
    // U+202E RIGHT-TO-LEFT OVERRIDE and U+2066 FIRST STRONG ISOLATE must
    // not reach the window-manager title where they could reorder text.
    feed(
        &mut term,
        &mut parser,
        "\x1b]2;evil\u{202e}gnirts\u{2066}ok\x1b\\".as_bytes(),
    );
    assert_eq!(term.title(), "evilgnirtsok");
}

#[test]
fn oversized_sixel_and_decrqss_dcs_never_reach_the_terminal() {
    let (mut term, mut parser) = fresh(20, 6);
    let mut payload = b"\x1bPq#1;2;100;0;0".to_vec();
    payload.extend(std::iter::repeat_n(b'~', 600 * 1024));
    payload.extend_from_slice(b"\x1b\\after");
    feed(&mut term, &mut parser, &payload);
    assert!(term.images().is_empty());
    assert_eq!(line(&term, 0), "after");

    // A DECRQSS request larger than the string cap aborts to an empty
    // request (DCS 0$r), never an unbounded match scan.
    let mut payload = b"\x1bP$q".to_vec();
    payload.extend(std::iter::repeat_n(b'?', 600 * 1024));
    payload.extend_from_slice(b"\x1b\\");
    feed(&mut term, &mut parser, &payload);
    let replies = term.take_responses();
    assert_eq!(replies, vec![b"\x1bP0$r\x1b\\".to_vec()]);
}

// ---------------------------------------------------------------------------
// Resource exhaustion: scrollback, printer spool, selection ranges
// ---------------------------------------------------------------------------

#[test]
fn scrollback_stays_bounded_under_line_flood() {
    let (mut term, mut parser) = fresh(4, 3);
    for _ in 0..30_000 {
        feed(&mut term, &mut parser, b"ab\r\n");
    }
    let all = term.selection_text_range((0, -1_000_000), (3, 1_000_000));
    let lines = all.lines().count();
    assert!(
        lines <= config::MAX_SCROLLBACK + term.rows(),
        "retained lines: {lines}"
    );
}

#[test]
fn printer_spool_is_bounded_under_repeated_print_screen() {
    let (mut term, mut parser) = fresh(80, 24);
    feed(&mut term, &mut parser, b"hello");
    let flood = b"\x1b[5i".repeat(500);
    feed(&mut term, &mut parser, &flood);
    let spooled = term.take_printer_output();
    assert!(!spooled.is_empty());
    assert!(
        spooled.len() <= config::MAX_PRINTER_BYTES,
        "spooled {} bytes",
        spooled.len()
    );
    // A second flood after draining is bounded the same way.
    feed(&mut term, &mut parser, &flood);
    assert!(term.take_printer_output().len() <= config::MAX_PRINTER_BYTES);
}

#[test]
fn selection_ranges_clamp_extreme_rows() {
    let (mut term, mut parser) = fresh(4, 2);
    feed(&mut term, &mut parser, b"ab\r\ncd");
    let linear = term.selection_text_range((0, -1_000_000), (3, 1_000_000));
    assert_eq!(linear, "ab\ncd");
    let rect = term.selection_text_rect((0, -1_000_000), (1, 1_000_000));
    assert_eq!(rect, "ab\ncd");
}

// ---------------------------------------------------------------------------
// UTF-8 robustness and chunk-boundary invariance (mini-fuzz)
// ---------------------------------------------------------------------------

#[test]
fn invalid_utf8_is_replaced_and_following_text_renders() {
    let (mut term, mut parser) = fresh(30, 3);
    // Overlong forms, stray continuations, invalid lead bytes, and a
    // truncated sequence interrupted by ASCII.
    feed(
        &mut term,
        &mut parser,
        b"\xc0\x80\xe0\x80\x80\xf5\xff\x80\xc2A\xe2\x82ok",
    );
    let first = line(&term, 0);
    assert!(first.contains('\u{fffd}'), "line: {first:?}");
    assert!(first.ends_with("ok"), "line: {first:?}");
    // A valid multibyte character split across chunks still renders whole.
    feed(&mut term, &mut parser, b"\xe7");
    feed(&mut term, &mut parser, b"\x95");
    feed(&mut term, &mut parser, b"\x8c!");
    // The wide lead cell is followed by its space dummy cell in raw text.
    assert!(
        line(&term, 0).ends_with("界 !"),
        "line: {:?}",
        line(&term, 0)
    );
}

fn snapshot(term: &mut Terminal) -> (Vec<String>, (usize, usize), Vec<Vec<u8>>) {
    let lines = (0..term.rows()).map(|row| line(term, row)).collect();
    (lines, term.cursor(), term.take_responses())
}

#[test]
fn chunk_boundaries_do_not_change_hostile_stream_results() {
    // Deterministic pseudo-random hostile corpus (xorshift64): mixes raw
    // bytes with structured sequences so parser states churn constantly.
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 32) as u32
    };
    let mut corpus = Vec::new();
    let fragments: &[&[u8]] = &[
        b"\x1b[",
        b"\x1b]52;c;AAAA",
        b"\x1bPq#1;2;100;0;0!999~",
        b"\x1b[?1049h",
        b"\x1b[5;10H",
        b"text",
        b"\x07\x9c\x18\x1a",
        b"\xe7\x95\x8c",
        b"\x1b[65535b",
        b";;;;",
        b"\x1b\\",
    ];
    for _ in 0..4000 {
        match next() % 5 {
            0 => corpus.extend_from_slice(fragments[(next() % 11) as usize]),
            1 => corpus.push((next() % 256) as u8),
            2 => corpus.extend_from_slice(b"\r\n"),
            3 => corpus.push(0x20 + (next() % 95) as u8),
            _ => corpus.extend_from_slice(fragments[(next() % 11) as usize]),
        }
    }

    let (mut whole_term, mut whole_parser) = fresh(40, 12);
    feed(&mut whole_term, &mut whole_parser, &corpus);
    let whole = snapshot(&mut whole_term);
    let whole_images = whole_term.images().len();

    for chunk_size in [1usize, 3, 7, 64] {
        let (mut term, mut parser) = fresh(40, 12);
        for chunk in corpus.chunks(chunk_size) {
            feed(&mut term, &mut parser, chunk);
        }
        assert_eq!(snapshot(&mut term), whole, "chunk size {chunk_size}");
        assert_eq!(term.images().len(), whole_images, "chunk size {chunk_size}");
    }
}

#[test]
fn fuzz_seed_corpus_replays_without_panicking() {
    // Every committed libFuzzer seed must replay cleanly through the real
    // parser + terminal (whole-feed and byte-at-a-time must also agree on
    // cursor position). This keeps historical crash inputs as permanent
    // regressions in the ordinary test suite / CI.
    let seeds_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/seeds");
    let entries: Vec<_> = match std::fs::read_dir(&seeds_dir) {
        Ok(entries) => entries.filter_map(|e| e.ok()).collect(),
        Err(_) => return, // corpus is optional in out-of-tree builds
    };
    assert!(!entries.is_empty(), "seed corpus must not be empty");
    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let data = std::fs::read(&path).expect("read seed");
        let (mut whole_term, mut whole_parser) = fresh(40, 12);
        feed(&mut whole_term, &mut whole_parser, &data);
        let (mut split_term, mut split_parser) = fresh(40, 12);
        for &byte in &data {
            feed(&mut split_term, &mut split_parser, &[byte]);
        }
        assert_eq!(
            whole_term.cursor(),
            split_term.cursor(),
            "cursor diverged for seed {}",
            path.display()
        );
        for row in 0..whole_term.rows() {
            assert_eq!(
                whole_term.line(row),
                split_term.line(row),
                "row {row} diverged for seed {}",
                path.display()
            );
        }
        let (col, row) = whole_term.cursor();
        assert!(col < whole_term.cols() && row < whole_term.rows());
    }
}
