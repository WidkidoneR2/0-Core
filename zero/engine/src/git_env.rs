//! The one git command the tests share. K2 leaves it as a plain git command.
//! The scrub lands with the callers that were told which repo to read.

#[cfg(test)]
pub(crate) fn git() -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com");
    cmd
}
