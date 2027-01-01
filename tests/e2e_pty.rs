//! End-to-end smoke tests.
//!
//! `pty_roundtrip_echoes_input` exercises a real PTY (headless, no display
//! needed). `binary_stays_alive_under_display` launches the actual binary
//! window and is ignored by default: run it under Xvfb with
//! `cargo test -- --ignored binary_stays_alive_under_display`.

use std::io::{Read, Write};
use std::time::Duration;

#[test]
fn pty_roundtrip_echoes_input() {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("openpty");
    let mut cmd = CommandBuilder::new("sh");
    cmd.args(["-c", "stty raw -echo; read line; printf 'got:%s' \"$line\""]);
    let mut child = pair.slave.spawn_command(cmd).expect("spawn child");

    let mut writer = pair.master.take_writer().expect("pty writer");
    let mut reader = pair.master.try_clone_reader().expect("pty reader");
    writer.write_all(b"hello-pty\n").expect("write to pty");
    writer.flush().expect("flush pty");

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            match reader.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if String::from_utf8_lossy(&buf).contains("got:hello-pty") || buf.len() > 4096 {
                        break;
                    }
                }
            }
        }
        let _ = tx.send(buf);
    });

    let out = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("timed out waiting for pty output");
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("got:hello-pty"), "pty output was: {text:?}");
    let _ = child.wait();
}

/// Exercises vexterm's own `PtySession` (bounded writer queue, reader
/// thread, output coalescing) rather than raw portable-pty. Needs a
/// display to construct the winit event-loop proxy; skips cleanly without
/// one (run under Xvfb to exercise it).
#[test]
fn pty_session_roundtrip_echoes_input() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("skipping: no display for event-loop proxy");
        return;
    }
    use winit::platform::x11::EventLoopBuilderExtX11;
    let mut builder = winit::event_loop::EventLoop::<vexterm::pty::UiEvent>::with_user_event();
    builder.with_any_thread(true);
    let event_loop = match builder.build() {
        Ok(loop_) => loop_,
        Err(error) => {
            eprintln!("skipping: event loop unavailable: {error}");
            return;
        }
    };
    let proxy = event_loop.create_proxy();
    let mut session = vexterm::pty::PtySession::spawn(
        "sh".into(),
        vec!["-c".into(), "stty raw -echo; cat".into()],
        80,
        24,
        proxy,
        None,
    )
    .expect("spawn PtySession");
    let dropped = session.write(b"hello-session\n".to_vec());
    assert_eq!(dropped, 0);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut received = Vec::new();
    while std::time::Instant::now() < deadline {
        for chunk in session.take_output() {
            received.extend_from_slice(&chunk);
        }
        if String::from_utf8_lossy(&received).contains("hello-session") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    session.terminate();
    let text = String::from_utf8_lossy(&received);
    assert!(
        text.contains("hello-session"),
        "PtySession output was: {text:?}"
    );
}

#[test]
#[ignore = "needs a display (Xvfb): cargo test -- --ignored binary_stays_alive_under_display"]
fn binary_stays_alive_under_display() {
    if std::env::var_os("DISPLAY").is_none() {
        eprintln!("skipping: DISPLAY not set");
        return;
    }
    let bin = env!("CARGO_BIN_EXE_vexterm");
    let mut child = std::process::Command::new(bin)
        .args(["-e", "sleep", "5"])
        .spawn()
        .expect("spawn vexterm");
    std::thread::sleep(Duration::from_secs(2));
    let status = child.try_wait().expect("poll vexterm");
    assert!(status.is_none(), "vexterm exited early with {status:?}");
    let _ = child.kill();
    let _ = child.wait();
}

/// Builds an event-loop proxy for PtySession. The EventLoop itself must
/// stay alive for the session's lifetime: the reader thread posts
/// `PtyOutputReady` through the proxy, and dropping the loop closes the
/// channel, which makes the reader mark the output closed after the
/// first chunk.
fn session_proxy() -> Option<(
    winit::event_loop::EventLoop<vexterm::pty::UiEvent>,
    winit::event_loop::EventLoopProxy<vexterm::pty::UiEvent>,
)> {
    use winit::platform::x11::EventLoopBuilderExtX11;
    let mut builder = winit::event_loop::EventLoop::<vexterm::pty::UiEvent>::with_user_event();
    builder.with_any_thread(true);
    let event_loop = builder.build().ok()?;
    let proxy = event_loop.create_proxy();
    Some((event_loop, proxy))
}

