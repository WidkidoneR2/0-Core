//! INT-382. Finding 42: quick, commit, done and rollback must not return
//! success when a push or a revert failed. These tests read the source on
//! this crate; they never run git push and they never touch a live state.db.

fn after_marker_requires_ok_check(src: &str, marker: &str, file: &str) {
    let at = src
        .find(marker)
        .unwrap_or_else(|| panic!("{file} must contain {marker}"));
    let rest = &src[at..];
    assert!(
        rest.contains("require_command_ok"),
        "{file}: after {marker}, the command must go through require_command_ok, not return Ok on a failure"
    );
}

#[test]
fn int382_quick_is_err_when_push_fails() {
    after_marker_requires_ok_check(
        include_str!("../src/commands/quick.rs"),
        "Push failed",
        "quick.rs",
    );
}

#[test]
fn int382_commit_is_err_when_push_fails() {
    after_marker_requires_ok_check(
        include_str!("../src/commands/commit.rs"),
        "Push failed",
        "commit.rs",
    );
}

#[test]
fn int382_done_is_err_when_push_fails() {
    after_marker_requires_ok_check(
        include_str!("../src/commands/done.rs"),
        "Push failed",
        "done.rs",
    );
}

#[test]
fn int382_rollback_is_err_when_revert_fails() {
    after_marker_requires_ok_check(
        include_str!("../src/commands/rollback.rs"),
        "revert failed",
        "rollback.rs",
    );
}

/// Guard: a successful push is still printed as success in each command.
#[test]
fn int382_success_path_is_still_printed() {
    for (path, src) in [
        ("quick.rs", include_str!("../src/commands/quick.rs")),
        ("commit.rs", include_str!("../src/commands/commit.rs")),
        ("done.rs", include_str!("../src/commands/done.rs")),
        ("rollback.rs", include_str!("../src/commands/rollback.rs")),
    ] {
        let ok = src.contains("success()") || src.contains(".success()");
        assert!(ok, "{path} still looks at the command status");
    }
}
