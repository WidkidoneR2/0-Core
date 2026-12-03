use crate::errors::CoreResult;
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;

/// INT-379. A text as a JSON string: quoted, with quotes, backslashes and control characters
/// escaped. Every JSON text that carries a name, a message or anything a person typed is made
/// with this, never by pasting the text between quotes.
pub fn json_text(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

/// INT-379. A payload as a JSON value. Payload text that already is JSON stays as it is, so
/// every line written before this change is written the same way now. A payload that is not JSON
/// becomes a JSON string, and a payload that holds a line break is written compactly: a JSONL
/// line is one line.
pub fn json_value(payload: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(payload) {
        Ok(v) if payload.contains('\n') || payload.contains('\r') => {
            serde_json::to_string(&v).unwrap_or_else(|_| json_text(payload))
        }
        Ok(_) => payload.to_string(),
        Err(_) => json_text(payload),
    }
}

/// INT-379. The one place a JSONL event line is built (the event bus kept a copy). One JSON
/// object and one line break, whatever text the domain, action and payload hold.
pub fn event_log_line(domain: &str, action: &str, payload: &str, ts: i64) -> String {
    format!(
        "{{\"ts\":{},\"domain\":{},\"action\":{},\"payload\":{}}}\n",
        ts,
        json_text(domain),
        json_text(action),
        json_value(payload)
    )
}

/// Write a single event to the JSONL log file
/// Call this alongside any direct db.execute for events
pub fn write_event_log(domain: &str, action: &str, payload: &str, ts: i64) {
    let events_dir = zero_core::paths::events_dir();
    if !events_dir.exists() && std::fs::create_dir_all(&events_dir).is_err() {
        return;
    }
    let date = chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let log_path = events_dir.join(format!("{}.jsonl", date));
    let line = event_log_line(domain, action, payload, ts);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        f.write_all(line.as_bytes()).ok();
    }
}

#[allow(dead_code)]
pub struct Runtime {
    pub root: PathBuf,
    pub logs: PathBuf,
    pub cache: PathBuf,
    pub snapshots: PathBuf,
    pub locks: PathBuf,
    pub db: Connection,
}

