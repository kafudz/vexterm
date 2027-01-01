# Changelog

## Unreleased

- Fixed: Hindi, Thai, Bengali, Tamil, Ethiopic and many other scripts no longer draw as tofu. A character the built-in font list does not cover is now looked up among the installed fonts through fontconfig and drawn within its cells. The packages now depend on `fontconfig`, `noto-fonts`, `noto-fonts-cjk` and `noto-fonts-emoji`.
- Fixed: the window no longer blanks on every resize step on X11 (north-west bit gravity), and the window attributes are now applied reliably instead of being silently lost when they raced window creation.
- Fixed: a click without a drag no longer highlights a cell like a second cursor or overwrites PRIMARY.
- Changed: an unfocused window draws a hollow cursor.

## 0.3.11 (tag `v0.3.11`)

- Rendering: powerline separators are anti-aliased; U+E0B4-E0B7 are true half ellipses; U+E0B1/E0B3 draw chevrons instead of crosses.
- Rendering: real Italic/Oblique and Bold Italic faces are used when installed; bold prefers Bold over SemiBold and is found for names like `DejaVuSansMono.ttf`; synthetic slant is sub-pixel.
- Rendering: glyph coverage is no longer gamma-lifted, so stems have the font's own weight.
- Fixed: PTY termination now escalates SIGHUP -> SIGTERM -> SIGKILL, so children that ignore SIGHUP no longer outlive the session; failed spawn setup can no longer hang in `wait`; no signal is sent after the child is reaped.
- Added: `PtySession::spawn_with` (headless notifier), `Terminal::check_invariants`, `tests/pty_lifecycle.rs`, `tests/config_faults.rs`, randomized invariant test, `docs/invariants.md`, `docs/reliability-report.md`, reliability and nightly soak CI jobs.

## 0.3.9 (tag `v0.3.9`)

- Added a persistent TOML configuration system (`src/config_file.rs`,
  `docs/configuration.md`): validated loading of `~/.config/vexterm/config.toml`
  (shell, scrollback, cursor style/blink, font family/size/bold, window size,
  default colors, copy-on-select, confirm-close), permission hardening
  (owner-only, not group/world-writable), schema-version migration gate,
  and runtime reload of safe settings via mtime polling. Environment
  variables and CLI flags keep precedence.
- Added searchable scrollback: `Ctrl+Shift+F` searches history+screen
  (case-insensitive, cell-accurate), highlights matches via the selection
  rendering, `Enter`/`F3` cycles with wraparound, `Esc` restores the prior
  selection. Terminal core gains `search`/`reveal_line` APIs.
- Renderer instrumentation: `renderer-profile` now breaks frame time into
  shaping vs rasterization sub-timers; app update (parser) time is
  measurable under `VEXTERM_PROFILE`; glyph cache eviction is CLOCK
  second-chance; added render throughput benchmark and max-font/max-scale
  render tests.
- Fixed `StartupWMClass` in `vexterm.desktop` to match the actual WM_CLASS
  (`VexDesktop`).

## 0.3.8 (tag `v0.3.8`)

- Fixed: CUU/CUD/CNL/CPL now stop at the scroll margins like xterm (found by differential fuzzing against tmux; regression test `vertical_cursor_moves_stop_at_scroll_margins`).
- Added: `scripts/differential_fuzz.py` and `examples/screendump_cursor.rs`.

## How to read the version history

This repository's imported history begins at a tree whose embedded
version was **0.1.1** (under the `st-rs` name, then renamed in-tree).
There is **no `v0.1.1` tag in this repository**; the first tag here,
`v0.1.0`, points at a `strust`-named tree whose embedded
`Cargo.toml`/`PKGBUILD` version is `0.1.1`. The sections below follow
the tags actually present on GitHub, and features that predate the
import are collected under “Since the reviewed 0.1.1 baseline”
instead of being attributed to a tagged release that does not exist
here.

## 0.3.8 (tag `v0.3.8`)

- Added automated VT conformance matrices (`tests/vt_conformance.rs`) covering
  CSI cursor/erase/edit/tab/repeat operations, OSC titles/colors/OSC 52,
  DECRQSS and sixel DCS, APC/PM/SOS cancellation, ANSI/DEC modes and
  transitions, DECSC/DECRC and scroll margins, SGR, cursor save/restore and
  mouse/focus/bracketed-paste modes.
