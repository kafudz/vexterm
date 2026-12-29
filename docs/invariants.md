# Terminal and PTY invariants

Checked by `Terminal::check_invariants()` (see `src/terminal.rs`) and
exercised by the randomized test in `src/terminal/tests/invariants.rs`
(`VEXTERM_SOAK_SEEDS=N cargo test --release --lib random_operation` widens it).

## Grid and cursor (per screen, primary and alternate)
- `lines.len() == rows`, every line has exactly `cols` cells, `wrapped.len() == rows`, `tab_stops.len() == cols`.
- Cursor and saved cursor are inside `cols x rows`.
- `scroll_top <= scroll_bottom < rows`.
- A wide lead cell is always followed by a `wide_dummy` cell; a `wide_dummy` always follows a wide lead. This holds in scrollback lines too.
- `prefix_len <= cluster_len <= MAX_COMBINING_MARKS_PER_CELL`.

## Scrollback
- `view_offset <= history.len()`.
- `history.len()` never exceeds the per-session limit and the global cell budget.

## PTY session (`src/pty.rs`)
- Rendering and terminal state never touch PTY threads; the UI only sees bounded queues.
- Each child is reaped exactly once, by the wait thread, which then sets `exited`.
- No signal is sent once `exited` is set (avoids signalling a recycled pid).
- `terminate()` is idempotent and non-blocking: SIGHUP, then SIGTERM after 300 ms, then SIGKILL after a further 700 ms (process group and leader).
- Failed spawn paths kill (SIGKILL) and reap the child before returning.
- Residual limitation: a grandchild that survives its session leader and keeps the slave open keeps the reader thread blocked until it exits.
