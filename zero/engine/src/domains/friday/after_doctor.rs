//! INT-368: Friday's section of `d`.
//!
//! Moved verbatim from doctor::run (INT-217 voice, INT-237 milestones, the daily journal,
//! INT-246 usefulness, INT-216 brief) plus INT-316's probe facts and the friday probe.
//! The dispatcher calls after_doctor once doctor::run has decided the health, printed the report, written the
//! health cache and the doctor event, so nothing here can change the health or the exit
//! code. Core does not call Friday; Friday reads what Core reports.
use crate::app::context::AppContext;
use crate::domains::doctor::CheckResult;
use colored::*;

/// Friday's part of `d`: her learning state, the probe facts, then the moved lines.
pub fn after_doctor(ctx: &AppContext, checks: &[CheckResult]) {
    // Friday's learning state, from zero-doctor's friday probe, which is no longer a
    // doctor check (INT-368). Said only on a stall, read before this run's probe facts.
    let learning = zero_doctor::probes::run(zero_doctor::Probe::Friday);
    if learning.status == zero_doctor::Status::Warn {
        println!("  Friday: {}", learning.message.dimmed());
    }
    // INT-316: one friday_knowledge row per probe, from these results. A write
    // problem is logged and does not change the doctor's result.
    if let Err(err) = super::record_probe_facts(ctx, checks) {
        tracing::debug!("friday: probe facts were not recorded: {err}");
    }
    // INT-217 -- Friday voice: surface brief when thresholds met
    {
        let pats: i64 = ctx
            .runtime
            .db
            .query_row("SELECT COUNT(*) FROM friday_patterns", [], |r| r.get(0))
            .unwrap_or(0);
        let facts: i64 = ctx
            .runtime
            .db
            .query_row("SELECT COUNT(*) FROM friday_knowledge", [], |r| r.get(0))
            .unwrap_or(0);
        // Write daily journal entry (no-op if already written today)
        let _ = crate::domains::friday::write_journal_entry(ctx);
        // INT-237 -- Friday Easter Eggs: check milestones
        if let Some(celebration) = crate::domains::friday::check_milestones(ctx) {
            println!();
            println!(
                "  {} {}",
                "Friday milestone:".bright_yellow().bold(),
                celebration.bright_white()
            );
            println!();
        }
        match crate::domains::friday::voice(ctx) {
            crate::domains::friday::Voice::Speak(brief, confidence) => {
                println!(
                    "  Friday: {} · {} patterns · {} facts",
                    "active".bright_green(),
                    pats.to_string().bright_cyan(),
                    facts.to_string().bright_white()
                );
                println!();
                if confidence >= 0.85 {
                    println!("  Friday: {}", brief.bright_white().bold());
                } else {
                    println!(
                        "  Friday: {} (not enough signal yet -- {:.0}% confidence)",
                        brief.dimmed(),
                        confidence * 100.0
                    );
                }
                if let Some(commands) =
                    crate::domains::friday_arch::room::command_count(&ctx.runtime.db)
                {
                    println!(
                        "  {}",
                        crate::domains::friday_arch::room::source_line(commands).dimmed()
                    );
                }
            }
            crate::domains::friday::Voice::Cooldown(seconds) => {
                if pats > 0 || facts > 0 {
                    println!(
                        "  Friday: {} · {} patterns · {} facts",
                        "active".dimmed(),
                        pats.to_string().bright_cyan(),
                        facts.to_string().bright_white()
                    );
                }
                println!(
                    "  {}",
                    crate::domains::friday::cooldown_line(seconds).dimmed()
                );
            }
            crate::domains::friday::Voice::Quiet => {
                let status: String = ctx
                    .runtime
                    .db
                    .query_row(
                        "SELECT status FROM engine_registry WHERE name = 'friday'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or_else(|_| "dormant".to_string());
                if pats > 0 || facts > 0 {
                    println!(
                        "  Friday: {} · {} patterns · {} facts",
                        status.dimmed(),
                        pats.to_string().bright_cyan(),
                        facts.to_string().bright_white()
                    );
                } else {
                    println!("  Friday: {}", "dormant".dimmed());
                }
            }
        }
    }
    // INT-246 -- Friday usefulness score in d output
    {
        let _ = crate::domains::friday_arch::ensure_usefulness_table(ctx);
        let total: i64 = ctx
            .runtime
            .db
            .query_row("SELECT COUNT(*) FROM friday_usefulness", [], |r| r.get(0))
            .unwrap_or(0);
        if total > 0 {
            let accepted: i64 = ctx
                .runtime
                .db
                .query_row(
                    "SELECT COUNT(*) FROM friday_usefulness WHERE accepted = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let rate = accepted as f64 / total as f64 * 100.0;
            let rate_str = if rate >= 75.0 {
                format!("{:.0}% useful ({}/{})", rate, accepted, total)
                    .bright_green()
                    .to_string()
            } else if rate >= 50.0 {
                format!("{:.0}% useful ({}/{})", rate, accepted, total)
                    .bright_yellow()
                    .to_string()
            } else {
                format!("{:.0}% useful ({}/{})", rate, accepted, total)
                    .bright_red()
                    .to_string()
            };
            let calibration = if rate >= 75.0 {
                "trust well-calibrated"
            } else if rate >= 50.0 {
                "trust building"
            } else {
                "trust needs improvement"
            };
            println!("  Friday: {} · {}", rate_str, calibration.dimmed());
        }
    }
    // INT-216 -- Friday meta-interpretation brief
    {
        let patterns = crate::domains::friday_arch::detect_patterns(ctx).unwrap_or_default();
        let contradictions =
            crate::domains::friday_arch::detect_contradictions(ctx).unwrap_or_default();
        if !contradictions.is_empty() {
            for (a, b, desc) in contradictions.iter().take(1) {
                println!(
                    "  🧠  ⚠ {} ↔ {}: {}",
                    a.bright_red(),
                    b.bright_red(),
                    desc.chars().take(55).collect::<String>().bright_yellow()
                );
            }
        } else if !patterns.is_empty() {
            if let Some(p) = patterns.first() {
                println!(
                    "  🧠  {}",
                    p.chars().take(70).collect::<String>().bright_white()
                );
            }
        }
    }
}
