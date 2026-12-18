//! INT-266: trace -- the questions asked of finding records and of git. Ruled by Christian,
//! 2026-10-04: findings.rs owns the records; this file owns the queries over them.
//!
//! Every git read here goes through git_read. It answers one of three things: git did not
//! start, git started and refused (its exit and stderr), or git's text. A failure never reads
//! as an empty answer (INT-192), so Ok("") is a true none.

// INT-402. This path has no AppContext, runtime event, or write operation.
pub(crate) mod readiness {
    use super::{
        check_seal, intent_lines, is_intent_id, is_seal_token, note_for, run_bytes, SealCheck,
    };
    use serde::Serialize;
    use sha2::{Digest, Sha256};
    use std::path::Path;
    use zero_core::{ledger, paths};

    #[derive(Serialize)]
    struct Report {
        schema: &'static str,
        notes_ref: Option<String>,
        file_issues: std::collections::BTreeMap<String, &'static str>,
        previous_status: &'static str,
        changes: Vec<String>,
        intent: String,
        lifecycle: String,
        branch: String,
        head: String,
        staged: Vec<String>,
        unstaged: Vec<String>,
        untracked: Vec<String>,
        commit: Option<String>,
        outside_commit: Option<Vec<String>>,
        overlapping_commit: Option<Vec<String>>,
        resume: String,
        release_claimed: Option<bool>,
        release_exempt: Option<bool>,
        seal_trailer: &'static str,
        note_present: Option<bool>,
        seal: Option<String>,
        note: String,
        note_sha256: Option<String>,
        plan_sha256: Option<String>,
        plan_status: &'static str,
        comparison: &'static str,
        unstaged_sha256: std::collections::BTreeMap<String, Option<String>>,
        index_entries_sha256: Option<String>,
        source_check: &'static str,
        binary_check: String,
        history_check: &'static str,
        running_core_sha256: Option<String>,
        installed_core_sha256: Option<String>,
        tests: &'static str,
        remote: &'static str,
        deployment: &'static str,
        next: &'static str,
    }

    fn read(root: &str, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut options = vec![
            "--no-optional-locks",
            "--no-lazy-fetch",
            "--no-replace-objects",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "log.showSignature=false",
        ];
        options.extend_from_slice(args);
        run_bytes("git", root, &options)
    }

    fn text(root: &str, args: &[&str]) -> Result<String, String> {
        String::from_utf8(read(root, args)?).map_err(|_| "Git returned non-UTF-8 data".into())
    }

