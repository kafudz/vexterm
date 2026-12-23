//! Differential fuzzing: how PTY reads split the byte stream must not
//! change the screen, the cursor or the replies sent to the child.
#![no_main]

use libfuzzer_sys::fuzz_target;
use vexterm::{parser::VtParser, terminal::Terminal};

fuzz_target!(|data: &[u8]| {
    let [step, rest @ ..] = data else {
        return;
    };
    let mut whole = Terminal::new(40, 12);
    VtParser::new().advance(&mut whole, rest);

    let mut split = Terminal::new(40, 12);
    let mut parser = VtParser::new();
    for chunk in rest.chunks(usize::from(step % 16) + 1) {
        parser.advance(&mut split, chunk);
    }

    assert_eq!(whole.cursor(), split.cursor());
    for row in 0..whole.rows() {
        assert_eq!(whole.line(row), split.line(row), "row {row}");
    }
    assert_eq!(whole.take_responses(), split.take_responses());
});
