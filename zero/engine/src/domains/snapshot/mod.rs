// core snapshot — Snapshot Narrative
// Core v7 Phase 6 — INT-122
//
// "Project 0 writes its own autobiography at a point in time.
//  Two voices, same data — human and machine."

use crate::app::context::AppContext;
use crate::capabilities::Capability;
use crate::errors::CoreResult;
use crate::runtime::json_text;
use colored::*;
use rusqlite::OptionalExtension;

pub fn narrative(ctx: &AppContext, json: bool, save: bool) -> CoreResult<()> {
    ctx.capabilities
        .require("snapshot", &[Capability::FilesystemReadHome])?;

    let data = gather_snapshot_data(ctx);

    if json {
        let json_out = render_json(&data);
        if save {
            save_snapshot(&data, Some(&json_out))?;
        }
        println!("{}", json_out);
        return Ok(());
    }

    let markdown = render_markdown(&data);

    if save {
        save_snapshot(&data, None)?;
    }

    // Print human-readable version
    println!("{}", markdown);

    emit_event(ctx, "narrative");
    Ok(())
}

// ── Data Gathering ────────────────────────────────────────────────────────────

struct SnapshotData {
    version: String,
    date: String,
    commit_count: usize,
    tool_count: usize,
    tools: Vec<(String, String, Option<i64>)>, // name, version, score
    // INT-378: None is "the doctor never ran here", not a number.
    health: Option<u32>,
    checks: Option<(usize, usize)>, // passed, total of the newest doctor run
    decisions: Vec<(String, String)>, // description, outcome
    intents_complete: usize,
    intents_planned: usize,
    active_policies: Vec<String>,
    _recent_events: Vec<(String, String)>, // domain, action
    git_remote: String,
}

