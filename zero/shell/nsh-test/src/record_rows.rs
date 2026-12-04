//! INT-384: what one entered line leaves in the state database, read back after a real pty session.
//!
//! The contract is the one record.rs states: an entered line is saved ONCE in shell_history, as
//! typed; every SEGMENT of it opens one command_execution row and closes it, so a line of N
//! segments leaves N closed rows and nothing is left `started`.

/// One typed line and how many command_execution rows it must leave.
pub struct Typed {
    pub line: &'static str,
    pub segments: usize,
}

/// (id, command) of every shell_history row, oldest first.
pub type HistoryRow = (i64, String);
/// (typed_text, execution_state) of every command_execution row, oldest first.
pub type ExecRow = (String, String);

/// Judge the rows against what was typed. The session's own `exit` line is the last row of each
/// table and is not in `typed`.
pub fn judge(typed: &[Typed], history: &[HistoryRow], exec: &[ExecRow]) -> Result<(), String> {
    let hist: Vec<&str> = history.iter().map(|(_, c)| c.as_str()).collect();
    let mut want: Vec<&str> = typed.iter().map(|t| t.line).collect();
    want.push("exit");
    if hist != want {
        return Err(format!(
            "one entered line must be one shell_history row, as typed: wanted {:?} got {:?}",
            want, hist
        ));
    }
    let open: Vec<&ExecRow> = exec.iter().filter(|(_, s)| s == "started").collect();
    if !open.is_empty() {
        return Err(format!(
            "command_execution rows left open (state started): {:?}",
            open
        ));
    }
    let want_rows: usize = typed.iter().map(|t| t.segments).sum::<usize>() + 1;
    if exec.len() != want_rows {
        return Err(format!(
            "wanted {} closed command_execution rows (one per segment, plus exit) got {}: {:?}",
            want_rows,
            exec.len(),
            exec
        ));
    }
    Ok(())
}

pub fn read_rows(db: &str) -> Result<(Vec<HistoryRow>, Vec<ExecRow>), String> {
    let c = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("open {}: {}", db, e))?;
    let mut s = c
        .prepare("SELECT id, command FROM shell_history ORDER BY id")
        .map_err(|e| format!("shell_history: {}", e))?;
    let history = s
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("shell_history: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("shell_history: {}", e))?;
    let mut s = c
        .prepare("SELECT typed_text, execution_state FROM command_execution ORDER BY execution_id")
        .map_err(|e| format!("command_execution: {}", e))?;
    let exec = s
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("command_execution: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("command_execution: {}", e))?;
    Ok((history, exec))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(cmds: &[&str]) -> Vec<HistoryRow> {
        cmds.iter()
            .enumerate()
            .map(|(i, c)| (i as i64 + 1, c.to_string()))
            .collect()
    }
    fn e(rows: &[(&str, &str)]) -> Vec<ExecRow> {
        rows.iter()
            .map(|(t, s)| (t.to_string(), s.to_string()))
            .collect()
    }
    const T: &[Typed] = &[
        Typed {
            line: "echo a",
            segments: 1,
        },
        Typed {
            line: "echo b; echo c",
            segments: 2,
        },
    ];

    #[test]
    fn exact_rows_pass() {
        let hist = h(&["echo a", "echo b; echo c", "exit"]);
        let ex = e(&[
            ("echo a", "ok"),
            ("echo b", "ok"),
            ("echo c", "ok"),
            ("exit", "exit"),
        ]);
        assert!(judge(T, &hist, &ex).is_ok());
    }

    #[test]
    fn a_doubled_history_row_is_refused() {
        let hist = h(&["echo a", "echo a", "echo b; echo c", "exit"]);
        let ex = e(&[
            ("echo a", "ok"),
            ("echo b", "ok"),
            ("echo c", "ok"),
            ("exit", "exit"),
        ]);
        assert!(judge(T, &hist, &ex).is_err());
    }

    #[test]
    fn a_row_left_started_is_refused() {
        let hist = h(&["echo a", "echo b; echo c", "exit"]);
        let ex = e(&[
            ("echo a", "ok"),
            ("echo b", "ok"),
            ("echo c", "started"),
            ("exit", "exit"),
        ]);
        let err = judge(T, &hist, &ex).unwrap_err();
        assert!(err.contains("left open"), "{err}");
    }

    #[test]
    fn a_missing_segment_row_is_refused() {
        let hist = h(&["echo a", "echo b; echo c", "exit"]);
        let ex = e(&[("echo a", "ok"), ("echo b", "ok"), ("exit", "exit")]);
        assert!(judge(T, &hist, &ex).is_err());
    }
}
