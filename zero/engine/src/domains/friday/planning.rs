//! INT-234 -- Core v21: Friday Planning Layer
//! Session-aware context, forward-chaining inference, anticipation.
//! v20 predicts across Project 0. v21 predicts within the session.
use crate::app::context::AppContext;
use crate::errors::CoreResult;
fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
static INIT_TABLES: &str = "
-- INT-378: the session roll reads and writes friday_state, which only the second phase created.
CREATE TABLE IF NOT EXISTS friday_state (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS friday_session_context (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id      TEXT NOT NULL,
    timestamp       INTEGER NOT NULL,
    exchange_kind   TEXT NOT NULL,
    content         TEXT NOT NULL,
    references_id   INTEGER,
    facts_cited     TEXT NOT NULL DEFAULT '',
    confidence      REAL NOT NULL DEFAULT 0.0,
    approved        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_friday_session_ctx_session
    ON friday_session_context(session_id, timestamp);
";
pub fn ensure_tables(ctx: &AppContext) -> CoreResult<()> {
    ctx.runtime.db.execute_batch(INIT_TABLES)?;
    Ok(())
}
/// Generate a session ID in YYYYMMDD-HHMMSS-pid format.
/// Sortable, human-readable, unique per fsh launch.
fn generate_session_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86400;
    let secs_of_day = secs % 86400;
    let hh = secs_of_day / 3600;
    let mm = (secs_of_day % 3600) / 60;
    let ss = secs_of_day % 60;
    let mut y = 1970i64;
    let mut d = days as i64;
    loop {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let year_len = if leap { 366 } else { 365 };
        if d < year_len {
            break;
        }
        d -= year_len;
        y += 1;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut m = 0usize;
    while m < 12 && d >= months[m] as i64 {
        d -= months[m] as i64;
        m += 1;
    }
    let pid = std::process::id();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{}",
        y,
        m + 1,
        d + 1,
        hh,
        mm,
        ss,
        pid
    )
}
/// Internal: start a new session. Returns the new session_id.
/// Does not print -- callers handle messaging.
fn start_session_internal(ctx: &AppContext) -> CoreResult<String> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    let session_id = generate_session_id();
    db.execute(
        "INSERT OR REPLACE INTO friday_state (key, value, updated_at) VALUES ('current_session_id', ?1, ?2)",
        rusqlite::params![session_id, now],
    )?;
    db.execute(
        "INSERT INTO friday_session_context \
         (session_id, timestamp, exchange_kind, content, confidence) \
         VALUES (?1, ?2, 'signal', 'session_start', 1.0)",
        rusqlite::params![session_id, now],
    )?;
    Ok(session_id)
}
/// Internal: write a summary row for a session into the session buffer.
/// A session log is not a fact, so it does not land in friday_knowledge.
/// Does not clear current_session_id -- caller decides.
fn write_session_summary(ctx: &AppContext, sid: &str) -> CoreResult<()> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    let mut stmt = db.prepare(
        "SELECT exchange_kind, content, confidence FROM friday_session_context \
         WHERE session_id = ?1 ORDER BY confidence DESC, timestamp DESC LIMIT 3",
    )?;
    let rows: Vec<(String, String, f64)> = stmt
        .query_map(rusqlite::params![sid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .filter_map(|r| r.ok())
        .collect();
    let summary = if rows.is_empty() {
        format!("session {} ended -- no exchanges", sid)
    } else {
        let parts: Vec<String> = rows
            .iter()
            .map(|(k, c, conf)| format!("[{}] {} ({:.0}%)", k, c, conf * 100.0))
            .collect();
        format!("session {} summary -- {}", sid, parts.join(" | "))
    };
    db.execute(
        "INSERT INTO friday_session_context \
         (session_id, timestamp, exchange_kind, content, confidence) \
         VALUES (?1, ?2, 'summary', ?3, 0.8)",
        rusqlite::params![sid, now, summary],
    )?;
    Ok(())
}
/// core friday session-start -- manual session start.
pub fn session_start(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let session_id = start_session_internal(ctx)?;
    println!("  🌿 session {} started", session_id);
    Ok(())
}
/// Lazy session management: called from friday::ensure_tables on every friday command.
/// - If no current session: starts one.
/// - If current session idle > 30 min: writes summary, starts fresh session.
/// - If session active: silent no-op.
pub fn maybe_roll_session(ctx: &AppContext) -> CoreResult<()> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    const IDLE_SECS: i64 = 30 * 60;
    let current: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    match current {
        None => {
            // No session. Start one.
            let sid = start_session_internal(ctx)?;
            println!("  🌿 session {} started (auto)", sid);
        }
        Some(sid) => {
            // Check last exchange timestamp in this session.
            let last_ts: i64 = db.query_row(
                "SELECT COALESCE(MAX(timestamp), 0) FROM friday_session_context WHERE session_id = ?1",
                rusqlite::params![sid], |r| r.get(0),
            ).unwrap_or(0);
            if now - last_ts > IDLE_SECS {
                // Stale -- summarize and roll.
                write_session_summary(ctx, &sid)?;
                db.execute(
                    "DELETE FROM friday_state WHERE key = 'current_session_id'",
                    [],
                )?;
                let new_sid = start_session_internal(ctx)?;
                println!(
                    "  🌿 session {} ended (idle), session {} started (auto)",
                    sid, new_sid
                );
            }
            // else: active session, silent.
        }
    }
    Ok(())
}
/// core friday session-end -- manual session end.
pub fn session_end(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let db = &ctx.runtime.db;
    let session_id: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sid) = session_id else {
        println!("  no active session");
        return Ok(());
    };
    write_session_summary(ctx, &sid)?;
    db.execute(
        "DELETE FROM friday_state WHERE key = 'current_session_id'",
        [],
    )?;
    println!("  🌿 session {} ended, summary written", sid);
    Ok(())
}
/// core friday context -- show current session buffer (last 10 exchanges).
/// If no active session, say so.
pub fn context(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    use colored::*;
    let db = &ctx.runtime.db;
    let session_id: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sid) = session_id else {
        println!();
        println!("  Friday -- Session Context");
        println!("  {}", "━".repeat(50).dimmed());
        println!();
        println!("  {} No active session.", "💡".dimmed());
        println!(
            "  {} A session will start automatically on the next friday command.",
            "→".dimmed()
        );
        println!();
        return Ok(());
    };
    // Pull last 10 exchanges in chronological order (oldest first, so buffer reads top-to-bottom)
    let rows: Vec<(i64, String, String, f64, Option<i64>, String)> = {
        let mut stmt = db.prepare(
            "SELECT id, exchange_kind, content, confidence, references_id, facts_cited \
             FROM friday_session_context \
             WHERE session_id = ?1 \
             ORDER BY timestamp DESC LIMIT 10",
        )?;
        let v: Vec<_> = stmt
            .query_map(rusqlite::params![sid], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?
            .filter_map(|r| r.ok())
            .collect();
        v
    };
    println!();
    println!("  Friday -- Session Context");
    println!("  {}", "━".repeat(50).dimmed());
    println!();
    println!("  {:<28} {}", "Session:".dimmed(), sid.bright_white());
    println!(
        "  {:<28} {}",
        "Exchanges:".dimmed(),
        rows.len().to_string().bright_white()
    );
    println!();
    if rows.is_empty() {
        println!(
            "  {} No exchanges recorded in this session yet.",
            "💡".dimmed()
        );
        println!();
        return Ok(());
    }
    println!(
        "  {} Last {} exchanges (newest first):",
        "→".bright_cyan(),
        rows.len()
    );
    // Iterate newest-first (which is the query order)
    for (id, kind, content, conf, refs, facts) in &rows {
        let conf_str = if *conf > 0.0 {
            format!("{:.0}%", conf * 100.0)
        } else {
            "--".to_string()
        };
        let kind_colored = match kind.as_str() {
            "ask" => kind.bright_yellow(),
            "observation" => kind.bright_cyan(),
            "anticipation" => kind.bright_magenta(),
            "conclusion" => kind.bright_green(),
            "signal" => kind.dimmed(),
            _ => kind.white(),
        };
        let short = content.chars().take(72).collect::<String>();
        println!(
            "    {} #{:<4} [{}] {} {}",
            "·".dimmed(),
            id.to_string().dimmed(),
            kind_colored,
            short.white(),
            format!("({})", conf_str).dimmed(),
        );
        if let Some(r) = refs {
            println!(
                "         {} cites exchange #{}",
                "↳".dimmed(),
                r.to_string().dimmed()
            );
        }
        if !facts.is_empty() {
            println!("         {} facts: {}", "↳".dimmed(), facts.dimmed());
        }
    }
    println!();
    Ok(())
}

