#![allow(clippy::all)]
// NovaShell — state.db connection
use std::borrow::Cow;

use anyhow::{Context, Result};
use rusqlite::Connection;
use rustyline::{history::FileHistory, Editor, Helper};

pub struct StateDb {
    pub conn: Connection,
    pub core_root: String,
}

/// INT-299 G4 and G5: the health a caller gets comes from the one owner, never from the event
/// stream, so a newer event of another action can never become the health.
#[cfg(test)]
mod health_owner_tests {
    fn health_score_body() -> String {
        let src = include_str!("db.rs");
        let start = src
            .find(concat!("pub fn ", "health_score"))
            .expect("the health reader exists");
        let rest = &src[start..];
        let end = rest[1..]
            .find("pub fn ")
            .map(|i| i + 1)
            .unwrap_or(rest.len());
        rest[..end].to_string()
    }

    #[test]
    fn g5_health_score_does_not_read_the_event_stream() {
        let body = health_score_body();
        assert!(
            !body.contains(concat!("FROM ", "events")),
            "the health reader must not read events: any newer doctor event becomes the health"
        );
    }

    #[test]
    fn g4_health_score_asks_the_one_owner() {
        let body = health_score_body();
        assert!(
            body.contains("core_integration::health()"),
            "the health reader must ask core_integration::health()"
        );
    }
}

/// INT-191: the SQLite boundary for an execution id.
///
/// ⚠️ Saturates rather than panicking -- telemetry must never take the shell down -- but LOGS,
/// because a silent narrowing is a data mutation. Note i64::MAX is itself a valid integer, so
/// without the log a saturated value would be indistinguishable from a real one.
fn clamp_execution_id(id: u64) -> i64 {
    i64::try_from(id).unwrap_or_else(|_| {
        eprintln!("warning: execution_id {id} exceeds SQLite INTEGER range, saturating");
        i64::MAX
    })
}

/// INT-191: the lifecycle states of a command execution. Constants because callers would
/// otherwise write bare literals and recreate the drift problem at smaller scale, in a table
/// meant to be authoritative.
pub const EXEC_STARTED: &str = "started";
pub const EXEC_OK: &str = "ok";
pub const EXEC_ERROR: &str = "error";
pub const EXEC_EXIT: &str = "exit";
pub const EXEC_EMPTY: &str = "empty";
pub const EXEC_BLOCKED: &str = "blocked";
/// Finding 12: the command was suspended (Ctrl-Z) and is a stopped job, not a finished one.
pub const EXEC_STOPPED: &str = "stopped";

/// INT-191: the facts known when an execution BEGINS.
///
/// ⚠️ A named-field struct rather than loose parameters: `session_id`, `typed_text` and `cwd`
/// are all `&str`, so as positional arguments any two could be swapped with the compiler
/// silent -- and a swapped identity is precisely the defect class this table exists to end.
pub struct ExecutionStart<'a> {
    pub session_id: &'a str,
    pub execution_id: u64,
    pub typed_text: &'a str,
    pub cwd: &'a str,
    pub intent_id: Option<&'a str>,
    pub started_at: i64,
}

/// INT-191: the facts known only when an execution ENDS.
///
/// ⚠️ Separate from `ExecutionStart` because they have different OWNERS. postexec knows the
/// executed form; only the caller knows the final exit code, since the pipeline arms decide it
/// after `execute_with_context` returns. One `save_` method would hide that boundary.
pub struct ExecutionCompletion<'a> {
    pub session_id: &'a str,
    pub execution_id: u64,
    pub executed_text: Option<&'a str>,
    pub state: &'a str,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub finished_at: i64,
}

/// INT-371: the rows in shell_history that are a line the user entered.
///
/// TIMING: and SUGGEST: rows are bookkeeping that share the table, and the doctor probe row is a
/// writability test. None of them was typed, so up-arrow, `!!` and `!pattern` must not offer them.
pub(crate) const HISTORY_IS_A_COMMAND: &str = "command NOT LIKE 'TIMING:%' \
     AND command NOT LIKE 'SUGGEST:%' \
     AND command NOT IN ('__nsh_doctor_test__', '__fsh_doctor_test__')";

/// Finding 10: a `!!` or `!pattern` row is stored as typed. It names another row rather than a
/// command, so the readers that answer `!!`, `!pattern` and up-arrow skip it: following it would
/// hand back a reference, not something to run.
const NOT_A_HISTORY_REFERENCE: &str = "command NOT LIKE '!%'";

// INT-315: secret values become *** before a command_execution row is written.
// The rest of the command stays byte-identical. Finding 9: the same function now
// guards shell_history (and so its audit copy), the failure memory and the
// snapshots, at write time, and redact_recorded_rows applies it once to rows
// written before that.
//
// Shapes, and only these:
// - a long flag in `--name value` or `--name=value` form, when a whole name
//   segment is token, password, passwd, secret, key, auth, apikey, or pat.
//   Segments split on '-', '_' and '.'. Short flags such as -p are not secrets.
// - URL userinfo: scheme://user:pass@ becomes scheme://***@
// - an Authorization header: "Authorization: scheme value" keeps the scheme,
//   and a bare "Authorization: value" redacts that single value
// - an env assignment whose name has one of those same whole segments:
//   NAME=value becomes NAME=***
// - nsh's `let NAME = value` with such a name: the value becomes *** (finding 9)
pub(crate) fn redact_secrets(input: &str) -> Cow<'_, str> {
    let mut rewritten: Option<String> = None;
    let mut copied = 0;
    let mut i = 0;
    while i < input.len() {
        if let Some(hit) = secret_at(input, i) {
            if hit.start >= i
                && hit.end > hit.start
                && hit.end <= input.len()
                && input.is_char_boundary(hit.start)
                && input.is_char_boundary(hit.end)
            {
                let buf = rewritten.get_or_insert_with(|| String::with_capacity(input.len()));
                buf.push_str(&input[copied..hit.start]);
                buf.push_str("***");
                copied = hit.end;
                i = hit.end;
                continue;
            }
        }
        i += utf8_len_at(input, i);
    }
    match rewritten {
        Some(mut buf) => {
            buf.push_str(&input[copied..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(input),
    }
}

/// Finding 9: true when a secret-shaped value in `input` is already `***`, which is what
/// redact_secrets leaves. A stored line like that cannot be run again as it was typed, so `!!`,
/// `!pattern` and `last_command retry` refuse it instead of running `***` as the value.
pub(crate) fn holds_redacted_secret(input: &str) -> bool {
    let mut i = 0;
    while i < input.len() {
        if let Some(hit) = secret_at(input, i) {
            if hit.end <= input.len()
                && input.is_char_boundary(hit.start)
                && input.is_char_boundary(hit.end)
                && &input[hit.start..hit.end] == "***"
            {
                return true;
            }
        }
        i += utf8_len_at(input, i);
    }
    false
}

struct SecretSpan {
    start: usize,
    end: usize,
}

fn secret_at(input: &str, i: usize) -> Option<SecretSpan> {
    authorization_at(input, i)
        .or_else(|| long_flag_at(input, i))
        .or_else(|| env_assignment_at(input, i))
        .or_else(|| let_assignment_at(input, i))
        .or_else(|| url_userinfo_at(input, i))
        .or_else(|| header_secret_at(input, i))
        .or_else(|| token_prefix_at(input, i))
}

/// A header whose name has a secret segment, then a value. Bearer, Basic and Token
/// stay, the same way authorization_at keeps a scheme word.
fn header_secret_at(input: &str, i: usize) -> Option<SecretSpan> {
    if !at_boundary(input, i, is_name_byte) {
        return None;
    }
    let bytes = input.as_bytes();
    if i >= bytes.len() || !bytes[i].is_ascii_alphabetic() {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len()
        && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b'_')
    {
        j += 1;
    }
    if j == i || j >= bytes.len() || bytes[j] != b':' {
        return None;
    }
    let name = &input[i..j];
    // An HTTP header name has a hyphen. A bare word such as key or token is not one.
    if !name.contains('-') || !name_has_secret_segment(name) {
        return None;
    }
    let first_at = skip_ascii_ws(input, j + 1);
    let first = read_value(input, first_at)?;
    if bytes.get(first_at).copied() == Some(b'\'') || bytes.get(first_at).copied() == Some(b'"') {
        return Some(first);
    }
    let scheme = &input[first.start..first.end];
    let keeps_scheme = scheme.eq_ignore_ascii_case("bearer")
        || scheme.eq_ignore_ascii_case("basic")
        || scheme.eq_ignore_ascii_case("token");
    if keeps_scheme {
        let second_at = skip_ascii_ws(input, first.end);
        if let Some(second) = read_value(input, second_at) {
            return Some(second);
        }
    }
    Some(first)
}

fn is_token_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
}

/// A whole word that starts with a known token prefix, 20 characters or more.
/// AKIA is the same rule: 16 capitals or digits after the four letters.
fn token_prefix_at(input: &str, i: usize) -> Option<SecretSpan> {
    if !at_boundary(input, i, is_token_word_byte) {
        return None;
    }
    let bytes = input.as_bytes();
    if i >= bytes.len() {
        return None;
    }
    let mut end = i;
    while end < bytes.len() && is_token_word_byte(bytes[end]) {
        end += 1;
    }
    if end - i < 20 {
        return None;
    }
    let word = &input[i..end];
    const PREFIXES: &[&str] = &[
        "github_pat_",
        "sk_live_",
        "sk-live-",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
    ];
    if PREFIXES.iter().any(|prefix| word.starts_with(prefix)) {
        return Some(SecretSpan { start: i, end });
    }
    if let Some(rest) = word.strip_prefix("AKIA") {
        if rest.len() >= 16
            && rest
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return Some(SecretSpan { start: i, end });
        }
    }
    None
}

