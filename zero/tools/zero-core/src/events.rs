//! INT-370: the one writer of the events table outside Core. NovaShell, zero-git,
//! zero-sandbox, zero-daemon and friday-chat cannot call Core, so each of them wrote the
//! table with its own INSERT; these functions are those inserts, one per shape.
//!
//! FOUR SHAPES, NOT ONE STATEMENT. The live events table got source_tool and correlation_id
//! by ALTER TABLE (INT-214) and no commit holds that ALTER, so the default of either column
//! there is not known from the repo. A writer that omits a column leaves that default; one
//! statement naming all six columns would change those rows (INT-167 P0b). Each caller keeps
//! the shape it wrote, with the same values:
//!   record                              domain, action, payload, timestamp
//!   record_with_source                  + source_tool             (correlation_id omitted)
//!   record_with_correlation             + source_tool, correlation_id
//!   record_with_correlation_sqlite_now  the same six, timestamp from SQLite's clock
//! Each returns rusqlite's own result, so a caller keeps its own error handling.
//! Core's writer is domains/events/bus.rs (INT-369); this crate imports neither Core nor Friday.

use rusqlite::{params, Connection, Result};

/// domain, action, payload and timestamp only: source_tool keeps the table default and
/// correlation_id stays NULL.
pub fn record(
    conn: &Connection,
    domain: &str,
    action: &str,
    payload: &str,
    ts: i64,
) -> Result<usize> {
    conn.execute(
        "INSERT INTO events (domain, action, payload, timestamp) VALUES (?1, ?2, ?3, ?4)",
        params![domain, action, payload, ts],
    )
}

/// The four columns and source_tool; correlation_id is not named, so it keeps the table
/// default (NULL on every schema in the repo).
pub fn record_with_source(
    conn: &Connection,
    domain: &str,
    action: &str,
    payload: &str,
    ts: i64,
    source_tool: &str,
) -> Result<usize> {
    conn.execute(
        "INSERT INTO events (domain, action, payload, timestamp, source_tool) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![domain, action, payload, ts, source_tool],
    )
}

/// All six columns, bound as given. An empty correlation_id is written as '' (not NULL).
pub fn record_with_correlation(
    conn: &Connection,
    domain: &str,
    action: &str,
    payload: &str,
    ts: i64,
    source_tool: &str,
    correlation_id: &str,
) -> Result<usize> {
    conn.execute(
        "INSERT INTO events (domain, action, payload, timestamp, source_tool, correlation_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![domain, action, payload, ts, source_tool, correlation_id],
    )
}

/// All six columns, with the timestamp taken by SQLite (`strftime('%s','now')`), as seven
/// NovaShell file commands have always written it. Kept apart so those rows do not change.
pub fn record_with_correlation_sqlite_now(
    conn: &Connection,
    domain: &str,
    action: &str,
    payload: &str,
    source_tool: &str,
    correlation_id: &str,
) -> Result<usize> {
    conn.execute(
        "INSERT INTO events (domain, action, payload, timestamp, source_tool, correlation_id) \
         VALUES (?1, ?2, ?3, strftime('%s','now'), ?4, ?5)",
        params![domain, action, payload, source_tool, correlation_id],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The events table as Core's runtime/mod.rs creates it.
    const SOURCE: &str = "CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, \
        domain TEXT NOT NULL, action TEXT NOT NULL, payload TEXT, timestamp INTEGER NOT NULL, \
        source_tool TEXT NOT NULL DEFAULT '', correlation_id TEXT)";
    /// The pre-INT-214 table with the two columns added by ALTER TABLE, no default.
    const ALTERED: &str = "CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, \
        domain TEXT NOT NULL, action TEXT NOT NULL, payload TEXT, timestamp INTEGER NOT NULL); \
        ALTER TABLE events ADD COLUMN source_tool TEXT; \
        ALTER TABLE events ADD COLUMN correlation_id TEXT";

    /// Every row as text: each column through quote(), so NULL and '' differ.
    fn rows(conn: &Connection) -> Vec<String> {
        let mut st = conn
            .prepare(
                "SELECT quote(domain) || ' ' || quote(action) || ' ' || quote(payload) || ' ' || \
                 typeof(timestamp) || ' ' || quote(source_tool) || ' ' || quote(correlation_id) \
                 FROM events ORDER BY id",
            )
            .unwrap();
        let r = st.query_map([], |r| r.get::<_, String>(0)).unwrap();
        r.map(|x| x.unwrap()).collect()
    }

    fn write_all(conn: &Connection) {
        record(conn, "system", "suspend", "logind", 5).unwrap();
        record_with_source(conn, "friday", "chat_message", "hi", 5, "friday-chat").unwrap();
        record_with_correlation(conn, "git", "commit", "{}", 5, "zero-git", "").unwrap();
        record_with_correlation_sqlite_now(conn, "shell", "file_read", "p", "nsh", "s:7").unwrap();
    }

    #[test]
    fn each_writer_names_only_its_columns_on_the_source_schema() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SOURCE).unwrap();
        write_all(&conn);
        assert_eq!(
            rows(&conn),
            vec![
                "'system' 'suspend' 'logind' integer '' NULL",
                "'friday' 'chat_message' 'hi' integer 'friday-chat' NULL",
                "'git' 'commit' '{}' integer 'zero-git' ''",
                "'shell' 'file_read' 'p' integer 'nsh' 's:7'",
            ]
        );
    }

    #[test]
    fn each_writer_leaves_the_altered_columns_to_the_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(ALTERED).unwrap();
        write_all(&conn);
        assert_eq!(
            rows(&conn),
            vec![
                "'system' 'suspend' 'logind' integer NULL NULL",
                "'friday' 'chat_message' 'hi' integer 'friday-chat' NULL",
                "'git' 'commit' '{}' integer 'zero-git' ''",
                "'shell' 'file_read' 'p' integer 'nsh' 's:7'",
            ]
        );
    }

    #[test]
    fn the_sqlite_clock_writer_takes_the_time_from_sqlite() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SOURCE).unwrap();
        let before: i64 = conn
            .query_row("SELECT CAST(strftime('%s','now') AS INTEGER)", [], |r| {
                r.get(0)
            })
            .unwrap();
        record_with_correlation_sqlite_now(&conn, "shell", "dir_created", "d", "nsh", "").unwrap();
        let (ts, after): (i64, i64) = conn
            .query_row(
                "SELECT timestamp, CAST(strftime('%s','now') AS INTEGER) FROM events",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(before <= ts && ts <= after, "{before} {ts} {after}");
    }

    #[test]
    fn a_missing_table_is_an_error_the_caller_sees() {
        let conn = Connection::open_in_memory().unwrap();
        let e = record(&conn, "system", "wake", "logind", 1).unwrap_err();
        assert!(e.to_string().contains("no such table: events"), "{e}");
    }
}
