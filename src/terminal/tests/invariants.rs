//! Randomized state-integrity test: arbitrary interleavings of printing
//! (ASCII, wide, combining, ZWJ), editing, scrolling regions, mode changes,
//! alternate screen, partial escapes, resets and resizes must never leave
//! the grid, cursor or scrollback in an inconsistent state.

use super::*;
use crate::parser::VtParser;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const TEXT: &[&str] = &[
    "a",
    "hello",
    "x y",
    "中",
    "文字",
    "😀",
    "e\u{301}",
    "👨\u{200d}👩\u{200d}👧",
    "❤\u{fe0f}",
    "\u{200d}",
    "\u{301}",
    "\t",
    "\r",
    "\n",
    "\x08",
    "\r\n",
    "ｗｉｄｅ",
    "\u{1f1fa}\u{1f1f8}",
];

fn csi(rng: &mut Rng) -> String {
    let a = rng.below(30) + 1;
    let b = rng.below(30) + 1;
    match rng.below(30) {
        0 => format!("\x1b[{a}A"),
        1 => format!("\x1b[{a}B"),
        2 => format!("\x1b[{a}C"),
        3 => format!("\x1b[{a}D"),
        4 => format!("\x1b[{a};{b}H"),
        5 => format!("\x1b[{}J", rng.below(4)),
        6 => format!("\x1b[{}K", rng.below(3)),
        7 => format!("\x1b[{a}@"),
        8 => format!("\x1b[{a}P"),
        9 => format!("\x1b[{a}X"),
        10 => format!("\x1b[{a}L"),
        11 => format!("\x1b[{a}M"),
        12 => format!("\x1b[{a}S"),
        13 => format!("\x1b[{a}T"),
        14 => format!("\x1b[{a};{b}r"),
        15 => "\x1b[r".to_owned(),
        16 => "\x1b7".to_owned(),
        17 => "\x1b8".to_owned(),
        18 => ["\x1b[?1049h", "\x1b[?1049l", "\x1b[?47h", "\x1b[?47l"][rng.below(4) as usize]
            .to_owned(),
        19 => ["\x1b[?7h", "\x1b[?7l", "\x1b[?6h", "\x1b[?6l"][rng.below(4) as usize].to_owned(),
        20 => ["\x1b[4h", "\x1b[4l"][rng.below(2) as usize].to_owned(),
        21 => format!("\x1b[{a}b"),
        22 => format!("\x1b[{a}G"),
        23 => format!("\x1b[{a}d"),
        24 => format!("\x1b[{a}I"),
        25 => format!("\x1b[{a}Z"),
        26 => "\x1bc".to_owned(),
        27 => "\x1bM".to_owned(),
        28 => "\x1bD".to_owned(),
        _ => format!("\x1b[{};{}m", rng.below(108), rng.below(256)),
    }
}

fn run(seed: u64, ops: usize) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut term = Terminal::new(2 + rng.below(30) as usize, 2 + rng.below(12) as usize);
    let mut parser = VtParser::new();
    let mut log: Vec<String> = Vec::new();
    for _ in 0..ops {
        let step = match rng.below(10) {
            0..=3 => {
                let mut text = String::new();
                for _ in 0..=rng.below(6) {
                    text.push_str(TEXT[rng.below(TEXT.len() as u64) as usize]);
                }
                parser.advance(&mut term, text.as_bytes());
                format!("text {text:?}")
            }
            4..=6 => {
                let seq = csi(&mut rng);
                parser.advance(&mut term, seq.as_bytes());
                format!("csi {seq:?}")
            }
            7 => {
                // Resize, sometimes while an autowrap is pending.
                let (cols, rows) = (2 + rng.below(40) as usize, 2 + rng.below(16) as usize);
                term.resize(cols, rows);
                format!("resize {cols}x{rows}")
            }
            8 => {
                // Truncated escape sequence followed by an abort or a reset.
                let partial = ["\x1b[", "\x1b[12;", "\x1b]0;ti", "\x1bP1;2|ab", "\x1b[?"];
                let head = partial[rng.below(partial.len() as u64) as usize];
                parser.advance(&mut term, head.as_bytes());
                let tail = ["\x18", "\x1a", "\x1bc", "a", "\x07", "\x1b\\"];
                let tail = tail[rng.below(tail.len() as u64) as usize];
                parser.advance(&mut term, tail.as_bytes());
                format!("partial {head:?} then {tail:?}")
            }
            _ => {
                let lines = rng.below(20) as isize - 10;
                if rng.below(3) == 0 {
                    term.scroll_to_bottom();
                } else {
                    term.scroll_view(lines);
                }
                format!("scroll {lines}")
            }
        };
        log.push(step);
        if let Err(what) = term.check_invariants() {
            let tail: Vec<_> = log.iter().rev().take(12).rev().collect();
            panic!("seed {seed}: {what}\nlast operations: {tail:#?}");
        }
    }
}

#[test]
fn random_operation_sequences_preserve_terminal_invariants() {
    // VEXTERM_SOAK_SEEDS=N widens the search for local soak runs.
    let seeds = std::env::var("VEXTERM_SOAK_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(400);
    for seed in 0..seeds {
        run(seed, 250);
    }
}

#[test]
fn invariant_checker_detects_a_corrupted_grid() {
    let mut term = Terminal::new(10, 3);
    term.put_char('中');
    assert!(term.check_invariants().is_ok());
    // Break the pair: overwrite the dummy with an ordinary cell.
    term.primary.lines[0][1] = Cell::blank();
    assert!(term
        .check_invariants()
        .unwrap_err()
        .contains("without a trailing dummy"));
}