    fn digest(path: &Path) -> Option<String> {
        use std::os::unix::fs::PermissionsExt;
        let meta = path.metadata().ok()?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return None;
        }
        let mut file = std::fs::File::open(path).ok()?;
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash).ok()?;
        Some(format!("{:x}", hash.finalize()))
    }

    fn lifecycle(id: u32) -> String {
        let mut states: Vec<_> = ledger::live()
            .into_iter()
            .filter(|f| f.id.parse::<u32>() == Ok(id))
            .map(|f| f.status)
            .collect();
        let Ok(closed) = ledger::read_closed(&paths::intents_dir()) else {
            return "unknown (check closed.tsv)".into();
        };
        states.extend(
            closed
                .rows
                .into_iter()
                .filter(|f| f.id.parse::<u32>() == Ok(id))
                .map(|f| f.status),
        );
        match states.as_slice() {
            [] => "unknown (check ledger)".into(),
            [one] if one.trim().is_empty() => "unknown (missing ledger status)".into(),
            [one] => one.clone(),
            many if many.iter().all(|value| value == &many[0]) => {
                "unknown (duplicate ledger rows)".into()
            }
            _ => "unknown (conflicting ledger rows)".into(),
        }
    }

    fn status(root: &str) -> Result<String, String> {
        // Git may invoke external clean filters even for status.
        let keys = text(root, &["config", "--name-only", "--list"])?;
        if keys
            .lines()
            .any(|k| k.starts_with("filter.") && (k.ends_with(".clean") || k.ends_with(".process")))
        {
            return Err("external Git filter configured, status inspection withheld".into());
        }
        text(
            root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )
    }

    // Hash only an explicitly supplied regular file. No cache search or normalization.
    fn supplied(path: Option<&Path>) -> Result<Vec<u8>, &'static str> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let p = path.ok_or("not supplied")?;
        let meta = p.symlink_metadata().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "missing",
            _ => "unreadable",
        })?;
        if !meta.is_file() {
            return Err("regular file required");
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(p)
            .map_err(|_| "unreadable")?;
        if !file.metadata().map_err(|_| "unreadable")?.is_file() {
            return Err("regular file required");
        }
        let mut bytes = Vec::new();
        file.take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "unreadable")?;
        if bytes.len() > 8 * 1024 * 1024 {
            return Err("over 8 MiB inspection limit");
        }
        Ok(bytes)
    }

    type Issues = std::collections::BTreeMap<String, &'static str>;
    type Hashes = std::collections::BTreeMap<String, Option<String>>;

    fn worktree(root: &Path, paths: &[String]) -> (Hashes, Issues) {
        use std::io::ErrorKind;
        let mut issues = Issues::new();
        let mut out = Hashes::new();
        let mut remaining = 16 * 1024 * 1024usize;
        for name in paths {
            let path = root.join(name);
            let result = (|| -> Result<String, &'static str> {
                let meta = path.symlink_metadata().map_err(|e| match e.kind() {
                    ErrorKind::NotFound => "path missing",
                    ErrorKind::PermissionDenied => "permission denied",
                    _ => "metadata unavailable",
                })?;
                if meta.is_symlink() {
                    return Err("symlink skipped");
                }
                if !meta.is_file() {
                    return Err("regular file required");
                }
                if !path.starts_with(root) || path.canonicalize().ok().as_ref() != Some(&path) {
                    return Err("cannot verify direct path within checkout");
                }
                if meta.len() > 8 * 1024 * 1024 {
                    return Err("over 8 MiB file limit");
                }
                if meta.len() > remaining as u64 {
                    return Err("over 16 MiB total budget");
                }
                let data = supplied(Some(&path))?;
                remaining = remaining
                    .checked_sub(data.len())
                    .ok_or("over 16 MiB total budget")?;
                Ok(format!("{:x}", Sha256::digest(&data)))
            })();
            if let Err(reason) = &result {
                issues.insert(name.clone(), *reason);
            }
            out.insert(name.clone(), result.ok());
        }
        (out, issues)
    }

    fn anchors(root: &str) -> Result<(String, Option<String>), String> {
        let branch = text(root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        let refs = text(
            root,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/notes/seals",
            ],
        )?;
        let oid = refs
            .lines()
            .find_map(|s| s.strip_prefix("refs/notes/seals "))
            .map(str::to_owned);
        Ok((branch.trim().to_owned(), oid))
    }

    // Only compare locally selected evidence. Never use advice or approvals from a file.
    fn compare(r: &mut Report, input: &Result<Vec<u8>, &'static str>) {
        use serde_json::Value;
        let bytes = match input {
            Ok(b) => b,
            Err(why) => {
                r.previous_status = *why;
                return;
            }
        };
        let Ok(old) = serde_json::from_slice::<Value>(bytes) else {
            r.previous_status = "invalid JSON";
            return;
        };
        if old["schema"].as_str() != Some(r.schema) {
            r.previous_status = "unsupported report";
            return;
        }
        if old["intent"].as_str() != Some(r.intent.as_str()) {
            r.previous_status = "different intent";
            return;
        }
        let now = serde_json::json!(&*r);
        let groups: &[(&[&str], &str)] = &[
            (
                &["branch", "head"],
                "Recheck tests and publication for the current checkout.",
            ),
            (&["lifecycle"], "Review current ledger status."),
            (
                &[
                    "commit",
                    "seal",
                    "seal_trailer",
                    "notes_ref",
                    "note",
                    "note_sha256",
                ],
                "Recheck the matching commit and Seal trace.",
            ),
            (
                &["plan_sha256", "plan_status", "comparison"],
                "Review the plan and compare exact note bytes.",
            ),
            (
                &[
                    "index_entries_sha256",
                    "staged",
                    "unstaged",
                    "unstaged_sha256",
                    "file_issues",
                ],
                "Recheck the build and tests for the current tracked inputs.",
            ),
            (
                &["untracked"],
                "Review untracked paths separately. Their contents were not inspected.",
            ),
            (
                &["running_core_sha256", "installed_core_sha256"],
                "Compare the installed artifact with the intended release build.",
            ),
        ];
        for &(keys, _) in groups {
            for &key in keys {
                let Some(v) = old.get(key) else {
                    r.previous_status = "incomplete report";
                    return;
                };
                let kind_ok = match key {
                    "staged" | "unstaged" | "untracked" => {
                        v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
                    }
                    "unstaged_sha256" | "file_issues" => v.as_object().is_some_and(|obj| {
                        obj.values()
                            .all(|x| x.is_string() || (key == "unstaged_sha256" && x.is_null()))
                    }),
                    "commit"
                    | "seal"
                    | "notes_ref"
                    | "note_sha256"
                    | "plan_sha256"
                    | "index_entries_sha256"
                    | "running_core_sha256"
                    | "installed_core_sha256" => v.is_string() || v.is_null(),
                    _ => v.is_string(),
                };
                if !kind_ok {
                    r.previous_status = "invalid field type";
                    return;
                }
            }
        }
        for &(keys, action) in groups {
            let changed: Vec<_> = keys
                .iter()
                .copied()
                .filter(|k| old[*k] != now[*k])
                .collect();
            if !changed.is_empty() {
                r.changes
                    .push(format!("{} differed. {action}", changed.join(", ")));
            }
        }
        r.previous_status = if r.changes.is_empty() {
            "no observed differences in compared fields. Unknown evidence remains unknown"
        } else {
            "differences observed"
        };
    }

    fn index_digest(root: &str) -> Option<String> {
        let bytes = read(root, &["ls-files", "--stage", "-z", "--"]).ok()?;
        Some(format!("{:x}", Sha256::digest(bytes)))
    }

    fn matches_id(value: &str, id: u32) -> bool {
        is_intent_id(value)
            && value
                .trim()
                .strip_prefix("INT-")
                .and_then(|n| n.parse::<u32>().ok())
                == Some(id)
    }

    // Keep the short command only in the inspected root. Never wrap a shell command.
    fn show_command(root: &Path, cwd: Option<&Path>, hash: &str, cols: usize) -> Option<String> {
        if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let command = if cwd == Some(root) {
            format!("git show -s {}", &hash[..10])
        } else {
            let path = root.to_str()?;
            if !root.is_absolute()
                || !path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._- ".contains(&b))
            {
                return None;
            }
            format!("git -C '{path}' show -s {hash}")
        };
        (command.len() <= cols).then_some(command)
    }

    #[cfg(test)]
    mod regression {
        use super::*;

        #[test]
        fn readiness_numeric_id() {
            for value in ["INT-9", "INT-09", " INT-009 ", "INT-0009"] {
                assert!(matches_id(value, 9));
            }
            for value in [
                "9",
                "INT-90",
                "INT-19",
                "INT-+9",
                "INT-9x",
                "INT-4294967305",
            ] {
                assert!(!matches_id(value, 9));
            }
        }

        #[test]
        fn readiness_repository_context() {
            let root = Path::new("/tmp/test project");
            let other = Path::new("/tmp/elsewhere");
            let hash = "a".repeat(40);
            assert_eq!(
                show_command(root, Some(root), &hash, 24).as_deref(),
                Some("git show -s aaaaaaaaaa")
            );
            assert_eq!(
                show_command(root, Some(other), &hash, 100),
                Some(format!("git -C '/tmp/test project' show -s {hash}"))
            );
            assert!(show_command(root, Some(other), &hash, 24).is_none());
            assert!(show_command(Path::new("/tmp/it's"), None, &hash, 100).is_none());
            assert!(show_command(root, Some(root), "bad", 100).is_none());
        }
    }

    fn collect(id: u32, plan: Option<&Path>, previous: Option<&Path>) -> Result<Report, String> {
        let input = supplied(plan);
        let dir = paths::core_dir();
        if !dir.is_dir() {
            return Err("project directory unavailable".into());
        }
        let root = dir.to_str().ok_or("invalid repository path")?;
        if text(root, &["rev-parse", "--show-toplevel"])?.trim_end() != root {
            return Err("unexpected Git root".into());
        }
        let head = text(root, &["rev-parse", "--verify", "HEAD"])?
            .trim()
            .to_owned();
        let (branch, notes_ref) = anchors(root)?;
        let prior = supplied(previous);
        let changes = status(root)?;
        let mut r = Report {
            schema: "aurora.readiness.v1",
            notes_ref,
            file_issues: Issues::new(),
            previous_status: "not supplied",
            changes: Vec::new(),
            intent: format!("INT-{id:03}"),
            lifecycle: lifecycle(id),
            branch,
            head,
            staged: vec![],
            unstaged: vec![],
            untracked: vec![],
            outside_commit: None,
            overlapping_commit: None,
            resume: "No matching commit observed. Review the index and intent history.".into(),
            commit: None,
            release_claimed: None,
            release_exempt: None,
            seal: None,
            seal_trailer: "unknown",
            note_present: None,
            note: "unknown (no matching commit observed)".into(),
            note_sha256: None,
            plan_sha256: input
                .as_ref()
                .ok()
                .map(|b| format!("{:x}", Sha256::digest(b))),
            plan_status: input.as_ref().err().copied().unwrap_or("read"),
            comparison: "unknown",
            unstaged_sha256: Default::default(),
            index_entries_sha256: index_digest(root),
            source_check: "No tracked edits reported. Check test evidence against HEAD.",
            binary_check: String::new(),
            history_check: "Check test and publication evidence against this HEAD.",
            running_core_sha256: digest(Path::new("/proc/self/exe")),
            installed_core_sha256: digest(&paths::bin_dir().join("core")),
            tests: "unknown (not inspected)",
            remote: "unknown (offline inspection)",
            deployment: "unknown (no build comparison)",
            next: "Inspect intent history. An empty index cannot establish completion.",
        };
        for row in changes.split_terminator('\0') {
            let path = row.get(3..).ok_or("invalid Git status row")?;
            let xy = row.as_bytes();
            if row.starts_with("?? ") {
                r.untracked.push(path.into());
            } else {
                if xy[0] != b' ' {
                    r.staged.push(path.into());
                }
                if xy[1] != b' ' {
                    r.unstaged.push(path.into());
                }
            }
        }
        (r.unstaged_sha256, r.file_issues) = worktree(&dir, &r.unstaged);
        r.source_check = if r.index_entries_sha256.is_none()
            || r.unstaged_sha256.values().any(Option::is_none)
        {
            "Incomplete source evidence. Check index, deleted paths, file types, permissions and size limits."
        } else if !r.staged.is_empty() || !r.unstaged.is_empty() {
            "Tracked edits present. Recheck the build and tests for these exact inputs."
        } else {
            r.source_check
        };
        r.binary_check = match (&r.running_core_sha256, &r.installed_core_sha256) {
            (Some(a), Some(b)) if a == b =>
                "Running and installed Core match. Compare with the intended release build.".into(),
            (Some(_), Some(b)) => format!(
                "Running and installed Core differ. Compare installed {} with the intended release build before relying on deployment evidence.",
                &b[..16]
            ),
            _ => "Binary comparison unavailable. Verify both executable paths and permissions.".into(),
        };
        let log = text(
            root,
            &[
                "log",
                "-z",
                "--format=%H%x00%(trailers:key=Intent,valueonly,separator=%x2C)",
                &r.head,
                "--",
            ],
        )?;
        let mut fields = log.split_terminator('\0');
        while let Some(hash) = fields.next() {
            let intents = fields.next().ok_or("incomplete history output")?;
            if !intents.split(',').any(|v| matches_id(v, id)) {
                continue;
            }
            let field = |fmt: &str| text(root, &["log", "-1", fmt, hash, "--"]);
            let body = field("--format=%B")?;
            let count = field("--format=%(trailers:key=Intent,keyonly)")?
                .lines()
                .filter(|s| !s.is_empty())
                .count();
            if !intents.split(',').all(is_intent_id) || intent_lines(&body) > count {
                return Err("ambiguous Intent evidence, inspect trailers".into());
            }
            r.commit = Some(hash.to_owned());
            let seals = field("--format=%(trailers:key=Seal,valueonly,separator=%x2C)")?;
            let n = field("--format=%(trailers:key=Seal,keyonly)")?
                .lines()
                .filter(|v| !v.is_empty())
                .count();
            let release = field("--format=%(trailers:key=Release,valueonly)")?;
            // A release claim cannot excuse an invalid Seal. Keep the note
            // comparison independent even when no unique Seal can be trusted.
            r.seal_trailer = match n {
                0 => "absent",
                1 if is_seal_token(&seals) => "valid",
                1 => "malformed",
                _ => "duplicate",
            };
            let invalid = matches!(r.seal_trailer, "malformed" | "duplicate");
            let claimed = !release.trim().is_empty();
            r.release_claimed = Some(claimed);
            r.release_exempt = Some(claimed && !invalid);
            r.seal = (r.seal_trailer == "valid").then(|| seals.trim().to_owned());
            let notes = text(root, &["notes", "--ref=seals", "list"])?;
            let blob = note_for(&notes, hash);
            r.note_present = Some(blob.is_some());
            let bytes = blob
                .map(|id| read(root, &["cat-file", "blob", id]))
                .transpose()?;
            if let (Ok(candidate), Some(stored)) = (&input, &bytes) {
                r.comparison = if candidate == stored {
                    "match"
                } else {
                    "different"
                };
            }
            r.note_sha256 = bytes.as_ref().map(|b| format!("{:x}", Sha256::digest(b)));
            if invalid {
                r.note = "unverified (invalid Seal trailer)".into();
                r.next = "Inspect the Seal trailers. Preserve all available evidence.";
                break;
            }
            let (note, next) = match check_seal(r.seal.as_deref(), None, bytes.as_deref()) {
                SealCheck::Intact(_) => (
                    "intact",
                    "Review the latest matching commit and any local changes.",
                ),
                SealCheck::Broken { .. } => (
                    "broken",
                    "Compare the stored note with the reviewed plan. Preserve both.",
                ),
                SealCheck::NoNote(_) => (
                    "missing",
                    "Locate the reviewed plan for this commit. Do not repeat the commit.",
                ),
                _ => (
                    "unverified (no Seal)",
                    "Inspect the commit and its release policy.",
                ),
            };
            r.note = note.into();
            r.next = next;
            break;
        }
        // Compare tracked path names only. This cannot establish ownership or cause.
        if let Some(hash) = r.commit.as_deref() {
            let scope = text(
                root,
                &[
                    "diff-tree",
                    "--root",
                    "-m",
                    "-r",
                    "--no-commit-id",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--name-only",
                    "-z",
                    hash,
                    "--",
                ],
            );
            if let Ok(names) = scope {
                let paths: std::collections::BTreeSet<_> = names.split_terminator('\0').collect();
                let dirty: std::collections::BTreeSet<_> =
                    r.staged.iter().chain(&r.unstaged).cloned().collect();
                let (inside, outside) = dirty.into_iter().partition(|p| paths.contains(p.as_str()));
                r.overlapping_commit = Some(inside);
                r.outside_commit = Some(outside);
            }
            if hash != r.head.as_str() {
                r.history_check =
                    "Matching commit behind HEAD. Recheck tests and publication for current HEAD.";
            }
            let position = if hash == r.head.as_str() {
                "at HEAD"
            } else {
                "behind HEAD"
            };
            let index = if r.staged.is_empty() {
                "No staged paths."
            } else {
                "Staged paths remain. Review them separately."
            };
            r.resume = format!("Matching commit {hash} {position}. {index}");
            if r.note == "missing" {
                r.next =
                    "Review the missing note for the identified commit. Do not repeat that commit.";
            }
        }
        if text(root, &["rev-parse", "--verify", "HEAD"])?.trim() != r.head
            || status(root)? != changes
        {
            return Err("checkout changed during inspection, repeat the report".into());
        }
        let (hashes, issues) = worktree(&dir, &r.unstaged);
        if r.unstaged_sha256 != hashes
            || r.file_issues != issues
            || r.index_entries_sha256 != index_digest(root)
            || r.installed_core_sha256 != digest(&paths::bin_dir().join("core"))
        {
            return Err(
                "source, index or installed Core changed during inspection, repeat the report"
                    .into(),
            );
        }
        if input != supplied(plan) {
            return Err("supplied plan changed during inspection, repeat the report".into());
        }
        if matches!(r.seal_trailer, "malformed" | "duplicate") {
            if r.comparison == "different" {
                r.next =
                    "Invalid Seal and differing plan bytes. Preserve both and inspect trailers.";
            }
        } else if r.comparison == "different" {
            r.next = "Supplied plan and stored note differ. Preserve both and review the intended commit.";
        } else if plan.is_some() && input.is_err() {
            r.next = "Check the supplied plan path and file. Comparison unavailable.";
        }
        compare(&mut r, &prior);
        if prior != supplied(previous) {
            return Err("previous report changed during inspection, repeat the report".into());
        }
        let (branch, notes_ref) = anchors(root)?;
        if branch != r.branch || notes_ref != r.notes_ref {
            return Err("branch or Seal notes changed during inspection, repeat the report".into());
        }
        Ok(r)
    }

    fn width(fd: i32) -> usize {
        let mut size = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: TIOCGWINSZ writes into a valid winsize for the duration of this call.
        let rc = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) };
        if rc == 0 && size.ws_col > 0 {
            usize::from(size.ws_col)
        } else {
            80
        }
    }

    // All display cells are printable ASCII. Keep raw values in JSON.
    fn fit(text: &str, cols: usize) -> String {
        let mut rows = Vec::new();
        for line in text.split('\n') {
            let mut ascii = String::new();
            for c in line.chars() {
                if c.is_ascii_graphic() || c == ' ' {
                    ascii.push(c);
                } else {
                    ascii.extend(c.escape_default());
                }
            }
            let mut rest = ascii.as_str();
            while rest.len() > cols {
                let end = rest[..=cols]
                    .rfind(' ')
                    .filter(|i| *i > cols / 2)
                    .unwrap_or(cols);
                rows.push(rest[..end].to_owned());
                rest = rest[end..].strip_prefix(' ').unwrap_or(&rest[end..]);
            }
            rows.push(rest.to_owned());
        }
        rows.join("\n")
    }

    fn summary(r: &Report) -> String {
        let cols = width(libc::STDOUT_FILENO);
        // Keep short labels and their values together when space is limited.
        let pair = |left: String, right: String| {
            let gap = if left.len() + 2 + right.len() <= cols {
                "  "
            } else {
                "\n"
            };
            format!("{left}{gap}{right}")
        };
        let short = |s: &str| s.chars().take(10).collect::<String>();
        let mut lines = vec![
            "AURORA / EXECUTION".to_owned(),
            format!("{}  {}", r.intent, r.lifecycle.escape_debug()),
            format!("{}  HEAD {}", r.branch.escape_debug(), short(&r.head)),
        ];
        match &r.commit {
            Some(c) => {
                let pos = if c == &r.head {
                    "At HEAD"
                } else {
                    "Behind HEAD"
                };
                lines.push(format!("{pos}  {}", short(c)));
                lines.push(pair(
                    format!("Seal trailer {}", r.seal_trailer),
                    format!("Note {}", r.note),
                ));
                if r.note == "missing" {
                    lines.push("Seal unverified".into());
                }
                if r.release_exempt == Some(true) {
                    lines.push("Release exemption reported".into());
                }
            }
            None => lines.push("No matching commit observed".into()),
        }
        lines.push(pair(
            pair(
                format!("Staged {}", r.staged.len()),
                format!("Unstaged {}", r.unstaged.len()),
            ),
            format!("Untracked {}", r.untracked.len()),
        ));
        if !r.staged.is_empty() || !r.unstaged.is_empty() {
            match (&r.outside_commit, &r.overlapping_commit) {
                (Some(a), Some(b)) => lines.push(pair(
                    format!("Outside commit {}", a.len()),
                    format!("Overlap {}", b.len()),
                )),
                _ => lines.push("Commit path comparison unknown".into()),
            }
        }
        if !r.file_issues.is_empty() || r.index_entries_sha256.is_none() {
            lines.push("Source evidence incomplete. See --details.".into());
        }
        if r.plan_status != "not supplied" {
            lines.push(format!(
                "Plan {}  |  Comparison {}",
                r.plan_status, r.comparison
            ));
        }
        if r.previous_status != "not supplied" {
            lines.push(format!("Previous report  {}", r.previous_status));
            lines.extend(r.changes.iter().cloned());
        }
        lines.push(pair("Tests unknown".into(), "Remote unknown".into()));
        lines.push("Deployment unknown".into());
        lines.push(String::new());
        lines.push("NEXT".into());
        if !r.staged.is_empty() {
            lines.push("Review staged work separately.".into());
        }
        if r.note == "missing" {
            lines.push(pair(
                "Check the missing note.".into(),
                "Do not recommit.".into(),
            ));
        } else {
            lines.push(r.next.into());
        }
        if let Some(hash) = &r.commit {
            let cwd = std::env::current_dir().ok();
            if let Some(cmd) = show_command(&paths::core_dir(), cwd.as_deref(), hash, cols) {
                lines.push(cmd);
                lines.push("Shows commit details.".into());
            } else {
                lines.push("Open project root first.".into());
                lines.push("Rerun readiness there.".into());
            }
        }
        lines.push(pair(
            pair("Read-only.".into(), "No approval inferred.".into()),
            "--details for evidence".into(),
        ));
        lines.join("\n")
    }

    fn diagnostic(reason: &str) -> (&'static str, &'static str) {
        if reason == "project directory unavailable" {
            (
                "Project directory unavailable.",
                "Check the project directory and its permissions.",
            )
        } else if reason.contains("changed during inspection") {
            (
                "Evidence changed during inspection.",
                "Repeat the read-only report when changes stop.",
            )
        } else if reason.contains("external Git filter") {
            (
                "Git filter configured. Status withheld.",
                "Review the filter configuration before proceeding.",
            )
        } else if reason.contains("ambiguous Intent") {
            (
                "Ambiguous intent trailers.",
                "Inspect the commit message and intent history.",
            )
        } else {
            (
                "Local evidence unavailable.",
                "Check the checkout and use --details for the cause.",
            )
        }
    }

    fn plain(r: &Report, cols: usize) {
        macro_rules! line {
            ($($arg:tt)*) => {{
                let rendered = format!($($arg)*);
                if cols == 0 { println!("{}", rendered); }
                else { println!("{}", fit(&rendered, cols)); }
            }}
        }
        let value =
            |s: &Option<String>| s.as_deref().unwrap_or("unknown").escape_debug().to_string();
        line!(
            "AURORA / EXECUTION   {}   {}",
            r.intent,
            r.lifecycle.escape_debug()
        );
        line!("Branch  {}\nHEAD    {}", r.branch.escape_debug(), r.head);
        for (label, paths) in [
            ("Staged", &r.staged),
            ("Unstaged", &r.unstaged),
            ("Untracked", &r.untracked),
        ] {
            line!("{label}  {}", paths.len());
            for p in paths {
                line!("  {}", p.escape_debug());
            }
        }
        line!("{}", r.resume);
        for (label, group) in [
            ("Tracked paths outside matching commit", &r.outside_commit),
            (
                "Tracked paths overlapping matching commit",
                &r.overlapping_commit,
            ),
        ] {
            if let Some(paths) = group {
                line!("{label}  {}", paths.len());
                for path in paths {
                    line!("  {}", path.escape_debug());
                }
            } else {
                line!("{label}  unknown");
            }
        }
        let yes = |flag: Option<bool>| match flag {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        };
        line!("Release claimed    {}", yes(r.release_claimed));
        line!("Release exemption  {}", yes(r.release_exempt));
        line!("Seal trailer       {}", r.seal_trailer);
        line!("Note present       {}", yes(r.note_present));
        line!("Seal  {}   Note  {}", value(&r.seal), r.note);
        line!("Note SHA-256       {}", value(&r.note_sha256));
        line!(
            "Plan SHA-256       {} ({})",
            value(&r.plan_sha256),
            r.plan_status
        );
        line!("Plan vs note       {}", r.comparison);
        line!("Running Core SHA   {}", value(&r.running_core_sha256));
        line!("Installed Core SHA {}", value(&r.installed_core_sha256));
        line!(
            "Seal notes ref  {}",
            r.notes_ref.as_deref().unwrap_or("absent")
        );
        for (name, why) in &r.file_issues {
            line!("Unavailable  {}  {}", name.escape_debug(), why);
        }
        line!("Previous report  {}", r.previous_status);
        for change in &r.changes {
            line!("  {change}");
        }
        line!("Index entries SHA  {}", value(&r.index_entries_sha256));
        for (path, digest) in &r.unstaged_sha256 {
            line!("Unstaged SHA  {}  {}", value(digest), path.escape_debug());
        }
        line!(
            "Source  {}\nHistory  {}\nBinary  {}",
            r.source_check,
            r.history_check,
            r.binary_check
        );
        line!(
            "Tests  {}\nRemote  {}\nDeployment  {}",
            r.tests,
            r.remote,
            r.deployment
        );
        line!("Next  {}\nRead-only. No approval inferred.", r.next);
    }

    pub(crate) fn run(
        id: u32,
        json: bool,
        details: bool,
        plan: Option<&Path>,
        previous: Option<&Path>,
    ) -> i32 {
        match collect(id, plan, previous) {
            Ok(report) => {
                if json {
                    println!("{}", serde_json::json!(report));
                } else {
                    use std::io::IsTerminal;
                    let cols = width(libc::STDOUT_FILENO);
                    if details {
                        plain(
                            &report,
                            if std::io::stdout().is_terminal() {
                                cols
                            } else {
                                0
                            },
                        );
                    } else {
                        println!("{}", fit(&summary(&report), cols));
                    }
                }
                0
            }
            Err(reason) => {
                if json {
                    println!(
                        "{}",
                        serde_json::json!({"error": reason, "state": "unknown"})
                    );
                } else {
                    let (cause, action) = diagnostic(&reason);
                    let mut msg =
                        format!("AURORA / EXECUTION\nReadiness unknown\n{cause}\n{action}");
                    if details {
                        msg.push_str(&format!("\nDiagnostic  {}", reason.escape_debug()));
                    }
                    eprintln!("{}", fit(&msg, width(libc::STDERR_FILENO)));
                }
                1
            }
        }
    }
}