- Expanded `scripts/conformance.py` from the original cursor/screen menus to
  scripted vttest differential coverage of menus 1, 2, 3 and 8 (36 screens)
  against tmux, with explicit exclusions for unsupported double-size lines,
  VT52 mode and interactive key/report tests.
- Added `tests/terminfo.rs` plus `scripts/compatibility.py` to validate
  `vexterm.info` (including `tic`/`tput`/`infocmp` and compiled capabilities)
  and run Vim, Neovim, tmux, Bash, Fish and Zsh through a real PTY and
  `examples/screendump` with terminal query replies.
- Fixed C1 ST (`0x9c`) terminating OSC and ignored string types; DECSC/DECRC now
  preserves auto-wrap and origin mode; IL/DL (`CSI L`/`CSI M`) are no-ops
  outside the active scroll region; application-mode Home/End now send
  `SS3 O H`/`SS3 O F` matching terminfo `khome`/`kend`.
- Extended `vexterm.info` with `setrgbf`, `setrgbb`, `dim`, `ech`, `rep`,
  `ritm`/`sitm`, `smir`/`rmir`, `cbt`/`kcbt` and `kf5`–`kf24`; output movement
  capabilities remain CSI while application-mode key capabilities match DECCKM.
- Documented supported and deliberately unsupported/ignored sequences, the
  reproducible compatibility commands and the recorded test report in
  `docs/terminal-compatibility.md` and the README.
- Differential tmux fuzz campaign (`scripts/differential_fuzz.py`, ~335
  seeds across ascii/wide/combining vocabularies): fixed REP repeating the
  base letter instead of the last combining scalar, and DECALN now homes
  the cursor and resets scroll margins per VT510. Harness fixes: tmux tab
  expansion normalization, screendump examples emit combining marks,
  origin-mode/charset/CSI s-u/DECALN ops, and a `--max-differing` CI budget.
  All remaining divergences are documented tmux deviations (see
  `docs/engineering-report.md`).
- Added DECRPM mode reports (`CSI Ps $ p`): one reply per requested mode
  for tracked ANSI/DEC modes.
- Expanded PTY integration tests: child winsize after resize, session-log
  capture through the hardened opener, and binary exit when the child
  exits; committed fuzz seeds now replay in the ordinary test suite.
- CI: differential-fuzz budget step in the conformance job and a nightly
  `fuzz-smoke` job (parser + chunking targets).
- Added a Linux desktop compatibility harness (`scripts/desktop_compat.py`,
  `scripts/desktop_probe.py`, `scripts/desktop_input.c` and the protocol XML
  under `scripts/protocols/`): isolated Xvfb runs with openbox/fluxbox/i3/
  icewm/rwm plus headless Wayland sessions (Sway, labwc, cage), covering
  window basics, focus, resize/minimize where supported, HiDPI/fractional
  scale, suspend/resume simulation (SIGSTOP/SIGCONT), output hotplug/
  reconnect, clipboard/selection, keyboard layouts and OSC 52 policies.
- Windows now size from logical metrics and re-apply the exact physical
  size when the scale factor changes, so a HiDPI scale change preserves
  the terminal grid while PTY pixel dimensions follow the scale; window
  sizing uses pure helpers (`desired_window_size_for`, `pty_pixel_size_for`)
  with regression tests, and IME preedit/commit text truncation shares
  the UTF-8-safe `clamp_utf8_prefix` helper.
- rwm focus handling no longer uses the EWMH-only
  `xdotool windowactivate --sync`, which timed out under rwm; `windowfocus`
  is used instead.
