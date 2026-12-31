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
    assert_eq!(key(NamedKey::Home, none, true), b"\x1bOH");
    assert_eq!(key(NamedKey::End, none, false), b"\x1b[4~");
    assert_eq!(key(NamedKey::End, none, true), b"\x1bOF");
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

/// Unescapes the byte-string subset used by `vexterm.info` capabilities.
fn unescape_terminfo(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '^' => {
                let next = chars.next().expect("caret escape");
                out.push(if next == '?' {
                    0x7f
                } else {
                    (next as u8) & 0x1f
                });
            }
            '\\' => match chars.next().expect("backslash escape") {
                'E' => out.push(0x1b),
                'n' => out.push(b'\n'),
                'r' => out.push(b'\r'),
                't' => out.push(b'\t'),
                'b' => out.push(0x08),
                'f' => out.push(0x0c),
                's' => out.push(b' '),
                '0' => out.push(0),
                other => out.push(other as u8),
            },
            other => out.extend_from_slice(other.to_string().as_bytes()),
        }
    }
    out
}

fn terminfo_capability(source: &str, name: &str) -> Vec<u8> {
    let needle = format!("{name}=");
    for entry in source.split(',') {
        let entry = entry.trim();
        // Capabilities may start a line after leading whitespace.
        for line_entry in entry.lines() {
            let line_entry = line_entry.trim();
            if let Some(value) = line_entry.strip_prefix(&needle) {
                return unescape_terminfo(value.replace("\\\n", "").trim_end());
            }
        }
    }
    panic!("missing {name} in vexterm.info");
}

#[test]
fn keyboard_modifier_matrix_encodes_cursor_and_function_keys() {
    use ModifiersState as M;
    let cases = [
        (M::empty(), 1u8, false),
        (M::SHIFT, 2, true),
        (M::ALT, 3, true),
        (M::CONTROL, 5, true),
        (M::SHIFT | M::ALT, 4, true),
        (M::SHIFT | M::CONTROL, 6, true),
        (M::ALT | M::CONTROL, 7, true),
        (M::SHIFT | M::ALT | M::CONTROL, 8, true),
    ];
    for (mods, param, modified) in cases {
        for (key, letter) in [
            (NamedKey::ArrowUp, 'A'),
            (NamedKey::ArrowDown, 'B'),
            (NamedKey::ArrowRight, 'C'),
            (NamedKey::ArrowLeft, 'D'),
            (NamedKey::Home, 'H'),
            (NamedKey::End, 'F'),
        ] {
            for app in [false, true] {
                let got = named_key_bytes(key, mods, app).unwrap();
                let want = if modified {
                    format!("\x1b[1;{param}{letter}").into_bytes()
                } else if app {
                    format!("\x1bO{letter}").into_bytes()
                } else if key == NamedKey::End {
                    b"\x1b[4~".to_vec()
                } else {
                    format!("\x1b[{letter}").into_bytes()
                };
                assert_eq!(got, want, "{key:?} {mods:?} app={app}");
            }
        }
        for (key, number) in [(NamedKey::Insert, 2u8), (NamedKey::Delete, 3)] {
            let got = named_key_bytes(key, mods, true).unwrap();
            let want = if modified {
                format!("\x1b[{number};{param}~").into_bytes()
            } else {
                format!("\x1b[{number}~").into_bytes()
            };
            assert_eq!(got, want, "{key:?} {mods:?}");
        }
        for (key, unit) in [
            (NamedKey::F1, 'P'),
            (NamedKey::F2, 'Q'),
            (NamedKey::F3, 'R'),
            (NamedKey::F4, 'S'),
        ] {
            let got = named_key_bytes(key, mods, true).unwrap();
            let want = if modified {
                format!("\x1b[1;{param}{unit}").into_bytes()
            } else {
                format!("\x1bO{unit}").into_bytes()
            };
            assert_eq!(got, want, "{key:?} {mods:?}");
        }
        for (key, number) in [
            (NamedKey::PageUp, 5u8),
            (NamedKey::PageDown, 6),
            (NamedKey::F5, 15),
            (NamedKey::F6, 17),
            (NamedKey::F7, 18),
            (NamedKey::F8, 19),
            (NamedKey::F9, 20),
            (NamedKey::F10, 21),
            (NamedKey::F11, 23),
            (NamedKey::F12, 24),
        ] {
            let got = named_key_bytes(key, mods, true).unwrap();
            let want = if modified {
                format!("\x1b[{number};{param}~").into_bytes()
            } else {
                format!("\x1b[{number}~").into_bytes()
            };
            assert_eq!(got, want, "{key:?} {mods:?}");
        }
    }
    for key in [
        NamedKey::F13,
        NamedKey::F14,
        NamedKey::F15,
        NamedKey::F16,
        NamedKey::F17,
        NamedKey::F18,
        NamedKey::F19,
        NamedKey::F20,
        NamedKey::F21,
        NamedKey::F22,
        NamedKey::F23,
        NamedKey::F24,
    ] {
        assert!(named_key_bytes(key, ModifiersState::empty(), false).is_some());
    }
}

