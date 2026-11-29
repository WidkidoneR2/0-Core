//! INT-368: the event bus writer is Core's. It was friday::events::emit (INT-251), so every
//! Core domain that reported an event imported Friday to do it. Friday reads the events
//! table; it does not own the writer.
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
