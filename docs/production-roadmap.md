# Production roadmap status

Evolving VexTerm from an st rewrite toward a daily-driver terminal,
incrementally — modules are extracted only when there is a concrete
benefit, and the lightweight, memory-safe Rust identity is kept (no wet
browser/UI framework).

## Checklist status

| Item | Priority | Status |
| --- | --- | --- |
| Automated conformance & regression coverage | P0 | Done — `tests/vt_conformance.rs`, `tests/security.rs`, differential fuzz vs tmux (CI budget), vttest 36/36, real-app matrix 9/9; see `docs/engineering-report.md` |
| PTY & multi-session lifecycle architecture | P0 | Foundations done: bounded per-session queues, thread shutdown tests, child-exit handling; session manager itself lands with tabs |
| Global memory & resource budgets | P0 | Per-session budgets parameterized (`Terminal` scrollback line limit + global cell/queue/image caps in `src/config.rs`); a session registry will enforce a cross-session total with tabs |
| Renderer performance instrumentation | P1 | Done this change: `renderer-profile` feature now reports render avg/max **and** shaping/rasterization sub-timers separately; app-side update time measured under `VEXTERM_PROFILE`; render throughput benchmark (ignored, release: ~2400 fps at 80×24 with row cache); glyph cache is CLOCK second-chance instead of pure FIFO |
| Persistent configuration system | P1 | Done this change: TOML config (`docs/configuration.md`) — validated, permission-hardened, env precedence preserved, runtime reload of safe settings |
| Searchable scrollback | P1 | Done this change: `Ctrl+Shift+F`, case-insensitive cell-accurate search over history+screen, highlight via selection, next/prev wraparound, selection preserved/restored |
| X11 & Wayland integration | P1 | Done previously: `scripts/desktop_compat.py` matrix (63 pass, documented N/A); fractional scaling preserves grid |
| Terminal tabs | P2 | Next architectural step (see below) |
| Split panes | P2 | After tabs |
| Command palette | P2 | After tabs/splits, on the shared command/keybinding layer |

## Done in previous milestones (context)

- VT conformance matrices, terminfo validation, vttest differential run.
- Security audit: hostile-input bounds everywhere, printer/session-log
  hardening, OSC 52 opt-in policy (`docs/security-audit.md`).
- Desktop matrix: X11 (no-WM + 5 WMs), Wayland (Sway/labwc/cage),
  clipboard/selection/IME-layout/HiDPI/hotplug coverage.
- HiDPI: logical window sizing + scale-factor handling preserving the grid.

## Next step: session manager (tabs/splits foundation)

The current app owns exactly one `Terminal` + `PtySession`. Tabs need:

1. A `Session` struct owning one Terminal + Parser + PtySession +
   per-session render state (renderer is shared and stateless per frame
   apart from caches, so sessions can share one `Renderer`).
2. A session registry enforcing the global budget: total scrollback
   cells across sessions, total queued bytes, max sessions.
3. Window-level tab bar rendering (software-drawn strip above the grid;
   the grid area shrinks by the tab-bar height — all cell-coordinate
   mapping already goes through border/cell metrics).
4. Lifecycle: create/close/switch with the existing per-session shutdown
   paths (`PtySession::terminate` + drop reaping), rapid create/destroy
   stress tests, and close-isolation tests (closing one session must not
   touch another's PTY).

Split panes reuse the same session registry with a binary-tree layout of
viewport rects. The command system (shortcuts/palette) should be built on
named actions dispatched to the focused session, reusing the existing
`VEXTERM_KEYMAP` remap layer.

## Engineering targets (aspirational, tracked not claimed)

Zero known reproducible crashes; no unsafe in VexTerm-owned Rust (already
`#![forbid(unsafe_code)]`); no orphan/zombie PTY children (reaping on all
spawn-failure and shutdown paths, tested); near-zero idle CPU (frame
coalescing + blink only when needed); bounded queues/caches/scrollback
(enforced in code, listed in `docs/security-audit.md`); no PTY work on
the UI thread (dedicated reader/writer/waiter threads); no critical
visual corruption (row-cache damage tests + occlusion full-damage);
documented/tested compatibility (conformance + differential + real apps);
no unresolved critical/high security findings (last audit clean, CI
`cargo audit` + fuzz-smoke); reproducible validated releases (tag →
package workflow, verified for v0.3.8).
