//! Runs the built binary to check the exit codes the README documents.
//! These cases fail before any network call, so they need no API key.

use std::process::Command;

fn exit_code(args: &[&str]) -> i32 {
    let dir = std::env::temp_dir();
    Command::new(env!("CARGO_BIN_EXE_jev-review"))
        .args(args)
        .current_dir(&dir)
        .env("JEV_API_KEY", "test-key-not-used")
        .output()
        .expect("binary runs")
        .status
        .code()
        .expect("exited with a code")
}

#[test]
fn usage_errors_exit_2() {
    assert_eq!(exit_code(&[]), 2, "no file");
    assert_eq!(exit_code(&["--no-such-flag"]), 2, "unknown flag");
    assert_eq!(exit_code(&["jev-review-missing-file.md"]), 2, "missing file");
    assert_eq!(exit_code(&["a.md", "--runs", "0"]), 2, "runs below 1");
    assert_eq!(exit_code(&["resume"]), 2, "resume: no file");
    assert_eq!(exit_code(&["resume", "jev-review-missing.pdf"]), 2, "resume: missing file");
    assert_eq!(exit_code(&["resume", "a.md", "--runs", "0"]), 2, "resume: runs below 1");
}
