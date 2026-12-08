//! A skipped part of a chain is marked, including a chain of two parts.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Ran {
    stdout: String,
    stderr: String,
}

fn scratch_root() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    scratch_root_at(nanos)
}

fn scratch_root_at(nanos: u128) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    for _ in 0..100 {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "nsh-chain-{}-{}-{}",
            std::process::id(),
            nanos,
            n
        ));
        match builder.create(&root) {
            Ok(()) => {
                for name in ["home", "state", "xdg-state", "cache"] {
                    builder.create(root.join(name)).expect("scratch part");
                }
                return root;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("scratch root: {e}"),
        }
    }
    panic!("scratch root");
}

fn run(line: &str) -> Ran {
    let root = scratch_root();
    let home = root.join("home");
    let state = root.join("state");
    let db = state.join("state.db");
    let out = Command::new(env!("CARGO_BIN_EXE_nsh"))
        .env_clear()
        .env("HOME", &home)
        .env("ZERO_STATE_DIR", &state)
        .env("ZERO_STATE_DB", &db)
        .env("XDG_STATE_HOME", root.join("xdg-state"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("PATH", "/usr/bin:/bin")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .args(["-c", line])
        .output()
        .expect("nsh");
    let _ = std::fs::remove_dir_all(&root);
    Ran {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[test]
fn a_two_part_and_chain_marks_the_skipped_part() {
    let ran = run("false && echo hi");
    assert!(
        ran.stdout.contains("[2/2] skipped"),
        "stdout {:?}\nstderr {:?}",
        ran.stdout,
        ran.stderr
    );
}

#[test]
fn a_two_part_and_chain_that_runs_prints_only_the_command() {
    let ran = run("true && echo hi");
    assert_eq!(ran.stdout, "hi\n", "stderr {:?}", ran.stderr);
}

#[test]
fn a_single_command_prints_no_chain_mark() {
    let ran = run("echo solo");
    assert_eq!(ran.stdout, "solo\n", "stderr {:?}", ran.stderr);
    assert!(!ran.stdout.contains("[1/1]"));
    assert!(!ran.stderr.contains("[1/1]"));
}

#[test]
fn a_three_part_chain_marks_the_skipped_tail() {
    let ran = run("true && false && echo x");
    assert!(
        ran.stdout.contains("[3/3] skipped"),
        "stdout {:?}",
        ran.stdout
    );
    assert!(
        !ran.stdout.contains("[2/2] skipped"),
        "stdout {:?}",
        ran.stdout
    );
}

#[test]
fn an_or_chain_that_runs_is_not_marked_skipped() {
    let ran = run("false || echo a");
    assert!(ran.stdout.contains("a"), "stdout {:?}", ran.stdout);
    assert!(!ran.stdout.contains("skipped"), "stdout {:?}", ran.stdout);
}

#[test]
fn int392_f0202_same_clock_twice_gives_two_roots() {
    let a = scratch_root_at(7);
    let b = scratch_root_at(7);
    assert_ne!(a, b);
    assert!(a.exists() && b.exists());
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}
