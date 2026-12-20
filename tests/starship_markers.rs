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

#[test]
fn readline_marker_inner_escapes_still_apply() {
    // Regression: escape sequences *inside* \[ ... \] must take effect
    // (they carry Starship's segment colors); only the markers
    // themselves are consumed.
    let mut term = vexterm::terminal::Terminal::new(80, 2);
    let mut parser = vexterm::parser::VtParser::new();
    parser.advance(
        &mut term,
        b"\\[\x1b[48;2;163;174;210;38;2;9;12;12m\\] \\[\x1b[38;2;227;229;229m\\]dir",
    );
    let space = &term.line(0).unwrap()[0];
    assert_eq!(space.ch, ' ');
    assert_eq!(
        space.style.bg,
        vexterm::terminal::Color::Rgb(vexterm::terminal::Rgb::new(163, 174, 210))
    );
    assert_eq!(
        space.style.fg,
        vexterm::terminal::Color::Rgb(vexterm::terminal::Rgb::new(9, 12, 12))
    );
    let d = &term.line(0).unwrap()[1];
    assert_eq!(d.ch, 'd');
    assert_eq!(
        d.style.fg,
        vexterm::terminal::Color::Rgb(vexterm::terminal::Rgb::new(227, 229, 229))
    );
    assert_eq!(
        d.style.bg,
        vexterm::terminal::Color::Rgb(vexterm::terminal::Rgb::new(163, 174, 210))
    );
}
