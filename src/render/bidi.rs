//! Full UAX #9 bidirectional ordering at draw time.
//!
//! The `unicode-bidi` crate runs the Unicode Bidirectional Algorithm over
//! the logical text of a row: explicit embeddings, overrides and isolates
//! (LRE/RLE/LRO/RLO/PDF/LRI/RLI/FSI/PDI), weak/neutral/implicit resolution,
//! and rules L1/L2. Cells stay in logical order (selection/copy keep logical
//! order); this module only derives the visual draw order and the resolved
//! RTL flag used for bracket mirroring (UAX #9 L4).
//!
//! Bidi format controls are zero-width and live inside cell grapheme tails
//! (or a cell's leading prefix when emitted at the start of a row) so they
//! participate in the algorithm without occupying a column or being drawn.

use super::*;
use unicode_bidi::{BidiClass, BidiInfo};

pub(super) fn is_rtl_strong(ch: char) -> bool {
    matches!(unicode_bidi::bidi_class(ch), BidiClass::R | BidiClass::AL)
}

/// Zero-width UAX #9 formatting characters: ALM, LRM, RLM, LRE/RLE/PDF/
/// LRO/RLO, and LRI/RLI/FSI/PDI.
pub(super) fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch as u32,
        0x061c | 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069
    )
}

fn cell_needs_bidi(cell: &Cell) -> bool {
    is_rtl_strong(cell.ch)
        || is_bidi_control(cell.ch)
        || cell
            .bidi_prefix()
            .iter()
            .any(|ch| is_rtl_strong(*ch) || is_bidi_control(*ch))
        || cell
            .grapheme_tail()
            .iter()
            .any(|ch| is_rtl_strong(*ch) || is_bidi_control(*ch))
}

/// Whether a row contains anything that the full bidi algorithm can move or
/// affect. Purely LTR rows skip text construction and `unicode-bidi`.
pub(super) fn line_needs_bidi(line: &[Cell], limit: usize) -> bool {
    line.iter().take(limit).any(cell_needs_bidi)
}

/// Grapheme units of a line as (logical start column, width in cells).
/// Wide characters keep their continuation cell attached.
pub(super) fn bidi_units(line: &[Cell], limit: usize) -> Vec<(usize, usize)> {
    let mut units = Vec::new();
    let mut col = 0_usize;
    while col < limit {
        let Some(cell) = line.get(col) else {
            break;
        };
        if cell.wide_dummy {
            col = col.saturating_add(1);
            continue;
        }
        let width = cell.display_width().clamp(1, 2);
        units.push((col, width));
        col = col.saturating_add(width);
    }
    units
}

/// Resolved bidi layout of one row: visual unit order plus per-column RTL
/// flags (used for cursor placement and bracket mirroring).
pub(super) struct BidiLine {
    order: Vec<(usize, usize)>,
    rtl: Vec<bool>,
}

impl BidiLine {
    pub(super) fn new(line: &[Cell], limit: usize) -> Self {
        let units = bidi_units(line, limit);
        let mut rtl = vec![false; limit];
        if units.is_empty() || !line_needs_bidi(line, limit) {
            return Self { order: units, rtl };
        }

        // Reconstruct the logical paragraph text, recording the byte offset
        // of each unit's base scalar (leading controls are emitted before the
        // base scalar but map to no unit of their own).
        let mut text = String::new();
        let mut offsets = Vec::with_capacity(units.len());
        for &(start, _) in &units {
            let Some(cell) = line.get(start) else {
                break;
            };
            for &ch in cell.bidi_prefix() {
                text.push(ch);
            }
            offsets.push(text.len());
            text.push(cell.ch);
            for &ch in cell.grapheme_tail() {
                text.push(ch);
            }
        }

        let bidi = BidiInfo::new(&text, None);
        let mut order = Vec::with_capacity(units.len());
        let mut assigned = vec![false; units.len()];
        for para in &bidi.paragraphs {
            let (levels, runs) = bidi.visual_runs(para, para.range.clone());
            for run in runs {
                // `visual_runs` returns levels indexed by absolute byte
                // offset for a whole-text call; tolerate per-paragraph slices.
                let level = levels
                    .get(run.start)
                    .or_else(|| levels.get(run.start.saturating_sub(para.range.start)))
                    .copied()
                    .unwrap_or(para.level);
                let mut run_units = Vec::new();
                for (index, &offset) in offsets.iter().enumerate() {
                    if !assigned[index] && offset >= run.start && offset < run.end {
                        assigned[index] = true;
                        run_units.push(index);
                    }
                }
                if level.is_rtl() {
                    run_units.reverse();
                }
                for index in run_units {
                    let (start, width) = units[index];
                    let end = start.saturating_add(width).min(limit);
                    if start < end {
                        rtl[start..end].fill(level.is_rtl());
                    }
                    order.push((start, width));
                }
            }
        }
        // Controls or separators that produced no run keep their logical
        // position; never drop a unit from the frame.
        for (index, &unit) in units.iter().enumerate() {
            if !assigned[index] {
                order.push(unit);
            }
        }
        Self { order, rtl }
    }

    pub(super) fn order(&self) -> &[(usize, usize)] {
        &self.order
    }

    /// Whether any column resolved to an odd (RTL) embedding level.
    pub(super) fn has_rtl(&self) -> bool {
        self.rtl.iter().any(|&rtl| rtl)
    }

    pub(super) fn is_rtl(&self, logical_col: usize) -> bool {
        self.rtl.get(logical_col).copied().unwrap_or(false)
    }

    pub(super) fn visual_col(&self, logical_col: usize) -> usize {
        let mut visual = 0_usize;
        for &(start, width) in &self.order {
            if logical_col >= start && logical_col < start.saturating_add(width) {
                return visual.saturating_add(logical_col - start);
            }
            visual = visual.saturating_add(width);
        }
        logical_col
    }
}

/// Units in visual left-to-right order (identity for purely LTR lines).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn bidi_visual_order(line: &[Cell], limit: usize) -> Vec<(usize, usize)> {
    BidiLine::new(line, limit).order().to_vec()
}

/// Maps a logical column to its visual column under the UAX #9 reordering.
pub(super) fn bidi_visual_col(line: &[Cell], limit: usize, logical_col: usize) -> usize {
    BidiLine::new(line, limit).visual_col(logical_col)
}
