# Terminal compatibility report

This document records what `vexterm` implements, the terminal sequences it
deliberately ignores, and how to reproduce the automated compatibility matrix.
Terminal state is independent of windowing: the parser and `Terminal` can be
driven directly from bytes or from a real PTY, and every check below runs
headless.

## Reproducing the checks

```sh
# Optional external build directory (any CARGO_TARGET_DIR works).
export CARGO_TARGET_DIR="$HOME/.cache/vexterm-target"

cargo build --locked --example screendump
cargo test --locked
tic -sx -o "$(mktemp -d)" vexterm.info

# Differential vttest run against tmux, using the compiled screendump.
python3 scripts/conformance.py

# Terminfo + real application matrix (Vim, Neovim, tmux, Bash, Fish, Zsh).
python3 scripts/compatibility.py --strict
```

`scripts/conformance.py` honors `CARGO_TARGET_DIR` and `SCREENDUMP=`, and
accepts `VTTEST=`, `TMUX=` and `VTTEST_MENUS=` overrides.
`scripts/compatibility.py` honors `CARGO_TARGET_DIR` and `SCREENDUMP=`, and
accepts `TIC=`, `INFOCMP=`, `TPUT=`, `BASH=`, `FISH=`, `ZSH=`, `VIM=`,
`NVIM=` and `TMUX=`. Missing applications are printed as `SKIP`; `--strict`
makes any skip an error.

On a system without packaged tools, test-only copies can be placed on `PATH`:

- `vttest` 2.7 source: `https://invisible-island.net/datafiles/release/vttest.tar.gz`,
  built with `./configure --prefix=... && make install`.
- Fish and Zsh were provisioned from Arch packages into `/tmp/opencode/toolroot`
  for the recorded run below; any normal distribution package works. The Zsh
  check supplies an isolated `ZDOTDIR` and points `module_path` at the
  package's module directory when the compiled-in `/usr/lib/zsh/...` path does
  not exist.

## Recorded results

Environment for this report (initially recorded 2026-12-28, re-verified
2026-12-29 for the test counts and differential campaign below):

- Linux 6.18.71-2-lts x86_64
- rustc/cargo 1.100.0; ncurses 6.6.20251230
- vttest 2.7 (20251205)
- Vim 9.2 (patches 1-1571), Neovim 0.13.0, tmux 3.8a
- Bash 5.3.20(1), Fish 4.10.0, Zsh 5.9.3

| Check | Command | Result |
| --- | --- | --- |
| Rust library + integration tests | `cargo test --locked` | 313 passed, 4 ignored, 0 failed |
| Full suite incl. display-gated PTY tests | `xvfb-run -a cargo test --locked -- --include-ignored --skip throughput` | 315 passed, 0 failed, 2 throughput tests filtered |
| VT sequence matrices | `cargo test --locked --test vt_conformance` | 23 passed |
| Security regressions | `cargo test --locked --test security` | 19 passed |
| Differential fuzz vs tmux | `python3 scripts/differential_fuzz.py --seeds 40 --ops 30 --max-differing 6` | within budget (4 differing, all documented tmux deviations) |
| terminfo source validation | `cargo test --locked --test terminfo` | 3 passed |
| Scripted vttest differential run | `python3 scripts/conformance.py` | 36/36 screens match (menus 1, 2, 3, 8) |
| Real application compatibility | `python3 scripts/compatibility.py --strict` | 9/9 checks passed, 0 skipped |

The compatibility matrix checks, in order:

1. `terminfo-compile`: `tic -sx` compiles `vexterm.info` into both `vexterm`
   and `vexterm-256color`.
2. `terminfo-tput`: 18 compiled capabilities expand to the exact bytes the
   terminal/app expects (`colors`, indexed and truecolor SGR, `Smulx`, `Ss`,
   alternate screen, `smkx`, application cursor/Home/End, function keys, clear,
   scroll region).
3. `terminfo-infocmp`: the compiled entry contains the required ANSI, DEC and
   extended capabilities.
4. `bash`, `zsh`, `fish`: interactive prompt, terminal query response, command
   execution and redraw in an 80x24 PTY.
5. `vim`, `nvim`: alternate-screen file display, insert-mode text edit and
   status line (`-- INSERT --`).
6. `tmux`: attached client reports `TERM=vexterm-256color`, structured output,
   pane rendering and status line.

The compatibility script answers terminal queries with the same replies as
`vexterm`'s terminal model: primary DA `CSI c`/`CSI 0 c` → `CSI ? 6 c`,
secondary DA `CSI > c`/`CSI > 0 c` → `CSI > 0 ; 1 ; 0 c`, DSR `CSI 5 n` →
`CSI 0 n`, DSR `CSI 6 n`/`CSI ? 6 n` → cursor report, and OSC 10/11/12 color
queries with the default theme RGB values. Unsupported queries (for example
Kitty keyboard `CSI ? u`, XTVERSION `CSI > 0 q`, XTGETTCAP) are deliberately not
answered, matching the terminal.

