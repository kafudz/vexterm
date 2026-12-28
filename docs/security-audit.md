# Security audit: untrusted terminal output and resource boundaries

Date: 2026-12-28. Scope: everything reachable from untrusted byte streams
(PTY output rendered by the terminal), the clipboard and printer-spool
filesystem surfaces, font/image decoding, and thread lifecycle. The crate
forbids `unsafe` in its own code (`#![forbid(unsafe_code)]`); dependencies
contain unsafe internally as any FFI-backed stack must.

**Result: no unresolved critical or high-severity findings.** Two
medium-severity resource boundaries found by this audit (printer-file
growth, sixel decode work) and one high-severity CPU-amplification class
(REP expansion) were fixed with regression tests; remaining items are
low/informational and documented below with their residuals.

## Threat model

The child program's output is untrusted: it may come from `cat` of a log
file, an SSH server, a compromised build script, or a malicious TUI. The
user's own configuration (CLI flags, `VEXTERM_*` environment, font paths)
is trusted. Local attackers sharing `/tmp` are in scope for the spool/log
files the terminal writes.

## Bounds enforced on hostile input (all regression-tested)

| Surface | Bound |
| --- | --- |
| CSI parameters / subparameters / intermediates | 32 / 8 / 4, overflowed sequences dropped (`MAX_CSI_*`) |
| OSC strings | 64 KiB, then drain-to-ST (`MAX_OSC_BYTES`); title ≤256 chars, controls and bidi format controls stripped |
| OSC 52 payload | strict base64, decoded ≤48 KiB (`MAX_OSC52_BYTES`), processed ≤8 requests per drain; policy opt-in, default disabled; accepted writes raise a title alert |
| DCS/APC/PM/SOS strings | consumed without storage (except sixel/DECRQSS, ≤256 KiB payload) |
| Sixel images | payload ≤256 KiB, dimensions ≤1024, stored pixels ≤262,144, ≤4 images; **total pixel writes (incl. overwrites) ≤4× pixel cap and transient decode area ≤4× pixel cap** |
| REP (`CSI Ps b`) | repeats capped at `MAX_REP_COUNT` (4096) |
| Scroll/print/erase grid operations | O(grid) inherent; scroll regions use one drain+splice per operation; print-screen/auto-print short-circuit when the spool is full |
| Responses (DA, CPR, OSC color, DECRQSS) | ≤128 B each, ≤64 KiB queued total |
| Clipboard/window request queues | ≤8 / ≤16 pending |
| Window resize requests | chars clamped to grid max, pixels clamped to 16384 |
| Scrollback | ≤10,000 lines and ≤1,000,000 cells |
| PTY queues | output ≤1 MiB (reader backpressures), input ≤4 MiB (drops, rate-limited warning, never blocks the UI thread) |
| Paste payloads | sanitized (no ESC/C0/C1) in a streaming pass that stops at 512 KiB |
| Selection extraction | row ranges clamped to the real buffer span |
| Printer spool | in-memory ≤512 KiB; on-disk file ≤16 MiB (`MAX_PRINTER_FILE_BYTES`), opened `O_NOFOLLOW|O_NONBLOCK`, mode 0600, owner-checked, relative `XDG_RUNTIME_DIR` ignored; open failures warned once |
| `-o` session log | same hardening as the printer spool (0600, `O_NOFOLLOW`, owner check); `/dev/null`-style character devices remain usable |
| Font files | per-file and total byte budgets with bounded (`take()`) reads; opens are `O_NONBLOCK` + regular-file recheck so a FIFO swap cannot hang startup |
| COLRv1 painter | clip/layer/transform depths capped (16/16/64) **and** live layer bytes budgeted to 4 MiB; mask sampling saturates instead of overflowing |
| Glyph/image caches | entry and byte bounds with FIFO eviction |
| Parser panics | caught at the app boundary per chunk; session survives with state degraded and a title alert |

## Findings and dispositions

Fixed in this audit (each with a regression test):

1. **Printer file grew without bound** — the in-memory spool cap was
   defeated by per-chunk draining. Fixed with a 16 MiB on-disk cap that
   truncates appends at a UTF-8 boundary and alerts.
2. **Sixel decode counted only final area** — `$` overwrites could force
   ~0.6 s of CPU per 210 KiB payload, and rejected images allocated
   megabytes transiently. Fixed with total-write and transient-area caps.
3. **REP amplification** — `CSI 65535b` expanded ~9 input bytes into
   65,535 cell writes. Capped at 4096 repeats.