use super::findings::Record;
use crate::app::context::AppContext;
use crate::capabilities::Capability;
use crate::errors::{CoreError, CoreResult};
use colored::*;
use std::io::Write;
use std::process::{Command, Stdio};

/// Read from git in `core_root`. Err when git could not run or exited non-zero; Ok is git's
/// stdout, untrimmed.
pub fn git_read(core_root: &str, args: &[&str]) -> Result<String, String> {
    run("git", core_root, args)
}

/// Text from the one spawn below, decoded as git_read always has.
fn run(program: &str, core_root: &str, args: &[&str]) -> Result<String, String> {
    run_bytes(program, core_root, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The one place trace spawns a process. The program is a parameter so a test can prove the
/// could-not-run answer without touching the real git. INT-274: stdout comes back as bytes,
/// because a seal is a hash of exact bytes and a lossy decode could change them.
fn run_bytes(program: &str, core_root: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = if program == "git" {
        crate::git_env::git_scrubbed()
    } else {
        Command::new(program)
    };
    let out = cmd
        .arg("-C")
        .arg(core_root)
        .args(args)
        .output()
        .map_err(|e| format!("{} could not run: {}", program, e))?;
    if !out.status.success() {
        let exit = match out.status.code() {
            Some(code) => format!("exited {}", code),
            None => "was stopped by a signal".to_string(),
        };
        return Err(format!(
            "{} {} {}: {}",
            program,
            args.first().copied().unwrap_or(""),
            exit,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

/// Every finding id a Fixes: trailer names on the current branch, with the commit that named it.
/// Err when git could not be read.
pub fn fixes(core_root: &str) -> Result<Vec<(String, String)>, String> {
    trailers(core_root).map(|t| t.named)
}

/// Every finding id a Refs: trailer names, with the short hash of that commit.
/// Empty until the report reader is built. Err when git could not be read.
pub fn refs(core_root: &str) -> Result<Vec<(String, String)>, String> {
    let text = git_read(
        core_root,
        &[
            "log",
            "--format=%h%x09%(trailers:key=Refs,valueonly,separator=%x2C)",
            "HEAD",
        ],
    )?;
    Ok(split_trailers(&text).named)
}

/// The committer day of the newest commit on HEAD that carries a Release: trailer.
/// None when no such commit exists.
pub fn last_release_day(core_root: &str) -> Result<Option<String>, String> {
    let text = git_read(
        core_root,
        &[
            "log",
            "--format=%cs%x09%(trailers:key=Release,valueonly)",
            "HEAD",
        ],
    )?;
    for line in text.lines() {
        let Some((day, rest)) = line.split_once('\t') else {
            continue;
        };
        if !rest.trim().is_empty() {
            return Ok(Some(day.to_string()));
        }
    }
    Ok(None)
}

/// Every Fixes: value on the current branch, named or not, read once. Err when git could not be
/// read.
pub fn trailers(core_root: &str) -> Result<Trailers, String> {
    let text = git_read(
        core_root,
        &[
            "log",
            "--format=%h%x09%(trailers:key=Fixes,valueonly,separator=%x2C)",
            "HEAD",
        ],
    )?;
    Ok(split_trailers(&text))
}

/// A finding id as ruled 2026-10-04: F- and exactly four digits, nothing after. INT-300 R4: a
/// Fixes value that is anything else names no finding, so prose after an id counts for nothing.
pub(crate) fn is_finding_id(s: &str) -> bool {
    s.len() == 6 && s.starts_with("F-") && s[2..].bytes().all(|b| b.is_ascii_digit())
}

/// INT-386. Finding ids named in a commit message that have no Fixes: or Refs: trailer
/// for that same id. A token is F- and exactly four digits, and the digits are not part
/// of a longer run. Refs: means the commit mentions the finding. It does not fix it, and
/// state_of never reads it.
pub fn unmarked_mentions(message: &str) -> Vec<String> {
    let mut marked = std::collections::HashSet::new();
    for line in message.lines() {
        let trimmed = line.trim();
        let rest = if let Some(rest) = trimmed.strip_prefix("Fixes:") {
            rest
        } else if let Some(rest) = trimmed.strip_prefix("Refs:") {
            rest
        } else {
            continue;
        };
        for value in rest.split(',') {
            let value = value.trim();
            if is_finding_id(value) {
                marked.insert(value.to_string());
            }
        }
    }
    let bytes = message.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 6 <= bytes.len() {
        let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let token = before_ok
            && bytes[i] == b'F'
            && bytes[i + 1] == b'-'
            && bytes[i + 2..i + 6].iter().all(|b| b.is_ascii_digit());
        if token {
            let after = i + 6;
            let longer = after < bytes.len() && bytes[after].is_ascii_digit();
            if !longer {
                let id = message[i..after].to_string();
                if !marked.contains(&id) && !out.contains(&id) {
                    out.push(id);
                }
            }
            i = after;
            continue;
        }
        i += 1;
    }
    out
}

/// One line per commit: the hash, a TAB, then the ids its Fixes: trailers name, comma-separated.
#[allow(dead_code)] // kept: an unwired guard, see INT-394
fn parse_fixes(text: &str) -> Vec<(String, String)> {
    split_trailers(text).named
}

/// The Fixes: values of every commit on the branch, split once by the one reader of them
/// (INT-300 G4, G8). `named` holds each finding id a value names, with its commit. `other` holds
/// each value that names no finding (prose, a short id), with its commit, so `core bug check`
/// can say so instead of the value vanishing.
#[derive(Debug, Default, PartialEq)]
pub struct Trailers {
    pub named: Vec<(String, String)>,
    pub other: Vec<(String, String)>,
}

/// Split the log text once: per line the hash, a TAB, then the values of its Fixes: trailers,
/// comma-separated. A value that is exactly F-NNNN is named. Any other non-empty value is kept in
/// `other` with its commit: never dropped silently and never counted as a fix (R4).
fn split_trailers(text: &str) -> Trailers {
    let mut got = Trailers::default();
    for line in text.lines() {
        if let Some((hash, values)) = line.split_once('\t') {
            for value in values.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let pair = (value.to_string(), hash.to_string());
                if is_finding_id(value) {
                    got.named.push(pair);
                } else {
                    got.other.push(pair);
                }
            }
        }
    }
    got
}

/// A finding's state, derived when asked and never stored (decision 142).
#[derive(Debug, PartialEq)]
pub enum State {
    /// A Fixes: trailer names it; the commits that do.
    Fixed(Vec<String>),
    /// The record says it was closed without a fix, and why.
    Closed(String),
    /// Git was read and nothing fixes it.
    Open,
    /// Git could not be read, so whether it is open is not known.
    Unread(String),
}

/// INT-300 R3: a fix wins over a closure. A commit that names the finding is the stronger fact, so
/// the finding reads Fixed even when its record says closed. Closed is a stored fact: when git
/// cannot be read it still reads Closed, and Open needs git to have answered.
pub fn state_of(record: &Record, fixes: &Result<Vec<(String, String)>, String>) -> State {
    let closed = record.closed_without_fix.as_str();
    let is_closed = closed != "no" && closed != "unknown";
    let named = match fixes {
        Ok(named) => named,
        Err(e) => {
            return if is_closed {
                State::Closed(closed.to_string())
            } else {
                State::Unread(e.clone())
            };
        }
    };
    let by: Vec<String> = named
        .iter()
        .filter(|(id, _)| id == &record.id)
        .map(|(_, hash)| hash.clone())
        .collect();
    if !by.is_empty() {
        State::Fixed(by)
    } else if is_closed {
        State::Closed(closed.to_string())
    } else {
        State::Open
    }
}

fn could_not(message: String) -> CoreError {
    CoreError::Domain {
        domain: "intent".to_string(),
        message: format!("trace could not answer -- {}", message),
    }
}

/// Lines `core intent trace INT-x` prints.
///
/// A live file is known. An id that is only in closed.tsv is known too: its findings
/// print, and one line names `git show <commit>:<path>` for the commit that holds its
/// last text. An id in neither place is "INT-N names no intent in the ledger".
pub fn trace_intent_lines(repo: &std::path::Path, id: &str) -> Result<Vec<String>, String> {
    let intents = repo.join("zero/intents");
    let live = zero_core::ledger::load_from(&intents)
        .iter()
        .any(|file| !file.is_record() && file.id == id);
    let closed = match zero_core::ledger::read_closed(&intents) {
        Ok(index) => index,
        Err(err) if live => zero_core::ledger::ClosedIndex {
            rows: Vec::new(),
            warnings: vec![err],
        },
        Err(err) => {
            return Err(format!(
                "closed.tsv could not be read, so whether INT-{id} is in the ledger is not known: {err}"
            ));
        }
    };
    let row = closed.rows.iter().find(|row| same_intent_id(&row.id, id));
    if !live && row.is_none() {
        return Err(format!("INT-{id} names no intent in the ledger"));
    }
    let records = super::findings::read_records(&intents.join("findings"))?;
    let label = format!("INT-{id}");
    let found: Vec<&Record> = records.iter().filter(|r| r.found_by == label).collect();
    let root = repo.to_string_lossy();
    let fixed_by = fixes(root.as_ref());
    let states: Vec<State> = found.iter().map(|r| state_of(r, &fixed_by)).collect();
    let mut lines = Vec::new();
    for warning in &closed.warnings {
        lines.push(format!("  closed.tsv: {warning}"));
    }
    lines.push(format!(
        "  {} found {} finding{}",
        label.bright_white(),
        found.len(),
        if found.len() == 1 { "" } else { "s" }
    ));
    for (r, s) in found.iter().zip(&states) {
        let state = match s {
            State::Open => "open".yellow().to_string(),
            State::Fixed(by) => format!("fixed by {}", by.join(", ")).green().to_string(),
            State::Closed(why) => format!("closed without a fix: {why}").dimmed().to_string(),
            State::Unread(_) => "not known".red().to_string(),
        };
        lines.push(format!(
            "     {}  {}  {}",
            r.id.bright_white(),
            state,
            r.what
        ));
        lines.push(format!("             at {}", r.at.dimmed()));
    }
    if let Some(row) = row {
        lines.push(format!(
            "  closed {} {}  {}",
            row.status, row.closed, row.title
        ));
        if let Some(reason) = &row.reason {
            lines.push(format!("  Reason: {reason}"));
        }
        lines.push(format!(
            "  last text: {}",
            closed_text_command(repo, &row.last_commit, id)
        ));
    }
    match &fixed_by {
        Ok(_) => {
            let open = states.iter().filter(|s| **s == State::Open).count();
            lines.push(format!("     {open} open"));
            Ok(lines)
        }
        Err(err) => Err(format!(
            "git could not be read, so no finding above is called open: {err}"
        )),
    }
}

pub(crate) fn same_intent_id(row_id: &str, id: &str) -> bool {
    if row_id == id {
        return true;
    }
    match (row_id.parse::<u32>(), id.parse::<u32>()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// `git show <commit>:<path>` for the intent file `id` in `commit`. The path is whatever
/// that commit still stores. When the path cannot be read, the commit is still named.
pub(crate) fn closed_text_command(repo: &std::path::Path, commit: &str, id: &str) -> String {
    let path = repo
        .to_str()
        .and_then(|root| {
            git_read(
                root,
                &["ls-tree", "-r", "--name-only", commit, "--", "zero/intents"],
            )
            .ok()
        })
        .and_then(|text| {
            text.lines().find_map(|line| {
                let line = line.trim();
                history_id(line)
                    .filter(|found| same_intent_id(found, id))
                    .map(|_| line.to_string())
            })
        });
    match path {
        Some(path) => format!("git show {commit}:{path}"),
        None => format!("git show {commit}:<path not in that commit>"),
    }
}

fn history_id(path: &str) -> Option<String> {
    let path = path.trim().trim_matches('"');
    let mut parts = path.split('/');
    if parts.next() != Some("zero") || parts.next() != Some("intents") {
        return None;
    }
    let folder = parts.next()?;
    let file = parts.next()?;
    const FOLDERS: &[&str] = &[
        "future",
        "planned",
        "in-progress",
        "complete",
        "cancelled",
        "open",
    ];
    if parts.next().is_some() || !FOLDERS.contains(&folder) || !file.ends_with(".md") {
        return None;
    }
    let stem = file.strip_suffix(".md")?;
    let (num, rest) = stem.split_once('-')?;
    if rest.is_empty() || num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(num.to_string())
}

/// `core intent trace INT-x` -- every finding INT-x found, and whether each is still open.
/// F-x goes to trace_finding (question b), a commit to trace_commit and a seal to trace_seal (question c).
pub fn trace(ctx: &AppContext, target: &str) -> CoreResult<()> {
    ctx.capabilities.require(
        "intent",
        &[Capability::FilesystemReadHome, Capability::SpawnProcess],
    )?;
    let t = target.trim();
    let id = match target_kind(t) {
        Target::Intent(id) => id,
        Target::Finding(f) => return trace_finding(ctx, &f),
        Target::Commit(c) => return trace_commit(ctx, &c),
        Target::SealOrCommit(s) => return trace_seal(ctx, &s),
        Target::Unknown => {
            return Err(could_not(format!(
                "{} is not an intent (INT-x), a finding (F-x), a commit (7 to 40 hex) or a seal (16 hex)",
                t
            )));
        }
    };
    let lines = trace_intent_lines(std::path::Path::new(&ctx.core_root), &id).map_err(could_not)?;
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// The first 16 hex of sha256 over the plan text -- the Seal rule (Christian, 2026-10-04).
pub fn seal_digest(text: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text)
        .iter()
        .take(8)
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// What the seal on one commit says, re-checked. A commit from before the Seal rule answers as
/// predating it, never as empty (INT-192).
#[derive(Debug, PartialEq)]
pub enum SealCheck {
    /// The plan text kept in refs/notes/seals hashes to the Seal trailer.
    Intact(String),
    /// The kept plan text hashes to something else.
    Broken { seal: String, got: String },
    /// A Seal trailer, but no plan text kept for this commit.
    NoNote(String),
    /// No Seal trailer; a Fingerprint trailer from before the Seal rule. Not re-checkable.
    Legacy(String),
    /// Neither trailer.
    NoSeal,
}

/// Decide the seal from the commit's trailers and the note kept for it.
pub fn check_seal(seal: Option<&str>, fingerprint: Option<&str>, note: Option<&[u8]>) -> SealCheck {
    match seal {
        Some(s) => match note {
            Some(text) => {
                let got = seal_digest(text);
                if got == s {
                    SealCheck::Intact(s.to_string())
                } else {
                    SealCheck::Broken {
                        seal: s.to_string(),
                        got,
                    }
                }
            }
            None => SealCheck::NoNote(s.to_string()),
        },
        None => match fingerprint {
            Some(f) => SealCheck::Legacy(f.to_string()),
            None => SealCheck::NoSeal,
        },
    }
}

/// One trailer's values on one commit, comma-joined. None when the commit has no such trailer.
fn trailer(core_root: &str, hash: &str, key: &str) -> Result<Option<String>, String> {
    let format = format!("--format=%(trailers:key={},valueonly,separator=%x2C)", key);
    let text = git_read(core_root, &["log", "-1", &format, hash])?;
    let value = text.trim();
    Ok(if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    })
}

/// The note blob kept for a commit, from git notes --ref=seals list: the blob, a space, the full
/// commit hash. `hash` may be abbreviated.
fn note_for<'a>(list: &'a str, hash: &str) -> Option<&'a str> {
    list.lines().find_map(|line| {
        let (blob, commit) = line.split_once(' ')?;
        if commit.trim().starts_with(hash) {
            Some(blob)
        } else {
            None
        }
    })
}

/// `core intent trace F-x` -- the finding, and for each commit whose Fixes: names it, that commit
/// and the seal of the plan that produced it, re-checked against refs/notes/seals.
fn trace_finding(ctx: &AppContext, id: &str) -> CoreResult<()> {
    let dir = super::intents_dir(ctx).join("findings");
    let records = super::findings::read_records(&dir).map_err(could_not)?;
    let record = match records.iter().find(|r| r.id == id) {
        Some(r) => r,
        None => {
            return Err(could_not(format!(
                "{} names no finding in {}",
                id,
                dir.display()
            )));
        }
    };
    println!("  {}  {}", record.id.bright_white(), record.what);
    println!("          at {}", record.at.dimmed());
    println!(
        "          found by {} on {}",
        record.found_by, record.found_on
    );
    let core: &str = &ctx.core_root;
    let fixed_by = fixes(core);
    match state_of(record, &fixed_by) {
        State::Open => {
            println!(
                "     {} -- no commit on HEAD carries Fixes: {}",
                "open".yellow(),
                id
            );
            Ok(())
        }
        State::Closed(why) => {
            println!("     {}: {}", "closed without a fix".dimmed(), why);
            Ok(())
        }
        State::Unread(e) => Err(could_not(format!(
            "git could not be read, so whether {} is fixed is not known: {}",
            id, e
        ))),
        State::Fixed(hashes) => {
            let notes = seal_notes(core)
                .map_err(|e| could_not(format!("the seal notes could not be read: {}", e)))?;
            for hash in &hashes {
                let subject = git_read(core, &["log", "-1", "--format=%s", hash.as_str()])
                    .map_err(could_not)?;
                let check = check_commit_seal(core, &notes, hash).map_err(could_not)?;
                println!(
                    "     {} {}  {}",
                    "fixed by".green(),
                    hash.bright_white(),
                    subject.trim()
                );
                println!("          {}", seal_line(check));
            }
            Ok(())
        }
    }
}

/// How a trace target reads, by its shape alone.
#[derive(Debug, PartialEq)]
pub enum Target {
    /// INT-x, or bare digits shorter than a commit hash.
    Intent(String),
    /// F-x.
    Finding(String),
    /// 16 hex: a seal if a commit on HEAD carries it, else tried as a commit.
    SealOrCommit(String),
    /// 7 to 40 hex.
    Commit(String),
    /// None of the above.
    Unknown,
}

pub fn target_kind(t: &str) -> Target {
    let t = t.trim();
    if t.starts_with("F-") {
        return Target::Finding(t.to_string());
    }
    let id = t.strip_prefix("INT-").unwrap_or(t);
    let digits = !id.is_empty() && id.chars().all(|c| c.is_ascii_digit());
    if digits && (t.starts_with("INT-") || id.len() < 7) {
        return Target::Intent(id.to_string());
    }
    let hex = !t.is_empty() && t.chars().all(|c| c.is_ascii_hexdigit());
    if hex && t.len() == 16 {
        return Target::SealOrCommit(t.to_lowercase());
    }
    if hex && (7..=40).contains(&t.len()) {
        return Target::Commit(t.to_string());
    }
    Target::Unknown
}

/// A trailer list as a reader writes it: one space after each comma. git joins values with a bare
/// comma.
fn spaced(list: &str) -> String {
    list.split(',')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line saying what a commit's seal is, re-checked.
fn seal_line(check: SealCheck) -> String {
    match check {
        SealCheck::Intact(s) => format!(
            "seal {} intact -- the plan text kept in refs/notes/seals hashes to it",
            s
        )
        .green()
        .to_string(),
        SealCheck::Broken { seal, got } => format!(
            "seal {} BROKEN -- the plan text kept in refs/notes/seals hashes to {}",
            seal, got
        )
        .red()
        .to_string(),
        SealCheck::NoNote(s) => format!(
            "seal {} recorded, but no plan text is kept in refs/notes/seals, so it cannot be re-checked",
            s
        )
        .yellow()
        .to_string(),
        SealCheck::Legacy(f) => {
            format!("predates the Seal rule: Fingerprint {}, not re-checkable", spaced(&f))
                .dimmed()
                .to_string()
        }
        SealCheck::NoSeal => "no seal recorded on this commit".yellow().to_string(),
    }
}

/// The seal notes: one line per kept plan, the note blob, a space, the full commit hash. A repository
/// with no notes answers an empty list; git that cannot be read answers Err.
pub fn seal_notes(core_root: &str) -> Result<String, String> {
    git_read(core_root, &["notes", "--ref=seals", "list"])
}

/// A commit's seal, re-checked against the plan text kept for it.
pub fn check_commit_seal(core_root: &str, notes: &str, hash: &str) -> Result<SealCheck, String> {
    let seal = trailer(core_root, hash, "Seal")?;
    let fingerprint = trailer(core_root, hash, "Fingerprint")?;
    let note = match note_for(notes, hash) {
        Some(blob) => Some(git_read(core_root, &["cat-file", "-p", blob])?),
        None => None,
    };
    Ok(check_seal(
        seal.as_deref(),
        fingerprint.as_deref(),
        note.as_deref().map(str::as_bytes),
    ))
}

/// The abbreviated hash and subject of one commit. Err when git cannot show it.
fn commit_header(core_root: &str, rev: &str) -> Result<(String, String), String> {
    let text = git_read(core_root, &["log", "-1", "--format=%h%x09%s", rev])?;
    match text.trim().split_once('\t') {
        Some((h, s)) => Ok((h.to_string(), s.to_string())),
        None => Err(format!("git log gave no header for {}", rev)),
    }
}

/// Every seal on the current branch with the commit that carries it. The log line has the
/// same shape as Fixes:, and parse_fixes keeps only F-NNNN, so a 16-hex seal was dropped
/// (F-0116). A value counts when is_seal_token accepts it. Err when git cannot be read.
fn seal_commits(core_root: &str) -> Result<Vec<(String, String)>, String> {
    let text = git_read(
        core_root,
        &[
            "log",
            "--format=%h%x09%(trailers:key=Seal,valueonly,separator=%x2C)",
            "HEAD",
        ],
    )?;
    Ok(parse_seals(&text))
}

/// One line per commit: the hash, a TAB, then its Seal values, comma-separated. A value is
/// kept only when it is 16 lowercase hex, the same rule as the commit-msg guard.
fn parse_seals(text: &str) -> Vec<(String, String)> {
    let mut got = Vec::new();
    for line in text.lines() {
        if let Some((hash, values)) = line.split_once('\t') {
            for value in values.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if is_seal_token(value) {
                    got.push((value.to_string(), hash.to_string()));
                }
            }
        }
    }
    got
}

/// Print each finding id a trailer names, with what its record says. Returns how many it printed.
fn print_named(label: &str, ids: Option<&str>, records: &[Record]) -> usize {
    let mut n = 0;
    for id in ids
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        n += 1;
        let what = records
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.what.as_str())
            .unwrap_or("names a finding with no record");
        println!("     {:<8} {}  {}", label, id.bright_white(), what);
    }
    n
}

/// `core intent trace <commit>` -- question c: the intent and the findings a commit names, and its
/// seal re-checked.
fn trace_commit(ctx: &AppContext, rev: &str) -> CoreResult<()> {
    let core: &str = &ctx.core_root;
    let (hash, subject) = commit_header(core, rev)
        .map_err(|e| could_not(format!("git could not show {}: {}", rev, e)))?;
    let intent = trailer(core, &hash, "Intent").map_err(could_not)?;
    let fixes_ids = trailer(core, &hash, "Fixes").map_err(could_not)?;
    let finding_ids = trailer(core, &hash, "Finding").map_err(could_not)?;
    let notes = seal_notes(core)
        .map_err(|e| could_not(format!("the seal notes could not be read: {}", e)))?;
    let check = check_commit_seal(core, &notes, &hash).map_err(could_not)?;
    let dir = super::intents_dir(ctx).join("findings");
    let records = super::findings::read_records(&dir).map_err(could_not)?;
    println!("  {}  {}", hash.bright_white(), subject);
    match &intent {
        Some(i) => println!("     intent   {}", spaced(i)),
        None => println!(
            "     intent   {}",
            "no Intent trailer -- trailers are the rule from 8c4c4c15 (2026-09-28)".dimmed()
        ),
    }
    let named = print_named("fixes", fixes_ids.as_deref(), &records)
        + print_named("touches", finding_ids.as_deref(), &records);
    if named == 0 {
        println!("     findings none named by a Fixes: or Finding: trailer");
    }
    println!("     {}", seal_line(check));
    Ok(())
}

/// `core intent trace <seal>` -- the commit that carries the seal, traced as question c. A 16-hex
/// value no commit on HEAD carries as a seal is tried as a commit, and says so.
fn trace_seal(ctx: &AppContext, value: &str) -> CoreResult<()> {
    let core: &str = &ctx.core_root;
    let seals = seal_commits(core)
        .map_err(|e| could_not(format!("the seals on HEAD could not be read: {}", e)))?;
    let carriers: Vec<&String> = seals
        .iter()
        .filter(|(s, _)| s == value)
        .map(|(_, h)| h)
        .collect();
    if carriers.is_empty() {
        println!("  {} is no seal on HEAD; tracing it as a commit", value);
        return trace_commit(ctx, value);
    }
    for hash in carriers {
        trace_commit(ctx, hash)?;
    }
    Ok(())
}

/// INT-274: one row of `core intent seals` -- what one commit claims, and its seal re-checked.
#[derive(Debug, PartialEq)]
pub struct SealRow {
    pub hash: String,
    pub date: String,
    pub intent: Option<String>,
    pub subject: String,
    pub check: SealCheck,
}

/// The field separator in the walk's git log read (git writes it as %x1f).
const UNIT: char = '\u{1f}';

/// One commit's header from the walk's git log read.
struct Head {
    full: String,
    hash: String,
    date: String,
    intent: Option<String>,
    seal: Option<String>,
    fingerprint: Option<String>,
    subject: String,
}

/// The walk's commit read (INT-274 G7): `n` commits from HEAD, NUL between commits, the subject
/// last. The plan note is NOT read here. %N is git's display of a note, not its bytes: measured
/// 2026-10-05, it drops a trailing blank line and adds a missing final newline, and reading it
/// called four intact seals on 0-core broken. A seal is a hash of the exact bytes.
fn walk_text(core_root: &str, n: usize) -> Result<String, String> {
    let count = format!("-n{}", n);
    git_read(
        core_root,
        &[
            "log",
            "-z",
            count.as_str(),
            "--format=%H%x1f%h%x1f%cs%x1f%(trailers:key=Intent,valueonly,separator=%x2C)%x1f%(trailers:key=Seal,valueonly,separator=%x2C)%x1f%(trailers:key=Fingerprint,valueonly,separator=%x2C)%x1f%s",
            "HEAD",
        ],
    )
}

/// One header per record of walk_text. Err when a record does not have its seven fields.
fn parse_heads(text: &str) -> Result<Vec<Head>, String> {
    fn some(s: &str) -> Option<String> {
        let s = s.trim();
        if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        }
    }
    let mut heads = Vec::new();
    for record in text.split('\0').filter(|r| !r.trim().is_empty()) {
        let f: Vec<&str> = record.splitn(7, UNIT).collect();
        if f.len() != 7 {
            return Err(format!(
                "git log gave a record with {} fields, not 7, beginning {:?}",
                f.len(),
                record.chars().take(40).collect::<String>()
            ));
        }
        heads.push(Head {
            full: f[0].trim().to_string(),
            hash: f[1].to_string(),
            date: f[2].to_string(),
            intent: some(f[3]),
            seal: some(f[4]),
            fingerprint: some(f[5]),
            subject: f[6].to_string(),
        });
    }
    Ok(heads)
}

/// Blob sizes from `git ls-tree -r -l` of the notes tree: oid to size in bytes.
fn parse_sizes(tree: &str) -> std::collections::HashMap<String, usize> {
    tree.lines()
        .filter_map(|line| {
            let (meta, _path) = line.split_once('\t')?;
            let f: Vec<&str> = meta.split_whitespace().collect();
            if f.len() == 4 && f[1] == "blob" {
                Some((f[2].to_string(), f[3].parse().ok()?))
            } else {
                None
            }
        })
        .collect()
}

/// The exact bytes of the plan note kept for each commit, in at most three git reads whatever the
/// window: the notes list, the blob sizes in the notes tree, and one `git show` of the blobs split
/// by those sizes. `git show` of a blob is its raw bytes (measured 2026-10-05: the concatenation
/// equals `cat-file -p` of each, a trailing blank line and a missing final newline included).
fn note_bytes(core_root: &str, commits: &[&str]) -> Result<Vec<Option<Vec<u8>>>, String> {
    let list = seal_notes(core_root)?;
    let blobs: Vec<Option<String>> = commits
        .iter()
        .map(|c| note_for(&list, c).map(str::to_string))
        .collect();
    let mut wanted: Vec<&str> = Vec::new();
    for b in blobs.iter().flatten() {
        if !wanted.contains(&b.as_str()) {
            wanted.push(b.as_str());
        }
    }
    if wanted.is_empty() {
        return Ok(blobs.iter().map(|_| None).collect());
    }
    let sizes = parse_sizes(&git_read(
        core_root,
        &["ls-tree", "-r", "-l", "refs/notes/seals"],
    )?);
    let mut args: Vec<&str> = vec!["show"];
    args.extend(wanted.iter().copied());
    let shown = run_bytes("git", core_root, &args)?;
    let mut bytes: std::collections::HashMap<&str, Vec<u8>> = std::collections::HashMap::new();
    let mut at = 0;
    for blob in &wanted {
        let size = *sizes
            .get(*blob)
            .ok_or_else(|| format!("note blob {} has no size in refs/notes/seals", blob))?;
        if at + size > shown.len() {
            return Err(format!(
                "git show gave {} bytes, fewer than the notes tree sizes",
                shown.len()
            ));
        }
        bytes.insert(*blob, shown[at..at + size].to_vec());
        at += size;
    }
    if at != shown.len() {
        return Err(format!(
            "git show gave {} bytes; the notes tree sizes add to {}",
            shown.len(),
            at
        ));
    }
    Ok(blobs
        .iter()
        .map(|b| b.as_deref().and_then(|b| bytes.get(b).cloned()))
        .collect())
}

/// The last `n` commits on HEAD in `core_root`, each seal re-checked against the exact bytes of
/// its kept plan. Err when git cannot be read.
pub fn walk(core_root: &str, n: usize) -> Result<Vec<SealRow>, String> {
    let heads = parse_heads(&walk_text(core_root, n)?)?;
    let fulls: Vec<&str> = heads.iter().map(|h| h.full.as_str()).collect();
    let notes = note_bytes(core_root, &fulls)?;
    Ok(heads
        .into_iter()
        .zip(notes)
        .map(|(h, note)| SealRow {
            hash: h.hash,
            date: h.date,
            intent: h.intent,
            subject: h.subject,
            check: check_seal(h.seal.as_deref(), h.fingerprint.as_deref(), note.as_deref()),
        })
        .collect())
}

/// Does an Intent: trailer (comma-joined) name intent `id`? INT-x and bare x both count.
fn names_intent(trailer: Option<&str>, id: &str) -> bool {
    trailer
        .map(|t| {
            t.split(',')
                .map(str::trim)
                .any(|v| v.strip_prefix("INT-").unwrap_or(v) == id)
        })
        .unwrap_or(false)
}

/// INT-274 exit: 1 if any seal in the window is broken, else 2 if any names a plan that is not
/// kept, else 0. Legacy and unsealed are shown, never failed.
pub fn seals_exit(rows: &[SealRow]) -> i32 {
    if rows
        .iter()
        .any(|r| matches!(r.check, SealCheck::Broken { .. }))
    {
        1
    } else if rows.iter().any(|r| matches!(r.check, SealCheck::NoNote(_))) {
        2
    } else {
        0
    }
}

/// `core intent seals [-n N] [--intent INT-x]` -- INT-274. Every seal in the last N commits on
/// HEAD, re-checked by check_seal from one git read. Exit 0 nothing broken or unproven, 1 a seal is
/// broken, 2 a seal names a plan that is not kept, 3 could not answer. The domain owns its exit,
/// as `core fingerprint show` does, so a refusal is never read as a broken seal.
pub fn seals(ctx: &AppContext, n: &str, intent: Option<&str>) -> CoreResult<()> {
    let code = match seals_answer(ctx, n, intent) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{} {}", "\u{2717}".bright_red(), e);
            3
        }
    };
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn seals_answer(ctx: &AppContext, n: &str, intent: Option<&str>) -> Result<i32, String> {
    ctx.capabilities
        .require(
            "intent",
            &[Capability::FilesystemReadHome, Capability::SpawnProcess],
        )
        .map_err(|e| e.to_string())?;
    let count: usize = match n.trim().parse() {
        Ok(c) if c > 0 => c,
        _ => {
            return Err(format!(
                "seals could not answer -- -n {} is not a count of commits (1 or more)",
                n
            ))
        }
    };
    let wanted = match intent {
        None => None,
        Some(t) => {
            let t = t.trim();
            let id = t.strip_prefix("INT-").unwrap_or(t).to_string();
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
                return Err(format!(
                    "seals could not answer -- {} is not an intent (INT-x or x)",
                    t
                ));
            }
            if !super::load_all(ctx).iter().any(|i| i.id == id) {
                return Err(format!(
                    "seals could not answer -- INT-{} names no intent in the ledger",
                    id
                ));
            }
            Some(id)
        }
    };
    let rows = walk(&ctx.core_root, count)
        .map_err(|e| format!("seals could not answer -- git could not be read: {}", e))?;
    Ok(print_seals(rows, count, wanted.as_deref()))
}