fn gather_snapshot_data(ctx: &AppContext) -> SnapshotData {
    let core_root = &ctx.core_root;
    let now = chrono::Local::now();

    // Version
    let version = std::fs::read_to_string(zero_core::paths::version_file())
        .unwrap_or_else(|_| "unknown".to_string())
        .trim()
        .to_string();

    // Commit count
    let commit_count = std::process::Command::new("git")
        .args(["-C", core_root, "rev-list", "--count", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);

    // Tools from registry
    let registry = std::fs::read_to_string(zero_core::paths::tools_registry()).unwrap_or_default();

    let tool_names: Vec<String> = registry
        .lines()
        .filter(|l| l.starts_with("name = "))
        .map(|l| l.split('"').nth(1).unwrap_or("").to_string())
        .collect();
    let tool_count = tool_names.len();

    // Tool scores from db
    let tools: Vec<(String, String, Option<i64>)> = tool_names.iter()
        .filter_map(|name| {
            let version = registry.lines()
                .skip_while(|l| !l.contains(&format!("\"{}\"", name)))
                .find(|l| l.starts_with("version = "))
                .and_then(|l| l.split('"').nth(1))
                .unwrap_or("?")
                .to_string();
            let score: Option<i64> = ctx
                .runtime
                .db
                .query_row(
                    "SELECT score FROM audit_scores WHERE tool_name = ?1 ORDER BY timestamp DESC LIMIT 1",
                    rusqlite::params![name],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
            Some((name.clone(), version, score))
        })
        .collect();

    // Health -- what the doctor last wrote to its own status file, or nothing. INT-378: the
    // snapshot used to read a cache file nothing writes and fall back to 95, and to print 23
    // checks of 23 from two literals.
    let health: Option<u32> = zero_core::paths::read_health().map(u32::from);
    let checks = measured_checks(&ctx.runtime.db);

    // Decisions
    let decisions: Vec<(String, String)> =
        {
            // INT-378: a database that never held a decision has no decisions table. That is no
            // decisions recorded, not a panic.
            match ctx.runtime.db.prepare(
                "SELECT description, outcome FROM decisions ORDER BY timestamp DESC LIMIT 10",
            ) {
                Ok(mut stmt) => stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                    .map(|rows| rows.filter_map(|r| r.ok()).collect())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        };

    // Intent counts
    let intents_complete = zero_core::ledger::completed_ids().len();
    let intents_planned = zero_core::ledger::with_status("planned").len();

    // Active policies
    let policies_content =
        std::fs::read_to_string(zero_core::paths::registry_dir().join("sandbox-policies.toml"))
            .unwrap_or_default();
    let active_policies: Vec<String> = policies_content
        .lines()
        .filter(|l| l.starts_with("name = "))
        .map(|l| l.split('"').nth(1).unwrap_or("").to_string())
        .collect();

    // Recent events
    let recent_events: Vec<(String, String)> = {
        match ctx
            .runtime
            .db
            .prepare("SELECT domain, action FROM events ORDER BY timestamp DESC LIMIT 10")
        {
            Ok(mut stmt) => stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    };

    // Git remote
    let git_remote = std::process::Command::new("git")
        .args(["-C", core_root, "remote", "get-url", "origin"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    SnapshotData {
        version,
        date: now.format("%Y-%m-%d %H:%M").to_string(),
        commit_count,
        tool_count,
        tools,
        health,
        checks,
        decisions,
        intents_complete,
        intents_planned,
        active_policies,
        _recent_events: recent_events,
        git_remote,
    }
}

// ── Human Voice — Markdown ────────────────────────────────────────────────────

fn render_markdown(d: &SnapshotData) -> String {
    let mut out = String::new();

    out.push_str(&format!(
        "{}
",
        "  ╭─ Snapshot Narrative ───────────────────────────────".bright_cyan()
    ));
    out.push_str(&format!(
        "  │  {} — {}
",
        d.version.bright_green().bold(),
        d.date.dimmed()
    ));
    out.push_str(&format!(
        "{}
",
        "  ├────────────────────────────────────────────────────".dimmed()
    ));

    // Identity
    out.push_str(&format!(
        "  │  {}
",
        "Identity".bright_white().bold()
    ));
    out.push_str(
        "  │  Project 0 — built entirely in Rust
",
    );
    out.push_str(&format!(
        "  │  {} commits  ·  {} tools  ·  {}
",
        d.commit_count,
        d.tool_count,
        health_text(d.health)
    ));
    out.push_str(
        "  │
",
    );

    // Tools — top 5 and bottom 5
    out.push_str(&format!(
        "  │  {}
",
        "Tool Ecosystem".bright_white().bold()
    ));
    let mut ranked: Vec<_> = d.tools.iter().filter(|t| t.2.is_some()).cloned().collect();
    ranked.sort_by_key(|a| std::cmp::Reverse(a.2));
    out.push_str(
        "  │  Top performers:
",
    );
    for (name, ver, score) in ranked.iter().take(3) {
        let n = score.unwrap_or(0);
        out.push_str(&format!(
            "  │    {} v{}  score: {}
",
            name.bright_cyan(),
            ver.dimmed(),
            n.to_string().bright_green()
        ));
    }
    out.push_str(
        "  │  Needs attention:
",
    );
    for (name, ver, score) in ranked.iter().rev().take(3) {
        if score.unwrap_or(0) < 80 {
            out.push_str(&format!(
                "  │    {} v{}  score: {}
",
                name.bright_cyan(),
                ver.dimmed(),
                score.unwrap_or(0).to_string().yellow()
            ));
        }
    }
    for (name, ver, _) in d.tools.iter().filter(|t| t.2.is_none()) {
        out.push_str(&format!(
            "  │    {} v{}  score: not audited
",
            name.bright_cyan(),
            ver.dimmed()
        ));
    }
    out.push_str(
        "  │
",
    );

    // Decisions
    out.push_str(&format!(
        "  │  {}
",
        "Key Decisions".bright_white().bold()
    ));
    for (desc, outcome) in d.decisions.iter().take(4) {
        let icon = match outcome.as_str() {
            "success" => "✅",
            "failed" => "✗ ",
            _ => "⬜",
        };
        let short = if desc.len() > 50 {
            format!("{}...", crate::domains::clip(desc, 50))
        } else {
            desc.clone()
        };
        out.push_str(&format!(
            "  │  {} {}
",
            icon,
            short.dimmed()
        ));
    }
    out.push_str(
        "  │
",
    );

    // Intents
    out.push_str(&format!(
        "  │  {}
",
        "Intent Ledger".bright_white().bold()
    ));
    out.push_str(&format!(
        "  │  {} complete  ·  {} planned
",
        d.intents_complete.to_string().bright_green(),
        d.intents_planned.to_string().bright_yellow()
    ));
    out.push_str(
        "  │
",
    );

    // Security
    out.push_str(&format!(
        "  │  {}
",
        "Security Posture".bright_white().bold()
    ));
    out.push_str(&format!(
        "  │  {} active sandbox policies
",
        d.active_policies.len()
    ));
    for policy in d.active_policies.iter().take(3) {
        out.push_str(&format!(
            "  │    · {}
",
            policy.dimmed()
        ));
    }
    out.push_str(
        "  │
",
    );

    // Reconstruction hint
    out.push_str(&format!(
        "  │  {}
",
        "Reconstruction".bright_white().bold()
    ));
    out.push_str(&format!(
        "  │  git clone {}
",
        d.git_remote.bright_cyan()
    ));
    out.push_str(
        "  │  cargo build --release --workspace
",
    );
    out.push_str(
        "  │  Run: core bootstrap plan
",
    );
    out.push_str(
        "  │
",
    );

    out.push_str(&format!(
        "{}
",
        "  ╰────────────────────────────────────────────────────".dimmed()
    ));
    out.push_str(&format!(
        "  {} Run {} for machine-readable seed
",
        "💡",
        "core snapshot narrative --json".bright_cyan()
    ));

    out
}

// ── Machine Voice — JSON ──────────────────────────────────────────────────────

fn render_json(d: &SnapshotData) -> String {
    let tools_json: String = d
        .tools
        .iter()
        .map(|(name, ver, score)| {
            let shown = match score {
                Some(n) => n.to_string(),
                None => "null".to_string(),
            };
            format!(
                r#"{{"name":{},"version":{},"score":{}}}"#,
                json_text(name),
                json_text(ver),
                shown
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    let decisions_json: String = d
        .decisions
        .iter()
        .map(|(desc, outcome)| {
            format!(
                r#"{{"description":{},"outcome":{}}}"#,
                json_text(desc),
                json_text(outcome)
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    let policies_json: String = d
        .active_policies
        .iter()
        .map(|p| json_text(p))
        .collect::<Vec<_>>()
        .join(",");

    format!(
        r#"{{
  "version": {},
  "date": {},
  "commit_count": {},
  "tool_count": {},
  "health": {},
  "checks": {},
  "intents_complete": {},
  "intents_planned": {},
  "git_remote": {},
  "tools": [{}],
  "decisions": [{}],
  "active_policies": [{}],
  "reconstruction": {{
    "step1": {},
    "step2": "cargo build --release --workspace",
    "step3": "core bootstrap plan"
  }}
}}"#,
        json_text(&d.version),
        json_text(&d.date),
        d.commit_count,
        d.tool_count,
        health_json(d.health),
        checks_json(d.checks),
        d.intents_complete,
        d.intents_planned,
        json_text(&d.git_remote),
        tools_json,
        decisions_json,
        policies_json,
        json_text(&format!("git clone {}", d.git_remote))
    )
}

// -- What was measured ---------------------------------------------------------
//
// INT-378. Health and the check counts come from the doctor and from nothing else. A machine
// the doctor never ran on has neither: the text says so and the JSON says null.

/// The health the doctor last wrote, as the line of the narrative reads it.
fn health_text(health: Option<u32>) -> String {
    match health {
        Some(h) => format!("{h}% health"),
        None => "health not measured".to_string(),
    }
}

fn health_json(health: Option<u32>) -> String {
    match health {
        Some(h) => h.to_string(),
        None => "null".to_string(),
    }
}

fn checks_json(checks: Option<(usize, usize)>) -> String {
    match checks {
        Some((passed, total)) => format!("\"{passed}/{total}\""),
        None => "null".to_string(),
    }
}

/// Passed, and the sum of passed, warned, failed and unknown, of the newest doctor run. None when
/// the table or a row is missing, or the query fails: that is "not measured", never a number.
fn measured_checks(db: &rusqlite::Connection) -> Option<(usize, usize)> {
    db.query_row(
        "SELECT checks_passed, checks_passed + checks_warned + checks_failed + checks_unknown
         FROM health_patterns ORDER BY timestamp DESC, id DESC LIMIT 1",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )
    .ok()
    .map(|(passed, total)| (passed.max(0) as usize, total.max(0) as usize))
}

// ── Save ──────────────────────────────────────────────────────────────────────

fn save_snapshot(d: &SnapshotData, json_override: Option<&str>) -> CoreResult<()> {
    let snapshots_dir = zero_core::paths::snapshots_dir();
    std::fs::create_dir_all(&snapshots_dir).ok();

    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let base = format!("snapshot-{}-{}", d.version, date);

    // Save markdown
    let md_path = snapshots_dir.join(format!("{}.md", base));
    let md = render_markdown(d);
    // Strip ANSI codes for file
    let md_clean = strip_ansi(&md);
    std::fs::write(&md_path, md_clean).ok();

    // Save JSON
    let json_path = snapshots_dir.join(format!("{}.json", base));
    let json = json_override
        .map(|j| j.to_string())
        .unwrap_or_else(|| render_json(d));
    std::fs::write(&json_path, &json).ok();

    println!("  {} Snapshot saved:", "✅".green());
    println!("  │  {}", md_path.display().to_string().bright_cyan());
    println!("  │  {}", json_path.display().to_string().bright_cyan());

    Ok(())
}

fn strip_ansi(s: &str) -> String {
    // Simple ANSI escape removal for file output
    let mut result = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            while let Some(&next) = chars.peek() {
                chars.next();
                if next == 'm' {
                    break;
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}

fn emit_event(ctx: &AppContext, action: &str) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let payload = format!(
        r#"{{"actor":"core","result":"ok","detail":{{"command":"snapshot.{}"}}}}"#,
        action
    );
    // INT-251 v23: use canonical event bus
    let _ = crate::domains::events::emit(ctx, "snapshot", action, &payload, "core", None);
    crate::runtime::write_event_log("snapshot", action, &payload, ts);
}

/// INT-378. Tests for the snapshot: it must not panic on a database without the decisions or
/// events table, it must not invent a health or a check count, and it must not cut a decision
/// text in the middle of a character. The health tests run in a child process of the test binary
/// with its own HOME and cache directory, so they never read or write the real ones.
#[cfg(test)]
mod int378_snapshot_tests {
    use super::*;
    use rusqlite::Connection;

    const CHILD: &str = "CORE_INT378_SNAPSHOT_CHILD";

    fn scratch_ctx(db: Connection) -> AppContext {
        crate::domains::int378_support::scratch_ctx(db)
    }

    /// A database with the two tables a first run may or may not have, and nothing in them.
    fn db_with_tables() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE decisions (
                id INTEGER PRIMARY KEY AUTOINCREMENT, dec_id TEXT NOT NULL UNIQUE,
                timestamp INTEGER NOT NULL, context_hash TEXT NOT NULL,
                domain TEXT NOT NULL DEFAULT 'general', description TEXT NOT NULL,
                intent_id TEXT, risk_score REAL, confidence TEXT DEFAULT 'medium',
                expected_outcome TEXT, outcome TEXT DEFAULT 'pending', outcome_notes TEXT,
                outcome_ts INTEGER, half_life_days INTEGER DEFAULT 90
            );
            CREATE TABLE events (
                id INTEGER PRIMARY KEY AUTOINCREMENT, domain TEXT NOT NULL, action TEXT NOT NULL,
                payload TEXT, timestamp INTEGER NOT NULL,
                source_tool TEXT NOT NULL DEFAULT '', correlation_id TEXT
            );",
        )
        .unwrap();
        db
    }

    fn health_table(db: &Connection) {
        db.execute_batch(
            "CREATE TABLE health_patterns (
                id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp INTEGER NOT NULL,
                health_pct INTEGER NOT NULL, integrity_pct INTEGER NOT NULL,
                checks_passed INTEGER NOT NULL, checks_warned INTEGER NOT NULL,
                checks_failed INTEGER NOT NULL, checks_unknown INTEGER NOT NULL DEFAULT 0,
                trigger_type TEXT NOT NULL DEFAULT 'manual'
            );",
        )
        .unwrap();
    }

    /// Runs `name` again in a child process with a scratch HOME, cache and state directory, and
    /// nothing else in its environment. The child sets CHILD, so the test body runs there.
    fn run_in_child(name: &str) {
        let base = std::env::temp_dir().join(format!(
            "core-int378-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let path = module_path!().split_once("::").map(|p| p.1).unwrap_or("");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("{path}::{name}"),
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", base.join("home"))
            .env("XDG_CACHE_HOME", base.join("cache"))
            .env("XDG_STATE_HOME", base.join("state"))
            .env("ZERO_STATE_DIR", base.join("zero-state"))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "child {}: {text}", out.status);
        assert!(
            text.contains("1 passed"),
            "the child test did not run: {text}"
        );
    }

    /// Finding 35. A first run has no decisions table and no events table. The snapshot said
    /// "no such table: decisions" with a panic and exit 101.
    #[test]
    fn int378_snapshot_fresh_db_does_not_panic() {
        let ctx = scratch_ctx(Connection::open_in_memory().unwrap());
        let d = gather_snapshot_data(&ctx);
        assert!(
            d.decisions.is_empty(),
            "no table means no decisions recorded"
        );
    }

    /// The invented 95 and 23/23. A machine whose doctor never ran has no health and no check
    /// counts: the text says "not measured" and the JSON says null.
    #[test]
    fn int378_snapshot_health_not_measured_without_a_doctor_run() {
        if std::env::var_os(CHILD).is_none() {
            return run_in_child("int378_snapshot_health_not_measured_without_a_doctor_run");
        }
        let ctx = scratch_ctx(db_with_tables());
        let d = gather_snapshot_data(&ctx);
        let json = render_json(&d);
        assert!(
            json.contains("\"health\": null"),
            "health must be null: {json}"
        );
        assert!(
            json.contains("\"checks\": null"),
            "checks must be null: {json}"
        );
        assert!(!json.contains("23/23"), "{json}");
        let text = strip_ansi(&render_markdown(&d));
        assert!(text.contains("health not measured"), "{text}");
        assert!(!text.contains("95%"), "{text}");
    }

    /// With a doctor run on record the snapshot shows that run: the health the doctor wrote to its
    /// status file and the check counts of its newest health_patterns row (passed, then the sum of
    /// passed, warned, failed and unknown).
    #[test]
    fn int378_snapshot_health_and_checks_are_the_measured_ones() {
        if std::env::var_os(CHILD).is_none() {
            return run_in_child("int378_snapshot_health_and_checks_are_the_measured_ones");
        }
        zero_core::paths::write_health(&zero_core::paths::health_status_file(), Some(88)).unwrap();
        let db = db_with_tables();
        health_table(&db);
        db.execute_batch(
            "INSERT INTO health_patterns (timestamp, health_pct, integrity_pct, checks_passed, checks_warned, checks_failed, checks_unknown)
             VALUES (10, 50, 100, 9, 9, 9, 9), (20, 88, 100, 24, 2, 1, 1);",
        )
        .unwrap();
        let ctx = scratch_ctx(db);
        let d = gather_snapshot_data(&ctx);
        let json = render_json(&d);
        assert!(json.contains("\"health\": 88,"), "{json}");
        assert!(json.contains("\"checks\": \"24/28\""), "{json}");
        let text = strip_ansi(&render_markdown(&d));
        assert!(text.contains("88% health"), "{text}");
    }

    /// --save writes the same text and JSON to disk. A snapshot of a machine that was never
    /// measured must not store a made-up number.
    #[test]
    fn int378_snapshot_health_save_writes_no_invented_number() {
        if std::env::var_os(CHILD).is_none() {
            return run_in_child("int378_snapshot_health_save_writes_no_invented_number");
        }
        let ctx = scratch_ctx(db_with_tables());
        let d = gather_snapshot_data(&ctx);
        save_snapshot(&d, None).unwrap();
        let dir = zero_core::paths::snapshots_dir();
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let text = std::fs::read_to_string(entry.path()).unwrap();
            seen += 1;
            assert!(
                !text.contains("95%") && !text.contains("\"health\": 95"),
                "{text}"
            );
            assert!(!text.contains("23/23"), "{text}");
            if entry.path().extension().is_some_and(|e| e == "json") {
                assert!(text.contains("\"health\": null"), "{text}");
            } else {
                assert!(text.contains("health not measured"), "{text}");
            }
        }
        assert_eq!(
            seen,
            2,
            "one text file and one JSON file in {}",
            dir.display()
        );
    }

    /// Finding 40. A decision text whose 50th byte is inside a character was cut there with a
    /// byte slice, and the snapshot panicked.
    #[test]
    fn int378_cut1_snapshot_decision_cut_inside_a_character() {
        let db = db_with_tables();
        let desc = format!("{}\u{e9} tail words here", "a".repeat(49));
        db.execute(
            "INSERT INTO decisions (dec_id, timestamp, context_hash, description) VALUES ('D-1', 1, 'h', ?1)",
            [&desc],
        )
        .unwrap();
        let ctx = scratch_ctx(db);
        let d = gather_snapshot_data(&ctx);
        let text = strip_ansi(&render_markdown(&d));
        assert!(text.contains("aaaa"), "the decision is shown: {text}");
    }
}

/// INT-380. render_json is what `core snapshot --json` prints and a script reads. Names, decision
/// descriptions, policy names and the git remote are text from outside, so the JSON is made from
/// them by serde_json and is valid whatever they hold.
#[cfg(test)]
mod int380_snapshot_json_tests {
    use super::*;

    fn data(tool: &str, desc: &str, policy: &str, remote: &str) -> SnapshotData {
        SnapshotData {
            version: "1.2.3".to_string(),
            date: "2026-12-02".to_string(),
            commit_count: 7,
            tool_count: 1,
            tools: vec![(tool.to_string(), "9.9.9".to_string(), Some(80))],
            health: Some(91),
            checks: Some((26, 27)),
            decisions: vec![(desc.to_string(), "success".to_string())],
            intents_complete: 3,
            intents_planned: 2,
            active_policies: vec![policy.to_string()],
            _recent_events: vec![],
            git_remote: remote.to_string(),
        }
    }

    #[test]
    fn int380_snapshot_json_is_json_for_any_text() {
        let d = data(
            "to\"ol\\x",
            "pick \"A\" over B\\ then\nnewline",
            "no \"delete\" \\ here",
            "git@host:\"a\"/b.git",
        );
        let text = render_json(&d);
        let v: serde_json::Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("snapshot --json is not JSON ({e}): {text}"));
        assert_eq!(v["tools"][0]["name"], "to\"ol\\x");
        assert_eq!(
            v["decisions"][0]["description"], "pick \"A\" over B\\ then\nnewline",
            "the description is kept as typed, not rewritten"
        );
        assert_eq!(v["active_policies"][0], "no \"delete\" \\ here");
        assert_eq!(v["git_remote"], "git@host:\"a\"/b.git");
    }

    /// A guard: plain text prints exactly as before, so a script that reads it sees no change.
    #[test]
    fn int380_snapshot_json_with_plain_text_is_the_same_as_before() {
        let d = data("core", "keep it simple", "no-delete", "git@host:a/b.git");
        let expected = "{\n  \"version\": \"1.2.3\",\n  \"date\": \"2026-12-02\",\n  \"commit_count\": 7,\n  \"tool_count\": 1,\n  \"health\": 91,\n  \"checks\": \"26/27\",\n  \"intents_complete\": 3,\n  \"intents_planned\": 2,\n  \"git_remote\": \"git@host:a/b.git\",\n  \"tools\": [{\"name\":\"core\",\"version\":\"9.9.9\",\"score\":80}],\n  \"decisions\": [{\"description\":\"keep it simple\",\"outcome\":\"success\"}],\n  \"active_policies\": [\"no-delete\"],\n  \"reconstruction\": {\n    \"step1\": \"git clone git@host:a/b.git\",\n    \"step2\": \"cargo build --release --workspace\",\n    \"step3\": \"core bootstrap plan\"\n  }\n}";
        assert_eq!(render_json(&d), expected);
    }
}

#[cfg(test)]
mod int391_snapshot_tests {
    use super::*;
    use crate::domains::int378_support::scratch_ctx;
    use rusqlite::Connection;

    const CHILD: &str = "CORE_INT391_SNAPSHOT_CHILD";

    /// The test again, in a child whose environment is only a scratch home, cache and
    /// state. The parent never changes its own HOME. The child builds the registry there.
    fn run_in_child(name: &str) {
        let base = std::env::temp_dir().join(format!(
            "core-int391-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let home = base.join("home");
        let cache = base.join("cache");
        let state = base.join("state");
        let zero_state = base.join("zero-state");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&zero_state).unwrap();
        let path = module_path!().split_once("::").map(|p| p.1).unwrap_or("");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("{path}::{name}"),
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", &cache)
            .env("XDG_STATE_HOME", &state)
            .env("ZERO_STATE_DIR", &zero_state)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "child {}: {text}", out.status);
        assert!(
            text.contains("1 passed"),
            "the child test did not run: {text}"
        );
    }

    /// Registry and audit row under the HOME this process was given. Nothing here
    /// writes the process environment.
    fn fixture() -> crate::app::context::AppContext {
        let home = std::path::PathBuf::from(
            std::env::var("HOME").expect("the child is started with HOME"),
        );
        let reg = home.join("0-core/zero/registry");
        std::fs::create_dir_all(&reg).unwrap();
        std::fs::write(
            reg.join("tools.toml"),
            "name = \"alpha\"\nversion = \"1.0.0\"\n\nname = \"beta\"\nversion = \"2.0.0\"\n",
        )
        .unwrap();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE audit_scores (tool_name TEXT, score INTEGER, timestamp INTEGER);
             INSERT INTO audit_scores (tool_name, score, timestamp) VALUES ('alpha', 80, 1);",
        )
        .unwrap();
        scratch_ctx(db)
    }

    #[test]
    fn int391_f0171_unaudited_tool_is_not_scored() {
        if std::env::var_os(CHILD).is_none() {
            return run_in_child("int391_f0171_unaudited_tool_is_not_scored");
        }
        let ctx = fixture();
        let data = gather_snapshot_data(&ctx);
        let md = render_markdown(&data);
        let js = render_json(&data);
        assert!(md.contains("not audited"), "{md}");
        assert!(js.contains("\"score\":null"), "{js}");
    }

    #[test]
    fn int391_f0171_an_audited_tool_keeps_its_score() {
        if std::env::var_os(CHILD).is_none() {
            return run_in_child("int391_f0171_an_audited_tool_keeps_its_score");
        }
        let ctx = fixture();
        let data = gather_snapshot_data(&ctx);
        let md = render_markdown(&data);
        let js = render_json(&data);
        let text = strip_ansi(&md);
        let alpha = text
            .lines()
            .find(|line| line.contains("alpha"))
            .unwrap_or("");
        assert!(alpha.contains("score: 80"), "{text}");
        assert!(!alpha.contains("not audited"), "{text}");
        assert!(js.contains("\"score\":80"), "{js}");
    }
}