// ─── Forward-Chaining Inference (Gate 6) ─────────────────────────────────
// Templates combine at least one knowledge fact with at least one live
// observation to derive a conclusion. Conclusions are stored in
// friday_session_context with exchange_kind='conclusion' and facts_cited.
/// Parse "health:N%" out of a friday_observations.content string.
/// Returns None if not present or not parseable.
fn parse_health_from_content(content: &str) -> Option<u32> {
    let marker = "health:";
    let idx = content.find(marker)?;
    let rest = &content[idx + marker.len()..];
    let end = rest.find('%')?;
    rest[..end].trim().parse::<u32>().ok()
}
/// Write a conclusion row to friday_session_context for the current session.
/// Returns Ok(()) if written or no active session (silent no-op).
fn write_conclusion(
    ctx: &AppContext,
    content: &str,
    facts_cited: &str,
    confidence: f64,
) -> CoreResult<()> {
    let db = &ctx.runtime.db;
    let sid: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sid) = sid else {
        return Ok(());
    };
    let now = now_ts();
    db.execute(
        "INSERT INTO friday_session_context \
         (session_id, timestamp, exchange_kind, content, facts_cited, confidence) \
         VALUES (?1, ?2, 'conclusion', ?3, ?4, ?5)",
        rusqlite::params![sid, now, content, facts_cited, confidence],
    )?;
    Ok(())
}
/// Template 1: Health Threshold Breach
fn check_health_threshold(ctx: &AppContext) -> CoreResult<Option<String>> {
    let db = &ctx.runtime.db;
    let recent: Option<String> = db
        .query_row(
            "SELECT content FROM friday_observations \
         WHERE kind = 'command' AND content LIKE '%health:%' \
         ORDER BY timestamp DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(content) = recent else {
        return Ok(None);
    };
    let Some(health) = parse_health_from_content(&content) else {
        return Ok(None);
    };
    if health < 95 {
        let msg = format!(
            "Current health at {}% -- below the 95% ship floor established by facts #77 and #60. Investigate before shipping.",
            health
        );
        return Ok(Some(msg));
    }
    Ok(None)
}
/// Template 2: Session Velocity
fn check_session_velocity(ctx: &AppContext) -> CoreResult<Option<String>> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    let day_ago = now - 86400;
    let today_commits: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM events \
         WHERE domain = 'git' AND action = 'commit' AND timestamp > ?1",
            rusqlite::params![day_ago],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let total_commits_text: Option<String> = db
        .query_row(
            "SELECT fact FROM friday_knowledge WHERE domain = 'zero' AND key = 'project_stats'",
            [],
            |r| r.get(0),
        )
        .ok();
    let total_commits: i64 = total_commits_text
        .and_then(|s| {
            let marker = "representing ";
            let idx = s.find(marker)?;
            let rest = &s[idx + marker.len()..];
            let end = rest.find(' ')?;
            rest[..end].parse::<i64>().ok()
        })
        .unwrap_or(0);
    if today_commits >= 20 {
        let pct = if total_commits > 0 {
            (today_commits * 100) / total_commits
        } else {
            0
        };
        let msg = format!(
            "{} commits today -- high velocity. {}% of total commits ({}) in one day. Per facts #255 and #256, this session exceeds sustainable cadence.",
            today_commits, pct, total_commits
        );
        return Ok(Some(msg));
    } else if today_commits >= 10 {
        let msg = format!(
            "{} commits today -- elevated velocity. Per facts #255 and #256, the session is above typical cadence.",
            today_commits
        );
        return Ok(Some(msg));
    }
    Ok(None)
}
/// Template 3: Intent State Drift
fn check_intent_drift(ctx: &AppContext) -> CoreResult<Option<String>> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    let day_ago = now - 86400;
    let recent_lifecycle: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM shell_history \
         WHERE timestamp > ?1 \
         AND (command LIKE 'cistart%' OR command LIKE 'cicomplete%' \
              OR command LIKE 'dc %' OR command LIKE 'ds %')",
            rusqlite::params![day_ago],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if recent_lifecycle > 0 {
        return Ok(None);
    }
    let in_progress_count = crate::domains::intent::read_open()
        .into_iter()
        .filter(|row| {
            !crate::domains::intent::folders::RECORDS.contains(&row.intent.folder.as_str())
        })
        .filter(|row| row.intent.status == "in-progress")
        .count();
    if in_progress_count > 0 {
        let msg = format!(
            "{} intents marked in-progress but no cistart/cicomplete activity in 24h. Per facts #158 and #159, intent state may be stale -- review intent ledger.",
            in_progress_count
        );
        return Ok(Some(msg));
    }
    Ok(None)
}