## Automated VT conformance coverage

`tests/vt_conformance.rs` drives the real byte parser into `Terminal` and
covers:

- **CSI cursor and screen editing:** CUP/HVP, CUU/CUD/CUF/CUB, CNL/CPL, CHA/VPA,
  HPA, CHT/CBT, TBC/HTS, ED 0/1/2/3, EL 0/1/2, ICH/DCH/ECH, IL/DL, SU/SD, REP,
  DECALN (`ESC # 8`), default/clamped parameters and ignored invalid selectors.
- **OSC:** title 0/2 with BEL, ST, C1 ST and pending-ESC ST termination,
  control stripping and 256-character cap; OSC 4/10/11/12 queries, palette and
  default-color overrides, 104/110/111 resets; OSC 52 set/get (`c`/`p`),
  malformed base64/UTF-8/selection rejection; unknown OSC ignored.
- **DCS/APC/PM/SOS:** DECRQSS `$q "q`, `$q m`, `$q r` valid and invalid
  responses; sixel decoding, placement, text advance, truncated/oversized
  rejection; non-sixel DCS, APC (`ESC _`), PM (`ESC ^`) and SOS (`ESC X`)
  payloads fully consumed; CAN/SUB cancellation for every string type.
- **Modes:** DEC private 1, 3, 5, 6, 7, 9, 25, 47, 1000, 1002, 1003, 1004,
  1006, 1047, 1048, 1049, 2004 set/reset and combined parameters; ANSI 4 and
  20; unknown modes ignored; RIS (`ESC c`) reset; alternate-screen
  save/restore behavior.
- **Cursor save/restore and margins:** DECSC/DECRC and CSI s/u preserve cursor,
  SGR, charset, auto-wrap and origin mode; DECSTBM invalid margins reset;
  linefeed/reverse-index/SU/SD and IL/DL margin rules (IL/DL outside the
  scroll region are no-ops); origin-mode cursor positioning and CPR/DPR reports.
- **SGR and charsets:** bold, faint, italic, single/double/curly/dotted/dashed
  underline, underline color, blink, reverse, invisible, strike, overline,
  16/256/24-bit colors (semicolon and colon forms), resets; DEC special
  graphics G0/G1 and SO/SI; readline `\[`/`\]` marker handling.
- **Reports and input protocols:** mouse modifier bits, X10/SGR report
  encoding/release/motion, focus in/out report bytes, bracketed paste mode
  wrapping and sanitization, mode interactions with sequence parsing.
- **Keyboard/modifier matrix** (`src/app/tests.rs`): text, control characters,
  Alt prefixes, Ctrl+Backspace, Shift+Tab, editing keys, cursor/Home/End in
  normal and application modes, F1–F24 and xterm modifier parameters
  (`1 + Shift + 2*Alt + 4*Ctrl`).

`tests/terminfo.rs` parses `vexterm.info` directly without ncurses and verifies
required capabilities, `acsc` against the parser's DEC special graphics table,
static output sequences (`clear`, cursor visibility, SGR attributes, insert
mode, auto-wrap, margin save/restore, alternate screen, tab stops, colors,
cursor style, mouse mode, `is2` reset, `rep`) and application input key
capabilities. `scripts/compatibility.py` then compiles with `tic` and exercises
the compiled entries with `tput`/`infocmp` and real applications.

## Supported terminal behavior

### Control and escape sequences

- C0: BEL/NUL ignored, BS, HT, LF/VT/FF (with LNM carriage return), CR, SO/SI,
  DEL ignored; valid UTF-8 decoded, invalid UTF-8 replaced with U+FFFD.
- CAN (`0x18`) and SUB (`0x1a`) abort CSI/OSC/DCS/sixel/DECRQSS/ignored strings;
  C1 ST (`0x9c`) terminates OSC and string types; C0 controls inside CSI are
  executed where appropriate.
- ESC: IND (`D`), NEL (`E`), RI (`M`), HTS (`H`), DECSC (`7`), DECRC (`8`), RIS
  (`c`), DECID (`Z`), DECALN (`#8`: fills the screen with `E`, resets scroll
  margins to the full screen and homes the cursor), G0/G1 charset designation (`(0`, `)0` for
  DEC special graphics). `ESC =`/`ESC >` are accepted no-ops.
- DEC special graphics mapping: the standard VT100 table for `` ` `` through
  `~`, including `_` as blank.

### CSI

- Cursor: `A B C D E F G H f d \` a e`; CHT (`I`), CBT (`Z`), tab stops
  (`HTS`, `TBC`, `CSI g`), REP (`b`).
