use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use winit::event_loop::EventLoopProxy;

use crate::config;

#[derive(Debug)]
pub enum UiEvent {
    PtyOutputReady,
    PtyExit(String),
}

/// Delivers a [`UiEvent`] to the UI. Returns false once the receiver is gone.
/// A closure rather than an `EventLoopProxy` so the PTY lifecycle can be
/// tested headlessly (no display, no event loop).
pub type Notifier = Arc<dyn Fn(UiEvent) -> bool + Send + Sync>;

/// How long a child gets to honour SIGHUP before SIGTERM is sent, and then
/// how long it gets to honour SIGTERM before SIGKILL. Total worst-case time
/// from `terminate()` to a forced kill is the sum of the two.
const HANGUP_GRACE: Duration = Duration::from_millis(300);
const TERM_GRACE: Duration = Duration::from_millis(700);
const ESCALATION_POLL: Duration = Duration::from_millis(10);

/// Sends `signal` to the child's process group (it is a session leader, so
/// its group id equals its pid) and to the child itself.
fn signal_child(pid: u32, signal: rustix::process::Signal) {
    let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return;
    };
    let _ = rustix::process::kill_process_group(pid, signal);
    let _ = rustix::process::kill_process(pid, signal);
}

/// Waits up to `grace` for `exited`; true if the child exited in time.
fn wait_for_exit(exited: &AtomicBool, grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    while !exited.load(Ordering::Acquire) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(ESCALATION_POLL);
    }
    true
}

/// SIGHUP (already sent by the caller) -> SIGTERM -> SIGKILL. `portable-pty`
/// only ever sends SIGHUP, which a child can trap or ignore; without this a
/// stubborn child would outlive its window together with the threads and
/// descriptors tied to it.
fn escalate_termination(pid: u32, exited: &AtomicBool) {
    if wait_for_exit(exited, HANGUP_GRACE) {
        return;
    }
    signal_child(pid, rustix::process::Signal::TERM);
    if wait_for_exit(exited, TERM_GRACE) {
        return;
    }
    signal_child(pid, rustix::process::Signal::KILL);
}

#[derive(Default)]
struct OutputState {
    queue: VecDeque<Vec<u8>>,
    queued_bytes: usize,
    wake_queued: bool,
    closed: bool,
}

type SharedOutput = Arc<(Mutex<OutputState>, Condvar)>;

const MAX_OUTPUT_CHUNK_BYTES: usize = 8 * 1024;

/// Coalesces short PTY reads to keep VecDeque node and allocation overhead
/// bounded as well as the total payload bytes.
fn enqueue_output_chunk(state: &mut OutputState, bytes: &[u8]) {
    let can_append = state
        .queue
        .back()
        .map(|chunk| chunk.len().saturating_add(bytes.len()) <= MAX_OUTPUT_CHUNK_BYTES)
        .unwrap_or(false);
    if can_append {
        if let Some(chunk) = state.queue.back_mut() {
            chunk.extend_from_slice(bytes);
        }
    } else {
        state.queue.push_back(bytes.to_vec());
    }
    state.queued_bytes = state.queued_bytes.saturating_add(bytes.len());
}

fn close_output(output: &SharedOutput) {
    let (lock, space_available) = &**output;
    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    state.closed = true;
    space_available.notify_all();
}

#[derive(Default)]
struct InputState {
    queue: VecDeque<Vec<u8>>,
    queued_bytes: usize,
    closed: bool,
}

type SharedInput = Arc<(Mutex<InputState>, Condvar)>;

/// Tries to enqueue one input chunk without ever blocking. Returns false
/// (chunk dropped) when the backlog bound would be exceeded or the queue
/// is closed.
fn enqueue_input_chunk(state: &mut InputState, bytes: &[u8]) -> bool {
    if state.closed
        || state.queued_bytes.saturating_add(bytes.len()) > config::MAX_INPUT_QUEUE_BYTES
    {
        return false;
    }
    state.queue.push_back(bytes.to_vec());
    state.queued_bytes = state.queued_bytes.saturating_add(bytes.len());
    true
}

fn close_input(input: &SharedInput) {
    let (lock, data_available) = &**input;
    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    state.closed = true;
    // A dead input side must not keep a bounded-but-large backlog alive.
    state.queue.clear();
    state.queued_bytes = 0;
    data_available.notify_all();
}