#[test]
fn key_bytes_for_covers_text_control_alt_and_editing_keys() {
    use ModifiersState as M;
    let none = M::empty();
    let key = |logical: &Key, text: Option<&str>, mods: M, app: bool| {
        key_bytes_for(logical, text, mods, app)
    };
    assert_eq!(
        key(&Key::Character("a".into()), Some("a"), none, false).unwrap(),
        b"a"
    );
    assert_eq!(
        key(&Key::Character("A".into()), Some("A"), M::SHIFT, false).unwrap(),
        b"A"
    );
    assert_eq!(
        key(&Key::Character("界".into()), Some("界"), none, false).unwrap(),
        "界".as_bytes()
    );
    assert_eq!(
        key(&Key::Character("a".into()), None, M::CONTROL, false).unwrap(),
        vec![0x01]
    );
    assert_eq!(
        key(
            &Key::Character("A".into()),
            None,
            M::CONTROL | M::SHIFT,
            false
        )
        .unwrap(),
        vec![0x01]
    );
    assert_eq!(
        key(&Key::Character("@".into()), None, M::CONTROL, false).unwrap(),
        vec![0x00]
    );
    assert_eq!(
        key(&Key::Character(" ".into()), None, M::CONTROL, false).unwrap(),
        vec![0x00]
    );
    assert_eq!(
        key(&Key::Character("[".into()), None, M::CONTROL, false).unwrap(),
        vec![0x1b]
    );
    assert_eq!(
        key(&Key::Character("\\".into()), None, M::CONTROL, false).unwrap(),
        vec![0x1c]
    );
    assert_eq!(
        key(&Key::Character("]".into()), None, M::CONTROL, false).unwrap(),
        vec![0x1d]
    );
    assert_eq!(
        key(&Key::Character("^".into()), None, M::CONTROL, false).unwrap(),
        vec![0x1e]
    );
    assert_eq!(
        key(&Key::Character("_".into()), None, M::CONTROL, false).unwrap(),
        vec![0x1f]
    );
    assert_eq!(
        key(&Key::Character("?".into()), None, M::CONTROL, false).unwrap(),
        vec![0x7f]
    );
    assert_eq!(
        key(&Key::Character("1".into()), None, M::CONTROL, false),
        None
    );
    // Alt is an ESC prefix for ordinary text (and editing keys).
    assert_eq!(
        key(&Key::Character("a".into()), Some("a"), M::ALT, false).unwrap(),
        b"\x1ba"
    );
    assert_eq!(
        key(
            &Key::Character("a".into()),
            Some("a"),
            M::ALT | M::CONTROL,
            false
        )
        .unwrap(),
        b"\x1b\x01"
    );
    assert_eq!(
        key(&Key::Character("a".into()), Some("a"), M::SUPER, false).unwrap(),
        b"a"
    );
    assert_eq!(
        key(
            &Key::Character("a".into()),
            None,
            M::CONTROL | M::ALT,
            false
        )
        .unwrap(),
        b"\x1b\x01"
    );
    // Editing keys.
    assert_eq!(
        key(&Key::Named(NamedKey::Enter), Some("\r"), none, false).unwrap(),
        b"\r"
    );
    assert_eq!(
        key(&Key::Named(NamedKey::Enter), Some("\r"), M::ALT, false).unwrap(),
        b"\x1b\r"
    );
    assert_eq!(
        key(&Key::Named(NamedKey::Backspace), None, none, false).unwrap(),
        vec![0x7f]
    );
    assert_eq!(
        key(&Key::Named(NamedKey::Backspace), None, M::CONTROL, false).unwrap(),
        vec![0x08]
    );
    assert_eq!(
        key(&Key::Named(NamedKey::Backspace), None, M::ALT, false).unwrap(),
        vec![0x1b, 0x7f]
    );
    assert_eq!(
        key(&Key::Named(NamedKey::Tab), None, none, false).unwrap(),
        b"\t"
    );
    assert_eq!(
        key(&Key::Named(NamedKey::Tab), None, M::SHIFT, false).unwrap(),
        b"\x1b[Z"
    );
    assert_eq!(
        key(&Key::Named(NamedKey::Escape), None, none, false).unwrap(),
        vec![0x1b]
    );
    // Delete carries Alt in its CSI parameter; it must not gain a second ESC.
    assert_eq!(
        key(&Key::Named(NamedKey::Delete), None, M::ALT, false).unwrap(),
        b"\x1b[3;3~"
    );
    assert_eq!(
        key(
            &Key::Named(NamedKey::Delete),
            None,
            M::ALT | M::SHIFT,
            false
        )
        .unwrap(),
        b"\x1b[3;4~"
    );
}

