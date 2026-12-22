//! Shared plumbing for the `hanabi-engine` integration tests.
#![allow(dead_code, reason = "each test binary uses a different subset")]

use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

/// A command running the built `hanabi-engine` binary.
pub(crate) fn engine() -> Command {
    Command::new(env!("CARGO_BIN_EXE_hanabi-engine"))
}

/// A path relative to the `hanabi-cli` crate directory.
pub(crate) fn crate_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// The active expert fixture `game-{seed}.json`.
pub(crate) fn expert_fixture(seed: &str) -> PathBuf {
    crate_path(&format!(
        "../hanabi-protocol/tests/fixtures/game-{seed}.json"
    ))
}

/// Asserts that the engine exited successfully, showing its stderr otherwise.
pub(crate) fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Runs `command`, asserts success, and returns its stdout.
pub(crate) fn run_ok(command: &mut Command) -> String {
    let output = command.output().expect("the engine binary runs");
    assert_success(&output);
    String::from_utf8(output.stdout).expect("the engine writes UTF-8")
}

/// Runs `command` with `input` on stdin and returns its output.
pub(crate) fn run_with_stdin(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the engine binary runs");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input.as_bytes())
        .expect("the engine reads its input");
    child.wait_with_output().expect("the engine exits")
}

/// Asserts that the engine failed without printing anything to stdout.
pub(crate) fn assert_fails_silently(output: &Output) {
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
}

/// A file in the sibling `hanabi-live` checkout's client test data, or `None`
/// (with a note on stderr) when that checkout is absent.
pub(crate) fn hanabi_live_test_data(name: &str) -> Option<PathBuf> {
    let path = crate_path("../../../hanabi-live/packages/client/test_data").join(name);
    if path.exists() {
        Some(path)
    } else {
        eprintln!(
            "skipping: sibling hanabi-live checkout not found at {}",
            path.display()
        );
        None
    }
}

/// A temporary file removed when dropped, even if the test panics.
pub(crate) struct TempFile(pub(crate) PathBuf);

impl TempFile {
    pub(crate) fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("{name}-{}.json", std::process::id())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
