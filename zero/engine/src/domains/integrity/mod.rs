// INT-184 — Doctor Integrity Engine
// Phase 0: Core infrastructure — traits, types, pipeline, logging
//
// Architecture (non-negotiable):
// Phase A — Scan    (pure, no mutation)
// Phase B — Plan    (classify issues)
// Phase C — Apply   (safe auto-fixes only)
// Phase D — Re-scan (affected domains only)
// Phase E — Report  (proposals + alerts)

use crate::app::context::AppContext;
use crate::errors::CoreResult;
use colored::*;
use std::path::PathBuf;

// ── Core Types ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Severity {
    AutoFix, // safe, idempotent, no destructive behavior
    Propose, // requires human confirmation, persisted until resolved
    Alert,   // requires human intervention, no auto action
}

#[derive(Debug, Clone, PartialEq)]
pub enum Category {
    Intent,
    Registry,
    Database,
    // INT-358 G3: the docs check was the only constructor. The variant stays
    // because the sort test still proposes one, and as_str still names it.
    #[allow(dead_code)]
    Documentation,
    Shell,
    Temporal,
}

impl Category {
    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Intent => "intent",
            Category::Registry => "registry",
            Category::Database => "database",
            Category::Documentation => "documentation",
            Category::Shell => "shell",
            Category::Temporal => "temporal",
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum FixAction {
    MoveFile {
        from: PathBuf,
        to: PathBuf,
    },
    UpdateRegistryVersion {
        tool: String,
        version: String,
    },
    UpdateRegistryField {
        tool: String,
        field: String,
        value: String,
    },
    InsertDbRow {
        table: String,
        sql: String,
    },
    VacuumDb,
    SyncDocs,
    RebuildJarvisScore,
    UpdateFile {
        path: PathBuf,
        old: String,
        new: String,
    },
}

#[derive(Debug, Clone)]
pub struct IntegrityIssue {
    pub category: Category,
    pub check: &'static str,
    pub severity: Severity,
    pub description: String,
    pub fix: Option<FixAction>,
    pub weight: u8, // 1=trivial 2=minor 3=moderate 4=significant 5=critical
}

impl IntegrityIssue {
    pub fn auto_fix(
        category: Category,
        check: &'static str,
        description: &str,
        fix: FixAction,
        weight: u8,
    ) -> Self {
        Self {
            category,
            check,
            severity: Severity::AutoFix,
            description: description.to_string(),
            fix: Some(fix),
            weight,
        }
    }
    pub fn propose(
        category: Category,
        check: &'static str,
        description: &str,
        fix: FixAction,
        weight: u8,
    ) -> Self {
        Self {
            category,
            check,
            severity: Severity::Propose,
            description: description.to_string(),
            fix: Some(fix),
            weight,
        }
    }
    pub fn alert(category: Category, check: &'static str, description: &str, weight: u8) -> Self {
        Self {
            category,
            check,
            severity: Severity::Alert,
            description: description.to_string(),
            fix: None,
            weight,
        }
    }
}

// ── IntegrityCheck Trait ──────────────────────────────────────────────────────

pub struct IntegrityContext<'a> {
    pub ctx: &'a AppContext,
    pub core_root: PathBuf,
}

impl<'a> IntegrityContext<'a> {
    pub fn new(ctx: &'a AppContext) -> Self {
        Self {
            core_root: PathBuf::from(&ctx.core_root),
            ctx,
        }
    }
}

#[allow(dead_code)]
pub trait IntegrityCheck {
    fn name(&self) -> &'static str;
    fn category(&self) -> Category;
    fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue>;
}

/// What one proposal did, or would do. INT-358.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixVerdict {
    WouldApply,
    Applied,
    Refused(String),
    NeedsHand(String),
}

/// One proposal in a fix report. INT-358.
#[derive(Debug, Clone)]
pub struct FixLine {
    pub id: Option<i64>,
    pub category: String,
    pub check: String,
    pub description: String,
    pub change: Vec<String>,
    pub verdict: FixVerdict,
}

/// The whole `core integrity fix` run. INT-358.
#[derive(Debug, Clone)]
pub struct FixReport {
    pub dry_run: bool,
    pub auto_fixed: usize,
    pub lines: Vec<FixLine>,
}

/// Whether a stored fix can be carried out, refused, or only done by hand.
enum Preflight {
    Apply,
    Refuse(String),
    Hand(String),
}

/// The change a stored proposal would make, decided from the same data apply uses.
fn preview_stored(ctx: &AppContext, action_type: &str, action_data: &str) -> (Vec<String>, Preflight) {
    match action_type {
        "UpdateRegistryVersion" => preview_version(ctx, action_data),
        "MoveFile" => preview_move(action_data),
        _ => (
            vec![action_data.to_string()],
            Preflight::Hand(format!(
                "has no stored {action_type} fix to carry out; apply it by hand"
            )),
        ),
    }
}

fn preview_version(ctx: &AppContext, action_data: &str) -> (Vec<String>, Preflight) {
    let Some((tool, version)) = action_data.split_once('\t') else {
        return (
            vec![],
            Preflight::Refuse(format!(
                "{action_data:?} is not a tool and a version"
            )),
        );
    };
    let path = ctx.fpath("registry/tools.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => return (vec![], Preflight::Refuse(e.to_string())),
    };
    let new_text = match zero_core::registry::set_version(&text, tool, version) {
        Ok(t) => t,
        Err(e) => return (vec![], Preflight::Refuse(e)),
    };
    let Some((n, old_line, new_line)) = first_changed_line(&text, &new_text) else {
        return (
            vec![],
            Preflight::Refuse(format!("setting {tool} to {version} changes no line")),
        );
    };
    (
        vec![
            format!("zero/registry/tools.toml:{n}"),
            format!("- {old_line}"),
            format!("+ {new_line}"),
        ],
        Preflight::Apply,
    )
}

fn first_changed_line(old: &str, new: &str) -> Option<(usize, String, String)> {
    old.lines()
        .zip(new.lines())
        .enumerate()
        .find(|(_, (a, b))| a != b)
        .map(|(i, (a, b))| (i + 1, a.to_string(), b.to_string()))
}

fn preview_move(action_data: &str) -> (Vec<String>, Preflight) {
    let Some((from, to)) = action_data.split_once('\t') else {
        return (
            vec![],
            Preflight::Refuse(format!("{action_data:?} is not a from and a to")),
        );
    };
    let shown = vec![format!("move {from} -> {to}")];
    if !std::path::Path::new(from).exists() {
        return (
            shown,
            Preflight::Refuse(format!("names {from}, which is not there")),
        );
    }
    if std::path::Path::new(to).exists() {
        return (shown, Preflight::Refuse(format!("would overwrite {to}")));
    }
    (shown, Preflight::Apply)
}

fn pending_match_id(
    ctx: &AppContext,
    check: &str,
    subject: &Option<String>,
    data: &str,
) -> Option<i64> {
    ctx.runtime
        .db
        .query_row(
            &format!(
                "SELECT id FROM pending_fixes
                 WHERE check_name = ?1 AND subject IS ?2 AND action_data = ?3 AND {}
                 ORDER BY id LIMIT 1",
                PENDING
            ),
            rusqlite::params![check, subject, data],
            |r| r.get(0),
        )
        .ok()
}

fn line_from_issue(ctx: &AppContext, issue: &IntegrityIssue) -> FixLine {
    let (action_type, action_data) = stored_action(issue);
    let subject = issue.fix.as_ref().and_then(fix_subject);
    let (change, preflight) = preview_stored(ctx, action_type, &action_data);
    let verdict = match preflight {
        Preflight::Apply => FixVerdict::WouldApply,
        Preflight::Refuse(why) => FixVerdict::Refused(why),
        Preflight::Hand(why) => FixVerdict::NeedsHand(why),
    };
    FixLine {
        id: pending_match_id(ctx, issue.check, &subject, &action_data),
        category: issue.category.as_str().to_string(),
        check: issue.check.to_string(),
        description: issue.description.clone(),
        change,
        verdict,
    }
}

struct StoredFix {
    id: i64,
    category: String,
    check_name: String,
    description: String,
    action_type: String,
    action_data: String,
}

/// Pending rows whose check is one this run was given, oldest first.
fn pending_for_checks(ctx: &AppContext, names: &[&str]) -> Vec<StoredFix> {
    if names.is_empty() {
        return Vec::new();
    }
    let marks = vec!["?"; names.len()].join(", ");
    let sql = format!(
        "SELECT id, category, check_name, description, action_type, action_data
         FROM pending_fixes
         WHERE {PENDING} AND check_name IN ({marks})
         ORDER BY created_at, id"
    );
    let Ok(mut stmt) = ctx.runtime.db.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(names.iter()), |r| {
        Ok(StoredFix {
            id: r.get(0)?,
            category: r.get(1)?,
            check_name: r.get(2)?,
            description: r.get(3)?,
            action_type: r.get(4)?,
            action_data: r.get(5)?,
        })
    }) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok).collect()
}

/// Preview when dry_run is true. Otherwise run the pipeline, then carry out each
/// still-pending row of these checks. One refusal does not stop the next row.
pub fn fix_run(
    ctx: &AppContext,
    checks: &[Box<dyn IntegrityCheck>],
    dry_run: bool,
) -> FixReport {
    if dry_run {
        let ictx = IntegrityContext::new(ctx);
        let mut lines = Vec::new();
        for check in checks {
            for issue in check.run(&ictx) {
                if issue.severity != Severity::Propose || issue.fix.is_none() {
                    continue;
                }
                lines.push(line_from_issue(ctx, &issue));
            }
        }
        return FixReport {
            dry_run,
            auto_fixed: 0,
            lines,
        };
    }
    let ictx = IntegrityContext::new(ctx);
    let pipeline = run_pipeline(&ictx, checks);
    let names: Vec<&str> = checks.iter().map(|c| c.name()).collect();
    let mut lines = Vec::new();
    for row in pending_for_checks(ctx, &names) {
        let (change, _) = preview_stored(ctx, &row.action_type, &row.action_data);
        let verdict = match apply_row(ctx, row.id, checks) {
            Ok(()) => FixVerdict::Applied,
            Err(ApplyError::Refused(why)) => FixVerdict::Refused(why),
            Err(ApplyError::NeedsHand(why)) => FixVerdict::NeedsHand(why),
        };
        lines.push(FixLine {
            id: Some(row.id),
            category: row.category,
            check: row.check_name,
            description: row.description,
            change,
            verdict,
        });
    }
    FixReport {
        dry_run,
        auto_fixed: pipeline.auto_fixed,
        lines,
    }
}

// ── DB Init ───────────────────────────────────────────────────────────────────