- Erase/edit: `J` (0/1/2/3, ED 3 clears scrollback), `K` (0/1/2), `@` ICH, `P`
  DCH, `X` ECH, `L` IL, `M` DL, `S` SU, `T` SD, `r` DECSTBM, `s`/`u` save/restore,
  `! p` soft reset.
- Reports: DSR `5 n` (`CSI 0 n`), `6 n` and private `?6 n` cursor reports;
  DECRPM mode reports `CSI Ps $ p` / `CSI ? Ps $ p` (one `CSI [?]Ps;Pv $ y`
  reply per mode: 1 set, 2 reset, 0 unrecognized);
  DA1 `c`/`0 c` (`CSI ? 6 c`), DA2 `> c`/`> 0 c` (`CSI > 0 ; 1 ; 0 c`);
  DECSCUSR `CSI Ps SP q` for 0–6 (block/underline/bar, blinking/steady);
  DEC printer controls `4 i`, `5 i`, `?4 i`, `?5 i`, window ops `4 t`, `8 t`,
  `11 t`, `13 t`, `14 t`, `18 t`, `19 t`.
- Modes: ANSI 4 (IRM), 20 (LNM); DEC private 1 (DECCKM), 3 (DECCOLM clears and
  homes; it does not change the window width), 5 (reverse video), 6 (origin),
  7 (auto-wrap), 9/1000/1002/1003 (mouse tracking, mutually exclusive),
  25 (cursor visible), 47/1047/1048/1049 (alternate screen/cursor),
  1004 (focus reporting), 1006 (SGR mouse), 2004 (bracketed paste).
- SGR: 0, 1, 2, 3, 4 (single; 21 double; colon `4:1`–`4:5` single/double/curly/
  dotted/dashed; `4:0` off), 5/6 (blink), 7, 8, 9, 22–25, 27–29, 30–37,
  38 (`5;n` or `2;r;g;b`, colon forms), 39, 40–47, 48, 49, 53, 55, 58, 59,
  90–97, 100–107.

### OSC

- OSC 0/2 title (controls removed, empty ignored, 256-character cap; BEL, ST,
  C1 ST and pending-ESC ST terminators; CAN/SUB abort).
- OSC 4 palette set/query and 104 reset; OSC 10/11/12 foreground/background/
  cursor set/query; OSC 110/111 reset; `#rgb`/`#rrggbb`/`#rrrgggbbb`/
  `#rrrrggggbbbb` and `rgb:r/g/b` color formats.
- OSC 52 clipboard set/get for clipboard and primary selections; disabled by
  default and enabled with `VEXTERM_OSC52=write` or `read-write`; bounded
  base64/UTF-8 payload and `?` queries.
- Unknown OSC commands are consumed and ignored.

### DCS / sixel

- DCS `$q` DECRQSS answers `"q` (DECSCUSR), `m` (current SGR) and `r` (scroll
  region) with `DCS 1 $ r ... ST`; unsupported requests answer `DCS 0 $ r ST`.
- Sixel (`DCS Pq ... ST`): `#n;2;r;g;b` percent-RGB palette definition, `#n`
  selection, `"` raster attributes height hint, `!` repeat, `$` carriage
  return, `-` next sixel band; other colorspaces/commands are skipped, empty or
  all-transparent images dropped, placement advances past the image.

### Keyboard, mouse, focus and paste

- Text and UTF-8 input, Enter, Tab, Backspace (`^H` with Ctrl, DEL otherwise),
  Escape, Ctrl chords (`@`/space through `_`, `?`), Alt ESC prefix (Delete
  carries the xterm modifier parameter instead of an extra ESC).
- Cursor keys in normal (`CSI A-D`) and application DECCKM (`SS3 O A-D`)
  modes; Home/End in application mode `SS3 O H`/`SS3 O F`, normal `CSI H`/
  `CSI 4~`; Insert/Delete/PgUp/PgDn `CSI 2/3/5/6 ~`; F1–F24; modified cursor
  keys use `CSI 1 ; modifier letter` or `CSI number ; modifier ~` with
  `modifier = 1 + Shift + 2*Alt + 4*Ctrl`.
- Mouse: X10 legacy reports (`CSI M`) and SGR reports (`CSI < b ; x ; y M/m`)
  for X10/1000/1002/1003 tracking, with 1-based coordinates and xterm modifier
  bits (Shift 4, Alt 8, Ctrl 16).
- Focus reporting (`?1004h`): `CSI I` on focus-in, `CSI O` on focus-out.
- Bracketed paste (`?2004h`): `CSI 200 ~`/`CSI 201 ~` wrappers, escape/C0/C1/
  DEL sanitization and a 512 KiB cap; unbracketed paste converts LF to CR and
  is sanitized as well.
- Application shortcuts: Ctrl+Shift+C/V, Shift+Insert, Ctrl+Shift+Y,
  middle-click PRIMARY paste, selection gestures, scrollback/zoom shortcuts,
  `VEXTERM_KEYMAP` remaps.