#[test]
fn mouse_modifier_bits_and_focus_reports_match_xterm_protocols() {
    use ModifiersState as M;
    assert_eq!(mouse_modifier_bits(M::empty()), 0);
    assert_eq!(mouse_modifier_bits(M::SHIFT), 4);
    assert_eq!(mouse_modifier_bits(M::ALT), 8);
    assert_eq!(mouse_modifier_bits(M::CONTROL), 16);
    assert_eq!(mouse_modifier_bits(M::SHIFT | M::ALT | M::CONTROL), 28);
    assert_eq!(mouse_modifier_bits(M::SUPER), 0);
    assert_eq!(focus_report(true), b"\x1b[I");
    assert_eq!(focus_report(false), b"\x1b[O");
}

#[test]
fn terminfo_input_capabilities_match_app_key_encoding() {
    let info = include_str!("../../vexterm.info");
    let app = |named| named_key_bytes(named, ModifiersState::empty(), true).unwrap();
    // smkx enables DECCKM, so terminfo key capabilities describe application
    // cursor mode.
    for (cap, named) in [
        ("kcub1", NamedKey::ArrowLeft),
        ("kcud1", NamedKey::ArrowDown),
        ("kcuf1", NamedKey::ArrowRight),
        ("kcuu1", NamedKey::ArrowUp),
        ("khome", NamedKey::Home),
        ("kend", NamedKey::End),
        ("kdch1", NamedKey::Delete),
        ("kich1", NamedKey::Insert),
        ("knp", NamedKey::PageDown),
        ("kpp", NamedKey::PageUp),
        ("kf1", NamedKey::F1),
        ("kf2", NamedKey::F2),
        ("kf3", NamedKey::F3),
        ("kf4", NamedKey::F4),
        ("kf5", NamedKey::F5),
        ("kf6", NamedKey::F6),
        ("kf7", NamedKey::F7),
        ("kf8", NamedKey::F8),
        ("kf9", NamedKey::F9),
        ("kf10", NamedKey::F10),
        ("kf11", NamedKey::F11),
        ("kf12", NamedKey::F12),
        ("kf13", NamedKey::F13),
        ("kf14", NamedKey::F14),
        ("kf15", NamedKey::F15),
        ("kf16", NamedKey::F16),
        ("kf17", NamedKey::F17),
        ("kf18", NamedKey::F18),
        ("kf19", NamedKey::F19),
        ("kf20", NamedKey::F20),
        ("kf21", NamedKey::F21),
        ("kf22", NamedKey::F22),
        ("kf23", NamedKey::F23),
        ("kf24", NamedKey::F24),
    ] {
        assert_eq!(terminfo_capability(info, cap), app(named), "{cap}");
    }
    assert_eq!(terminfo_capability(info, "kbs"), vec![0x7f]);
    assert_eq!(
        key_bytes_for(
            &Key::Named(NamedKey::Backspace),
            None,
            ModifiersState::empty(),
            false
        )
        .unwrap(),
        vec![0x7f]
    );
    assert_eq!(terminfo_capability(info, "kcbt"), b"\x1b[Z");
    assert_eq!(
        key_bytes_for(
            &Key::Named(NamedKey::Tab),
            None,
            ModifiersState::SHIFT,
            false
        )
        .unwrap(),
        b"\x1b[Z"
    );
}

