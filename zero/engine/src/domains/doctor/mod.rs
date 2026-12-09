#![allow(dead_code)]
use crate::app::context::AppContext;
use crate::capabilities::Capability;
use crate::errors::CoreResult;
use colored::*;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Status {
    Pass,
    Warn,
    Fail,
    Blocked,
    /// The check could not run (e.g. a dependency/bus/toolchain was unavailable).
    /// NOT a failure: excluded from the health denominator, rendered neutrally. (INT-148)
    Unknown,
}

/// INT-222: how much a problem in this check matters, declared per check rather than inferred.
/// The first three names are deliberately the same as RISK.toml's tiers. The fourth is NOT:
/// RISK.toml's  means nothing reads it at boot;  here means the check measures
/// something true but never renders a judgement, so it is excluded from the verdict entirely.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Tier {
    Critical,
    System,
    User,
    Info,
}

#[derive(Debug)]
pub struct CheckResult {
    /// Which panel section this appears under, DECLARED by the check itself.
    /// The cockpit used to hold eight hardcoded name lists deciding this, and they drifted
    /// from what actually ran in both directions.
    pub section: String,
    pub id: String,
    pub name: String,
    pub status: Status,
    pub tier: Tier,
    pub message: String,
    pub fix: Option<String>,
}

/// INT-222: the single verdict. Derived from the checks, never stored, never weighted --
/// because a weight factor is subjective and a number built from one has to be defended
/// forever. This is the worst thing in the highest tier, and it needs no arithmetic.
///
/// GREEN means every judging check RAN and PASSED. Not "nothing shouted" -- an Unknown is
/// never green, because a tool that cannot express an undetermined outcome reports clean,
/// and that is the defect INT-192 exists to name.
///
/// Info-tier checks are excluded entirely: they measure truly but never judge, so they
/// cannot make the system unhealthy and must not be able to.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Verdict {
    Green,
    Amber,
    Red,
}

pub fn verdict(checks: &[CheckResult]) -> Verdict {
    let mut amber = false;
    for c in checks.iter().filter(|c| c.tier != Tier::Info) {
        match (c.tier, c.status) {
            (Tier::Critical, Status::Fail) => return Verdict::Red,
            (Tier::Critical, Status::Unknown) | (Tier::Critical, Status::Blocked) => {
                return Verdict::Red
            }
            (_, Status::Fail) | (_, Status::Warn) => amber = true,
            (_, Status::Unknown) | (_, Status::Blocked) => amber = true,
            (_, Status::Pass) => {}
        }
    }
    if amber {
        Verdict::Amber
    } else {
        Verdict::Green
    }
}

pub mod aliases;
pub mod bins;
mod cockpit;
pub mod entropy;

pub(crate) use cockpit::render_cockpit;

pub fn rebuild(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities.require(
        "doctor",
        &[crate::capabilities::Capability::FilesystemReadHome],
    )?;

    println!();
    println!(
        "{}",
        "  ╭─ 🔧 Deterministic Rebuild Plan ────────────────────".bright_cyan()
    );
    println!("  │  How to reconstruct Project 0 from first principles");
    println!("  │  Every step is traceable to an intent or decision.");
    println!(
        "{}",
        "  ├────────────────────────────────────────────────────".dimmed()
    );

    // ── Source 1: Registry ────────────────────────────────────────────────
    println!("  │");
    println!(
        "  │  {} {} → what should exist",
        "①".bright_white().bold(),
        "registry/tools.toml".bright_cyan()
    );

    let registry = std::fs::read_to_string(zero_core::paths::tools_registry()).unwrap_or_default();
    let tools: Vec<&str> = registry
        .lines()
        .filter(|l| l.starts_with("name = "))
        .collect();
    println!(
        "  │    {} tools registered",
        tools.len().to_string().bright_white()
    );
    println!("  │    → git clone <remote>");
    println!("  │    → cargo build --release --workspace");
    // ⚠️ SAID "deploy all N binaries to ~/0-core/scripts/". Nothing has read scripts/ since
    // the migration -- `ship` asks paths::bin_dir() -- and the count is every registry entry
    // including RETIRED ones, so it promised to deploy things that are deliberately absent.
    // The number above is honest as "registered"; it was a lie as a deployment target.
    //
    // ⭐ AND THE READER ABOVE IS ONE OF NINE. Decision 149: tools.toml is parsed in nine
    // places, four of them ending unwrap_or_default() so an unreadable registry prints as
    // zero tools. This one is a line scan with no deployable or retired filter, which is why
    // it says 51 while the doctor says 24/24 and bootstrap verify says 25 missing. The fix is
    // one owner in zero-core, and it belongs to 149 rather than to a string correction.
    println!("  │    → ship   -- deploys every tool the registry marks deployable");

    // ── Source 2: Intents ─────────────────────────────────────────────────
    println!("  │");
    println!(
        "  │  {} {} → why decisions were made",
        "②".bright_white().bold(),
        "git history".bright_cyan()
    );

    let intent_count = zero_core::ledger::completed_ids().len();
    println!(
        "  │    {} completed intents are in git (and any still open with status complete)",
        intent_count.to_string().bright_white()
    );
    println!("  │    → git log --diff-filter=D -- zero/intents");
    println!("  │    → cross-reference with CHANGELOG.md for version context");

    // ⚠️ "Source 3: Interfaces" IS GONE, 2026-09-20, AND IT WAS WRONG THREE TIMES OVER.
    //
    // It read 0-core/config, WHICH DOES NOT EXIST. read_dir returned Err, `.unwrap_or(0)` made
    // that a zero, and the zero was printed as a COUNT -- a failed read rendered as a
    // measurement, the exact collapse INT-222 was written to remove. It survived the port
    // because this block LISTS SOURCES rather than running checks, so no probe replaced it.
    //
    // And it attributed the number to a dotfile manager that is not installed and deploys
    // nothing here. Measured: no symlink in ~/.config points into 0-core.
    //
    // ⭐ A SOURCE THAT DOES NOT EXIST IS NOT A SOURCE. When something does describe the
    // environment, it earns an entry by existing. The numbering closes up rather than
    // leaving a gap where a fiction used to be.

    // ── Source 3: Schema ──────────────────────────────────────────────────
    println!("  │");
    println!(
        "  │  {} {} → what is valid",
        "③".bright_white().bold(),
        "schema/".bright_cyan()
    );

    let schema_dir = zero_core::paths::schema_dir();
    let schema_count = std::fs::read_dir(&schema_dir)
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
                .count()
        })
        .unwrap_or(0);
    println!(
        "  │    {} JSON schemas validate all registry files",
        schema_count.to_string().bright_white()
    );
    println!("  │    → run: core doctor run (validates schemas automatically)");

    // ── Source 5: Event Log ───────────────────────────────────────────────
    println!("  │");
    println!(
        "  │  {} {} → what happened",
        "④".bright_white().bold(),
        "runtime/events/".bright_cyan()
    );

    let events_dir = zero_core::paths::events_dir();
    let event_files = std::fs::read_dir(&events_dir)
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".jsonl"))
                .count()
        })
        .unwrap_or(0);
    println!(
        "  │    {} JSONL event log files",
        event_files.to_string().bright_white()
    );
    println!("  │    → replay with: core events replay --date <date>");
    println!("  │    → shows exactly what was happening before any failure");

    // ── Reconstruction Steps ──────────────────────────────────────────────
    println!("  │");
    println!(
        "{}",
        "  ├────────────────────────────────────────────────────".dimmed()
    );
    println!("  │  {}", "Reconstruction Steps".bright_white().bold());
    println!("  │");
    // ⚠️ FIVE OF THESE SIX STEPS WERE WRONG, CORRECTED 2026-09-20. This is the guide for
    // rebuilding the machine from nothing, so a wrong step here is worse than anywhere else:
    // following it got you the wrong operating system, binaries copied where nothing looks,
    // and a cd into a directory that does not exist.
    //
    //   was  Install the previous OS          the OS was replaced on 2026-08-26
    //   was  cp target/release/* scripts/     nothing has read scripts/ since; ship deploys
    //   was  Deploy interfaces / cd config/   0-core/config does not exist and cd deploys
    //                                         nothing -- the step described no action at all
    //   was  should show 23/23                A TYPED EXPECTATION, stale by five checks. The
    //                                         count is 28 and it is derived; naming a number
    //                                         here is the same defect INT-222 removed from
    //                                         the doctor header.
    println!("  │  {}  Install Omarchy", "①".bright_white());
    println!("  │");
    println!("  │  {}  Clone the repo", "②".bright_white());
    println!("  │     git clone https://github.com/WidkidoneR2/0-Core.git ~/0-core");
    println!("  │");
    println!("  │  {}  Build and deploy the tools", "③".bright_white());
    println!("  │     cd ~/0-core && cargo build --release --workspace");
    println!("  │     ship   -- deploys every registered tool");
    println!("  │");
    println!("  │  {}  Validate", "④".bright_white());
    println!("  │     core doctor run  → every check green or honestly unknown");
    println!("  │     core bootstrap verify → confirms state consistency");
    println!("  │");
    println!("  │  {}  Review history", "⑤".bright_white());
    println!("  │     core narrative → understand the full story");
    println!("  │     core snapshot  → see the last known good state");
    println!("  │     git log --diff-filter=D -- zero/intents → finished intents");
    println!("  │");
    println!(
        "{}",
        "  ├────────────────────────────────────────────────────".dimmed()
    );
    println!("  │  💡 A configuration reproduces state.");
    println!(
        "  │    Project 0 reproduces state {} reasoning.",
        "AND".bright_green().bold()
    );
    println!(
        "{}",
        "  ╰────────────────────────────────────────────────────".dimmed()
    );
    println!();

    // Emit event
    let payload = r#"{"actor":"core","result":"ok","detail":{"command":"doctor.rebuild"}}"#;
    // INT-251 v23: use canonical event bus
    let _ = crate::domains::events::emit(ctx, "doctor", "health_check", payload, "core", None);

    Ok(())
}

