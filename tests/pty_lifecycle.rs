//! PTY lifecycle and concurrency regressions: shutdown ordering, escalation
//! for children that ignore termination, reaping, resource cleanup and
//! queue backpressure. Everything runs headlessly (no display or event loop)
//! through `PtySession::spawn_with`.
//!
//! Tests share process-wide counters (threads, descriptors), so they run
//! one at a time behind `SERIAL`.
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vexterm::pty::{Notifier, PtySession, UiEvent};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn spawn(program: &str, args: &[&str]) -> Result<(PtySession, Receiver<UiEvent>), String> {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let notify: Notifier = Arc::new(move |event| tx.lock().unwrap().send(event).is_ok());
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    PtySession::spawn_with(OsString::from(program), args, 80, 24, notify, None)
        .map(|session| (session, rx))
        .map_err(|error| error.to_string())
}

fn sh(script: &str) -> (PtySession, Receiver<UiEvent>) {
    spawn("/bin/sh", &["-c", script]).expect("spawn /bin/sh")
}

/// Fails the test instead of hanging the suite when `f` deadlocks.
fn within<T: Send + 'static>(limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(limit) {
        Ok(value) => value,
        Err(RecvTimeoutError::Timeout) => panic!("operation did not finish within {limit:?}"),
        Err(RecvTimeoutError::Disconnected) => panic!("operation panicked"),
    }
}