/// Drains the input queue into the PTY master writer. On write failure the
/// input state is closed and cleared so queued keystrokes cannot linger.
fn write_input_loop(mut writer: Box<dyn Write + Send>, input: &SharedInput) {
    let (lock, data_available) = &**input;
    loop {
        let chunk = {
            let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if let Some(chunk) = state.queue.pop_front() {
                    state.queued_bytes = state.queued_bytes.saturating_sub(chunk.len());
                    break chunk;
                }
                if state.closed {
                    return;
                }
                state = data_available
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        if writer.write_all(&chunk).is_err() {
            close_input(input);
            return;
        }
    }
}

/// Owns the PTY master and a bounded writer queue. The read and child-wait
/// operations run on dedicated threads, never on the window/event thread.
pub struct PtySession {
    master: Box<dyn MasterPty + Send>,
    input: SharedInput,
    killer: Box<dyn ChildKiller + Send + Sync>,
    output: SharedOutput,
    pid: Option<u32>,
    /// Set by the wait thread right after the child has been reaped, so no
    /// signal is ever sent to a pid that may already have been recycled.
    exited: Arc<AtomicBool>,
    escalating: AtomicBool,
    /// Last dropped-input warning instant, for rate limiting: once the
    /// queue is saturated a flooding child could otherwise pace an
    /// eprintln (and the app's title alert) per response write.
    last_drop_log: Mutex<Option<std::time::Instant>>,
}

/// True when enough time has passed since the last dropped-input warning
/// (or none was ever logged) to log again.
fn drop_log_due(last_elapsed: Option<std::time::Duration>) -> bool {
    last_elapsed.is_none_or(|elapsed| elapsed >= std::time::Duration::from_secs(5))
}

impl PtySession {
    pub fn spawn(
        program: OsString,
        args: Vec<OsString>,
        cols: usize,
        rows: usize,
        proxy: EventLoopProxy<UiEvent>,
        io_log: Option<Box<dyn Write + Send>>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let notify: Notifier = Arc::new(move |event| proxy.send_event(event).is_ok());
        Self::spawn_with(program, args, cols, rows, notify, io_log)
    }

    /// Like [`PtySession::spawn`] but delivers events through `notify`.
    pub fn spawn_with(
        program: OsString,
        args: Vec<OsString>,
        cols: usize,
        rows: usize,
        notify: Notifier,
        io_log: Option<Box<dyn Write + Send>>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows: rows.clamp(2, config::MAX_ROWS) as u16,
            cols: cols.clamp(2, config::MAX_COLS) as u16,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.env("TERM", config::TERM);
        command.env("TERM_PROGRAM", config::APP_NAME);
        command.env("COLORTERM", "truecolor");

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let child = pair.slave.spawn_command(command)?;
        let mut killer = child.clone_killer();
        let pid = child.process_id();
        drop(pair.slave);

        let output: SharedOutput = Arc::new((Mutex::new(OutputState::default()), Condvar::new()));
        let input: SharedInput = Arc::new((Mutex::new(InputState::default()), Condvar::new()));
        // Keep a handle shared with the child-wait thread so a failed setup
        // step can still kill and reap the child (no zombies or orphans even
        // when thread spawning fails).
        type SharedChild = Arc<Mutex<Box<dyn Child + Send + Sync>>>;
        let child: SharedChild = Arc::new(Mutex::new(child));
        let reap_failed_spawn =
            |child: &SharedChild, killer: &mut Box<dyn ChildKiller + Send + Sync>| {
                close_input(&input);
                close_output(&output);
                let _ = killer.kill();
                // Nothing else will escalate on this path and `wait` below
                // would hang forever on a child that ignores SIGHUP.
                if let Some(pid) = pid {
                    signal_child(pid, rustix::process::Signal::KILL);
                }
                let mut child = child
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let _ = child.wait();
            };

        let writer_input = Arc::clone(&input);
        if let Err(error) = thread::Builder::new()
            .name("vexterm-pty-writer".to_owned())
            .spawn(move || write_input_loop(writer, &writer_input))
        {
            reap_failed_spawn(&child, &mut killer);
            return Err(Box::new(error));
        }

        let read_notify = Arc::clone(&notify);
        let reader_output = Arc::clone(&output);
        if let Err(error) = thread::Builder::new()
            .name("vexterm-pty-reader".to_owned())
            .spawn(move || {
                let mut buffer = [0_u8; MAX_OUTPUT_CHUNK_BYTES];
                // st `-o`: copy everything the child prints to a file or stdout.
                let mut io_log = io_log;
                loop {
                    let size = match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(size) => size,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };

                    if let Some(log) = io_log.as_mut() {
                        if log
                            .write_all(&buffer[..size])
                            .and_then(|()| log.flush())
                            .is_err()
                        {
                            io_log = None;
                        }
                    }

                    let (lock, space_available) = &*reader_output;
                    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    while !state.closed
                        && state.queued_bytes.saturating_add(size) > config::MAX_OUTPUT_QUEUE_BYTES
                    {
                        state = space_available
                            .wait(state)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                    if state.closed {
                        break;
                    }

                    enqueue_output_chunk(&mut state, &buffer[..size]);
                    if !state.wake_queued {
                        state.wake_queued = true;
                        if !read_notify(UiEvent::PtyOutputReady) {
                            state.closed = true;
                            space_available.notify_all();
                            break;
                        }
                    }
                }
                // EOF/error or a closed consumer: publish the closed state so
                // waiters stop waiting and take_output sees the final state.
                close_output(&reader_output);
            })
        {
            reap_failed_spawn(&child, &mut killer);
            return Err(Box::new(error));
        }

        let wait_child = Arc::clone(&child);
        let exited = Arc::new(AtomicBool::new(false));
        let wait_exited = Arc::clone(&exited);
        if let Err(error) = thread::Builder::new()
            .name("vexterm-child-wait".to_owned())
            .spawn(move || {
                let result = {
                    let mut child = wait_child
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    child.wait()
                };
                wait_exited.store(true, Ordering::Release);
                let status = match result {
                    Ok(status) => format!("process exited: {status:?}"),
                    Err(error) => format!("process wait failed: {error}"),
                };
                let _ = notify(UiEvent::PtyExit(status));
            })
        {
            reap_failed_spawn(&child, &mut killer);
            return Err(Box::new(error));
        }
        drop(child);

        Ok(Self {
            master: pair.master,
            input,
            killer,
            output,
            pid,
            exited,
            escalating: AtomicBool::new(false),
            last_drop_log: Mutex::new(None),
        })
    }

    /// Child process id, if the platform reports one.
    pub fn process_id(&self) -> Option<u32> {
        self.pid
    }

    /// True once the child has exited and been reaped.
    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    /// True once the reader has seen EOF/error or the session was closed and
    /// every queued chunk has been consumed by `take_output`.
    pub fn output_finished(&self) -> bool {
        let (lock, _) = &*self.output;
        let state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.closed && state.queue.is_empty()
    }

    pub fn take_output(&self) -> Vec<Vec<u8>> {
        let (lock, space_available) = &*self.output;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let chunks = state.queue.drain(..).collect();
        state.queued_bytes = 0;
        state.wake_queued = false;
        space_available.notify_all();
        chunks
    }

    /// Enqueues input for the writer thread. Never blocks the caller (the
    /// event thread): when the backlog bound is reached (child not reading
    /// stdin), further input is dropped and reported once per call.
    /// Returns the number of dropped bytes so callers can surface it.
    pub fn write(&self, bytes: Vec<u8>) -> usize {
        let (lock, data_available) = &*self.input;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let closed = state.closed;
        let mut dropped = 0usize;
        for chunk in bytes.chunks(config::MAX_INPUT_CHUNK) {
            if !enqueue_input_chunk(&mut state, chunk) {
                dropped = dropped.saturating_add(chunk.len());
            }
        }
        drop(state);
        data_available.notify_all();
        if dropped > 0 && self.drop_log_due() {
            if closed {
                eprintln!("vexterm: PTY input is closed; dropped {dropped} bytes");
            } else {
                eprintln!(
                    "vexterm: PTY input queue full ({} bytes queued); dropped {dropped} bytes — child not reading stdin?",
                    config::MAX_INPUT_QUEUE_BYTES
                );
            }
        }
        dropped
    }

    fn drop_log_due(&self) -> bool {
        let mut last = self
            .last_drop_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if drop_log_due(last.map(|instant| instant.elapsed())) {
            *last = Some(std::time::Instant::now());
            true
        } else {
            false
        }
    }

    pub fn resize(&self, cols: usize, rows: usize, pixel_width: u32, pixel_height: u32) {
        let _ = self.master.resize(PtySize {
            rows: rows.clamp(2, config::MAX_ROWS) as u16,
            cols: cols.clamp(2, config::MAX_COLS) as u16,
            pixel_width: pixel_width.min(u16::MAX as u32) as u16,
            pixel_height: pixel_height.min(u16::MAX as u32) as u16,
        });
    }

    /// Stops the child: SIGHUP now, then SIGTERM and SIGKILL on a background
    /// thread if it has not exited. Idempotent and never blocks the caller.
    pub fn terminate(&mut self) {
        close_input(&self.input);
        if self.exited.load(Ordering::Acquire) {
            return;
        }
        let _ = self.killer.kill();
        if self.escalating.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(pid) = self.pid {
            let exited = Arc::clone(&self.exited);
            // If the thread cannot be spawned the child still received
            // SIGHUP; there is nothing further to do without a thread.
            let _ = thread::Builder::new()
                .name("vexterm-pty-escalate".to_owned())
                .spawn(move || escalate_termination(pid, &exited));
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        close_output(&self.output);
        self.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_log_due_rate_limits_repeated_warnings() {
        assert!(drop_log_due(None));
        assert!(!drop_log_due(Some(std::time::Duration::from_secs(1))));
        assert!(drop_log_due(Some(std::time::Duration::from_secs(5))));
        assert!(drop_log_due(Some(std::time::Duration::from_secs(60))));
    }

    #[test]
    fn input_queue_drops_instead_of_exceeding_the_backlog_bound() {
        // The event thread must never block on a full input queue (a child
        // that stops reading stdin used to freeze the window).
        let mut state = InputState::default();
        let chunk = vec![b'x'; config::MAX_INPUT_CHUNK];
        let mut accepted = 0usize;
        while enqueue_input_chunk(&mut state, &chunk) {
            accepted += 1;
        }
        assert!(accepted > 1);
        assert!(state.queued_bytes <= config::MAX_INPUT_QUEUE_BYTES);
        // Closed queue accepts nothing.
        state.closed = true;
        assert!(!enqueue_input_chunk(&mut state, b"y"));
    }

    #[test]
    fn output_queue_coalesces_small_reads_within_chunk_limit() {
        let mut state = OutputState::default();
        for _ in 0..(MAX_OUTPUT_CHUNK_BYTES * 2) {
            enqueue_output_chunk(&mut state, b"x");
        }
        assert_eq!(state.queued_bytes, MAX_OUTPUT_CHUNK_BYTES * 2);
        assert_eq!(state.queue.len(), 2);
        assert!(state
            .queue
            .iter()
            .all(|chunk| chunk.len() <= MAX_OUTPUT_CHUNK_BYTES));
    }

    #[test]
    fn close_input_clears_the_queued_backlog() {
        let input: SharedInput = Arc::new((Mutex::new(InputState::default()), Condvar::new()));
        {
            let (lock, _) = &*input;
            let mut state = lock.lock().unwrap();
            assert!(enqueue_input_chunk(&mut state, b"first"));
            assert!(enqueue_input_chunk(&mut state, b"second"));
        }
        close_input(&input);
        let (lock, _) = &*input;
        let state = lock.lock().unwrap();
        assert!(state.closed);
        assert!(state.queue.is_empty());
        assert_eq!(state.queued_bytes, 0);
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "simulated closed PTY",
            ))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct SinkWriter;

    impl Write for SinkWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn writer_thread_wakes_and_exits_when_input_is_closed() {
        // Shutdown synchronization: a writer thread parked on an empty
        // queue (child not being typed to) must exit promptly when the
        // session closes the input side instead of leaking.
        let input: SharedInput = Arc::new((Mutex::new(InputState::default()), Condvar::new()));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let thread_input = Arc::clone(&input);
        let handle = thread::spawn(move || {
            write_input_loop(Box::new(SinkWriter), &thread_input);
            let _ = done_tx.send(());
        });
        // Give the writer a moment to park on the empty queue.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            done_rx.try_recv().is_err(),
            "writer must still be parked before close"
        );
        close_input(&input);
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("writer thread must wake and exit after close_input");
        handle.join().expect("writer thread joins");
    }

    #[test]
    fn writer_error_closes_input_and_drops_the_remaining_backlog() {
        let input: SharedInput = Arc::new((Mutex::new(InputState::default()), Condvar::new()));
        {
            let (lock, _) = &*input;
            let mut state = lock.lock().unwrap();
            assert!(enqueue_input_chunk(&mut state, b"will-fail"));
            assert!(enqueue_input_chunk(&mut state, b"must-be-cleared"));
        }
        write_input_loop(Box::new(FailingWriter), &input);
        let (lock, _) = &*input;
        let state = lock.lock().unwrap();
        assert!(state.closed, "write failure must close the input queue");
        assert!(
            state.queue.is_empty(),
            "queued input must not linger after the writer fails"
        );
        assert_eq!(state.queued_bytes, 0);
    }
}
