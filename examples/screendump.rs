//! Feeds stdin through the VT parser into an 80x24 grid and prints the
//! screen as text. Used by `scripts/conformance.py`.

use std::io::Read;
use vexterm::{parser::VtParser, terminal::Terminal};

fn main() -> std::io::Result<()> {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input)?;
    let mut terminal = Terminal::new(80, 24);
    VtParser::new().advance(&mut terminal, &input);
    for row in 0..terminal.rows() {
        let line: String = terminal
            .line(row)
            .into_iter()
            .flatten()
            .filter(|cell| !cell.wide_dummy)
            .flat_map(|cell| std::iter::once(cell.ch).chain(cell.combining_marks().iter().copied()))
            .collect();
        println!("{}", line.trim_end());
    }
    Ok(())
}
