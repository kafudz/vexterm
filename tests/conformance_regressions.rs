//! Regressions found by fuzzing and by the vttest conformance run.

use vexterm::{parser::VtParser, terminal::Terminal};

#[test]
fn shrinking_alternate_screen_clamps_cursor() {
    let mut terminal = Terminal::new(20, 10);
    let mut parser = VtParser::new();
    parser.advance(&mut terminal, b"\x1b[?1049h\x1b[10;20H");
    terminal.resize(8, 5);
    assert_eq!(terminal.cursor(), (7, 4));
    parser.advance(&mut terminal, b"x");
    assert_eq!(terminal.line(4).unwrap()[7].ch, 'x');
}

#[test]
fn shrinking_alternate_screen_clamps_saved_cursor() {
    let mut terminal = Terminal::new(20, 10);
    let mut parser = VtParser::new();
    parser.advance(&mut terminal, b"\x1b[?1049h\x1b[10;20H\x1b7\x1b[H");
    terminal.resize(8, 5);
    parser.advance(&mut terminal, b"\x1b8");
    assert_eq!(terminal.cursor(), (7, 4));
}

#[test]
fn deccolm_clears_homes_and_resets_margins() {
    for sequence in [&b"\x1b[?3l"[..], b"\x1b[?3h"] {
        let mut terminal = Terminal::new(20, 10);
        let mut parser = VtParser::new();
        parser.advance(&mut terminal, b"text\x1b[3;5r\x1b[4;4H");
        parser.advance(&mut terminal, sequence);
        assert_eq!(terminal.cursor(), (0, 0));
        assert_eq!(terminal.line(0).unwrap()[0].ch, ' ');
        // With the margins reset, a line feed from row 5 moves down.
        parser.advance(&mut terminal, b"\x1b[5;1H\n");
        assert_eq!(terminal.cursor(), (0, 5));
    }
}

fn text(terminal: &Terminal, row: usize) -> String {
    let line: String = terminal.line(row).unwrap().iter().map(|c| c.ch).collect();
    line.trim_end().to_string()
}

#[test]
fn c0_controls_inside_escape_sequences_are_executed() {
    let mut terminal = Terminal::new(20, 4);
    let mut parser = VtParser::new();
    // Backspace inside CSI, carriage return inside CSI, CR inside ESC.
    parser.advance(&mut terminal, b"abc\x1b[2\x08Cd");
    assert_eq!(text(&terminal, 0), "abc d");
    parser.advance(&mut terminal, b"\x1b[\r2CX");
    assert_eq!(text(&terminal, 0), "abX d");
    parser.advance(&mut terminal, b"\x1b\rEy");
    assert_eq!(text(&terminal, 1), "y");
}

#[test]
fn decrc_restores_character_sets() {
    let mut terminal = Terminal::new(20, 4);
    let mut parser = VtParser::new();
    parser.advance(&mut terminal, b"\x1b(0q\x1b7\x1b(Bq\x1b8\x1b[Cq");
    assert_eq!(text(&terminal, 0), "\u{2500}q\u{2500}");
}