pub fn ensure_tables(ctx: &AppContext) -> CoreResult<()> {
    ctx.runtime.db.execute_batch(
        "CREATE TABLE IF NOT EXISTS integrity_log (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            category    TEXT    NOT NULL,
            check_name  TEXT    NOT NULL,
            severity    TEXT    NOT NULL,
            description TEXT    NOT NULL,
            weight      INTEGER NOT NULL DEFAULT 1,
            fixed       INTEGER NOT NULL DEFAULT 0,
            fixed_at    INTEGER,
            detected_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS pending_fixes (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            category    TEXT    NOT NULL,
            check_name  TEXT    NOT NULL,
            action_type TEXT    NOT NULL,
            action_data TEXT    NOT NULL,
            description TEXT    NOT NULL,
            created_at  INTEGER NOT NULL,
            applied_at  INTEGER
        );",
    )?;
    // INT-275: a proposal has an identity and can retire without being applied. Additive
    // columns on the existing table, added once; no row is rewritten except pending drift rows,
    // whose subject is the tool already stored as data before the tab.
    for (column, decl) in [
        ("subject", "TEXT"),
        ("retired_at", "INTEGER"),
        ("retired_reason", "TEXT"),
    ] {
        let present: i64 = ctx.runtime.db.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('pending_fixes') WHERE name = ?1",
            [column],
            |r| r.get(0),
        )?;
        if present == 0 {
            ctx.runtime.db.execute_batch(&format!(
                "ALTER TABLE pending_fixes ADD COLUMN {} {};",
                column, decl
            ))?;
        }
    }
    ctx.runtime.db.execute(
        "UPDATE pending_fixes SET subject = substr(action_data, 1, instr(action_data, char(9)) - 1)
         WHERE subject IS NULL AND applied_at IS NULL
           AND action_type = 'UpdateRegistryVersion' AND instr(action_data, char(9)) > 0",
        [],
    )?;
    Ok(())
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ── Pipeline Execution ────────────────────────────────────────────────────────

pub struct PipelineResult {
    pub auto_fixed: usize,
    pub proposed: usize,
    pub alerts: usize,
    pub total_weight: u32,
    pub issue_weight: u32,
}

impl PipelineResult {
    pub fn integrity_pct(&self) -> u32 {
        if self.total_weight == 0 {
            return 100;
        }

        100u32.saturating_sub((self.issue_weight * 100) / self.total_weight)
    }
}

fn apply_safe_fix(fix: &FixAction, ctx: &IntegrityContext) -> bool {
    match fix {
        FixAction::UpdateRegistryVersion { tool, version } => {
            // INT-287 G3: the one registry version writer, shared with the close. A refusal is
            // printed with its reason instead of becoming a bare false.
            let path = ctx.ctx.fpath("registry/tools.toml");
            match zero_core::registry::write_version(&path, tool, version) {
                Ok(_) => true,
                Err(e) => {
                    eprintln!("  {}", e);
                    false
                }
            }
        }
        FixAction::InsertDbRow { table: _, sql } => ctx.ctx.runtime.db.execute_batch(sql).is_ok(),
        FixAction::SyncDocs => std::process::Command::new("zero-docs")
            .arg("sync")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false),
        FixAction::RebuildJarvisScore => {
            // Trigger friday readiness recomputation by running it
            true // score rebuilds on next friday-readiness call
        }
        _ => false, // MoveFile, VacuumDb, config rewrites = not safe
    }
}

fn log_issue(ctx: &IntegrityContext, issue: &IntegrityIssue, fixed: bool) {
    let severity_str = match issue.severity {
        Severity::AutoFix => "auto-fix",
        Severity::Propose => "propose",
        Severity::Alert => "alert",
    };
    // Only insert if no identical unfixed record already exists
    let existing: i64 = ctx.ctx.runtime.db.query_row(
        "SELECT COUNT(*) FROM integrity_log WHERE check_name = ?1 AND description = ?2 AND fixed = 0",
        rusqlite::params![issue.check, issue.description],
        |r| r.get(0),
    ).unwrap_or(0);
    if existing == 0 {
        ctx.ctx.runtime.db.execute(
            "INSERT INTO integrity_log (category, check_name, severity, description, weight, fixed, fixed_at, detected_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                issue.category.as_str(),
                issue.check,
                severity_str,
                issue.description,
                issue.weight,
                if fixed { 1 } else { 0 },
                if fixed { Some(now_ts()) } else { None::<i64> },
                now_ts()
            ],
        ).ok();
    }
}

// ── INT-275: a proposal's identity, and the rows a reader may show ────────────────
//
// A proposal is shown, counted and applied only while a fresh run of its check still finds it.
// Identity is (check_name, subject). The description is display text and carries versions, so it
// is never a key. Retired is not applied: a retired row stays as history, with when and why.

/// The one test of "still pending": not applied and not retired.
const PENDING: &str = "applied_at IS NULL AND retired_at IS NULL";

/// What a fix acts on: the file for a move or an edit, the tool for drift. With the check name
/// this is the proposal's identity. Exhaustive on purpose: a new FixAction must name its subject.
fn fix_subject(fix: &FixAction) -> Option<String> {
    match fix {
        FixAction::MoveFile { from, .. } => Some(from.display().to_string()),
        FixAction::UpdateRegistryVersion { tool, .. } => Some(tool.clone()),
        FixAction::UpdateRegistryField { tool, field, .. } => Some(format!("{}.{}", tool, field)),
        FixAction::InsertDbRow { table, .. } => Some(table.clone()),
        FixAction::VacuumDb => Some("state.db".to_string()),
        FixAction::SyncDocs => Some("docs".to_string()),
        FixAction::RebuildJarvisScore => Some("jarvis-score".to_string()),
        FixAction::UpdateFile { path, .. } => Some(path.display().to_string()),
    }
}

/// The fix as data, so apply carries it out without a re-scan (INT-267 batch 1b; moves, INT-275).
fn fix_data(issue: &IntegrityIssue) -> String {
    match &issue.fix {
        Some(FixAction::UpdateRegistryVersion { tool, version }) => {
            format!("{}\t{}", tool, version)
        }
        Some(FixAction::MoveFile { from, to }) => format!("{}\t{}", from.display(), to.display()),
        _ => issue.description.clone(),
    }
}

/// The action type and stored data persist_proposal writes. One mapping, so a
/// preview describes the same bytes apply carries out.
fn stored_action(issue: &IntegrityIssue) -> (&'static str, String) {
    let action_type = match &issue.fix {
        Some(FixAction::MoveFile { .. }) => "MoveFile",
        Some(FixAction::UpdateRegistryVersion { .. }) => "UpdateRegistryVersion",
        Some(FixAction::VacuumDb) => "VacuumDb",
        Some(FixAction::SyncDocs) => "SyncDocs",
        Some(FixAction::UpdateFile { .. }) => "UpdateFile",
        _ => "Unknown",
    };
    (action_type, fix_data(issue))
}

fn persist_proposal(ctx: &IntegrityContext, issue: &IntegrityIssue) {
    let (action_type, action_data) = stored_action(issue);
    let subject = issue.fix.as_ref().and_then(fix_subject);
    // INT-275: the same check, subject and fix already pending is the same proposal. A new fix
    // for the same identity is a new row; the reconcile retires the older one as superseded.
    let exists: i64 = ctx
        .ctx
        .runtime
        .db
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM pending_fixes
                 WHERE check_name = ?1 AND subject IS ?2 AND action_data = ?3 AND {}",
                PENDING
            ),
            rusqlite::params![issue.check, subject, &action_data],
            |r| r.get(0),
        )
        .unwrap_or(0);

    if exists == 0 {
        ctx.ctx.runtime.db.execute(
            "INSERT INTO pending_fixes (category, check_name, action_type, action_data, description, created_at, subject)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                issue.category.as_str(),
                issue.check,
                action_type,
                &action_data,
                &issue.description,
                now_ts(),
                subject
            ],
        ).ok();
    }
}

