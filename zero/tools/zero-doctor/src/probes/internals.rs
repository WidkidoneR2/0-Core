//! Probes about Project 0's own machinery: the ledger, Friday.

use crate::measurement::Measurement;
use std::process::Command;

/// The intent ledger validates.
///
/// ⭐ THIS PROBE ASKS THE TOOL THAT OWNS THE ANSWER. Validation lives in the engine's intent
/// domain, and `core intent validate` is its front door. Reimplementing it here would create a
/// SECOND VALIDATOR that can disagree with the first -- which is the defect this check was
/// already fixed for once: it used to be decoration, a hardcoded Pass with a substring match
/// over whole files, and INT-135 made it call the ONE validator.
///
/// ⚠️ THE COST, STATED: if `core` is not on PATH this returns unknown rather than a result. That
/// is correct -- nobody could look -- and it is the same answer `which` gives everywhere else in
/// this crate.
pub fn intent_ledger() -> Measurement {
    if !zero_core::paths::on_path("core") {
        return Measurement::unknown("core is not on PATH -- cannot validate the ledger");
    }
    let out = match Command::new("core").args(["intent", "validate"]).output() {
        Ok(o) => o,
        Err(e) => {
            return Measurement::unknown(format!("could not run core intent validate -- {}", e))
        }
    };
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Measurement::unknown("core intent validate said nothing");
    }
    if out.status.success() {
        // ⚠️ NOT `.last()`. The final line of `core intent validate` is a box-drawing rule,
        // and this probe reported it as its measurement -- DECORATION RENDERED AS A FINDING,
        // which is the exact defect INT-222 exists to remove, reintroduced by the port.
        // Take the last line THAT CARRIES WORDS.
        let finding = text
            .lines()
            .map(str::trim)
            .rfind(|l| l.chars().any(|c| c.is_alphanumeric()))
            .unwrap_or("validated");
        // The validator prefixes its own tick. The render states the status itself, so
        // carrying it here would put a tick inside a tick.
        let finding = finding.trim_start_matches(['\u{2705}', ' ']);
        Measurement::pass(finding.to_string())
    } else {
        // ⚠️ AND A COUNT IS NOT A FINDING. The old message was "N issue(s) -- first: X", the
        // same half-applied rule schema_validation had. Carry what the validator actually said.
        Measurement::warn(text.lines().take(4).collect::<Vec<_>>().join("; "))
    }
}

/// Friday's learning vital signs.
///
/// Passes while learning; warns only on a genuine stall -- too few patterns, or no new fact in a
/// week. Confidence is shown for the trend but does NOT trigger a warn: LOW CONFIDENCE IS HONEST
/// UNCERTAINTY, NOT ILL HEALTH.
///
/// ⭐ ONE ARM CORRECTED IN THE PORT: "Could not open state.db" was a `Warn`. A database it cannot
/// open is not a stalled Friday, it is a check that did not run.
pub fn friday() -> Measurement {
    let db_path = zero_core::paths::state_db();
    let db = match zero_core::state_db::open_at(
        std::path::Path::new(&db_path),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    ) {
        Ok(d) => d,
        Err(e) => {
            return Measurement::unknown(format!("could not open {} -- {}", db_path.display(), e))
        }
    };
    let one = |sql: &str| -> Option<i64> { db.query_row(sql, [], |r| r.get(0)).ok() };
    let patterns = match one("SELECT COUNT(*) FROM friday_patterns") {
        Some(n) => n,
        None => return Measurement::unknown("friday_patterns is not readable"),
    };
    let facts = match one("SELECT COUNT(*) FROM friday_knowledge") {
        Some(n) => n,
        None => return Measurement::unknown("friday_knowledge is not readable"),
    };
    let avg_conf: f64 = db
        .query_row(
            "SELECT COALESCE(AVG(confidence), 0.0) FROM friday_patterns",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0.0);
    let last_learned =
        one("SELECT COALESCE(MAX(updated_at), 0) FROM friday_knowledge WHERE domain != 'session_summary' AND domain NOT LIKE 'testing/%'").unwrap_or(0);

    let now = chrono::Utc::now().timestamp();
    let stale = last_learned > 0 && (now - last_learned) > 604_800;

    if patterns < 10 {
        Measurement::warn(format!(
            "warming up -- {} patterns, {} facts",
            patterns, facts
        ))
    } else if stale {
        Measurement::warn(format!(
            "learning stalled -- no new facts in {} days ({} patterns, {} facts)",
            (now - last_learned) / 86_400,
            patterns,
            facts
        ))
    } else {
        Measurement::pass(format!(
            "{} patterns · {} facts · {:.2} avg confidence",
            patterns, facts, avg_conf
        ))
    }
}

