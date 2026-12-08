//! INT-392. F-0162 proof: quick, commit, done and rollback exit non-zero when
//! the push or the revert fails. A scratch repo, a remote that is not there.

use std::path::PathBuf;
use std::process::{Command, Output};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_zero-git"))
}

struct Repo {
    root: PathBuf,
}

impl Repo {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "zg392-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&root)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{} {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t"]);
        git(&["remote", "add", "origin", "/tmp/zg392-no-such-remote"]);
        std::fs::write(root.join("f.txt"), "one\n").unwrap();
        git(&["add", "f.txt"]);
        git(&["commit", "-q", "-m", "one"]);
        Self { root }
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn run(repo: &Repo, args: &[&str], stdin: &str) -> Output {
    let home = repo.root.join("home");
    let state = repo.root.join("state");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    Command::new(bin())
        .current_dir(&repo.root)
        .env_clear()
        .env("HOME", &home)
        .env("XDG_STATE_HOME", &state)
        .env("XDG_CACHE_HOME", repo.root.join("cache"))
        .env("ZERO_STATE_DIR", &state)
        .env("ZERO_STATE_DB", state.join("state.db"))
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output_from(stdin)
}

trait WaitFrom {
    fn wait_with_output_from(self, stdin: &str) -> Output;
}

impl WaitFrom for std::process::Child {
    fn wait_with_output_from(mut self, stdin: &str) -> Output {
        use std::io::Write;
        if let Some(mut input) = self.stdin.take() {
            let _ = input.write_all(stdin.as_bytes());
        }
        self.wait_with_output().unwrap()
    }
}

fn text_of(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn int392_f0162_quick_exits_nonzero_when_push_fails() {
    let repo = Repo::new("quick");
    std::fs::write(repo.root.join("f.txt"), "two\n").unwrap();
    let out = run(&repo, &["quick", "a change"], "");
    let text = text_of(&out);
    assert_ne!(out.status.code(), Some(0), "{text}");
    assert!(
        text.to_lowercase().contains("push failed") || text.contains("Push failed"),
        "{text}"
    );
}

#[test]
fn int392_f0162_done_exits_nonzero_when_push_fails() {
    let repo = Repo::new("done");
    std::fs::write(repo.root.join("f.txt"), "two\n").unwrap();
    let out = run(&repo, &["done", "a change"], "");
    let text = text_of(&out);
    assert_ne!(out.status.code(), Some(0), "{text}");
    assert!(
        text.to_lowercase().contains("push failed") || text.contains("Push failed"),
        "{text}"
    );
}

#[test]
fn int392_f0162_commit_exits_nonzero_when_push_fails() {
    let repo = Repo::new("commit");
    std::fs::write(repo.root.join("f.txt"), "two\n").unwrap();
    let out = run(&repo, &["commit", "--no-intent"], "y\na change\ny\ny\n");
    let text = text_of(&out);
    assert_ne!(out.status.code(), Some(0), "{text}");
    assert!(
        text.to_lowercase().contains("push failed") || text.contains("Push failed"),
        "{text}"
    );
}

#[test]
fn int392_f0162_rollback_exits_nonzero_when_revert_fails() {
    let repo = Repo::new("rollback");
    let first = Command::new("git")
        .current_dir(&repo.root)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let first = String::from_utf8_lossy(&first.stdout).trim().to_string();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo.root)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let branch = Command::new("git")
        .current_dir(&repo.root)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .unwrap();
    let branch = String::from_utf8_lossy(&branch.stdout).trim().to_string();
    git(&["checkout", "-q", "-b", "side"]);
    std::fs::write(repo.root.join("f.txt"), "left\n").unwrap();
    git(&["add", "f.txt"]);
    git(&["commit", "-q", "-m", "left"]);
    git(&["checkout", "-q", &branch]);
    std::fs::write(repo.root.join("f.txt"), "right\n").unwrap();
    git(&["add", "f.txt"]);
    git(&["commit", "-q", "-m", "right"]);
    let merge = Command::new("git")
        .current_dir(&repo.root)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["merge", "--no-commit", "side"])
        .output()
        .unwrap();
    assert!(!merge.status.success(), "the merge should conflict");
    std::fs::write(repo.root.join("f.txt"), "left\nright\n").unwrap();
    git(&["add", "f.txt"]);
    git(&["commit", "-q", "-m", "merge"]);
    let out = run(&repo, &["rollback", &first], "y\n");
    let text = text_of(&out);
    assert_ne!(out.status.code(), Some(0), "{text}");
    assert!(
        text.to_lowercase().contains("revert failed") || text.contains("conflict"),
        "{text}"
    );
}