/// Finding 9: `let NAME = value` is nsh's spaced assignment, which env_assignment_at cannot see
/// because the `=` is not next to the name.
fn let_assignment_at(input: &str, i: usize) -> Option<SecretSpan> {
    if !at_boundary(input, i, is_name_byte) {
        return None;
    }
    let rest = &input[i..];
    if !rest.starts_with("let") {
        return None;
    }
    let bytes = input.as_bytes();
    let name_at = skip_ascii_ws(input, i + 3);
    if name_at == i + 3 || name_at >= bytes.len() {
        return None;
    }
    let mut j = name_at;
    while j < bytes.len() && is_name_byte(bytes[j]) {
        j += 1;
    }
    if j == name_at || !name_has_secret_segment(&input[name_at..j]) {
        return None;
    }
    let eq_at = skip_ascii_ws(input, j);
    if eq_at >= bytes.len() || bytes[eq_at] != b'=' {
        return None;
    }
    read_value(input, skip_ascii_ws(input, eq_at + 1))
}

fn authorization_at(input: &str, i: usize) -> Option<SecretSpan> {
    if !at_boundary(input, i, |c| c.is_ascii_alphanumeric() || c == b'_') {
        return None;
    }
    const NAME: &str = "authorization";
    // INT-373 G4: a stored line can hold a multi-byte character inside the next 13 bytes (the
    // laptop had a U+2500 dash at bytes 11..14). Those bytes cannot spell the ASCII name, so a
    // non-boundary end is no match, and the compare is on bytes so nothing is sliced mid-char.
    let end = i + NAME.len();
    if end >= input.len() || !input.is_char_boundary(end) {
        return None;
    }
    let bytes = input.as_bytes();
    if !bytes[i..end].eq_ignore_ascii_case(NAME.as_bytes()) {
        return None;
    }
    if bytes[end] != b':' {
        return None;
    }
    let first_at = skip_ascii_ws(input, i + NAME.len() + 1);
    let first = read_value(input, first_at)?;
    // A quoted token is the whole value. An unquoted scheme keeps a second token.
    if input.as_bytes()[first_at] == b'\'' || input.as_bytes()[first_at] == b'"' {
        return Some(first);
    }
    let second_at = skip_ascii_ws(input, first.end);
    if let Some(second) = read_value(input, second_at) {
        return Some(second);
    }
    Some(first)
}

fn long_flag_at(input: &str, i: usize) -> Option<SecretSpan> {
    if !at_boundary(input, i, is_name_byte) {
        return None;
    }
    let bytes = input.as_bytes();
    if i + 2 > bytes.len() || bytes[i] != b'-' || bytes[i + 1] != b'-' {
        return None;
    }
    let mut j = i + 2;
    while j < bytes.len() && is_name_byte(bytes[j]) {
        j += 1;
    }
    if j == i + 2 || !name_has_secret_segment(&input[i + 2..j]) {
        return None;
    }
    let value_at = if j < bytes.len() && bytes[j] == b'=' {
        j + 1
    } else if j < bytes.len() && bytes[j].is_ascii_whitespace() {
        skip_ascii_ws(input, j)
    } else {
        return None;
    };
    read_value(input, value_at)
}

fn env_assignment_at(input: &str, i: usize) -> Option<SecretSpan> {
    if !at_boundary(input, i, is_name_byte) {
        return None;
    }
    let bytes = input.as_bytes();
    if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() && is_name_byte(bytes[j]) {
        j += 1;
    }
    if j >= bytes.len() || bytes[j] != b'=' {
        return None;
    }
    if !name_has_secret_segment(&input[i..j]) {
        return None;
    }
    read_value(input, j + 1)
}

fn url_userinfo_at(input: &str, i: usize) -> Option<SecretSpan> {
    if !at_boundary(input, i, |c| {
        c.is_ascii_alphanumeric() || c == b'+' || c == b'-' || c == b'.'
    }) {
        return None;
    }
    let bytes = input.as_bytes();
    if i >= bytes.len() || !bytes[i].is_ascii_alphabetic() {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len()
        && (bytes[j].is_ascii_alphanumeric()
            || bytes[j] == b'+'
            || bytes[j] == b'-'
            || bytes[j] == b'.')
    {
        j += 1;
    }
    if !input[j..].starts_with("://") {
        return None;
    }
    let start = j + 3;
    let mut k = start;
    let mut saw_colon = false;
    while k < bytes.len() {
        let c = bytes[k];
        if c == b'@' {
            if saw_colon && k > start {
                return Some(SecretSpan { start, end: k });
            }
            return None;
        }
        if c == b'/' || c == b'?' || c == b'#' || c.is_ascii_whitespace() || c == b'\'' || c == b'"'
        {
            return None;
        }
        if !c.is_ascii() {
            return None;
        }
        if c == b':' {
            saw_colon = true;
        }
        k += 1;
    }
    None
}

fn read_value(input: &str, i: usize) -> Option<SecretSpan> {
    let bytes = input.as_bytes();
    if i >= bytes.len() || bytes[i].is_ascii_whitespace() {
        return None;
    }
    if bytes[i] == b'\'' || bytes[i] == b'"' {
        let quote = bytes[i];
        let start = i + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end] != quote {
            end += 1;
        }
        if end == start {
            return None;
        }
        return Some(SecretSpan { start, end });
    }
    let mut end = i;
    while end < bytes.len() {
        let c = bytes[end];
        if c.is_ascii_whitespace() || c == b'\'' || c == b'"' {
            break;
        }
        if input.is_char_boundary(end) {
            end += input[end..]
                .chars()
                .next()
                .map(|ch| ch.len_utf8())
                .unwrap_or(1);
        } else {
            end += 1;
        }
    }
    if end == i {
        None
    } else {
        Some(SecretSpan { start: i, end })
    }
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b'.'
}

/// Finding 9: does this variable name mark its value as a secret? The same rule the
/// assignment shapes above use.
pub(crate) fn is_secret_name(name: &str) -> bool {
    name_has_secret_segment(name)
}

/// A secret word matches only as a whole segment. `api-key` and `API_KEY`
/// match on `key`; `author`, `monkey`, `keyboard` and `keep` do not.
fn name_has_secret_segment(name: &str) -> bool {
    const SEGMENTS: &[&str] = &[
        "token", "password", "passwd", "secret", "key", "auth", "apikey", "pat",
    ];
    name.split(|c| c == '-' || c == '_' || c == '.')
        .filter(|segment| !segment.is_empty())
        .any(|segment| {
            SEGMENTS
                .iter()
                .any(|secret| segment.eq_ignore_ascii_case(secret))
        })
}

fn at_boundary(input: &str, i: usize, continues: impl Fn(u8) -> bool) -> bool {
    match i.checked_sub(1).map(|p| input.as_bytes()[p]) {
        None => true,
        Some(c) => !continues(c),
    }
}

fn skip_ascii_ws(input: &str, mut i: usize) -> usize {
    let bytes = input.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn utf8_len_at(input: &str, i: usize) -> usize {
    input[i..]
        .chars()
        .next()
        .map(|ch| ch.len_utf8())
        .unwrap_or(1)
}

/// Findings 6, 8, 9 and 23: the shell_state key that marks the one-time repair as done. Its
/// value is what the repair changed, so a person can read it afterwards.
pub(crate) const RECORDED_ROWS_REPAIR_KEY: &str = "recorded_rows_repair_v1";

/// The second repair: the same columns, for the header and token-prefix shapes.
pub(crate) const RECORDED_ROWS_REPAIR_V2: &str = "recorded_rows_repair_v2";

/// The audit table's update guard, recreated byte for byte after the repair lifts it.
const AUDIT_NO_UPDATE_TRIGGER: &str = "CREATE TRIGGER IF NOT EXISTS trg_audit_no_update
            BEFORE UPDATE ON shell_history_audit
            BEGIN
                SELECT RAISE(ABORT, 'shell_history_audit is immutable: updates not permitted');
            END;";

/// What repair_recorded_rows changed. Every count is rows.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct RepairCounts {
    /// Finding 9: shell_history lines whose secret values became ***.
    pub history_redacted: usize,
    /// Finding 9: the same, in shell_history_audit.
    pub audit_redacted: usize,
    /// Finding 9: command_execution typed or executed text.
    pub executions_redacted: usize,
    /// Finding 9: shell_state failure memory, errors and captured output.
    pub state_redacted: usize,
    /// Finding 9: command_snapshots.command.
    pub snapshots_redacted: usize,
    /// Finding 9: nsh_sessions command lists and secret-named env values.
    pub sessions_redacted: usize,
    /// Finding 23: TIMING: rows removed from shell_history.
    pub timing_deleted: usize,
    /// Finding 8: the copy a `?` line wrote of its translation, removed from shell_history.
    pub nl_copies_deleted: usize,
    /// Finding 6: reload and exec rows left started, closed as exit.
    pub exec_rows_closed: usize,
}

impl RepairCounts {
    fn summary(&self) -> String {
        format!(
            "history_redacted={} audit_redacted={} executions_redacted={} state_redacted={} \
             snapshots_redacted={} sessions_redacted={} timing_deleted={} nl_copies_deleted={} \
             exec_rows_closed={}",
            self.history_redacted,
            self.audit_redacted,
            self.executions_redacted,
            self.state_redacted,
            self.snapshots_redacted,
            self.sessions_redacted,
            self.timing_deleted,
            self.nl_copies_deleted,
            self.exec_rows_closed
        )
    }
}

