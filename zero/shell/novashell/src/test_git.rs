//! The one git command the novashell tests share. It scrubs inherited GIT_ variables first.

#[cfg(test)]
pub(crate) fn git() -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com");
    cmd
}

/// Remove every inherited GIT_ variable from a child that runs production git.
#[cfg(test)]
pub(crate) fn drop_git_env(cmd: &mut std::process::Command) {
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::git;
    use std::path::Path;
    use std::process::Command;

    fn scrubbed(dir: &Path) -> Command {
        let mut cmd = git();
        cmd.current_dir(dir);
        cmd
    }

    fn text_of(dir: &Path, args: &[&str]) -> String {
        let out = scrubbed(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn int394_f0210_nsh_test_git_cannot_reach_an_inherited_git_dir() {
        if std::env::var_os("NSH_INT394_CHILD").is_none() {
            let out = Command::new(std::env::current_exe().unwrap())
                .args([
                    "test_git::tests::int394_f0210_nsh_test_git_cannot_reach_an_inherited_git_dir",
                    "--exact",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env_clear()
                .env("NSH_INT394_CHILD", "1")
                .env("PATH", "/usr/bin:/bin")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{text}");
            assert!(text.contains("decoy unchanged"), "{text}");
            assert!(text.contains("temp has a commit"), "{text}");
            return;
        }
        std::env::set_var("PATH", "/usr/bin:/bin");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let decoy = std::env::temp_dir().join(format!(
            "nsh-int394-decoy-{}-{}",
            std::process::id(),
            nanos
        ));
        let temp = std::env::temp_dir().join(format!(
            "nsh-int394-temp-{}-{}",
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&decoy);
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&decoy).unwrap();
        std::fs::write(decoy.join("f"), "one\n").unwrap();
        assert!(scrubbed(&decoy).args(["init"]).status().unwrap().success());
        assert!(scrubbed(&decoy)
            .args(["add", "f"])
            .status()
            .unwrap()
            .success());
        assert!(scrubbed(&decoy)
            .args(["commit", "-m", "one"])
            .status()
            .unwrap()
            .success());
        let before = (
            text_of(&decoy, &["rev-parse", "HEAD"]),
            text_of(&decoy, &["for-each-ref"]),
            text_of(&decoy, &["count-objects", "-v"]),
        );
        std::env::set_var("GIT_DIR", decoy.join(".git"));
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(temp.join("a"), "a\n").unwrap();
        assert!(git()
            .current_dir(&temp)
            .args(["init"])
            .status()
            .unwrap()
            .success());
        assert!(git()
            .current_dir(&temp)
            .args(["add", "a"])
            .status()
            .unwrap()
            .success());
        assert!(git()
            .current_dir(&temp)
            .args(["commit", "-m", "temp"])
            .status()
            .unwrap()
            .success());
        let after = (
            text_of(&decoy, &["rev-parse", "HEAD"]),
            text_of(&decoy, &["for-each-ref"]),
            text_of(&decoy, &["count-objects", "-v"]),
        );
        assert_eq!(before, after, "the decoy changed");
        let head = text_of(&temp, &["rev-parse", "HEAD"]);
        assert!(!head.trim().is_empty(), "{head:?}");
        println!("decoy unchanged");
        println!("temp has a commit");
        let _ = std::fs::remove_dir_all(&decoy);
        let _ = std::fs::remove_dir_all(&temp);
    }
}
