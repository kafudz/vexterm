# Linux desktop compatibility matrix

This document records the Linux desktop (X11 and Wayland) compatibility run
for `vexterm`: window creation, focus/keyboard reporting, resizing,
minimization where the compositor supports it, HiDPI/fractional scale
changes, suspend/resume, output hotplug/reconnect, clipboard ownership and
selection, keyboard layouts, and OSC 52 policies.

The harness is `scripts/desktop_compat.py`; it drives the real `vexterm`
binary (built with `CARGO_TARGET_DIR=/home/koi/.cache/vexterm-target` or
any scratch build directory) inside real X11 (Xvfb + window managers) and
Wayland (headless Sway, labwc, cage) sessions. Child-side helpers are
`scripts/desktop_probe.py` (PTY probe driven over the display's window),
`scripts/desktop_input.c` (Wayland virtual keyboard/pointer via the
`virtual-keyboard-unstable-v1` and `wlr-virtual-pointer-unstable-v1`
protocols) and the protocol XML in `scripts/protocols/`.

## Reproducing

```sh
export CARGO_TARGET_DIR="$HOME/.cache/vexterm-target"
export PATH="$HOME/.cargo/bin:/tmp/opencode/desktop-root/usr/bin:$PATH"
export LD_LIBRARY_PATH="/tmp/opencode/desktop-root/usr/lib"
export DESKTOP_TOOLROOT=/tmp/opencode/desktop-root

python3 scripts/desktop_compat.py --strict --json /tmp/opencode/linux-desktop.json
```

`--strict` fails the run when any check is `SKIP` (an environment that
lacks a required tool); `N/A` rows are reported with the reason and do not
fail the run. `--only <term>` filters by suite/environment/check text,
`--json <path>` writes the machine-readable report (also printed to
stdout), and `--list` enumerates the checks.

The X11 path uses an isolated `Xvfb -displayfd` display and no shared
state. Wayland paths use isolated headless compositor sessions (Sway,
labwc, cage) with their own `XDG_RUNTIME_DIR`/socket; the Wayland input
helper is compiled from `scripts/protocols/*.xml` with `wayland-scanner`
and `gcc`.

## Tool versions (this host)

| Tool | Version |
| --- | --- |
| Xvfb | X.Org X Server 1.26.1 |
| sway / swaymsg | 1.12 |
| labwc | 0.20.3 (wlroots-0.20.3) |
| cage | 0.3.1 |
| openbox | 3.6.1 |
| fluxbox | 1.3.7 |
| i3 | 4.25.1 |
| icewm | 4.2.0 |
| rwm | (unknown) |
| wl-copy / wl-paste | 2.3.0 |
| xclip | 0.13 |
| xdotool | 4.20260303.1 |
| xprop | 1.2.8 |
| xwininfo | 1.1.7 |
| wmctrl | 1.07 |
| setxkbmap | 1.3.5 |
| xkbcomp | 1.5.0 |
| xmodmap | 1.0.12 |
| grim | 1.5.0 (ImageMagick 7.1.2-39) |
| convert | 7.1.2-39 |
| gcc | 16.2.1 |
| wayland-scanner | 1.26.0 |

## Recorded results

Run summary: **63 passed, 0 failed, 0 skipped, 15 N/A**.

X11 (`Xvfb -displayfd`, isolated):

- No WM: window/class/title/geometry, OSC title update, CSI window size
  query, graceful `WM_DELETE_WINDOW` close, suspend/resume
  (SIGSTOP/SIGCONT with input and PTY query preserved), HiDPI scale factors
  1.5/2.0 (grid preserved, PTY pixel size updated to the scaled physical
  size after the initial 0x0 startup, then WINCH with the scaled
  pixel size).
- openbox/fluxbox: window basics, keyboard input + focus reporting,
  resize/PTY geometry round-trip, minimize/restore (HIDDEN then restored),
  graceful close.
- i3: window basics, keyboard input + focus reporting, resize/PTY
  geometry round-trip; minimize N/A (i3 does not implement
  iconify/minimize).
- icewm: window basics, keyboard input + focus reporting, resize/PTY
  geometry round-trip, minimize/restore.
- rwm: window basics (fullscreen tiling), keyboard input + focus
  reporting (focus now uses `windowfocus` instead of the EWMH-only
  `windowactivate --sync`); resize N/A (rwm tiles fullscreen and
  ignores resize) and minimize N/A (rwm has no iconify/minimize).
- openbox clipboard suite: Ctrl+Shift+V paste of CLIPBOARD, bracketed
  paste (DECSET 2004), mouse drag selection to PRIMARY plus Ctrl+Shift+C
  copy, PRIMARY paste via Ctrl+Shift+Y / Shift+Insert / middle click,
  OSC 52 disabled/write/read-write policies, keyboard layout switch
  (`setxkbmap de` changes keycode 29 to `z`).

Wayland Sway (headless wlroots):

- Window/app_id/title/geometry, keyboard input via virtual keyboard,
  focus reporting (persistent virtual keyboard so focus events are not
  flaky), scratchpad hide/show focus reporting, floating resize/PTY
  geometry round-trip, compositor close, suspend/resume (SIGSTOP/
  SIGCONT), HiDPI scale 1.0 -> 2.0 -> 1.5 -> 1.0 with the grid preserved
  and PTY pixel size following the scale, output hotplug/unplug/recreate
  (window withdrawn when the last output is unplugged, recreated with
  query info and typing after reconnect; power off/on keeps the
  process alive), clipboard paste, bracketed paste, mouse drag selection
  to PRIMARY + Ctrl+Shift+C, PRIMARY paste, OSC 52 policies, and raw XKB
  layout switching (us/de/fr keycodes).

Wayland labwc (headless wlroots, +xwayland):

- Window launch + virtual keyboard input, clipboard paste (Ctrl+Shift+V),
  PRIMARY paste, OSC 52 disabled/write/read-write, Alt+F4 close.
- HiDPI scale change and output hotplug N/A (labwc has no CLI IPC for
  output scale or hotplug; those behaviors are covered on Sway).

Wayland cage (headless wlroots kiosk):

- Window launch + virtual keyboard input, child exit -> compositor
  shutdown.
- Clipboard paste, PRIMARY paste, OSC 52 write/read-write, window
  management (resize/minimize/focus) and HiDPI/output hotplug N/A:
  cage exposes no `wlr-data-control` manager, so vexterm's arboard
  wayland-data-control backend cannot read or own selections and OSC 52
  write/read-write cannot be observed; cage is a single-window kiosk
  with no window-management protocols/IPC.

Host/environment N/A rows (all for lack of hardware/software on this
headless host):

- GNOME Shell / Mutter (Wayland): no live GNOME session available.
- KDE Plasma / KWin (Wayland): no live KDE session available.
- Real input-method framework (fcitx5/ibus): no IME daemon installed;
  IME preedit/commit handling is unit-tested in vexterm.
- Physical suspend/resume (systemd/logind, GPU, input devices): no
  physical/logind suspend available; SIGSTOP/SIGCONT process suspend is
  verified on X11 and Sway.
- Physical monitor reconnect / DRM KMS hotplug: no physical DRM/GPU
  monitor available; headless Sway virtual-output hotplug/unplug/
  recreate is verified instead.

## Method notes

- Suspend/resume is verified with SIGSTOP/SIGCONT, not a real suspend;
  it confirms the window, keyboard focus reporting and PTY survive.
- X11 HiDPI scale changes are requested with
  `WINIT_X11_SCALE_FACTOR=1.5/2` at spawn; the app's window requests the
  exact physical size for the grid (`desired_window_size`) so the
  terminal grid (cols x rows) is preserved while PTY pixel dimensions
  follow the scale.
- X11 window resizing uses real WM resize requests; Xvfb cannot change
  the framebuffer mode, so monitor/scale on X11 is covered by the
  scale-factor tests only.
- Wayland pointer/keyboard automation uses the virtual keyboard and
  virtual pointer protocols (`scripts/desktop_input.c`), so raw XKB
  layouts (us/de/fr) can be switched without touching the host.