- Security audit of untrusted terminal output (`docs/security-audit.md`):
  capped REP expansion (`MAX_REP_COUNT`), total pixel writes and transient
  area in the sixel decoder, `CSI … t` resize dimensions, and the on-disk
  printer file (16 MiB); scroll regions now use a single drain+splice;
  paste sanitization is a streaming pass bounded at the cap; the `-o`
  session log uses the hardened private-file opener; relative
  `XDG_RUNTIME_DIR` values are ignored; COLRv1 painter layer bytes and
  transform depth are budgeted and mask sampling saturates; window titles
  strip bidi format controls; font opens cannot block on FIFOs; `$SHELL`
  must be absolute and `fc-match` resolves from absolute paths only;
  accepted OSC 52 writes raise a title alert; drop/open-failure warnings
  are rate-limited. Regression coverage in `tests/security.rs` (18 tests)
  plus unit tests, and `swash` updated to 0.2.11. `cargo audit` reports no
  vulnerabilities (two unmaintained-crate warnings at latest upstream).

## 0.3.7 (tag `v0.3.7`)

- Fix: `scripts/release.sh --install-bin` now resolves the built binary
  through `CARGO_TARGET_DIR` (defaulting to `target`) and verifies its
  reported version before atomically replacing the destination, so it
  cannot install a stale binary from an old repo-local `target/`.
  Regression test: `release_install_bin_honors_external_cargo_target_dir`.

## 0.3.6 (tag `v0.3.6`)

- `packaging/local/PKGBUILD` builds the Arch package from the local
  source tree, deriving `pkgver` from `Cargo.toml`.
- `packaging/git/PKGBUILD` builds the `vexterm-git` VCS package from the
  GitHub repository with a dynamic `pkgver()`.
- `scripts/build-package.sh` builds `packaging/local/PKGBUILD` in a
  scratch copy (keeping the worktree clean) and copies the package plus
  `PKGBUILD` to `dist/`.
- Release flow: `scripts/release.sh` updates `Cargo.toml`, `Cargo.lock`,
  `CHANGELOG.md` and the static `pkgver` in `packaging/git/PKGBUILD`,
  runs fmt/clippy/tests (and `makepkg --printsrcinfo` when available),
  commits once, tags that release commit (no PKGBUILD pin commit), and
  pushes branch and tag atomically. `scripts/git-hooks/post-commit` is
  now a no-op compatibility stub.
- Fix: shrinking the window on the alternate screen left the cursor
  outside the grid (found by fuzzing).
- Fix: C0 controls inside ESC and CSI sequences are now executed.
- Fix: DECSC/DECRC (`ESC 7`/`ESC 8`) save and restore G0/G1 and the
  active set.
- Fix: DECCOLM (`CSI ?3 h/l`) resets margins, homes and clears. The
  window width does not change.
- Added `cargo-fuzz` targets and a scripted vttest conformance run
  (`scripts/conformance.py`), both run in CI.
- Split `parser.rs`, `render/cell.rs` and `render/colr.rs` into modules.
- Hardening: PTY setup failures close descriptors, clear queued input
  and kill/reap the child; reader/writer errors close the corresponding
  state so blocked writers cannot spin; output and input queues remain
  bounded and child waits stay off the UI thread.
- Hardening: CAN/SUB now aborts OSC, ignored string and sixel/DECRQSS
  states as well as DCS, and sixel/DECRQSS payload caps account for
  two-byte escape pairs. Malformed sixel payloads are rejected.
- Hardening: removed panic-capable indexing from glyph lookup and cache
  fallbacks, bounded font-advance snapping, guarded renderer damage and
  bitmap coordinate arithmetic, and bounded COLRv1 layer/clip depth and
  image payload validation.
- Hardening: DEC printer output open refuses symlinks/FIFOs, verifies a
  regular file owned by the current user, and tightens existing files to
  mode `0600` before appending.

## 0.3.5 (tag `v0.3.5`)

- Full UAX #9 bidirectional text rendering via `unicode-bidi` 0.3.18 and
  `unicode-bidi-mirroring` 0.4: explicit embeddings, overrides and isolates
  (LRE/RLE/LRO/RLO/PDF/LRI/RLI/FSI/PDI), weak/neutral/implicit resolution,
  L1/L2 reordering (including RTL base paragraphs, so `שלום abc` now draws
  as `abc םולש`), and L4 bracket mirroring at odd levels. Bidi format
  controls are zero-width, invisible, excluded from shaping, and never
  insert a dotted circle; cells stay in logical order for selection/copy
  and wide cells remain atomic. Purely LTR rows keep the fast path.