### terminfo

`vexterm.info` defines `vexterm` and `vexterm-256color` with 256 colors,
`acsc` matching DEC special graphics, `smacs`/`rmacs`, cursor movement and
editing capabilities, `csr`, `Ss`/`Se`, `Smulx`, `setrgbf`/`setrgbb`, `Ms`,
`XM`, `smkx`/`rmkx`, application-mode `kcub1`/`kcud1`/`kcuf1`/`kcuu1`,
`khome`/`kend`, and `kf1`–`kf24`. Output movement capabilities (`cub1`, etc.)
stay CSI; application input capabilities match DECCKM enabled by `smkx`.

## Deliberately unsupported / ignored sequences

These are consumed safely or ignored; they are not claimed as supported.
`docs` and tests cover them so applications fall back or keep rendering.

| Area | Unsupported / ignored behavior |
| --- | --- |
| APC / PM / SOS | Payloads (`ESC _`, `ESC ^`, `ESC X`) are consumed through ST/CAN/SUB and never rendered or executed (no Kitty graphics via APC, no privacy message/session control). |
| DCS | Only DECRQSS and sixel are decoded. XTGETTCAP (`DCS + q`), DECUDK, termcap/terminfo download, and all other DCS strings are consumed and ignored. |
| Sixel | Only percent-RGB (`#n;2;r;g;b`) and the common subset above. HLS colorspace, palette queries, raster-width enforcement, shared/background color modes, and advanced sixel commands are ignored/unsupported; payloads are bounded (256 KiB, 1024 dimensions, 4 images). |
| Keyboard protocols | Kitty keyboard protocol queries/pushes (`CSI ? u`, `CSI > ... u`) and xterm modifyOtherKeys (`CSI > 4 ; ... m`) are ignored; only legacy xterm modifier encoding and terminfo key capabilities are reported. No key release/repeat protocol or enhanced alternate-key reporting. |
| DEC line attributes | `ESC # 3`/`#4`/`#5`/`#6` double-width/double-height/double-size lines are ignored; only `ESC # 8` (DECALN) is implemented. vttest menu 4 is therefore excluded. |
| Charsets | Only ASCII/UTF-8 and DEC Special Graphics on G0/G1. UK national (`A`), alternate ROM charsets (`1`, `2`), other national sets, G2/G3 designations and single shifts (`SS2`/`SS3`) are not implemented; non-`0` designations fall back to ASCII. `ESC %`, `ESC *`, `ESC +`, `ESC -`, `ESC .` designations are ignored. |
| VT52 | Native VT52 mode (`CSI ? 2 l`, `ESC Y`, `ESC =`/`>` cursor/keypad commands, VT52 graphics) is not implemented. vttest menu 7 (VT52) is excluded from the differential run. |
| CSI variants | Private-prefix CSI sequences other than the listed `?` modes/reports and `>` DA2 are ignored (e.g. `CSI > 4 ; 1 m` does not leak into SGR). Unsupported window operations, unknown DEC/ANSI modes, unknown DECSCUSR values, and unsupported DSR/DECRQM selectors are no-ops. |
| OSC | OSC 7 (cwd), 8 (hyperlinks), 9/99/777 notifications, 133 (semantic prompt marks) and all other unlisted OSC commands are ignored. OSC 52 is policy-gated and limited to clipboard/primary; OSC color specs are limited to the listed RGB forms. |
| Character effects | Blink is tracked as a boolean (no rapid-blink distinction), no DEC line attributes, no conceal/reveal beyond SGR 8, no underline style beyond the five listed shapes, no sixel/Kitty/iTerm inline image protocols beyond DCS sixel. |
| Keypad / IME | `ESC =`/`ESC >` keypad modes are no-ops; no application keypad transmit encoding; no IME composition protocol beyond winit text input. |
| Window/display | No terminal-side clipboard integration beyond OSC 52 requests; no Wayland/X11 multi-monitor, suspend/resume, or display-reconnect matrix; no window opacity/background-image CSI extensions. |

## Limitations of this report

- All VT conformance tests are deterministic and headless; window creation and
  real binary liveness are covered separately by the Xvfb-gated test and CI
  liveness smoke, not by a full desktop/IME matrix.
- Real-application checks assert visible screen content (plus tmux's client
  termname and terminal query replies), not pixel colors or font rasterization.
  Color/SGR behavior is covered directly in Rust tests.
- Time-dependent protocols (cursor blink timing, rapid repeated terminal
  queries, scrollback perf) are bounded by code limits and unit tests, not
  wall-clock assertions in this matrix.
- Display-gated tests and throughput benchmarks are skipped unless run under
  Xvfb/with `--ignored`; the report records the filtered results explicitly.