/// A cheap SQL pre-filter for text that could hold a shape redact_secrets knows. Rows it lets
/// through are then judged by redact_secrets itself; a row it skips holds none of the shapes.
const MAY_HOLD_SECRET: &str = "(COL LIKE '%=%' OR COL LIKE '%--%' OR COL LIKE '%://%@%' \
     OR COL LIKE '%authorization%' OR COL LIKE '%let %' OR COL LIKE '%:%' \
     OR COL LIKE '%ghp_%' OR COL LIKE '%gho_%' OR COL LIKE '%ghs_%' OR COL LIKE '%ghu_%' \
     OR COL LIKE '%github_pat_%' OR COL LIKE '%glpat-%' OR COL LIKE '%xoxb-%' \
     OR COL LIKE '%xoxp-%' OR COL LIKE '%sk_live_%' OR COL LIKE '%sk-live-%' \
     OR COL LIKE '%AKIA%')";

fn may_hold_secret(col: &str) -> String {
    MAY_HOLD_SECRET.replace("COL", col)
}

/// Redact one text column of one table in place, by rowid. Returns the rows changed.
fn redact_column(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    col: &str,
    extra_where: &str,
) -> rusqlite::Result<usize> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(&format!(
            "SELECT rowid, {col} FROM {table} WHERE {col} IS NOT NULL AND {} {extra_where}",
            may_hold_secret(col)
        ))?;
        let mapped = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        mapped.filter_map(|r| r.ok()).collect()
    };
    let mut changed = 0;
    for (rowid, text) in rows {
        // An already redacted value comes back Owned but equal; it is not a change.
        let redacted = redact_secrets(&text);
        if redacted != text.as_str() {
            changed += tx.execute(
                &format!("UPDATE {table} SET {col} = ?1 WHERE rowid = ?2"),
                rusqlite::params![redacted, rowid],
            )?;
        }
    }
    Ok(changed)
}

fn table_exists(tx: &rusqlite::Transaction<'_>, table: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

/// Findings 6, 8, 9 and 23: repair rows written before the recording contract, once.
///
/// - Finding 9: every stored copy of a command line, and the failure memory, error and output
///   captures, get the redaction new rows get at write time. That includes shell_history_audit:
///   its update guard is dropped and recreated byte for byte inside the same transaction, so the
///   only update the audit table ever accepts is this one, and its rules are unchanged after.
///   Audit rows are redacted, never deleted.
/// - Finding 23: TIMING: rows leave shell_history. The audit trigger never copied them.
/// - Finding 8: a `?` line's second row (its translation, written with no cwd right after the
///   `?` row) leaves shell_history. Its audit copy stays, as the audit's record of what ran.
/// - Finding 6: a reload or exec row still in state started is closed as exit: the process was
///   replaced, which is what the shell now records before it replaces itself.
///
/// Returns None when the repair had already run.
pub(crate) fn repair_recorded_rows(conn: &Connection) -> rusqlite::Result<Option<RepairCounts>> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let done: i64 = tx.query_row(
        "SELECT COUNT(*) FROM shell_state WHERE key = ?1",
        [RECORDED_ROWS_REPAIR_KEY],
        |r| r.get(0),
    )?;
    if done > 0 {
        return Ok(None);
    }
    let mut counts = RepairCounts {
        history_redacted: redact_column(&tx, "shell_history", "command", "")?,
        ..RepairCounts::default()
    };

    tx.execute_batch("DROP TRIGGER IF EXISTS trg_audit_no_update;")?;
    counts.audit_redacted = redact_column(&tx, "shell_history_audit", "command", "")?;
    tx.execute_batch(AUDIT_NO_UPDATE_TRIGGER)?;

    counts.executions_redacted = redact_column(&tx, "command_execution", "typed_text", "")?
        + redact_column(&tx, "command_execution", "executed_text", "")?;
    counts.state_redacted = redact_column(
        &tx,
        "shell_state",
        "value",
        "AND (key IN ('last_failed_command', 'last_error', 'last_output', 'last_stderr') \
             OR key LIKE 'failure_log_%' OR key LIKE 'error_log_%')",
    )?;
    counts.snapshots_redacted = redact_column(&tx, "command_snapshots", "command", "")?;
    if table_exists(&tx, "nsh_sessions")? {
        counts.sessions_redacted = redact_sessions(&tx)?;
    }

    counts.timing_deleted = tx.execute(
        "DELETE FROM shell_history WHERE command LIKE 'TIMING:%'",
        [],
    )?;
    counts.nl_copies_deleted = tx.execute(
        "DELETE FROM shell_history
          WHERE cwd IS NULL
            AND command NOT LIKE '?%'
            AND (SELECT p.command FROM shell_history p
                  WHERE p.id < shell_history.id ORDER BY p.id DESC LIMIT 1) LIKE '?%'",
        [],
    )?;
    counts.exec_rows_closed = tx.execute(
        "UPDATE command_execution SET execution_state = ?1
          WHERE execution_state = 'started'
            AND (typed_text = 'reload' OR typed_text LIKE 'reload %' OR typed_text LIKE 'exec %')",
        [EXEC_EXIT],
    )?;

    tx.execute(
        "INSERT INTO shell_state (key, value) VALUES (?1, ?2)",
        rusqlite::params![RECORDED_ROWS_REPAIR_KEY, counts.summary()],
    )?;
    tx.commit()?;
    Ok(Some(counts))
}

/// The header and token-prefix shapes, applied once to rows v1 already covered.
/// The audit update guard is dropped and recreated in the same transaction.
/// Audit rows are redacted, never deleted. None once the key is set.
pub(crate) fn repair_recorded_rows_v2(conn: &Connection) -> rusqlite::Result<Option<RepairCounts>> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let done: i64 = tx.query_row(
        "SELECT COUNT(*) FROM shell_state WHERE key = ?1",
        [RECORDED_ROWS_REPAIR_V2],
        |r| r.get(0),
    )?;
    if done > 0 {
        return Ok(None);
    }
    let mut counts = RepairCounts {
        history_redacted: redact_column(&tx, "shell_history", "command", "")?,
        ..RepairCounts::default()
    };
    tx.execute_batch("DROP TRIGGER IF EXISTS trg_audit_no_update;")?;
    counts.audit_redacted = redact_column(&tx, "shell_history_audit", "command", "")?;
    tx.execute_batch(AUDIT_NO_UPDATE_TRIGGER)?;
    counts.executions_redacted = redact_column(&tx, "command_execution", "typed_text", "")?
        + redact_column(&tx, "command_execution", "executed_text", "")?;
    counts.state_redacted = redact_column(&tx, "shell_state", "value", "")?;
    counts.snapshots_redacted = redact_column(&tx, "command_snapshots", "command", "")?;
    if table_exists(&tx, "nsh_sessions")? {
        counts.sessions_redacted = redact_sessions(&tx)?;
    }
    tx.execute(
        "INSERT INTO shell_state (key, value) VALUES (?1, ?2)",
        rusqlite::params![RECORDED_ROWS_REPAIR_V2, counts.summary()],
    )?;
    tx.commit()?;
    Ok(Some(counts))
}