fn check_pushback(ctx: &AppContext) -> CoreResult<Option<String>> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    // Push back if working without an active intent for more than 30 minutes
    let has_cistart: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE command LIKE 'cistart%' AND timestamp > ?1",
            rusqlite::params![now - 1800],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let recent_cmds: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE timestamp > ?1",
            rusqlite::params![now - 1800],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if recent_cmds > 20 && has_cistart == 0 {
        return Ok(Some("Working without cistart -- intent context is missing. Which intent are you working on? Run cistart <id>.".to_string()));
    }
    // Push back if 4+ intents in progress
    let intents = active_intents();
    if intents.len() >= 4 {
        return Ok(Some(format!("{} intents in progress simultaneously -- Project 0 values focus. Consider closing one before opening another.", intents.len())));
    }
    Ok(None)
}
fn check_recent_activity(ctx: &AppContext) -> CoreResult<Option<String>> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    let day_ago = now - 86400;
    let deploys: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM deploy_patterns WHERE timestamp > ?1",
            rusqlite::params![day_ago],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let commits: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM events WHERE domain='git' AND action='commit' AND timestamp > ?1",
            rusqlite::params![day_ago],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if deploys > 0 || commits > 0 {
        return Ok(Some(format!(
            "{} deploy(s) and {} commit(s) today -- Project 0 is active",
            deploys, commits
        )));
    }
    Ok(None)
}
/// core friday infer -- run forward-chaining inference across all templates.
pub fn infer(ctx: &AppContext, verbose: bool) -> CoreResult<()> {
    ensure_tables(ctx)?;
    use colored::*;
    println!();
    println!("  Friday -- Forward-Chaining Inference");
    println!("  {}", "━".repeat(50).dimmed());
    println!();
    let templates: Vec<(
        &str,
        &str,
        fn(&AppContext) -> CoreResult<Option<String>>,
        &str,
        f64,
    )> = vec![
        (
            "health_threshold",
            "health < 95% breach",
            check_health_threshold as fn(&AppContext) -> CoreResult<Option<String>>,
            "knowledge:77,knowledge:60",
            0.95,
        ),
        (
            "session_velocity",
            "elevated/high commit velocity",
            check_session_velocity as fn(&AppContext) -> CoreResult<Option<String>>,
            "knowledge:255,knowledge:256",
            0.9,
        ),
        (
            "intent_drift",
            "stale in-progress intents",
            check_intent_drift as fn(&AppContext) -> CoreResult<Option<String>>,
            "knowledge:158,knowledge:159",
            0.85,
        ),
    ];
    let mut fired = 0;
    for (name, desc, check_fn, facts, conf) in &templates {
        let result = check_fn(ctx)?;
        match result {
            Some(conclusion) => {
                write_conclusion(ctx, &conclusion, facts, *conf)?;
                println!("  {} {} -- FIRED", "✓".bright_green(), name.bright_white());
                println!("    {} {}", "→".bright_cyan(), conclusion.white());
                println!(
                    "    {} facts_cited: {}  confidence: {:.0}%",
                    "·".dimmed(),
                    facts.dimmed(),
                    conf * 100.0
                );
                println!();
                fired += 1;
            }
            None => {
                if verbose {
                    println!(
                        "  {} {} -- not fired ({})",
                        "·".dimmed(),
                        name.dimmed(),
                        desc.dimmed()
                    );
                }
            }
        }
    }
    if fired == 0 && !verbose {
        println!(
            "  {} No conclusions drawn. Conditions did not meet thresholds.",
            "💡".dimmed()
        );
        println!(
            "  {} Run with --verbose to see template evaluations.",
            "→".dimmed()
        );
    } else if fired > 0 {
        println!("  {} conclusion(s) written to session context.", fired);
    }
    println!();
    Ok(())
}
// ─── Reason Command (Gate 7) ─────────────────────────────────────────────
// core friday reason <q>: chain facts to answer a question.
// Routes question keywords to relevant templates, fires all matches,
// writes conclusion rows that cite the originating ask via references_id.
/// Write an 'ask' exchange to friday_session_context and return its id.
/// If no active session, returns None (caller handles).
fn write_ask_exchange(ctx: &AppContext, question: &str) -> CoreResult<Option<i64>> {
    let db = &ctx.runtime.db;
    let sid: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sid) = sid else {
        return Ok(None);
    };
    let now = now_ts();
    db.execute(
        "INSERT INTO friday_session_context \
         (session_id, timestamp, exchange_kind, content, confidence) \
         VALUES (?1, ?2, 'ask', ?3, 1.0)",
        rusqlite::params![sid, now, question],
    )?;
    let row_id = db.last_insert_rowid();
    Ok(Some(row_id))
}
/// Write a conclusion row that references a prior exchange.
fn write_conclusion_with_reference(
    ctx: &AppContext,
    content: &str,
    facts_cited: &str,
    confidence: f64,
    references_id: i64,
) -> CoreResult<()> {
    let db = &ctx.runtime.db;
    let sid: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sid) = sid else {
        return Ok(());
    };
    let now = now_ts();
    db.execute(
        "INSERT INTO friday_session_context \
         (session_id, timestamp, exchange_kind, content, references_id, facts_cited, confidence) \
         VALUES (?1, ?2, 'conclusion', ?3, ?4, ?5, ?6)",
        rusqlite::params![sid, now, content, references_id, facts_cited, confidence],
    )?;
    Ok(())
}
/// Match question keywords to template names.
/// Returns vector of template names to fire. Empty = no templates relevant.
fn match_templates_to_question(question: &str) -> Vec<&'static str> {
    let q = question.to_lowercase();
    let mut matched: Vec<&'static str> = Vec::new();
    // Template 1: health
    let health_keywords = ["health", "status", "ship", "broken", "healthy", "ok"];
    if health_keywords.iter().any(|k| q.contains(k)) {
        matched.push("health_threshold");
    }
    // Template 2: velocity
    let velocity_keywords = [
        "velocity",
        "commit",
        "pace",
        "cadence",
        "overcommit",
        "fast",
        "speed",
    ];
    if velocity_keywords.iter().any(|k| q.contains(k)) {
        matched.push("session_velocity");
    }
    // Template 3: intent drift
    let drift_keywords = [
        "intent", "drift", "stale", "focus", "progress", "stretch", "spread",
    ];
    if drift_keywords.iter().any(|k| q.contains(k)) {
        matched.push("intent_drift");
    }
    matched
}
/// `core friday reason <question>` -- chain facts to answer a question.
/// Routes question to relevant templates, fires matches, writes conclusions
/// that cite the originating ask via references_id.
pub fn reason(ctx: &AppContext, question: &str) -> CoreResult<()> {
    ensure_tables(ctx)?;
    use colored::*;
    println!();
    println!("  Friday -- Reasoning");
    println!("  {}", "━".repeat(50).dimmed());
    println!();
    println!("  {} {}", "?".bright_yellow(), question.bright_white());
    println!();
    // Write the ask row -- every question is remembered
    let ask_id = write_ask_exchange(ctx, question)?;
    let Some(ask_id) = ask_id else {
        println!(
            "  {} No active session. Start one with any core friday command.",
            "💡".dimmed()
        );
        println!();
        return Ok(());
    };
    // Route to relevant templates
    let matched = match_templates_to_question(question);
    if matched.is_empty() {
        println!(
            "  {} No inference templates match this question.",
            "💡".dimmed()
        );
        println!("  {} Try: core friday ask \"{}\"", "→".dimmed(), question);
        println!();
        return Ok(());
    }
    // Evaluate each matched template
    let mut fired = 0;
    for template_name in &matched {
        let (conclusion, facts_cited, confidence) = match *template_name {
            "health_threshold" => {
                let r = check_health_threshold(ctx)?;
                (r, "knowledge:77,knowledge:60", 0.95)
            }
            "session_velocity" => {
                let r = check_session_velocity(ctx)?;
                (r, "knowledge:255,knowledge:256", 0.9)
            }
            "intent_drift" => {
                let r = check_intent_drift(ctx)?;
                (r, "knowledge:158,knowledge:159", 0.85)
            }
            _ => (None, "", 0.0),
        };
        match conclusion {
            Some(text) => {
                write_conclusion_with_reference(ctx, &text, facts_cited, confidence, ask_id)?;
                println!(
                    "  {} {} -- FIRED",
                    "✓".bright_green(),
                    template_name.bright_white()
                );
                println!("    {} {}", "→".bright_cyan(), text.white());
                println!(
                    "    {} facts_cited: {}  confidence: {:.0}%  cites ask #{}",
                    "·".dimmed(),
                    facts_cited.dimmed(),
                    confidence * 100.0,
                    ask_id
                );
                println!();
                fired += 1;
            }
            None => {
                println!(
                    "  {} {} -- evaluated, conditions not met",
                    "·".dimmed(),
                    template_name.dimmed()
                );
            }
        }
    }
    if fired == 0 {
        println!();
        println!(
            "  {} No conditions met for matched templates.",
            "💡".dimmed()
        );
        println!(
            "  {} Your question was recorded as ask #{} in session context.",
            "→".dimmed(),
            ask_id
        );
    } else {
        println!("  {} conclusion(s) written, cited ask #{}", fired, ask_id);
    }
    println!();
    Ok(())
}
// ─── Anticipate Command (Gate 8) ─────────────────────────────────────────
// core friday anticipate: predict next action using session + temporal models.
// Session: last meaningful command from shell_history.
// Temporal: friday_patterns (explicit triggers) + shell_history frequency (fallback).
/// Get the last meaningful command from shell_history.
/// Skips filler: c, clear, cd, ls, pwd, q, exit, SUGGEST: rows.
fn last_meaningful_command(ctx: &AppContext) -> Option<String> {
    let db = &ctx.runtime.db;
    let cmd: Option<String> = db
        .query_row(
            "SELECT command FROM shell_history \
         WHERE command NOT IN ('c', 'clear', 'cd', 'ls', 'pwd', 'q', 'exit') \
         AND command NOT LIKE 'SUGGEST:%' \
         AND command NOT LIKE 'TIMING:%' \
         AND command NOT LIKE 'core friday anticipate%' \
         ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok();
    cmd
}
/// Write an anticipation row to friday_session_context.
/// Cites a friday_patterns row via facts_cited using pattern: prefix.
fn write_anticipation(
    ctx: &AppContext,
    content: &str,
    pattern_id: Option<i64>,
    confidence: f64,
) -> CoreResult<()> {
    let db = &ctx.runtime.db;
    let sid: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sid) = sid else {
        return Ok(());
    };
    let now = now_ts();
    let cites = match pattern_id {
        Some(id) => format!("pattern:{}", id),
        None => String::new(),
    };
    db.execute(
        "INSERT INTO friday_session_context \
         (session_id, timestamp, exchange_kind, content, facts_cited, confidence) \
         VALUES (?1, ?2, 'anticipation', ?3, ?4, ?5)",
        rusqlite::params![sid, now, content, cites, confidence],
    )?;
    Ok(())
}
/// Look up a pattern with matching trigger semantics for a given command.
/// Returns (pattern_id, action, confidence, frequency) if a strong match exists.
fn match_trigger_pattern(ctx: &AppContext, last_cmd: &str) -> Option<(i64, String, f64, i64)> {
    let db = &ctx.runtime.db;
    // Map command prefix to trigger text in friday_patterns
    let trigger = if last_cmd.starts_with("deploy") || last_cmd.contains("/deploy ") {
        "deploy completes"
    } else if last_cmd.starts_with("cicomplete") || last_cmd.starts_with("dc ") {
        "cicomplete runs"
    } else {
        return None;
    };
    db.query_row(
        "SELECT id, action, confidence, frequency FROM friday_patterns \
         WHERE trigger = ?1 AND confidence >= 0.85 \
         ORDER BY confidence DESC, frequency DESC LIMIT 1",
        rusqlite::params![trigger],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        },
    )
    .ok()
}
/// core friday anticipate -- predict next action using session + temporal models.
/// Strong match: explicit trigger pattern with confidence >= 0.85.
/// Weak match: frequency-based follow-up with >= 10 occurrences.
/// Silent: neither signal strong enough.
/// Read recent events from the v23 unified event bus and produce a prediction.
/// INT-251 v23 Pillar 1 -- canonical source for Friday predictions.
fn predict_from_event_bus(ctx: &AppContext) -> Option<(String, f64)> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    let ten_min_ago = now - 600;
    // Recent successful deploy -- suggest health verification
    let recent_deploy: Option<String> = db.query_row(
        "SELECT source_tool FROM events WHERE action = 'deploy_completed' AND timestamp > ?1 ORDER BY timestamp DESC LIMIT 1",
        rusqlite::params![ten_min_ago],
        |r: &rusqlite::Row<'_>| r.get(0),
    ).ok();
    if let Some(tool) = recent_deploy {
        return Some((format!("d -- verify {} deploy health", tool), 0.75));
    }
    // Recent health check failure -- suggest investigation
    let fail_count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM events WHERE action = 'health_check_failed' AND timestamp > ?1",
            rusqlite::params![ten_min_ago],
            |r: &rusqlite::Row<'_>| r.get(0),
        )
        .unwrap_or(0);
    if fail_count > 0 {
        return Some((
            "d -- health check failure detected in event bus".to_string(),
            0.80,
        ));
    }
    None
}

