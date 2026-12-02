//! INT-251 v23 Pillar 5 -- The One-Mind Answer
//! core status returns a coherent narrative of the current state.
//!
//! INT-375: this is a Core report. It reads Core's own tables and the intent ledger and
//! nothing else. The lines that come from Friday are printed after it by the dispatcher,
//! inside optional_friday. Health is the doctor's last measured number with its age, or the
//! report says it was not measured here. There is no Integrity number until its source can
//! be trusted (finding 33).

use crate::app::context::AppContext;
use crate::errors::CoreResult;
use colored::*;
use rusqlite::Connection;

const RULE: &str = "\u{2501}";
const MARK_OK: &str = "\u{2705}";
const MARK_WARN: &str = "\u{26A0}\u{FE0F} ";
const MARK_ITEM: &str = "\u{25B8}";
const MARK_NEXT: &str = "\u{2192}";
const MARK_IDEA: &str = "\u{1F4A1}";

fn now_ts() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// What core status measured. Plain data, so the text is composed without a database.
pub struct Measured {
    /// The doctor's latest row in health_patterns: (health percent, unix time recorded).
    pub health: Option<(i64, i64)>,
    pub now: i64,
    pub intents: Vec<String>,
    pub deploys_today: i64,
    pub commits_today: i64,
}

/// The doctor's latest health row, or None when the table or a row is missing.
fn read_health(db: &Connection) -> Option<(i64, i64)> {
    db.query_row(
        "SELECT health_pct, timestamp FROM health_patterns ORDER BY timestamp DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .ok()
}

fn count_since(db: &Connection, sql: &str, since: i64) -> i64 {
    db.query_row(sql, rusqlite::params![since], |r| r.get(0))
        .unwrap_or(0)
}

/// How long ago, in the one unit that fits.
fn age_text(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        "under a minute".to_string()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

/// The report text. Pure: the same input gives the same text, and it never reads anything.
pub fn compose(m: &Measured) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "\n  Status -- One-Mind Answer\n  {}\n\n",
        RULE.repeat(55).dimmed()
    ));

    // -- Health: the doctor's number with its age, or not measured --
    let (mark, health) = match m.health {
        Some((pct, at)) => (
            if pct >= 100 { MARK_OK } else { MARK_WARN },
            format!("Health {}% (doctor run {} ago)", pct, age_text(m.now - at)),
        ),
        None => (MARK_WARN, "Health: not measured here -- run: d".to_string()),
    };
    out.push_str(&format!(
        "  {} {}  {} intents active\n\n",
        mark.normal(),
        health.bright_white(),
        m.intents.len()
    ));

    if !m.intents.is_empty() {
        out.push_str(&format!(
            "  {} Working on: {}\n",
            MARK_ITEM.bright_cyan(),
            m.intents.join(", ").bright_cyan()
        ));
    }
    out.push('\n');

    out.push_str(&format!(
        "  {} Today: {} deploy(s), {} commit(s)\n\n",
        MARK_ITEM.bright_cyan(),
        m.deploys_today.to_string().bright_white(),
        m.commits_today.to_string().bright_white(),
    ));

    out.push_str(&format!("  {} Recommendation:\n", MARK_IDEA.normal()));
    if m.intents.len() >= 4 {
        out.push_str(&format!(
            "    {} Focus -- {} intents is above the focus threshold\n",
            MARK_NEXT.bright_cyan(),
            m.intents.len()
        ));
    } else if m.deploys_today > 15 {
        out.push_str(&format!(
            "    {} Consider committing and resting -- {} deploys today\n",
            MARK_NEXT.bright_cyan(),
            m.deploys_today
        ));
    } else {
        out.push_str(&format!(
            "    {} Project 0 is coherent -- continue current intent work\n",
            MARK_NEXT.bright_cyan()
        ));
    }
    out.push('\n');
    out
}