fn wait_until(limit: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn count_dir(path: &str) -> usize {
    std::fs::read_dir(path).map(|dir| dir.count()).unwrap_or(0)
}

fn threads() -> usize {
    count_dir("/proc/self/task")
}

fn fds() -> usize {
    count_dir("/proc/self/fd")
}

/// True while the pid still has a /proc entry, which includes zombies:
/// an unreaped child is therefore reported as alive.
fn process_exists(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

fn assert_reaped(pids: &[u32]) {
    assert!(
        wait_until(Duration::from_secs(15), || pids
            .iter()
            .all(|pid| !process_exists(*pid))),
        "children left running or unreaped: {:?}",
        pids.iter()
            .filter(|pid| process_exists(**pid))
            .collect::<Vec<_>>()
    );
}

/// Baseline-relative resource check: threads and descriptors opened by the
/// test must disappear once its sessions are dropped.
struct Baseline {
    threads: usize,
    fds: usize,
}

impl Baseline {
    fn take() -> Self {
        // Let threads from a previous test finish unwinding first.
        std::thread::sleep(Duration::from_millis(50));
        Self {
            threads: threads(),
            fds: fds(),
        }
    }

    fn assert_released(&self) {
        let settled = wait_until(Duration::from_secs(15), || {
            threads() <= self.threads && fds() <= self.fds
        });
        assert!(
            settled,
            "leaked resources: threads {} -> {}, fds {} -> {}",
            self.threads,
            threads(),
            self.fds,
            fds()
        );
    }
}

fn drain_until_exit(
    session: &PtySession,
    rx: &Receiver<UiEvent>,
    limit: Duration,
) -> (usize, usize) {
    let deadline = Instant::now() + limit;
    let (mut bytes, mut exits) = (0usize, 0usize);
    while Instant::now() < deadline {
        for chunk in session.take_output() {
            bytes += chunk.len();
        }
        while let Ok(event) = rx.try_recv() {
            if matches!(event, UiEvent::PtyExit(_)) {
                exits += 1;
            }
        }
        if exits > 0 && session.output_finished() {
            // One more pass: the final chunk can land between the two checks.
            for chunk in session.take_output() {
                bytes += chunk.len();
            }
            return (bytes, exits);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("child did not finish in {limit:?} (bytes {bytes}, exits {exits})");
}

#[test]
fn pty_child_exits_during_output() {
    let _guard = serial();
    let baseline = Baseline::take();
    let total = 3_000_000usize;
    let (session, rx) = sh(&format!("head -c {total} /dev/zero | tr '\\0' x"));
    // Drain slowly so the child exits while output is still queued.
    std::thread::sleep(Duration::from_millis(300));
    let (bytes, exits) = drain_until_exit(&session, &rx, Duration::from_secs(30));
    assert_eq!(
        bytes, total,
        "output must not be lost when the child exits first"
    );
    assert_eq!(exits, 1, "exactly one exit event");
    drop(session);
    baseline.assert_released();
}

#[test]
fn pty_reader_eof_during_shutdown() {
    let _guard = serial();
    let baseline = Baseline::take();
    let mut pids = Vec::new();
    within(Duration::from_secs(60), move || {
        for i in 0..40u64 {
            let (session, _rx) = sh("echo hi; sleep 0.01");
            pids.push(session.process_id().unwrap());
            // Land the drop at different points around EOF.
            std::thread::sleep(Duration::from_millis(i % 9 * 4));
            drop(session);
        }
        pids
    })
    .iter()
    .for_each(|_| ());
    baseline.assert_released();
}

#[test]
fn pty_writer_failure_does_not_deadlock() {
    let _guard = serial();
    let baseline = Baseline::take();
    let (session, _rx) = sh("exit 0");
    assert!(wait_until(Duration::from_secs(10), || session.has_exited()));
    let session = within(Duration::from_secs(20), move || {
        // Writing into a dead PTY must never block or retry forever.
        let mut dropped = 0usize;
        for _ in 0..200 {
            dropped += session.write(vec![b'k'; 64 * 1024]);
        }
        assert!(
            dropped > 0,
            "input to a dead child must be dropped, not queued forever"
        );
        session
    });
    drop(session);
    baseline.assert_released();
}

#[test]
fn pty_child_ignores_termination() {
    let _guard = serial();
    let baseline = Baseline::take();
    let (mut session, rx) = sh("trap '' HUP TERM INT; echo ready; while :; do sleep 0.1; done");
    let pid = session.process_id().unwrap();
    // Wait until the traps are installed, otherwise SIGHUP would just kill it.
    let mut seen = Vec::new();
    assert!(wait_until(Duration::from_secs(10), || {
        for chunk in session.take_output() {
            seen.extend(chunk);
        }
        String::from_utf8_lossy(&seen).contains("ready")
    }));
    let start = Instant::now();
    session.terminate();
    let exit = loop {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(UiEvent::PtyExit(status)) => break status,
            Ok(_) => continue,
            Err(error) => panic!("child ignoring SIGHUP/SIGTERM was never killed: {error}"),
        }
    };
    assert!(
        start.elapsed() >= Duration::from_millis(900),
        "escalation must wait out the SIGHUP and SIGTERM grace periods ({:?}, {exit})",
        start.elapsed()
    );
    assert!(session.has_exited());
    assert_reaped(&[pid]);
    drop(session);
    baseline.assert_released();
}

#[test]
fn pty_cooperative_child_is_not_delayed_by_escalation() {
    let _guard = serial();
    let (mut session, rx) = spawn("/bin/cat", &[]).unwrap();
    let start = Instant::now();
    session.terminate();
    loop {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(UiEvent::PtyExit(_)) => break,
            Ok(_) => continue,
            Err(error) => panic!("cat was not terminated: {error}"),
        }
    }
    assert!(
        start.elapsed() < Duration::from_millis(250),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn pty_shutdown_is_idempotent() {
    let _guard = serial();
    let baseline = Baseline::take();
    let (mut session, _rx) = spawn("/bin/cat", &[]).unwrap();
    let pid = session.process_id().unwrap();
    for _ in 0..5 {
        session.terminate();
    }
    assert!(wait_until(Duration::from_secs(10), || session.has_exited()));
    // Terminating an already reaped child must be a no-op, not a signal to a
    // possibly recycled pid.
    session.terminate();
    drop(session);
    assert_reaped(&[pid]);
    baseline.assert_released();
}

#[test]
fn pty_spawn_failure_cleans_resources() {
    let _guard = serial();
    let baseline = Baseline::take();
    for _ in 0..50 {
        assert!(spawn("/nonexistent/vexterm-test-program", &[]).is_err());
    }
    baseline.assert_released();
}

#[test]
fn pty_rapid_create_destroy_stress() {
    let _guard = serial();
    let baseline = Baseline::take();
    let pids = within(Duration::from_secs(120), || {
        let mut pids = Vec::new();
        for i in 0..150 {
            let (session, _rx) = spawn("/bin/cat", &[]).unwrap();
            pids.push(session.process_id().unwrap());
            session.write(format!("line {i}\n").into_bytes());
            drop(session);
        }
        pids
    });
    assert_reaped(&pids);
    baseline.assert_released();
}

#[test]
fn pty_pending_output_does_not_block_exit() {
    let _guard = serial();
    let baseline = Baseline::take();
    let (session, _rx) = spawn("/usr/bin/yes", &[]).unwrap();
    let pid = session.process_id().unwrap();
    // Never drain: the reader fills the bounded queue and parks on it.
    std::thread::sleep(Duration::from_millis(400));
    let start = Instant::now();
    within(Duration::from_secs(10), move || drop(session));
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_reaped(&[pid]);
    baseline.assert_released();
}

#[test]
fn pty_all_children_are_reaped() {
    let _guard = serial();
    let baseline = Baseline::take();
    let sessions: Vec<_> = (0..40).map(|i| sh(&format!("exit {}", i % 5))).collect();
    let pids: Vec<u32> = sessions
        .iter()
        .map(|(s, _)| s.process_id().unwrap())
        .collect();
    // Reaped while the sessions are still alive: no zombies waiting for Drop.
    assert!(wait_until(Duration::from_secs(20), || sessions
        .iter()
        .all(|(s, _)| s.has_exited())));
    assert_reaped(&pids);
    for (session, rx) in &sessions {
        let exits = rx
            .try_iter()
            .filter(|event| matches!(event, UiEvent::PtyExit(_)))
            .count();
        assert_eq!(exits, 1, "exactly one exit event per child");
        let _ = session;
    }
    drop(sessions);
    baseline.assert_released();
}
