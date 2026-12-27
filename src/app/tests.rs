use super::clipboard::*;
use super::input::*;
use super::window::*;
use super::*;

#[test]
fn named_keys_use_st_xterm_encodings_with_modifiers() {
    let none = ModifiersState::empty();
    let ctrl = ModifiersState::CONTROL;
    let shift_alt = ModifiersState::SHIFT | ModifiersState::ALT;
    let key = |named, modifiers, app| named_key_bytes(named, modifiers, app).unwrap();
    assert_eq!(key(NamedKey::ArrowUp, none, false), b"\x1b[A");
    assert_eq!(key(NamedKey::ArrowUp, none, true), b"\x1bOA");
    assert_eq!(key(NamedKey::ArrowRight, ctrl, true), b"\x1b[1;5C");
    assert_eq!(key(NamedKey::Home, none, false), b"\x1b[H");
    assert_eq!(key(NamedKey::Home, none, true), b"\x1b[1~");
    assert_eq!(key(NamedKey::End, none, false), b"\x1b[4~");
    assert_eq!(key(NamedKey::Delete, shift_alt, false), b"\x1b[3;4~");
    assert_eq!(key(NamedKey::F1, none, false), b"\x1bOP");
    assert_eq!(key(NamedKey::F1, ctrl, false), b"\x1b[1;5P");
    assert_eq!(key(NamedKey::F5, none, false), b"\x1b[15~");
    assert_eq!(key(NamedKey::F12, ctrl, false), b"\x1b[24;5~");
    assert_eq!(key(NamedKey::F13, none, false), b"\x1b[1;2P");
    assert!(named_key_bytes(NamedKey::Enter, none, false).is_none());
}

#[test]
fn modifier_keys_are_not_terminal_input() {
    for key in [
        NamedKey::Control,
        NamedKey::Shift,
        NamedKey::Alt,
        NamedKey::AltGraph,
        NamedKey::Super,
        NamedKey::CapsLock,
        NamedKey::NumLock,
        NamedKey::ScrollLock,
    ] {
        assert!(is_modifier_key(&Key::Named(key)));
    }
    assert!(!is_modifier_key(&Key::Character("C".into())));
    assert!(!is_modifier_key(&Key::Named(NamedKey::Enter)));
}

#[test]
fn window_char_reports_use_the_xterm_formats() {
    assert_eq!(window_char_report(false, 24, 80), b"\x1b[8;24;80t".to_vec());
    assert_eq!(window_char_report(true, 24, 80), b"\x1b[9;24;80t".to_vec());
}

#[test]
fn key_remap_config_parses_named_and_character_keys() {
    let map = parse_key_remaps(r"F9=\e[20~;q=quit;Bad=\xZZ;Empty=");
    assert_eq!(
        map.get("F9").map(Vec::as_slice),
        Some(b"\x1b[20~".as_slice())
    );
    assert_eq!(map.get("q").map(Vec::as_slice), Some(b"quit".as_slice()));
    assert!(!map.contains_key("Bad"));
    assert!(!map.contains_key("Empty"));
    // Named keys remap regardless of modifiers.
    assert_eq!(
        remap_lookup(&map, &Key::Named(NamedKey::F9), true, false),
        Some(b"\x1b[20~".to_vec())
    );
    // Character remaps only apply to plain typing.
    assert_eq!(
        remap_lookup(&map, &Key::Character("q".into()), false, false),
        Some(b"quit".to_vec())
    );
    assert_eq!(
        remap_lookup(&map, &Key::Character("q".into()), true, false),
        None
    );
    assert_eq!(
        remap_lookup(&map, &Key::Character("q".into()), false, true),
        None
    );
    assert_eq!(
        remap_lookup(&map, &Key::Character("x".into()), false, false),
        None
    );
}

#[test]
fn wm_chords_are_never_terminal_input() {
    use ModifiersState as M;
    // Super+digit/letter: dwm workspace switching, including focus-landing
    // synthetic deliveries with SUPER still active.
    assert!(is_wm_chord(&Key::Character("2".into()), M::SUPER));
    assert!(is_wm_chord(
        &Key::Character("q".into()),
        M::SUPER | M::SHIFT
    ));
    assert!(is_wm_chord(&Key::Named(NamedKey::Tab), M::SUPER));
    // Alt+Tab window switching.
    assert!(is_wm_chord(&Key::Named(NamedKey::Tab), M::ALT));
    // Plain and Ctrl/Alt-modified typing is unaffected.
    assert!(!is_wm_chord(&Key::Character("2".into()), M::empty()));
    assert!(!is_wm_chord(&Key::Character("c".into()), M::CONTROL));
    assert!(!is_wm_chord(&Key::Named(NamedKey::Tab), M::SHIFT));
    assert!(!is_wm_chord(&Key::Named(NamedKey::Tab), M::empty()));
}