/// INT-275: after a run, every pending row is still found or retired with its reason. First
/// match wins: check removed, pre-275 row, superseded by #N, resolved. A check that did not run
/// in this pipeline (a partial run) says nothing about its rows; they are left alone.
fn reconcile(ctx: &IntegrityContext, ran: &[&'static str], found: &[&IntegrityIssue]) {
    let db = &ctx.ctx.runtime.db;
    let suite: Vec<&'static str> = build_check_suite().iter().map(|c| c.name()).collect();
    let rows: Vec<(i64, String, Option<String>)> = match db.prepare(&format!(
        "SELECT id, check_name, subject FROM pending_fixes WHERE {} ORDER BY id DESC",
        PENDING
    )) {
        Ok(mut stmt) => {
            let x: Vec<(i64, String, Option<String>)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map(|it| it.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            x
        }
        Err(_) => return,
    };
    // Newest first, so the first row seen for an identity is the one that stays.
    let mut newest: std::collections::HashMap<(String, String), i64> =
        std::collections::HashMap::new();
    for (id, check, subject) in &rows {
        let ran_now = ran.contains(&check.as_str());
        let reason = if !suite.contains(&check.as_str()) {
            Some("check removed".to_string())
        } else if subject.is_none() {
            Some("pre-275 row".to_string())
        } else if !ran_now {
            None
        } else {
            let subject = subject.clone().unwrap_or_default();
            let key = (check.clone(), subject.clone());
            if let Some(newer) = newest.get(&key) {
                Some(format!("superseded by #{}", newer))
            } else {
                newest.insert(key, *id);
                let still_found = found.iter().any(|i| {
                    i.check == check.as_str()
                        && i.fix.as_ref().and_then(fix_subject).as_deref() == Some(subject.as_str())
                });
                if still_found {
                    None
                } else {
                    Some("resolved".to_string())
                }
            }
        };
        if let Some(reason) = reason {
            db.execute(
                &format!(
                    "UPDATE pending_fixes SET retired_at = ?1, retired_reason = ?2 WHERE id = ?3 AND {}",
                    PENDING
                ),
                rusqlite::params![now_ts(), reason, id],
            )
            .ok();
        }
    }
}

/// Run the full integrity pipeline with all provided checks.
/// Phase A → B → C → D → E
pub fn run_pipeline(ctx: &IntegrityContext, checks: &[Box<dyn IntegrityCheck>]) -> PipelineResult {
    // Phase A — Scan (pure, no mutation)
    let mut all_issues: Vec<IntegrityIssue> = vec![];
    for check in checks {
        let issues = check.run(ctx);
        all_issues.extend(issues);
    }

    // One unit for every check that ran, plus each found issue's own weight.
    // A check that returned nothing is that unit and nothing more. No * 3.
    let found_weight: u32 = all_issues.iter().map(|i| i.weight as u32).sum();
    let total_weight: u32 = found_weight + checks.len() as u32;

    // Phase B — Plan (classify)
    let auto_fixable: Vec<&IntegrityIssue> = all_issues
        .iter()
        .filter(|i| i.severity == Severity::AutoFix && i.fix.is_some())
        .collect();
    let proposals: Vec<&IntegrityIssue> = all_issues
        .iter()
        .filter(|i| i.severity == Severity::Propose)
        .collect();
    let alerts: Vec<&IntegrityIssue> = all_issues
        .iter()
        .filter(|i| i.severity == Severity::Alert)
        .collect();

    // Phase C — Apply safe auto-fixes
    let mut auto_fixed = 0;
    let mut post_fix_issues = all_issues.clone();

    for issue in &auto_fixable {
        if let Some(fix) = &issue.fix {
            // INT-241: skip if this check was already fixed in last 5 minutes (dedup)
            let recently_fixed: i64 = ctx.ctx.runtime.db.query_row(
                "SELECT COUNT(*) FROM integrity_log WHERE check_name = ?1 AND fixed = 1 AND detected_at > ?2",
                rusqlite::params![issue.check, now_ts() - 300],
                |r| r.get(0)
            ).unwrap_or(0);
            if recently_fixed > 0 {
                continue; // already fixed this session -- skip
            }
            let fixed = apply_safe_fix(fix, ctx);
            log_issue(ctx, issue, fixed);
            if fixed {
                auto_fixed += 1;
                post_fix_issues.retain(|i| i.check != issue.check);
            }
        }
    }

    // Persist proposals
    for issue in &proposals {
        persist_proposal(ctx, issue);
        log_issue(ctx, issue, false);
    }

    // INT-275: every pending row is still found, or retired with its reason.
    let ran: Vec<&'static str> = checks.iter().map(|c| c.name()).collect();
    reconcile(ctx, &ran, &proposals);

    // Log alerts
    for issue in &alerts {
        log_issue(ctx, issue, false);
    }

    // Phase D — Re-scan (simplified: use remaining issues)
    // Full re-scan would re-run affected checks — deferred to Phase 6

    // Phase E — compute result
    // INT-376: every issue that is still there counts. A fix that worked was removed from
    // post_fix_issues above; one that failed, or was skipped, is still found and stays in the
    // score. This used to drop every AutoFix issue as soon as any fix worked.
    let remaining_weight: u32 = post_fix_issues.iter().map(|i| i.weight as u32).sum();

    PipelineResult {
        auto_fixed,
        proposed: proposals.len(),
        alerts: alerts.len(),
        total_weight,
        issue_weight: remaining_weight,
    }
}

// ── Commands ──────────────────────────────────────────────────────────────────

pub fn cmd_run(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let ictx = IntegrityContext::new(ctx);

    println!();
    println!("  {} Integrity Scan", "🔍".normal());
    println!(
        "{}",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!();

    // Load all checks in deterministic order
    let checks = build_check_suite();
    let result = run_pipeline(&ictx, &checks);

    let pct = result.integrity_pct();
    let pct_str = if pct >= 95 {
        format!("{}%", pct).bright_green().to_string()
    } else if pct >= 75 {
        format!("{}%", pct).yellow().to_string()
    } else {
        format!("{}%", pct).bright_red().to_string()
    };

    println!("  {} Integrity: {}", "▶".bright_cyan(), pct_str);
    println!();
    if result.auto_fixed > 0 {
        println!(
            "  {} Auto-fixed: {} issues",
            "✅".normal(),
            result.auto_fixed.to_string().bright_green()
        );
    }
    if result.proposed > 0 {
        println!(
            "  {} Proposed:   {} issues (run: core integrity fix)",
            "⚠️ ".normal(),
            result.proposed.to_string().yellow()
        );
    }
    if result.alerts > 0 {
        println!(
            "  {} Alerts:     {} issues requiring attention",
            "❌".normal(),
            result.alerts.to_string().bright_red()
        );
    }
    if result.auto_fixed == 0 && result.proposed == 0 && result.alerts == 0 {
        println!("  {} No integrity issues detected", "✅".normal());
    }
    println!();
    Ok(())
}

/// Pending proposals: not applied and not retired. INT-358 G2.
pub(crate) fn pending_count(ctx: &AppContext) -> i64 {
    ctx.runtime
        .db
        .query_row(
            &format!("SELECT COUNT(*) FROM pending_fixes WHERE {}", PENDING),
            [],
            |r| r.get(0),
        )
        .unwrap_or(0)
}

pub fn cmd_status(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;

    let pending: i64 = pending_count(ctx);

    // Count recent auto-fixes (last 24h)
    let recent_fixed: i64 = ctx
        .runtime
        .db
        .query_row(
            "SELECT COUNT(*) FROM integrity_log WHERE fixed=1 AND detected_at > ?1",
            rusqlite::params![now_ts() - 86400],
            |r| r.get(0),
        )
        .unwrap_or(0);

    // Count active alerts
    let active_alerts: i64 = ctx.runtime.db.query_row(
        "SELECT COUNT(*) FROM integrity_log WHERE severity='alert' AND fixed=0 AND detected_at > ?1",
        rusqlite::params![now_ts() - 86400], |r| r.get(0)
    ).unwrap_or(0);

    println!();
    println!("  {} Integrity Status", "📊".normal());
    println!(
        "{}",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!(
        "  {} Pending proposals: {}",
        "→".dimmed(),
        pending.to_string().yellow()
    );
    println!(
        "  {} Auto-fixed (24h):  {}",
        "→".dimmed(),
        recent_fixed.to_string().bright_green()
    );
    println!(
        "  {} Active alerts:     {}",
        "→".dimmed(),
        active_alerts.to_string().bright_red()
    );
    println!();
    println!("  {} Run: core integrity run — full scan", "hint:".dimmed());
    println!(
        "  {} Run: core integrity fix — apply proposals",
        "hint:".dimmed()
    );
    println!();
    Ok(())
}

pub fn cmd_log(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;

    println!();
    println!("  {} Integrity Log (last 20)", "📋".normal());
    println!(
        "{}",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!();

    let mut stmt = ctx.runtime.db.prepare(
        "SELECT category, check_name, severity, description, fixed, detected_at
         FROM integrity_log ORDER BY detected_at DESC LIMIT 20",
    )?;

    let rows: Vec<(String, String, String, String, i64)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .filter_map(|r| r.ok())
        .collect();

    if rows.is_empty() {
        println!(
            "  {} No integrity history yet — run: core integrity run",
            "○".dimmed()
        );
    } else {
        for (cat, check, severity, desc, fixed) in &rows {
            let icon = match severity.as_str() {
                "auto-fix" => {
                    if *fixed == 1 {
                        "✅".to_string()
                    } else {
                        "🔧".to_string()
                    }
                }
                "propose" => "⚠️ ".to_string(),
                "alert" => "❌".to_string(),
                _ => "○".to_string(),
            };
            println!(
                "  {} [{}] {} — {}",
                icon,
                cat.bright_cyan(),
                check.bright_white(),
                desc.dimmed()
            );
        }
    }
    println!();
    Ok(())
}

pub fn cmd_fix(ctx: &AppContext, dry_run: bool) -> CoreResult<()> {
    use colored::*;
    ensure_tables(ctx)?;
    let report = fix_run(ctx, &build_check_suite(), dry_run);
    if report.lines.is_empty() {
        println!("  {} No pending proposals", "✅".normal());
        print_retired_history(ctx);
        return Ok(());
    }

    println!();
    if report.dry_run {
        println!("  Dry run: nothing will be written");
    } else {
        println!("  Pending Proposals ({})", report.lines.len());
    }
    if report.auto_fixed > 0 {
        println!("  Auto-fixed: {}", report.auto_fixed);
    }
    println!();

    let mut applied = 0usize;
    let mut refused = 0usize;
    let mut hand = 0usize;
    let mut would = 0usize;
    for line in &report.lines {
        let id = match line.id {
            Some(id) => format!("#{id}"),
            None => "new".to_string(),
        };
        println!(
            "  {} [{}] {}",
            id,
            line.category.bright_cyan(),
            line.description.bright_white()
        );
        println!("    {} {}", "check:".dimmed(), line.check.dimmed());
        for change in &line.change {
            println!("    {change}");
        }
        let verdict = match &line.verdict {
            FixVerdict::WouldApply => {
                would += 1;
                "would apply".to_string()
            }
            FixVerdict::Applied => {
                applied += 1;
                "applied, verified".to_string()
            }
            FixVerdict::Refused(why) => {
                refused += 1;
                format!("refused: {why}")
            }
            FixVerdict::NeedsHand(why) => {
                hand += 1;
                format!("needs hand: {why}")
            }
        };
        println!("    {verdict}");
        println!();
    }

    let summary = if report.dry_run {
        format!(
            "dry run: nothing written. {would} would apply, {refused} would be refused, {hand} need hand"
        )
    } else {
        format!("{applied} applied, {refused} refused, {hand} need hand")
    };
    println!("  {summary}");
    if !report.dry_run && (refused > 0 || hand > 0) {
        return Err(crate::errors::CoreError::Reported(summary));
    }
    Ok(())
}

/// INT-275: one line for what fix no longer shows, so a retired row is visible without being
/// pending. Superseded rows are counted together; each row keeps its own reason in the table.
fn print_retired_history(ctx: &AppContext) {
    let counts: Vec<(String, i64)> = match ctx.runtime.db.prepare(
        "SELECT CASE WHEN retired_reason LIKE 'superseded%' THEN 'superseded' ELSE retired_reason END AS why,
                COUNT(*) FROM pending_fixes WHERE retired_at IS NOT NULL GROUP BY why ORDER BY why",
    ) {
        Ok(mut stmt) => {
            let x: Vec<(String, i64)> = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        r.get::<_, i64>(1)?,
                    ))
                })
                .map(|it| it.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            x
        }
        Err(_) => return,
    };
    let total: i64 = counts.iter().map(|c| c.1).sum();
    if total == 0 {
        return;
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|(why, n)| format!("{} {}", why, n))
        .collect();
    println!(
        "  {} {} retired, kept as history, not applied: {}",
        "·".dimmed(),
        total,
        parts.join(", ").dimmed()
    );
}

// ── Check Suite ───────────────────────────────────────────────────────────────
// Deterministic order: Intent → Registry → Jarvis → Autostart → DB → Shell → Temporal

pub fn build_check_suite() -> Vec<Box<dyn IntegrityCheck>> {
    vec![
        // Phase 1: Intent Ledger
        Box::new(checks::IntentDuplicateIdCheck),
        Box::new(checks::IntentInProgressCountCheck),
        // Phase 2: Registry
        Box::new(checks::RegistryVersionDriftCheck),
        Box::new(checks::RegistryDeployableExistsCheck),
        // Phase 3: Jarvis
        // Phase 5: Database
        Box::new(checks::DbWalModeCheck),
        Box::new(checks::DbIntegrityCheck),
        // Phase 7: Shell
        Box::new(checks::ShellStaleReferenceCheck),
        // Phase 8: Temporal
        Box::new(checks::TemporalDoctorFreshnessCheck),
        Box::new(checks::TemporalClockSanityCheck),
    ]
}

// ── Check Implementations ─────────────────────────────────────────────────────

pub mod checks {
    use super::*;

    // ── Intent Checks ─────────────────────────────────────────────────────────

    pub struct IntentDuplicateIdCheck;
    impl IntegrityCheck for IntentDuplicateIdCheck {
        fn name(&self) -> &'static str {
            "intent_duplicate_id"
        }
        fn category(&self) -> Category {
            Category::Intent
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let mut seen: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            let intent_root = ctx.ctx.fpath("intents");
            // Only check main intent spaces -- decisions/incidents/philosophy/experiments have own numbering
            let subdirs = ["open"];
            for sub in &subdirs {
                let dir = intent_root.join(sub);
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if !name.ends_with(".md") {
                            continue;
                        }
                        let id = name.split('-').next().unwrap_or("").to_string();
                        if id.chars().all(|c| c.is_ascii_digit()) && !id.is_empty() {
                            seen.entry(id)
                                .or_default()
                                .push(format!("{}/{}", sub, name));
                        }
                    }
                }
            }
            for (id, paths) in &seen {
                if paths.len() > 1 {
                    issues.push(IntegrityIssue::alert(
                        Category::Intent,
                        "intent_duplicate_id",
                        &format!(
                            "INT-{} appears {} times: {}",
                            id,
                            paths.len(),
                            paths.join(", ")
                        ),
                        5,
                    ));
                }
            }
            issues
        }
    }

    pub struct IntentInProgressCountCheck;
    impl IntegrityCheck for IntentInProgressCountCheck {
        fn name(&self) -> &'static str {
            "intent_inprogress_count"
        }
        fn category(&self) -> Category {
            Category::Intent
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let future_dir = ctx.ctx.fpath("intents/open");
            let mut in_progress = vec![];
            if let Ok(entries) = std::fs::read_dir(&future_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().map(|e| e != "md").unwrap_or(true) {
                        continue;
                    }
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        // INT-367: the ledger's one reader of the status line.
                        if zero_core::ledger::frontmatter_value(&content, "status").as_deref()
                            == Some("in-progress")
                        {
                            in_progress.push(
                                path.file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            if in_progress.len() > 7 {
                issues.push(IntegrityIssue::alert(
                    Category::Intent,
                    "intent_inprogress_count",
                    &format!(
                        "{} intents marked in-progress (expected ≤7): {}",
                        in_progress.len(),
                        in_progress.join(", ")
                    ),
                    2,
                ));
            }
            issues
        }
    }

    // ── Registry Checks ───────────────────────────────────────────────────────

    pub struct RegistryVersionDriftCheck;
    impl IntegrityCheck for RegistryVersionDriftCheck {
        fn name(&self) -> &'static str {
            "registry_version_drift"
        }
        fn category(&self) -> Category {
            Category::Registry
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let registry_path = ctx.ctx.fpath("registry/tools.toml");
            let registry = match std::fs::read_to_string(&registry_path) {
                Ok(r) => r,
                Err(e) => {
                    // INT-283: an unreadable registry is a finding, not a clean run.
                    issues.push(IntegrityIssue::alert(
                        Category::Registry,
                        "registry_version_drift",
                        &format!(
                            "registry/tools.toml: unreadable ({}) -- no row was compared",
                            e
                        ),
                        3,
                    ));
                    return issues;
                }
            };

            // Parse registry name→version pairs
            // INT-283: one record per [[tool]] block. A row is skipped only by a stated rule --
            // retired (its crate is gone by design) or a type other than rust (built elsewhere)
            // -- and every other row is compared or reported. Before INT-283 a name that
            // resolved to no crate was skipped in silence, so nsh read as clean at 3.9.0.
            struct Row {
                name: String,
                version: Option<String>,
                kind: Option<String>,
                krate: Option<String>,
                retired: bool,
            }
            let mut rows: Vec<Row> = Vec::new();
            for line in registry.lines() {
                let line = line.trim();
                if line == "[[tool]]" {
                    rows.push(Row {
                        name: String::new(),
                        version: None,
                        kind: None,
                        krate: None,
                        retired: false,
                    });
                    continue;
                }
                let Some(row) = rows.last_mut() else {
                    continue;
                };
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let value = value
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"');
                match key.trim() {
                    "name" => row.name = value.to_string(),
                    "version" => row.version = Some(value.to_string()),
                    "type" => row.kind = Some(value.to_string()),
                    "crate" => row.krate = Some(value.to_string()),
                    "retired" => row.retired = value == "true",
                    _ => {}
                }
            }

            for row in &rows {
                // The two stated rules (INT-283 R6). Nothing else is skipped.
                if row.name.is_empty() || row.retired {
                    continue;
                }
                if row.kind.as_deref().is_some_and(|k| k != "rust") {
                    continue;
                }
                let name = &row.name;
                let alert = |what: String| {
                    IntegrityIssue::alert(
                        Category::Registry,
                        "registry_version_drift",
                        &format!("{}: {} -- not compared", name, what),
                        3,
                    )
                };
                let Some(reg_ver) = row.version.as_deref() else {
                    issues.push(alert("no version in the registry".to_string()));
                    continue;
                };
                // Each registered crate's Cargo.toml, found through the owner (INT-267 L2).
                // Registry name "core" is the engine, whose directory is named for its role.
                // A row whose crate directory is not its binary name says so: crate = "dir".
                let dir = match row.krate.as_deref() {
                    Some(dir) => dir,
                    None if name == "core" => "engine",
                    None => name.as_str(),
                };
                let cargo_path = match zero_core::paths::crate_rel_dir_in(&ctx.core_root, dir) {
                    Some(rel) => ctx.core_root.join(rel).join("Cargo.toml"),
                    None => {
                        issues.push(alert(format!("no crate directory named {}", dir)));
                        continue;
                    }
                };
                let cargo = match std::fs::read_to_string(&cargo_path) {
                    Ok(c) => c,
                    Err(e) => {
                        issues.push(alert(format!(
                            "{} unreadable ({})",
                            cargo_path.display(),
                            e
                        )));
                        continue;
                    }
                };
                let Some(line) = cargo.lines().find(|l| l.starts_with("version = \"")) else {
                    issues.push(alert(format!(
                        "{} has no version line",
                        cargo_path.display()
                    )));
                    continue;
                };
                let cargo_ver = line
                    .trim_start_matches("version = \"")
                    .trim_end_matches('"');
                if cargo_ver != reg_ver {
                    issues.push(IntegrityIssue::propose(
                        Category::Registry,
                        "registry_version_drift",
                        &format!("{}: registry={} cargo={}", name, reg_ver, cargo_ver),
                        FixAction::UpdateRegistryVersion {
                            tool: name.clone(),
                            version: cargo_ver.to_string(),
                        },
                        2,
                    ));
                }
            }
            issues
        }
    }

    pub struct RegistryDeployableExistsCheck;
    impl IntegrityCheck for RegistryDeployableExistsCheck {
        fn name(&self) -> &'static str {
            "registry_deployable_exists"
        }
        fn category(&self) -> Category {
            Category::Registry
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let registry_path = ctx.ctx.fpath("registry/tools.toml");
            // paths::bin_dir() is the single owner of where a deployed binary lives.
            let bin_dir = zero_core::paths::bin_dir();
            let registry = match std::fs::read_to_string(&registry_path) {
                Ok(r) => r,
                Err(_) => return issues,
            };

            let mut name = String::new();
            let mut deployable = false;
            let mut retired = false;

            for line in registry.lines() {
                let line = line.trim();
                if line == "[[tool]]" {
                    name.clear();
                    deployable = false;
                    retired = false;
                } else if let Some(v) = line.strip_prefix("name = \"") {
                    name = v.trim_end_matches('"').to_string();
                } else if line == "deployable = true" {
                    deployable = true;
                } else if line == "retired = true" {
                    retired = true;
                } else if line.starts_with("[[")
                    && !name.is_empty()
                    && deployable
                    && !retired
                    && !bin_dir.join(&name).exists()
                {
                    issues.push(IntegrityIssue::alert(
                        Category::Registry,
                        "registry_deployable_exists",
                        &format!(
                            "{} is deployable but not installed — run: deploy {}",
                            name, name
                        ),
                        4,
                    ));
                }
            }
            // Check last tool
            if deployable && !retired && !name.is_empty() && !bin_dir.join(&name).exists() {
                issues.push(IntegrityIssue::alert(
                    Category::Registry,
                    "registry_deployable_exists",
                    &format!("{} is deployable but not installed", name),
                    4,
                ));
            }
            issues
        }
    }

    // ── Jarvis Checks -- RETIRED: Jarvis replaced by Friday entirely
    // friday_readiness_log table no longer exists -- was causing 67% integrity drift

    // ── Database Checks ───────────────────────────────────────────────────────

    pub struct DbWalModeCheck;
    impl IntegrityCheck for DbWalModeCheck {
        fn name(&self) -> &'static str {
            "db_wal_mode"
        }
        fn category(&self) -> Category {
            Category::Database
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let mode: String = ctx
                .ctx
                .runtime
                .db
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap_or_default();

            if mode.to_lowercase() != "wal" {
                issues.push(IntegrityIssue::auto_fix(
                    Category::Database,
                    "db_wal_mode",
                    &format!("state.db journal_mode is '{}' — expected WAL", mode),
                    FixAction::InsertDbRow {
                        table: "pragma".to_string(),
                        sql: "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;".to_string(),
                    },
                    3,
                ));
            }
            issues
        }
    }

    pub struct DbIntegrityCheck;
    impl IntegrityCheck for DbIntegrityCheck {
        fn name(&self) -> &'static str {
            "db_integrity"
        }
        fn category(&self) -> Category {
            Category::Database
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let result: String = ctx
                .ctx
                .runtime
                .db
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .unwrap_or_else(|_| "error".to_string());

            if result != "ok" {
                issues.push(IntegrityIssue::alert(
                    Category::Database,
                    "db_integrity",
                    &format!(
                        "state.db integrity_check failed: {} — run: core db restore",
                        result
                    ),
                    5,
                ));
            }
            issues
        }
    }

    // ── Shell Checks ──────────────────────────────────────────────────────────

    pub struct ShellStaleReferenceCheck;
    impl IntegrityCheck for ShellStaleReferenceCheck {
        fn name(&self) -> &'static str {
            "shell_stale_reference"
        }
        fn category(&self) -> Category {
            Category::Shell
        }
        fn run(&self, _ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let stale_refs = ["swaymsg", "hyprctl", "sway-", "hyprland"];
            let config_files = [
                std::env::var("HOME")
                    .map(|h| PathBuf::from(h).join(".zshrc"))
                    .unwrap_or_default(),
                zero_core::paths::shell_config(),
            ];

            for config_path in &config_files {
                if !config_path.exists() {
                    continue;
                }
                if let Ok(content) = std::fs::read_to_string(config_path) {
                    for stale in &stale_refs {
                        if content.contains(stale) {
                            issues.push(IntegrityIssue::alert(
                                Category::Shell,
                                "shell_stale_reference",
                                &format!(
                                    "Stale reference to '{}' found in {}",
                                    stale,
                                    config_path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                ),
                                2,
                            ));
                        }
                    }
                }
            }
            issues
        }
    }

    // ── Temporal Checks ───────────────────────────────────────────────────────

    pub struct TemporalDoctorFreshnessCheck;
    impl IntegrityCheck for TemporalDoctorFreshnessCheck {
        fn name(&self) -> &'static str {
            "temporal_doctor_freshness"
        }
        fn category(&self) -> Category {
            Category::Temporal
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            let last_run: Option<i64> = ctx
                .ctx
                .runtime
                .db
                .query_row(
                    "SELECT MAX(timestamp) FROM events WHERE domain='doctor' AND action='run'",
                    [],
                    |r| r.get(0),
                )
                .ok()
                .flatten();

            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            if last_run.map(|t| now - t > 86400 * 7).unwrap_or(false) {
                issues.push(IntegrityIssue::alert(
                    Category::Temporal,
                    "temporal_doctor_freshness",
                    "No doctor run recorded in last 7 days — system may be unmonitored",
                    2,
                ));
            }
            issues
        }
    }

    pub struct TemporalClockSanityCheck;
    impl IntegrityCheck for TemporalClockSanityCheck {
        fn name(&self) -> &'static str {
            "temporal_clock_sanity"
        }
        fn category(&self) -> Category {
            Category::Temporal
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let mut issues = vec![];
            // Check if any intent has a future completion date
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            let future_completions: i64 = ctx
                .ctx
                .runtime
                .db
                .query_row(
                    "SELECT COUNT(*) FROM integrity_log WHERE detected_at > ?1",
                    rusqlite::params![now + 3600],
                    |r| r.get(0),
                )
                .unwrap_or(0);

            if future_completions > 0 {
                issues.push(IntegrityIssue::alert(
                    Category::Temporal,
                    "temporal_clock_sanity",
                    &format!(
                        "{} integrity log entries with future timestamps — possible clock drift",
                        future_completions
                    ),
                    4,
                ));
            }
            issues
        }
    }
}