/// Finding 9: nsh_sessions keeps a JSON list of recent commands and a JSON map of env values.
fn redact_sessions(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<usize> {
    let rows: Vec<(i64, Option<String>, Option<String>)> = {
        let mut stmt = tx.prepare("SELECT rowid, commands, env_vars FROM nsh_sessions")?;
        let mapped = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        mapped.filter_map(|r| r.ok()).collect()
    };
    let mut changed = 0;
    for (rowid, commands, env_vars) in rows {
        let new_commands = commands.as_deref().and_then(|c| {
            let list: Vec<String> = serde_json::from_str(c).ok()?;
            let redacted: Vec<String> = list
                .iter()
                .map(|line| redact_secrets(line).into_owned())
                .collect();
            (redacted != list).then(|| serde_json::to_string(&redacted).ok())?
        });
        let new_env = env_vars.as_deref().and_then(|e| {
            let map: std::collections::BTreeMap<String, String> = serde_json::from_str(e).ok()?;
            let redacted: std::collections::BTreeMap<String, String> = map
                .iter()
                .map(|(k, v)| {
                    let v = if is_secret_name(k) {
                        "***".to_string()
                    } else {
                        v.clone()
                    };
                    (k.clone(), v)
                })
                .collect();
            (redacted != map).then(|| serde_json::to_string(&redacted).ok())?
        });
        if new_commands.is_some() || new_env.is_some() {
            changed += tx.execute(
                "UPDATE nsh_sessions SET commands = COALESCE(?1, commands),
                        env_vars = COALESCE(?2, env_vars) WHERE rowid = ?3",
                rusqlite::params![new_commands, new_env, rowid],
            )?;
        }
    }
    Ok(changed)
}

impl StateDb {
    pub fn open() -> Result<Self> {
        // INT-061: derive both core_root and the db path from the single path
        // authority (paths.rs), not local format!/join. core_root is retained --
        // it is stored on StateDb and exposed via core_root() for git ops etc.
        let core_root = zero_core::paths::core_root_string();
        let db_path = zero_core::paths::state_db();

        // Self-heal: ensure the runtime dir exists so a fresh environment (VM,
        // recovery shell, new machine) can create state.db instead of fsh dying
        // at startup. SQLite creates the .db file itself; it cannot create the dir.
        // The CREATE TABLE IF NOT EXISTS schema below then initialises a fresh db.
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let conn = Connection::open(&db_path)
            .with_context(|| format!("Cannot open state.db at {:?}", db_path))?;
        Self::init(conn, core_root)
    }

    /// F-0097: the temporary database a session runs on when state.db cannot be used. Same
    /// schema through the same init, so nothing downstream can tell the two apart; only the
    /// caller knows it fell back, and says so.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("Cannot open an in-memory database")?;
        Self::init(conn, zero_core::paths::core_root_string())
    }

    /// Everything that makes a connection a state.db: the checkpoint, the schema and the
    /// migrations. Split from open() so the file and the temporary database share one owner.
    fn init(conn: Connection, core_root: String) -> Result<Self> {
        // INT-249b put a checkpoint here so morning-after-suspend does not hit
        // SQLITE_READONLY from accumulated WAL frames. That reason still holds. What
        // changed is WHICH checkpoint, and it depends on which door opened the database.
        //
        // TRUNCATE takes an EXCLUSIVE lock to shrink the file. An interactive shell is one
        // process per terminal and can afford that. A -c invocation is short-lived, and
        // scripts, hooks and the test suite spawn them in tight loops -- each one asking
        // for an exclusive checkpoint, none alive long enough to be a stable reader. That
        // is the contention save_history_entry already retries around, three times, with a
        // comment naming boot-time checkpointing as the cause.
        //
        // ⚠️ THIS IS NOT A PERFORMANCE FIX AND THE MEASUREMENT SAYS SO. nsh -c true is 12ms
        // before and after; a checkpoint on a 276MB database costs 2ms. Measured 2026-09-02:
        // PASSIVE on a grown WAL reported log 96, checkpointed 96, busy 0 -- it drains every
        // frame exactly as TRUNCATE does. The only difference is the file size: PASSIVE left
        // 396k allocated for reuse, TRUNCATE shrank it to 62k.
        //
        // So both drain. One needs an exclusive lock and one does not, and the hot path takes
        // the one that does not.
        let checkpoint = if crate::IS_DASH_C.load(std::sync::atomic::Ordering::SeqCst) {
            "PRAGMA wal_checkpoint(PASSIVE)"
        } else {
            "PRAGMA wal_checkpoint(TRUNCATE)"
        };
        let _ = conn.execute_batch(checkpoint);

        // INT-104: command_snapshots -- destructive-command audit ledger (INT-322 Phase 4).
        // Split out of shell_snapshots: distinct purpose (pre-destructive command context),
        // its own authoritative schema. No ALTER-patching of shell_snapshots (fresh-db safe).
        let _ = conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS command_snapshots (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                name      TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                health    INTEGER,
                command   TEXT,
                git_hash  TEXT,
                cwd       TEXT,
                intent_id TEXT
            );",
        );

        // Ensure shell tables exist
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS shell_history (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                command   TEXT NOT NULL,
                timestamp INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS shell_aliases (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                name      TEXT NOT NULL UNIQUE,
                command   TEXT NOT NULL,
                created   INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS shell_state (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            -- INT-262: shell_persist lives HERE, beside its siblings, because runtime_init opens
            -- this database for BOTH doors. It used to be created only by the REPL's startup
            -- restore, so nsh -c had no table and persist reported success into nothing.
            CREATE TABLE IF NOT EXISTS shell_persist (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            -- load_history asks for the newest 10000 rows ordered by timestamp, at EVERY
            -- interactive start. Without this the plan is SCAN shell_history + USE TEMP B-TREE
            -- FOR ORDER BY: a full scan of 187,630 rows and a sort, to return the newest 5%.
            --
            -- MEASURED 2026-09-02: 277ms without, 0.79ms with. That was 255ms of a 400ms
            -- startup -- the single largest cost between launching a terminal and getting a
            -- prompt, and larger than everything runtime_init does put together.
            --
            -- ⚠️ IT IS IN THE SCHEMA BECAUSE IT HAD BEEN FIXED BEFORE AND CAME BACK. An index
            -- applied by hand to state.db is a fact about one machine and survives only until
            -- something rebuilds the table. This file created NO indexes at all, so nothing in
            -- the code that builds the database knew the index was supposed to exist.
            CREATE INDEX IF NOT EXISTS idx_shell_history_timestamp
                ON shell_history(timestamp DESC);",
        )?;

        // INT-101: enrich shell_history AFTER its CREATE above, so a FRESH db
        // already has the table -- ALTERs succeed (no "no column named cwd"
        // warning on first run) and no-op on existing dbs. (INT-250 columns.)
        let _ = conn.execute_batch("ALTER TABLE shell_history ADD COLUMN cwd TEXT");
        let _ = conn.execute_batch("ALTER TABLE shell_history ADD COLUMN exit_code INTEGER");
        let _ = conn.execute_batch("ALTER TABLE shell_history ADD COLUMN duration_ms INTEGER");
        let _ = conn.execute_batch("ALTER TABLE shell_history ADD COLUMN intent_id TEXT");
        // INT-191: the command lifecycle table. `shell_history` carries THREE concepts at once --
        // submission ("the user entered this"), execution ("the producer ran this"), and enrichment
        // ("attach exit/duration to the thing we tracked") -- and the enrichment lands on the wrong
        // one: measured 2026-07-26, the table says `c` exited 0 in 96ms when the process that ran
        // was `clear`. 50,293 rows carry completion metadata and at least 15,957 of them are bare
        // alias names, which is a floor rather than the rate.
        //
        // This table is born correct instead of being repaired. The key is the PAIR: `execution_id`
        // restarts at 1 in every shell process, so alone it is not an identity -- two sessions would
        // both claim 1, 2, 3. `session_id` supplies the process boundary.
        //
        // ⚠️ NULLABLE ON PURPOSE. `executed_text` is null when the command never reached expansion
        // (blocked by the safety guard). `exit_code` is null when the lifecycle had no process exit.
        // `finished_at` is null while running -- and a row left in state `started` is EVIDENCE that
        // the shell died mid-command, not a gap to be filled in later.
        //
        // No trigger. INT-134's trigger suits immutable auditing of an existing write stream; here
        // the point is the opposite -- define the lifecycle owner and let storage follow it.
        let _ = conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS command_execution (
                session_id      TEXT    NOT NULL,
                execution_id    INTEGER NOT NULL,
                typed_text      TEXT    NOT NULL,
                executed_text   TEXT,
                execution_state TEXT    NOT NULL,
                exit_code       INTEGER,
                duration_ms     INTEGER,
                started_at      INTEGER NOT NULL,
                finished_at     INTEGER,
                cwd             TEXT,
                intent_id       TEXT,
                PRIMARY KEY (session_id, execution_id)
            );",
        );
        // INT-134: immutable command audit log. A separate append-only table
        // captures every REAL command (internal SUGGEST:/TIMING:/doctor-test rows
        // excluded). Auto-populated by an AFTER INSERT trigger on shell_history, so
        // capture rides on the existing insert -- no write-path change, can't drift.
        // UPDATE/DELETE on the audit table are blocked by triggers -> true immutability,
        // demonstrable (try to delete an audit row -> SQLite ABORTs).
        let _ = conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS shell_history_audit (
                audit_id   INTEGER PRIMARY KEY AUTOINCREMENT,
                command    TEXT NOT NULL,
                timestamp  INTEGER NOT NULL,
                cwd        TEXT,
                intent_id  TEXT,
                audited_at INTEGER NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS trg_audit_capture
            AFTER INSERT ON shell_history
            WHEN NEW.command NOT LIKE 'SUGGEST:%'
                 AND NEW.command NOT LIKE 'TIMING:%'
                 AND NEW.command <> '__fsh_doctor_test__'
            BEGIN
                INSERT INTO shell_history_audit (command, timestamp, cwd, intent_id, audited_at)
                VALUES (NEW.command, NEW.timestamp, NEW.cwd, NEW.intent_id, strftime('%s','now'));
            END;
            CREATE TRIGGER IF NOT EXISTS trg_audit_no_update
            BEFORE UPDATE ON shell_history_audit
            BEGIN
                SELECT RAISE(ABORT, 'shell_history_audit is immutable: updates not permitted');
            END;
            CREATE TRIGGER IF NOT EXISTS trg_audit_no_delete
            BEFORE DELETE ON shell_history_audit
            BEGIN
                SELECT RAISE(ABORT, 'shell_history_audit is immutable: deletes not permitted');
            END;",
        );
        // INT-322 Phase 2: command failures table for Friday learning
        let _ = conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS command_failures (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                command   TEXT NOT NULL,
                exit_code INTEGER NOT NULL,
                cwd       TEXT,
                timestamp INTEGER NOT NULL
            );",
        );
        // Finding 23: the usual time of a command is read from command_execution now. This
        // partial index holds only the slow runs that query asks for, newest first.
        let _ = conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_command_execution_slow
                 ON command_execution (started_at DESC, execution_id DESC)
              WHERE duration_ms > 500;",
        );
        // Findings 6, 8, 9 and 23: rows written before the fix, repaired once. A failure leaves
        // the database as it was (one transaction) and is tried again on the next open.
        if let Err(e) = repair_recorded_rows(&conn) {
            crate::observe::emit(crate::observe::Event {
                level: crate::observe::Level::Debug,
                target: crate::observe::Target::Boot,
                message: "recorded rows repair not applied",
                fields: &[("error", e.to_string())],
            });
        }
        if let Err(e) = repair_recorded_rows_v2(&conn) {
            crate::observe::emit(crate::observe::Event {
                level: crate::observe::Level::Debug,
                target: crate::observe::Target::Boot,
                message: "recorded rows repair v2 not applied",
                fields: &[("error", e.to_string())],
            });
        }

        Ok(Self { conn, core_root })
    }

    pub fn core_root(&self) -> String {
        self.core_root.clone()
    }

    pub fn load_history<H: Helper>(&self, rl: &mut Editor<H, FileHistory>) {
        if let Ok(mut stmt) = self.conn.prepare(&format!(
            "SELECT command FROM shell_history WHERE {HISTORY_IS_A_COMMAND} \
                 AND {NOT_A_HISTORY_REFERENCE} \
                 ORDER BY timestamp DESC, id DESC LIMIT 10000"
        )) {
            let history: Vec<String> = stmt
                .query_map([], |r| r.get(0))
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            crate::mark("history: query returned");
            // Add in reverse so most recent is at top
            for cmd in history.iter().rev() {
                let _ = rl.add_history_entry(cmd.as_str());
            }
        }
    }

    pub fn add_alias(&self, name: &str, command: &str) -> bool {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        self.conn
            .execute(
                "INSERT OR REPLACE INTO shell_aliases (name, command, created) VALUES (?1, ?2, ?3)",
                rusqlite::params![name, command, ts],
            )
            .is_ok()
    }

    pub fn remove_alias(&self, name: &str) -> bool {
        self.conn
            .execute(
                "DELETE FROM shell_aliases WHERE name = ?1",
                rusqlite::params![name],
            )
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn get_alias(&self, name: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT command FROM shell_aliases WHERE name = ?1",
                rusqlite::params![name],
                |r| r.get(0),
            )
            .ok()
    }

    // INT-192: a failed read is UNKNOWN, not zero aliases. The prune loop in
    // config.rs reconciles against this list, so an empty vec on error reads as
    // "nothing worth keeping" -- the collapse that pruned 268 live aliases.
    pub fn list_aliases(&self) -> zero_core::check::Checked<Vec<(String, String)>> {
        let mut stmt = match self
            .conn
            .prepare("SELECT name, command FROM shell_aliases ORDER BY name")
        {
            Ok(s) => s,
            Err(e) => return Err(zero_core::check::Skipped::new("shell_aliases", e)),
        };
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| zero_core::check::Skipped::new("shell_aliases", e))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
    }

    pub fn save_history_entry(&self, command: &str) -> rusqlite::Result<i64> {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let cwd = std::env::current_dir()
            .ok()
            .and_then(|p| p.to_str().map(String::from));
        // Finding 9: the row is written redacted, the way command_execution has been since
        // INT-315. trg_audit_capture copies NEW.command, so the immutable audit row holds the
        // redacted text too; neither trigger changes, and rows already stored are not touched.
        let command = redact_secrets(command);
        let command = command.as_ref();
        // INT-249b: retry on transient SQLite errors (BUSY, LOCKED) with backoff.
        // Avoids noisy warnings during WAL contention (e.g. just after boot, while
        // multiple processes are checkpointing).
        let max_attempts = 3;
        let mut last_err: Option<rusqlite::Error> = None;
        for attempt in 0..max_attempts {
            match self.conn.execute(
                "INSERT INTO shell_history (command, timestamp, cwd, intent_id) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![command, ts, cwd, self.get_focus_intent()],
            ) {
                Ok(_) => return Ok(self.conn.last_insert_rowid()),
                Err(e) => {
                    let transient = matches!(
                        &e,
                        rusqlite::Error::SqliteFailure(err, _)
                            if err.code == rusqlite::ErrorCode::DatabaseBusy
                                || err.code == rusqlite::ErrorCode::DatabaseLocked
                                || err.code == rusqlite::ErrorCode::ReadOnly
                    );
                    if transient && attempt + 1 < max_attempts {
                        std::thread::sleep(std::time::Duration::from_millis(
                            50 * (attempt as u64 + 1),
                        ));
                        last_err = Some(e);
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        Err(last_err.unwrap_or(rusqlite::Error::ExecuteReturnedResults))
    }

    /// INT-250: backfill completion data (exit_code, duration_ms) for an existing
    /// history row. Called AFTER command execution. Errors silently ignored --
    /// completion data is best-effort.
    pub fn update_history_completion(
        &self,
        id: i64,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
    ) {
        let _ = self.conn.execute(
            "UPDATE shell_history SET exit_code = ?1, duration_ms = ?2 WHERE id = ?3",
            rusqlite::params![exit_code, duration_ms.map(|d| d as i64), id],
        );
    }

    pub fn begin_command_execution(&self, start: &ExecutionStart) -> rusqlite::Result<()> {
        // INT-315: redact typed_text as the row is inserted. Old rows stay.
        let typed_text = redact_secrets(start.typed_text);
        self.conn.execute(
            "INSERT INTO command_execution
                 (session_id, execution_id, typed_text, execution_state, started_at, cwd, intent_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                start.session_id,
                clamp_execution_id(start.execution_id),
                typed_text.as_ref(),
                EXEC_STARTED,
                start.started_at,
                start.cwd,
                start.intent_id,
            ],
        )?;
        Ok(())
    }

    /// INT-191: attach the facts known only at the END of an execution.
    ///
    /// Findings 6 to 14 and 23: production closes rows only through record.rs, with
    /// close_command_execution_if_open, so this unconditional form is kept for db.rs tests only.
    ///
    /// ⚠️ A row left in state `started` is EVIDENCE -- the shell died mid-command -- so this method
    /// never inserts. If no `begin` happened, nothing is updated and the absence is itself true.
    #[cfg(test)]
    pub fn complete_command_execution(&self, done: &ExecutionCompletion) -> rusqlite::Result<()> {
        // INT-315: redact executed_text on the way into the same new row.
        let executed_text = done.executed_text.map(redact_secrets);
        let changed = self.conn.execute(
            "UPDATE command_execution
                SET executed_text = ?1, execution_state = ?2, exit_code = ?3,
                    duration_ms = ?4, finished_at = ?5
              WHERE session_id = ?6 AND execution_id = ?7",
            rusqlite::params![
                executed_text.as_deref(),
                done.state,
                done.exit_code,
                done.duration_ms.map(|d| d as i64),
                done.finished_at,
                done.session_id,
                clamp_execution_id(done.execution_id),
            ],
        )?;
        // ⚠️ Zero rows updated is NOT benign: it means begin never ran, the session mismatched, the
        // id was wrong, or the write was lost. Completion must not float unattached to a lifecycle.
        if changed != 1 {
            return Err(rusqlite::Error::StatementChangedRows(changed));
        }
        Ok(())
    }

    /// INT-371: close a lifecycle row that no executor closed, and only if it is still open.
    ///
    /// run_input opens one row per segment above the routing fork, but several paths below the
    /// fork (a bare `FOO=1`, `exit`, a refused segment, a failglob) end the segment without
    /// closing it, so the row stayed `started` -- which this table defines as "the shell died
    /// mid-command". The `execution_state = 'started'` condition means a row an executor already
    /// closed is never rewritten. Returns how many rows changed (0 or 1); 0 is not an error here.
    pub fn close_command_execution_if_open(
        &self,
        done: &ExecutionCompletion,
    ) -> rusqlite::Result<usize> {
        let executed_text = done.executed_text.map(redact_secrets);
        self.conn.execute(
            "UPDATE command_execution
                SET executed_text = ?1, execution_state = ?2, exit_code = ?3,
                    duration_ms = ?4, finished_at = ?5
              WHERE session_id = ?6 AND execution_id = ?7 AND execution_state = ?8",
            rusqlite::params![
                executed_text.as_deref(),
                done.state,
                done.exit_code,
                done.duration_ms.map(|d| d as i64),
                done.finished_at,
                done.session_id,
                clamp_execution_id(done.execution_id),
                EXEC_STARTED,
            ],
        )
    }

    /// Finding 6: `reload` and `exec` close their row as `exit` BEFORE the process is replaced,
    /// because nothing runs after a successful exec. When the replacement fails, the shell is
    /// still here and the row must say what happened instead. Only a row still in state `from`
    /// changes, so nothing an executor wrote since is overwritten.
    pub fn reclose_command_execution(
        &self,
        done: &ExecutionCompletion,
        from: &str,
    ) -> rusqlite::Result<usize> {
        let executed_text = done.executed_text.map(redact_secrets);
        self.conn.execute(
            "UPDATE command_execution
                SET executed_text = COALESCE(?1, executed_text), execution_state = ?2,
                    exit_code = ?3, duration_ms = COALESCE(?4, duration_ms), finished_at = ?5
              WHERE session_id = ?6 AND execution_id = ?7 AND execution_state = ?8",
            rusqlite::params![
                executed_text.as_deref(),
                done.state,
                done.exit_code,
                done.duration_ms.map(|d| d as i64),
                done.finished_at,
                done.session_id,
                clamp_execution_id(done.execution_id),
                from,
            ],
        )
    }

    pub fn get_last_command(&self) -> Option<String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT command FROM shell_history WHERE {HISTORY_IS_A_COMMAND} \
                     AND {NOT_A_HISTORY_REFERENCE} \
                     ORDER BY timestamp DESC, id DESC LIMIT 1"
                ),
                [],
                |r| r.get(0),
            )
            .ok()
    }
    pub fn get_command_matching(&self, pattern: &str) -> Option<String> {
        let like = format!("%{}%", pattern);
        self.conn
            .query_row(
                &format!(
                    "SELECT command FROM shell_history WHERE command LIKE ?1 AND {HISTORY_IS_A_COMMAND} \
                     AND {NOT_A_HISTORY_REFERENCE} \
                     ORDER BY timestamp DESC, id DESC LIMIT 1"
                ),
                rusqlite::params![like],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn query_events(
        &self,
        domain: Option<&str>,
        today_only: bool,
        limit: usize,
    ) -> Vec<(String, String, i64)> {
        let today_ts = if today_only {
            // Start of today in unix time
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            // Subtract seconds since midnight
            let secs_since_midnight = now % 86400;
            now - secs_since_midnight
        } else {
            0
        };

        // INT-380: the domain is typed text. It is bound, never pasted into the SQL.
        let mut sql = String::from("SELECT domain, action, timestamp FROM events");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        let mut clauses: Vec<String> = Vec::new();
        if let Some(d) = domain {
            args.push(d.to_string().into());
            clauses.push(format!("domain = ?{}", args.len()));
        }
        if today_only {
            args.push(today_ts.into());
            clauses.push(format!("timestamp >= ?{}", args.len()));
        }
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        args.push((limit as i64).into());
        sql.push_str(&format!(" ORDER BY timestamp DESC LIMIT ?{}", args.len()));
        let mut stmt = match self.conn.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    pub fn set_focus_intent(&self, intent: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('focus_intent', ?1)",
            rusqlite::params![intent],
        )?;
        Ok(())
    }

    pub fn get_focus_intent(&self) -> Option<String> {
        // Read from focus.toml (written by cistart via core engine)
        // INT-250: one owner for the path.
        if let Ok(content) = std::fs::read_to_string(zero_core::paths::focus_file()) {
            for line in content.lines() {
                if let Some(rest) = line.strip_prefix("id = ") {
                    return Some(rest.trim().trim_matches('"').to_string());
                }
            }
        }
        // Fallback: shell_state table
        self.conn
            .query_row(
                "SELECT value FROM shell_state WHERE key='focus_intent'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
    }

    pub fn set_theme(&self, theme: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('prompt_theme', ?1)",
            rusqlite::params![theme],
        )?;
        Ok(())
    }

    pub fn get_theme(&self) -> String {
        self.conn
            .query_row(
                "SELECT value FROM shell_state WHERE key='prompt_theme'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "zero".to_string())
    }

    pub fn clear_focus_intent(&self) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM shell_state WHERE key='focus_intent'", [])?;
        Ok(())
    }

    /// The health the doctor last measured, or None when it measured none. INT-299 G4/G5.
    /// One owner: this asks core_integration::health() and reads no event, so a newer event of
    /// another action can never become the health and an unmeasured run reads as unknown.
    pub fn health_score(&self) -> Option<i64> {
        crate::core_integration::health().map(i64::from)
    }

    /// INT-322 Phase 4: capture a lightweight snapshot before destructive commands
    pub fn capture_snapshot(&self, command: &str, intent_id: Option<&str>) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        // INT-230 G4: was unwrap_or(0), so a snapshot taken on a machine
        // with no doctor run recorded health 0 AS A FACT -- and
        // capture_snapshot fires BEFORE DESTRUCTIVE COMMANDS, which is
        // exactly the record read back when something went wrong. The
        // column is nullable (db.rs:115), so the truth was always
        // representable and the collapse was here.
        let health = self.health_score();
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let git_hash = std::process::Command::new("git")
            .args(["-C", &self.core_root, "rev-parse", "--short", "HEAD"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        // INT-195: name the snapshot from the canonical quote-aware derivation, so a
        // quoted command word is attributed as auto-rm rather than auto-"rm. This site
        // governs ATTRIBUTION; main.rs's destructive-command check governs CREATION.
        // In scope only because capture_snapshot is reached solely from the execution
        // path -- if a second caller appears, revisit that.
        let word = crate::commands::command_word(command);
        let name = format!(
            "auto-{}",
            if word.is_empty() {
                "cmd"
            } else {
                word.as_str()
            }
        );
        let _ = self.conn.execute(
            "INSERT INTO command_snapshots (name, timestamp, health, command, git_hash, cwd, intent_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            // Finding 9: the snapshot keeps the command as history does, redacted.
            rusqlite::params![name, ts, health, redact_secrets(command), git_hash, cwd, intent_id],
        );
    }
}

// INT-249: shared spawn + heredoc-leak detection for sh -c invocations
pub fn spawn_sh_with_leak_check(cmd: &str) -> std::io::Result<std::process::ExitStatus> {
    use std::io::{BufRead, BufReader, Write};
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()?;
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line_result in reader.lines() {
            if let Ok(out_line) = line_result {
                println!("{}", out_line);
                let trimmed = out_line.trim();
                let is_leak = trimmed.len() >= 4
                    && trimmed.ends_with("EOF")
                    && trimmed[..trimmed.len() - 3].len() >= 1
                    && trimmed[..trimmed.len() - 3]
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c == '_');
                if is_leak {
                    eprintln!("  WARN possible unclosed heredoc -- {:?} appeared as standalone output line", trimmed);
                }
                let _ = std::io::stdout().flush();
            }
        }
    }
    child.wait()
}

/// INT-315 G3: command_execution stores typed_text and executed_text with
/// secret values replaced by ***. New rows only. shell_history is not written
/// by these calls.
#[cfg(test)]
mod int315 {
    use std::borrow::Cow;

    use super::{
        holds_redacted_secret, redact_secrets, repair_recorded_rows, ExecutionCompletion,
        ExecutionStart, StateDb, EXEC_OK, RECORDED_ROWS_REPAIR_KEY,
    };

    #[test]
    fn flag_values_in_space_and_equals_form() {
        let line = "curl --fail --token dummy_flag_token --password=dummy_flag_password --secret dummy_flag_secret https://example.com/flagged";
        assert_eq!(
            redact_secrets(line).as_ref(),
            "curl --fail --token *** --password=*** --secret *** https://example.com/flagged"
        );
        assert_eq!(
            redact_secrets("cmd --passwd hunter2 --auth letmein --api-key=abc --Token sekrit")
                .as_ref(),
            "cmd --passwd *** --auth *** --api-key=*** --Token ***"
        );
        assert_eq!(
            redact_secrets("--password=\"sekrit\"").as_ref(),
            "--password=\"***\""
        );
    }

    #[test]
    fn url_userinfo_becomes_stars() {
        assert_eq!(
            redact_secrets("curl https://dummy_url_user:dummy_url_pass@example.com/resource")
                .as_ref(),
            "curl https://***@example.com/resource"
        );
    }

    #[test]
    fn authorization_header_scheme_and_bare() {
        assert_eq!(
            redact_secrets(
                "curl -H 'Authorization: Bearer dummy_auth_bearer' https://example.com/private"
            )
            .as_ref(),
            "curl -H 'Authorization: Bearer ***' https://example.com/private"
        );
        assert_eq!(
            redact_secrets("Authorization: dummy_bare").as_ref(),
            "Authorization: ***"
        );
    }

    #[test]
    fn env_assignments_whose_names_carry_a_secret_word() {
        let line = "GITHUB_TOKEN=dummy_env_token MY_PASSWORD=dummy_env_password DB_SECRET=dummy_env_secret API_KEY=dummy_env_key git status";
        assert_eq!(
            redact_secrets(line).as_ref(),
            "GITHUB_TOKEN=*** MY_PASSWORD=*** DB_SECRET=*** API_KEY=*** git status"
        );
        assert_eq!(
            redact_secrets("DB_PASSWD=sekrit github_token=sekrit API_KEY='sekrit'").as_ref(),
            "DB_PASSWD=*** github_token=*** API_KEY='***'"
        );
    }

    #[test]
    fn segment_match_spares_author_and_monkey() {
        for line in [
            "--author=christian",
            "MONKEY=1",
            "--keyboard x",
            "AUTHOR=x",
            "--keep",
        ] {
            match redact_secrets(line) {
                Cow::Borrowed(same) => assert_eq!(same, line),
                Cow::Owned(owned) => panic!("rewrote {line:?} into {owned:?}"),
            }
        }
    }

    #[test]
    fn non_secret_commands_stay_byte_identical() {
        for line in [
            "git commit -m 'keyboard fix'",
            "ls --sort=modified",
            "curl -p secret",
            "curl https://example.com/resource",
        ] {
            match redact_secrets(line) {
                Cow::Borrowed(same) => assert_eq!(same, line),
                Cow::Owned(owned) => panic!("rewrote {line:?} into {owned:?}"),
            }
        }
    }

    #[test]
    fn command_execution_redacts_secrets_at_insert() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        // Four shapes, dummy values only: flag (space and equals), URL userinfo,
        // an Authorization header, and env assignments whose names carry
        // TOKEN, SECRET, PASSWORD, or KEY.
        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                "curl --fail --token dummy_flag_token --password=dummy_flag_password --secret dummy_flag_secret https://example.com/flagged",
                &[
                    "dummy_flag_token",
                    "dummy_flag_password",
                    "dummy_flag_secret",
                ],
                &["curl --fail", "https://example.com/flagged"],
            ),
            (
                "curl https://dummy_url_user:dummy_url_pass@example.com/resource",
                &["dummy_url_user", "dummy_url_pass"],
                &["curl", "example.com/resource"],
            ),
            (
                "curl -H 'Authorization: Bearer dummy_auth_bearer' https://example.com/private",
                &["dummy_auth_bearer"],
                &["curl", "https://example.com/private"],
            ),
            (
                "GITHUB_TOKEN=dummy_env_token MY_PASSWORD=dummy_env_password DB_SECRET=dummy_env_secret API_KEY=dummy_env_key git status",
                &[
                    "dummy_env_token",
                    "dummy_env_password",
                    "dummy_env_secret",
                    "dummy_env_key",
                ],
                &["git status"],
            ),
        ];
        let mut problems = Vec::new();
        for (id, (line, secrets, kept)) in cases.iter().enumerate() {
            let execution_id = (id + 1) as u64;
            db.begin_command_execution(&ExecutionStart {
                session_id: "int315",
                execution_id,
                typed_text: line,
                cwd: "/tmp",
                intent_id: None,
                started_at: 1,
            })
            .expect("begin");
            db.complete_command_execution(&ExecutionCompletion {
                session_id: "int315",
                execution_id,
                executed_text: Some(line),
                state: EXEC_OK,
                exit_code: Some(0),
                duration_ms: Some(1),
                finished_at: 2,
            })
            .expect("complete");
            let (typed, executed): (String, Option<String>) = db
                .conn
                .query_row(
                    "SELECT typed_text, executed_text FROM command_execution WHERE session_id = ?1 AND execution_id = ?2",
                    rusqlite::params!["int315", execution_id as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("row");
            let executed = executed.unwrap_or_default();
            for secret in *secrets {
                if typed.contains(secret) {
                    problems.push(format!("typed_text kept {secret}: {typed}"));
                }
                if executed.contains(secret) {
                    problems.push(format!("executed_text kept {secret}: {executed}"));
                }
            }
            for part in *kept {
                if !typed.contains(part) {
                    problems.push(format!("typed_text lost {part}: observed {typed}"));
                }
                if !executed.contains(part) {
                    problems.push(format!("executed_text lost {part}: observed {executed}"));
                }
            }
        }
        assert!(
            problems.is_empty(),
            "expected dummy secrets redacted at insert and the rest of the command kept; observed {}",
            problems.join(" | ")
        );
    }

    /// INT-373 G4: the laptop repair panicked in authorization_at on a stored line with 11
    /// ASCII bytes and then a U+2500 box-drawing dash, because it cut 13 bytes without asking
    /// whether byte 13 is a char boundary. None of these may panic, and none holds a secret.
    #[test]
    fn int373_redact_survives_a_multibyte_char_inside_the_first_thirteen_bytes() {
        for line in [
            "abcdefghijk\u{2500}rest",
            "x=1 abcdefghijk\u{2500}rest",
            "abcdefghijkl\u{2500}",
            "abcdefghij\u{2500}",
            "a\u{2500}bcdefghijklmnop",
            "Authorizatio\u{2500}n: fake-zz",
            "Author\u{2500}ization: Bearer fake-zz",
            "Authorization\u{2500}: fake-zz",
            "authorizatio\u{2500}",
            "--tok\u{2500}en=x",
            "let MY\u{2500} = x",
            "\u{2500}\u{2500}\u{2500} section \u{2500}\u{2500}\u{2500}",
        ] {
            match redact_secrets(line) {
                Cow::Borrowed(same) => assert_eq!(same, line),
                Cow::Owned(owned) => panic!("rewrote {line:?} into {owned:?}"),
            }
            assert!(!holds_redacted_secret(line), "{line:?}");
        }
    }

    /// The shapes still redact next to a multi-byte character, and the ASCII lines G3 used
    /// redact exactly as before.
    #[test]
    fn int373_redact_keeps_every_secret_shape() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "echo --token=abc123 done",
                "echo --token=*** done",
                "abc123",
            ),
            (
                "export MY_PASSWORD=hunter2xyz",
                "export MY_PASSWORD=***",
                "hunter2xyz",
            ),
            (
                "curl -H 'Authorization: Bearer sk-live-FAKE123' http://127.0.0.1:9",
                "curl -H 'Authorization: Bearer ***' http://127.0.0.1:9",
                "sk-live-FAKE123",
            ),
            (
                "let MY_TOKEN = fake-lettok",
                "let MY_TOKEN = ***",
                "fake-lettok",
            ),
            (
                "Authorization: fake-bare",
                "Authorization: ***",
                "fake-bare",
            ),
            (
                "curl https://fake_user:fake_pass@example.com/x",
                "curl https://***@example.com/x",
                "fake_pass",
            ),
            (
                "\u{2500}Authorization: Bearer fake-boxtok",
                "\u{2500}Authorization: Bearer ***",
                "fake-boxtok",
            ),
            (
                "echo \u{2500}\u{2500} --token=fake-after-dash",
                "echo \u{2500}\u{2500} --token=***",
                "fake-after-dash",
            ),
            (
                "abcdefghijk\u{2500}rest MY_PASSWORD=fake-pw",
                "abcdefghijk\u{2500}rest MY_PASSWORD=***",
                "fake-pw",
            ),
        ];
        for (line, want, secret) in cases {
            let got = redact_secrets(line);
            assert_eq!(got.as_ref(), *want, "{line:?}");
            assert!(!got.contains(secret), "{secret} survived in {got:?}");
            // URL userinfo leaves no colon behind, so holds_redacted_secret does not see it;
            // that is unchanged here.
            if !line.contains("://") {
                assert!(holds_redacted_secret(&got), "{got:?}");
            }
        }
    }

    /// The repair walks old stored rows; a row shaped like the laptop one must not stop it.
    #[test]
    fn int373_repair_survives_a_multibyte_row_and_still_redacts() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        db.conn
            .execute(
                "DELETE FROM shell_state WHERE key = ?1",
                [RECORDED_ROWS_REPAIR_KEY],
            )
            .unwrap();
        for cmd in [
            "abcdefghijk\u{2500}rest x=1",
            "export MY_PASSWORD=fake-hunter2",
        ] {
            db.conn
                .execute(
                    "INSERT INTO shell_history (command, timestamp, cwd) VALUES (?1, 1, '/w')",
                    [cmd],
                )
                .unwrap();
        }
        let counts = repair_recorded_rows(&db.conn)
            .unwrap()
            .expect("first run repairs");
        assert_eq!(counts.history_redacted, 1);
        assert_eq!(counts.audit_redacted, 1);
        let rows: Vec<String> = {
            let mut st = db
                .conn
                .prepare("SELECT command FROM shell_history ORDER BY id")
                .unwrap();
            st.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(
            rows,
            vec![
                "abcdefghijk\u{2500}rest x=1".to_string(),
                "export MY_PASSWORD=***".to_string()
            ]
        );
        let key: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM shell_state WHERE key = ?1",
                [RECORDED_ROWS_REPAIR_KEY],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(key, 1);
    }
}