/// Print the table, newest first, with a reason line under broken, no plan and legacy. Returns the
/// exit code for the rows printed.
fn print_seals(rows: Vec<SealRow>, count: usize, wanted: Option<&str>) -> i32 {
    let rows: Vec<SealRow> = match wanted {
        Some(id) => rows
            .into_iter()
            .filter(|r| names_intent(r.intent.as_deref(), id))
            .collect(),
        None => rows,
    };
    if rows.is_empty() {
        match wanted {
            Some(id) => println!("  no commit in the last {} on HEAD names INT-{}", count, id),
            None => println!("  no commits on HEAD"),
        }
        return 0;
    }
    let code = seals_exit(&rows);
    println!(
        "{}",
        format!(
            "  {:<10}  {:<9}  {:<9}  {:<16}  {:<8}  {}",
            "date", "commit", "intent", "seal", "verdict", "subject"
        )
        .dimmed()
    );
    for r in rows {
        let intent = r
            .intent
            .as_deref()
            .map(spaced)
            .unwrap_or_else(|| "-".to_string());
        let (seal, word) = match &r.check {
            SealCheck::Intact(s) => (s.clone(), format!("{:<8}", "sealed").green().to_string()),
            SealCheck::Broken { seal, .. } => {
                (seal.clone(), format!("{:<8}", "broken").red().to_string())
            }
            SealCheck::NoNote(s) => (s.clone(), format!("{:<8}", "no plan").yellow().to_string()),
            SealCheck::Legacy(f) => (spaced(f), format!("{:<8}", "legacy").dimmed().to_string()),
            SealCheck::NoSeal => (
                "-".to_string(),
                format!("{:<8}", "unsealed").dimmed().to_string(),
            ),
        };
        println!(
            "  {:<10}  {:<9}  {:<9}  {:<16}  {}  {}",
            r.date, r.hash, intent, seal, word, r.subject
        );
        if !matches!(r.check, SealCheck::Intact(_) | SealCheck::NoSeal) {
            println!("              {}", seal_line(r.check));
        }
    }
    code
}