#[test]
fn desired_window_size_preserves_grid_and_scales_with_renderer() {
    // Scale 1: 80x24 grid, cells 10x20, total border 30 (border_px 15).
    let size = desired_window_size_for(80, 24, 10, 20, 30);
    assert_eq!(size, PhysicalSize::new(830, 510));
    // A HiDPI scale change keeps the grid but doubles the cell metrics and
    // border, so the requested physical window size doubles too.
    let scaled = desired_window_size_for(80, 24, 20, 40, 60);
    assert_eq!(scaled, PhysicalSize::new(1660, 1020));
    // Saturating guards: degenerate metrics never panic.
    assert_eq!(
        desired_window_size_for(usize::MAX, usize::MAX, usize::MAX, usize::MAX, usize::MAX),
        PhysicalSize::new(u32::MAX, u32::MAX)
    );
}

#[test]
fn clamp_utf8_prefix_truncates_at_char_boundary() {
    // 2-byte chars: 4096 bytes = 2048 chars; a 5000-byte string clamps.
    let mut text = "é".repeat(2500);
    assert_eq!(text.len(), 5000);
    clamp_utf8_prefix(&mut text, 4096);
    assert_eq!(text.len(), 4096);
    assert!(text.is_char_boundary(text.len()));
    // Already within the limit is untouched.
    let mut small = "hello".to_owned();
    clamp_utf8_prefix(&mut small, 4096);
    assert_eq!(small, "hello");
}

#[test]
fn pty_pixel_size_follows_cell_metrics_at_the_current_scale() {
    // Scale 1: 80x24 grid, cells 10x20.
    assert_eq!(pty_pixel_size_for(80, 24, 10, 20), (800, 480));
    // A HiDPI scale change keeps the grid but doubles the cell metrics,
    // so the PTY pixel dimensions double.
    assert_eq!(pty_pixel_size_for(80, 24, 20, 40), (1600, 960));
}