/// INT-371: shell_history holds one row per entered line, its readers offer only lines the user
/// entered, and the lifecycle table closes rows nobody closed without rewriting closed ones.
#[cfg(test)]
mod int371 {
    use super::{ExecutionCompletion, ExecutionStart, StateDb, EXEC_EXIT, EXEC_OK};

    fn insert(db: &StateDb, command: &str, ts: i64) {
        db.conn
            .execute(
                "INSERT INTO shell_history (command, timestamp) VALUES (?1, ?2)",
                rusqlite::params![command, ts],
            )
            .expect("insert history row");
    }

    fn count(db: &StateDb, table: &str) -> i64 {
        db.conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn int371_history_readers_skip_bookkeeping_rows() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        insert(&db, "git status", 100);
        insert(&db, "TIMING:git:900", 100);
        insert(&db, "SUGGEST:cargo test", 101);
        insert(&db, "__nsh_doctor_test__", 99);
        assert_eq!(db.get_last_command().as_deref(), Some("git status"));
        assert_eq!(
            db.get_command_matching("git").as_deref(),
            Some("git status")
        );
        assert_eq!(db.get_command_matching("TIMING"), None);

        let mut rl: rustyline::Editor<(), rustyline::history::FileHistory> =
            rustyline::Editor::new().expect("editor");
        db.load_history(&mut rl);
        let loaded: Vec<String> = rl.history().iter().map(|s| s.to_string()).collect();
        assert_eq!(
            loaded,
            vec!["git status".to_string()],
            "up-arrow offered {loaded:?}"
        );
    }