/// `cargo doc` builds and emits no warnings.
///
/// Bounded at 3 seconds by a worker thread, so a stuck or locked cargo yields `unknown` rather
/// than hanging the doctor. Warnings here are cosmetic, so they warn. A `cargo doc` that exits
/// non-zero did not build the docs, so it fails (INT-376): it used to read as "clean" because
/// the failure prints no warning summary line.
///
/// ⭐ PARSE RUSTDOC'S OWN SUMMARY LINE, DO NOT COUNT "warning:" LINES. The summary is itself a
/// line containing the word, so counting would double-count -- confirmed by INT-151 calibration.
pub fn rust_docs() -> Measurement {
    let manifest = zero_core::paths::core_root_string() + "/zero/engine/Cargo.toml";
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let out = Command::new("cargo")
            .args([
                "doc",
                "-p",
                "core",
                "--no-deps",
                "--manifest-path",
                &manifest,
            ])
            .output();
        let _ = tx.send(out);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(output)) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            docs_measurement(output.status.success(), &stderr)
        }
        // Timed out, or cargo could not be spawned. Neither is a statement about the docs.
        _ => Measurement::unknown("docs not checked (cargo busy or unavailable)"),
    }
}

/// What a finished `cargo doc` says about the docs, from its exit status and its stderr.
/// Pure, so a test can state the rule without running cargo.
///
/// A non-zero exit is a failure whatever stderr holds. On success, no summary line means
/// clean docs: rustdoc emits none when there is nothing to say.
pub(crate) fn docs_measurement(succeeded: bool, stderr: &str) -> Measurement {
    if !succeeded {
        let why = stderr
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("error"))
            .unwrap_or("no error line on stderr");
        return Measurement::fail(format!("cargo doc failed: {why}"));
    }
    // A rustdoc summary names a crate and ends its crate part with "doc)".
    // A manifest summary names "(manifest)". They are different counts.
    let mut rustdoc: u32 = 0;
    let mut manifest: u32 = 0;
    for line in stderr.lines() {
        let t = line.trim();
        if !(t.starts_with("warning:") && t.contains("generated") && t.contains("warning")) {
            continue;
        }
        let Some(n) = t.split_whitespace().find_map(|w| w.parse::<u32>().ok()) else {
            continue;
        };
        if t.contains("(manifest)") {
            manifest += n;
        } else if t.contains("doc)") {
            rustdoc += n;
        }
    }
    if rustdoc == 0 && manifest == 0 {
        Measurement::pass("cargo doc clean, 0 warnings")
    } else {
        let mut parts: Vec<String> = Vec::new();
        if rustdoc > 0 {
            parts.push(format!("{rustdoc} rustdoc warning(s)"));
        }
        if manifest > 0 {
            parts.push(format!("{manifest} cargo manifest warning(s)"));
        }
        Measurement::warn(parts.join(", "))
    }
}