// ── Public API ────────────────────────────────────────────────────────────────

/// Run the integrity scan for use in doctor.
/// Returns Some((integrity_pct, auto_fixed, proposed, alerts)), or None when the integrity
/// tables cannot be made: then nothing was measured, and a caller must say so rather than
/// show a number (INT-376: this used to answer 100).
#[allow(dead_code)]
pub fn quick_scan(ctx: &AppContext) -> Option<(u32, usize, usize, usize)> {
    if ensure_tables(ctx).is_err() {
        return None;
    }
    let ictx = IntegrityContext::new(ctx);
    let checks = build_check_suite();
    let result = run_pipeline(&ictx, &checks);
    Some((
        result.integrity_pct(),
        result.auto_fixed,
        result.proposed,
        result.alerts,
    ))
}

pub fn cmd_apply(ctx: &AppContext, id: &str) -> CoreResult<()> {
    use colored::*;
    ensure_tables(ctx)?;
    let outcome = match id.parse::<i64>() {
        Ok(fix_id) => apply_row(ctx, fix_id, &build_check_suite())
            .map_err(|why| format!("#{} {}", fix_id, why.to_string())),
        Err(_) => Err(format!("{} is not a proposal id", id)),
    };
    match outcome {
        Ok(()) => Ok(()),
        Err(why) => {
            // INT-275, INT-272: result first, said once, non-zero exit kept by the top level.
            println!("  {} Nothing applied: {}", "✗".bright_red(), why);
            Err(crate::errors::CoreError::Reported(format!(
                "nothing applied: {}",
                why
            )))
        }
    }
}

