//! INT-368: the event bus writer is Core's. It was friday::events::emit (INT-251), so every
//! Core domain that reported an event imported Friday to do it. Friday reads the events
//! table; it does not own the writer. INT-369: the only file in Core that inserts into events.
use crate::app::context::AppContext;
use crate::errors::CoreResult;

fn now_ts() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Emit a structured event to the event bus.
/// This is the v23 canonical emit -- all tools should use this.
/// domain: the tool/subsystem emitting (e.g. "deploy", "shell", "git")
/// kind:   what happened (e.g. "deploy_completed", "command_run")
/// payload: JSON string with event details
/// source_tool: which binary emitted this (e.g. "core", "nsh")
/// correlation_id: optional session/workflow id for tracing causality
#[allow(dead_code)]
pub fn emit(
    ctx: &AppContext,
    domain: &str,
    kind: &str,
    payload: &str,
    source_tool: &str,
    correlation_id: Option<&str>,
) -> CoreResult<()> {
    let db = &ctx.runtime.db;
    let ts = now_ts();
    // THE FALLBACK IS NO LONGER THE EMPTY STRING. Every one of the 475 non-null
    // correlation_id rows held the same value -- blank -- because every caller passed
    // None and this line turned that into a value. A correlation id that never varies
    // correlates nothing.
    //
    // INT-167 P0. Both halves of the identity now arrive in the ENVIRONMENT: fsh
    // exports NSH_SESSION_ID once per process and NSH_EXECUTION_ID at every mint, so
    // this reads the pair rather than asking 36 call sites to carry it. INT-191 proved
    // the pair is the identity -- execution_id restarts at 1 in every shell, so either
    // half alone is a key that looks unique and is not.
    //
    // An explicit argument still wins, for a caller that genuinely knows better.
    let corr = match correlation_id {
        Some(c) if !c.is_empty() => c.to_string(),
        _ => {
            let sess = std::env::var("NSH_SESSION_ID").unwrap_or_default();
            let exec = std::env::var("NSH_EXECUTION_ID").unwrap_or_default();
            if sess.is_empty() && exec.is_empty() {
                String::new()
            } else {
                format!("{}:{}", sess, exec)
            }
        }
    };
    let corr = corr.as_str();

    db.execute(
        "INSERT INTO events (domain, action, payload, timestamp, source_tool, correlation_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![domain, kind, payload, ts, source_tool, corr],
    )?;
    Ok(())
}

/// INT-369: the four-column insert every other Core writer hand-rolled (bootstrap, deps,
/// anomaly, security, narrative, tradeoffs, goals, autobiography, planning, prioritize,
/// stress, EventWriter). domain, action, payload and timestamp only, so source_tool keeps
/// the table default and correlation_id stays NULL, exactly as those inserts wrote them.
pub fn record(
    db: &rusqlite::Connection,
    domain: &str,
    action: &str,
    payload: &str,
    ts: i64,
) -> rusqlite::Result<usize> {
    db.execute(
        "INSERT INTO events (domain, action, payload, timestamp) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![domain, action, payload, ts],
    )
}

// ── Event Writer ─────────────────────────────────────────────────────────────
// INT-369: moved verbatim from runtime/mod.rs, so the runtime layer imports no domain;
// its insert is record() above.

pub struct EventWriter<'a> {
    db: &'a rusqlite::Connection,
}

impl<'a> EventWriter<'a> {
    pub fn new(db: &'a rusqlite::Connection) -> Self {
        Self { db }
    }

    pub fn write(
        &self,
        domain: &str,
        action: &str,
        actor: &str,
        result: &str,
        payload: Option<&str>,
    ) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let full_payload = match payload {
            Some(p) => format!(
                r#"{{"actor":"{}","result":"{}","detail":{}}}"#,
                actor, result, p
            ),
            None => format!(r#"{{"actor":"{}","result":"{}"}}"#, actor, result),
        };

        record(self.db, domain, action, &full_payload, ts).ok();

        // INT-129 — write to JSONL event log alongside SQLite
        self.append_jsonl(domain, action, &full_payload, ts);
    }