pub fn anticipate(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    use colored::*;
    println!();
    println!("  Friday -- Anticipation");
    println!("  {}", "━".repeat(50).dimmed());
    println!();
    let last_cmd = match last_meaningful_command(ctx) {
        Some(c) => c,
        None => {
            println!(
                "  {} No recent commands. Run something first.",
                "💡".dimmed()
            );
            println!();
            return Ok(());
        }
    };
    println!("  {} last: {}", "·".dimmed(), last_cmd.bright_white());
    println!();
    // Try explicit trigger pattern first
    if let Some((pid, action, conf, freq)) = match_trigger_pattern(ctx, &last_cmd) {
        let content = format!(
            "After {}, you usually {} ({}x, {:.0}% confidence)",
            last_cmd.split_whitespace().next().unwrap_or("that"),
            action,
            freq,
            conf * 100.0
        );
        write_anticipation(ctx, &content, Some(pid), conf)?;
        println!(
            "  {} {} -- STRONG MATCH",
            "→".bright_green(),
            action.bright_cyan()
        );
        println!("    {} {}", "·".dimmed(), content.dimmed());
        println!(
            "    {} facts_cited: pattern:{}",
            "·".dimmed(),
            pid.to_string().dimmed()
        );
        println!();
        return Ok(());
    }
    // Fallback: frequency-based
    // v23 event bus -- canonical prediction source (INT-251 Pillar 1)
    if let Some((action, conf)) = predict_from_event_bus(ctx) {
        let content = format!(
            "Event bus signal: {} ({:.0}% confidence, v23 canonical source)",
            action,
            conf * 100.0
        );
        write_anticipation(ctx, &content, None, conf)?;
        println!(
            "  {} {} -- EVENT BUS",
            "→".bright_blue(),
            action.bright_cyan()
        );
        println!("    {} {}", "·".dimmed(), content.dimmed());
        println!("    {} source: events table (v23 canonical)", "·".dimmed());
        println!();
        return Ok(());
    }
    // INT-191: THE FREQUENCY FALLBACK IS GONE. It asked what usually follows a command by
    // self-joining shell_history on id + 1, and that adjacency does not mean "the next
    // command" -- it means "the other half of the same command". Measured 2026-08-22:
    // cd ~/0-core -> cd /home/christian/0-core 2,768 · d -> core doctor run 612 ·
    // fg commit -> the old git script's commit 370 · intent list -> /run/... 321.
    // All typed -> executed pairs. It excluded c/clear/cd/ls/pwd/q/exit from the follower
    // side, which filtered the worst offender and hid the rest -- a hardcoded list of seven
    // names standing in for a model.
    //
    // Its own message already said "not a causal pattern". It was right, and a fallback that
    // speaks when the good signal is silent is the worst place for a false one.
    //
    // Two fsh predictors were deleted the same day for the same measurement. The replacement
    // shape is directly above: predict_from_event_bus reads the events table by action and
    // timestamp -- an explicit stream, not row adjacency.
    println!("  {} No strong next-action signal.", "💡".dimmed());
    println!(
        "  {} Not enough pattern data for this context yet.",
        "→".dimmed()
    );
    println!();
    Ok(())
}
// ─── Plan Command (Gate 9) ───────────────────────────────────────────────
// core friday plan: session-aware briefing combining intent state, inference,
// anticipation. Cites prior exchanges via references_id. Writes a new
// exchange_kind='plan' row.
/// Find intent IDs whose frontmatter status is in-progress.
/// Returns vector of "INT-XXX" style identifiers.
pub fn active_intents() -> Vec<String> {
    let mut ids: Vec<String> = crate::domains::intent::read_open()
        .into_iter()
        .filter(|row| {
            !crate::domains::intent::folders::RECORDS.contains(&row.intent.folder.as_str())
        })
        .filter(|row| row.intent.status == "in-progress")
        .map(|row| format!("INT-{}", row.intent.id))
        .filter(|id| id[4..].chars().all(|c| c.is_ascii_digit()))
        .collect();
    ids.sort();
    ids
}
/// Pick a references_id for a new plan row.
/// Priority: most recent ask > most recent conclusion > None
fn pick_plan_reference(ctx: &AppContext, sid: &str) -> Option<i64> {
    let db = &ctx.runtime.db;
    // Most recent ask
    if let Ok(id) = db.query_row(
        "SELECT id FROM friday_session_context \
         WHERE session_id = ?1 AND exchange_kind = 'ask' \
         ORDER BY timestamp DESC LIMIT 1",
        rusqlite::params![sid],
        |r| r.get::<_, i64>(0),
    ) {
        return Some(id);
    }
    // Fall back to most recent conclusion
    if let Ok(id) = db.query_row(
        "SELECT id FROM friday_session_context \
         WHERE session_id = ?1 AND exchange_kind = 'conclusion' \
         ORDER BY timestamp DESC LIMIT 1",
        rusqlite::params![sid],
        |r| r.get::<_, i64>(0),
    ) {
        return Some(id);
    }
    None
}
/// Write a plan row to friday_session_context.
fn write_plan(
    ctx: &AppContext,
    content: &str,
    references_id: Option<i64>,
    confidence: f64,
) -> CoreResult<Option<i64>> {
    let db = &ctx.runtime.db;
    let sid: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sid) = sid else {
        return Ok(None);
    };
    let now = now_ts();
    db.execute(
        "INSERT INTO friday_session_context \
         (session_id, timestamp, exchange_kind, content, references_id, confidence) \
         VALUES (?1, ?2, 'plan', ?3, ?4, ?5)",
        rusqlite::params![sid, now, content, references_id, confidence],
    )?;
    Ok(Some(db.last_insert_rowid()))
}
/// core friday plan -- session-aware briefing.
/// Combines active intents, inference conclusions, and anticipation
/// into a narrative with honest section headers.
pub fn review(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    use colored::*;
    let db = &ctx.runtime.db;
    let sid: Option<String> = db
        .query_row(
            "SELECT value FROM friday_state WHERE key = 'current_session_id'",
            [],
            |r| r.get(0),
        )
        .ok();
    println!();
    println!("  Friday -- Review");
    println!("  {}", "━".repeat(50).dimmed());
    println!();
    // ── Context ──
    let intents = active_intents();
    let session_exchanges: i64 = match &sid {
        Some(s) => db
            .query_row(
                "SELECT COUNT(*) FROM friday_session_context WHERE session_id = ?1",
                rusqlite::params![s],
                |r| r.get(0),
            )
            .unwrap_or(0),
        None => 0,
    };
    println!("  {}", "Context:".bright_white());
    if intents.is_empty() {
        println!("    {} no active intents", "·".dimmed());
    } else {
        println!(
            "    {} active: {}",
            "·".dimmed(),
            intents.join(", ").bright_cyan()
        );
    }
    if sid.is_some() {
        println!(
            "    {} {} exchanges in current session",
            "·".dimmed(),
            session_exchanges
        );
    } else {
        println!("    {} no active session", "·".dimmed());
    }
    println!();
    // ── What I see (inference) ──
    println!("  {}", "What I see:".bright_white());
    let mut any_fired = false;
    for (name, _desc, check_fn, _facts, _conf) in [
        (
            "health_threshold",
            "",
            check_health_threshold as fn(&AppContext) -> CoreResult<Option<String>>,
            "",
            0.0,
        ),
        (
            "session_velocity",
            "",
            check_session_velocity as fn(&AppContext) -> CoreResult<Option<String>>,
            "",
            0.0,
        ),
        (
            "intent_drift",
            "",
            check_intent_drift as fn(&AppContext) -> CoreResult<Option<String>>,
            "",
            0.0,
        ),
        (
            "recent_activity",
            "",
            check_recent_activity as fn(&AppContext) -> CoreResult<Option<String>>,
            "",
            0.0,
        ),
        (
            "pushback",
            "",
            check_pushback as fn(&AppContext) -> CoreResult<Option<String>>,
            "",
            0.0,
        ),
    ]
    .iter()
    {
        if let Ok(Some(conclusion)) = check_fn(ctx) {
            println!(
                "    {} [{}] {}",
                "·".dimmed(),
                name.dimmed(),
                conclusion.white()
            );
            any_fired = true;
        }
    }
    if !any_fired {
        println!(
            "    {} nothing unusual -- conditions within normal thresholds",
            "·".dimmed()
        );
    }
    println!();
    // ── What comes next (anticipation) ──
    println!("  {}", "What comes next:".bright_white());
    let last_cmd = last_meaningful_command(ctx);
    let mut anticipated = false;
    if let Some(cmd) = &last_cmd {
        if let Some((_pid, action, conf, freq)) = match_trigger_pattern(ctx, cmd) {
            let first_word = cmd.split_whitespace().next().unwrap_or("that");
            println!(
                "    {} after {}, you usually {} ({}x, {:.0}%)",
                "·".dimmed(),
                first_word.dimmed(),
                action.bright_cyan(),
                freq,
                conf * 100.0
            );
            anticipated = true;
        }
    }
    if !anticipated {
        println!(
            "    {} no strong next-action signal for current context",
            "·".dimmed()
        );
    }
    println!();
    // ── Write plan row with references_id ──
    if let Some(s) = &sid {
        let ref_id = pick_plan_reference(ctx, s);
        let summary = format!(
            "plan: intents=[{}] exchanges={} fired={} anticipated={}",
            intents.join(","),
            session_exchanges,
            any_fired,
            anticipated,
        );
        let plan_id = write_plan(ctx, &summary, ref_id, 0.8)?;
        if let (Some(pid), Some(rid)) = (plan_id, ref_id) {
            println!(
                "  {} plan #{} written, cites exchange #{}",
                "·".dimmed(),
                pid.to_string().dimmed(),
                rid.to_string().dimmed()
            );
        } else if let Some(pid) = plan_id {
            println!(
                "  {} plan #{} written (no prior exchange to cite)",
                "·".dimmed(),
                pid.to_string().dimmed()
            );
        }
    }
    println!();
    Ok(())
}

