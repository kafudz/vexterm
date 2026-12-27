//! Validates `vexterm.info` against the actual parser/terminal/app behavior.
//!
//! The terminfo source is parsed directly (so these tests run without ncurses
//! installed); `scripts/compatibility.py` additionally compiles it with `tic`
//! and checks the compiled entries with `infocmp`/`tput` when available.

use std::collections::HashMap;

use vexterm::parser::VtParser;
use vexterm::terminal::{Color, CursorShape, MouseTracking, Terminal, UnderlineStyle};

const INFO: &str = include_str!("../vexterm.info");

fn raw_capabilities() -> HashMap<String, String> {
    // Only the primary `vexterm|...` entry; every parameter capability is
    // present there and `vexterm-256color` just uses it.
    let primary = INFO
        .split("\nvexterm-256color|")
        .next()
        .expect("vexterm entry");
    let mut caps = HashMap::new();
    let mut current = String::new();
    let mut escape = false;
    let mut entries = Vec::new();
    for ch in primary.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' {
            current.push(ch);
            escape = true;
        } else if ch == ',' {
            entries.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.trim().is_empty() {
        entries.push(current);
    }
    for (index, entry) in entries.into_iter().enumerate() {
        // First entry is the name/description line.
        let entry = entry.trim();
        if index == 0 || entry.is_empty() {
            continue;
        }
        if let Some((name, value)) = entry.split_once('=') {
            caps.insert(name.trim().to_owned(), value.trim().to_owned());
        } else if let Some((name, value)) = entry.split_once('#') {
            caps.insert(name.trim().to_owned(), value.trim().to_owned());
        } else if let Some(name) = entry.split_whitespace().next() {
            // Boolean capabilities have no `=` or `#`.
            caps.insert(name.to_owned(), String::new());
        }
    }
    caps
}

fn unescape(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '^' => {
                let next = chars.next().expect("caret escape");
                out.push(if next == '?' {
                    0x7f
                } else {
                    (next as u8) & 0x1f
                });
            }
            '\\' => match chars.next().expect("backslash escape") {
                'E' => out.push(0x1b),
                'n' => out.push(b'\n'),
                'r' => out.push(b'\r'),
                't' => out.push(b'\t'),
                'b' => out.push(0x08),
                'f' => out.push(0x0c),
                's' => out.push(b' '),
                '0' => out.push(0),
                'l' => {}
                other => out.push(other as u8),
            },
            other => out.extend_from_slice(other.to_string().as_bytes()),
        }
    }
    out
}

fn cap(caps: &HashMap<String, String>, name: &str) -> Vec<u8> {
    unescape(
        caps.get(name)
            .unwrap_or_else(|| panic!("missing capability {name}")),
    )
}

fn raw<'a>(caps: &'a HashMap<String, String>, name: &str) -> &'a str {
    caps.get(name)
        .unwrap_or_else(|| panic!("missing capability {name}"))
}