#[test]
fn clipboard_shortcuts_require_ctrl_and_shift_without_alt_or_super() {
    let physical = PhysicalKey::Code(KeyCode::KeyC);
    let logical = Key::Character("C".into());
    let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
    assert_eq!(
        clipboard_shortcut_for(&physical, &logical, ctrl_shift),
        Some(ClipboardShortcut::Copy)
    );
    assert_eq!(
        clipboard_shortcut_for(&physical, &logical, ModifiersState::CONTROL),
        None
    );
    assert_eq!(
        clipboard_shortcut_for(&physical, &logical, ModifiersState::SHIFT),
        None
    );
    assert_eq!(
        clipboard_shortcut_for(
            &physical,
            &logical,
            ctrl_shift | ModifiersState::ALT | ModifiersState::SUPER
        ),
        None
    );
}

#[test]
fn clipboard_shortcuts_follow_the_keyboard_layout() {
    let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
    // Dvorak: C is typed on the physical J key.
    assert_eq!(
        clipboard_shortcut_for(
            &PhysicalKey::Code(KeyCode::KeyJ),
            &Key::Character("C".into()),
            ctrl_shift
        ),
        Some(ClipboardShortcut::Copy)
    );
    // A layout that types J on the physical C key must not trigger copy.
    assert_eq!(
        clipboard_shortcut_for(
            &PhysicalKey::Code(KeyCode::KeyC),
            &Key::Character("J".into()),
            ctrl_shift
        ),
        None
    );
    // Case-insensitive logical matching also covers Shift on non-US layouts.
    assert_eq!(
        clipboard_shortcut_for(
            &PhysicalKey::Code(KeyCode::KeyV),
            &Key::Character("v".into()),
            ctrl_shift
        ),
        Some(ClipboardShortcut::Paste)
    );
}

#[test]
fn clipboard_shortcuts_fall_back_to_physical_keys_for_control_characters() {
    let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
    // Some backends/IMEs report the translated control character instead of
    // the letter, so the physical key is the reliable signal there.
    assert_eq!(
        clipboard_shortcut_for(
            &PhysicalKey::Code(KeyCode::KeyC),
            &Key::Character("\u{3}".into()),
            ctrl_shift
        ),
        Some(ClipboardShortcut::Copy)
    );
    assert_eq!(
        clipboard_shortcut_for(
            &PhysicalKey::Code(KeyCode::KeyV),
            &Key::Character("\u{16}".into()),
            ctrl_shift
        ),
        Some(ClipboardShortcut::Paste)
    );
    assert_eq!(
        clipboard_shortcut_for(
            &PhysicalKey::Code(KeyCode::KeyX),
            &Key::Character("X".into()),
            ctrl_shift
        ),
        None
    );
}

#[test]
fn zoom_resync_only_fires_when_the_window_never_resized() {
    let now = Instant::now();
    let before = PhysicalSize::<u32>::new(958, 1042);
    let resized = PhysicalSize::<u32>::new(854, 942);
    // Deadline not reached yet: never resync.
    assert!(!should_resync_after_zoom(
        now,
        now + Duration::from_millis(150),
        before,
        Some(before)
    ));
    // Deadline passed, size unchanged (tiling WM ignored the request).
    assert!(should_resync_after_zoom(now, now, before, Some(before)));
    // Deadline passed, but the WM honored the resize.
    assert!(!should_resync_after_zoom(now, now, before, Some(resized)));
    // No window: nothing to sync.
    assert!(!should_resync_after_zoom(now, now, before, None));
}

#[test]
fn drag_scroll_anchor_clips_to_visible_viewport() {
    assert_eq!(visible_selection_anchor((3, 2), 80, 24), (3, 2));
    assert_eq!(visible_selection_anchor((3, -7), 80, 24), (3, 0));
    assert_eq!(visible_selection_anchor((3, 99), 80, 24), (3, 23));
    assert_eq!(visible_selection_anchor((999, 0), 80, 24), (79, 0));
}

#[test]
fn double_click_selection_expands_to_word_in_both_directions() {
    let mut terminal = Terminal::new(16, 2);
    for ch in "one two".chars() {
        terminal.put_char(ch);
    }
    let forward = selection_for_gesture(&terminal, (1, 0), (5, 0), SelectionMode::Word);
    let reverse = selection_for_gesture(&terminal, (5, 0), (1, 0), SelectionMode::Word);
    assert_eq!(forward.bounds(), ((0, 0), (0, 6)));
    assert_eq!(reverse.bounds(), forward.bounds());
}

