//! INT-375: Friday's part of core status and core version.
//!
//! These run after Core's own report is finished, only through the dispatcher's
//! optional_friday step. Each one prints nothing when the Friday tables it needs are not
//! readable, and each builds its whole text before printing, so a panic partway through
//! prints no half section.

use crate::app::context::AppContext;
use colored::*;
use rusqlite::Connection;

const MARK_ITEM: &str = "\u{25B8}";
const MARK_WARN: &str = "\u{26A0}";
const MARK_NEXT: &str = "\u{2192}";

/// One COUNT(*) style query; None when the table or column is not there.
fn count(db: &Connection, sql: &str) -> Option<i64> {
    db.query_row(sql, [], |r| r.get(0)).ok()
}

/// (decisions, knowledge facts), or None when either table is not readable.
fn memory_counts(db: &Connection) -> Option<(i64, i64)> {
    let decisions = count(db, "SELECT COUNT(*) FROM friday_decisions")?;
    let facts = count(db, "SELECT COUNT(*) FROM friday_knowledge")?;
    Some((decisions, facts))
}

/// The Memory, observation and contradiction lines of core status. Pure.
pub fn compose_status_section(
    decisions: i64,
    facts: i64,
    observations: &[(String, f64, String)],
    contradictions: i64,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "  {} Memory: {} decisions recorded, {} knowledge facts\n\n",
        MARK_ITEM.bright_cyan(),
        decisions.to_string().bright_white(),
        facts.to_string().bright_white(),
    ));

    let anomalies: Vec<_> = observations
        .iter()
        .filter(|(_, _, k)| k == "anomaly")
        .collect();
    if !anomalies.is_empty() {
        out.push_str(&format!(
            "  {} {} active observation(s):\n",
            MARK_WARN.bright_yellow(),
            anomalies.len()
        ));
        for (conclusion, conf, _) in &anomalies {
            out.push_str(&format!(
                "    {} {} ({:.0}%)\n",
                MARK_NEXT.bright_red(),
                conclusion.white(),
                conf * 100.0
            ));
        }
        out.push('\n');
    }

    if contradictions > 0 {
        out.push_str(&format!(
            "  {} {} active contradiction(s) -- run: core friday-arch run\n\n",
            MARK_WARN.bright_yellow(),
            contradictions
        ));
    }
    out
}

/// Friday's lines for core status: empty unless Friday's tables are readable. Reasoning runs
/// here and only here, after Core's report, so a failure in it cannot reach that report.
fn status_text(ctx: &AppContext) -> String {
    let db = &ctx.runtime.db;
    let Some((decisions, facts)) = memory_counts(db) else {
        return String::new();
    };
    let observations = super::reasoning::reason(ctx).unwrap_or_default();
    let contradictions = count(
        db,
        "SELECT COUNT(*) FROM friday_contradictions WHERE resolved=0",
    )
    .unwrap_or(0);
    compose_status_section(decisions, facts, &observations, contradictions)
}

/// core status, Friday's part. Called only inside optional_friday.
pub fn status_section(ctx: &AppContext) {
    print!("{}", status_text(ctx));
}

/// The intelligence line stored in domain_state, if both parts are there. No default is
/// invented: an absent key prints no line.
fn stored_intelligence(db: &Connection) -> Option<(String, String)> {
    let read = |key: &str| -> Option<String> {
        db.query_row(
            "SELECT value FROM domain_state WHERE domain = 'core' AND key = ?1",
            rusqlite::params![key],
            |r| r.get(0),
        )
        .ok()
    };
    Some((read("intelligence_version")?, read("intelligence_name")?))
}

/// The intelligence and Friday lines of core version. Pure; each part is optional.
pub fn compose_version_section(
    intelligence: Option<(String, String)>,
    counts: Option<(i64, i64)>,
) -> String {
    let mut out = String::new();
    if let Some((version, name)) = intelligence {
        out.push_str(&format!(
            "  {} {} ({})\n",
            "intelligence".dimmed(),
            version.bright_green(),
            name.dimmed()
        ));
    }
    if let Some((facts, patterns)) = counts {
        out.push_str(&format!(
            "  {} {} facts \u{b7} {} patterns\n",
            "Friday:".dimmed(),
            facts,
            patterns
        ));
    }
    out
}