/// INT-306: what a commit message's trailers require, before the commit object exists.
/// `commit-msg` applies the same rules and does not call this: the hook must not need cargo.
/// A message with no `Intent: INT-xxx` trailer is left alone.
#[derive(Debug, PartialEq, Clone)]
#[allow(dead_code)] // kept: an unwired guard, see INT-394
pub enum MessageGate {
    /// No Intent: INT-xxx trailer.
    Untouched,
    /// Intent: and a Seal: of 16 lowercase hex.
    Sealed,
    /// Intent: and a non-empty Release: trailer. The check says so.
    Exempt(String),
    /// Intent: and neither a 16-hex Seal: nor a Release:.
    Refused { intent: String },
    /// Intent:, a real Seal:, and a finding token with no Fixes: or Refs: for that id.
    Unmarked { ids: Vec<String> },
}

/// True when a trailer value is `INT-` and digits, the form the guard requires.
fn is_intent_id(value: &str) -> bool {
    let Some(rest) = value.trim().strip_prefix("INT-") else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// True when a trailer value is exactly 16 lowercase hex.
fn is_seal_token(value: &str) -> bool {
    let value = value.trim();
    value.len() == 16
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Lines after the subject that start with the Intent key, matched as git matches a key: any
/// case, blanks allowed before the colon. INT-398 R1: more of these than Intent trailers means
/// an Intent: line git does not read as a trailer (above a --- line, in an earlier paragraph,
/// among prose), a claim no check would see. The hook counts the same lines.
fn intent_lines(text: &str) -> usize {
    text.lines()
        .skip(1)
        .filter(|line| {
            let bytes = line.as_bytes();
            bytes.len() > 6
                && bytes[..6].eq_ignore_ascii_case(b"intent")
                && bytes[6..].iter().find(|b| **b != b' ' && **b != b'\t') == Some(&b':')
        })
        .count()
}

/// Trailers git would keep, as `git interpret-trailers --parse --no-divider` prints them.
/// INT-398 R1: --no-divider, so a --- line does not end the message and this reads the same
/// last paragraph as git log %(trailers).
#[allow(dead_code)] // kept: an unwired guard, see INT-394
fn interpret_trailers(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut child = Command::new("git")
        .args(["interpret-trailers", "--parse", "--no-divider"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git interpret-trailers could not run: {e}"))?;
    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or("git interpret-trailers took no stdin")?;
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("could not write the message: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("git interpret-trailers could not be read: {e}"))?;
    if !out.status.success() {
        let code = out
            .status
            .code()
            .map_or("by signal".to_string(), |c| c.to_string());
        return Err(format!(
            "git interpret-trailers exited {}: {}",
            code,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut pairs = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some((key, value)) = line.split_once(':') {
            pairs.push((key.trim().to_string(), value.trim().to_string()));
        }
    }
    Ok(pairs)
}

/// What the commit-msg hook decides. The hook is a shell script and does not call this;
/// the two must agree, and g5_commit_msg_hook runs the script.
#[allow(dead_code)] // kept: an unwired guard, see INT-394
pub fn commit_message_gate(text: &str) -> Result<MessageGate, String> {
    let mut intent: Option<String> = None;
    let mut sealed = false;
    let mut intent_bad = false;
    let mut intent_count = 0;
    let mut seal_count = 0;
    let mut release: Option<String> = None;
    for (key, value) in interpret_trailers(text)? {
        match key.to_ascii_lowercase().as_str() {
            "intent" => {
                intent_count += 1;
                intent_bad |= !value.split(',').all(is_intent_id);
                intent = Some(value);
            }
            "seal" => {
                seal_count += 1;
                sealed = is_seal_token(&value);
            }
            "release" if release.is_none() && !value.trim().is_empty() => {
                release = Some(value.trim().to_string());
            }
            _ => {}
        }
    }
    if intent_lines(text) > intent_count {
        return Ok(MessageGate::Refused {
            intent: intent.unwrap_or_default(),
        });
    }
    let Some(intent) = intent else {
        return Ok(MessageGate::Untouched);
    };
    if intent_bad || seal_count > 1 || (seal_count == 1 && !sealed) {
        return Ok(MessageGate::Refused { intent });
    }
    if let Some(release) = release {
        return Ok(MessageGate::Exempt(release));
    }
    if !sealed {
        return Ok(MessageGate::Refused { intent });
    }
    // INT-386. The same tokens as the hook: unmarked_mentions, not a second copy.
    let unmarked = unmarked_mentions(text);
    if !unmarked.is_empty() {
        return Ok(MessageGate::Unmarked { ids: unmarked });
    }
    Ok(MessageGate::Sealed)
}

/// One commit a range check looked at, because it carries Intent:.
#[derive(Debug, PartialEq, Clone)]
pub struct IntentRangeRow {
    pub hash: String,
    pub subject: String,
    pub verdict: IntentRangeVerdict,
}

/// The check_seal verdict, plus the release exemption. Legacy is a Fingerprint with no Seal.
#[derive(Debug, PartialEq, Clone)]
pub enum IntentRangeVerdict {
    MalformedIntent,
    MalformedSeal,
    Intact,
    Exempt,
    NoSeal,
    NoNote,
    Broken,
    Legacy,
}

/// The rows a range produced, and whether any of them fail the push.
#[derive(Debug, PartialEq)]
pub struct IntentRangeReport {
    pub rows: Vec<IntentRangeRow>,
    pub failed: bool,
}

fn names_an_intent(intent: &Option<String>) -> bool {
    intent
        .as_deref()
        .map(|value| value.split(',').map(str::trim).all(is_intent_id))
        .unwrap_or(false)
}

/// Each commit in a git rev-list range that carries Intent:. Intact passes. A Release:
/// trailer is exempt and does not ask the note. NoSeal, NoNote, Broken and Legacy fail.
/// Commits with no Intent: are left out. The verdict is check_seal; this does not hash.
pub fn check_intent_range(core_root: &str, rev_args: &[&str]) -> Result<IntentRangeReport, String> {
    if rev_args.is_empty() {
        return Err("seals check needs a rev-list range".to_string());
    }
    let mut args = vec!["rev-list", "--reverse"];
    args.extend(rev_args);
    let list = git_read(core_root, &args)?;
    let notes = seal_notes(core_root)?;
    let mut rows = Vec::new();
    let mut failed = false;
    for hash in list.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let intent_keys = git_read(
            core_root,
            &["log", "-1", "--format=%(trailers:key=Intent,keyonly)", hash],
        )?;
        let key_count = intent_keys.lines().filter(|l| !l.trim().is_empty()).count();
        // INT-398 R1: an Intent: line git does not read as a trailer is malformed, not absent.
        let body = git_read(core_root, &["log", "-1", "--format=%B", hash])?;
        let outside = intent_lines(&body) > key_count;
        if key_count == 0 && !outside {
            continue;
        }
        let intent = trailer(core_root, hash, "Intent")?;
        let seal = trailer(core_root, hash, "Seal")?;
        let seal_keys = git_read(
            core_root,
            &["log", "-1", "--format=%(trailers:key=Seal,keyonly)", hash],
        )?;
        let (abbr, subject) = commit_header(core_root, hash)?;
        let release = trailer(core_root, hash, "Release")?;
        let verdict = if outside || !names_an_intent(&intent) {
            failed = true;
            IntentRangeVerdict::MalformedIntent
        } else if !seal_keys.trim().is_empty() && !seal.as_deref().is_some_and(is_seal_token) {
            failed = true;
            IntentRangeVerdict::MalformedSeal
        } else if release
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
        {
            IntentRangeVerdict::Exempt
        } else {
            match check_commit_seal(core_root, &notes, hash)? {
                SealCheck::Intact(_) => IntentRangeVerdict::Intact,
                SealCheck::NoSeal => {
                    failed = true;
                    IntentRangeVerdict::NoSeal
                }
                SealCheck::NoNote(_) => {
                    failed = true;
                    IntentRangeVerdict::NoNote
                }
                SealCheck::Broken { .. } => {
                    failed = true;
                    IntentRangeVerdict::Broken
                }
                SealCheck::Legacy(_) => {
                    failed = true;
                    IntentRangeVerdict::Legacy
                }
            }
        };
        rows.push(IntentRangeRow {
            hash: abbr,
            subject,
            verdict,
        });
    }
    Ok(IntentRangeReport { rows, failed })
}

/// The line `core intent seals check` prints. An exemption says so.
pub fn intent_range_line(row: &IntentRangeRow) -> String {
    let word = match row.verdict {
        IntentRangeVerdict::MalformedIntent => "MalformedIntent",
        IntentRangeVerdict::MalformedSeal => "MalformedSeal",
        IntentRangeVerdict::Intact => "intact",
        IntentRangeVerdict::Exempt => "exempt (release)",
        IntentRangeVerdict::NoSeal => "NoSeal",
        IntentRangeVerdict::NoNote => "NoNote",
        IntentRangeVerdict::Broken => "Broken",
        IntentRangeVerdict::Legacy => "Legacy",
    };
    format!("{} {}", row.hash, word)
}

/// `core intent seals check <range>`. Exit 0 when every Intent commit is intact or
/// exempt, 1 when one is not, 3 when the range could not be read.
pub fn seals_check(ctx: &AppContext, range: &[String]) -> CoreResult<()> {
    let args: Vec<&str> = range.iter().map(String::as_str).collect();
    let report = (|| {
        ctx.capabilities
            .require(
                "intent",
                &[Capability::FilesystemReadHome, Capability::SpawnProcess],
            )
            .map_err(|e| e.to_string())?;
        check_intent_range(&ctx.core_root, &args)
    })();
    match report {
        Ok(report) => {
            if report.rows.is_empty() {
                println!("  no commit in the range carries Intent:");
            }
            for row in &report.rows {
                let line = intent_range_line(row);
                match row.verdict {
                    IntentRangeVerdict::Intact => println!("{}", line.green()),
                    IntentRangeVerdict::Exempt => println!("{}", line.yellow()),
                    _ => println!("{}", line.red()),
                }
            }
            if report.failed {
                std::process::exit(1);
            }
            Ok(())
        }
        Err(e) => {
            eprintln!("{} {}", "\u{2717}".bright_red(), e);
            std::process::exit(3);
        }
    }
}

/// INT-274 G3 and G6: a real repository in a temp directory, one commit per verdict, walked by the
/// same function the command uses. The real refs/notes/seals is never touched.
#[cfg(test)]
mod seals_tests {
    use super::{names_intent, parse_heads, seal_digest, seals_exit, walk, SealCheck};

    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &str, args: &[&str]) {
        let st = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=int274",
                "-c",
                "user.email=int274@localhost",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .status()
            .expect("git runs");
        assert!(st.success(), "fixture git {:?} failed", args);
    }

    fn fixture() -> Fixture {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("int274-fixture-{}-{}", std::process::id(), nanos));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let f = Fixture(dir);
        let d = f.0.to_str().expect("utf-8 temp path").to_string();
        git(&d, &["init", "-q"]);
        let plan = b"plan A\n\ta tab and a \x1f unit separator\n";
        let altered = b"plan C, altered after review\n";
        std::fs::write(f.0.join("plan-a"), plan).expect("plan a");
        std::fs::write(f.0.join("plan-c"), altered).expect("plan c");
        let seal_a = format!("Seal: {}", seal_digest(plan));
        let seal_b = format!("Seal: {}", seal_digest(b"plan B\n"));
        let seal_c = format!("Seal: {}", seal_digest(b"plan C\n"));
        let plan_a = f.0.join("plan-a").to_str().unwrap().to_string();
        let plan_c = f.0.join("plan-c").to_str().unwrap().to_string();
        git(&d, &["commit", "-q", "--allow-empty", "-m", "unsealed"]);
        git(
            &d,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "legacy",
                "--trailer",
                "Fingerprint: ce3dd6c2176c585a",
            ],
        );
        git(
            &d,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "no plan",
                "--trailer",
                &seal_b,
            ],
        );
        git(
            &d,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "broken",
                "--trailer",
                &seal_c,
                "--trailer",
                "Intent: INT-7",
            ],
        );
        git(&d, &["notes", "--ref=seals", "add", "-F", &plan_c, "HEAD"]);
        git(
            &d,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "sealed",
                "--trailer",
                &seal_a,
                "--trailer",
                "Intent: INT-7",
            ],
        );
        git(&d, &["notes", "--ref=seals", "add", "-F", &plan_a, "HEAD"]);
        f
    }

    #[test]
    fn the_walk_gives_all_five_verdicts_newest_first() {
        let f = fixture();
        let rows = walk(f.0.to_str().unwrap(), 10).expect("fixture walks");
        let subjects: Vec<&str> = rows.iter().map(|r| r.subject.as_str()).collect();
        assert_eq!(
            subjects,
            ["sealed", "broken", "no plan", "legacy", "unsealed"]
        );
        assert!(
            matches!(rows[0].check, SealCheck::Intact(_)),
            "{:?}",
            rows[0]
        );
        assert!(
            matches!(rows[1].check, SealCheck::Broken { .. }),
            "{:?}",
            rows[1]
        );
        assert!(
            matches!(rows[2].check, SealCheck::NoNote(_)),
            "{:?}",
            rows[2]
        );
        assert_eq!(
            rows[3].check,
            SealCheck::Legacy("ce3dd6c2176c585a".to_string())
        );
        assert_eq!(rows[4].check, SealCheck::NoSeal);
        assert_eq!(rows[0].intent.as_deref(), Some("INT-7"));
    }

    #[test]
    fn the_exit_is_the_worst_row() {
        let f = fixture();
        let rows = walk(f.0.to_str().unwrap(), 10).expect("fixture walks");
        assert_eq!(seals_exit(&rows), 1, "a broken seal exits 1");
        let rows = walk(f.0.to_str().unwrap(), 10).expect("fixture walks");
        let without_broken: Vec<_> = rows.into_iter().filter(|r| r.subject != "broken").collect();
        assert_eq!(
            seals_exit(&without_broken),
            2,
            "a seal with no kept plan exits 2"
        );
        let rows = walk(f.0.to_str().unwrap(), 10).expect("fixture walks");
        let clean: Vec<_> = rows
            .into_iter()
            .filter(|r| r.subject != "broken" && r.subject != "no plan")
            .collect();
        assert_eq!(seals_exit(&clean), 0, "sealed, legacy and unsealed exit 0");
    }

    fn git_out(dir: &str, args: &[&str]) -> String {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "fixture git {:?} failed", args);
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// INT-274 regression -- the class, not the example. git's %N is a display of a note, not its
    /// bytes: it drops a trailing blank line and adds a missing final newline. A walk that hashed %N
    /// called four intact seals on 0-core broken (20804eaf, 3492c26f, cb1dbe90, d5a65703). These
    /// notes are written raw (hash-object --no-filters, notes add -C) so git cannot clean them first.
    #[test]
    fn a_note_git_would_display_differently_still_hashes_exactly() {
        let f = fixture();
        let d = f.0.to_str().unwrap().to_string();
        let bodies: [&[u8]; 3] = [
            b"ends in a blank line\n\n",
            b"no final newline",
            b"crlf\r\nand a blank line\r\n\r\n",
        ];
        for (i, body) in bodies.iter().enumerate() {
            let p = f.0.join(format!("raw-{}", i));
            std::fs::write(&p, body).expect("raw note");
            let blob = git_out(
                &d,
                &["hash-object", "-w", "--no-filters", p.to_str().unwrap()],
            );
            let seal = format!("Seal: {}", seal_digest(body));
            let subject = format!("raw {}", i);
            git(
                &d,
                &[
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    &subject,
                    "--trailer",
                    &seal,
                ],
            );
            git(
                &d,
                &["notes", "--ref=seals", "add", "-C", blob.trim(), "HEAD"],
            );
        }
        let rows = walk(&d, 3).expect("fixture walks");
        assert_eq!(rows.len(), 3);
        for r in &rows {
            assert!(
                matches!(r.check, SealCheck::Intact(_)),
                "{} read as {:?}",
                r.subject,
                r.check
            );
        }
    }

    #[test]
    fn n_limits_the_window() {
        let f = fixture();
        let rows = walk(f.0.to_str().unwrap(), 2).expect("fixture walks");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn an_unreadable_repo_refuses() {
        assert!(walk("/nonexistent/int274-no-repo", 5).is_err());
    }

    #[test]
    fn a_record_short_of_fields_refuses_rather_than_guessing() {
        assert!(parse_heads("abc1234\u{1f}2026-10-05\0").is_err());
    }

    #[test]
    fn an_intent_trailer_matches_by_id() {
        assert!(names_intent(Some("INT-266"), "266"));
        assert!(names_intent(Some("INT-272,INT-266"), "266"));
        assert!(!names_intent(Some("INT-2660"), "266"));
        assert!(!names_intent(None, "266"));
    }
}

/// Gate 9's class: did not start, started and refused, answered nothing. Each is its own test.
#[cfg(test)]
mod reader_tests {
    use super::run;

    fn repo() -> String {
        env!("CARGO_MANIFEST_DIR").to_string()
    }

    #[test]
    fn a_program_that_cannot_start_answers_could_not_run() {
        match run("zero-int266-no-such-program", &repo(), &["log", "-1"]) {
            Err(e) => assert!(e.contains("could not run"), "wrong refusal: {}", e),
            Ok(text) => panic!(
                "a program that cannot start must answer Err, got Ok({:?})",
                text
            ),
        }
    }

    #[test]
    fn git_that_refuses_answers_its_exit() {
        match run(
            "git",
            &repo(),
            &["log", "-1", "zero-int266-no-such-revision"],
        ) {
            Err(e) => assert!(e.contains("exited"), "wrong refusal: {}", e),
            Ok(text) => panic!(
                "git refusing a revision must answer Err, got Ok({:?})",
                text
            ),
        }
    }

    #[test]
    fn git_that_answers_nothing_is_a_true_none() {
        let got = run("git", &repo(), &["log", "-1", "--format="]);
        assert_eq!(got.map(|t| t.trim().to_string()), Ok(String::new()));
    }
}

/// INT-266 question a. Gate 9 at the query: git that cannot be read never makes a finding open.
#[cfg(test)]
mod state_tests {
    use super::{parse_fixes, split_trailers, state_of, State};
    use crate::domains::intent::findings::parse_record;

    fn record(closed: &str) -> super::Record {
        parse_record(&format!(
            "---\nid: F-0001\nwhat: x\nat: a.rs:1\nfound_by: INT-266\nfound_on: 2026-10-04\nclosed_without_fix: {}\n---\n",
            closed
        ))
    }

    #[test]
    fn git_that_cannot_be_read_never_reads_open() {
        let got = state_of(&record("no"), &Err("git log could not run".to_string()));
        assert_eq!(got, State::Unread("git log could not run".to_string()));
    }

    #[test]
    fn a_fixes_trailer_marks_it_fixed_by_that_commit() {
        let named = Ok(vec![("F-0001".to_string(), "abc1234".to_string())]);
        assert_eq!(
            state_of(&record("no"), &named),
            State::Fixed(vec!["abc1234".to_string()])
        );
        assert_eq!(state_of(&record("no"), &Ok(Vec::new())), State::Open);
    }

    #[test]
    fn a_closed_record_reads_closed_with_its_reason() {
        assert_eq!(
            state_of(&record("duplicate of F-0002"), &Ok(Vec::new())),
            State::Closed("duplicate of F-0002".to_string())
        );
    }

    #[test]
    fn a_fixes_line_names_every_id_it_lists() {
        let got = parse_fixes("abc1234\tF-0001,F-0002\ndef5678\t\n");
        assert_eq!(
            got,
            vec![
                ("F-0001".to_string(), "abc1234".to_string()),
                ("F-0002".to_string(), "abc1234".to_string()),
            ]
        );
    }

    /// INT-300 R3: a fix wins over a closure. A finding closed without a fix that a commit then
    /// fixed reads fixed, because the commit is the stronger fact.
    #[test]
    fn a_fix_wins_over_a_closure() {
        let named = Ok(vec![("F-0001".to_string(), "abc1234".to_string())]);
        assert_eq!(
            state_of(&record("duplicate of F-0002"), &named),
            State::Fixed(vec!["abc1234".to_string()])
        );
    }

    /// INT-300 R4: a Fixes value counts only when it is exactly F-NNNN. A value with prose after
    /// the id counts for nothing, so a filing commit cannot mark a finding fixed.
    #[test]
    fn a_fixes_value_with_prose_counts_for_nothing() {
        let got = parse_fixes("abc1234\tF-0046 later\ndef5678\tF-0002\n");
        assert_eq!(got, vec![("F-0002".to_string(), "def5678".to_string())]);
    }

    /// INT-300 G8: the one reader keeps what it does not count. A value that is not exactly
    /// F-NNNN lands in `other` with its commit, a value that is lands in `named`, and an empty
    /// value is nothing.
    #[test]
    fn values_that_name_no_finding_are_kept_not_dropped() {
        let got = split_trailers("abc1234\tF-0046 later\ndef5678\tF-0002, junk\nfff0000\t\n");
        assert_eq!(
            got.named,
            vec![("F-0002".to_string(), "def5678".to_string())]
        );
        assert_eq!(
            got.other,
            vec![
                ("F-0046 later".to_string(), "abc1234".to_string()),
                ("junk".to_string(), "def5678".to_string()),
            ]
        );
    }

    /// INT-300 G8: lower case, a short number and a long number are not finding ids either, and a
    /// stray comma makes no empty value.
    #[test]
    fn near_misses_are_other_and_empty_values_are_nothing() {
        let got = split_trailers("a1\t,F-0001,f-0002,F-3,F-00045,\n");
        assert_eq!(got.named, vec![("F-0001".to_string(), "a1".to_string())]);
        let other: Vec<&str> = got.other.iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(other, vec!["f-0002", "F-3", "F-00045"]);
    }

    /// INT-300 G4, G8: parse_fixes is the named half of the one reader, never a second parse.
    #[test]
    fn parse_fixes_is_the_named_half_of_the_one_reader() {
        let text = "abc1234\tF-0001,F-0046 later\ndef5678\tF-0002\n";
        assert_eq!(parse_fixes(text), split_trailers(text).named);
    }
}

/// INT-266 question b. A seal is re-checked, never assumed: a note that hashes to something
/// else is broken, and a commit from before the Seal rule answers legacy, never empty.
#[cfg(test)]
mod seal_tests {
    use super::{check_seal, note_for, seal_digest, SealCheck};

    #[test]
    fn the_digest_is_the_first_16_hex_of_sha256() {
        assert_eq!(seal_digest(b"abc"), "ba7816bf8f01cfea");
    }

    #[test]
    fn a_note_that_hashes_to_the_seal_is_intact() {
        let seal = seal_digest(b"plan\n");
        assert_eq!(
            check_seal(Some(seal.as_str()), None, Some(&b"plan\n"[..])),
            SealCheck::Intact(seal.clone())
        );
    }

    #[test]
    fn a_note_that_does_not_hash_to_the_seal_is_broken() {
        assert_eq!(
            check_seal(Some("0000000000000000"), None, Some(&b"plan\n"[..])),
            SealCheck::Broken {
                seal: "0000000000000000".to_string(),
                got: seal_digest(b"plan\n"),
            }
        );
    }

    #[test]
    fn a_commit_before_the_seal_rule_answers_legacy_never_empty() {
        assert_eq!(
            check_seal(None, Some("ce3dd6c2176c585a"), None),
            SealCheck::Legacy("ce3dd6c2176c585a".to_string())
        );
    }

    #[test]
    fn a_seal_with_no_kept_plan_says_so() {
        assert_eq!(
            check_seal(Some("abc"), None, None),
            SealCheck::NoNote("abc".to_string())
        );
        assert_eq!(check_seal(None, None, None), SealCheck::NoSeal);
    }

    #[test]
    fn a_note_is_found_by_an_abbreviated_hash() {
        let list = "blob1 abcdef0123456789\nblob2 1234567890abcdef\n";
        assert_eq!(note_for(list, "1234567"), Some("blob2"));
        assert_eq!(note_for(list, "fffffff"), None);
    }
}

/// INT-266 gate 9: every reader a trace query uses answers Err when git cannot be read -- never an
/// empty answer that would print as no findings or no commits. NOWHERE is a path git cannot enter,
/// so the answer does not depend on GIT_DIR or the current directory.
#[cfg(test)]
mod unreadable_tests {
    use super::{commit_header, fixes, seal_commits, seal_notes, target_kind, trailer, Target};

    const NOWHERE: &str = "/nonexistent/int266-no-repo";

    #[test]
    fn the_question_a_and_b_readers_refuse_an_unreadable_repo() {
        assert!(fixes(NOWHERE).is_err(), "fixes");
        assert!(trailer(NOWHERE, "HEAD", "Seal").is_err(), "trailer");
        assert!(seal_notes(NOWHERE).is_err(), "seal notes");
    }

    #[test]
    fn the_commit_reader_refuses_an_unreadable_repo() {
        let got = commit_header(NOWHERE, "HEAD");
        assert!(got.is_err(), "commit_header must answer Err, got {:?}", got);
    }

    #[test]
    fn the_seal_reader_refuses_an_unreadable_repo() {
        let got = seal_commits(NOWHERE);
        assert!(got.is_err(), "seal_commits must answer Err, got {:?}", got);
    }

    #[test]
    fn a_target_is_read_by_its_shape() {
        assert_eq!(target_kind("INT-266"), Target::Intent("266".to_string()));
        assert_eq!(target_kind("266"), Target::Intent("266".to_string()));
        assert_eq!(target_kind("F-0010"), Target::Finding("F-0010".to_string()));
        assert_eq!(
            target_kind("369dd33f83163a00"),
            Target::SealOrCommit("369dd33f83163a00".to_string())
        );
        assert_eq!(
            target_kind("87e17913"),
            Target::Commit("87e17913".to_string())
        );
        assert_eq!(target_kind("not-a-thing"), Target::Unknown);
    }
}

/// Trailer lists print with a space after each comma, the way a reader writes them.
#[cfg(test)]
mod display_tests {
    use super::spaced;

    #[test]
    fn a_trailer_list_reads_with_a_space_after_each_comma() {
        assert_eq!(spaced("INT-272,INT-273"), "INT-272, INT-273");
        assert_eq!(spaced("INT-266"), "INT-266");
    }
}

/// INT-306 G5. Ignored until the guard exists, so a bare cargo test stays green.
/// The red run is `.githooks/test-g5-red.sh`.
#[cfg(test)]
mod g5_seal_guard_tests {
    use super::{
        check_intent_range, commit_message_gate, intent_range_line, seal_digest, IntentRangeReport,
        IntentRangeRow, IntentRangeVerdict, MessageGate,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    fn gate(text: &str) -> MessageGate {
        commit_message_gate(text).expect("git interpret-trailers runs")
    }

    #[test]
    fn g5_commit_message_gate_leaves_a_message_with_no_intent() {
        assert_eq!(gate("just a subject\n"), MessageGate::Untouched);
        assert_eq!(
            gate("mentioned\n\nThe prose names Intent: INT-9 but not as a trailer line.\n"),
            MessageGate::Untouched
        );
        // The first line is the subject. Git does not treat it as a trailer.
        assert_eq!(gate("Intent: INT-306\n"), MessageGate::Untouched);
        // INT-398 D1: the subject stays uncounted when a body follows.
        assert_eq!(
            gate("Intent: INT-306\n\nbody text\n"),
            MessageGate::Untouched
        );
        for message in [
            "fix\n\nIntent: not-an-id\n",
            "fix\n\nIntent: 398\n",
            "fix\n\nIntent:\n",
            "fix\n\nIntent: INT-398\nIntent: junk\nSeal: 0123456789abcdef\n",
            "fix\n\nIntent: INT-398\nSeal: 0123456789abcdef\nSeal: fedcba9876543210\nRelease: nsh 1.2.3\n",
        ] {
            assert!(matches!(gate(message), MessageGate::Refused { .. }));
        }
    }

    /// INT-398 R1: an Intent: line git does not read as a trailer is refused, never left alone.
    #[test]
    fn int398_gate_refuses_an_intent_line_outside_the_trailer_block() {
        for message in [
            "fix\n\nIntent: INT-398\nSeal: fedcba9876543210\n\n---\nnotes after a divider\n",
            "fix\n\nIntent: INT-398\nSeal: fedcba9876543210\n---\nnotes\n",
            "fix\n\nIntent: 397\n\nSeal: 5afe370f7dd21dde\n",
            "fix\n\nIntent: INT-398\nSeal: fedcba9876543210\n\nNote: x\n",
            "fix\n\nprose one\nprose two\nprose three\nprose four\nIntent: INT-398\n",
        ] {
            assert!(
                matches!(gate(message), MessageGate::Refused { .. }),
                "{message:?}"
            );
        }
        // INT-398 Y5: what must still pass, and key case.
        for message in [
            "fix\n\nIntent: INT-1, INT-2\nSeal: 0123456789abcdef\n",
            "fix\n\nintent: INT-5\nSeal: 0123456789abcdef\n",
        ] {
            assert_eq!(gate(message), MessageGate::Sealed, "{message:?}");
        }
        assert!(matches!(
            gate("fix\n\nINTENT: 398\nSeal: 0123456789abcdef\n"),
            MessageGate::Refused { .. }
        ));
    }

    #[test]
    fn g5_commit_message_gate_refuses_intent_without_a_seal() {
        assert_eq!(
            gate("fix\n\nIntent: INT-306\n"),
            MessageGate::Refused {
                intent: "INT-306".to_string()
            }
        );
    }

    #[test]
    fn g5_commit_message_gate_accepts_sixteen_lowercase_hex() {
        assert_eq!(
            gate("fix\n\nIntent: INT-306\nSeal: 0123456789abcdef\n"),
            MessageGate::Sealed
        );
    }

    #[test]
    fn g5_commit_message_gate_rejects_a_seal_that_is_not_sixteen_lowercase_hex() {
        for seal in [
            "0123456789ABCDEF",
            "0123456789abcde",
            "0123456789abcdef0",
            "0123456789abcdeg",
        ] {
            assert_eq!(
                gate(&format!("fix\n\nIntent: INT-306\nSeal: {seal}\n")),
                MessageGate::Refused {
                    intent: "INT-306".to_string()
                },
                "{seal}"
            );
        }
    }

    #[test]
    fn g5_commit_message_gate_exempts_a_release() {
        assert_eq!(
            gate("INT-295: complete; nsh 5.3.12\n\nIntent: INT-295\nRelease: nsh 5.3.12, nsh-test 2.0.15\n"),
            MessageGate::Exempt("nsh 5.3.12, nsh-test 2.0.15".to_string())
        );
        // A Release trailer is the exemption even when a Seal is also present.
        assert_eq!(
            gate("bump\n\nIntent: INT-9\nSeal: 0123456789abcdef\nRelease: nsh 1.2.3\n"),
            MessageGate::Exempt("nsh 1.2.3".to_string())
        );
    }

    fn shows_id(text: &str, id: &str) -> bool {
        format!("{:?}", gate(text)).contains(id)
    }

    #[test]
    fn int386_commit_message_gate_fixes_for_the_id_passes() {
        assert_eq!(
            gate("see F-0001\n\nIntent: INT-386\nSeal: aab56e82efbc134a\nFixes: F-0001\n"),
            MessageGate::Sealed
        );
    }

    #[test]
    fn int386_commit_message_gate_refs_for_the_id_passes() {
        assert_eq!(
            gate("see F-0001\n\nIntent: INT-386\nSeal: aab56e82efbc134a\nRefs: F-0001\n"),
            MessageGate::Sealed
        );
    }

    #[test]
    fn int386_commit_message_gate_a_different_id_refuses() {
        let text = "see F-0001\n\nIntent: INT-386\nSeal: aab56e82efbc134a\nFixes: F-0002\n";
        assert!(
            shows_id(text, "F-0001"),
            "a trailer for a different id does not cover the mention, got {:?}",
            gate(text)
        );
    }

    #[test]
    fn int386_commit_message_gate_a_prose_mention_refuses() {
        let text = "see F-0001 in the body\n\nIntent: INT-386\nSeal: aab56e82efbc134a\n";
        assert!(
            shows_id(text, "F-0001"),
            "a prose mention with no trailer must be refused, got {:?}",
            gate(text)
        );
    }

    #[test]
    fn int386_commit_message_gate_longer_and_prefixed_are_not_tokens() {
        assert_eq!(
            gate("see F-12345 and XF-0012\n\nIntent: INT-386\nSeal: aab56e82efbc134a\n"),
            MessageGate::Sealed
        );
    }

    #[test]
    fn int386_commit_message_gate_a_fixes_line_is_not_a_prose_mention() {
        assert_eq!(
            gate("the subject names nothing\n\nIntent: INT-386\nSeal: aab56e82efbc134a\nFixes: F-0001\n"),
            MessageGate::Sealed
        );
    }

    #[test]
    fn int386_commit_message_gate_no_intent_is_untouched() {
        assert_eq!(gate("see F-0001\n\n"), MessageGate::Untouched);
    }

    #[test]
    fn int386_commit_message_gate_release_stays_exempt() {
        assert_eq!(
            gate("see F-0001\n\nIntent: INT-386\nRelease: nsh 1.2.3\n"),
            MessageGate::Exempt("nsh 1.2.3".to_string())
        );
    }

    #[test]
    fn g5_exempt_line_says_exempt_release() {
        let row = IntentRangeRow {
            hash: "abc1234".to_string(),
            subject: "bump".to_string(),
            verdict: IntentRangeVerdict::Exempt,
        };
        let line = intent_range_line(&row);
        assert!(
            line.contains("exempt (release)"),
            "the exemption has to be visible, got {line:?}"
        );
    }

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &str, args: &[&str]) {
        let st = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=int306",
                "-c",
                "user.email=int306@localhost",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .status()
            .expect("git runs");
        assert!(st.success(), "fixture git {args:?} failed");
    }

    fn git_out(dir: &str, args: &[&str]) -> String {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "fixture git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit(dir: &str, subject: &str, trailers: &[&str]) {
        let mut args = vec!["commit", "-q", "--allow-empty", "-m", subject];
        let owned: Vec<String> = trailers.iter().map(|t| (*t).to_string()).collect();
        for t in &owned {
            args.push("--trailer");
            args.push(t);
        }
        git(dir, &args);
    }

    fn note(dir: &Path, name: &str, bytes: &[u8]) {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("note bytes");
        git(
            dir.to_str().unwrap(),
            &[
                "notes",
                "--ref=seals",
                "add",
                "--no-stripspace",
                "-F",
                path.to_str().unwrap(),
                "HEAD",
            ],
        );
    }

    fn hash_of(dir: &str, subject: &str) -> String {
        git_out(dir, &["log", "--format=%H%x09%s"])
            .lines()
            .find_map(|line| {
                let (hash, sub) = line.split_once('\t')?;
                (sub == subject).then(|| hash.to_string())
            })
            .unwrap_or_else(|| panic!("no commit {subject}"))
    }

    fn between(dir: &str, from: &str, to: &str) -> IntentRangeReport {
        let spec = format!("{from}..{to}");
        check_intent_range(dir, &[&spec]).expect("range")
    }

    #[test]
    fn g5_range_check_intact_noseal_nonote_broken_release_and_ignores_no_intent() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("int306-g5-{}-{}", std::process::id(), nanos));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let fix = Fixture(dir);
        let d = fix.0.to_str().expect("utf-8").to_string();
        git(&d, &["init", "-q"]);
        let plan = b"plan intact\n";
        let other = b"plan other\n";
        let seal = format!("Seal: {}", seal_digest(plan));

        commit(&d, "plain", &[]);
        commit(&d, "mentioned", &[]);
        // The body names an intent and is not a trailer. Amend keeps the subject.
        git(
            &d,
            &[
                "commit",
                "-q",
                "--amend",
                "--allow-empty",
                "-m",
                "mentioned\n\nThe prose names Intent: INT-9 but not as a trailer line.",
            ],
        );
        commit(&d, "intact", &["Intent: INT-9", &seal]);
        note(&fix.0, "plan-intact", plan);
        commit(&d, "noseal", &["Intent: INT-9"]);
        commit(&d, "nonote", &["Intent: INT-9", &seal]);
        commit(&d, "broken", &["Intent: INT-9", &seal]);
        note(&fix.0, "plan-other", other);
        commit(&d, "release", &["Intent: INT-9", "Release: nsh 1.2.3"]);
        commit(
            &d,
            "release-broken",
            &["Intent: INT-9", &seal, "Release: nsh 1.2.3"],
        );
        note(&fix.0, "plan-other-again", other);

        let subjects = git_out(&d, &["log", "--format=%s"]);
        assert!(
            subjects.lines().any(|s| s == "plain"),
            "the no-intent commit has to be in the repo to be ignored, not absent"
        );

        let plain = hash_of(&d, "plain");
        let mentioned = hash_of(&d, "mentioned");
        let intact = hash_of(&d, "intact");
        let noseal = hash_of(&d, "noseal");
        let nonote = hash_of(&d, "nonote");
        let broken = hash_of(&d, "broken");
        let release = hash_of(&d, "release");
        let release_broken = hash_of(&d, "release-broken");

        let one = between(&d, &mentioned, &intact);
        assert!(!one.failed, "intact passes: {one:?}");
        assert_eq!(one.rows.len(), 1);
        assert_eq!(one.rows[0].verdict, IntentRangeVerdict::Intact);
        assert!(intent_range_line(&one.rows[0]).contains("intact"));

        let one = between(&d, &intact, &noseal);
        assert!(one.failed);
        assert_eq!(one.rows[0].verdict, IntentRangeVerdict::NoSeal);
        assert!(intent_range_line(&one.rows[0]).contains("NoSeal"));

        let one = between(&d, &noseal, &nonote);
        assert!(one.failed);
        assert_eq!(one.rows[0].verdict, IntentRangeVerdict::NoNote);
        assert!(intent_range_line(&one.rows[0]).contains("NoNote"));

        let one = between(&d, &nonote, &broken);
        assert!(one.failed);
        assert_eq!(one.rows[0].verdict, IntentRangeVerdict::Broken);
        assert!(intent_range_line(&one.rows[0]).contains("Broken"));

        let one = between(&d, &broken, &release);
        assert!(!one.failed, "release is exempt: {one:?}");
        assert_eq!(one.rows[0].verdict, IntentRangeVerdict::Exempt);
        assert!(
            intent_range_line(&one.rows[0]).contains("exempt (release)"),
            "{}",
            intent_range_line(&one.rows[0])
        );

        let one = between(&d, &release, &release_broken);
        assert!(
            !one.failed,
            "Release exempts a commit whose note would be Broken: {one:?}"
        );
        assert_eq!(one.rows[0].verdict, IntentRangeVerdict::Exempt);

        let all = check_intent_range(&d, &["HEAD"]).expect("HEAD");
        assert!(all.failed);
        let seen: Vec<&str> = all.rows.iter().map(|r| r.subject.as_str()).collect();
        assert!(
            !seen.contains(&"plain") && !seen.contains(&"mentioned"),
            "no-Intent commits are ignored, saw {seen:?}"
        );
        assert!(seen.contains(&"intact") && seen.contains(&"noseal"));
        let _ = plain;
    }

    #[test]
    fn int398_range_rejects_malformed_intent() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("int398-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fix = Fixture(dir);
        let d = fix.0.to_str().unwrap();
        git(d, &["init", "-q"]);
        commit(d, "base", &[]);
        for trailers in [
            vec!["Intent: 398", "Seal: 0123456789abcdef"],
            vec!["Intent: not-an-id"],
            vec!["Intent:"],
            vec!["Intent: INT-398, junk", "Release: nsh 1.2.3"],
        ] {
            commit(d, "malformed intent", &trailers);
            let report = check_intent_range(d, &["HEAD^..HEAD"]).expect("range");
            assert!(
                report.failed,
                "malformed Intent bypassed verification: {report:?}"
            );
            assert_eq!(report.rows.len(), 1);
            assert_eq!(report.rows[0].verdict, IntentRangeVerdict::MalformedIntent);
        }
        commit(
            d,
            "ambiguous seal",
            &[
                "Intent: INT-398",
                "Seal: 0123456789abcdef",
                "Seal: fedcba9876543210",
                "Release: nsh 1.2.3",
            ],
        );
        let report = check_intent_range(d, &["HEAD^..HEAD"]).expect("range");
        assert!(report.failed);
        assert_eq!(report.rows[0].verdict, IntentRangeVerdict::MalformedSeal);
    }

    /// INT-398 R1 and Y5, on real commits: an Intent: line outside the trailer block, the
    /// 432f30ce shape and a bad Seal beside Release fail; sealed commits with a note stay intact.
    #[test]
    fn int398_range_sees_intent_outside_the_trailer_block() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("int398-r1-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let fix = Fixture(dir);
        let d = fix.0.to_str().expect("utf-8").to_string();
        git(&d, &["init", "-q"]);
        commit(&d, "base", &[]);
        for message in [
            "fix\n\nIntent: INT-398\nSeal: fedcba9876543210\n\n---\nnotes after a divider\n",
            "fix\n\nIntent: INT-398\nSeal: fedcba9876543210\n---\nnotes\n",
            "fix\n\nIntent: 397\n\nSeal: 5afe370f7dd21dde\n",
            "fix\n\nIntent: INT-398\nSeal: fedcba9876543210\n\nNote: x\n",
            "fix\n\nprose one\nprose two\nprose three\nprose four\nIntent: INT-398\n",
            "fix\n\nIntent: 396\nSeal: 0123456789abcdef\nSeal: fedcba9876543210\n",
        ] {
            git(
                &d,
                &[
                    "commit",
                    "-q",
                    "--allow-empty",
                    "--cleanup=verbatim",
                    "-m",
                    message,
                ],
            );
            let report = check_intent_range(&d, &["HEAD^..HEAD"]).expect("range");
            assert!(
                report.failed,
                "bypassed verification: {message:?} {report:?}"
            );
            assert_eq!(report.rows.len(), 1, "{message:?}");
            assert_eq!(report.rows[0].verdict, IntentRangeVerdict::MalformedIntent);
        }
        commit(
            &d,
            "bad seal beside release",
            &["Intent: INT-398", "Seal: 0123", "Release: nsh 1.2.3"],
        );
        let report = check_intent_range(&d, &["HEAD^..HEAD"]).expect("range");
        assert!(report.failed);
        assert_eq!(report.rows[0].verdict, IntentRangeVerdict::MalformedSeal);

        let before = git_out(&d, &["rev-parse", "HEAD"]).trim().to_string();
        let plan = b"plan int398\n";
        let seal = format!("Seal: {}", seal_digest(plan));
        // INT-398 D1: an Intent: subject, alone or with a body, is skipped as before (no row).
        for message in ["Intent: INT-306\n", "Intent: INT-306\n\nbody text\n"] {
            git(
                &d,
                &[
                    "commit",
                    "-q",
                    "--allow-empty",
                    "--cleanup=verbatim",
                    "-m",
                    message,
                ],
            );
        }
        commit(&d, "comma list", &["Intent: INT-1, INT-2", &seal]);
        note(&fix.0, "plan-comma", plan);
        commit(&d, "lowercase key", &["intent: INT-5", &seal]);
        note(&fix.0, "plan-lower", plan);
        commit(&d, "prose then sealed", &["Intent: INT-9", &seal]);
        git(&d, &[
            "commit", "-q", "--amend", "--allow-empty", "-m",
            &format!("prose then sealed\n\nThe prose names Intent: INT-9 mid-line.\n\nIntent: INT-9\n{seal}\n"),
        ]);
        note(&fix.0, "plan-prose", plan);
        let report = between(&d, &before, "HEAD");
        assert!(
            !report.failed,
            "sealed commits with a note pass: {report:?}"
        );
        assert_eq!(report.rows.len(), 3);
        assert!(report
            .rows
            .iter()
            .all(|r| r.verdict == IntentRangeVerdict::Intact));
    }

    #[test]
    fn g5_a_range_check_without_a_range_refuses() {
        let err = check_intent_range("/tmp", &[]).expect_err("no range");
        assert!(err.contains("range"), "{err}");
    }

    /// INT-398 R2: when the range check cannot read git, it answers Err (seals check exits 3),
    /// never an empty pass. A directory that is not a repository makes every git call fail.
    #[test]
    fn int398_range_check_that_cannot_read_git_is_an_error() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("int398-r2-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let fix = Fixture(dir);
        let d = fix.0.to_str().expect("utf-8").to_string();
        let err = check_intent_range(&d, &["HEAD~1..HEAD"])
            .expect_err("a range check that cannot read git must not pass");
        assert!(!err.is_empty(), "the error names nothing");
    }

    #[test]
    fn g5_commit_msg_hook() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().expect("repo root");
        let script = root.join(".githooks/test-commit-msg.sh");
        let mut cmd = Command::new("bash");
        cmd.arg(&script).current_dir(&root);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
        let out = cmd.output().expect("bash runs");
        assert!(
            out.status.success(),
            "commit-msg script failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn g5_pre_push_asks_seals_check_for_each_pushed_ref() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().expect("repo root");
        let script = root.join(".githooks/pre-push");
        let text = std::fs::read_to_string(&script).expect("pre-push");
        assert!(
            text.contains("intent seals check"),
            "pre-push does not call core intent seals check"
        );
        let dir = std::env::temp_dir().join(format!("g5-push-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls");
        let fake = dir.join("core");
        std::fs::write(&fake, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let zeros = "0000000000000000000000000000000000000000";
        let local = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let remote = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let newb = "cccccccccccccccccccccccccccccccccccccccc";
        let stdin = format!(
            "refs/heads/main {local} refs/heads/main {remote}\nrefs/heads/topic {newb} refs/heads/topic {zeros}\nrefs/heads/old {zeros} refs/heads/old {remote}\n"
        );
        let mut child = Command::new("bash");
        child
            .arg("-c")
            .arg("source \"$1\"; check_pushed_refs \"$2\"")
            .arg("bash")
            .arg(&script)
            .arg(&fake)
            .current_dir(&root)
            .env("CALLS", &log)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                child.env_remove(key);
            }
        }
        let mut child = child.spawn().expect("bash");
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            out.status.success(),
            "pre-push source failed\nstderr:\n{}\ncalls:\n{calls}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            calls,
            format!(
                "intent seals check {remote}..{local}\nintent seals check {newb} --not --remotes\n"
            )
        );
        let stdin_test = root.join(".githooks/test-pre-push.sh");
        let mut hooked_cmd = Command::new("bash");
        hooked_cmd.arg(&stdin_test).current_dir(&root);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                hooked_cmd.env_remove(key);
            }
        }
        let hooked = hooked_cmd.output().expect("bash runs");
        assert!(
            hooked.status.success(),
            "pre-push stdin test failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&hooked.stdout),
            String::from_utf8_lossy(&hooked.stderr)
        );
    }
}