/// Health percentage from counts. None means nothing was determinable, which is not a score.
/// INT-299 G3. run computes the score here and nowhere else.
pub(crate) fn health_percent(passed: u32, determinable: u32, critical_broken: bool) -> Option<u32> {
    if determinable == 0 {
        return None;
    }
    let raw = passed * 100 / determinable;
    Some(if critical_broken { raw.min(50) } else { raw })
}

/// INT-376: how many judging checks failed. Info-tier checks measure truly but never judge,
/// so they cannot count, the same rule `verdict` applies. Warn, Unknown and Blocked are not
/// failures here: they say a check was not clean, not that it failed.
pub fn failed_count(checks: &[CheckResult]) -> usize {
    checks
        .iter()
        .filter(|c| c.tier != Tier::Info && c.status == Status::Fail)
        .count()
}

/// INT-376: the exit status of `core doctor run`, from the checks alone. 1 when at least one
/// judging check Failed, else 0. A pure function so a test can state the rule without a
/// process: the doctor used to exit 0 whatever it found.
pub fn exit_code(checks: &[CheckResult]) -> i32 {
    if failed_count(checks) > 0 {
        1
    } else {
        0
    }
}

/// Runs the checks, prints the report and returns the results, so the dispatcher can
/// hand them to Friday (INT-368). Health, the cache and the event are written here.
pub fn run(ctx: &AppContext) -> CoreResult<Vec<CheckResult>> {
    ctx.capabilities.require(
        "doctor",
        &[
            Capability::OrchestratorAccess,
            Capability::FilesystemReadHome,
        ],
    )?;

    let checks = from_engine();

    let scored: Vec<_> = checks.iter().collect();
    let total = scored.len() as u32;
    let passed = scored.iter().filter(|r| r.status == Status::Pass).count() as u32;
    let warnings = scored.iter().filter(|r| r.status == Status::Warn).count() as u32;
    let failed = scored.iter().filter(|r| r.status == Status::Fail).count() as u32;
    let unknown = scored
        .iter()
        .filter(|r| r.status == Status::Unknown)
        .count() as u32;
    let blocked = scored
        .iter()
        .filter(|r| r.status == Status::Blocked)
        .count() as u32;
    // INT-342: emit health_check_failed events for each failing check
    for check in scored.iter().filter(|r| r.status == Status::Fail) {
        let _ = crate::domains::events::emit(
            ctx,
            "doctor",
            "health_check_failed",
            &failed_check_payload(check),
            "core",
            None,
        );
    }
    // INT-148: Unknown (couldn't-run) and Blocked checks are excluded from the ratio --
    // "couldn't determine" and "blocked" are not failures and must not drag health down.
    let determinable = total.saturating_sub(unknown).saturating_sub(blocked);

    // ⭐ A CRITICAL FAILURE CAPS HEALTH AT 50 (INT-222, decided 2026-09-04).
    //
    // Every check counted ONE. Twenty-six passing and a failed boot chain scored 96%, and
    // the charter names that exactly: a reader seeing 97% cannot tell whether the missing
    // 3% is a stale doc or a failing boot check. The verdict function already knew better --
    // Critical + Fail returns Red -- so the WORD and the NUMBER disagreed, and the number is
    // what gets read at a glance.
    //
    // ⚠️ UNKNOWN AT CRITICAL TIER CAPS TOO, and for the same reason the verdict treats them
    // alike: not knowing whether the disk is full is not the same as it being fine.
    //
    // ★ 50 RATHER THAN 0, so the gradation below it survives -- a critical failure with
    // everything else passing must still score better than a critical failure with half the
    // machine broken. A floor of zero throws that away.
    //
    // ⚠️ NOT tier-weighted arithmetic. Critical x3 / System x2 / User x1 makes the number
    // more precise and impossible to verify by eye, and the gate one line up just made
    // stating the basis a requirement. A cap is one rule a reader can hold in their head.
    let critical_broken = checks.iter().any(|c| {
        c.tier == Tier::Critical
            && matches!(c.status, Status::Fail | Status::Unknown | Status::Blocked)
    });
    let health = match health_percent(passed, determinable, critical_broken) {
        Some(h) => h,
        None => {
            // INT-299 G3 and G6: no check could be determined, so there is no score. Say so,
            // remove the stale number so every reader says unknown, and record the run with no
            // health. Nothing after this point scores, predicts or notifies on a made-up 0.
            println!(
                "  Health: unknown -- no check could be determined ({} unknown, {} blocked of {})",
                unknown, blocked, total
            );
            println!("  No health was recorded and the cached number was removed.");
            let _ = zero_core::paths::write_health(&zero_core::paths::health_status_file(), None);
            let writer = crate::domains::events::EventWriter::new(&ctx.runtime.db);
            writer.write(
                "doctor",
                "run",
                "core doctor run",
                "warn",
                Some(&format!(
                    r#"{{"health":null,"passed":{},"warnings":{},"failed":{}}}"#,
                    passed, warnings, failed
                )),
            );
            return Ok(checks);
        }
    };

    // Run the integrity scan. The one auto-fix it can apply is the state.db WAL pragma; it also
    // logs what it finds and records proposals. Registry drift is a proposal, never applied here.
    // INT-376: None means the integrity tables could not be made, so nothing was measured.
    let scan = crate::domains::integrity::quick_scan(ctx);
    let integrity_pct: Option<u32> = scan.map(|(pct, _, _, _)| pct);
    let (int_fixed, int_proposed, int_alerts) = scan.map_or((0, 0, 0), |(_, f, p, a)| (f, p, a));

    render_cockpit(
        &checks,
        health,
        passed,
        warnings,
        failed,
        unknown,
        integrity_pct,
    );

    // INT-208: Log health pattern to state.db
    {
        let db = &ctx.runtime.db;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        // INT-376: integrity_pct is NOT NULL and nothing reads it, so a run whose integrity
        // was not measured records -1, which no measurement can produce, not a made-up 100.
        let _ = db.execute_batch(
            "CREATE TABLE IF NOT EXISTS health_patterns (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp INTEGER NOT NULL,
                health_pct INTEGER NOT NULL,
                integrity_pct INTEGER NOT NULL,
                checks_passed INTEGER NOT NULL,
                checks_warned INTEGER NOT NULL,
                checks_failed INTEGER NOT NULL,
                trigger_type TEXT NOT NULL DEFAULT 'manual'
            );",
        );
        // INT-148: add checks_unknown to pre-existing tables (CREATE IF NOT EXISTS won't
        // alter an already-created table). Ignore error if the column already exists.
        let _ = db.execute(
            "ALTER TABLE health_patterns ADD COLUMN checks_unknown INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = db.execute(
            "INSERT INTO health_patterns (timestamp, health_pct, integrity_pct, checks_passed, checks_warned, checks_failed, checks_unknown, trigger_type) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![ts, health as i64, integrity_pct.map_or(-1, i64::from), passed as i64, warnings as i64, failed as i64, unknown as i64, "manual"],
        );
    }

    // INT-019: notifications -- health / integrity drops
    // ⚠️ THE NOTIFICATION FIRED ON A NUMBER THAT IS NOT A VERDICT. The percentage counts every
    // non-passing check equally and its denominator shifts as checks are added or excluded, so it
    // fell twice this month while the system became strictly MORE honest -- once when a lying check
    // was deleted, once when five checks about an absent package manager stopped pretending.
    // A threshold on a trend line is an alarm that fires on arithmetic.
    //
    // ⭐ verdict() ALREADY ANSWERS THE QUESTION THIS WANTED TO ASK: Red means a critical-tier
    // failure, or a critical check that could not run. Nothing else is worth interrupting for.
    if verdict(&checks) == Verdict::Red {
        crate::domains::notify::desktop(
            "Critical check failing",
            "A critical-tier check failed or could not run -- run: d",
            true,
        );
    }
    // ⚠️ CRITICAL URGENCY MEANS THE NOTIFICATION NEVER EXPIRES -- that is the specification, and
    // the notifier was honouring it correctly. An advisory sent at the same level as a dying
    // battery stacks up permanently and covers the screen, which is how a health signal becomes
    // something to dismiss without reading.
    // ⭐ Only the Red verdict above keeps critical urgency, because that is what Red MEANS.
    if let Some(pct) = integrity_pct.filter(|pct| *pct < 80) {
        crate::domains::notify::desktop(
            "Integrity below 80%",
            &format!("Integrity is {}%", pct),
            false,
        );
    }
    // Show integrity summary if issues found
    if int_fixed > 0 || int_proposed > 0 || int_alerts > 0 {
        println!();
        if int_fixed > 0 {
            println!(
                "  {} Auto-fixed {} integrity issue(s)",
                "✅".green(),
                int_fixed
            );
        }
        if int_proposed > 0 {
            println!(
                "  {} {} integrity proposal(s) pending — run: core integrity fix",
                "⚠️ ".normal(),
                int_proposed
            );
        }
        if int_alerts > 0 {
            println!(
                "  {} {} integrity alert(s) require attention — run: core integrity run",
                "❌".normal(),
                int_alerts
            );
        }
    }

    // Core v5 Phase 2 — inline forecast after doctor run
    {
        let db = &ctx.runtime.db;
        let stmt = db.prepare(
            "SELECT payload FROM events WHERE domain='doctor' AND action='run' ORDER BY id DESC LIMIT 10",
        );
        if let Ok(mut stmt) = stmt {
            let rows = stmt.query_map([], |r| r.get::<_, Option<String>>(0));
            let payloads: Vec<Option<String>> = match rows {
                Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
                Err(_) => vec![],
            };
            // INT-279 G11: only doctor run events carry a health; anything unreadable is left out
            // and counted, never replaced with this run's health.
            let (runs, skipped) = run_healths(&payloads);
            if let Some(note) = skipped_note(skipped) {
                println!("{}", note);
            }

            // INT-279 G10: the intents in progress come from the intent domain's own loader.
            // Status is the frontmatter line on the open shelf.
            let active_intents: Vec<String> = crate::domains::intent::in_progress_ids(ctx);
            // INT-279 G3: the checks not passing in this run, so a warning can name them.
            let problems: Vec<Problem> = checks
                .iter()
                .filter_map(|c| {
                    let status = match c.status {
                        Status::Warn => "warn",
                        Status::Fail => "fail",
                        _ => return None,
                    };
                    Some(Problem {
                        name: c.name.clone(),
                        status,
                        fix: c.fix.clone(),
                    })
                })
                .collect();
            for line in forecast_lines(&runs, health, warnings, failed, &problems, &active_intents)
            {
                println!("{}", line);
            }
        }
    }
    // INT-207 L1 — Alignment score inline
    {
        let align_score: Option<f64> = ctx.runtime.db.query_row(
            "SELECT AVG(score) FROM alignment_checks WHERE checked_at > (strftime('%s','now') - 604800)",
            [], |r| r.get(0)
        ).ok().flatten();
        if let Some(score) = align_score {
            let pct = (score * 100.0) as i64;
            let colored = if pct >= 80 {
                format!("{}%", pct).bright_green()
            } else if pct >= 60 {
                format!("{}%", pct).bright_yellow()
            } else {
                format!("{}%", pct).bright_red()
            };
            println!("  {}  Alignment: {}", "🧭".normal(), colored);
            // INT-376: the stored intelligence line is gone. It read two domain_state keys
            // that nothing in the tree writes and printed v18 and Synthesis Engine when they were absent.
        }
    }
    // INT-207 L1 — Engine coordination status inline
    {
        let pending: i64 = ctx
            .runtime
            .db
            .query_row(
                "SELECT COUNT(*) FROM engine_upgrade_log WHERE migrated = 0",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let degraded: i64 = ctx
            .runtime
            .db
            .query_row(
                "SELECT COUNT(*) FROM engine_registry WHERE status = 'degraded'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if pending > 0 || degraded > 0 {
            println!(
                "  {}  Engines: {} unsynced, {} degraded — run: core engines check",
                "⚠️ ".yellow(),
                pending,
                degraded
            );
        }
    }
    // INT-368: Friday's lines (voice, milestone, journal, usefulness, brief) are printed by
    // friday::after_doctor, which the dispatcher calls after this returns.
    // INT-207 L1 — Emit health signal to engine_signals
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let _ = ctx.runtime.db.execute(
            "INSERT INTO engine_signals (source, signal_type, payload, weight, created_at)
             VALUES ('doctor', 'health', ?1, ?2, ?3)",
            rusqlite::params![
                format!("{{\"health\":{}}}", health),
                health as f64 / 100.0,
                now
            ],
        );
        let _ = ctx.runtime.db.execute(
            "UPDATE engine_registry SET last_active = ?1 WHERE name = 'core'",
            rusqlite::params![now],
        );
    }
    // Auto-store health prediction on every doctor run (INT-167 feedback loop)
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let expires_at = now + (24 * 3600); // verify in 24h on next doctor run
        let prediction = format!("health will be {}% on next doctor run", health);
        let _ = ctx.runtime.db.execute(
            "INSERT OR IGNORE INTO predictions (kind, prediction, confidence, evidence, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params!["health", prediction, 85i64, "{}", now, expires_at],
        );
        // Auto-verify previous health predictions
        let prev_preds: Vec<(i64, i64)> = ctx.runtime.db.prepare(
            "SELECT id, CAST(SUBSTR(prediction, INSTR(prediction, 'be ')+3, INSTR(prediction, '% on')-INSTR(prediction, 'be ')-3) AS INTEGER)
             FROM predictions
             WHERE kind='health' AND expires_at <= ?1
             AND id NOT IN (SELECT prediction_id FROM prediction_outcomes)"
        ).map(|mut s| {
            let rows: Vec<(i64, i64)> = s.query_map(rusqlite::params![now], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            rows
        }).unwrap_or_default();
        for (pred_id, predicted_health) in prev_preds {
            let correct = (predicted_health - health as i64).abs() <= 5;
            let _ = ctx.runtime.db.execute(
                "INSERT INTO prediction_outcomes (prediction_id, actual, correct, verified_at)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    pred_id,
                    format!("{}%", health),
                    if correct { 1 } else { 0 },
                    now
                ],
            );
        }
    }
    // Write health score to cache for bar/prompt/palette
    // INT-247 Layer 3a: THE ONLY WRITER of the health cache, and it now names the file through
    // the same accessor its fourteen readers use. Before this, the writer built the directory by
    // hand and every reader built the file by hand -- so nothing tied them together except the
    // same cache-directory string, repeated fifteen times.
    let _ = zero_core::paths::write_health(&zero_core::paths::health_status_file(), Some(health));

    // Event Ledger
    let writer = crate::domains::events::EventWriter::new(&ctx.runtime.db);
    writer.write(
        "doctor",
        "run",
        "core doctor run",
        if failed == 0 { "ok" } else { "warn" },
        Some(&format!(
            r#"{{"health":{},"passed":{},"warnings":{},"failed":{}}}"#,
            health, passed, warnings, failed
        )),
    );

    Ok(checks)
}

