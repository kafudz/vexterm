//! Crash/hang/overflow fuzzing of the VT parser and terminal state,
//! with resizes interleaved. The first two bytes pick the grid size.
#![no_main]

use libfuzzer_sys::fuzz_target;
use vexterm::{parser::VtParser, terminal::Terminal};

fuzz_target!(|data: &[u8]| {
    let [cols, rows, rest @ ..] = data else {
        return;
    };
    let mut terminal = Terminal::new(usize::from(cols % 100) + 1, usize::from(rows % 50) + 1);
    let mut parser = VtParser::new();
    for (index, chunk) in rest.chunks(64).enumerate() {
        parser.advance(&mut terminal, chunk);
        if index % 4 == 3 {
            let a = usize::from(chunk[0] % 100) + 1;
            let b = usize::from(chunk[chunk.len() - 1] % 50) + 1;
            terminal.resize(a, b);
        }
        let (col, row) = terminal.cursor();
        assert!(col <= terminal.cols() && row < terminal.rows(), "cursor ({col},{row}) grid {}x{} chunk {index}", terminal.cols(), terminal.rows());
        let _ = terminal.take_responses();
        let _ = terminal.take_clipboard_requests();
        let _ = terminal.take_window_requests();
        let _ = terminal.take_printer_output();
    }
});
