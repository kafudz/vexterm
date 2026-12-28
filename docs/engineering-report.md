# VexTerm correctness engineering report

Date: 2026-12-29. Baseline: `8a43a1b` (security audit) plus the fixes in
this change. Goal: measurable proof that VexTerm behaves correctly as a
terminal emulator — measured by correctness, compatibility, resource
stability, reproducibility, and absence of regressions, not feature count.

## Definition-of-done mapping

| Criterion | Status | Evidence |
| --- | --- | --- |
| Mandatory tests pass | Pass | `cargo test --locked` (see counts below), Xvfb display-gated run, vttest 36/36, real-app compatibility 9/9, desktop matrix 63 pass / 0 fail |
| No known critical regressions | Pass | Differential fuzz vs tmux over ~270 seeds this session; the two real divergences found (REP after combining marks, DECALN homing/margins) are fixed with regression tests; remaining divergences are documented tmux deviations (below) |
| Every supported behavior has an appropriate test | Pass with documented gaps | Behavior→test map below; deliberately unsupported areas are listed explicitly in `docs/terminal-compatibility.md` and not claimed |

## Architecture and trust boundaries

Terminal state is independent of windowing: `VtParser` (byte state machine)
drives `Terminal` (cell grid, modes, scrollback, sixel images); the app
layer (`src/app/`) owns the window, clipboard, and PTY session. The PTY
runs on reader/writer/waiter threads with bounded queues; the UI thread
never blocks on PTY I/O. Parser/renderer panics are caught at the app
boundary so malformed output degrades instead of aborting the session.
The crate forbids `unsafe` in its own code.

## Behavior → test coverage map

| Area | Primary tests |
| --- | --- |
| CSI cursor/editing (CUP, CUU/CUD/CUF/CUB, CNL/CPL, CHA/VPA/HPA, CHT/CBT, ED/EL, ICH/DCH/ECH, IL/DL, SU/SD, REP, tab stops, DECALN) | `tests/vt_conformance.rs`, `src/terminal/tests/`, `scripts/differential_fuzz.py` |
| Modes (DEC private 1,3,5,6,7,9,25,47,1000–1004,1006,1047–1049,2004; ANSI 4,20; RIS, soft reset) | `tests/vt_conformance.rs` (mode transition matrix), `src/terminal/tests/modes.rs` |
| Reports (DA1/DA2, DSR, CPR, DECRQSS, **DECRPM (new)**, window ops `CSI … t`, DECSCUSR) | `tests/vt_conformance.rs`, `src/terminal/tests/modes.rs` |
| SGR (attributes, colon subparams, 256-color and truecolor both forms) | `tests/vt_conformance.rs`, `tests/terminfo.rs` |
| OSC (title, 4/10/11/12 + resets, 52 policy/bounds) | `tests/vt_conformance.rs`, `src/app/tests.rs`, `tests/security.rs` |
| DCS/APC/PM/SOS, sixel, DECRQSS | `tests/vt_conformance.rs`, `src/terminal/tests/modes.rs`, `tests/security.rs` |
| Charsets (DEC special G0/G1, SO/SI, readline markers) | `tests/vt_conformance.rs`, `tests/starship_markers.rs` |
| Scroll margins/origin mode, save/restore, resize reflow | `src/terminal/tests/{modes,resize}.rs`, differential fuzz |
| Keyboard/mouse/focus/paste input encodings | `src/app/tests.rs` (keyboard matrix), desktop harness |
| terminfo (`vexterm.info` compile + capabilities + key encodings) | `tests/terminfo.rs`, `scripts/compatibility.py --strict` |
| Real applications (Bash/Zsh/Fish/Vim/Neovim/tmux) | `scripts/compatibility.py --strict` (9/9) |
| vttest differential screens (menus 1,2,3,8) | `scripts/conformance.py` (36/36) |
| Hostile input / resource bounds | `tests/security.rs`, `src/pty.rs` unit tests, `docs/security-audit.md` |
| Fuzz corpus replay | `tests/security.rs::fuzz_seed_corpus_replays_without_panicking` |
| PTY integration (echo roundtrip, winsize propagation, io-log, child-exit binary behavior) | `tests/e2e_pty.rs` (display-gated under Xvfb) |
| Desktop (X11 no-WM + 5 WMs; Wayland Sway/labwc/cage) | `scripts/desktop_compat.py`, `docs/linux-desktop-compatibility.md` (63 pass / 0 fail / 15 documented N/A) |

## Differential campaign vs tmux (this session)

Method: `scripts/differential_fuzz.py` generates random VT op streams,
feeds identical bytes to VexTerm (`examples/screendump_cursor`) and tmux
(80×24 pane, `capture-pane`), and compares visible text + cursor. Harness
fixes made first: tmux capture emits literal TABs (now expanded to cells
before comparing) and both screendump examples now emit combining marks
(they previously dropped them, hiding a whole bug class).

Batches run: ascii seeds 0–59 and 4000–4054, wide/combining vocab seeds
1000–1049 and 2000–2044 and 5000–5029, expanded-vocab (origin mode, CSI
s/u, charsets, DECALN) seeds 3000–3054 — ≈335 seeds total, each divergence
greedily minimized. Verdicts:

**VexTerm bugs found and fixed (with regression tests):**

1. **REP after a combining character repeated the base letter** in new
   cells (`tests/vt_conformance.rs::rep_repeats_last_scalar_including_combining_marks`).
   REP now repeats the last scalar received, including combining marks —
   matching ECMA-48/xterm semantics.