fn fresh(cols: usize, rows: usize) -> (Terminal, VtParser) {
    (Terminal::new(cols, rows), VtParser::new())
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
fn terminfo_declares_required_capabilities_and_numbers() {
    let caps = raw_capabilities();
    for name in [
        "am", "bce", "km", "msgr", "xenl", "acsc", "smacs", "rmacs", "colors", "cols", "it",
        "lines", "pairs", "kmous", "Ms", "Ss", "Se", "Smulx", "XM", "setrgbf", "setrgbb", "bel",
        "bold", "civis", "clear", "cnorm", "cr", "csr", "cub", "cub1", "cud", "cud1", "cuf",
        "cuf1", "cup", "cuu", "cuu1", "dch", "dim", "dl", "dl1", "ech", "ed", "el", "el1", "home",
        "hpa", "hts", "ich", "il", "il1", "ind", "invis", "is2", "kbs", "kcub1", "kcud1", "kcuf1",
        "kcuu1", "kdch1", "kend", "kf1", "kf4", "kf5", "kf12", "khome", "kich1", "knp", "kpp",
        "cbt", "kcbt", "rmam", "rep", "rmir", "ritm", "smam", "smcup", "smir", "sitm", "tbc",
        "nel", "op", "rc", "rev", "ri", "rmcup", "rmkx", "rmso", "rmul", "sc", "setab", "setaf",
        "sgr0", "smkx", "smso", "smul", "vpa",
    ] {
        assert!(caps.contains_key(name), "vexterm.info is missing {name}");
    }
    assert_eq!(raw(&caps, "colors"), "256");
    assert_eq!(raw(&caps, "cols"), "80");
    assert_eq!(raw(&caps, "lines"), "24");
    assert_eq!(raw(&caps, "it"), "8");
    assert_eq!(raw(&caps, "pairs"), "32767");
    // Timed cursor/color/etc. sequences used by the app.
    assert_eq!(raw(&caps, "setaf"), r"\E[38;5;%p1%dm");
    assert_eq!(raw(&caps, "setab"), r"\E[48;5;%p1%dm");
    assert_eq!(raw(&caps, "setrgbf"), r"\E[38;2;%p1%d;%p2%d;%p3%dm");
    assert_eq!(raw(&caps, "setrgbb"), r"\E[48;2;%p1%d;%p2%d;%p3%dm");
    assert_eq!(raw(&caps, "Smulx"), r"\E[4:%p1%dm");
    assert_eq!(raw(&caps, "Ss"), r"\E[%p1%d q");
    assert_eq!(raw(&caps, "Se"), r"\E[0 q");
    assert_eq!(raw(&caps, "csr"), r"\E[%i%p1%d;%p2%dr");
    assert_eq!(raw(&caps, "cup"), r"\E[%i%p1%d;%p2%dH");
    assert_eq!(raw(&caps, "rep"), r"%p1%c\E[%p2%{1}%-%db");
    assert_eq!(raw(&caps, "XM"), r"\E[?1006;1000%?%p1%{1}%=%th%el%;");
}

#[test]
fn terminfo_acsc_matches_parser_dec_special_graphics() {
    let caps = raw_capabilities();
    let acsc = String::from_utf8(cap(&caps, "acsc")).unwrap();
    let chars: Vec<char> = acsc.chars().collect();
    assert!(
        chars.len() >= 40 && chars.len().is_multiple_of(2),
        "acsc={acsc:?}"
    );
    let expected = [
        ('`', '◆'),
        ('a', '▒'),
        ('f', '°'),
        ('g', '±'),
        ('j', '┘'),
        ('k', '┐'),
        ('l', '┌'),
        ('m', '└'),
        ('n', '┼'),
        ('o', '⎺'),
        ('p', '⎻'),
        ('q', '─'),
        ('r', '⎼'),
        ('s', '⎽'),
        ('t', '├'),
        ('u', '┤'),
        ('v', '┴'),
        ('w', '┬'),
        ('x', '│'),
        ('y', '≤'),
        ('z', '≥'),
        ('{', 'π'),
        ('|', '≠'),
        ('}', '£'),
        ('~', '·'),
    ];
    for index in (0..chars.len()).step_by(2) {
        let (acs, terminal) = (chars[index], chars[index + 1]);
        // DEC special graphics uses the same ASCII code for the ACS name and
        // the byte sent under smacs (e.g. `l` for upper-left corner).
        assert_eq!(acs, terminal, "acsc pair {acs:?} -> {terminal:?}");
        let glyph = expected
            .iter()
            .find_map(|(key, glyph)| (*key == terminal).then_some(*glyph))
            .unwrap_or_else(|| panic!("unexpected acsc terminal char {terminal:?}"));
        let (mut term, mut parser) = fresh(4, 2);
        let mut bytes = b"\x1b(0".to_vec();
        bytes.push(terminal as u8);
        parser.advance(&mut term, &bytes);
        assert_eq!(
            term.line(0).unwrap()[0].ch,
            glyph,
            "acsc mapping {terminal:?} -> {glyph:?}"
        );
    }
    // smacs/rmacs select and leave the DEC special graphics charset.
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, &cap(&caps, "smacs"));
    parser.advance(&mut term, b"lqk");
    parser.advance(&mut term, &cap(&caps, "rmacs"));
    parser.advance(&mut term, b"Z");
    assert_eq!(row_text(&term, 0), "┌─┐Z");
}