pub fn aliases(_ctx: &AppContext, subcmd: Option<&str>) -> CoreResult<()> {
    aliases::run_full_audit(subcmd)
}

pub fn entropy(_ctx: &AppContext, baseline: bool, trends: bool, json: bool) -> CoreResult<()> {
    entropy::run(baseline, trends, json)
}

pub fn bins(_ctx: &AppContext, subcmd: Option<&str>) -> CoreResult<()> {
    bins::run(subcmd, false)
}

pub fn simulate(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities.require(
        "doctor",
        &[
            Capability::OrchestratorAccess,
            Capability::FilesystemReadHome,
        ],
    )?;

    // Read current cached health
    // ⚠️ THIS ONE FALLS BACK TO ZERO, NOT 100 -- deliberately preserved.
    //
    // Every other reader treats an absent cache as 100. This one treats it as 0, and the
    // difference is not a bug to normalise away in a consolidation pass: it compares CACHED
    // against freshly computed health to decide whether the score moved. A missing file meaning
    // "no previous score" is the right reading for a DELTA, where 100 would fabricate one.
    //
    // Recorded rather than changed. Layer 3a moves the PATH to one owner; what absence means is
    // each caller's own statement, which is exactly why read_health() returns Option.
    let cached: u32 = zero_core::paths::read_health()
        .map(|h| h as u32)
        .unwrap_or(0);

    // Run all checks silently
    let checks = from_engine();

    let total = checks.len() as u32;
    let passed = checks.iter().filter(|r| r.status == Status::Pass).count() as u32;
    let warnings = checks.iter().filter(|r| r.status == Status::Warn).count() as u32;
    let failed = checks.iter().filter(|r| r.status == Status::Fail).count() as u32;
    let predicted = (passed * 100).checked_div(total).unwrap_or(0);

    println!("{}", "🔮 core simulate doctor".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    // Show only changed or failing checks
    let mut changes = 0;
    for r in &checks {
        match r.status {
            Status::Fail => {
                println!("  {} {}", "✗".bright_red(), r.name.bright_white());
                println!("    {} {}", "→".dimmed(), r.message.bright_red());
                if let Some(ref fix) = r.fix {
                    println!("    {} {}", "fix:".yellow(), fix.dimmed());
                }
                changes += 1;
            }
            Status::Warn => {
                println!("  {} {}", "⚠".yellow(), r.name.bright_white());
                println!("    {} {}", "→".dimmed(), r.message.yellow());
                changes += 1;
            }
            _ => {}
        }
    }

    if changes == 0 {
        println!("  {}", "All checks passing — no issues found.".green());
    }

    println!();
    println!("{}", "━".repeat(52).dimmed());

    // Health diff
    let delta = predicted as i32 - cached as i32;
    let delta_str = if delta > 0 {
        format!("+{}%", delta).green().to_string()
    } else if delta < 0 {
        format!("{}%", delta).bright_red().to_string()
    } else {
        "no change".dimmed().to_string()
    };

    let predicted_colored = if predicted >= 95 {
        format!("{}%", predicted).green().to_string()
    } else if predicted >= 80 {
        format!("{}%", predicted).yellow().to_string()
    } else {
        format!("{}%", predicted).bright_red().to_string()
    };

    println!();
    println!("  current health   {}%", cached.to_string().dimmed());
    println!("  predicted health {}  ({})", predicted_colored, delta_str);
    println!(
        "  checks           {}  passed  {}  warnings  {}  failed",
        passed.to_string().green(),
        warnings.to_string().yellow(),
        if failed > 0 {
            failed.to_string().bright_red()
        } else {
            failed.to_string().dimmed()
        }
    );
    println!();
    println!("  {} No changes made to system.", "ℹ".cyan());

    Ok(())
}

// ── Phase 6: Health Forecasting ───────────────────────────────────────────────

pub fn trend(ctx: &AppContext) -> CoreResult<()> {
    let conn = &ctx.runtime.db;

    let mut stmt = conn
        .prepare(
            "SELECT payload, timestamp FROM events WHERE domain='doctor' ORDER BY timestamp ASC",
        )
        .map_err(crate::errors::CoreError::Database)?;

    struct HealthPoint {
        health: i64,
        ts: i64,
    }

    let points: Vec<HealthPoint> = stmt
        .query_map([], |row| {
            let payload: String = row.get(0)?;
            let ts: i64 = row.get(1)?;
            Ok((payload, ts))
        })
        .map_err(crate::errors::CoreError::Database)?
        .filter_map(|r| r.ok())
        .filter_map(|(p, ts)| {
            let v: serde_json::Value = serde_json::from_str(&p).ok()?;
            let health = v["detail"]["health"].as_i64()?;
            Some(HealthPoint { health, ts })
        })
        .collect();

    if points.is_empty() {
        println!("  {} No health history found", "○".dimmed());
        return Ok(());
    }

    println!("{}", "🔬 Health Trend Analysis".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());

    // Summary stats
    let avg = points.iter().map(|p| p.health).sum::<i64>() / points.len() as i64;
    let min = points.iter().map(|p| p.health).min().unwrap_or(0);
    let max = points.iter().map(|p| p.health).max().unwrap_or(0);
    let current = points.last().map(|p| p.health).unwrap_or(0);
    let first = points.first().map(|p| p.health).unwrap_or(0);
    let drift = current - first;

    println!(
        "  {} {} readings over {} sessions",
        "📊".cyan(),
        points.len().to_string().bright_white(),
        points.len().to_string().dimmed(),
    );
    println!(
        "  {} Current:  {}%",
        "▶".dimmed(),
        current.to_string().bright_white()
    );
    println!(
        "  {} Average:  {}%",
        "▶".dimmed(),
        avg.to_string().bright_white()
    );
    println!("  {} Range:    {}% – {}%", "▶".dimmed(), min, max);

    let drift_str = if drift > 0 {
        format!("+{}% since first run", drift).green().to_string()
    } else if drift < 0 {
        format!("{}% since first run", drift).yellow().to_string()
    } else {
        "stable since first run".dimmed().to_string()
    };
    println!("  {} Drift:    {}", "▶".dimmed(), drift_str);

    // Sparkline — last 20 readings
    println!();
    println!("  {} Recent history (oldest → newest):", "📈".cyan());
    print!("    ");
    let recent: Vec<_> = points.iter().rev().take(20).rev().collect();
    for p in &recent {
        let ch = match p.health {
            h if h >= 95 => "█".bright_green(),
            h if h >= 85 => "▇".green(),
            h if h >= 75 => "▅".yellow(),
            _ => "▂".red(),
        };
        print!("{}", ch);
    }
    println!();
    println!(
        "    {}  {}  {}  {}",
        "█ 95%+".bright_green(),
        "▇ 85%+".green(),
        "▅ 75%+".yellow(),
        "▂ <75%".red(),
    );

    // Pattern detection
    println!();
    println!("  {} Pattern:", "🔍".cyan());
    let dips: usize = points
        .windows(2)
        .filter(|w| w[1].health < w[0].health)
        .count();
    let recoveries: usize = points
        .windows(2)
        .filter(|w| w[1].health > w[0].health)
        .count();

    if dips == 0 {
        println!("    ✅ No health dips detected — stable system");
    } else {
        println!(
            "    ⚠️  {} dip(s) detected, {} recovery(s)",
            dips, recoveries
        );
    }

    let at_95 = points.iter().filter(|p| p.health >= 95).count();
    let pct_healthy = (at_95 * 100) / points.len();
    println!("    📊 {}% of readings at 95%+ health", pct_healthy);

    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

/// INT-279 G3: a check that is warning or failing in this run, as forecast_lines names it.
pub(crate) struct Problem {
    pub name: String,
    pub status: &'static str,
    pub fix: Option<String>,
}

/// The run trend: newest 3 average minus the average of the rest. None below 4 runs.
pub(crate) fn run_trend(runs: &[i64]) -> Option<f64> {
    if runs.len() < 4 {
        return None;
    }
    let n = runs.len() as f64;
    let recent_avg: f64 = runs.iter().take(3).map(|h| *h as f64).sum::<f64>() / 3.0;
    let older_avg: f64 = runs.iter().skip(3).map(|h| *h as f64).sum::<f64>() / (n - 3.0).max(1.0);
    Some(recent_avg - older_avg)
}

/// INT-279: the forecast line and the advisory printed after a doctor run, as a pure function a
/// fixture can drive. runs holds health readings newest first, exactly as the inline block reads
/// them from the events table. Moved out of the print path with no behaviour change (G1); the
/// INT-279 gates change what it says from here, under the tests below.
pub(crate) fn forecast_lines(
    runs: &[i64],
    health: u32,
    warnings: u32,
    failed: u32,
    problems: &[Problem],
    active_intents: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    // INT-279 G5: the trend compares the newest 3 runs with the older ones, so it needs one
    // run on each side: at least 4. With fewer it says so, with the count, and no number.
    if runs.len() < 4 {
        let unit = if runs.len() == 1 { "run" } else { "runs" };
        out.push(format!(
            "   Forecast  not enough history ({} {})",
            runs.len(),
            unit
        ));
        return out;
    }
    // Compute trend slope
    let n = runs.len() as f64;
    let recent_avg: f64 = runs.iter().take(3).map(|h| *h as f64).sum::<f64>() / 3.0;
    let older_avg: f64 = runs.iter().skip(3).map(|h| *h as f64).sum::<f64>() / (n - 3.0).max(1.0);
    let trend = run_trend(runs).unwrap_or(recent_avg - older_avg);

    let forecast_24h = (health as f64 + trend * 0.5).round() as i64;
    let forecast_7d = (health as f64 + trend * 2.0).round() as i64;
    let forecast_24h = forecast_24h.clamp(0, 100);
    let forecast_7d = forecast_7d.clamp(0, 100);

    let trend_icon = if trend > 1.0 {
        "📈"
    } else if trend < -1.0 {
        "📉"
    } else {
        "➡️ "
    };
    let trend_str = if trend > 0.5 {
        format!("+{:.1}", trend)
    } else if trend < -0.5 {
        format!("{:.1}", trend)
    } else {
        "stable".to_string()
    };
    out.push(format!(
        "{}  Forecast  short: {}%  long: {}%  trend: {}  (a projection from the run trend, not a time span; last {} runs: newest 3 vs the {} before)",
        trend_icon,
        forecast_24h,
        forecast_7d,
        trend_str,
        runs.len(),
        runs.len() - 3,
    ));
    // INT-279 G2: a run with no warnings, no failures and full health is not declining,
    // whatever older runs said. A recovered dip is not a decline, so no trend advisory fires.
    let clean = warnings == 0 && failed == 0 && health == 100;
    // INT-279 G3 and G4: every advisory states facts it can show. None names a cause the code
    // never established, and a warning carries its evidence and one next move.
    let intent_count = active_intents.len();
    if clean && trend.abs() <= 0.5 {
        out.push("  💚  Stable — no concerns".to_string());
    } else if !clean && trend < -1.0 {
        out.push(format!(
            "  ⚠️   Health is falling: the newest 3 of the last {} runs average {:.0}%, the {} before them {:.0}%",
            runs.len(),
            recent_avg,
            runs.len() - 3,
            older_avg
        ));
        let named: Vec<String> = problems
            .iter()
            .map(|p| format!("{} ({})", p.name, p.status))
            .collect();
        if named.is_empty() {
            out.push(
                "       No check is warning or failing; health is below 100% this run".to_string(),
            );
        } else {
            out.push(format!("       Not passing now: {}", named.join(", ")));
        }
        match problems.iter().find_map(|p| p.fix.as_deref()) {
            Some(fix) => out.push(format!("       Next: {}", fix)),
            None => {
                out.push("       Next: no recovery step is recorded for these checks".to_string())
            }
        }
    } else if intent_count > 4 {
        out.push(format!(
            "  💡  High intent load ({intent_count} active) — consider completing before opening a new intent"
        ));
    }
    if !active_intents.is_empty() {
        out.push(format!("  📋  In progress: {}", active_intents.join(", ")));
    }
    out
}

/// INT-279 G11: the health of each past doctor run, newest first, read from event payloads.
/// Returns the healths it read and how many payloads it could not read. A payload with no
/// readable health is left out and counted, never replaced with the current run's health.
pub(crate) fn run_healths(payloads: &[Option<String>]) -> (Vec<i64>, usize) {
    let mut runs = Vec::new();
    let mut skipped = 0;
    for p in payloads {
        match p
            .as_deref()
            .and_then(|p| serde_json::from_str::<serde_json::Value>(p).ok())
            .and_then(|v| v["detail"]["health"].as_i64())
        {
            Some(h) => runs.push(h),
            None => skipped += 1,
        }
    }
    (runs, skipped)
}

/// INT-279 G11: the line d prints when past runs were left out, or nothing when none were.
pub(crate) fn skipped_note(skipped: usize) -> Option<String> {
    match skipped {
        0 => None,
        1 => Some("   History  1 past run had no readable health and was left out".to_string()),
        n => Some(format!(
            "   History  {} past runs had no readable health and were left out",
            n
        )),
    }
}

/// INT-279 characterisation and gates: what forecast_lines says. G1's red is commit 9d808f0f
/// (the warning on the 2026-10-06 shape); the old wording these replace is pinned at d56f7c8c.
#[cfg(test)]
mod forecast_tests {
    use super::{forecast_lines, run_trend, Problem};

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn problem(name: &str, status: &'static str, fix: Option<&str>) -> Problem {
        Problem {
            name: name.to_string(),
            status,
            fix: fix.map(|f| f.to_string()),
        }
    }

    // G2: the 2026-10-06 history with a clean current run prints the forecast and no advisory.
    #[test]
    fn g2_clean_run_after_a_dip_does_not_warn() {
        let runs = [100, 92, 92, 98, 98, 98, 98, 98, 98, 98];
        assert_eq!(
            forecast_lines(&runs, 100, 0, 0, &[], &[]),
            lines(&["📉  Forecast  short: 98%  long: 93%  trend: -3.3  (a projection from the run trend, not a time span; last 10 runs: newest 3 vs the 7 before)"])
        );
    }

    // G2 and G3: a real decline warns, and names its window, the averages it compared, the
    // check not passing now, and that check's recorded recovery as the next move.
    #[test]
    fn g3_a_failing_run_warns_with_its_evidence() {
        let runs = [80, 92, 92, 98, 98, 98, 98, 98, 98, 98];
        let problems = [problem(
            "Git Repository",
            "fail",
            Some("commit or stash tracked changes"),
        )];
        assert_eq!(
            forecast_lines(&runs, 80, 0, 1, &problems, &[]),
            lines(&[
                "📉  Forecast  short: 75%  long: 60%  trend: -10.0  (a projection from the run trend, not a time span; last 10 runs: newest 3 vs the 7 before)",
                "  ⚠️   Health is falling: the newest 3 of the last 10 runs average 88%, the 7 before them 98%",
                "       Not passing now: Git Repository (fail)",
                "       Next: commit or stash tracked changes",
            ])
        );
    }

    // G3: health capped with nothing warning or failing (a critical check that could not run)
    // says so, and says no recovery is recorded, rather than inventing one.
    #[test]
    fn g3_no_named_check_and_no_recovery_say_so() {
        let runs = [50, 50, 50, 100, 100, 100];
        assert_eq!(
            forecast_lines(&runs, 50, 0, 0, &[], &[]),
            lines(&[
                "📉  Forecast  short: 25%  long: 0%  trend: -50.0  (a projection from the run trend, not a time span; last 6 runs: newest 3 vs the 3 before)",
                "  ⚠️   Health is falling: the newest 3 of the last 6 runs average 50%, the 3 before them 100%",
                "       No check is warning or failing; health is below 100% this run",
                "       Next: no recovery step is recorded for these checks",
            ])
        );
    }

    // G4: an intent in progress is a fact on its own line, never the reason for a dip.
    #[test]
    fn g4_an_intent_in_progress_is_a_fact_not_a_reason() {
        let runs = [96, 96, 96, 100, 100, 100];
        let problems = [problem("Git Repository", "warn", None)];
        let intents = vec!["INT-279".to_string()];
        assert_eq!(
            forecast_lines(&runs, 96, 1, 0, &problems, &intents),
            lines(&[
                "📉  Forecast  short: 94%  long: 88%  trend: -4.0  (a projection from the run trend, not a time span; last 6 runs: newest 3 vs the 3 before)",
                "  ⚠️   Health is falling: the newest 3 of the last 6 runs average 96%, the 3 before them 100%",
                "       Not passing now: Git Repository (warn)",
                "       Next: no recovery step is recorded for these checks",
                "  📋  In progress: INT-279",
            ])
        );
    }

    // G4: no branch of the advisory chain asserts a cause it never established.
    #[test]
    fn g4_no_advisory_names_a_cause() {
        let warn = [problem("Git Repository", "warn", None)];
        let five: Vec<String> = (275..280).map(|i| format!("INT-{}", i)).collect();
        let one = vec!["INT-279".to_string()];
        let mut all: Vec<String> = Vec::new();
        all.extend(forecast_lines(&[100, 100, 100, 100], 100, 0, 0, &[], &[]));
        all.extend(forecast_lines(&[100, 100, 100, 100], 100, 0, 0, &[], &one));
        all.extend(forecast_lines(
            &[96, 96, 96, 100, 100, 100],
            96,
            1,
            0,
            &warn,
            &[],
        ));
        all.extend(forecast_lines(
            &[96, 96, 96, 100, 100, 100],
            96,
            1,
            0,
            &warn,
            &one,
        ));
        all.extend(forecast_lines(&[96, 96, 96, 96], 96, 1, 0, &warn, &five));
        all.extend(forecast_lines(&[90, 90, 90], 90, 1, 0, &warn, &one));
        let causal = [
            "no active work",
            "expected pattern",
            "recovery expected",
            "investigate",
        ];
        for line in &all {
            for phrase in causal {
                assert!(!line.contains(phrase), "advisory asserts a cause: {}", line);
            }
        }
        assert!(all
            .iter()
            .any(|l| l.contains("High intent load (5 active)")));
    }

    #[test]
    fn steady_history_is_stable() {
        let runs = [100, 100, 100, 100];
        assert_eq!(
            forecast_lines(&runs, 100, 0, 0, &[], &[]),
            lines(&[
                "➡️   Forecast  short: 100%  long: 100%  trend: stable  (a projection from the run trend, not a time span; last 4 runs: newest 3 vs the 1 before)",
                "  💚  Stable — no concerns"
            ])
        );
    }

    // G5: the trend compares the newest 3 runs with the older ones, so it needs one run on
    // each side. With 0 to 3 runs the forecast says so, with the count, and prints no number.
    #[test]
    fn g5_under_four_runs_says_not_enough_history() {
        assert_eq!(
            forecast_lines(&[], 100, 0, 0, &[], &[]),
            lines(&["   Forecast  not enough history (0 runs)"])
        );
        assert_eq!(
            forecast_lines(&[100], 100, 0, 0, &[], &[]),
            lines(&["   Forecast  not enough history (1 run)"])
        );
        assert_eq!(
            forecast_lines(&[100, 100], 100, 0, 0, &[], &[]),
            lines(&["   Forecast  not enough history (2 runs)"])
        );
        assert_eq!(
            forecast_lines(&[90, 90, 90], 90, 0, 0, &[], &[]),
            lines(&["   Forecast  not enough history (3 runs)"])
        );
    }

    fn after_icon(line: &str) -> &str {
        line.find("Forecast").map(|i| &line[i..]).unwrap_or(line)
    }

    #[test]
    fn int393_f0014_the_forecast_does_not_name_a_time_span() {
        let runs = [80, 92, 92, 98, 98, 98, 98, 98, 98, 98];
        let got = forecast_lines(&runs, 80, 0, 1, &[], &[]);
        assert_eq!(
            after_icon(&got[0]),
            "Forecast  short: 75%  long: 60%  trend: -10.0  (a projection from the run trend, not a time span; last 10 runs: newest 3 vs the 7 before)"
        );
    }

    #[test]
    fn int393_f0014_the_flat_forecast_says_the_same_words() {
        let runs = [100, 92, 92, 98, 98, 98, 98, 98, 98, 98];
        let got = forecast_lines(&runs, 100, 0, 0, &[], &[]);
        assert_eq!(
            after_icon(&got[0]),
            "Forecast  short: 98%  long: 93%  trend: -3.3  (a projection from the run trend, not a time span; last 10 runs: newest 3 vs the 7 before)"
        );
    }

    #[test]
    fn int393_f0014_not_enough_history_is_unchanged() {
        assert_eq!(
            forecast_lines(&[90, 90, 90], 90, 0, 0, &[], &[]),
            lines(&["   Forecast  not enough history (3 runs)"])
        );
    }

    #[test]
    fn int393_f0014_run_trend_matches_the_line() {
        let g3 = [80, 92, 92, 98, 98, 98, 98, 98, 98, 98];
        assert_eq!(run_trend(&g3), Some(-10.0));
        assert_eq!(run_trend(&[90, 90, 90]), None);
    }
}

#[cfg(test)]
mod health_class_tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    /// INT-299 G11. Display code that reads a health value must not turn "no health" into a
    /// number. Every site below is a KNOWN, FILED one: (tree:file, the fallback line, how many,
    /// why). The list may only shrink. A new site fails the test; a fixed site must be removed.
    const KNOWN: &[(&str, &str, usize, &str)] = &[
        (
            "engine:domains/doctor/mod.rs",
            r#".unwrap_or(0);"#,
            1,
            "F-0079",
        ),
        (
            "engine:domains/doctor/mod.rs",
            r#"let current = points.last().map(|p| p.health).unwrap_or(0);"#,
            1,
            "F-0079",
        ),
        (
            "engine:domains/doctor/mod.rs",
            r#"let first = points.first().map(|p| p.health).unwrap_or(0);"#,
            1,
            "F-0079",
        ),
        (
            "engine:domains/doctor/mod.rs",
            r#"let max = points.iter().map(|p| p.health).max().unwrap_or(0);"#,
            1,
            "F-0079",
        ),
        (
            "engine:domains/doctor/mod.rs",
            r#"let min = points.iter().map(|p| p.health).min().unwrap_or(0);"#,
            1,
            "F-0079",
        ),
    ];

    const READS: &[&str] = &[
        r#"["health"]"#,
        "health_cache()",
        "health_status_file()",
        "p.health",
        "health_str",
        "health_events",
        "read_health(",
        r#""health_score""#,
    ];

    fn is_fallback(line: &str) -> bool {
        ["0", "95", "100"].iter().any(|n| {
            line.contains(&format!("unwrap_or({})", n))
                || line.contains(&format!("unwrap_or_else(|_| \"{}\"", n))
        })
    }

    fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                rs_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    fn found() -> BTreeMap<(String, String), usize> {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let roots = [
            ("engine", here.join("src")),
            ("shell", here.join("../shell/novashell/src")),
        ];
        let mut out = BTreeMap::new();
        for (tree, root) in roots {
            let mut files = Vec::new();
            rs_files(&root, &mut files);
            for f in files {
                let mut text = std::fs::read_to_string(&f).unwrap_or_default();
                if let Some(at) = text.find(concat!("mod health_class", "_tests {")) {
                    text.truncate(at);
                }
                let lines: Vec<&str> = text.lines().collect();
                let rel = f
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let mut seen = std::collections::BTreeSet::new();
                for i in 0..lines.len() {
                    if lines[i].trim_start().starts_with("//")
                        || !READS.iter().any(|n| lines[i].contains(n))
                    {
                        continue;
                    }
                    for j in i..(i + 8).min(lines.len()) {
                        if lines[j].trim_start().starts_with("//") {
                            continue;
                        }
                        if is_fallback(lines[j]) && seen.insert(j) {
                            let key = (format!("{}:{}", tree, rel), lines[j].trim().to_string());
                            *out.entry(key).or_insert(0) += 1;
                        }
                        if lines[j].trim_end().ends_with(';') {
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    #[test]
    fn g11_no_health_read_falls_back_to_a_number_except_the_known_filed_sites() {
        let found = found();
        let mut bad = Vec::new();
        for ((file, line), n) in &found {
            let allowed = KNOWN
                .iter()
                .find(|k| k.0 == file && k.1 == line)
                .map_or(0, |k| k.2);
            if *n > allowed {
                bad.push(format!(
                    "NEW  {} x{} (allowed {}): {}",
                    file, n, allowed, line
                ));
            }
        }
        for k in KNOWN {
            let n = found
                .get(&(k.0.to_string(), k.1.to_string()))
                .copied()
                .unwrap_or(0);
            if n < k.2 {
                bad.push(format!(
                    "GONE {} x{} (listed {}): {} -- remove it from KNOWN",
                    k.0, n, k.2, k.1
                ));
            }
        }
        assert!(
            bad.is_empty(),
            "health falls back to a number:\n{}",
            bad.join("\n")
        );
    }
}

#[cfg(test)]
mod health_write_tests {
    use super::health_percent;

    fn scratch(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("int299-{}-{}", tag, std::process::id()))
    }

    // INT-299 G3: nothing determinable is not 0%.
    #[test]
    fn g3_nothing_determinable_is_unknown_not_zero() {
        assert_eq!(health_percent(0, 0, false), None);
        assert_eq!(health_percent(0, 0, true), None);
    }

    // INT-299 G3: checks ran and none passed is a real 0.
    #[test]
    fn g3_a_measured_zero_stays_zero() {
        assert_eq!(health_percent(0, 5, false), Some(0));
    }

    // INT-299 G3: measured numbers do not move.
    #[test]
    fn g3_measured_numbers_are_unchanged() {
        assert_eq!(health_percent(25, 28, false), Some(89));
        assert_eq!(health_percent(25, 28, true), Some(50));
        assert_eq!(health_percent(28, 28, false), Some(100));
    }

    // INT-299 G6: unmeasured writes no number and removes the stale file.
    #[test]
    fn g6_unmeasured_leaves_no_number_and_removes_the_stale_file() {
        let dir = scratch("none");
        let _ = std::fs::remove_dir_all(&dir);
        let f = dir.join("health-status");
        zero_core::paths::write_health(&f, Some(89)).unwrap();
        assert_eq!(zero_core::paths::read_health_at(&f), Some(89));
        zero_core::paths::write_health(&f, None).unwrap();
        let after = zero_core::paths::read_health_at(&f);
        let exists = f.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after, None, "an unmeasured run left a number behind");
        assert!(!exists, "the stale health file was not removed");
    }

    // INT-299 G6: 10,000 reads against a writer running flat out, none empty or unparseable.
    #[test]
    fn g6_a_reader_never_sees_a_partial_file_while_the_writer_rewrites_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let dir = scratch("race");
        let _ = std::fs::remove_dir_all(&dir);
        let f = dir.join("health-status");
        zero_core::paths::write_health(&f, Some(89)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (f2, stop2) = (f.clone(), stop.clone());
        let writer = std::thread::spawn(move || {
            let mut i: u32 = 0;
            while !stop2.load(Ordering::Relaxed) {
                let _ = zero_core::paths::write_health(&f2, Some(if i % 2 == 0 { 89 } else { 90 }));
                i += 1;
            }
        });
        let mut bad = 0u32;
        for _ in 0..10_000 {
            if zero_core::paths::read_health_at(&f).is_none() {
                bad += 1;
            }
        }
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(bad, 0, "reads that saw no number while the writer ran");
    }

    // INT-299 G6: run uses the one writer and the one score. Scans the code above this module.
    #[test]
    fn g6_run_uses_the_one_writer_and_the_one_score() {
        let src = include_str!("mod.rs");
        let code = src.split("mod health_write_tests").next().unwrap();
        let in_place = ["std::fs", "::write(&health_file"].concat();
        let collapse = ["checked_div", "(determinable)"].concat();
        assert!(
            !code.contains(&in_place),
            "run still writes the health cache in place"
        );
        assert!(
            !code.contains(&collapse),
            "the score still collapses nothing determinable into a number"
        );
    }
}

#[cfg(test)]
mod history_tests {
    use super::{run_healths, skipped_note};

    // INT-279 G11: a payload with no readable health is left out and counted, never replaced
    // with the current run's health. Shapes: a run event, a health_check_failed detail, a row
    // with no payload, and text that is not JSON.
    #[test]
    fn g11_unreadable_history_is_skipped_and_counted() {
        let payloads = vec![
            Some(r#"{"detail":{"health":92}}"#.to_string()),
            Some(r#"{"detail":{"check_id":"git"}}"#.to_string()),
            None,
            Some("not json".to_string()),
            Some(r#"{"detail":{"health":100}}"#.to_string()),
        ];
        assert_eq!(run_healths(&payloads), (vec![92, 100], 3));
    }

    // INT-279 G11: the skipped count is reported, and a clean history says nothing.
    #[test]
    fn g11_the_skipped_count_is_reported() {
        assert_eq!(skipped_note(0), None);
        assert_eq!(
            skipped_note(1).as_deref(),
            Some("   History  1 past run had no readable health and was left out")
        );
        assert_eq!(
            skipped_note(3).as_deref(),
            Some("   History  3 past runs had no readable health and were left out")
        );
    }
}

pub fn forecast(ctx: &AppContext) -> CoreResult<()> {
    let conn = &ctx.runtime.db;

    let mut stmt = conn.prepare(
        "SELECT payload, timestamp FROM events WHERE domain='doctor' ORDER BY timestamp DESC LIMIT 10"
    ).map_err(crate::errors::CoreError::Database)?;

    struct HealthPoint {
        health: i64,
        warnings: i64,
    }

    let points: Vec<HealthPoint> = stmt
        .query_map([], |row| {
            let payload: String = row.get(0)?;
            Ok(payload)
        })
        .map_err(crate::errors::CoreError::Database)?
        .filter_map(|r| r.ok())
        .filter_map(|p| {
            let v: serde_json::Value = serde_json::from_str(&p).ok()?;
            let health = v["detail"]["health"].as_i64()?;
            let warnings = v["detail"]["warnings"].as_i64().unwrap_or(0);
            Some(HealthPoint { health, warnings })
        })
        .collect();

    if points.is_empty() {
        println!("  {} No health history to forecast from", "○".dimmed());
        return Ok(());
    }

    println!("{}", "🔮 Health Forecast".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());

    let current = points.first().map(|p| p.health).unwrap_or(0);
    let avg_warnings = points.iter().map(|p| p.warnings).sum::<i64>() / points.len() as i64;

    // Simple linear trend from last 5 readings
    let recent: Vec<i64> = points.iter().take(5).map(|p| p.health).rev().collect();
    let trend_delta: i64 = if recent.len() >= 2 {
        let first = recent[0];
        let last = *recent.last().unwrap();
        (last - first) / (recent.len() as i64 - 1)
    } else {
        0
    };

    let predicted = (current + trend_delta).clamp(0, 100);

    println!(
        "  {} Current health:   {}%",
        "▶".dimmed(),
        current.to_string().bright_white()
    );
    println!(
        "  {} Recent trend:     {} per run",
        "▶".dimmed(),
        if trend_delta >= 0 {
            format!("+{}", trend_delta).green().to_string()
        } else {
            format!("{}", trend_delta).yellow().to_string()
        }
    );
    println!(
        "  {} Avg warnings:     {} per run",
        "▶".dimmed(),
        avg_warnings
    );
    println!();

    // Prediction
    let pred_str = match predicted {
        p if p >= 95 => format!("{}% ✅ Excellent", p).bright_green().to_string(),
        p if p >= 85 => format!("{}% ✓ Good", p).green().to_string(),
        p if p >= 75 => format!("{}% ⚠️  Watch", p).yellow().to_string(),
        p => format!("{}% ❌ Needs attention", p).red().to_string(),
    };
    println!("  {} Next run forecast: {}", "🔮".cyan(), pred_str);

    // Risk factors
    println!();
    println!("  {} Risk factors:", "⚠️".yellow());
    let mut risks = 0;

    if avg_warnings >= 2 {
        println!("    • Persistent warnings — {} avg per run", avg_warnings);
        risks += 1;
    }
    if trend_delta < 0 {
        println!(
            "    • Declining trend — health dropping {} per run",
            trend_delta
        );
        risks += 1;
    }
    if current < 95 {
        println!("    • Below optimal — currently {}% (target 95%+)", current);
        risks += 1;
    }

    if risks == 0 {
        println!("    ✅ No risk factors detected");
    }

    // Recommendations
    println!();
    println!("  {} Recommendations:", "💡".cyan());
    if current < 95 {
        println!("    • Run 'csd' to simulate what's causing the warning");
        println!("    • Run 'cwh' to see health trajectory");
    } else {
        println!("    • System on track — maintain current practices");
    }

    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

pub fn run_quick(_ctx: &AppContext) -> CoreResult<()> {
    use colored::*;
    // Only run critical checks — fast subset
    // INT-222: DERIVED, not copied. The old hardcoded five contained git-is-dirty and
    // scripts-executable, while boot errors and disk space were absent entirely. Deleting a
    // check also meant editing two lists, and only the compiler noticed the second.
    let checks: Vec<CheckResult> = from_engine()
        .into_iter()
        .filter(|c| c.tier == Tier::Critical)
        .collect();
    let passed = checks.iter().filter(|c| c.status == Status::Pass).count();
    println!();
    for check in &checks {
        let icon = match check.status {
            Status::Pass => "✅".to_string(),
            Status::Warn => "⚠️ ".to_string(),
            Status::Fail | Status::Blocked => "❌".to_string(),
            Status::Unknown => "❔".to_string(),
        };
        println!(
            "  {}  {:<28} {}",
            icon,
            check.name.bright_white(),
            check.message.dimmed()
        );
    }
    println!();
    // INT-222: the same verdict the full panel uses. This block said CRITICAL where the
    // panel said DEGRADED for the identical condition, and neither counted Unknown at all --
    // so a check that could not run rendered the system green.
    let health = match verdict(&checks) {
        Verdict::Red => "DEGRADED",
        Verdict::Amber => "ADVISORY",
        Verdict::Green => "HEALTHY",
    };
    // INT-222: the colour comes from the SAME verdict as the word. These were separate
    // rules, so an Unknown at critical tier gave DEGRADED in bright green -- the word said
    // one thing and the colour said another, in the same string.
    let health_color = match verdict(&checks) {
        Verdict::Red => health.bright_red().to_string(),
        Verdict::Amber => health.bright_yellow().to_string(),
        Verdict::Green => health.bright_green().to_string(),
    };
    println!(
        "  {} {}/{} checks  {}",
        "⚡ Quick check:".bright_cyan(),
        passed,
        checks.len(),
        health_color
    );
    println!();
    Ok(())
}
pub fn run_history(ctx: &AppContext) -> CoreResult<()> {
    use colored::*;
    // health_patterns holds the history: health_pct is an integer percent and
    // timestamp is unix seconds, the same clock the writer stores. A fresh
    // database has no table yet; that is empty history, not an error.
    let rows: Vec<(i64, i64)> = match ctx.runtime.db.prepare(
        "SELECT health_pct, timestamp FROM health_patterns ORDER BY timestamp DESC LIMIT 20",
    ) {
        Ok(mut stmt) => stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect(),
        Err(rusqlite::Error::SqliteFailure(_, Some(msg))) if msg.contains("no such table") => {
            Vec::new()
        }
        Err(e) => return Err(e.into()),
    };
    println!();
    println!("  {} Doctor History", "📊".normal());
    println!("  {}", "─".repeat(48).dimmed());
    if rows.is_empty() {
        println!(
            "  {} No health history yet — run d regularly to build history",
            "○".dimmed()
        );
    } else {
        for (score, ts) in &rows {
            let dt = chrono::DateTime::from_timestamp(*ts, 0)
                .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            let bar = "█".repeat((*score / 10) as usize);
            let color = if *score >= 95 {
                bar.bright_green()
            } else if *score >= 80 {
                bar.bright_yellow()
            } else {
                bar.bright_red()
            };
            println!(
                "  {} {}%  {}",
                dt.dimmed(),
                score.to_string().bright_white(),
                color
            );
        }
    }
    println!();
    Ok(())
}

#[cfg(test)]
mod f0110_tests {
    fn scratch_ctx(root: &std::path::Path) -> crate::app::context::AppContext {
        crate::app::context::AppContext {
            runtime: crate::runtime::Runtime {
                root: root.to_path_buf(),
                logs: root.join("logs"),
                cache: root.join("cache"),
                snapshots: root.join("snapshots"),
                locks: root.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: root.display().to_string(),
            core_root: root.display().to_string(),
            source_root: root.join("zero").display().to_string(),
        }
    }

    /// F-0110. horizon_snapshots has no score column. The health row is in
    /// health_patterns. run_history still asks for score.
    #[test]
    fn f0110_history_reads_health_patterns() {
        let root = std::env::temp_dir().join(format!(
            "core-f0110-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ctx = scratch_ctx(&root);
        ctx.runtime
            .db
            .execute_batch(
                "CREATE TABLE horizon_snapshots (
                    id INTEGER PRIMARY KEY,
                    horizon TEXT,
                    snapshot TEXT,
                    created_at INTEGER
                );
                CREATE TABLE health_patterns (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    timestamp INTEGER NOT NULL,
                    health_pct INTEGER NOT NULL,
                    integrity_pct INTEGER NOT NULL,
                    checks_passed INTEGER NOT NULL,
                    checks_warned INTEGER NOT NULL,
                    checks_failed INTEGER NOT NULL,
                    trigger_type TEXT NOT NULL DEFAULT 'manual'
                );
                ALTER TABLE health_patterns ADD COLUMN checks_unknown INTEGER NOT NULL DEFAULT 0;
                INSERT INTO health_patterns (
                    timestamp, health_pct, integrity_pct, checks_passed,
                    checks_warned, checks_failed, checks_unknown, trigger_type
                ) VALUES (1, 87, 0, 0, 0, 0, 0, 'manual');",
            )
            .unwrap();
        super::run_history(&ctx).expect("run_history reads health_patterns");
    }
}

/// INT-269: the check set's path, built in ONE place. from_engine() and check_one() both ask here.
fn check_set_path() -> std::path::PathBuf {
    zero_core::paths::registry_dir().join("doctor/checks.toml")
}

/// INT-269 step 3 (a): `core doctor check <id>` -- run ONE check, read-only.
///
/// It never enters the full run, so no health_patterns row, prediction outcome, health-status
/// cache, event or notification can be written from here: the read-only property is the CALL
/// PATH, not a flag. Exits: 0 Pass, 1 Fail, 2 Unknown or Blocked, 3 Warn, 64 an undeclared id.
pub fn check(_ctx: &AppContext, id: &str) -> CoreResult<()> {
    let code = check_one(id);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Colour is DERIVED from zero_doctor::is_red and the status, not a second rule: green when it
/// passes, yellow for a safe abort (Unknown or Blocked: not enough to judge -- INT-270), red
/// otherwise. The rendered Status line still says "Safe abort" or "Failure", so red never hides
/// which one it is. The match below has no catch-all -- a new status fails to compile here.
fn check_one(id: &str) -> i32 {
    use zero_doctor::Status as ES;
    let path = check_set_path();
    let reg = match zero_doctor::Registry::load(&path) {
        Ok(r) => r,
        Err(e) => {
            eprintln!(
                "UNDETERMINED -- could not load the check set at {}: {}",
                path.display(),
                e
            );
            return 2;
        }
    };
    let Some(d) = reg.checks.iter().find(|d| d.id == id) else {
        let mut ids: Vec<&str> = reg.checks.iter().map(|d| d.id.as_str()).collect();
        ids.sort();
        eprintln!("REFUSED -- no check named '{}'. Nothing was run.", id);
        eprintln!("  declared: {}", ids.join(", "));
        return 64;
    };
    let o = zero_doctor::run_one(d);
    if zero_doctor::is_red(o.status) {
        let text = zero_doctor::render(&o);
        match o.status {
            ES::Unknown | ES::Blocked => print!("{}", text.yellow()),
            ES::Fail | ES::Warn | ES::Pass => print!("{}", text.red()),
        }
    } else {
        println!("{}", format!("PASS -- {} -- {}", o.name, o.message).green());
    }
    match o.status {
        ES::Pass => 0,
        ES::Fail => 1,
        ES::Unknown | ES::Blocked => 2,
        ES::Warn => 3,
    }
}

/// The check set is DECLARED in registry/doctor/checks.toml and measured by probes in that
/// crate. This function is the seam: it loads the declarations, runs them, and maps each
/// Outcome to the CheckResult the panel already consumes. Everything downstream is untouched.
///
/// BOTH MAPPINGS BELOW ARE EXHAUSTIVE WITH NO CATCH-ALL. A new variant fails to compile here
/// instead of quietly defaulting -- the same rule the probe dispatcher uses.
///
/// INT-222: this runs every check eagerly, so run_quick filters 32 results down to 3 --
/// measured at 0.49s against the old hardcoded list's 0.04s. Deliberately NOT restructured
/// into a lazy registry of Tier plus closure pairs: run_quick has exactly one caller, the
/// hand-typed doctor quick command, so half a second buys nothing on a path nobody waits on.
/// And moving the tier onto a registry entry would take it off CheckResult, which is what
/// makes the compiler force a classification at every construction site.
/// Revisit only if this lands somewhere hot -- a prompt, a shell start, a service.
///
/// ⭐ ANSWERED 2026-09-18, BY INT-222 PHASE 2. The concern above is CORRECT and the new
/// design does not violate it, so this note stays rather than being quietly overwritten.
///
///   THE WARNING      moving the tier onto a registry entry takes it OFF CheckResult,
///                    and that is what forces a classification at every construction site.
///   THE DESIGN       the tier moves to the DEFINITION, which is where a declaration
///                    belongs -- but every OUTCOME still carries one, and the engine
///                    REFUSES a definition that declares none. The compiler's job here
///                    becomes validate()'s job there -- earlier, and by name.
///
/// And the performance point survives untouched: all_checks stays eager, because the
/// registry is a list of DECLARATIONS, not of closures to call lazily.
/// THE DOCTOR MEASUREMENTS COME FROM zero-doctor.
fn from_engine() -> Vec<CheckResult> {
    use zero_doctor::{Status as ES, Tier as ET};
    let path = check_set_path();
    let reg = match zero_doctor::Registry::load(&path) {
        Ok(r) => r,
        Err(e) => {
            return vec![CheckResult {
                tier: Tier::Critical,
                section: "Refused".into(),
                id: "check_set".into(),
                name: "Check Set".into(),
                status: Status::Unknown,
                message: format!("could not load the check set -- {}", e),
                fix: Some("Verify registry/doctor/checks.toml".into()),
            }];
        }
    };
    let mut out: Vec<CheckResult> = reg
        .refused
        .iter()
        .map(|(id, e)| CheckResult {
            tier: Tier::System,
            section: "Refused".into(),
            id: id.clone(),
            name: id.clone(),
            status: Status::Unknown,
            message: format!("definition refused -- {}", e),
            fix: Some("Correct the declaration in checks.toml".into()),
        })
        .collect();
    for o in zero_doctor::run_all(&reg) {
        out.push(CheckResult {
            tier: match o.tier {
                ET::Critical => Tier::Critical,
                ET::System => Tier::System,
                ET::User => Tier::User,
                ET::Info => Tier::Info,
            },
            section: o.section,
            id: o.id,
            name: o.name,
            status: match o.status {
                ES::Pass => Status::Pass,
                ES::Warn => Status::Warn,
                ES::Fail => Status::Fail,
                ES::Blocked => Status::Blocked,
                ES::Unknown => Status::Unknown,
            },
            message: o.message,
            fix: o.recovery,
        });
    }
    out
}

/// INT-380. The event of a failed check. The id, the name and the message come from a probe, and
/// a message can hold a quote, a backslash or a line break, so each is made with `json_text`.
pub(crate) fn failed_check_payload(check: &CheckResult) -> String {
    format!(
        r#"{{"check_id":{},"check_name":{},"message":{}}}"#,
        crate::runtime::json_text(&check.id),
        crate::runtime::json_text(&check.name),
        crate::runtime::json_text(&check.message)
    )
}

/// INT-380: the failed-check event is JSON for any message text.
#[cfg(test)]
mod int380_payload_tests {
    use super::{failed_check_payload, CheckResult, Status, Tier};

    fn check(id: &str, name: &str, message: &str) -> CheckResult {
        CheckResult {
            section: "System".to_string(),
            id: id.to_string(),
            name: name.to_string(),
            status: Status::Fail,
            tier: Tier::System,
            message: message.to_string(),
            fix: None,
        }
    }

    #[test]
    fn int380_a_failed_check_with_a_quote_or_a_line_break_is_json() {
        let msg = "can't read \"a\\b\"\nsecond line";
        let c = check("x\"y", "name \\ here", msg);
        let v: serde_json::Value =
            serde_json::from_str(&failed_check_payload(&c)).expect("the payload is JSON");
        assert_eq!(v["message"], msg);
        assert_eq!(v["check_id"], "x\"y");
        assert_eq!(v["check_name"], "name \\ here");
    }

    #[test]
    fn int380_a_failed_check_with_plain_text_is_written_as_before() {
        let c = check("disk", "Disk space", "only 3 GB left");
        assert_eq!(
            failed_check_payload(&c),
            r#"{"check_id":"disk","check_name":"Disk space","message":"only 3 GB left"}"#
        );
    }
}

/// INT-376: what `core doctor run` exits with, decided from the checks alone.
#[cfg(test)]
mod exit_code_tests {
    use super::{exit_code, failed_count, CheckResult, Status, Tier};

    fn check(status: Status, tier: Tier) -> CheckResult {
        CheckResult {
            section: "System".to_string(),
            id: "t".to_string(),
            name: "t".to_string(),
            status,
            tier,
            message: String::new(),
            fix: None,
        }
    }

    #[test]
    fn a_failed_judging_check_exits_1_in_every_tier() {
        for tier in [Tier::Critical, Tier::System, Tier::User] {
            let checks = [check(Status::Pass, tier), check(Status::Fail, tier)];
            assert_eq!(exit_code(&checks), 1, "{tier:?}");
            assert_eq!(failed_count(&checks), 1, "{tier:?}");
        }
    }

    #[test]
    fn warn_unknown_blocked_and_pass_exit_0() {
        let checks = [
            check(Status::Pass, Tier::Critical),
            check(Status::Warn, Tier::System),
            check(Status::Unknown, Tier::Critical),
            check(Status::Blocked, Tier::User),
        ];
        assert_eq!(exit_code(&checks), 0);
        assert_eq!(failed_count(&checks), 0);
    }

    #[test]
    fn an_info_tier_failure_never_counts_and_nothing_exits_0() {
        assert_eq!(exit_code(&[check(Status::Fail, Tier::Info)]), 0);
        assert_eq!(exit_code(&[]), 0);
    }

    #[test]
    fn the_count_is_every_failed_judging_check() {
        let checks = [
            check(Status::Fail, Tier::Critical),
            check(Status::Fail, Tier::System),
            check(Status::Fail, Tier::Info),
            check(Status::Pass, Tier::System),
        ];
        assert_eq!(failed_count(&checks), 2);
        assert_eq!(exit_code(&checks), 1);
    }
}