    #[test]
    fn int371_last_command_breaks_a_timestamp_tie_by_newest_row() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        insert(&db, "first", 200);
        insert(&db, "second", 200);
        assert_eq!(db.get_last_command().as_deref(), Some("second"));
    }

    #[test]
    fn int371_doctor_probe_leaves_no_row_in_history_or_audit() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        assert!(crate::commands::history_write_probe(&db.conn));
        assert_eq!(count(&db, "shell_history"), 0);
        assert_eq!(count(&db, "shell_history_audit"), 0);
    }

    #[test]
    fn int371_close_if_open_closes_only_a_started_row() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        for id in [1u64, 2] {
            db.begin_command_execution(&ExecutionStart {
                session_id: "s",
                execution_id: id,
                typed_text: "gs",
                cwd: "/",
                intent_id: None,
                started_at: 1,
            })
            .expect("begin");
        }
        db.complete_command_execution(&ExecutionCompletion {
            session_id: "s",
            execution_id: 1,
            executed_text: Some("git status"),
            state: EXEC_OK,
            exit_code: Some(0),
            duration_ms: Some(5),
            finished_at: 2,
        })
        .expect("complete row 1");
        let close = |id| {
            db.close_command_execution_if_open(&ExecutionCompletion {
                session_id: "s",
                execution_id: id,
                executed_text: None,
                state: EXEC_EXIT,
                exit_code: None,
                duration_ms: Some(1),
                finished_at: 3,
            })
            .expect("close")
        };
        assert_eq!(close(1), 0, "a closed row must not be rewritten");
        assert_eq!(close(2), 1);
        let rows: Vec<(String, Option<String>, String)> = db
            .conn
            .prepare("SELECT typed_text, executed_text, execution_state FROM command_execution ORDER BY execution_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                ("gs".into(), Some("git status".into()), EXEC_OK.into()),
                ("gs".into(), None, EXEC_EXIT.into()),
            ]
        );
    }
}