#[test]
fn triple_click_selection_expands_to_full_rows() {
    let terminal = Terminal::new(12, 4);
    let selection = selection_for_gesture(&terminal, (4, 1), (2, 3), SelectionMode::Line);
    assert_eq!(selection.bounds(), ((1, 0), (3, 11)));
}

#[test]
fn block_selection_chord_covers_alt_and_ctrl_shift() {
    use ModifiersState as M;
    assert!(block_selection_requested(M::ALT));
    assert!(block_selection_requested(M::CONTROL | M::SHIFT));
    assert!(block_selection_requested(M::CONTROL | M::SHIFT | M::ALT));
    assert!(!block_selection_requested(M::SHIFT));
    assert!(!block_selection_requested(M::CONTROL));
    assert!(!block_selection_requested(M::empty()));
}

#[test]
fn rectangular_selection_normalizes_both_drag_directions() {
    let terminal = Terminal::new(12, 4);
    let forward = selection_for_gesture(&terminal, (2, 0), (5, 2), SelectionMode::Rectangular);
    let reverse = selection_for_gesture(&terminal, (5, 2), (2, 0), SelectionMode::Rectangular);
    assert_eq!(forward.bounds(), ((0, 2), (2, 5)));
    assert_eq!(reverse.bounds(), forward.bounds());
}

#[test]
fn osc52_policy_is_opt_in_and_distinguishes_read_access() {
    assert!(!Osc52Policy::Disabled.allows_write());
    assert!(!Osc52Policy::Disabled.allows_read());
    assert!(Osc52Policy::Write.allows_write());
    assert!(!Osc52Policy::Write.allows_read());
    assert!(Osc52Policy::ReadWrite.allows_write());
    assert!(Osc52Policy::ReadWrite.allows_read());
}

#[test]
fn osc52_response_encodes_utf8_and_selection_target() {
    assert_eq!(
        osc52_response(ClipboardSelection::Clipboard, "Hello"),
        b"\x1b]52;c;SGVsbG8=\x1b\\".to_vec()
    );
    assert_eq!(
        osc52_response(ClipboardSelection::Primary, ""),
        b"\x1b]52;p;\x1b\\".to_vec()
    );
}

#[test]
fn osc52_response_capacity_matches_encoded_size() {
    // Regression: capacity must cover the 4/3 base64 expansion so the
    // response buffer does not reallocate for large clipboard reads.
    let text = "a".repeat(config::MAX_OSC52_BYTES);
    let response = osc52_response(ClipboardSelection::Clipboard, &text);
    let input_len = text.len();
    let expected_encoded = input_len.div_ceil(3) * 4;
    assert!(response.len() >= expected_encoded);
    assert!(response.capacity() >= expected_encoded);
}

#[test]
fn bracketed_paste_payload_has_xterm_wrappers_only_when_enabled() {
    assert_eq!(
        bounded_paste_payload("hello", false),
        (b"hello".to_vec(), false)
    );
    assert_eq!(
        bounded_paste_payload("hello", true),
        (b"\x1b[200~hello\x1b[201~".to_vec(), false)
    );
}

#[test]
fn paste_payload_neutralises_escape_injection() {
    // A fake bracket-end (and other ESC/C0 controls) must not survive:
    // only the terminal's own wrappers may contain ESC.
    let (payload, truncated) =
        bounded_paste_payload("a\x1b[201~echo pwned\x07\x1b[31mred\tkeep\n", true);
    assert!(!truncated);
    let text = String::from_utf8_lossy(&payload);
    assert_eq!(
        text.matches('\x1b').count(),
        2,
        "only wrapper ESCs remain: {text:?}"
    );
    assert!(text.contains("echo pwned"));
    assert!(text.contains('\t') && text.contains('\n'));
    // Exactly one real bracket-end sequence: the wrapper's own terminator.
    // The payload's fake terminator lost its ESC, so it is inert text.
    assert_eq!(text.matches("\x1b[201~").count(), 1);
    // Non-bracketed paste is sanitized too, and LF becomes CR (xterm/VTE).
    let (payload, _) = bounded_paste_payload("x\x1by\nz", false);
    assert_eq!(payload, b"xy\rz".to_vec());
}

#[test]
fn paste_payload_truncation_preserves_utf8_boundaries() {
    let text = "界".repeat(config::MAX_PASTE_BYTES / 3 + 1);
    let (payload, truncated) = bounded_paste_payload(&text, false);
    assert!(truncated);
    assert!(payload.len() <= config::MAX_PASTE_BYTES);
    assert!(std::str::from_utf8(&payload).is_ok());
}