4. **Scroll regions were O(rows × count)** — per-line remove/insert
   memmoved the region per line. Reimplemented as one drain + splice.
5. **Clipboard paste allocated a second full copy** before truncation.
   Sanitization/truncation is now a single streaming pass.
6. **`-o` log followed symlinks and was umask-readable.** Now uses the
   hardened private-file opener.
7. **Relative `XDG_RUNTIME_DIR`** put the printer spool in the launch
   cwd. Ignored unless absolute.
8. **COLRv1 painter**: layer stack could allocate ~64 MiB transiently at
   a 512px canvas and the transform stack was uncapped; bilinear mask
   sampling could overflow `i32` in debug builds. All capped/saturating.
9. **`CSI … t` resize dimensions** reached the window manager unclamped
   (65535px/char requests). Clamped at dispatch.
10. **Window title** kept UAX #9 bidi controls (visual spoofing in the WM
    title). Stripped alongside C0/C1 controls.
11. **Font loaders** could block forever if a path was swapped to a FIFO
    after the metadata check. Nonblocking open + handle recheck.
12. **`$SHELL` / `fc-match`** resolved through cwd/PATH. `$SHELL` must be
    an absolute existing file; `fc-match` is resolved from absolute
    system locations only.
13. **Accepted OSC 52 writes were silent.** Successful writes now log and
    raise a transient title alert (reads remain policy-gated and denied
    reads return an indistinguishable empty response).
14. **Drop/open-failure warnings were attacker-paced.** PTY-input drop
    warnings are rate-limited to one per 5 s; printer open failures warn
    once until a flush succeeds again.

Reviewed, no change (evidence-backed):

- Parser state machine: every state (Ground/Escape/CSI/OSC/DCS-params/
  sixel/DECRQSS/ignored strings/charset/readline markers) was audited
  transition-by-transition; CAN/SUB abort all string states, overflow
  drains store nothing, UTF-8 decoding is range-checked and
  replacement-char based. Chunked-vs-whole feeding is invariant
  (fuzz target + a deterministic corpus test here).
- Integer arithmetic: CSI digit accumulation saturates, sixel counters
  are bounds-checked before use, palette indices are range-checked
  before indexing, responses count bytes before incrementing counters,
  and the remaining direct indexing is behind length/range guards.
- Clipboard reads still materialize the selection once via arboard
  before truncation (a platform-API residual: there is no size-bounded
  read); the paste path no longer makes the second copy. A hostile
  selection owner can therefore still force one large allocation on the
  UI thread, bounded by what the owner publishes — accepted residual,
  no worse than other terminals using the same APIs.
- Steady-state memory is bounded but generous by design (scrollback cell
  budget, queues, images ≈ tens of MiB worst case at maximum grid).
- `-o` truncation and font paths remain user-specified by design; both
  are now opened safely when the paths exist in shared directories.
- Full-height resize reflow materializes the buffer at the new width
  before trimming history to the cell budget (bounded transient peak,
  no correctness issue; improving the peak is a performance follow-up).

## Dependency advisories

`cargo audit` (247 crates): **no vulnerabilities**; two *unmaintained*
warnings with no fixed upgrade available, both at their latest upstream
releases:

- `rustybuzz` 0.20.1 — RUSTSEC-2026-0206 (unmaintained)
- `ttf-parser` 0.25.1 — RUSTSEC-2026-0192 (unmaintained)

These are supply-chain freshness warnings, not exploitable findings;
migrating the shaping/font stack is tracked as maintenance, not security
work. `swash` was updated 0.2.10 → 0.2.11 (latest patch) during this
audit. CI runs `cargo audit` on every change.

## Verification

```sh
cargo test --locked                       # incl. tests/security.rs (18 tests)
cargo clippy --locked --all-targets -- -D warnings
cargo audit
cargo +nightly fuzz run parser   -- -max_total_time=25   # 82,441 runs, clean
cargo +nightly fuzz run chunking -- -max_total_time=20   # 51,417 runs, clean
```

`tests/security.rs` covers hostile OSC/DCS, oversized input/output,
queue and scrollback bounds, the REP/printer/sixel caps, CSI `t`
clamping, UTF-8 robustness, and chunk-boundary invariance over a
deterministic pseudo-random corpus. Unit tests additionally cover the
printer-file cap, session-log hardening, streaming paste truncation,
PTY writer-thread shutdown, drop-warning rate limiting, COLRv1 painter
budgets, mask-sampling extremes, font FIFO refusal, and `$SHELL`
validation.
