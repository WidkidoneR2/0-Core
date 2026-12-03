//! INT-382. Finding 49: unknown args, including --version, must not run
//! Status; Status must not panic when the database is absent.

use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn scratch_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "int382-insightd-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_zero-insightd"))
        .args(args)
        .env("HOME", home)
        .env("ZERO_STATE_DIR", home.join("state"))
        .env_remove("ZERO_STATE_DB")
        .output()
        .expect("spawn zero-insightd")
}

fn text(o: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn int382_version_flag_is_not_status() {
    let home = scratch_home();
    let o = run(&home, &["--version"]);
    let _ = std::fs::remove_dir_all(&home);
    let body = text(&o);
    assert!(
        o.status.success(),
        "exit {:?}, output {body}",
        o.status.code()
    );
    assert!(
        body.contains("0.1.1") || body.to_lowercase().contains("insightd"),
        "version text missing: {body}"
    );
    assert!(
        !body.contains("pending insights") && !body.contains("events observed"),
        "Status ran: {body}"
    );
}

#[test]
fn int382_unknown_arg_is_not_status() {
    let home = scratch_home();
    let o = run(&home, &["nosuch"]);
    let _ = std::fs::remove_dir_all(&home);
    let body = text(&o);
    assert_ne!(
        o.status.code(),
        Some(0),
        "unknown args must not exit 0: {body}"
    );
    assert_ne!(
        o.status.code(),
        Some(101),
        "unknown args must not panic: {body}"
    );
    assert!(
        !body.contains("pending insights") && !body.contains("events observed"),
        "Status ran: {body}"
    );
}

#[test]
fn int382_status_without_a_db_does_not_panic() {
    let home = scratch_home();
    let o = run(&home, &["status"]);
    let _ = std::fs::remove_dir_all(&home);
    let body = text(&o);
    assert_ne!(
        o.status.code(),
        Some(101),
        "Status must not panic without a db: {body}"
    );
    assert_ne!(
        o.status.code(),
        Some(0),
        "Status without a db is not success: {body}"
    );
    assert!(
        !body.contains("db error") || o.status.code() != Some(101),
        "expect was a panic: {body}"
    );
}

/// Guard: the known subcommands still have names in the binary help or source.
#[test]
fn int382_known_commands_are_still_named() {
    let src = include_str!("../src/main.rs");
    for name in ["start", "insights", "log", "Status"] {
        assert!(src.contains(name), "missing {name}");
    }
}