- COLRv1 gradient fidelity: linear gradients honor the `p2` rotation point
  and reject ill-formed geometry; radial gradients implement the WHATWG
  two-circle conical algorithm with focal points (largest `ω` wins) and
  transparent unpainted cone/strip regions; sweep gradients handle
  inverted start/end angles; `pad`/`repeat`/`reflect` extend operates over
  the stops' actual `[min, max]` interval, including duplicate offsets.
- COLRv1 `PaintComposite` now supports all 28 composite modes: Porter-Duff
  variants, `Plus` clamped additive, every separable blend mode
  (multiply/screen/overlay/darken/lighten/color-dodge/color-burn/hard-light/
  soft-light/difference/exclusion), and non-separable HSL blends
  (hue/saturation/color/luminosity) using sRGB W3C formulas.
- Fixed the `░▒▓` lead-in of Starship presets (tokyo-night and others)
  rendering as a diagonal wedge: shade glyphs U+2591..2593 are now drawn
  as uniform 25% / 50% / 75% blends of the foreground over the cell
  background instead of a position-based stipple whose period was wider
  than a cell.
- Fixed readline ignore-marker handling hiding ordinary output: `\[ ... \]`
  in program output (regexes, LaTeX, markdown) used to be swallowed, and an
  unterminated `\[` suppressed every later character on screen (including
  the prompt). Only `\[` immediately followed by an escape sequence and the
  matching `\]` are consumed now; text is never suppressed. Regression
  tests cover chunk-split markers, literal `\[`/`\]`, and unterminated
  markers.

## 0.3.4 (tag `v0.3.4`)

- Powerline separators U+E0B4/U+E0B6 (Starship presets) now draw as
  rounded wedges with an elliptical profile and blunt pill tip
  instead of straight triangles, matching the Tokyo Night preset's
  separated-pill look.
- Starship prompt fixes (see commit `6e83905`, after the `v0.3.4`
  tag): readline-marker escape handling and shade-glyph rendering
  are listed under 0.3.5.

## 0.3.3 (tag `v0.3.3`)

- Fixed stale segment-colored slab under the prompt after a
  `cd`/scroll with damage-tracking compositors (rwm): partial
  damage-rect presents could leave a one-row-shifted copy of the
  previous row on screen. Frames are now always presented in full
  (redraws are already coalesced to ~60 Hz); damage bands are still
  computed for the row cache.

## 0.3.2 (tag `v0.3.2`)

- Fixed Starship prompts rendering literal `\[`/`\]` readline
  ignore-markers: the parser consumed `\[ … \]` markers in Ground
  without rendering them, while escape sequences *inside* the markers
  still applied (they carry the segment colors); literal backslashes
  not starting a marker still render. The PTY environment also
  advertises `TERM_PROGRAM=vexterm`. Regression tests cover marker
  stripping, inner-escape colors, and literal backslashes.
- Rounded powerline separators U+E0B4–U+E0B7 (Starship powerline
  presets) rendered procedurally like U+E0B0–U+E0B3 at the time;
  superseded by the rounded-wedge shapes in 0.3.4.

## 0.3.1 (tag `v0.3.1`)

- Parser: CAN/SUB now abort an in-flight DCS string (sixel/DECRQSS)
  instead of being ignored, so text after an aborted request still
  renders. Regression coverage in
  `decrqss_rejects_unsupported_and_malformed_requests`.
- Renderer/present: after a WM/compositor re-expose (e.g. rwm
  refresh), the next frame re-uploads the full height instead of
  leaving the exposed region dark/stale (`force_full_damage` on
  `Occluded(false)`/`Focused(true)`).
