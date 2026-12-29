use super::*;

fn fill_row(term: &mut Terminal, text: &str) {
    term.move_cursor(0, 0);
    for ch in text.chars() {
        term.put_char(ch);
    }
}

mod editing;
mod invariants;
mod modes;
mod resize;
