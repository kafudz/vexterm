# vexterm

A small Rust port of suckless `st` — winit/softbuffer window,
portable-pty child processes, software rendering. This crate's own code
forbids `unsafe` (`#![forbid(unsafe_code)]`); platform dependencies
(winit, x11rb, portable-pty, arboard, swash) contain unsafe code internally,
as any FFI-backed stack must.

## Build

```sh
cargo build --release
cargo test
tic -sx -o "$HOME/.terminfo" vexterm.info   # terminfo for vexterm-256color
```

## Usage

```
vexterm [-aiv] [-c class] [-f font] [-g geometry] [-n name] [-o iofile]
        [-t title] [-T title] [-w windowid] [[-e] command [args ...]]
```

`-a` disables the alternate screen; `-l`/`-i` are accepted but unsupported.
Defaults live in `src/config.rs`: JetBrainsMono Nerd Font Mono (real Bold,
Italic and Bold Italic faces when installed, Nerd/CJK/color-emoji fallbacks), pastel theme on a
`#121314` background, 15px internal border. Rasterization is swash-first
(hinted) and is the only rasterizer; fontdue is retained solely for font
parsing/metrics (`has_glyph`, advances, line metrics). Glyphs swash cannot
rasterize (color/oversized outlines) render a visible `.notdef` substitute.

Environment: `VEXTERM_FONT`, `VEXTERM_BOLD_FONT`, `VEXTERM_FALLBACK_FONTS`,
`VEXTERM_CJK_FONT` / `VEXTERM_CJK_REGION`, `VEXTERM_COLOR_EMOJI_FONT`,
`VEXTERM_OSC52` (`write`/`read-write`, off by default).

Other scripts: a character the fonts above lack is looked up among the installed
fonts with fontconfig (`fc-list`), so coverage follows what is installed. Arch:
`noto-fonts noto-fonts-cjk noto-fonts-emoji`; Debian/Ubuntu: `fontconfig
fonts-noto-core fonts-noto-cjk fonts-noto-color-emoji`. Arabic letters are not
yet joined into their cursive forms.

Keys: copy/paste `Ctrl+Shift+C/V`, `Shift+Insert` / `Ctrl+Shift+Y` (PRIMARY),
middle-click paste (PRIMARY), mouse select (double-click word, triple-click
line), `Alt`+drag or `Ctrl+Shift`+drag block selection, `Shift+PgUp/PgDn`
scrollback, `Ctrl+Shift+PgUp/PgDn` zoom, `Ctrl+Shift+Home` reset zoom.

Also supported: IRM insert mode (`CSI 4h`), DECSCNM reverse video
(`CSI ?5h`), word delimiters (`config::WORD_DELIMITERS`,
`VEXTERM_WORD_DELIMITERS`), key remaps (`VEXTERM_KEYMAP="F9=\e[20~;q=quit"`),
DEC printer spooling (`CSI 5i` / `?5i` / `4i` → `VEXTERM_PRINTER_FILE`,
default `$XDG_RUNTIME_DIR/vexterm-printer.log`, falling back to
`/tmp/vexterm-printer.log`; opened with `O_NOFOLLOW`/`O_NONBLOCK` as a
regular file owned by the current user and kept at mode `0600`), window
operations (`CSI …t` reports and
resizes), DECRQSS status reports (`DCS $q … ST` for cursor style, SGR
attributes, and scroll region), sixel images, full UAX #9 bidirectional
text at draw time (`unicode-bidi`: explicit embeddings/overrides/isolates,
weak/neutral/implicit resolution, L1/L2 reordering, L4 bracket mirroring;
bidi format controls are zero-width and hidden; logical order is preserved
for copy/selection and wide cells stay atomic), and COLRv1 color fonts via a
bounded painter fallback (solid, three-point linear, two-circle focal-point
radial, and sweep gradients with pad/repeat/reflect over the stops' own
interval; transforms, clips, layers, and all COLR composite modes —
Porter-Duff, Plus, separable and non-separable HSL blends in sRGB).

## Terminal compatibility and tests

- `tests/vt_conformance.rs` covers CSI/OSC/DCS/DCS-sixel/APC/PM/SOS sequences,
  DEC/ANSI modes, cursor save/restore, scrolling regions, SGR, charsets and
  mouse/focus/paste modes.
- `tests/terminfo.rs` validates `vexterm.info` against the parser/terminal and
  application input encodings without requiring ncurses.
- `scripts/conformance.py` drives real `vttest` menus 1, 2, 3 and 8 and
  compares each 80x24 screen with tmux.
- `scripts/compatibility.py` compiles `vexterm.info` with `tic`, validates the
  compiled capabilities with `tput`/`infocmp`, and exercises Vim, Neovim, tmux,
  Bash, Fish and Zsh in headless PTYs rendered through `examples/screendump`.

See [docs/terminal-compatibility.md](docs/terminal-compatibility.md) for the
reproducible commands, recorded results, supported sequences, and the explicit
list of unsupported/ignored sequence families.

## Linux desktop compatibility

`scripts/desktop_compat.py` drives the built binary in isolated X11 (Xvfb
with openbox/fluxbox/i3/icewm/rwm) and Wayland (headless Sway, labwc, cage)
sessions and records pass/fail/skip/n-a results for window basics, focus,
resize/minimize where supported, HiDPI/fractional scale, suspend/resume,
output hotplug/reconnect, clipboard ownership/selection, keyboard layouts,
and OSC 52 policies.

See [docs/linux-desktop-compatibility.md](docs/linux-desktop-compatibility.md)
for the reproduction commands, tool versions, and the recorded matrix,
including explicit N/A rows for hardware and compositor capabilities that
could not be exercised on this host.

## Security

`docs/security-audit.md` records the audit of untrusted terminal output:
parser bounds, image/clipboard/printer limits, thread lifecycle, and
dependency advisories, with reproduction commands (`tests/security.rs`,
`cargo audit`, and the libFuzzer targets under `fuzz/`).

## Packaging

- `packaging/local/PKGBUILD` builds `vexterm` from the current source tree
  (including uncommitted changes) and derives `pkgver` from `Cargo.toml`.
  Run `cd packaging/local && makepkg -si`, or use
  `scripts/build-package.sh` to build from a scratch copy into `dist/`.
- `packaging/git/PKGBUILD` builds the `vexterm-git` VCS package from the
  GitHub repository with a dynamic `pkgver()`.
- `scripts/release.sh` cuts patch-only releases: it bumps `Cargo.toml` /
  `Cargo.lock`, promotes `CHANGELOG.md`, updates the static `pkgver` in
  `packaging/git/PKGBUILD`, verifies formatting/lints/tests, then commits
  and tags that release commit and pushes branch and tag atomically.
  Pushing the tag triggers the GitHub workflow that attaches Arch packages.

## Configuration

Optional persistent configuration at `~/.config/vexterm/config.toml`
(shell, scrollback, cursor, font, window size, colors, behavior), validated
before use, reloadable at runtime for safe settings, with `VEXTERM_*`
environment variables and CLI flags still taking precedence. Scrollback
search is `Ctrl+Shift+F`. See [docs/configuration.md](docs/configuration.md)
for all settings and [docs/production-roadmap.md](docs/production-roadmap.md)
for the roadmap status (tabs/splits are the next architectural step).

## License

MIT — see `LICENSE` (upstream `st` notice retained).