/// INT-380. query_events builds its SQL from the domain a person typed. A quote in the domain
/// broke the query, and the error was read as "no events"; text with SQL in it changed the query.
#[cfg(test)]
mod int380_events_listing_tests {
    use super::StateDb;

    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn db_with_events() -> StateDb {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        db.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY AUTOINCREMENT, domain TEXT NOT NULL, action TEXT NOT NULL, payload TEXT, timestamp INTEGER NOT NULL, source_tool TEXT NOT NULL DEFAULT '', correlation_id TEXT);",
            )
            .expect("events table");
        for (domain, action, ts) in [
            ("git", "commit", 100),
            ("doctor", "run", 200),
            ("it's", "say", 300),
        ] {
            zero_core::events::record(&db.conn, domain, action, "{}", ts).unwrap();
        }
        db
    }

    #[test]
    fn int380_events_listing_finds_a_domain_with_a_quote_in_it() {
        let db = db_with_events();
        let rows = db.query_events(Some("it's"), false, 10);
        assert_eq!(
            rows,
            vec![("it's".to_string(), "say".to_string(), 300)],
            "a quote in the domain must not turn the listing into an error that reads as empty"
        );
    }

    #[test]
    fn int380_events_listing_does_not_run_typed_text_as_sql() {
        let db = db_with_events();
        for typed in [
            "x' OR '1'='1",
            "git' --",
            "nope' UNION SELECT domain, action, timestamp FROM events WHERE '1'='1",
        ] {
            assert!(
                db.query_events(Some(typed), false, 10).is_empty(),
                "{typed:?} matched events: it was run as SQL"
            );
        }
    }

    /// A guard: the four filters keep answering as before.
    #[test]
    fn int380_events_listing_keeps_the_four_filters_it_has() {
        let db = db_with_events();
        zero_core::events::record(&db.conn, "nowdom", "tick", "{}", now()).unwrap();
        assert_eq!(db.query_events(Some("git"), false, 10).len(), 1);
        assert_eq!(db.query_events(Some("git"), true, 10).len(), 0);
        assert_eq!(db.query_events(Some("nowdom"), true, 10).len(), 1);
        let all = db.query_events(None, false, 10);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].0, "nowdom", "newest first");
        assert_eq!(db.query_events(None, true, 10).len(), 1);
        assert_eq!(
            db.query_events(None, false, 2).len(),
            2,
            "the limit applies"
        );
    }
}

