use std::{
    io::Write,
    process::{Command, Stdio},
};

/// Answering "n" to the "Initialize a new repository here?" prompt: the TUI
/// never started, so nothing may be "restored". Leaving the alternate screen
/// there moves the cursor back onto the splash and later output overwrites it.
#[test]
fn declining_git_init_leaves_the_splash_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_gitoui"))
        .args(["--no-update-check", "--graph-renderer", "kitty"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_CACHE_HOME", dir.path())
        .env("GIT_CEILING_DIRECTORIES", dir.path())
        .env_remove("GITOUI_CONFIG_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"n\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        stdout.contains("Initialize a new repository here?"),
        "{stdout:?}"
    );
    assert!(!stdout.contains("\x1b[?1049l"), "{stdout:?}");
    assert!(!stderr.contains("Error:"), "{stderr:?}");
    assert_eq!(out.status.code(), Some(1));
}