/// INT-306 G4. Trace by a seal value finds the commit whose Seal trailer matches and
/// reads the verdict through check_seal. The test was ignored on the red commit.
#[cfg(test)]
mod g4_trace_by_seal_tests {
    use super::{check_commit_seal, seal_commits, seal_digest, seal_notes, SealCheck};
    use std::path::{Path, PathBuf};
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &str, args: &[&str]) {
        let st = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=int306",
                "-c",
                "user.email=int306@localhost",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .status()
            .expect("git runs");
        assert!(st.success(), "fixture git {args:?} failed");
    }

    fn git_out(dir: &str, args: &[&str]) -> String {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "fixture git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit(dir: &str, subject: &str, trailers: &[&str]) {
        let mut args = vec!["commit", "-q", "--allow-empty", "-m", subject];
        let owned: Vec<String> = trailers.iter().map(|t| (*t).to_string()).collect();
        for t in &owned {
            args.push("--trailer");
            args.push(t);
        }
        git(dir, &args);
    }

    fn note(dir: &Path, name: &str, bytes: &[u8]) {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("note bytes");
        git(
            dir.to_str().unwrap(),
            &[
                "notes",
                "--ref=seals",
                "add",
                "--no-stripspace",
                "-F",
                path.to_str().unwrap(),
                "HEAD",
            ],
        );
    }

    fn short_hash(dir: &str, subject: &str) -> String {
        git_out(dir, &["log", "--format=%h%x09%s"])
            .lines()
            .find_map(|line| {
                let (hash, sub) = line.split_once('\t')?;
                (sub == subject).then(|| hash.to_string())
            })
            .unwrap_or_else(|| panic!("no commit {subject}"))
    }

    /// The commit whose Seal trailer equals `seal`, and the verdict check_seal reads for it.
    fn traced(dir: &str, seal: &str) -> (String, SealCheck) {
        let seals = seal_commits(dir).expect("the seals on HEAD can be read");
        let hits: Vec<&String> = seals
            .iter()
            .filter(|(value, _)| value == seal)
            .map(|(_, hash)| hash)
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "trace by seal value finds the one commit whose Seal trailer matches {seal}, got {seals:?}"
        );
        let notes = seal_notes(dir).expect("the seal notes can be read");
        let verdict = check_commit_seal(dir, &notes, hits[0]).expect("the verdict can be read");
        (hits[0].clone(), verdict)
    }

    #[test]
    fn g4_trace_by_seal_value_finds_the_commit_and_reads_its_verdict() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("int306-g4-{}-{}", std::process::id(), nanos));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let fix = Fixture(dir);
        let d = fix.0.to_str().expect("utf-8").to_string();
        git(&d, &["init", "-q"]);

        let intact_plan = b"plan intact\n";
        let broken_plan = b"plan broken\n";
        let other = b"plan other\n";
        let intact_seal = seal_digest(intact_plan);
        let broken_seal = seal_digest(broken_plan);
        let intact_trailer = format!("Seal: {intact_seal}");
        let broken_trailer = format!("Seal: {broken_seal}");

        commit(&d, "intact", &["Intent: INT-306", &intact_trailer]);
        note(&fix.0, "plan-intact", intact_plan);
        commit(&d, "broken", &["Intent: INT-306", &broken_trailer]);
        note(&fix.0, "plan-other", other);

        let (hash, verdict) = traced(&d, &intact_seal);
        assert_eq!(hash, short_hash(&d, "intact"));
        assert_eq!(verdict, SealCheck::Intact(intact_seal));

        let (hash, verdict) = traced(&d, &broken_seal);
        assert_eq!(hash, short_hash(&d, "broken"));
        assert_eq!(
            verdict,
            SealCheck::Broken {
                seal: broken_seal,
                got: seal_digest(other),
            }
        );
    }
}