/// A refusal is printed as its text. NeedsHand is the proposal whose stored type has no
/// apply path; every other failure is a refusal.
enum ApplyError {
    Refused(String),
    NeedsHand(String),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplyError::Refused(why) | ApplyError::NeedsHand(why) => f.write_str(why),
        }
    }
}

/// The same pass apply_row used to make with build_check_suite filtered to one name:
/// run that check, persist what it still proposes, retire what it no longer finds.
fn rerun_named(ctx: &IntegrityContext, checks: &[Box<dyn IntegrityCheck>], name: &str) {
    let matched: Vec<&dyn IntegrityCheck> = checks
        .iter()
        .map(|c| c.as_ref())
        .filter(|c| c.name() == name)
        .collect();
    let mut all_issues: Vec<IntegrityIssue> = Vec::new();
    for check in &matched {
        all_issues.extend(check.run(ctx));
    }
    let auto_fixable: Vec<&IntegrityIssue> = all_issues
        .iter()
        .filter(|i| i.severity == Severity::AutoFix && i.fix.is_some())
        .collect();
    let proposals: Vec<&IntegrityIssue> = all_issues
        .iter()
        .filter(|i| i.severity == Severity::Propose)
        .collect();
    let alerts: Vec<&IntegrityIssue> = all_issues
        .iter()
        .filter(|i| i.severity == Severity::Alert)
        .collect();
    for issue in &auto_fixable {
        if let Some(fix) = &issue.fix {
            let recently_fixed: i64 = ctx.ctx.runtime.db.query_row(
                "SELECT COUNT(*) FROM integrity_log WHERE check_name = ?1 AND fixed = 1 AND detected_at > ?2",
                rusqlite::params![issue.check, now_ts() - 300],
                |r| r.get(0),
            ).unwrap_or(0);
            if recently_fixed > 0 {
                continue;
            }
            let fixed = apply_safe_fix(fix, ctx);
            log_issue(ctx, issue, fixed);
        }
    }
    for issue in &proposals {
        persist_proposal(ctx, issue);
        log_issue(ctx, issue, false);
    }
    let ran: Vec<&'static str> = matched.iter().map(|c| c.name()).collect();
    reconcile(ctx, &ran, &proposals);
    for issue in &alerts {
        log_issue(ctx, issue, false);
    }
}

/// True when this row's check still proposes the same subject after the write.
fn still_proposes(
    ctx: &IntegrityContext,
    checks: &[Box<dyn IntegrityCheck>],
    check_name: &str,
    subject: &Option<String>,
) -> bool {
    checks.iter().any(|check| {
        check.name() == check_name
            && check.run(ctx).iter().any(|issue| {
                issue.check == check_name
                    && issue.fix.as_ref().and_then(fix_subject).as_deref() == subject.as_deref()
            })
    })
}