/// Structural orphans in the tree, as `zero-deadwood` counts them.
///
/// ⚠️ A NON-NUMERIC FIELD MEANS THE CHECK COULD NOT RUN. deadwood emits `?` where it could not
/// look, and `unwrap_or(0)` read that as zero findings -- the exact collapse INT-192 ended.
/// PROVEN 2026-09-04: moving config.nsh aside gave `?|?|0|0` and the doctor called it healthy.
pub fn deadwood_scan() -> Measurement {
    let out = match Command::new("zero-deadwood").arg("--summary").output() {
        Ok(o) if o.status.success() => o,
        _ => {
            return Measurement::unknown(
                "zero-deadwood did not run -- hygiene is unmeasured, not clean",
            )
        }
    };
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let parts: Vec<&str> = line.split('|').collect();
    let field = |n: usize| -> Option<usize> { parts.get(n).and_then(|s| s.parse::<usize>().ok()) };
    let (total, registry) = match (field(0), field(3)) {
        (Some(t), Some(r)) => (t, r),
        _ => {
            return Measurement::unknown(format!(
                "deadwood could not complete every check: {}",
                line
            ))
        }
    };
    if registry > 0 {
        Measurement::warn(format!(
            "{} orphans flagged ({} structural: {} registry)",
            total, registry, registry
        ))
    } else {
        Measurement::pass(format!(
            "{} low-priority items (stale .baks); no structural orphans",
            total
        ))
    }
}