#[test]
#[cfg(unix)]
fn printer_append_stops_at_the_file_size_cap() {
    // DEC printer output is child-controlled: the spool file must not grow
    // without bound even though each in-memory drain is capped.
    let path = unique_printer_test_path("cap");
    let _ = std::fs::remove_file(&path);
    {
        let file = open_printer_file(&path).expect("create printer file");
        let written =
            append_printer_output_with_cap(&file, "0123456789", 12).expect("append under cap");
        assert_eq!(written, 10);
        let written = append_printer_output_with_cap(&file, "hello", 12).expect("append at cap");
        assert_eq!(written, 2, "only the room left under the cap is written");
        let written = append_printer_output_with_cap(&file, "more", 12).expect("append past cap");
        assert_eq!(written, 0, "a full printer file accepts nothing");
    }
    assert_eq!(std::fs::read(&path).expect("read"), b"0123456789he");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn printer_path_ignores_relative_xdg_runtime_dir() {
    // A relative XDG_RUNTIME_DIR would spool screen text into the launch
    // cwd; only absolute values are honored.
    assert_eq!(
        printer_file_path_from(None, Some("relative/run".into())),
        std::path::PathBuf::from("/tmp/vexterm-printer.log")
    );
    assert_eq!(
        printer_file_path_from(None, Some("/run/user/1000".into())),
        std::path::PathBuf::from("/run/user/1000/vexterm-printer.log")
    );
    assert_eq!(
        printer_file_path_from(
            Some("/tmp/custom.log".into()),
            Some("/run/user/1000".into())
        ),
        std::path::PathBuf::from("/tmp/custom.log")
    );
    assert_eq!(
        printer_file_path_from(None, None),
        std::path::PathBuf::from("/tmp/vexterm-printer.log")
    );
}

#[test]
#[cfg(unix)]
fn session_log_file_is_private_truncating_and_refuses_symlinks() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let path = unique_printer_test_path("session-log");
    let _ = std::fs::remove_file(&path);
    {
        let mut file = open_private_log_file(&path).expect("create session log");
        assert_eq!(
            file.metadata().expect("metadata").permissions().mode() & 0o077,
            0,
            "session log must be private"
        );
        file.write_all(b"first\n").expect("write log");
    }
    // Reopening truncates like st's -o log.
    {
        let mut file = open_private_log_file(&path).expect("reopen session log");
        file.write_all(b"x").expect("rewrite log");
    }
    assert_eq!(std::fs::read(&path).expect("read"), b"x");

    // A pre-planted symlink is refused and its target left untouched.
    let target = unique_printer_test_path("session-log-target");
    let link = unique_printer_test_path("session-log-link");
    let _ = std::fs::remove_file(&target);
    let _ = std::fs::remove_file(&link);
    std::fs::write(&target, b"victim").expect("write target");
    #[cfg(target_os = "linux")]
    {
        std::os::unix::fs::symlink(&target, &link).expect("create symlink");
        let error = open_private_log_file(&link).expect_err("must refuse symlink");
        assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(std::fs::read(&target).expect("target intact"), b"victim");
        let _ = std::fs::remove_file(&link);
    }
    let _ = std::fs::remove_file(&target);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn paste_payload_streaming_sanitize_bounds_large_input() {
    // A multi-megabyte clipboard selection sanitizes+truncates in one pass
    // without materializing a second full copy: output is exactly the cap.
    let mut text = "\x1b[201~".repeat(1024); // escape-injection attempts
    text.push_str(&"a".repeat(16 * 1024 * 1024));
    let (payload, truncated) = bounded_paste_payload(&text, false);
    assert!(truncated);
    assert_eq!(payload.len(), config::MAX_PASTE_BYTES);
    assert!(!payload.contains(&0x1b), "no ESC may survive sanitization");
}

#[test]
fn search_step_index_wraps_in_both_directions() {
    assert_eq!(search_step_index(None, 0, true), None);
    assert_eq!(search_step_index(Some(0), 0, false), None);
    assert_eq!(search_step_index(Some(0), 3, true), Some(1));
    assert_eq!(search_step_index(Some(2), 3, true), Some(0));
    assert_eq!(search_step_index(Some(0), 3, false), Some(2));
    assert_eq!(search_step_index(Some(2), 3, false), Some(1));
    assert_eq!(search_step_index(None, 3, true), Some(0));
    assert_eq!(search_step_index(None, 3, false), Some(2));
    assert_eq!(search_step_index(Some(99), 3, true), Some(0));
}

#[test]
fn cursor_style_names_map_to_terminal_shapes() {
    assert_eq!(
        cursor_shape_from_name("block"),
        crate::terminal::CursorShape::Block
    );
    assert_eq!(
        cursor_shape_from_name("Underline"),
        crate::terminal::CursorShape::Underline
    );
    assert_eq!(
        cursor_shape_from_name("bar"),
        crate::terminal::CursorShape::Bar
    );
    assert_eq!(
        cursor_shape_from_name("bogus"),
        crate::terminal::CursorShape::Block
    );
}

#[test]
fn a_click_without_drag_selects_nothing() {
    use super::input::drag_selects;
    // Motion inside the pressed cell is still a click.
    assert!(!drag_selects(false, (4, 2), (4, 2)));
    assert!(drag_selects(false, (4, 2), (5, 2)));
    assert!(drag_selects(false, (4, 2), (4, 3)));
    // Once a selection exists, dragging back to the start keeps it.
    assert!(drag_selects(true, (4, 2), (4, 2)));
}
