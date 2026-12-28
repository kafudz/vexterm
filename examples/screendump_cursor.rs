//! Scratch: like screendump but also prints "CURSOR x y" (0-based) last.
use std::io::Read;
use vexterm::{parser::VtParser, terminal::Terminal};
fn main() -> std::io::Result<()> {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input)?;
    let mut t = Terminal::new(80, 24);
    VtParser::new().advance(&mut t, &input);
    for row in 0..t.rows() {
        let line: String = t
            .line(row)
            .into_iter()
            .flatten()
            .filter(|c| !c.wide_dummy)
            .flat_map(|c| std::iter::once(c.ch).chain(c.combining_marks().iter().copied()))
            .collect();
        println!("{}", line.trim_end());
    }
    let (x, y) = t.cursor();
    println!("CURSOR {x} {y}");
    Ok(())
}