#[test]
fn terminfo_static_output_sequences_act_on_terminal() {
    let caps = raw_capabilities();
    // clear: home + erase display.
    let (mut term, mut parser) = fresh(6, 2);
    parser.advance(&mut term, b"abc");
    parser.advance(&mut term, &cap(&caps, "clear"));
    assert_eq!(term.cursor(), (0, 0));
    assert_eq!(row_text(&term, 0), "");

    // home/cr.
    let (mut term, mut parser) = fresh(6, 2);
    parser.advance(&mut term, b"abc");
    parser.advance(&mut term, &cap(&caps, "cr"));
    parser.advance(&mut term, &cap(&caps, "home"));
    assert_eq!(term.cursor(), (0, 0));

    // ind/nel/ri.
    let (mut term, mut parser) = fresh(8, 3);
    parser.advance(&mut term, b"\x1b[1;4H");
    parser.advance(&mut term, &cap(&caps, "ind"));
    assert_eq!(term.cursor(), (3, 1));
    parser.advance(&mut term, &cap(&caps, "nel"));
    assert_eq!(term.cursor(), (0, 2));
    parser.advance(&mut term, &cap(&caps, "ri"));
    assert_eq!(term.cursor(), (0, 1));

    // Cursor visibility.
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, &cap(&caps, "civis"));
    assert!(!term.cursor_visible());
    parser.advance(&mut term, &cap(&caps, "cnorm"));
    assert!(term.cursor_visible());

    // SGR attributes from terminfo.
    let (mut term, mut parser) = fresh(12, 2);
    for (name, check) in [
        (
            "bold",
            (|s: &vexterm::terminal::Style| s.bold) as fn(&_) -> bool,
        ),
        ("dim", |s| s.faint),
        ("rev", |s| s.reverse),
        ("invis", |s| s.invisible),
        ("sitm", |s| s.italic),
        ("smul", |s| s.underline == UnderlineStyle::Single),
        ("smso", |s| s.reverse),
    ] {
        parser.advance(&mut term, &cap(&caps, "sgr0"));
        parser.advance(&mut term, &cap(&caps, name));
        parser.advance(&mut term, b"X");
        assert!(check(&term.line(0).unwrap()[0].style), "{name}");
        parser.advance(&mut term, b"\x1b[2J\x1b[H");
    }
    // Reset counterparts.
    parser.advance(&mut term, &cap(&caps, "sgr0"));
    parser.advance(&mut term, &cap(&caps, "bold"));
    parser.advance(&mut term, &cap(&caps, "smul"));
    parser.advance(&mut term, &cap(&caps, "rmul"));
    parser.advance(&mut term, b"\x1b[2J\x1b[HX");
    let style = term.line(0).unwrap()[0].style;
    assert!(style.bold, "rmul must not reset bold");
    assert_eq!(style.underline, UnderlineStyle::None);
    parser.advance(&mut term, &cap(&caps, "sgr0"));
    parser.advance(&mut term, b"Y");
    assert_eq!(term.line(0).unwrap()[1].style, Default::default());
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, &cap(&caps, "smso"));
    parser.advance(&mut term, b"R");
    assert!(term.line(0).unwrap()[0].style.reverse);
    parser.advance(&mut term, &cap(&caps, "rmso"));
    parser.advance(&mut term, b"Y");
    assert!(!term.line(0).unwrap()[1].style.reverse);
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, &cap(&caps, "sitm"));
    parser.advance(&mut term, b"I");
    assert!(term.line(0).unwrap()[0].style.italic);
    parser.advance(&mut term, &cap(&caps, "ritm"));
    parser.advance(&mut term, b"N");
    assert!(!term.line(0).unwrap()[1].style.italic);

    // ir/ir off (insert mode) and auto-wrap.
    let (mut term, mut parser) = fresh(6, 2);
    parser.advance(&mut term, b"abc\x1b[1;1H");
    parser.advance(&mut term, &cap(&caps, "smir"));
    parser.advance(&mut term, b"X");
    assert_eq!(row_text(&term, 0), "Xabc");
    parser.advance(&mut term, &cap(&caps, "rmir"));
    parser.advance(&mut term, b"\x1b[1;2HY");
    assert_eq!(row_text(&term, 0), "XYbc");
    parser.advance(&mut term, &cap(&caps, "rmam"));
    parser.advance(&mut term, b"\x1b[1;6H123");
    assert_eq!(row_text(&term, 0), "XYbc 3");
    assert_eq!(term.cursor(), (5, 0));
    parser.advance(&mut term, &cap(&caps, "smam"));

    // sc/rc cursor save/restore.
    let (mut term, mut parser) = fresh(8, 3);
    parser.advance(&mut term, b"\x1b[2;4H");
    parser.advance(&mut term, &cap(&caps, "sc"));
    parser.advance(&mut term, b"\x1b[1;1H");
    parser.advance(&mut term, &cap(&caps, "rc"));
    assert_eq!(term.cursor(), (3, 1));

    // Alternate screen entry/exit.
    let (mut term, mut parser) = fresh(6, 2);
    parser.advance(&mut term, b"P");
    parser.advance(&mut term, &cap(&caps, "smcup"));
    parser.advance(&mut term, b"\x1b[1;1HALT");
    assert_eq!(row_text(&term, 0), "ALT");
    parser.advance(&mut term, &cap(&caps, "rmcup"));
    assert_eq!(row_text(&term, 0), "P");

    // Keypad transmit / cursor key mode.
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, &cap(&caps, "smkx"));
    assert!(term.app_cursor_keys());
    parser.advance(&mut term, &cap(&caps, "rmkx"));
    assert!(!term.app_cursor_keys());

    // Tab set/clear.
    let (mut term, mut parser) = fresh(20, 2);
    parser.advance(&mut term, b"\x1b[1;4H");
    parser.advance(&mut term, &cap(&caps, "hts"));
    parser.advance(&mut term, b"\x1b[1;1H\t");
    assert_eq!(term.cursor(), (3, 0));
    parser.advance(&mut term, &cap(&caps, "tbc"));
    parser.advance(&mut term, b"\x1b[1;1H\t");
    assert_eq!(term.cursor(), (19, 0));

    // SGR color reset (op) and 256-color / truecolor selectors.
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, b"\x1b[31;44mA");
    parser.advance(&mut term, &cap(&caps, "op"));
    parser.advance(&mut term, b"B");
    let op_style = term.line(0).unwrap()[1].style;
    assert_eq!(op_style.fg, Color::DefaultFg);
    assert_eq!(op_style.bg, Color::DefaultBg);
    parser.advance(
        &mut term,
        b"\x1b[38;5;196;48;5;21mC\x1b[38;2;1;2;3;48;2;4;5;6mD",
    );
    let idx = term.line(0).unwrap()[2].style;
    assert_eq!(idx.fg, Color::Indexed(196));
    assert_eq!(idx.bg, Color::Indexed(21));
    let rgb = term.line(0).unwrap()[3].style;
    assert_eq!(rgb.fg, Color::Rgb(vexterm::terminal::Rgb::new(1, 2, 3)));
    assert_eq!(rgb.bg, Color::Rgb(vexterm::terminal::Rgb::new(4, 5, 6)));

    // DECSCUSR (Ss/Se), Smulx underline styles, mouse tracking (XM).
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, b"\x1b[5 q");
    assert_eq!(term.cursor_shape(), CursorShape::Bar);
    parser.advance(&mut term, &cap(&caps, "Se"));
    assert_eq!(term.cursor_shape(), CursorShape::Block);
    parser.advance(&mut term, b"\x1b[4:3mX");
    assert_eq!(
        term.line(0).unwrap()[0].style.underline,
        UnderlineStyle::Curly
    );
    parser.advance(&mut term, b"\x1b[?1006;1000h");
    assert_eq!(term.mouse_tracking(), MouseTracking::Normal);
    assert_eq!(
        term.report_mouse(0, 0, 0, false, false).unwrap(),
        b"\x1b[<0;1;1M".to_vec()
    );
    parser.advance(&mut term, b"\x1b[?1006;1000l");
    assert_eq!(term.mouse_tracking(), MouseTracking::Disabled);

    // csr: expanded region 2..4 limits scrolling and homes the cursor.
    let (mut term, mut parser) = fresh(4, 5);
    parser.advance(&mut term, &unescape(r"\E[2;4r"));
    parser.advance(&mut term, b"\x1b[2;1H\x1b[31mTAIL");
    assert_eq!(term.cursor(), (3, 1));
    parser.advance(&mut term, b"\x1b[2;1H\n\n\n");
    assert_eq!(row_text(&term, 1), "");
    assert_eq!(row_text(&term, 0), "");
    assert_eq!(row_text(&term, 4), "");

    // is2 resets dirty state and clears the screen.
    let (mut term, mut parser) = fresh(4, 2);
    parser.advance(&mut term, b"\x1b[?1h\x1b[4hABC");
    assert!(term.app_cursor_keys());
    parser.advance(&mut term, &cap(&caps, "is2"));
    assert!(!term.app_cursor_keys());
    assert!(!term.insert_mode());
    assert_eq!(term.cursor(), (0, 0));
    assert_eq!(row_text(&term, 0), "");

    // rep: a repeated last graphic character.
    let (mut term, mut parser) = fresh(8, 2);
    parser.advance(&mut term, b"x");
    parser.advance(&mut term, b"\x1b[3b");
    assert_eq!(row_text(&term, 0), "xxxx");
}
