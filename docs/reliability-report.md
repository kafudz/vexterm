# VexTerm Reliability Report (0.3.9 + this change set)

Reproduce: `cargo test --locked` (fast), `xvfb-run -a cargo test --locked -- --include-ignored --skip throughput` (full).

| Area | Evidence | Result |
|---|---|---|
| Unit and integration tests | `cargo test --locked` | PASS |
| PTY lifecycle | `tests/pty_lifecycle.rs` (10 tests: exit during output, EOF during shutdown, dead-PTY writes, SIGHUP/SIGTERM-ignoring child, idempotent shutdown, spawn failure, 150-session create/destroy, undrained output, reaping) | PASS |
| Terminal invariants | `src/terminal/tests/invariants.rs`; 30,000 seeds x 250 operations soaked once (7.5M operations, 0 violations) | PASS |
| Configuration recovery | `tests/config_faults.rs` (malformed, truncated, binary, directory, permission-denied, concurrent replacement, invalid values) | PASS |
| Memory stress | existing resource-limit and security tests only; no global accounting yet | PARTIAL |
| Renderer recovery | existing renderer tests only | NOT ADDED |
| Long-running (hours) | not run | NOT RUN |
| Security audit | `docs/security-audit.md`, `tests/security.rs`; `cargo audit` not run here | UNVERIFIED |

## Defect fixed
Terminating a child only sent SIGHUP (`portable-pty`'s `kill`). A child that ignores SIGHUP outlived its window, taking its reader/wait threads and descriptors with it, and a failed spawn setup could block forever in `wait`. Fixed with escalation (see `docs/invariants.md`). Regression: `pty_child_ignores_termination` (fails without the fix).

## Not done (needs design or hardware)
Global resource manager and session manager, multi-session tests, renderer recovery/display reconnect, multi-hour endurance runs, suspend/resume.