#[cfg(test)]
mod int320_trace_tests {
    fn git(repo: &std::path::Path, args: &[&str]) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn trace_of_a_closed_only_id_names_the_commit_and_the_finding() {
        let repo = std::env::temp_dir().join(format!(
            "int320-trace-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&repo);
        let open = repo.join("zero/intents/open");
        let findings = repo.join("zero/intents/findings");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::create_dir_all(&findings).unwrap();
        let intent = open.join("318-closed.md");
        std::fs::write(
            &intent,
            "---\nid: 318\ntitle: \"Closed trace\"\nstatus: complete\ndate: 2026-11-17\n---\n\n",
        )
        .unwrap();
        std::fs::write(
            findings.join("F-0001.md"),
            "---\nid: F-0001\nwhat: closed intent still traces\nat: trace.rs:1\nfound_by: INT-318\nfound_on: 2026-11-17\nclosed_without_fix: no\nseverity: low\n---\n",
        )
        .unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "test"]);
        git(&repo, &["add", "zero/intents"]);
        git(&repo, &["commit", "-q", "-m", "add 318"]);
        let hash = String::from_utf8(
            crate::git_env::git()
                .args(["-C", repo.to_str().unwrap(), "rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let hash = hash.trim().to_string();
        std::fs::remove_file(&intent).unwrap();
        std::fs::write(
            repo.join("zero/intents/closed.tsv"),
            format!(
                "id\tstatus\tclosed\tlast_commit\ttitle\n318\tcomplete\t2026-11-17\t{hash}\tClosed trace\n"
            ),
        )
        .unwrap();
        let lines = super::trace_intent_lines(&repo, "318").expect("a closed id is known");
        let _ = std::fs::remove_dir_all(&repo);
        let text = lines.join("\n");
        assert!(
            text.contains("closed intent still traces"),
            "findings print: {text}"
        );
        assert!(
            text.contains(&format!("git show {hash}:")),
            "the row names the commit that holds the last text: {text}"
        );
    }

    #[test]
    fn trace_of_a_closed_cancel_prints_the_reason() {
        let repo = std::env::temp_dir().join(format!(
            "int321-trace-reason-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join("zero/intents")).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "test"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let hash = String::from_utf8(
            crate::git_env::git()
                .args(["-C", repo.to_str().unwrap(), "rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let hash = hash.trim();
        std::fs::write(
            repo.join("zero/intents/closed.tsv"),
            format!(
                "id\tstatus\tclosed\tlast_commit\ttitle\treason\n026\tcancelled\t2026-11-19\t{hash}\tObservatory\tmerged into 167\n"
            ),
        )
        .unwrap();
        let lines = super::trace_intent_lines(&repo, "026")
            .unwrap_or_else(|err| panic!("show and trace must name a closed cancel, got {err}"));
        let _ = std::fs::remove_dir_all(&repo);
        let text = lines.join("\n");
        assert!(
            text.contains("Reason: merged into 167"),
            "trace must print the reason: {text}"
        );
    }
}

#[cfg(test)]
mod int386_mention_tests {
    use super::{is_finding_id, split_trailers, state_of, unmarked_mentions};
    use crate::domains::intent::findings::parse_record;

    #[test]
    fn int386_unmarked_mentions_ignores_a_fixes_or_refs_trailer() {
        let msg = "INT-1: note F-0007 and F-0008\n\nIntent: INT-1\nFixes: F-0007\nRefs: F-0008\n";
        assert!(
            unmarked_mentions(msg).is_empty(),
            "a Fixes: or Refs: trailer marks that id"
        );
    }

    #[test]
    fn int386_unmarked_mentions_keeps_an_unmarked_id_and_skips_a_longer_run() {
        let msg = "see F-0007 and F-00070 and F-0008\n";
        assert_eq!(
            unmarked_mentions(msg),
            vec!["F-0007".to_string(), "F-0008".to_string()]
        );
        assert!(is_finding_id("F-0007"));
        assert!(!is_finding_id("F-00070"));
        assert!(!is_finding_id("nope"));
    }

    #[test]
    fn int386_a_refs_line_does_not_turn_a_record_green() {
        let record = parse_record(
            "---\nid: F-0001\nwhat: w\nat: a.rs:1\nfound_by: INT-1\nfound_on: 2026-12-04\nclosed_without_fix: no\nseverity: low\n---\n",
        );
        // A commit whose only trailer is Refs: emits no Fixes value.
        let named = split_trailers("abc1234\t\n").named;
        assert!(named.is_empty());
        assert_eq!(state_of(&record, &Ok(named)), super::State::Open);
        assert!(unmarked_mentions("the note\n\nRefs: F-0001\n").is_empty());
    }
}