/// Packages pacman considers orphaned.
pub fn orphan_packages() -> Measurement {
    let out = match Command::new("pacman").arg("-Qdtq").output() {
        Ok(o) => o,
        Err(e) => return Measurement::unknown(format!("could not run pacman -- {}", e)),
    };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let names: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if names.is_empty() {
        Measurement::pass("no orphaned packages")
    } else {
        Measurement::warn(format!(
            "{} orphaned package(s): {}",
            names.len(),
            names.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::Status;

    #[test]
    fn deadwood_never_reads_a_question_mark_as_zero() {
        // ⭐ THE COLLAPSE INT-192 ENDED. A `?` field is "could not look", not "found none".
        let m = deadwood_scan();
        assert!(!m.message.is_empty());
        if m.status == Status::Pass {
            assert!(
                !m.message.contains('?'),
                "a question mark is not a count: {}",
                m.message
            );
        }
    }

    #[test]
    fn orphan_packages_reports_or_says_it_could_not() {
        let m = orphan_packages();
        assert!(!m.message.is_empty());
        assert!(matches!(
            m.status,
            Status::Pass | Status::Warn | Status::Unknown
        ));
    }

    #[test]
    fn int390_f0191_manifest_warnings_are_not_rustdoc_warnings() {
        let m = docs_measurement(
            true,
            "warning: workspace (manifest) generated 18 warnings\n",
        );
        assert_eq!(m.status, Status::Warn);
        assert!(
            m.message.contains("18 cargo manifest warning(s)"),
            "{}",
            m.message
        );
        assert!(!m.message.contains("rustdoc warning"), "{}", m.message);
        let clean = docs_measurement(true, "");
        assert_eq!(clean.status, Status::Pass);
        assert_eq!(clean.message, "cargo doc clean, 0 warnings");
    }

    #[test]
    fn int390_f0191_rustdoc_summaries_are_summed() {
        let stderr = "\
warning: `friday-chat` (bin \"friday-chat\" doc) generated 5 warnings
warning: `ship` (bin \"ship\" doc) generated 2 warnings
";
        let m = docs_measurement(true, stderr);
        assert_eq!(m.status, Status::Warn);
        assert!(m.message.contains("7 rustdoc warning(s)"), "{}", m.message);
        let mixed = format!("{stderr}warning: workspace (manifest) generated 18 warnings\n");
        let both = docs_measurement(true, &mixed);
        assert!(
            both.message.contains("7 rustdoc warning(s)"),
            "{}",
            both.message
        );
        assert!(
            both.message.contains("18 cargo manifest warning(s)"),
            "{}",
            both.message
        );
    }

    #[test]
    fn intent_ledger_says_unknown_when_it_cannot_ask() {
        let m = intent_ledger();
        assert!(!m.message.is_empty());
        if !zero_core::paths::on_path("core") {
            assert_eq!(m.status, Status::Unknown);
        }
    }

    #[test]
    fn friday_never_warns_about_an_unopenable_database() {
        // ⭐ THE CORRECTED ARM. A database it cannot open is not a stalled Friday.
        let m = friday();
        assert!(!m.message.is_empty());
        if m.status == Status::Warn {
            assert!(
                m.message.contains("patterns"),
                "a warn must be about learning, not about opening the db: {}",
                m.message
            );
        }
    }

    /// INT-315 G2: freshness is MAX(updated_at) over every friday_knowledge row,
    /// so a fresh session summary or a testing fact hides an old real fact.
    #[test]
    fn freshness_ignores_session_summaries() {
        let now: i64 = 1_700_000_000;
        let old = now - 30 * 86_400;
        let db = rusqlite::Connection::open_in_memory().expect("memory db");
        db.execute_batch(
            "CREATE TABLE friday_knowledge (
                domain TEXT NOT NULL,
                key TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );",
        )
        .unwrap();
        for (domain, key, updated_at) in [
            ("session_summary", "latest", now),
            ("testing/probe", "case", now),
            ("project", "real", old),
        ] {
            db.execute(
                "INSERT INTO friday_knowledge (domain, key, updated_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![domain, key, updated_at],
            )
            .unwrap();
        }
        let src = include_str!("internals.rs");
        let marker = concat!(
            "SELECT COALESCE(MAX(updated_at), 0) FROM ",
            "friday_knowledge"
        );
        let at = src.find(marker).expect("friday freshness query");
        let tail = &src[at..];
        let end = tail.find('"').expect("end of freshness query");
        let sql = &tail[..end];
        let last: i64 = db
            .query_row(sql, [], |row| row.get(0))
            .unwrap_or_else(|err| panic!("freshness query failed: {err}; sql={sql}"));
        let age_days = (now - last) / 86_400;
        assert_eq!(
            age_days, 30,
            "expected freshness to report the old fact's age (30 days, updated_at {old}); observed last_learned {last} ({age_days} days) from {sql}"
        );
    }

    /// INT-376: a failed `cargo doc` is a failure, not "clean". The probe must read the exit
    /// status of the command it ran, not only its stderr.
    #[test]
    fn int376_rust_docs_reads_the_cargo_exit_status() {
        let src = include_str!("internals.rs");
        let head = concat!("pub fn rust_", "docs() -> Measurement {");
        let at = src.find(head).expect("rust_docs function");
        let tail = &src[at..];
        let end = tail.find("\n}\n").expect("end of rust_docs");
        let body = &tail[..end];
        let code: Vec<&str> = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        assert!(
            code.iter().any(|l| l.contains(".status")),
            "rust_docs never reads the exit status of cargo doc, so a failed build is reported as clean"
        );
    }

    /// INT-376: the engine turns an outcome the definition does not declare into Unknown, so
    /// the probe's Fail only reaches the doctor if the check set declares it.
    #[test]
    fn int376_rust_docs_declares_fail_in_the_check_set() {
        let set = include_str!("../../../../registry/doctor/checks.toml");
        let at = set
            .find("id = \"rust_docs\"")
            .expect("rust_docs in checks.toml");
        let block = &set[at..];
        let end = block.find("[[check]]").unwrap_or(block.len());
        let severities = block[..end]
            .lines()
            .find(|l| l.trim_start().starts_with("severities"))
            .expect("rust_docs declares severities");
        assert!(
            severities.contains("\"fail\""),
            "checks.toml declares {severities} for rust_docs, so a failed cargo doc would be reported as unknown"
        );
    }

    #[test]
    fn a_failed_cargo_doc_is_a_failure_not_clean() {
        let m = docs_measurement(false, "error: manifest path `x` does not exist\n");
        assert_eq!(m.status, Status::Fail);
        assert!(m.message.contains("manifest path"), "{}", m.message);
        let m = docs_measurement(false, "");
        assert_eq!(m.status, Status::Fail);
        assert!(m.message.contains("no error line"), "{}", m.message);
    }

    #[test]
    fn a_successful_cargo_doc_is_clean_or_warns_by_its_summary_line() {
        assert_eq!(docs_measurement(true, "").status, Status::Pass);
        let two = "warning: `core` (lib doc) generated 2 warnings\n";
        let m = docs_measurement(true, two);
        assert_eq!(m.status, Status::Warn);
        assert!(m.message.starts_with("2 "), "{}", m.message);
    }
}
