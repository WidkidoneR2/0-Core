//! INT-392. hardened refuses --allow-degraded. Same scratch shape as the
//! INT-381 contract tests: a scratch HOME linked at 0-core, scratch state,
//! the built binary.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_zero-sandbox"))
}

struct Scratch {
    root: PathBuf,
    watch: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("int392-{}-{}-{}", std::process::id(), t, n));
        fs::create_dir_all(&root).unwrap();
        let home = root.join("home");
        let watch = root.join("watch");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&watch).unwrap();
        fs::create_dir_all(root.join("xdg")).unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        std::os::unix::fs::symlink(repo_root(), home.join("0-core")).unwrap();
        Self { root, watch }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(bin());
        c.env_clear()
            .env("HOME", self.root.join("home"))
            .env("XDG_STATE_HOME", self.root.join("xdg"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("ZERO_STATE_DIR", self.root.join("state"))
            .env("ZERO_STATE_DB", self.root.join("state").join("state.db"))
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "dumb")
            .env("NO_COLOR", "1");
        c
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn combined(out: &Output) -> String {
    let mut t = String::new();
    t.push_str(&String::from_utf8_lossy(&out.stdout));
    t.push_str(&String::from_utf8_lossy(&out.stderr));
    t
}

fn run(s: &Scratch, args: &[&str]) -> Output {
    s.cmd().args(args).output().expect("spawn zero-sandbox")
}

#[test]
fn int392_f0200_hardened_refuses_allow_degraded() {
    let s = Scratch::new();
    let ran = s.watch.join("ran");
    let out = run(
        &s,
        &[
            "run",
            "--policy",
            "hardened",
            "--allow-degraded",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "touch",
            ran.to_str().unwrap(),
        ],
    );
    let text = combined(&out);
    assert_eq!(out.status.code(), Some(3), "{text}");
    assert!(text.contains("never runs degraded"), "{text}");
    assert!(!ran.exists(), "the command ran: {text}");
}

#[test]
fn int392_f0200_hardened_without_the_flag_is_unchanged() {
    let s = Scratch::new();
    let out = run(
        &s,
        &[
            "run",
            "--policy",
            "hardened",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "true",
        ],
    );
    let text = combined(&out);
    assert!(text.contains("Seccomp filter applied"), "{text}");
    assert!(out.status.success(), "{text}");
}

#[test]
fn int392_f0200_other_policies_still_accept_allow_degraded() {
    let s = Scratch::new();
    let out = run(
        &s,
        &[
            "run",
            "--policy",
            "default",
            "--allow-degraded",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "true",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
}