    fn append_jsonl(&self, domain: &str, action: &str, payload: &str, ts: i64) {
        let events_dir = zero_core::paths::events_dir();
        if !events_dir.exists() && std::fs::create_dir_all(&events_dir).is_err() {
            return;
        }

        // Daily rotation — one file per day
        let date = chrono::DateTime::from_timestamp(ts, 0)
            .map(|t| t.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "unknown".to_string());

        let log_path = events_dir.join(format!("{}.jsonl", date));

        // Build JSONL line safely
        let mut line = String::with_capacity(256);
        line.push_str("{\"ts\":");
        line.push_str(&ts.to_string());
        line.push_str(",\"domain\":\"");
        line.push_str(domain);
        line.push_str("\",\"action\":\"");
        line.push_str(action);
        line.push_str("\",\"payload\":");
        line.push_str(payload);
        line.push_str("}\n");

        // Append to file
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            f.write_all(line.as_bytes()).ok();
        }
    }
}

/// INT-379. Findings 37, 56 and 41: an event is JSON whatever text it carries, and the JSONL
/// line is one object per line.
#[cfg(test)]
mod int379_tests {
    use super::*;
    use crate::domains::int378_support::events_table;
    use crate::domains::int379_support as s;
    use rusqlite::Connection;

    fn payloads(db: &Connection) -> Vec<String> {
        let mut stmt = db
            .prepare("SELECT payload FROM events ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn int379_event_writer_payload_is_json_for_any_text() {
        let db = Connection::open_in_memory().unwrap();
        events_table(&db);
        let ew = EventWriter::new(&db);
        ew.write(
            "d",
            "a",
            "ac\"tor",
            "re\\sult",
            Some("detail text with \"quotes\" {"),
        );
        let rows = payloads(&db);
        let v: serde_json::Value = serde_json::from_str(&rows[0])
            .unwrap_or_else(|e| panic!("the stored payload is not JSON ({e}): {}", rows[0]));
        assert_eq!(v["actor"], "ac\"tor");
        assert_eq!(v["result"], "re\\sult");
        assert_eq!(v["detail"], "detail text with \"quotes\" {");
    }

    #[test]
    fn int379_event_writer_keeps_a_json_detail_as_it_was() {
        let db = Connection::open_in_memory().unwrap();
        events_table(&db);
        let ew = EventWriter::new(&db);
        ew.write("d", "a", "core", "ok", Some(r#"{"k":1}"#));
        ew.write("d", "b", "core", "ok", None);
        let rows = payloads(&db);
        assert_eq!(
            rows[0],
            r#"{"actor":"core","result":"ok","detail":{"k":1}}"#
        );
        assert_eq!(rows[1], r#"{"actor":"core","result":"ok"}"#);
    }

    #[test]
    fn int379_every_jsonl_line_is_one_json_object() {
        if !s::in_child() {
            s::run_child(module_path!(), "int379_every_jsonl_line_is_one_json_object");
            return;
        }
        let db = Connection::open_in_memory().unwrap();
        events_table(&db);
        let ew = EventWriter::new(&db);
        ew.write("dom\"ain", "act\\ion", "ac\"tor", "ok", Some("not json {"));
        ew.write("decisions", "plain", "core", "ok", Some(r#"{"k":1}"#));
        ew.write("d", "none", "core", "ok", None);
        crate::runtime::write_event_log("rt\"dom", "a", "oops {", 1_700_000_000);
        crate::runtime::write_event_log("rt", "b", r#"{"ok":true}"#, 1_700_000_000);

        let mut lines = 0;
        for entry in std::fs::read_dir(zero_core::paths::events_dir()).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            for line in text.lines() {
                serde_json::from_str::<serde_json::Value>(line)
                    .unwrap_or_else(|e| panic!("a JSONL line is not JSON ({e}): {line}"));
                lines += 1;
            }
        }
        assert_eq!(lines, 5);
    }
}