/// The one-mind answer: synthesize the current state into a single readable narrative.
pub fn run(ctx: &AppContext) -> CoreResult<()> {
    let db = &ctx.runtime.db;
    let now = now_ts();
    let day_ago = now - 86400;

    // INT-368: the intent domain's reader, the one d's "In progress" line uses.
    let mut intents = crate::domains::intent::in_progress_ids(ctx);
    intents.sort();

    let measured = Measured {
        health: read_health(db),
        now,
        intents,
        deploys_today: count_since(
            db,
            "SELECT COUNT(*) FROM deploy_patterns WHERE timestamp > ?1",
            day_ago,
        ),
        commits_today: count_since(
            db,
            "SELECT COUNT(*) FROM events WHERE domain='git' AND action='commit' AND timestamp > ?1",
            day_ago,
        ),
    };
    print!("{}", compose(&measured));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_ctx() -> AppContext {
        let root = std::env::temp_dir().join(format!("core-int375-status-{}", std::process::id()));
        AppContext {
            runtime: crate::runtime::Runtime {
                root: root.clone(),
                logs: root.join("logs"),
                cache: root.join("cache"),
                snapshots: root.join("snapshots"),
                locks: root.join("locks"),
                db: Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: root.display().to_string(),
            core_root: root.display().to_string(),
            source_root: root.join("zero").display().to_string(),
        }
    }

    /// The text without colour codes, lowercased where a test asks for a word.
    fn plain(s: &str) -> String {
        let mut out = String::new();
        let mut skipping = false;
        for c in s.chars() {
            if skipping {
                if c == 'm' {
                    skipping = false;
                }
            } else if c == '\u{1b}' {
                skipping = true;
            } else {
                out.push(c);
            }
        }
        out
    }

    fn measured(health: Option<(i64, i64)>, now: i64) -> Measured {
        Measured {
            health,
            now,
            intents: vec!["INT-375".to_string()],
            deploys_today: 2,
            commits_today: 5,
        }
    }

    fn health_table(db: &Connection) {
        db.execute_batch(
            "CREATE TABLE health_patterns (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp INTEGER NOT NULL,
                health_pct INTEGER NOT NULL,
                integrity_pct INTEGER NOT NULL,
                checks_passed INTEGER NOT NULL,
                checks_warned INTEGER NOT NULL,
                checks_failed INTEGER NOT NULL,
                trigger_type TEXT NOT NULL DEFAULT 'manual'
            );",
        )
        .unwrap();
    }

    #[test]
    fn the_text_has_no_friday_words_and_no_memory_line() {
        let text = plain(&compose(&measured(None, 1_000_000))).to_lowercase();
        for word in [
            "friday",
            "decisions recorded",
            "knowledge",
            "observation",
            "contradiction",
        ] {
            assert!(!text.contains(word), "status text names {word}: {text}");
        }
    }

    #[test]
    fn the_text_has_no_integrity_number() {
        let text = plain(&compose(&measured(Some((100, 1_000_000)), 1_000_000))).to_lowercase();
        assert!(!text.contains("integrity"), "{text}");
    }

    #[test]
    fn a_health_row_shows_its_number_and_age() {
        let now = 1_000_000;
        let text = plain(&compose(&measured(Some((100, now - 3 * 3600)), now)));
        assert!(
            text.contains("Health 100% (doctor run 3h ago)"),
            "health line missing: {text}"
        );
        let text = plain(&compose(&measured(Some((87, now - 90)), now)));
        assert!(
            text.contains("Health 87% (doctor run 1m ago)"),
            "a measured number below 100 must show as measured: {text}"
        );
    }

    #[test]
    fn no_health_row_says_not_measured() {
        let text = plain(&compose(&measured(None, 1_000_000)));
        assert!(
            text.contains("Health: not measured here -- run: d"),
            "{text}"
        );
        assert!(!text.contains("Health 100%"), "{text}");
    }

    #[test]
    fn the_latest_health_row_is_the_one_read() {
        let ctx = scratch_ctx();
        health_table(&ctx.runtime.db);
        ctx.runtime
            .db
            .execute_batch(
                "INSERT INTO health_patterns (timestamp, health_pct, integrity_pct, checks_passed, checks_warned, checks_failed)
                 VALUES (10, 50, 0, 0, 0, 0), (30, 91, 0, 0, 0, 0), (20, 70, 0, 0, 0, 0);",
            )
            .unwrap();
        assert_eq!(read_health(&ctx.runtime.db), Some((91, 30)));
    }

    #[test]
    fn no_table_and_no_row_read_as_not_measured() {
        let ctx = scratch_ctx();
        assert_eq!(read_health(&ctx.runtime.db), None);
        health_table(&ctx.runtime.db);
        assert_eq!(read_health(&ctx.runtime.db), None);
    }

    #[test]
    fn friday_tables_change_nothing_in_the_core_text() {
        let ctx = scratch_ctx();
        health_table(&ctx.runtime.db);
        ctx.runtime
            .db
            .execute_batch(
                "INSERT INTO health_patterns (timestamp, health_pct, integrity_pct, checks_passed, checks_warned, checks_failed)
                 VALUES (100, 96, 0, 0, 0, 0);",
            )
            .unwrap();
        let before = plain(&compose(&measured(read_health(&ctx.runtime.db), 200)));
        ctx.runtime
            .db
            .execute_batch(
                "CREATE TABLE friday_decisions (id INTEGER);
                 CREATE TABLE friday_knowledge (id INTEGER);
                 CREATE TABLE friday_contradictions (id INTEGER, resolved INTEGER);
                 INSERT INTO friday_decisions VALUES (1), (2), (3);
                 INSERT INTO friday_knowledge VALUES (1), (2);
                 INSERT INTO friday_contradictions VALUES (1, 0);",
            )
            .unwrap();
        let after = plain(&compose(&measured(read_health(&ctx.runtime.db), 200)));
        assert_eq!(before, after);
    }

    #[test]
    fn run_is_ok_with_no_friday_table() {
        let ctx = scratch_ctx();
        assert!(run(&ctx).is_ok());
    }
}
