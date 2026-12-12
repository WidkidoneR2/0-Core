//! One place a git command drops inherited GIT_ variables.
//! A command that was told which repo to read must not follow the caller's GIT_DIR.

use std::process::Command;

/// Drop every inherited GIT_ variable so git reads the repo it was given.
pub(crate) fn scrub_git_env(cmd: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
}

/// A git command that cannot see the caller's GIT_ variables.
pub(crate) fn git_scrubbed() -> Command {
    let mut cmd = Command::new("git");
    scrub_git_env(&mut cmd);
    cmd
}

/// The git command every core test uses. Scrub first, then the test author.
#[cfg(test)]
pub(crate) fn git() -> Command {
    let mut cmd = git_scrubbed();
    cmd.env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com");
    cmd
}
