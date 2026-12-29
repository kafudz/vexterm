//! Configuration fault injection: invalid input must produce an error and
//! never a partially applied or panicking load. A failed load leaves the
//! caller's previous configuration untouched because `load_from` returns a
//! fresh value or an error, never mutating shared state.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use vexterm::config_file::{load_from, parse_config};

fn dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vexterm-cfg-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn write(path: &std::path::Path, text: &[u8]) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

const GOOD: &str = "[terminal]\nscrollback = 500\n";

#[test]
fn malformed_toml_is_rejected() {
    for text in [
        "[terminal\n",
        "= 1",
        "[terminal]\nscrollback = \"many\"\n",
        "\u{0}\u{1}",
        "[[[[",
    ] {
        assert!(parse_config(text).is_err(), "{text:?}");
    }
}

#[test]
fn every_truncation_of_a_valid_file_loads_or_fails_cleanly() {
    let full = "version = 1\n[terminal]\nscrollback = 500\ncursor_style = \"bar\"\n[colors]\nforeground = \"#aabbcc\"\n";
    for len in 0..=full.len() {
        // Must never panic; a prefix is either valid or a clean error.
        let _ = parse_config(&full[..len]);
    }
    assert!(parse_config(full).is_ok());
}

#[test]
fn invalid_utf8_and_binary_files_are_errors() {
    let d = dir("binary");
    let path = d.join("config.toml");
    write(&path, &[0xff, 0xfe, 0x00, 0x80, b'[', 0xc3]);
    assert!(load_from(&path).is_err());
}

#[test]
fn directory_or_unreadable_path_is_not_a_config() {
    let d = dir("notfile");
    assert!(load_from(&d).is_err());
}

#[test]
fn missing_file_yields_defaults_without_error() {
    let d = dir("missing");
    assert!(load_from(&d.join("absent.toml")).is_ok());
}

#[test]
fn permission_denied_directory_is_an_error_not_a_panic() {
    if rustix::process::geteuid().is_root() {
        return; // root bypasses directory permissions
    }
    let d = dir("denied");
    let sub = d.join("locked");
    std::fs::create_dir(&sub).unwrap();
    write(&sub.join("config.toml"), GOOD.as_bytes());
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = load_from(&sub.join("config.toml"));
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_err());
}

#[test]
fn replacement_during_reload_never_yields_a_mixed_config() {
    // A writer atomically swaps between a valid and an invalid file while
    // readers load continuously: every load is entirely one or the other.
    let d = dir("swap");
    let path = d.join("config.toml");
    write(&path, GOOD.as_bytes());
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let (d, path, stop) = (d.clone(), path.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut flip = false;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let tmp = d.join("tmp.toml");
                let body: &[u8] = if flip {
                    b"[terminal\nbroken"
                } else {
                    GOOD.as_bytes()
                };
                write(&tmp, body);
                std::fs::rename(&tmp, &path).unwrap();
                flip = !flip;
            }
        })
    };
    for _ in 0..2000 {
        if let Ok(loaded) = load_from(&path) {
            assert_eq!(loaded.config.terminal.scrollback, 500);
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writer.join().unwrap();
}

#[test]
fn invalid_values_and_future_versions_are_rejected_whole() {
    for text in [
        "version = 999\n",
        "[terminal]\nscrollback = 99999999999\n",
        "[colors]\nforeground = \"not-a-color\"\n",
        "[terminal]\nshell = \"\"\n",
        "[font]\nsize = -3.0\n",
    ] {
        assert!(parse_config(text).is_err(), "{text:?}");
    }
}
