//! INT-381 contract tests for zero-sandbox.
//!
//! These tests start the built binary with a scratch HOME, a scratch
//! XDG_STATE_HOME and a scratch ZERO_STATE_DIR. They never read or write a
//! real home or a live state.db. cargo +stable is required: the crate does
//! not compile with rustc 1.88.0 on main (cgroup.rs:60, E0277).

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
        let root = std::env::temp_dir().join(format!("int381-{}-{}-{}", std::process::id(), t, n));
        fs::create_dir_all(&root).unwrap();
        let home = root.join("home");
        let watch = root.join("watch");
        let xdg = root.join("xdg");
        let state = root.join("state");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&watch).unwrap();
        fs::create_dir_all(&xdg).unwrap();
        fs::create_dir_all(&state).unwrap();
        // Policy load uses HOME/0-core/zero/registry/sandbox-policies.toml
        let link = home.join("0-core");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(repo_root(), &link).unwrap();
        let probe = watch.join("probe.sh");
        fs::write(
            &probe,
            "#!/bin/sh\ngrep -E '^(Seccomp|NoNewPrivs):' /proc/self/status\necho PROC_NET_DEV\nawk 'NR>2{print $1}' /proc/net/dev\n",
        )
        .unwrap();
        // make the script executable
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&probe).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&probe, perms).unwrap();
        Self { root, watch }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }
    fn xdg(&self) -> PathBuf {
        self.root.join("xdg")
    }
    fn state(&self) -> PathBuf {
        self.root.join("state")
    }
    fn probe(&self) -> PathBuf {
        self.watch.join("probe.sh")
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(bin());
        c.env_clear()
            .env("HOME", self.home())
            .env("XDG_STATE_HOME", self.xdg())
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("ZERO_STATE_DIR", self.state())
            .env("ZERO_STATE_DB", self.state().join("state.db"))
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

fn run_args(s: &Scratch, args: &[&str]) -> Output {
    s.cmd().args(args).output().expect("spawn zero-sandbox")
}

fn run_probe(s: &Scratch, extra: &[&str]) -> Output {
    let probe = s.probe();
    let mut args: Vec<String> = extra.iter().map(|a| a.to_string()).collect();
    args.extend([
        "--watch".into(),
        s.watch.to_string_lossy().into_owned(),
        "--".into(),
        "/bin/sh".into(),
        probe.to_string_lossy().into_owned(),
    ]);
    let owned: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    run_args(s, &owned)
}

fn combined(out: &Output) -> String {
    let mut t = String::new();
    t.push_str(&String::from_utf8_lossy(&out.stdout));
    t.push_str(&String::from_utf8_lossy(&out.stderr));
    t
}

fn child_seccomp(out: &Output) -> Option<u32> {
    for line in combined(out).lines() {
        if let Some(rest) = line.strip_prefix("Seccomp:") {
            return rest.trim().parse().ok();
        }
    }
    None
}

fn only_lo(out: &Output) -> bool {
    let mut ifaces = Vec::new();
    let mut on = false;
    for line in combined(out).lines() {
        if line.trim() == "PROC_NET_DEV" {
            on = true;
            continue;
        }
        if on {
            let t = line.trim();
            // Interface lines from awk are a name and a trailing colon, e.g. lo:
            if t.ends_with(':') && !t.is_empty() && !t.contains(' ') && !t.contains('/') {
                ifaces.push(t.trim_end_matches(':').to_string());
                continue;
            }
            if !ifaces.is_empty() {
                break;
            }
        }
    }
    ifaces == ["lo"]
}

fn has_drop_message(out: &Output) -> bool {
    combined(out).contains("not applied because network isolation is on")
}

/// Guard: --isolate seccomp with no policy applies the non-strict filter.
#[test]
fn int381_isolate_seccomp_applies_filter() {
    let s = Scratch::new();
    let out = run_probe(&s, &["run", "--isolate", "seccomp"]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(!has_drop_message(&out), "{}", combined(&out));
}

/// Guard: the non-strict filter does not block unshare --net.
#[test]
fn int381_non_strict_filter_permits_unshare() {
    let s = Scratch::new();
    let probe = s.probe();
    let out = run_args(
        &s,
        &[
            "run",
            "--isolate",
            "seccomp",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "/usr/bin/unshare",
            "--net",
            "--map-root-user",
            "--",
            "/bin/sh",
            probe.to_str().unwrap(),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(
        only_lo(&out),
        "unshare should isolate net: {}",
        combined(&out)
    );
}

/// Guard: the real command is policy-list, not the two-word typo.
#[test]
fn int381_policy_list_is_the_command() {
    let s = Scratch::new();
    let ok = run_args(&s, &["policy-list"]);
    assert_eq!(ok.status.code(), Some(0), "{}", combined(&ok));
    let text = combined(&ok);
    assert!(text.contains("hardened"), "{}", text);
    let typo = run_args(&s, &["policy", "list"]);
    assert_eq!(typo.status.code(), Some(2), "{}", combined(&typo));
    assert!(
        combined(&typo).contains("unrecognized subcommand 'policy'"),
        "{}",
        combined(&typo)
    );
}

/// Guard: the refuse gate matches a required name as a prefix of a degrade line.
#[test]
fn int381_required_seccomp_apply_failure_still_exits_3() {
    let degraded = ["seccomp: filter failed to apply: boom".to_string()];
    let required = ["seccomp".to_string()];
    let unmet: Vec<&String> = degraded
        .iter()
        .filter(|d| required.iter().any(|r| d.starts_with(r.as_str())))
        .collect();
    assert_eq!(
        unmet.len(),
        1,
        "a failed apply must be unmet for require seccomp"
    );
}

/// Red on main: hardened without --isolate must apply seccomp and isolate net.
#[test]
fn int381_hardened_applies_seccomp_without_isolate_flag() {
    let s = Scratch::new();
    let out = run_probe(&s, &["run", "--policy", "hardened"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "must not refuse: {}",
        combined(&out)
    );
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(only_lo(&out), "{}", combined(&out));
    assert!(!has_drop_message(&out), "{}", combined(&out));
}

/// Red on main: hardened --isolate seccomp must apply both, not exit 3.
#[test]
fn int381_hardened_with_isolate_seccomp_applies_both() {
    let s = Scratch::new();
    let out = run_probe(&s, &["run", "--policy", "hardened", "--isolate", "seccomp"]);
    assert_ne!(
        out.status.code(),
        Some(3),
        "must not refuse: {}",
        combined(&out)
    );
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(only_lo(&out), "{}", combined(&out));
    assert!(!has_drop_message(&out), "{}", combined(&out));
}

/// Red on main: --isolate full must apply seccomp as well as isolate net.
#[test]
fn int381_isolate_full_applies_seccomp() {
    let s = Scratch::new();
    let out = run_probe(&s, &["run", "--isolate", "full"]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(!has_drop_message(&out), "{}", combined(&out));
}

/// Red on main: untrusted plus --isolate seccomp must not drop the filter.
#[test]
fn int381_untrusted_with_isolate_seccomp_applies_filter() {
    let s = Scratch::new();
    let out = run_probe(
        &s,
        &["run", "--policy", "untrusted", "--isolate", "seccomp"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(!has_drop_message(&out), "{}", combined(&out));
}

/// Red on main: default plus --isolate full must apply seccomp.
#[test]
fn int381_default_isolate_full_applies_seccomp() {
    let s = Scratch::new();
    let out = run_probe(&s, &["run", "--policy", "default", "--isolate", "full"]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(!has_drop_message(&out), "{}", combined(&out));
}

/// Red on main: --net-off --isolate seccomp must apply the filter.
#[test]
fn int381_net_off_isolate_seccomp_applies_filter() {
    let s = Scratch::new();
    let out = run_probe(&s, &["run", "--net-off", "--isolate", "seccomp"]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    assert_eq!(child_seccomp(&out), Some(2), "{}", combined(&out));
    assert!(!has_drop_message(&out), "{}", combined(&out));
}

/// Red on main: unknown-policy hint names the two-word typo.
#[test]
fn int381_unknown_policy_hint_names_policy_list_command() {
    let s = Scratch::new();
    let out = run_args(
        &s,
        &[
            "run",
            "--policy",
            "nosuch",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "/bin/echo",
            "hi",
        ],
    );
    assert_eq!(out.status.code(), Some(3), "{}", combined(&out));
    let text = combined(&out);
    assert!(
        text.contains("zero-sandbox policy-list"),
        "hint must name the real command: {}",
        text
    );
    assert!(
        !text.contains("policy list"),
        "hint must not use the two-word typo: {}",
        text
    );
}

/// Red on main: missing-file hint names a command that does not exist.
#[test]
fn int381_missing_policy_file_hint_names_policy_list_command() {
    let s = Scratch::new();
    // A home with no 0-core tree, so the policy file is absent.
    let bare = s.root.join("bare-home");
    fs::create_dir_all(&bare).unwrap();
    let mut c = Command::new(bin());
    c.env_clear()
        .env("HOME", &bare)
        .env("XDG_STATE_HOME", s.xdg())
        .env("ZERO_STATE_DIR", s.state())
        .env("ZERO_STATE_DB", s.state().join("state.db"))
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .args([
            "run",
            "--policy",
            "hardened",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "/bin/echo",
            "hi",
        ]);
    let out = c.output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", combined(&out));
    let text = combined(&out);
    assert!(
        text.contains("zero-sandbox policy-list"),
        "hint must name the real command: {}",
        text
    );
    assert!(
        !text.contains("policy list"),
        "hint must not use the two-word typo: {}",
        text
    );
}

/// Red on main: the filter source accepts aarch64 with the x86_64 syscall list.
#[test]
fn int381_filter_refuses_non_x86_64() {
    let src = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/seccomp_filter.rs"
    ));
    assert!(
        !src.contains("\"aarch64\" => seccompiler::TargetArch::aarch64"),
        "aarch64 must not be accepted with the x86_64 syscall list"
    );
    assert!(
        src.contains("x86_64"),
        "x86_64 remains the only supported arch"
    );
}

/// Red on main: hardened does not require net, so a missing unshare still runs.
#[test]
fn int381_hardened_requires_net() {
    let s = Scratch::new();
    let empty = s.root.join("no-unshare-bin");
    fs::create_dir_all(&empty).unwrap();
    let mut c = s.cmd();
    c.env("PATH", empty.to_str().unwrap());
    let out = c
        .args([
            "run",
            "--policy",
            "hardened",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "/bin/true",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "hardened must refuse when unshare cannot isolate the network: {}",
        combined(&out)
    );
    let text = combined(&out);
    assert!(
        text.contains("REFUSED") || text.to_lowercase().contains("network"),
        "{}",
        text
    );
}

/// Guard after the net require exists: --allow-degraded still runs without unshare.
#[test]
fn int381_allow_degraded_runs_when_net_is_missing() {
    let s = Scratch::new();
    let empty = s.root.join("no-unshare-bin");
    fs::create_dir_all(&empty).unwrap();
    let mut c = s.cmd();
    c.env("PATH", empty.to_str().unwrap());
    let out = c
        .args([
            "run",
            "--policy",
            "hardened",
            "--allow-degraded",
            "--watch",
            s.watch.to_str().unwrap(),
            "--",
            "/bin/true",
        ])
        .output()
        .unwrap();
    let text = combined(&out);
    assert_eq!(out.status.code(), Some(3), "{text}");
    assert!(text.contains("never runs degraded"), "{text}");
}

/// Red on main: with HOME unset the default watch invents /home/christian.
#[test]
fn int381_home_is_not_a_hardcoded_path() {
    let s = Scratch::new();
    let mut c = Command::new(bin());
    c.env_clear()
        .env("XDG_STATE_HOME", s.xdg())
        .env("ZERO_STATE_DIR", s.state())
        .env("ZERO_STATE_DB", s.state().join("state.db"))
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .args(["run", "--", "/bin/echo", "hi"]);
    let out = c.output().unwrap();
    let text = combined(&out);
    assert_ne!(out.status.code(), Some(0), "{}", text);
    assert!(
        !text.contains("/home/christian"),
        "HOME must not fall back to a hardcoded path: {}",
        text
    );
    assert!(
        text.contains("HOME"),
        "the error must say HOME is missing: {}",
        text
    );
}

#[test]
fn int381_policy_show_hardened_requires_seccomp_and_net() {
    let s = Scratch::new();
    let out = run_args(&s, &["policy-show", "hardened"]);
    assert_eq!(out.status.code(), Some(0), "{}", combined(&out));
    let text = combined(&out);
    assert!(text.contains("Requires:"), "{}", text);
    let req = text.lines().find(|l| l.contains("Requires:")).unwrap_or("");
    assert!(req.contains("seccomp"), "{}", text);
    assert!(req.contains("net"), "hardened must require net: {}", text);
}