#[cfg(test)]
mod int315 {
    fn scratch() -> crate::app::context::AppContext {
        let dir = std::env::temp_dir().join(format!(
            "int315-plan-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        crate::app::context::AppContext {
            runtime: crate::runtime::Runtime {
                root: dir.clone(),
                logs: dir.join("logs"),
                cache: dir.join("cache"),
                snapshots: dir.join("snapshots"),
                locks: dir.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: dir.to_string_lossy().to_string(),
            core_root: dir.to_string_lossy().to_string(),
            source_root: dir.join("zero").to_string_lossy().to_string(),
        }
    }

    #[test]
    fn session_summary_is_not_a_fact() {
        let ctx = scratch();
        super::super::phase2::ensure_tables(&ctx).unwrap();
        ctx.runtime
            .db
            .execute_batch(
                "CREATE TABLE friday_knowledge (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    domain TEXT NOT NULL,
                    key TEXT NOT NULL,
                    fact TEXT NOT NULL,
                    confidence REAL NOT NULL DEFAULT 0.7,
                    source TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL,
                    times_used INTEGER NOT NULL DEFAULT 0,
                    UNIQUE(domain, key)
                );",
            )
            .unwrap();
        super::session_start(&ctx).unwrap();
        super::session_end(&ctx).unwrap();
        let n: i64 = ctx
            .runtime
            .db
            .query_row(
                "SELECT COUNT(*) FROM friday_knowledge WHERE domain = 'session_summary'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            n, 0,
            "a rolled session must not land a session_summary fact"
        );
    }
}