#[cfg(test)]
mod int393_tests {
    use super::{redact_secrets, repair_recorded_rows, repair_recorded_rows_v2, StateDb};

    fn redacted(text: &str) -> String {
        redact_secrets(text).into_owned()
    }

    #[test]
    fn int393_f0130_a_plain_word_with_a_colon_is_untouched() {
        for line in [
            "echo \"key: hello world\"",
            "git commit -m \"fix: token: handling\"",
            "echo \"Status: ok\"",
            "echo \"auth: none\"",
            "export ZZ=key:abc",
        ] {
            assert_eq!(redacted(line), line, "{line}");
        }
    }

    #[test]
    fn int393_f0130_the_three_headers_still_redact() {
        assert_eq!(
            redacted("curl -H 'X-Api-Key: abc123def456' https://example.com"),
            "curl -H 'X-Api-Key: ***' https://example.com"
        );
        assert_eq!(
            redacted("curl -H 'X-Auth-Token: zzz999'"),
            "curl -H 'X-Auth-Token: ***'"
        );
        assert_eq!(
            redacted("curl -H 'Proxy-Authorization: Bearer zzz999'"),
            "curl -H 'Proxy-Authorization: Bearer ***'"
        );
    }

    #[test]
    fn int393_f0130_an_api_key_header_is_redacted() {
        assert_eq!(
            redacted("curl -H 'X-Api-Key: abc123def456' https://example.com"),
            "curl -H 'X-Api-Key: ***' https://example.com"
        );
        assert_eq!(
            redacted("curl -H 'X-Auth-Token: zzz999'"),
            "curl -H 'X-Auth-Token: ***'"
        );
        assert_eq!(
            redacted("curl -H 'Proxy-Authorization: Bearer zzz999'"),
            "curl -H 'Proxy-Authorization: Bearer ***'"
        );
    }

    #[test]
    fn int393_f0130_a_known_token_prefix_is_redacted_anywhere() {
        let ghp = "ghp_0123456789abcdefghijklmnop";
        assert_eq!(redacted(&format!("echo {ghp}")), "echo ***");
        assert_eq!(redacted(&format!("x={ghp} y")), "x=*** y");
        for token in [
            "github_pat_0123456789",
            "glpat-0123456789abcd",
            "xoxb-0123456789abcde",
            "sk_live_0123456789ab",
            "AKIA0123456789ABCDEF",
        ] {
            assert!(token.len() >= 20, "{token} {}", token.len());
            assert_eq!(redacted(&format!("x={token} y")), "x=*** y", "{token}");
        }
    }

    #[test]
    fn int393_f0130_repair_v2_redacts_old_rows_once() {
        let db = StateDb::open_in_memory().unwrap();
        let token = "ghp_0123456789abcdefghijklmnop";
        db.conn
            .execute(
                "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('recorded_rows_repair_v1', '1')",
                [],
            )
            .unwrap();
        // open already ran v2 on the empty database. These rows are the ones it did not see.
        db.conn
            .execute(
                "DELETE FROM shell_state WHERE key = 'recorded_rows_repair_v2'",
                [],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO shell_history (command, timestamp) VALUES (?1, 1)",
                [token],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO command_execution (session_id, execution_id, typed_text, executed_text, execution_state, started_at) VALUES ('s', 1, ?1, ?1, 'done', 1)",
                [token],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO shell_state (key, value) VALUES ('note', ?1)",
                [token],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO command_snapshots (name, timestamp, command) VALUES ('n', 1, ?1)",
                [token],
            )
            .unwrap();
        let before: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM shell_history_audit", [], |r| r.get(0))
            .unwrap();
        let counts = repair_recorded_rows_v2(&db.conn).unwrap().expect("v2 runs");
        assert!(counts.history_redacted >= 1);
        assert!(counts.audit_redacted >= 1);
        assert!(counts.executions_redacted >= 1);
        assert!(counts.state_redacted >= 1);
        assert!(counts.snapshots_redacted >= 1);
        let after: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM shell_history_audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
        let stored: String = db
            .conn
            .query_row("SELECT command FROM shell_history", [], |r| r.get(0))
            .unwrap();
        assert!(!stored.contains(token), "{stored}");
        assert_eq!(repair_recorded_rows_v2(&db.conn).unwrap(), None);
    }

    #[test]
    fn int393_f0130_a_row_written_after_v2_is_redacted_at_write() {
        let db = StateDb::open_in_memory().unwrap();
        let token = "ghp_0123456789abcdefghijklmnop";
        db.save_history_entry(&format!("echo {token}")).unwrap();
        let history: String = db
            .conn
            .query_row("SELECT command FROM shell_history", [], |r| r.get(0))
            .unwrap();
        let audit: String = db
            .conn
            .query_row("SELECT command FROM shell_history_audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(history, "echo ***");
        assert_eq!(audit, "echo ***");
    }

    #[test]
    fn int393_f0130_ordinary_words_are_untouched() {
        for line in [
            "git commit -m 'fix token handling'",
            "echo skeleton-key",
            "ls sk-learn-notes",
            "echo ghp_short",
            "cat key.txt",
            "echo AKIA",
            "curl -H 'Accept: text/html'",
        ] {
            assert_eq!(redacted(line), line, "{line}");
        }
    }

    #[test]
    fn int393_f0130_the_audit_table_stays_immutable() {
        let db = StateDb::open_in_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO shell_history (command, timestamp) VALUES ('echo hi', 1)",
                [],
            )
            .unwrap();
        repair_recorded_rows(&db.conn).unwrap();
        let update = db
            .conn
            .execute("UPDATE shell_history_audit SET command = 'changed'", []);
        let update_err = update.expect_err("an audit update aborts").to_string();
        assert!(update_err.contains("updates not permitted"), "{update_err}");
        let delete = db.conn.execute("DELETE FROM shell_history_audit", []);
        let delete_err = delete.expect_err("an audit delete aborts").to_string();
        assert!(delete_err.contains("deletes not permitted"), "{delete_err}");
    }

    #[test]
    fn int393_f0130_existing_shapes_still_redact() {
        assert_eq!(redacted("curl --token sekrit"), "curl --token ***");
        assert_eq!(
            redacted("https://user:pass@example.com/a"),
            "https://***@example.com/a"
        );
        assert_eq!(
            redacted("Authorization: Bearer sekrit"),
            "Authorization: Bearer ***"
        );
        assert_eq!(redacted("API_KEY=sekrit"), "API_KEY=***");
        assert_eq!(redacted("let MY_TOKEN = sekrit"), "let MY_TOKEN = ***");
    }
}