/// INT-275: carry out one pending row, or say why not. The row's own check runs again first, so a
/// proposal is applied only while a fresh run still finds it; then the row's stored data is
/// carried out, never a re-scan. After the write, the same check runs once more: if it still
/// finds this subject, applied_at stays null. Err is the reason, for the caller to print.
fn apply_row(
    ctx: &AppContext,
    fix_id: i64,
    checks: &[Box<dyn IntegrityCheck>],
) -> Result<(), ApplyError> {
    use colored::*;
    let db = &ctx.runtime.db;
    let row: Option<(
        String,
        String,
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
    )> = db
        .query_row(
            "SELECT check_name, action_type, description, applied_at, retired_reason, subject
             FROM pending_fixes WHERE id = ?1",
            [fix_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .ok();
    let (check_name, action_type, description, applied, retired, subject) = match row {
        None => return Err(ApplyError::Refused("is not a proposal".to_string())),
        Some(r) => r,
    };
    if applied.is_some() {
        return Err(ApplyError::Refused("was already applied".to_string()));
    }
    if let Some(reason) = retired {
        return Err(ApplyError::Refused(format!("was retired: {}", reason)));
    }

    // Re-run this row's check alone. A check no longer in the suite runs nothing, and the
    // reconcile retires the row as check removed.
    let ictx = IntegrityContext::new(ctx);
    rerun_named(&ictx, checks, &check_name);
    let (retired, data): (Option<String>, String) = db
        .query_row(
            "SELECT retired_reason, action_data FROM pending_fixes WHERE id = ?1",
            [fix_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| ApplyError::Refused(format!("could not be read again: {}", e)))?;
    if let Some(reason) = retired {
        return Err(ApplyError::Refused(format!("is no longer true: {}", reason)));
    }

    println!();
    println!(
        "  {} Applying fix #{}: {}",
        "🔧".normal(),
        fix_id,
        description.bright_white()
    );
    println!(
        "  {} {} ({})",
        "check:".dimmed(),
        check_name.dimmed(),
        action_type.dimmed()
    );
    println!();
    let done = match (action_type.as_str(), data.split_once('\t')) {
        ("UpdateRegistryVersion", Some((tool, version))) => {
            println!(
                "  {} registry/tools.toml: {} version becomes {}",
                "→".dimmed(),
                tool.bright_white(),
                version.bright_white()
            );
            apply_safe_fix(
                &FixAction::UpdateRegistryVersion {
                    tool: tool.to_string(),
                    version: version.to_string(),
                },
                &ictx,
            )
        }
        ("MoveFile", Some((from, to))) => {
            let (from, to) = (PathBuf::from(from), PathBuf::from(to));
            if !from.exists() {
                return Err(ApplyError::Refused(format!(
                    "names {}, which is not there",
                    from.display()
                )));
            }
            if to.exists() {
                return Err(ApplyError::Refused(format!(
                    "would overwrite {}",
                    to.display()
                )));
            }
            println!(
                "  {} move {} -> {}",
                "→".dimmed(),
                from.display(),
                to.display()
            );
            std::fs::rename(&from, &to).is_ok()
        }
        _ => {
            return Err(ApplyError::NeedsHand(format!(
                "has no stored {} fix to carry out; apply it by hand: {}",
                action_type, description
            )))
        }
    };
    if !done {
        return Err(ApplyError::Refused(
            "could not be carried out; it stays pending".to_string(),
        ));
    }
    if still_proposes(&ictx, checks, &check_name, &subject) {
        return Err(ApplyError::Refused(format!(
            "carried out, but check {check_name} still finds {}; it stays pending",
            subject.as_deref().unwrap_or("")
        )));
    }
    db.execute(
        "UPDATE pending_fixes SET applied_at = ?1 WHERE id = ?2",
        rusqlite::params![now_ts(), fix_id],
    )
    .map_err(|e| {
        ApplyError::Refused(format!(
            "was carried out but could not be marked applied: {}",
            e
        ))
    })?;
    println!("  {} Fix applied successfully", "✅".normal());
    Ok(())
}
pub fn cmd_heal(ctx: &AppContext, dry_run: bool) -> CoreResult<()> {
    use colored::*;
    ensure_tables(ctx)?;
    println!();
    println!(
        "  {} Integrity Auto-Heal {}",
        "🌿".normal(),
        if dry_run {
            "(dry run)".bright_yellow().to_string()
        } else {
            "".to_string()
        }
    );
    println!("  {}", "─".repeat(56).dimmed());
    // Safe auto-fixes: dead aliases, orphaned state entries
    let mut healed = 0;
    let mut would_heal = 0;
    // Check 1: Dead aliases (alias points to non-existent command)
    let aliases: Vec<(i64, String, String)> = {
        let mut stmt = ctx
            .runtime
            .db
            .prepare("SELECT id, name, command FROM shell_aliases")?;
        let x = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .filter_map(|r| r.ok())
            .collect();
        x
    };
    // Only flag aliases pointing to explicitly retired tools (from registry TOML)
    let retired_tools: Vec<String> = {
        let registry_path = ctx.fpath("registry/tools.toml");
        if let Ok(content) = std::fs::read_to_string(&registry_path) {
            content
                .lines()
                .filter(|l| l.trim() == "retired = true")
                .collect::<Vec<_>>()
                .iter()
                .enumerate()
                .filter_map(|(i, _)| {
                    // Find the name field before this retired = true line
                    let lines: Vec<&str> = content.lines().collect();
                    let abs_idx = content
                        .lines()
                        .enumerate()
                        .filter(|(_, l)| l.trim() == "retired = true")
                        .nth(i)?
                        .0;
                    // Look back for name =
                    lines[..abs_idx]
                        .iter()
                        .rev()
                        .find(|l| l.trim().starts_with("name ="))
                        .and_then(|l| l.split('"').nth(1))
                        .map(|s| s.to_string())
                })
                .collect()
        } else {
            vec![]
        }
    };
    let mut dead_aliases = vec![];
    for (id, name, cmd) in &aliases {
        let binary = cmd
            .split_whitespace()
            .next()
            .unwrap_or(cmd.as_str())
            .to_string();
        if retired_tools.contains(&binary) {
            dead_aliases.push((id, name.clone(), cmd.clone()));
        }
    }
    if !dead_aliases.is_empty() {
        println!(
            "  {} {} dead aliases found:",
            "▶".bright_cyan(),
            dead_aliases.len()
        );
        for (id, name, cmd) in &dead_aliases {
            println!(
                "    {} {} → {}",
                "·".dimmed(),
                name.bright_white(),
                cmd.dimmed()
            );
            if !dry_run {
                ctx.runtime.db.execute(
                    "DELETE FROM shell_aliases WHERE id = ?1",
                    rusqlite::params![id],
                )?;
                healed += 1;
            } else {
                would_heal += 1;
            }
        }
    }
    // INT-275: a fresh run first, so heal only carries out rows a run still finds.
    run_pipeline(&IntegrityContext::new(ctx), &build_check_suite());
    // Check 2: Apply all pending safe fixes
    let pending: Vec<(i64, String)> = {
        let mut stmt = ctx.runtime.db.prepare(&format!(
            "SELECT id, check_name FROM pending_fixes WHERE {}",
            PENDING
        ))?;
        let x = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect();
        x
    };
    if !pending.is_empty() {
        println!(
            "  {} {} pending integrity fixes:",
            "▶".bright_cyan(),
            pending.len()
        );
        for (id, check) in &pending {
            println!("    {} #{} {}", "·".dimmed(), id, check.bright_white());
            if !dry_run {
                match apply_row(ctx, *id, &build_check_suite()) {
                    Ok(()) => healed += 1,
                    Err(why) => {
                        println!("      {} #{} not healed: {}", "·".dimmed(), id, why.to_string())
                    }
                }
            } else {
                would_heal += 1;
            }
        }
    }
    println!();
    if dry_run {
        println!(
            "  {} Would heal {} issues — run without --dry to apply",
            "→".bright_cyan(),
            would_heal
        );
    } else if healed > 0 {
        println!("  {} {} issues healed", "✅".normal(), healed);
    } else {
        println!("  {} Nothing to heal — Project 0 is clean", "✅".normal());
    }
    println!();
    Ok(())
}
pub fn cmd_trend(ctx: &AppContext) -> CoreResult<()> {
    use colored::*;
    let _stmt = ctx.runtime.db.prepare(
        "SELECT integrity_score, timestamp FROM integrity_log
         GROUP BY date(timestamp, 'unixepoch')
         ORDER BY timestamp DESC LIMIT 14",
    );
    // Fallback: use quick_scan for current score
    let scan = quick_scan(ctx);
    println!();
    println!("  {} Integrity Trend", "📈".normal());
    println!("  {}", "─".repeat(48).dimmed());
    match scan {
        Some((score, _, _, _)) => println!(
            "  Current: {}%",
            if score >= 95 {
                score.to_string().bright_green()
            } else {
                score.to_string().bright_yellow()
            }
        ),
        None => println!("  Current: {}", "not measured".dimmed()),
    }
    println!("  {} Integrity tracking builds over time", "→".dimmed());
    println!(
        "  {} Run core integrity run daily to build history",
        "→".dimmed()
    );
    println!();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in repo, laid out where the owner says crates live (INT-267 L2): one tool crate
    /// and the engine, each a version ahead of the registry, over an in-memory database.
    fn stand_in(tag: &str) -> (AppContext, PathBuf) {
        // A per-call number as well as the process id (INT-284, F-0026): cargo runs a crate's
        // tests as threads of one process, so the tag and the process id alone gave two callers
        // one tree.
        static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "integrity-int267-{tag}-{}-{call}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let tool = root.join(zero_core::paths::CRATE_PARENTS[0]).join("alpha");
        let engine = root.join(zero_core::paths::SINGLE_CRATES[0]);
        for (dir, ver) in [(&tool, "2.0.0"), (&engine, "4.0.0")] {
            std::fs::create_dir_all(dir).unwrap();
            let cargo = format!("[package]\nversion = \"{}\"\n", ver);
            std::fs::write(dir.join("Cargo.toml"), cargo).unwrap();
        }
        let registry = root.join("zero/registry");
        std::fs::create_dir_all(&registry).unwrap();
        let tools = "[[tool]]\nname = \"alpha\"\nversion = \"1.0.0\"\n\n[[tool]]\nname = \"core\"\nversion = \"3.0.0\"\n";
        std::fs::write(registry.join("tools.toml"), tools).unwrap();
        let ctx = AppContext {
            runtime: crate::runtime::Runtime {
                root: root.clone(),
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
        };
        assert!(ensure_tables(&ctx).is_ok());
        (ctx, root)
    }

    /// INT-284 G1: two calls with one tag must never share a tree. Cargo runs a crate's tests
    /// as threads of one process, so a root named from the tag and the process id alone is
    /// shared, and one test's clear-and-rebuild erases the other's tree (F-0026).
    #[test]
    fn two_stand_ins_with_one_tag_never_share_a_directory() {
        let (_first_ctx, first) = stand_in("same-tag");
        let (_second_ctx, second) = stand_in("same-tag");
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
        assert_ne!(
            first,
            second,
            "two stand_in calls with one tag were given one directory: {}",
            first.display()
        );
    }

    fn drift_only() -> Vec<Box<dyn IntegrityCheck>> {
        vec![Box::new(checks::RegistryVersionDriftCheck)]
    }

    // ── INT-275: proposals are shown and applied only while a fresh run still finds them ──

    /// The rows a reader may show: not applied, and not retired once that column exists.
    /// Written to work on the table before and after INT-275, so the same tests go red then green.
    fn pending_ids(ctx: &AppContext) -> Vec<i64> {
        let has_retired = ctx
            .runtime
            .db
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('pending_fixes') WHERE name = 'retired_at'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        let sql = if has_retired {
            "SELECT id FROM pending_fixes WHERE applied_at IS NULL AND retired_at IS NULL ORDER BY id"
        } else {
            "SELECT id FROM pending_fixes WHERE applied_at IS NULL ORDER BY id"
        };
        let mut stmt = ctx.runtime.db.prepare(sql).unwrap();
        let ids: Vec<i64> = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        ids
    }

    /// Pending rows whose description matches, with their action_data.
    fn pending_data(ctx: &AppContext, like: &str) -> Vec<(i64, String)> {
        pending_ids(ctx)
            .into_iter()
            .filter_map(|id| {
                ctx.runtime
                    .db
                    .query_row(
                        "SELECT id, action_data FROM pending_fixes WHERE id = ?1 AND description LIKE ?2",
                        rusqlite::params![id, like],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                    )
                    .ok()
            })
            .collect()
    }

    /// Move the stand-in tool crate to a new cargo version.
    fn set_alpha(root: &std::path::Path, ver: &str) {
        let cargo = root
            .join(zero_core::paths::CRATE_PARENTS[0])
            .join("alpha")
            .join("Cargo.toml");
        std::fs::write(cargo, format!("[package]\nversion = \"{}\"\n", ver)).unwrap();
    }

    /// INT-275 G3: a row whose check is no longer in the suite is never pending again.
    #[test]
    fn a_row_of_a_removed_check_is_not_pending() {
        let (ctx, root) = stand_in("ghost");
        ctx.runtime
            .db
            .execute(
                "INSERT INTO pending_fixes (category, check_name, action_type, action_data, description, created_at)
                 VALUES ('autostart', 'autostart_retired_tool', 'UpdateFile', 'x', 'keyscan is retired', 1)",
                [],
            )
            .unwrap();
        let ghost = ctx.runtime.db.last_insert_rowid();
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let pending = pending_ids(&ctx);
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            !pending.contains(&ghost),
            "a row of a removed check is still pending"
        );
    }

    /// INT-275 G4: the same tool drifting twice leaves one pending row, carrying the newer version.
    #[test]
    fn one_pending_row_per_identity() {
        let (ctx, root) = stand_in("identity");
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        set_alpha(&root, "2.1.0");
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let alpha = pending_data(&ctx, "alpha:%");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            alpha.len(),
            1,
            "one tool drifting twice left these pending: {:?}",
            alpha
        );
        assert_eq!(
            alpha[0].1, "alpha\t2.1.0",
            "the pending row does not carry the newer version"
        );
    }

    /// INT-275 G5: a drift corrected by hand retires resolved; it is not left pending or marked applied.
    #[test]
    fn a_resolved_drift_is_not_pending() {
        let (ctx, root) = stand_in("resolved");
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let id = pending_data(&ctx, "alpha:%").first().map(|r| r.0);
        let path = root.join("zero/registry/tools.toml");
        let corrected = std::fs::read_to_string(&path).unwrap().replace(
            "name = \"alpha\"\nversion = \"1.0.0\"",
            "name = \"alpha\"\nversion = \"2.0.0\"",
        );
        std::fs::write(&path, corrected).unwrap();
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let pending = pending_ids(&ctx);
        let applied: Option<i64> = id.and_then(|id| {
            ctx.runtime
                .db
                .query_row(
                    "SELECT applied_at FROM pending_fixes WHERE id = ?1",
                    [id],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .ok()
                .flatten()
        });
        let _ = std::fs::remove_dir_all(&root);
        let id = id.expect("no drift row for alpha was recorded");
        assert!(
            !pending.contains(&id),
            "a drift corrected by hand is still pending"
        );
        assert_eq!(applied, None, "a resolved row was marked applied");
    }

    /// INT-275 G6: applying a superseded drift refuses as an error and writes nothing.
    #[test]
    fn applying_a_stale_drift_refuses_and_writes_nothing() {
        let (ctx, root) = stand_in("stale");
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let stale: Option<i64> = ctx
            .runtime
            .db
            .query_row(
                "SELECT id FROM pending_fixes WHERE action_data = ?1",
                ["alpha\t2.0.0"],
                |r| r.get::<_, i64>(0),
            )
            .ok();
        set_alpha(&root, "3.0.0");
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let path = root.join("zero/registry/tools.toml");
        let before = std::fs::read(&path).unwrap();
        let refused = stale.map(|id| cmd_apply(&ctx, &id.to_string()).is_err());
        let after = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            refused,
            Some(true),
            "applying a superseded drift did not refuse"
        );
        assert!(
            before == after,
            "applying a superseded drift wrote the registry"
        );
    }
    /// INT-275 G3: apply on a row of a removed check refuses, writes nothing, and retires it.
    #[test]
    fn applying_a_row_of_a_removed_check_refuses() {
        let (ctx, root) = stand_in("ghost-apply");
        ctx.runtime
            .db
            .execute(
                "INSERT INTO pending_fixes (category, check_name, action_type, action_data, description, created_at)
                 VALUES ('autostart', 'autostart_retired_tool', 'UpdateFile', 'x', 'keyscan is retired', 1)",
                [],
            )
            .unwrap();
        let ghost = ctx.runtime.db.last_insert_rowid();
        let refused = cmd_apply(&ctx, &ghost.to_string()).is_err();
        let reason: Option<String> = ctx
            .runtime
            .db
            .query_row(
                "SELECT retired_reason FROM pending_fixes WHERE id = ?1",
                [ghost],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten();
        let _ = std::fs::remove_dir_all(&root);
        assert!(refused, "apply on a row of a removed check did not refuse");
        assert_eq!(reason.as_deref(), Some("check removed"));
    }

    /// INT-275: an intent's status is its frontmatter line; a body that mentions one is not one.
    /// INT-367: read through zero_core::ledger, the one reader.
    #[test]
    fn status_is_the_frontmatter_line_not_a_mention() {
        assert_eq!(
            zero_core::ledger::frontmatter_value(
                "---\nstatus: planned\n---\nsays status: complete\n",
                "status"
            )
            .as_deref(),
            Some("planned")
        );
        assert_eq!(
            zero_core::ledger::frontmatter_value("no frontmatter at all\n", "status"),
            None
        );
    }

    /// INT-360. Write open intents and run only the in-progress count.
    fn int360_run(tag: &str, files: &[(&str, &str, &str)]) -> Vec<IntegrityIssue> {
        let (ctx, root) = stand_in(tag);
        let dir = ctx.fpath("intents/open");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, status, body) in files {
            std::fs::write(
                dir.join(name),
                format!("---\nstatus: {status}\n---\n{body}\n"),
            )
            .unwrap();
        }
        let issues =
            checks::IntentInProgressCountCheck.run(&IntegrityContext::new(&ctx));
        let _ = std::fs::remove_dir_all(&root);
        issues
    }

    #[test]
    fn int360_inprogress_count_ignores_a_body_quote() {
        let quote = "Body quote: status: in-progress";
        let files = [
            ("q1.md", "planned", quote),
            ("q2.md", "planned", quote),
            ("q3.md", "planned", quote),
            ("q4.md", "planned", quote),
            ("q5.md", "planned", quote),
            ("q6.md", "planned", quote),
            ("q7.md", "planned", quote),
            ("q8.md", "planned", quote),
        ];
        let issues = int360_run("int360-a", &files);
        assert!(
            issues.is_empty(),
            "a body quote is not in progress: {issues:?}"
        );
    }

    #[test]
    fn int360_inprogress_count_ignores_quotes_beside_real_ones() {
        let quote = "Body quote: status: in-progress";
        let files = [
            ("r1.md", "in-progress", "real"),
            ("r2.md", "in-progress", "real"),
            ("r3.md", "in-progress", "real"),
            ("r4.md", "in-progress", "real"),
            ("r5.md", "in-progress", "real"),
            ("r6.md", "in-progress", "real"),
            ("r7.md", "in-progress", "real"),
            ("q1.md", "planned", quote),
            ("q2.md", "planned", quote),
            ("q3.md", "planned", quote),
        ];
        let issues = int360_run("int360-b", &files);
        assert!(
            issues.is_empty(),
            "seven real in-progress files are allowed: {issues:?}"
        );
    }

    /// INT-367 G1. A quoted status is the status: `core intent validate` and
    /// zero_core::ledger read `status: "in-progress"` as in-progress, so eight of
    /// them are eight in progress.
    #[test]
    fn int367_inprogress_count_reads_a_quoted_status() {
        let q = "\"in-progress\"";
        let files = [
            ("r1.md", q, "real"),
            ("r2.md", q, "real"),
            ("r3.md", q, "real"),
            ("r4.md", q, "real"),
            ("r5.md", q, "real"),
            ("r6.md", q, "real"),
            ("r7.md", q, "real"),
            ("r8.md", q, "real"),
        ];
        let issues = int360_run("int367-a", &files);
        assert_eq!(
            issues.len(),
            1,
            "eight quoted in-progress files: {issues:?}"
        );
        assert!(
            issues[0]
                .description
                .starts_with("8 intents marked in-progress"),
            "{}",
            issues[0].description
        );
    }

    /// INT-367 G1, guard. A quoted planned status is not in progress.
    #[test]
    fn int367_inprogress_count_ignores_a_quoted_planned() {
        let q = "\"planned\"";
        let quote = "Body quote: status: in-progress";
        let files = [
            ("p1.md", q, quote),
            ("p2.md", q, quote),
            ("p3.md", q, quote),
            ("p4.md", q, quote),
            ("p5.md", q, quote),
            ("p6.md", q, quote),
            ("p7.md", q, quote),
            ("p8.md", q, quote),
        ];
        let issues = int360_run("int367-b", &files);
        assert!(issues.is_empty(), "quoted planned is planned: {issues:?}");
    }

    #[test]
    fn int360_inprogress_count_alerts_on_eight_real() {
        let files = [
            ("r1.md", "in-progress", "real"),
            ("r2.md", "in-progress", "real"),
            ("r3.md", "in-progress", "real"),
            ("r4.md", "in-progress", "real"),
            ("r5.md", "in-progress", "real"),
            ("r6.md", "in-progress", "real"),
            ("r7.md", "in-progress", "real"),
            ("r8.md", "in-progress", "real"),
        ];
        let issues = int360_run("int360-c", &files);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].check, "intent_inprogress_count");
        assert!(
            issues[0]
                .description
                .starts_with("8 intents marked in-progress"),
            "{}",
            issues[0].description
        );
    }

    #[test]
    fn int360_inprogress_count_allows_seven_real() {
        let files = [
            ("r1.md", "in-progress", "real"),
            ("r2.md", "in-progress", "real"),
            ("r3.md", "in-progress", "real"),
            ("r4.md", "in-progress", "real"),
            ("r5.md", "in-progress", "real"),
            ("r6.md", "in-progress", "real"),
            ("r7.md", "in-progress", "real"),
        ];
        let issues = int360_run("int360-d", &files);
        assert!(issues.is_empty(), "seven real files must not alert: {issues:?}");
    }

    /// INT-267 L2: the check finds Cargo.toml where the owner says crates live. Seen red while
    /// it joined paths no crate has lived in since the tree moved under zero/.
    #[test]
    fn drift_check_reads_every_crate_through_the_owner() {
        let (ctx, root) = stand_in("reads");
        let found = checks::RegistryVersionDriftCheck.run(&IntegrityContext::new(&ctx));
        let _ = std::fs::remove_dir_all(&root);
        let names: Vec<&str> = found.iter().map(|i| i.description.as_str()).collect();
        assert_eq!(found.len(), 2, "both drifts found: {names:?}");
    }

    /// INT-283 G2: a row that resolves to no crate is reported, never skipped in silence.
    /// Before INT-283 the check met None and continued, so a renamed crate read as clean.
    #[test]
    fn a_row_with_no_crate_is_reported_not_skipped() {
        let (ctx, root) = stand_in("ghost");
        let path = root.join("zero/registry/tools.toml");
        let mut reg = std::fs::read_to_string(&path).unwrap();
        reg.push_str("\n[[tool]]\nname = \"ghost\"\nversion = \"1.0.0\"\n");
        std::fs::write(&path, reg).unwrap();
        let found = checks::RegistryVersionDriftCheck.run(&IntegrityContext::new(&ctx));
        let _ = std::fs::remove_dir_all(&root);
        let names: Vec<&str> = found.iter().map(|i| i.description.as_str()).collect();
        assert!(
            found.iter().any(|i| i.description.starts_with("ghost:")),
            "a row with no crate was skipped in silence: {names:?}"
        );
    }

    /// INT-283 G4: on the real tree, every live rust row of the registry is compared. A row the
    /// check cannot compare is an alert, and this names it. Red on nsh until its row says which
    /// crate directory it is built from.
    #[test]
    fn every_live_row_of_the_real_registry_is_compared() {
        const MARK: &str = "CORE_INT392_REGISTRY_CHILD";
        if std::env::var_os(MARK).is_none() {
            let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(|p| p.parent())
                .expect("repo root");
            let base =
                std::env::temp_dir().join(format!("core-int392-registry-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let home = base.join("home");
            std::fs::create_dir_all(&home).unwrap();
            std::os::unix::fs::symlink(repo, home.join("0-core")).unwrap();
            let module = module_path!();
            let module = module.split_once("::").map(|(_, rest)| rest).unwrap_or(module);
            let filter = format!("{module}::every_live_row_of_the_real_registry_is_compared");
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&filter, "--exact", "--test-threads=1", "--nocapture"])
                .env_clear()
                .env(MARK, "1")
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin")
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&base);
            let text = String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success()
                    && text.contains("running 1 test")
                    && text.contains("test result: ok. 1 passed;"),
                "child did not run the one test ({filter}): {text}"
            );
            return;
        }
        let root = zero_core::paths::core_dir();
        let scratch =
            std::env::temp_dir().join(format!("integrity-int283-real-{}", std::process::id()));
        let ctx = AppContext {
            runtime: crate::runtime::Runtime {
                root: scratch.clone(),
                logs: scratch.join("logs"),
                cache: scratch.join("cache"),
                snapshots: scratch.join("snapshots"),
                locks: scratch.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: std::env::var("HOME").unwrap_or_default(),
            core_root: root.display().to_string(),
            source_root: root.join("zero").display().to_string(),
        };
        let found = checks::RegistryVersionDriftCheck.run(&IntegrityContext::new(&ctx));
        let alerts: Vec<&str> = found
            .iter()
            .filter(|i| i.severity == Severity::Alert)
            .map(|i| i.description.as_str())
            .collect();
        assert!(
            alerts.is_empty(),
            "registry rows the drift check cannot compare: {alerts:?}"
        );
    }

    /// INT-267 batch 1b: a scan proposes drift and records every one; it never edits the registry.
    #[test]
    fn a_scan_records_every_drift_and_writes_nothing() {
        let (ctx, root) = stand_in("consent");
        let path = root.join("zero/registry/tools.toml");
        let before = std::fs::read_to_string(&path).unwrap();
        let result = run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let after = std::fs::read_to_string(&path).unwrap();
        let pending: i64 = ctx
            .runtime
            .db
            .query_row(
                "SELECT COUNT(*) FROM pending_fixes WHERE applied_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(before, after, "a scan rewrote the registry");
        assert_eq!(result.auto_fixed, 0, "a scan applied a fix");
        assert_eq!(pending, 2, "every drift is recorded, not only the first");
    }

    /// INT-267 batch 1b: applying one drift proposal writes exactly that tool's version.
    #[test]
    fn applying_a_drift_writes_exactly_its_version() {
        let (ctx, root) = stand_in("apply");
        run_pipeline(&IntegrityContext::new(&ctx), &drift_only());
        let id: Option<i64> = ctx
            .runtime
            .db
            .query_row(
                "SELECT id FROM pending_fixes WHERE description LIKE ?1 AND applied_at IS NULL",
                ["alpha:%"],
                |r| r.get(0),
            )
            .ok();
        let applied = id.map(|id| cmd_apply(&ctx, &id.to_string()).is_ok());
        let registry = std::fs::read_to_string(root.join("zero/registry/tools.toml")).unwrap();
        let done: Option<i64> = id.and_then(|id| {
            ctx.runtime
                .db
                .query_row(
                    "SELECT applied_at FROM pending_fixes WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .ok()
                .flatten()
        });
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(applied, Some(true), "no drift proposal for alpha to apply");
        assert!(
            registry.contains("name = \"alpha\"\nversion = \"2.0.0\""),
            "alpha not updated:\n{registry}"
        );
        assert!(
            registry.contains("name = \"core\"\nversion = \"3.0.0\""),
            "another tool changed:\n{registry}"
        );
        assert!(done.is_some(), "the proposal is not marked applied");
    }

    /// One check that is either silent or emits a single unfixed alert.
    struct ProportionCheck {
        name: &'static str,
        weight: Option<u8>,
    }

    impl IntegrityCheck for ProportionCheck {
        fn name(&self) -> &'static str {
            self.name
        }
        fn category(&self) -> Category {
            Category::Intent
        }
        fn run(&self, _ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            match self.weight {
                None => Vec::new(),
                Some(weight) => vec![IntegrityIssue::alert(
                    Category::Intent,
                    self.name,
                    "one remaining issue",
                    weight,
                )],
            }
        }
    }

    /// Silent checks plus one remaining issue of `weight`. Nothing is auto-fixed.
    fn proportion_suite(weight: u8) -> Vec<Box<dyn IntegrityCheck>> {
        vec![
            Box::new(ProportionCheck {
                name: "silent-a",
                weight: None,
            }),
            Box::new(ProportionCheck {
                name: "silent-b",
                weight: None,
            }),
            Box::new(ProportionCheck {
                name: "weighted",
                weight: Some(weight),
            }),
        ]
    }

    /// F-0012. integrity_pct is a proportion of remaining weight. A heavier
    /// remaining issue scores lower than a lighter one, and neither is the flat 67
    /// that `total_weight * 3` produces for every unfixed issue.
    #[test]
    fn f0012_integrity_pct_is_a_proportion() {
        fn pct(weight: u8) -> u32 {
            let (ctx, root) = stand_in(&format!("f0012-{weight}"));
            let checks = proportion_suite(weight);
            let result = run_pipeline(&IntegrityContext::new(&ctx), &checks);
            let _ = std::fs::remove_dir_all(&root);
            assert_eq!(result.auto_fixed, 0, "nothing is auto-fixed");
            assert_eq!(result.alerts, 1, "one remaining issue");
            assert_eq!(result.issue_weight, u32::from(weight));
            result.integrity_pct()
        }
        let light = pct(1);
        let heavy = pct(5);
        assert_ne!(
            light, heavy,
            "a weight-1 issue and a weight-5 issue scored the same percentage ({light})"
        );
        assert_ne!(light, 67, "weight 1 scored 67");
        assert_ne!(heavy, 67, "weight 5 scored 67");
        assert!(
            heavy < light,
            "weight 5 ({heavy}) is not lower than weight 1 ({light})"
        );
    }

    fn table_rows(ctx: &AppContext, table: &str) -> i64 {
        ctx.runtime
            .db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(0)
    }

    /// INT-358. Named like the real drift check so a later reconcile keeps its rows.
    struct StickyThree;
    impl IntegrityCheck for StickyThree {
        fn name(&self) -> &'static str {
            "registry_version_drift"
        }
        fn category(&self) -> Category {
            Category::Registry
        }
        fn run(&self, ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            let from = ctx.core_root.join("move-from.txt");
            let to = ctx.core_root.join("move-to.txt");
            vec![
                IntegrityIssue::propose(
                    Category::Documentation,
                    "registry_version_drift",
                    "sync the docs",
                    FixAction::SyncDocs,
                    1,
                ),
                IntegrityIssue::propose(
                    Category::Registry,
                    "registry_version_drift",
                    "move the file",
                    FixAction::MoveFile { from, to },
                    1,
                ),
                IntegrityIssue::propose(
                    Category::Registry,
                    "registry_version_drift",
                    "alpha stays at 9.9.9",
                    FixAction::UpdateRegistryVersion {
                        tool: "alpha".to_string(),
                        version: "9.9.9".to_string(),
                    },
                    1,
                ),
            ]
        }
    }

    #[test]
    fn int358_status_counts_only_pending() {
        let (ctx, root) = stand_in("status-count");
        ctx.runtime
            .db
            .execute_batch(
                "INSERT INTO pending_fixes
                    (category, check_name, action_type, action_data, description, created_at, retired_at, applied_at)
                 VALUES
                    ('registry', 'registry_version_drift', 'UpdateRegistryVersion', 'alpha\t2.0.0', 'pending', 1, NULL, NULL),
                    ('registry', 'registry_version_drift', 'UpdateRegistryVersion', 'beta\t2.0.0', 'retired', 1, 2, NULL),
                    ('registry', 'registry_version_drift', 'UpdateRegistryVersion', 'core\t4.0.0', 'applied', 1, NULL, 3);",
            )
            .unwrap();
        let n = pending_count(&ctx);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(n, 1, "status counted {n}, pending only is 1");
    }

    #[test]
    fn int358_dry_run_previews_and_writes_nothing() {
        let (ctx, root) = stand_in("dry-run");
        let reg = root.join("zero/registry/tools.toml");
        let before = std::fs::read(&reg).unwrap();
        let fixes_before = table_rows(&ctx, "pending_fixes");
        let log_before = table_rows(&ctx, "integrity_log");
        let report = fix_run(&ctx, &drift_only(), true);
        let after = std::fs::read(&reg).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(after, before, "dry run wrote registry/tools.toml");
        assert_eq!(
            table_rows(&ctx, "pending_fixes"),
            fixes_before,
            "dry run wrote pending_fixes"
        );
        assert_eq!(
            table_rows(&ctx, "integrity_log"),
            log_before,
            "dry run wrote integrity_log"
        );
        assert_eq!(fixes_before, 0, "stand-in started with pending rows");
        assert_eq!(log_before, 0, "stand-in started with log rows");
        assert_eq!(report.lines.len(), 2, "dry run returned {:?}", report.lines);
        let has = |needle_a: &str, needle_b: &str| {
            report.lines.iter().any(|l| {
                let text = l.change.join("\n");
                text.contains(needle_a)
                    && text.contains(needle_b)
                    && matches!(l.verdict, FixVerdict::WouldApply)
            })
        };
        assert!(has("1.0.0", "2.0.0"), "alpha preview missing: {:?}", report.lines);
        assert!(has("3.0.0", "4.0.0"), "core preview missing: {:?}", report.lines);
    }

    #[test]
    fn int358_fix_applies_and_verifies_every_drift() {
        let (ctx, root) = stand_in("apply-all");
        let report = fix_run(&ctx, &drift_only(), false);
        let tools = std::fs::read_to_string(root.join("zero/registry/tools.toml")).unwrap();
        let fresh = checks::RegistryVersionDriftCheck.run(&IntegrityContext::new(&ctx));
        let applied: i64 = ctx
            .runtime
            .db
            .query_row(
                "SELECT COUNT(*) FROM pending_fixes WHERE applied_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(report.lines.len(), 2, "apply returned {:?}", report.lines);
        assert!(
            report
                .lines
                .iter()
                .all(|l| matches!(l.verdict, FixVerdict::Applied)),
            "not all applied: {:?}",
            report.lines
        );
        assert!(
            tools.contains("name = \"alpha\"") && tools.contains("version = \"2.0.0\""),
            "alpha was not 2.0.0:\n{tools}"
        );
        assert!(
            tools.contains("name = \"core\"") && tools.contains("version = \"4.0.0\""),
            "core was not 4.0.0:\n{tools}"
        );
        assert!(!tools.contains("1.0.0") && !tools.contains("3.0.0"), "old versions remain:\n{tools}");
        assert!(fresh.is_empty(), "drift check still finds {:?}", fresh);
        assert_eq!(applied, 2, "applied rows: {applied}");
    }

    #[test]
    fn int358_fix_sorts_refused_needs_hand_and_unverified() {
        let (ctx, root) = stand_in("sort");
        let from = root.join("move-from.txt");
        let to = root.join("move-to.txt");
        std::fs::write(&from, "source\n").unwrap();
        std::fs::write(&to, "dest\n").unwrap();
        let from_before = std::fs::read(&from).unwrap();
        let to_before = std::fs::read(&to).unwrap();
        let checks: Vec<Box<dyn IntegrityCheck>> = vec![Box::new(StickyThree)];
        let report = fix_run(&ctx, &checks, false);
        let needs = report
            .lines
            .iter()
            .filter(|l| matches!(l.verdict, FixVerdict::NeedsHand(_)))
            .count();
        let overwrite = report
            .lines
            .iter()
            .filter(|l| {
                matches!(l.verdict, FixVerdict::Refused(ref s) if s.contains("would overwrite"))
            })
            .count();
        let still = report
            .lines
            .iter()
            .filter(|l| {
                matches!(l.verdict, FixVerdict::Refused(ref s) if s.contains("still finds"))
            })
            .count();
        let pending_unverified: i64 = ctx
            .runtime
            .db
            .query_row(
                "SELECT COUNT(*) FROM pending_fixes
                 WHERE action_data LIKE '%9.9.9%' AND applied_at IS NULL
                   AND (retired_at IS NULL)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let from_after = std::fs::read(&from).unwrap_or_default();
        let to_after = std::fs::read(&to).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(needs, 1, "needs hand: {:?}", report.lines);
        assert_eq!(overwrite, 1, "overwrite refusal: {:?}", report.lines);
        assert_eq!(still, 1, "unverified refusal: {:?}", report.lines);
        assert_eq!(from_after, from_before, "move source changed");
        assert_eq!(to_after, to_before, "move target changed");
        assert_eq!(pending_unverified, 1, "unverified row was applied or retired");
    }

    #[test]
    fn int358_docs_count_check_is_gone_and_100_percent_is_not_a_count() {
        let names: Vec<&str> = build_check_suite().iter().map(|c| c.name()).collect();
        assert!(
            !names.contains(&"docs_count_consistency"),
            "docs_count_consistency is still in the suite: {names:?}"
        );
        let (ctx, root) = stand_in("docs-gone");
        std::fs::write(
            root.join("README.md"),
            "  | OK  Path Resilience         17/17 tools deployed (100%)\n",
        )
        .unwrap();
        let ictx = IntegrityContext::new(&ctx);
        let mut docs = Vec::new();
        for check in build_check_suite() {
            for issue in check.run(&ictx) {
                if issue.check == "docs_count_consistency" {
                    docs.push(issue.description);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            docs.is_empty(),
            "the README sample line was read as a tool count: {docs:?}"
        );
    }

    #[test]
    fn int360_status_directory_check_is_gone() {
        let names: Vec<&str> = build_check_suite().iter().map(|c| c.name()).collect();
        assert!(
            !names.contains(&"intent_status_directory"),
            "intent_status_directory is still in the suite: {names:?}"
        );
        let (ctx, root) = stand_in("status-dir-gone");
        let open = ctx.fpath("intents/open");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::write(open.join("901-complete.md"), "---\nstatus: complete\n---\n").unwrap();
        let ictx = IntegrityContext::new(&ctx);
        let mut hits = Vec::new();
        for check in build_check_suite() {
            for issue in check.run(&ictx) {
                if issue.check == "intent_status_directory" {
                    hits.push(issue.description);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            hits.is_empty(),
            "a complete file in open/ was reported as intent_status_directory: {hits:?}"
        );
    }

    /// INT-376: a check whose only fix fails must stay in the score even when another check's
    /// fix worked. A check that proposes one auto-fix with the SQL it should run.
    struct OneAutoFix(&'static str, &'static str);

    impl IntegrityCheck for OneAutoFix {
        fn name(&self) -> &'static str {
            self.0
        }
        fn category(&self) -> Category {
            Category::Database
        }
        fn run(&self, _ctx: &IntegrityContext) -> Vec<IntegrityIssue> {
            vec![IntegrityIssue::auto_fix(
                Category::Database,
                self.0,
                "int376 stand-in",
                FixAction::InsertDbRow {
                    table: "t".to_string(),
                    sql: self.1.to_string(),
                },
                3,
            )]
        }
    }

    #[test]
    fn int376_a_failed_autofix_stays_in_the_score_when_another_fix_worked() {
        let (ctx, root) = stand_in("int376-autofix");
        let checks: Vec<Box<dyn IntegrityCheck>> = vec![
            Box::new(OneAutoFix(
                "int376_ok",
                "CREATE TABLE IF NOT EXISTS int376_t (a INTEGER);",
            )),
            Box::new(OneAutoFix(
                "int376_bad",
                "SELECT * FROM int376_no_such_table;",
            )),
        ];
        let result = run_pipeline(&IntegrityContext::new(&ctx), &checks);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(result.auto_fixed, 1, "one fix works and one fails");
        assert!(
            result.integrity_pct() < 100,
            "a fix that failed was dropped from the score: integrity {}% with issue weight {} of {}",
            result.integrity_pct(),
            result.issue_weight,
            result.total_weight
        );
    }

    /// INT-376: when the integrity tables cannot be made nothing was measured, so the scan must
    /// not answer 100. Written on the Debug text of the answer so it holds for the tuple of
    /// today and for the Option that replaces it.
    #[test]
    fn int376_quick_scan_is_not_100_when_the_tables_cannot_be_made() {
        let (ctx, root) = stand_in("int376-tables");
        ctx.runtime
            .db
            .execute_batch("DROP TABLE pending_fixes; CREATE VIEW pending_fixes AS SELECT 1 AS id;")
            .unwrap();
        assert!(
            ensure_tables(&ctx).is_err(),
            "setup: ensure_tables must fail on a view"
        );
        let answer = format!("{:?}", quick_scan(&ctx));
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            !answer.contains("100"),
            "quick_scan answered {answer} with no integrity tables; that is a number nothing measured"
        );
    }
}
