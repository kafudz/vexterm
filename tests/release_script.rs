//! Regression tests for `scripts/release.sh` local conveniences.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

struct TempDir {
    path: std::path::PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("vexterm-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_file(path: &Path, contents: &str, mode: u32) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write file");
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod file");
}

fn run(command: &mut Command) -> bool {
    match command.status() {
        Ok(status) => status.success(),
        Err(_) => false,
    }
}

#[test]
fn release_install_bin_honors_external_cargo_target_dir() {
    if which("git").is_none() || which("bash").is_none() {
        return;
    }

    let temp = TempDir::new("release-script");
    let repo = temp.path.join("repo");
    fs::create_dir_all(repo.join("scripts")).expect("create repo");
    fs::create_dir_all(repo.join("packaging/git")).expect("create packaging dir");
    write_file(
        &repo.join("Cargo.toml"),
        "[package]\nname = \"vexterm\"\nversion = \"0.1.0\"\n",
        0o644,
    );
    write_file(&repo.join("Cargo.lock"), "", 0o644);
    write_file(
        &repo.join("CHANGELOG.md"),
        "## Unreleased\n\n- test\n",
        0o644,
    );
    write_file(
        &repo.join("packaging/git/PKGBUILD"),
        "pkgver=0.1.0\n",
        0o644,
    );
    let script_source = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/release.sh");
    fs::copy(&script_source, repo.join("scripts/release.sh")).expect("copy release script");
    fs::set_permissions(
        repo.join("scripts/release.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .expect("chmod script");

    let fakebin = temp.path.join("fakebin");
    write_file(
        &fakebin.join("cargo"),
        r#"#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
  update) exit 0 ;;
  build)
    dir="${CARGO_TARGET_DIR:?}/release"
    mkdir -p "$dir"
    printf '%s\n' '#!/usr/bin/env bash' 'echo "vexterm 0.1.1"' > "$dir/vexterm"
    chmod +x "$dir/vexterm"
    ;;
  *) echo "unexpected cargo invocation: $*" >&2; exit 1 ;;
esac
"#,
        0o755,
    );

    let git_env = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ];
    let mut init = Command::new("git");
    init.args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .envs(git_env);
    if !run(&mut init) {
        return;
    }
    for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com")] {
        let mut config = Command::new("git");
        config
            .args(["config", key, value])
            .current_dir(&repo)
            .envs(git_env);
        assert!(run(&mut config), "git config {key}");
    }
    for args in [
        vec!["add", "-A"],
        vec!["commit", "-q", "-m", "initial"],
        vec!["tag", "-a", "v0.1.0", "-m", "initial"],
    ] {
        let mut command = Command::new("git");
        command.args(&args).current_dir(&repo).envs(git_env);
        assert!(run(&mut command), "git {args:?}");
    }

    let target_dir = temp.path.join("external-target");
    let install_bin = temp.path.join("bin/vexterm");
    let path = format!(
        "{}:{}",
        fakebin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut release = Command::new("bash");
    release
        .arg(repo.join("scripts/release.sh"))
        .args(["--skip-tests", "--no-push", "--install-bin"])
        .arg(&install_bin)
        .current_dir(&repo)
        .env("PATH", path)
        .env("CARGO_TARGET_DIR", &target_dir)
        .envs(git_env);
    let output = release.output().expect("run release script");
    assert!(
        output.status.success(),
        "release failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let version = Command::new(&install_bin)
        .arg("--version")
        .output()
        .expect("run installed binary");
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        "vexterm 0.1.1"
    );
}

fn which(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}