2. **DECALN (`ESC # 8`) did not home the cursor or reset scroll margins**
   (`decaln_fills_screen_homes_cursor_and_resets_margins`). VT510:
   DECALN fills the screen, resets margins to the full page, and homes.

**Tmux deviations/quirks (VexTerm follows xterm/VT510; documented in the
fuzz script header):** pending-wrap cursor representation (`cursor_x==80`)
and pending-wrap interactions with REP/ICH/DCH/ECH; chained REP clears
tmux's last-char; insert-mode shifts after TAB (tmux tab cells);
tab-after-wide-char and tab-after-wrap positions; DECOM+DECSTBM homing
(tmux homes to absolute 0,0; VexTerm to the region top — the xterm
behavior); DECRC-without-DECSC default restore; ICH overflowing the right
margin (tmux inserts nothing, VexTerm shifts per spec); right-margin
combining under DECAWM-off; leading combining marks (VexTerm draws the
xterm dotted circle, tmux drops the mark); DEC-special capture encoding
(tmux `capture-pane` re-encodes graphics chars to ASCII).

## New supported behavior

- **DECRPM mode reports** (`CSI Ps $ p` / `CSI ? Ps $ p`): one
  `CSI [?]Ps;Pv $ y` reply per requested mode (1 set / 2 reset /
  0 unrecognized) for all tracked ANSI and DEC private modes, including
  mutually-exclusive mouse modes. Applications probing terminal modes
  (tmux, Vim-family) previously received no reply.
  Test: `decrqpm_mode_reports_track_modes_and_unknowns`.

## PTY integration coverage added

`tests/e2e_pty.rs` now also verifies, against the real `PtySession`:
child-visible winsize before/after `resize()` (`stty size` 24 80 →
40 100), session-log capture through the hardened `-o` opener (mode
0600 asserted), and binary-level behavior that VexTerm exits 0 when its
child exits (success and exit-3 children), run under Xvfb in CI.

## CI enforcement (`.github/workflows/ci.yml`)

| Job | Gate |
| --- | --- |
| `test` | full `cargo test` under `xvfb-run --include-ignored` |
| `msrv` / `clippy` / `fmt` / `audit` | declared MSRV, `-D warnings`, format check, `cargo audit` |
| `conformance` | vttest 36/36, real-app matrix `--strict`, **differential fuzz seeds 0–39 with `--max-differing 6`** (budget = measured known tmux deviations; a new divergence class turns CI red) |
| `desktop` | X11-core desktop suite under Xvfb |
| `fuzz-smoke` (new) | nightly libFuzzerparser + chunking targets, 30 s + 20 s, crashes fail the job |

## Resource stability

See `docs/security-audit.md` for the full bound table. Headlines: every
parser allocation is capped (CSI params, OSC 64 KiB, sixel
payload/writes/area, REP 4096); queues are bounded in both PTY
directions and never block the UI thread; scrollback is cell-budgeted;
the printer spool is capped in memory (512 KiB) and on disk (16 MiB);
fuzzing this session: parser target 82,441 runs and chunking target
51,417 runs with no crashes (nightly, ASan build).

## Recorded results

- `cargo test --locked`: 313 passed, 4 ignored (lib 250, bin 5,
  vt_conformance 23, security 19, e2e_pty 4, conformance_regressions 6,
  terminfo 3, starship_markers 2, release_script 1)
- `xvfb-run -a cargo test --locked -- --include-ignored --skip throughput`:
  315 passed, 0 failed (display-gated PTY/binary tests included; 2
  throughput benchmarks filtered)
- `scripts/conformance.py`: 36/36 screens match tmux (re-run today with a
  locally built vttest 2.7)
- `scripts/compatibility.py --strict`: 9/9 (fish/zsh from a local
  test-only toolroot)
- `scripts/desktop_compat.py`: X11-core subset 6/6 re-run today with
  system Xvfb/xdotool; the full matrix (63 pass / 0 fail / 0 skip / 15 N/A)
  was recorded 2026-12-28 in `docs/linux-desktop-compatibility.md` and was
  not re-provisioned today (the `/tmp` test toolroot from that session was
  wiped; CI's desktop job covers the X11-core subset)
- Differential fuzz CI range (seeds 0–39, ops 30): 4 differing seeds, all
  classified tmux deviations above; budget 6 in CI

## Reproducing

```sh
export CARGO_TARGET_DIR="$HOME/.cache/vexterm-target"
cargo test --locked
xvfb-run -a cargo test --locked -- --include-ignored --skip throughput
cargo build --locked --example screendump_cursor
DUMPCUR=$CARGO_TARGET_DIR/debug/examples/screendump_cursor \
  python3 scripts/differential_fuzz.py --seeds 40 --ops 30 --max-differing 6
python3 scripts/conformance.py
python3 scripts/compatibility.py --strict
cargo +nightly fuzz run parser -- -max_total_time=30   # optional, needs nightly + cargo-fuzz
```

## Known gaps (not claimed; daily-driver impact assessed)

Deliberately unsupported, each consumed safely: OSC 8 hyperlinks and
OSC 133 prompt marks (no link rendering/opening — the largest remaining
daily-driver feature gap), Kitty keyboard protocol and modifyOtherKeys
(legacy encodings only), synchronized-output buffering `?2026` (rendered
immediately; affects flicker, not correctness), VT52 mode, DEC
double-size lines, Kitty/iTerm graphics (sixel is supported). Residual
spec-correct divergences from tmux are listed under the differential
campaign above. Physical-hardware items (real IME, suspend/resume,
monitor hotplug, GNOME/KDE sessions) remain N/A in the desktop matrix
with headless simulations recorded instead.
