#[test]
fn readline_ignore_markers_do_not_render() {
    let mut term = vexterm::terminal::Terminal::new(80, 3);
    let mut parser = vexterm::parser::VtParser::new();
    // Starship bash PS1 shape: \[ ESC[..m \] visible \[ ESC[..m \]
    parser.advance(
        &mut term,
        b"\\[\x1b[38;2;163;174;210m\\]hi\\[\x1b[0m\\] there",
    );
    let line: String = term.line(0).unwrap().iter().map(|c| c.ch).collect();
    assert!(line.starts_with("hi there"), "markers leaked: {line:?}");
    assert!(!line.contains('\\'), "backslash leaked: {line:?}");
    assert!(!line.contains('['), "bracket leaked: {line:?}");

    // A literal backslash not followed by '[' still renders.
    parser.advance(&mut term, b" a\\b \\[not closed");
    let line: String = term.line(0).unwrap().iter().map(|c| c.ch).collect();
    assert!(line.contains("a\\b"), "literal backslash lost: {line:?}");
}