/// Friday's lines for core version: empty unless what they print is readable.
fn version_text(ctx: &AppContext) -> String {
    let db = &ctx.runtime.db;
    let counts = match (
        count(db, "SELECT COUNT(*) FROM friday_knowledge"),
        count(db, "SELECT COUNT(*) FROM friday_patterns"),
    ) {
        (Some(facts), Some(patterns)) => Some((facts, patterns)),
        _ => None,
    };
    compose_version_section(stored_intelligence(db), counts)
}

/// core version, Friday's part. Called only inside optional_friday.
pub fn version_section(ctx: &AppContext) {
    print!("{}", version_text(ctx));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_ctx() -> AppContext {
        let root =
            std::env::temp_dir().join(format!("core-int375-sections-{}", std::process::id()));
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

    #[test]
    fn no_friday_table_prints_nothing() {
        let ctx = scratch_ctx();
        assert_eq!(status_text(&ctx), "");
    }

    #[test]
    fn one_unreadable_table_prints_nothing() {
        let ctx = scratch_ctx();
        ctx.runtime
            .db
            .execute_batch("CREATE TABLE friday_decisions (id INTEGER);")
            .unwrap();
        assert_eq!(status_text(&ctx), "");
    }

    #[test]
    fn readable_tables_print_the_memory_and_contradiction_lines() {
        let ctx = scratch_ctx();
        ctx.runtime
            .db
            .execute_batch(
                "CREATE TABLE friday_decisions (id INTEGER);
                 CREATE TABLE friday_knowledge (id INTEGER);
                 CREATE TABLE friday_contradictions (id INTEGER, resolved INTEGER);
                 INSERT INTO friday_decisions VALUES (1), (2), (3);
                 INSERT INTO friday_knowledge VALUES (1), (2), (3), (4), (5);
                 INSERT INTO friday_contradictions VALUES (1, 0), (2, 1);",
            )
            .unwrap();
        let text = plain(&status_text(&ctx));
        assert!(
            text.contains("Memory: 3 decisions recorded, 5 knowledge facts"),
            "{text}"
        );
        assert!(
            text.contains("1 active contradiction(s) -- run: core friday-arch run"),
            "{text}"
        );
    }

    #[test]
    fn only_anomalies_make_an_observation_block() {
        let observations = vec![
            ("disk is filling".to_string(), 0.8, "anomaly".to_string()),
            ("all quiet".to_string(), 0.9, "normal".to_string()),
        ];
        let text = plain(&compose_status_section(0, 0, &observations, 0));
        assert!(text.contains("1 active observation(s):"), "{text}");
        assert!(text.contains("disk is filling (80%)"), "{text}");
        assert!(!text.contains("all quiet"), "{text}");
        assert!(!text.contains("contradiction"), "{text}");
    }

    #[test]
    fn version_prints_nothing_when_nothing_is_readable() {
        let ctx = scratch_ctx();
        assert_eq!(version_text(&ctx), "");
    }

    #[test]
    fn version_prints_the_counts_when_both_tables_are_readable() {
        let ctx = scratch_ctx();
        ctx.runtime
            .db
            .execute_batch(
                "CREATE TABLE friday_knowledge (id INTEGER);
                 CREATE TABLE friday_patterns (id INTEGER);
                 INSERT INTO friday_knowledge VALUES (1), (2), (3);
                 INSERT INTO friday_patterns VALUES (1), (2);",
            )
            .unwrap();
        let text = plain(&version_text(&ctx));
        assert_eq!(text, "  Friday: 3 facts \u{b7} 2 patterns\n");
    }

    #[test]
    fn version_invents_no_intelligence_line() {
        let ctx = scratch_ctx();
        ctx.runtime
            .db
            .execute_batch(
                "CREATE TABLE domain_state (domain TEXT, key TEXT, value TEXT, updated_at INTEGER);
                 INSERT INTO domain_state VALUES ('core', 'intelligence_version', 'v9', 0);",
            )
            .unwrap();
        // One part stored is not enough: no default fills the other.
        assert_eq!(plain(&version_text(&ctx)), "");
        ctx.runtime
            .db
            .execute_batch(
                "INSERT INTO domain_state VALUES ('core', 'intelligence_name', 'Engine', 0);",
            )
            .unwrap();
        assert_eq!(plain(&version_text(&ctx)), "  intelligence v9 (Engine)\n");
    }
}