#[test]
fn maps_only_the_three_x10_button_codes() {
    assert_eq!(mouse_button_code(MouseButton::Left), Some(0));
    assert_eq!(mouse_button_code(MouseButton::Middle), Some(1));
    assert_eq!(mouse_button_code(MouseButton::Right), Some(2));
    assert_eq!(mouse_button_code(MouseButton::Back), None);
    assert_eq!(mouse_button_code(MouseButton::Forward), None);
    assert_eq!(mouse_button_code(MouseButton::Other(6)), None);
}

#[test]
fn title_alert_expires_without_clobbering_terminal_title() {
    // Regression: alert titles used to overwrite terminal.title(), so
    // after expiry the window kept showing the alert text (and a -t
    // initial title was lost). The alert must live separately, and
    // expiry must reveal whatever the child's current title is.
    let mut terminal = Terminal::new(80, 24);
    terminal.set_title("shell-title");
    let mut alert: Option<(String, Instant)> =
        Some(("vexterm: dropped 3 input bytes".into(), Instant::now()));
    // Expired (until == now): dropped immediately, real title intact.
    expire_title_alert(&mut alert);
    assert!(alert.is_none());
    assert_eq!(terminal.title(), "shell-title");
    // Unexpired alert: effective display is the alert; the terminal's
    // stored title tracks child updates meanwhile.
    let mut alert: Option<(String, Instant)> = Some((
        "vexterm: dropped 3 input bytes".into(),
        Instant::now() + Duration::from_secs(3),
    ));
    expire_title_alert(&mut alert);
    assert!(alert.is_some());
    terminal.set_title("new-prompt");
    // Force expiry and confirm the child's latest title is restored.
    alert = Some(("vexterm: dropped 3 input bytes".into(), Instant::now()));
    expire_title_alert(&mut alert);
    assert!(alert.is_none());
    assert_eq!(terminal.title(), "new-prompt");
}

#[cfg(unix)]
fn unique_printer_test_path(label: &str) -> std::path::PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "vexterm-printer-test-{}-{unique}-{label}",
        std::process::id()
    ))
}

#[test]
#[cfg(unix)]
fn printer_file_creation_is_private_and_tightens_existing_files() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let path = unique_printer_test_path("private");
    let _ = std::fs::remove_file(&path);
    {
        let mut file = open_printer_file(&path).expect("create printer file");
        file.write_all(b"hello\n").expect("write printer output");
        let mode = file.metadata().expect("metadata").permissions().mode();
        assert_eq!(mode & 0o077, 0, "printer file must be private");
    }
    {
        let mut file = open_printer_file(&path).expect("reopen printer file");
        file.write_all(b"world\n").expect("append printer output");
    }
    assert_eq!(std::fs::read(&path).expect("read"), b"hello\nworld\n");

    // A pre-existing group/world-accessible own file must be tightened to
    // 0600 before appending, not left readable by other users.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod shared");
    {
        let mut file = open_printer_file(&path).expect("tighten own file");
        assert_eq!(
            file.metadata().expect("metadata").permissions().mode() & 0o777,
            0o600
        );
        file.write_all(b"tightened\n").expect("append");
    }
    assert_eq!(
        std::fs::read(&path).expect("read"),
        b"hello\nworld\ntightened\n"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
#[cfg(target_os = "linux")]
fn printer_file_open_refuses_symlinks() {
    let target = unique_printer_test_path("symlink-target");
    let link = unique_printer_test_path("symlink-link");
    let _ = std::fs::remove_file(&target);
    let _ = std::fs::remove_file(&link);
    std::fs::write(&target, b"existing").expect("write target");
    std::os::unix::fs::symlink(&target, &link).expect("create symlink");
    let error = open_printer_file(&link).expect_err("must refuse symlink");
    assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(std::fs::read(&target).expect("target intact"), b"existing");
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_file(&target);
}

#[test]
#[cfg(target_os = "linux")]
fn printer_file_open_rejects_fifos_without_blocking() {
    let path = unique_printer_test_path("fifo");
    let _ = std::fs::remove_file(&path);
    let status = std::process::Command::new("mkfifo").arg(&path).status();
    let Ok(status) = status else {
        return;
    };
    if !status.success() {
        return;
    }
    let start = std::time::Instant::now();
    let error = open_printer_file(&path).expect_err("must reject FIFO");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "opening a FIFO must not block"
    );
    assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
    let _ = std::fs::remove_file(&path);
}