- Release automation: `scripts/release.sh` (patch-only tags) and an
  opt-in post-commit PKGBUILD pin hook (see “Since the reviewed
  0.1.1 baseline” for the hook's known one-commit pin lag).

## 0.3.0 (tag `v0.3.0`)

Breaking rename from `strust` to `vexterm` — not drop-in compatible
with `strust` packages/shims using the old names. Version bumped
`0.2.0` → `0.3.0` for the rename; there is no `v0.1.1` tag in this
repository (see “How to read the version history”).

- Binary renamed `strust` → `vexterm`; package `strust` → `vexterm`;
  crate `strust` → `vexterm`; GitHub repo `kafudz/strust` →
  `kafudz/vexterm`.
- `TERM` is now `vexterm-256color`; the `strust`/`strust-256color`
  terminfo entries were removed. Shells exporting
  `TERM=strust-256color` will get "unknown terminal type" until
  updated (e.g. `export TERM=vexterm-256color`, or delete the export
  and let vexterm set it).
- Environment variables: `VEXTERM_*` only. The former `STRUST_*`
  spellings are no longer read; rename them in shell configs
  (`VEXTERM_FONT`, `VEXTERM_KEYMAP`, `VEXTERM_OSC52`, …).
- Printer spool default is now `vexterm-printer.log` (was
  `strust-printer.log`).
- PKGBUILD: `conflicts`/`replaces` cover `strust` so existing
  installs upgrade cleanly.

## Since the reviewed 0.1.1 baseline

The following work was present in, or landed immediately after, the
reviewed 0.1.1-era tree. It is listed here, rather than under a
fictitious `v0.1.1` heading, because this repository's tags are
`v0.1.0`, `v0.2.0`, and `v0.3.x` only.

- Renderer (ghost cursor): fixed a ghost cursor left behind when
  the cursor moved without the row text changing — the previous
  cursor row is now re-damaged (and overlapping bands merged), and
  the same treatment covers moved/removed sixel spans. Regression
  test: `cursor_move_damages_previous_cursor_row`.
- Renderer (resize bars): fixed black bars on the top/bottom after
  a surface resize — a size change now damages the full frame
  (border/slack pixels included) and the X11 window background
  matches the palette-aware frame fill. Regression test:
  `surface_resize_damages_full_frame_including_slack` (grow and
  shrink), superseding the earlier throwaway slack probe.
- Terminal (resize reflow): fixed cursor corruption when resizing
  with the cursor on a blank row below the text (e.g. after a final
  newline) — the kept window now ends at
  `max(last content row, cursor row)` instead of clamping the cursor
  onto the last text row and overwriting output on the next
  keystroke. Added a deterministic seeded resize-roundtrip property
  test (300 cases) over random contents and resize sequences.
- Terminal (alert titles): transient alert titles no longer
  clobber the child's stored title; on expiry the child's current
  title (including a `-t` initial title and updates made during the
  alert window) is restored.
- Glyphs: glyphs swash cannot rasterize (color/oversized outlines,
  empty `.notdef`) render a visible `.notdef` substitute — glyph 0's
  outline or a synthesized hollow box — with the requested advance,
  instead of silently blanking; legitimately empty glyphs (space)
  stay blank.
- Repaints (originally): presenters used damage bands
  (`present_with_damage`, full-present fallback) instead of always
  uploading full frames; superseded for presentation by the 0.3.3
  full-present change above, with band computation retained for the
  row cache.
- DECRQSS: `DCS $q … ST` is implemented for cursor style (`"q`),
  SGR attributes (`m`), and scroll region (`r`); unsupported
  requests reply `DCS 0$r ST`, payloads are bounded, and CAN/SUB abort handling (see 0.3.1). Tests:
  `decrqss_reports_cursor_style_sgr_and_scroll_region` (positive)
  and `decrqss_rejects_unsupported_and_malformed_requests`
  (negative: unknown final byte, empty request, unsupported prefix,
  sixel-shaped bare `q`, overlong cursor-style request, CAN-aborted
  request, oversized payload).

## 0.2.0 (tag `v0.2.0`)

Breaking rename from the original `st-rs` name (binary, package,
`TERM`, and environment variables all changed; see git history).
Version bumped `0.1.1` → `0.2.0` for the rename.

## 0.1.0 (tag `v0.1.0`, embedded version 0.1.1)

First tag in this repository's imported history. It points at a
`strust`-named tree embedding version `0.1.1` (not an `st-rs 0.1.0`
tree, and there is no `v0.1.1` tag in this repository). The work in
that tree — winit/softbuffer rendering, PTY sessions, sixel, COLRv1
color fonts via a bounded painter, DECRQSS, and the full test/CI
suite — is summarized under “Since the reviewed 0.1.1 baseline”
above so the notes do not attribute it to a nonexistent tag.