impl Runtime {
    pub fn init() -> CoreResult<Self> {
        let root = zero_core::paths::runtime_dir();
        let logs = root.join("logs");
        let cache = root.join("cache");
        let snapshots = root.join("snapshots");
        let locks = root.join("locks");
        fs::create_dir_all(&logs)?;
        fs::create_dir_all(&cache)?;
        fs::create_dir_all(&snapshots)?;
        fs::create_dir_all(&locks)?;
        // ⚠️ THE SEAM, NOT A JOIN. paths::state_db() is the single decider -- it reads the
        // ZERO_STATE_DB override, and this is the connection the WHOLE ENGINE uses through
        // ctx.runtime.db. Building the path here instead meant the override reached the few sites
        // that open their own connection and MISSED the main one: a restore rehearsal on
        // 2026-08-26 saw the doctor report the snapshot's 914 facts while `core version` reported
        // the live 915, from the same run.
        //
        // ⭐ IDENTICAL BEHAVIOUR WITH NO OVERRIDE SET -- state_db() returns runtime_dir().join(
        // "state.db"), which is what this line already computed. The change is that the override
        // now reaches the reader that matters.
        let db_path = zero_core::paths::state_db();
        let backups = root.join("backups");
        fs::create_dir_all(&backups)?;
        let db = zero_core::state_db::open_at(
            std::path::Path::new(&db_path),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        // INT-166: Enable WAL mode for corruption prevention
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        db.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS domain_state (
                domain      TEXT NOT NULL,
                key         TEXT NOT NULL,
                value       TEXT NOT NULL,
                updated_at  INTEGER NOT NULL,
                PRIMARY KEY (domain, key)
            );
            -- INT-214: source_tool and correlation_id were added to the LIVE database by
            -- ALTER TABLE and never existed here, so a database built from source could not
            -- record provenance at all. Measured 2026-08-21: the live schema dump shows them
            -- appended after the closing paren. They are part of the table now.
            CREATE TABLE IF NOT EXISTS events (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                domain         TEXT NOT NULL,
                action         TEXT NOT NULL,
                payload        TEXT,
                timestamp      INTEGER NOT NULL,
                source_tool    TEXT NOT NULL DEFAULT '',
                correlation_id TEXT
            );
            CREATE TABLE IF NOT EXISTS capabilities_log (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                domain      TEXT NOT NULL,
                capability  TEXT NOT NULL,
                granted     INTEGER NOT NULL,
                timestamp   INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS zero_events (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                kind        TEXT NOT NULL,
                domain      TEXT NOT NULL,
                detail      TEXT,
                timestamp   INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS insights (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                signal      TEXT NOT NULL,
                detail      TEXT NOT NULL,
                importance  REAL NOT NULL DEFAULT 0.0,
                confidence  REAL NOT NULL DEFAULT 0.0,
                expires_at  INTEGER,
                shown       INTEGER NOT NULL DEFAULT 0,
                created_at  INTEGER NOT NULL
            );
        ",
        )?;
        Ok(Self {
            root,
            logs,
            cache,
            snapshots,
            locks,
            db,
        })
    }
}

pub fn emit_runtime_event(db: &Connection, kind: &str, domain: &str, detail: &str) {
    let ts = chrono::Utc::now().timestamp();
    let _ = db.execute(
        "INSERT INTO zero_events (kind, domain, detail, timestamp) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![kind, domain, detail, ts],
    );
}
pub struct RuntimeLock {
    path: PathBuf,
}

impl RuntimeLock {
    pub fn acquire(runtime: &Runtime) -> CoreResult<Self> {
        let path = runtime.locks.join("core.lock");
        // Try up to 3 times with short delays (handles bar polling collisions)
        for attempt in 0..3 {
            if path.exists() {
                if let Ok(content) = fs::read_to_string(&path) {
                    if let Ok(pid) = content.trim().parse::<u32>() {
                        let comm_path = PathBuf::from(format!("/proc/{}/comm", pid));
                        let is_core = fs::read_to_string(&comm_path)
                            .map(|c| c.trim() == "core")
                            .unwrap_or(false);
                        if is_core {
                            if attempt < 2 {
                                std::thread::sleep(std::time::Duration::from_millis(50));
                                continue;
                            }
                            return Err(crate::errors::CoreError::Runtime(format!(
                                "Another core process is running (pid {})",
                                pid
                            )));
                        }
                    }
                }
                // Stale lock — remove it
                fs::remove_file(&path).ok();
            }
            let pid = std::process::id();
            fs::write(&path, pid.to_string())?;
            return Ok(Self { path });
        }
        Err(crate::errors::CoreError::Runtime(
            "Could not acquire runtime lock".into(),
        ))
    }
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        fs::remove_file(&self.path).ok();
    }
}

/// INT-379. The JSON helpers and the one JSONL line builder.
#[cfg(test)]
mod int379_tests {
    use super::*;

    #[test]
    fn int379_json_text_escapes_quotes_backslashes_and_line_breaks() {
        let s = "a\"b\\c\nd";
        let j = json_text(s);
        assert_eq!(serde_json::from_str::<String>(&j).unwrap(), s);
        assert!(!j.contains('\n'));
    }

    #[test]
    fn int379_json_value_keeps_json_and_quotes_anything_else() {
        assert_eq!(json_value(r#"{"k":1}"#), r#"{"k":1}"#);
        assert_eq!(json_value("oops {"), "\"oops {\"");
        assert_eq!(json_value(""), "\"\"");
        assert_eq!(json_value("{\n  \"k\": 1\n}"), r#"{"k":1}"#);
    }

    #[test]
    fn int379_event_log_line_is_one_object_on_one_line() {
        let line = event_log_line("d\"x", "a\\b", "{\n\"k\":1}", 7);
        assert!(line.ends_with("}\n"));
        assert_eq!(line.matches('\n').count(), 1);
        let v: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(v["ts"], 7);
        assert_eq!(v["domain"], "d\"x");
        assert_eq!(v["action"], "a\\b");
        assert_eq!(v["payload"]["k"], 1);
    }

    #[test]
    fn int379_event_log_line_is_byte_identical_for_the_text_it_always_got() {
        let line = event_log_line(
            "deps",
            "graph",
            r#"{"actor":"core","result":"ok"}"#,
            1700000000,
        );
        assert_eq!(
            line,
            "{\"ts\":1700000000,\"domain\":\"deps\",\"action\":\"graph\",\"payload\":{\"actor\":\"core\",\"result\":\"ok\"}}\n"
        );
    }
}
