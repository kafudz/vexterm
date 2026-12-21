# Changelog

History note: this project was renamed twice — `st-rs` (0.1.x) →
`strust` (0.1.1–0.2.0) → `vexterm` (0.3.0). Version numbers are
continuous across the renames; tags `v0.1.0`/`v0.2.0`/`v0.3.0` exist
on GitHub from those eras.

## Unreleased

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

## 0.3.4

- Powerline separators U+E0B4/U+E0B6 (Starship presets) now draw as
  rounded wedges with an elliptical profile and blunt pill tip
  instead of straight triangles, matching the Tokyo Night preset's
  separated-pill look.

## 0.3.3

- Fixed stale segment-colored slab under the prompt after a
  `cd`/scroll with damage-tracking compositors (rwm): partial
  damage-rect presents could leave a one-row-shifted copy of the
  previous row on screen. Frames are now always presented in full
  (redraws are already coalesced to ~60 Hz); damage bands are still
  computed for the row cache.

## 0.3.2

- Fixed Starship prompts rendering literal `\[`/`\]` readline
  ignore-markers: the parser now consumes `\[ … \]` markers in Ground
  without rendering them, while escape sequences *inside* the markers
  still apply (they carry the segment colors); literal backslashes
  not starting a marker still render. The PTY environment also
  advertises `TERM_PROGRAM=vexterm`. Regression tests cover marker
  stripping, inner-escape colors, and literal backslashes.
- Rounded powerline separators U+E0B4–U+E0B7 (Starship powerline
  presets) now render procedurally like U+E0B0–U+E0B3.

## 0.3.1

Breaking rename from `strust` to `vexterm` — not drop-in compatible
with `strust` packages/shims using the old names.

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

## Since 0.2.0 (strust era)

- Renderer: fixed ghost cursor / stale sixel damage after the
  cursor or an image moved (previous-frame overlay bands are now
  re-damaged; overlapping bands merged).
- Renderer: fixed black bars on top/bottom after surface resize
  (full-frame damage on size change; X11 window background now
  matches the palette-aware frame fill). Slack-pixel test coverage
  for grow and shrink.
- Terminal: fixed cursor corruption on resize when the cursor sat
  on a blank row below the text (kept window now ends at
  `max(last content row, cursor row)`); added a deterministic
  seeded resize-roundtrip property test (300 cases).
- Alert titles: transient alerts no longer clobber the child's
  stored title; expiry restores the child's current title.
- Glyphs: swash-missing glyphs render a visible `.notdef`
  substitute instead of silently blanking.
- Repaints present with damage bands (`present_with_damage`,
  full-present fallback) instead of always uploading full frames.
- DECRQSS (`DCS $q … ST`) status reports — cursor style, SGR
  attributes, scroll region — with bounded payload handling;
  (long-standing feature, now documented in the README).

## 0.2.0

Breaking rename from the original `st-rs` name (binary, package,
`TERM`, and environment variables all changed; see git history).
Version bumped `0.1.1` → `0.2.0` for the rename.

## 0.1.1

Last `st-rs`-named release: terminal emulator (winit/softbuffer,
PTY sessions, sixel, COLRv1 color fonts via bounded painter,
DECRQSS) with the full test/CI suite. The `strust` rename shipped
as `0.1.1` in-tree before the `0.2.0` bump above.

## 0.1.0

Initial tagged release (as `st-rs`).
