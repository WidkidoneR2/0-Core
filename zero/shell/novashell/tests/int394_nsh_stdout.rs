//! INT-394: nsh -c keeps chain marks off stdout.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

struct Ran {
    stdout: String,
    stderr: String,
}

fn run(line: &str) -> Ran {
    static N: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    let mut root = PathBuf::new();
    for _ in 0..100 {
        let n = N.fetch_add(1, Ordering::Relaxed);
        root = std::env::temp_dir().join(format!("nsh-394-{}-{}-{}", std::process::id(), nanos, n));
        if builder.create(&root).is_ok() {
            break;
        }
    }
    for name in ["home", "state", "xdg-state", "cache"] {
        builder.create(root.join(name)).expect("scratch part");
    }
    let home = root.join("home");
    let state = root.join("state");
    let out = Command::new(env!("CARGO_BIN_EXE_nsh"))
        .env_clear()
        .env("HOME", &home)
        .env("ZERO_STATE_DIR", &state)
        .env("ZERO_STATE_DB", state.join("state.db"))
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
fn int394_f0105_three_commands_keep_stdout_clean() {
    let ran = run("echo a; echo b; echo c");
    assert_eq!(
        ran.stdout, "a\nb\nc\n",
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    assert!(ran.stderr.contains("[1/3]"), "{}", ran.stderr);
    assert!(ran.stderr.contains("[3/3]"), "{}", ran.stderr);
}

#[test]
fn int394_f0105_a_skipped_part_is_marked_on_stderr() {
    let ran = run("false && echo x; echo y");
    assert_eq!(
        ran.stdout, "y\n",
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    assert!(ran.stderr.contains("skipped"), "{}", ran.stderr);
    assert!(!ran.stdout.contains("skipped"), "{}", ran.stdout);
}

#[test]
fn int394_f0105_the_summary_line_stays_on_stderr() {
    let ran = run("echo a; echo b; echo c; echo d");
    assert!(ran.stderr.contains("4 commands"), "{}", ran.stderr);
    assert!(!ran.stdout.contains("4 commands"), "{}", ran.stdout);
}