fn read_until<F: Fn(&[u8]) -> bool>(
    session: &vexterm::pty::PtySession,
    what: &str,
    pred: F,
) -> Vec<u8> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut received = Vec::new();
    while std::time::Instant::now() < deadline {
        for chunk in session.take_output() {
            received.extend_from_slice(&chunk);
        }
        if pred(&received) {
            return received;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!(
        "timed out waiting for {what}; got {:?}",
        String::from_utf8_lossy(&received)
    );
}

#[test]
fn pty_session_resize_updates_child_winsize() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("skipping: no display for event-loop proxy");
        return;
    }
    let Some((_event_loop, proxy)) = session_proxy() else {
        eprintln!("skipping: event loop unavailable");
        return;
    };
    let mut session = vexterm::pty::PtySession::spawn(
        "sh".into(),
        vec!["-c".into(), "stty size; read x; stty size".into()],
        80,
        24,
        proxy,
        None,
    )
    .expect("spawn PtySession");
    let out = read_until(&session, "initial stty size", |b| {
        String::from_utf8_lossy(b).contains("24 80")
    });
    assert!(String::from_utf8_lossy(&out).contains("24 80"));
    // cols=100, rows=40 -> the child must observe the new winsize (SIGWINCH
    // reaches it through the master resize) before printing again.
    session.resize(100, 40, 900, 840);
    std::thread::sleep(Duration::from_millis(200));
    session.write(b"go\n".to_vec());
    let out = read_until(&session, "resized stty size", |b| {
        String::from_utf8_lossy(b).contains("40 100")
    });
    assert!(String::from_utf8_lossy(&out).contains("40 100"));
    session.terminate();
}

#[test]
fn pty_session_io_log_records_child_output() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("skipping: no display for event-loop proxy");
        return;
    }
    let Some((_event_loop, proxy)) = session_proxy() else {
        eprintln!("skipping: event loop unavailable");
        return;
    };
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let log_path = std::env::temp_dir().join(format!(
        "vexterm-iolog-test-{}-{unique}",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&log_path);
    // The same hardened opener the binary uses for -o.
    let log_file = vexterm::app::open_private_log_file(&log_path).expect("open session log");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = log_file.metadata().expect("metadata").permissions().mode();
        assert_eq!(mode & 0o077, 0, "session log must be created private");
    }
    let mut session = vexterm::pty::PtySession::spawn(
        "sh".into(),
        vec!["-c".into(), "printf hello-log; sleep 0.2".into()],
        80,
        24,
        proxy,
        Some(Box::new(log_file)),
    )
    .expect("spawn PtySession");
    let _ = read_until(&session, "pty output", |b| {
        b.windows(9).any(|w| w == b"hello-log")
    });
    session.terminate();
    drop(session);
    // The reader thread flushes per chunk; poll briefly for the copy.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let content = std::fs::read(&log_path).unwrap_or_default();
        if content.windows(9).any(|w| w == b"hello-log") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "session log never recorded output: {content:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(&log_path);
}

#[test]
#[ignore = "needs a display (Xvfb): cargo test -- --ignored binary_exits_when_child_exits"]
fn binary_exits_when_child_exits() {
    if std::env::var_os("DISPLAY").is_none() {
        eprintln!("skipping: no DISPLAY");
        return;
    }
    for args in [
        &["-e", "true"][..],
        &["-e", "sh", "-c", "printf done; exit 3"][..],
    ] {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_vexterm"))
            .args(args.iter())
            .spawn()
            .expect("spawn vexterm");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().expect("poll vexterm") {
                assert!(status.success(), "vexterm should exit 0, got {status}");
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "vexterm did not exit after child exit ({args:?})"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
