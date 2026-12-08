//! INT-390: stderr follows stdout, a missing command exits 127, and a brace
//! group that contains if/fi runs. The shell is the built nsh, via -c.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Ran {
    stdout: String,
    stderr: String,
    code: i32,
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
            "nsh-390-{}-{}-{}",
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
        code: out.status.code().unwrap_or(-1),
    }
}

#[test]
fn int390_f0036_stderr_dup_on_first_pipeline_stage() {
    let ran = run("sh -c 'echo err 1>&2; echo out' 2>&1 | wc -l");
    assert_eq!(
        ran.stdout.trim(),
        "2",
        "stdout {:?}\nstderr {:?}",
        ran.stdout,
        ran.stderr
    );
    assert!(
        ran.stderr.trim().is_empty(),
        "stderr should be empty, got {:?}",
        ran.stderr
    );
}

#[test]
fn int390_f0036_single_command_middle_stage_and_last_stage() {
    let one = run("sh -c 'echo err 1>&2; echo out' 2>&1");
    assert!(
        one.stdout.contains("err") && one.stdout.contains("out"),
        "both words belong on stdout: {:?}\nstderr {:?}",
        one.stdout,
        one.stderr
    );
    assert!(
        one.stderr.trim().is_empty(),
        "stderr should be empty, got {:?}",
        one.stderr
    );

    let mid = run("sh -c 'echo err 1>&2; echo out' 2>&1 | cat | wc -l");
    assert_eq!(mid.stdout.trim(), "2", "stdout {:?}", mid.stdout);
    assert!(mid.stderr.trim().is_empty(), "stderr {:?}", mid.stderr);

    let last = run("echo hi | sh -c 'echo e 1>&2' 2>&1");
    assert!(
        last.stdout.contains('e'),
        "last stage 2>&1 should put e on stdout: {:?}\nstderr {:?}",
        last.stdout,
        last.stderr
    );
    assert!(last.stderr.trim().is_empty(), "stderr {:?}", last.stderr);

    let swapped = run("sh -c 'echo err 1>&2' 2>&1 > /dev/null");
    assert!(
        swapped.stdout.contains("err"),
        "2>&1 before > keeps err on the original stdout: {:?}\nstderr {:?}",
        swapped.stdout,
        swapped.stderr
    );
    assert!(
        swapped.stderr.trim().is_empty(),
        "stderr {:?}",
        swapped.stderr
    );

    let stay = run("sh -c 'echo err 1>&2' > /dev/null");
    assert!(
        stay.stderr.contains("err"),
        "without 2>&1, err stays on stderr: stdout {:?} stderr {:?}",
        stay.stdout,
        stay.stderr
    );
}

#[test]
fn int390_f0038_not_found_exits_127() {
    let ran = run("nosuch_zz");
    assert_eq!(
        ran.code, 127,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    assert!(
        ran.stdout.contains("command not found: nosuch_zz")
            || ran.stderr.contains("command not found: nosuch_zz"),
        "stdout {:?} stderr {:?}",
        ran.stdout,
        ran.stderr
    );
}

#[test]
fn int390_f0038_not_found_still_stops_and_chains() {
    let alone = run("nosuch_zz");
    assert_eq!(
        alone.code, 127,
        "stdout {:?} stderr {:?}",
        alone.stdout, alone.stderr
    );
    let stopped = run("nosuch_zz && echo x");
    assert!(
        !stopped.stdout.contains('x') && !stopped.stderr.contains("\nx"),
        "&& ran the second part: stdout {:?} stderr {:?}",
        stopped.stdout,
        stopped.stderr
    );
    let or_ran = run("nosuch_zz || echo y");
    assert!(
        or_ran.stdout.contains('y'),
        "|| did not run: stdout {:?} stderr {:?}",
        or_ran.stdout,
        or_ran.stderr
    );
    let then = run("nosuch_zz; echo done");
    assert!(
        then.stdout.contains("done"),
        "; did not run: stdout {:?} stderr {:?}",
        then.stdout,
        then.stderr
    );
}

#[test]
fn int390_f0150_ls_missing_path_exits_2() {
    let ran = run("ls /nonexistent_zz");
    assert_eq!(
        ran.code, 2,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    let shown = format!("{}{}", ran.stdout, ran.stderr);
    assert!(
        shown.contains("could not list /nonexistent_zz"),
        "stdout {:?} stderr {:?}",
        ran.stdout,
        ran.stderr
    );
}

#[test]
fn int390_f0060_brace_group_with_if_fi_runs() {
    let ran = run("{ echo a; if false; then echo b; else echo c; fi; echo d; }");
    assert_eq!(
        ran.code, 0,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    let text = format!("{}{}", ran.stdout, ran.stderr);
    assert!(
        text.contains('a') && text.contains('c') && text.contains('d'),
        "{text:?}"
    );
    assert!(!text.lines().any(|l| l.trim() == "b"), "b ran: {text:?}");
    let piped = run("{ if true; then echo z; fi; } | cat");
    assert!(
        piped.stdout.contains('z'),
        "stdout {:?} stderr {:?}",
        piped.stdout,
        piped.stderr
    );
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
