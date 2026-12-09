// INT-140 Core v10 — Reaction Domain
// Phase 1: Event Bus extension + Rule engine foundation
//
// Rules are evaluated against live state.db data.
// All reactions propose — never execute.
// Discipline enforced via cooldown table.

use crate::app::context::AppContext;
use crate::errors::CoreResult;
use colored::*;
use rusqlite::params;

// ── DB init ──────────────────────────────────────────────────────────────────

pub fn ensure_tables(ctx: &AppContext) -> CoreResult<()> {
    ctx.runtime.db.execute_batch(
        "CREATE TABLE IF NOT EXISTS reaction_log (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            rule_id     TEXT    NOT NULL,
            triggered_at INTEGER NOT NULL,
            message     TEXT,
            context     TEXT
        );
        CREATE TABLE IF NOT EXISTS reaction_cooldowns (
            rule_id     TEXT    PRIMARY KEY,
            last_fired  INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

// ── Rule definitions ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum RuleClass {
    Stability,   // fires even when health < 80%
    Maintenance, // fires when health >= 80%
    Expansion,   // fires only when health >= 95%
}

#[derive(Debug, Clone)]
pub struct ReactionRule {
    pub id: &'static str,
    pub description: &'static str,
    pub priority: u8,
    pub cooldown_s: i64,
    pub class: RuleClass,
}

#[derive(Debug, serde::Deserialize)]
struct TomlRule {
    id: String,
    description: Option<String>,
    priority: Option<u8>,
    cooldown_m: Option<i64>,
    enabled: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
struct TomlRuleFile {
    rule: Option<Vec<TomlRule>>,
}

fn load_toml_overrides(_core_root: &str) -> Vec<TomlRule> {
    let dir = zero_core::paths::reactions_dir();
    let mut all = vec![];
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(parsed) = toml::from_str::<TomlRuleFile>(&text) {
                        if let Some(rules) = parsed.rule {
                            all.extend(rules);
                        }
                    }
                }
            }
        }
    }
    all
}

pub fn rules() -> Vec<ReactionRule> {
    vec![
        ReactionRule {
            id: "health.advisory",
            description: "Health below 95% in 2+ recent doctor runs",
            priority: 1,
            cooldown_s: 1800,
            class: RuleClass::Stability,
        },
        ReactionRule {
            id: "health.stale",
            description: "No doctor run in 24+ hours — health drift risk",
            priority: 1,
            cooldown_s: 3600,
            class: RuleClass::Stability,
        },
        ReactionRule {
            id: "security.aging",
            description: "Security scan older than 7 days",
            priority: 2,
            cooldown_s: 86400,
            class: RuleClass::Maintenance,
        },
        ReactionRule {
            id: "checkpoint.stale",
            description: "No checkpoint taken in 7+ days",
            priority: 3,
            cooldown_s: 86400,
            class: RuleClass::Expansion,
        },
        ReactionRule {
            id: "intent.overflow",
            description: "3+ intents in-progress simultaneously",
            priority: 2,
            cooldown_s: 7200,
            class: RuleClass::Maintenance,
        },
        ReactionRule {
            id: "forecast.declining",
            description: "Health forecast trend below -1.5",
            priority: 1,
            cooldown_s: 3600,
            class: RuleClass::Stability,
        },
    ]
}

// ── Discipline: cooldown check ────────────────────────────────────────────────

fn is_on_cooldown(ctx: &AppContext, rule_id: &str, cooldown_s: i64) -> bool {
    let now = chrono::Local::now().timestamp();
    ctx.runtime
        .db
        .query_row(
            "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
            params![rule_id],
            |r| r.get::<_, i64>(0),
        )
        .ok()
        .map(|last| now - last < cooldown_s)
        .unwrap_or(false)
}

fn record_fired(ctx: &AppContext, rule_id: &str, message: &str, context: &str) -> CoreResult<()> {
    let now = chrono::Local::now().timestamp();
    ctx.runtime.db.execute(
        "INSERT OR REPLACE INTO reaction_cooldowns (rule_id, last_fired) VALUES (?1, ?2)",
        params![rule_id, now],
    )?;
    ctx.runtime.db.execute(
        "INSERT INTO reaction_log (rule_id, triggered_at, message, context)
         VALUES (?1, ?2, ?3, ?4)",
        params![rule_id, now, message, context],
    )?;
    Ok(())
}

// ── Rule evaluators ───────────────────────────────────────────────────────────

pub(crate) struct Reaction {
    rule_id: String,
    message: String,
    context: String,
    priority: u8,
    action: String,
}

fn eval_health_advisory(ctx: &AppContext) -> Option<Reaction> {
    let mut stmt = ctx
        .runtime
        .db
        .prepare("SELECT payload FROM events WHERE domain='doctor' ORDER BY id DESC LIMIT 5")
        .ok()?;
    let recent: Vec<i64> = stmt
        .query_map([], |r| {
            let p: Option<String> = r.get(0)?;
            Ok(crate::domains::events::run_health(p.as_deref()))
        })
        .ok()?
        .filter_map(|r| r.ok().flatten())
        .collect();

    let below = recent.iter().filter(|&&h| h < 95).count();
    if recent.len() >= 2 && below >= 2 {
        let avg = recent.iter().sum::<i64>() / recent.len() as i64;
        Some(Reaction {
            rule_id: "health.advisory".into(),
            message: format!(
                "Health below 95% in {}/{} recent runs (avg: {}%)",
                below,
                recent.len(),
                avg
            ),
            context: format!("recent_health:{:?}", recent),
            priority: 1,
            action: "Run: d  — investigate warnings".into(),
        })
    } else {
        None
    }
}

fn eval_health_stale(ctx: &AppContext) -> Option<Reaction> {
    let now = chrono::Local::now().timestamp();
    let last: Option<i64> = ctx
        .runtime
        .db
        .query_row(
            "SELECT MAX(timestamp) FROM events WHERE domain='doctor'",
            [],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    if let Some(ts) = last {
        let hours = (now - ts) / 3600;
        if hours > 24 {
            return Some(Reaction {
                rule_id: "health.stale".into(),
                message: format!("No doctor run in {}h — health drift risk elevated", hours),
                context: format!("last_doctor:{}h_ago", hours),
                priority: 1,
                action: "Run: d".into(),
            });
        }
    }
    None
}

fn eval_security_aging(ctx: &AppContext) -> Option<Reaction> {
    let now = chrono::Local::now().timestamp();
    let last: Option<i64> = ctx
        .runtime
        .db
        .query_row(
            "SELECT MAX(timestamp) FROM events WHERE domain='security'",
            [],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    if let Some(ts) = last {
        let days = (now - ts) / 86400;
        if days > 7 {
            return Some(Reaction {
                rule_id: "security.aging".into(),
                message: format!("Security scan {}d ago — findings may be stale", days),
                context: format!("last_scan:{}d_ago", days),
                priority: 2,
                action: "Run: core security scan".into(),
            });
        }
    }
    None
}

fn eval_checkpoint_stale(_ctx: &AppContext) -> Option<Reaction> {
    let cp_dir = zero_core::paths::checkpoints_dir();
    let latest = std::fs::read_dir(&cp_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("toml"))
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max()?;
    let age = std::time::SystemTime::now()
        .duration_since(latest)
        .unwrap_or_default()
        .as_secs();
    let days = age / 86400;
    if days > 7 {
        Some(Reaction {
            rule_id: "checkpoint.stale".into(),
            message: format!("Last checkpoint {}d ago — consider a snapshot", days),
            context: format!("checkpoint_age:{}d", days),
            priority: 3,
            action: "Run: cpc <name>".into(),
        })
    } else {
        None
    }
}

fn eval_intent_overflow(_ctx: &AppContext) -> Option<Reaction> {
    let count = zero_core::ledger::with_status("in-progress").len();
    if count > 2 {
        Some(Reaction {
            rule_id: "intent.overflow".into(),
            message: format!(
                "{} intents in-progress — focus narrows effectiveness",
                count
            ),
            context: format!("in_progress_count:{}", count),
            priority: 2,
            action: "Run: intent list  — pick one to complete first".into(),
        })
    } else {
        None
    }
}

/// Fires when the doctor run trend is below -1.5. The text is the rule's existing wording.
pub(crate) fn forecast_declining_for(runs: &[i64]) -> Option<Reaction> {
    let trend = crate::domains::doctor::run_trend(runs)?;
    if trend < -1.5 {
        Some(Reaction {
            rule_id: "forecast.declining".into(),
            message: format!(
                "Forecast trend {:.1} — health declining before it hits",
                trend
            ),
            context: format!("trend:{}", trend),
            priority: 1,
            action: "Run: core why suggest  — review what changed".into(),
        })
    } else {
        None
    }
}

fn eval_forecast_declining(ctx: &AppContext) -> Option<Reaction> {
    let mut stmt = ctx
        .runtime
        .db
        .prepare(
            "SELECT payload FROM events WHERE domain='doctor' AND action='run' ORDER BY id DESC LIMIT 10",
        )
        .ok()?;
    let rows = stmt.query_map([], |r| r.get::<_, Option<String>>(0)).ok()?;
    let payloads: Vec<Option<String>> = rows.filter_map(|r| r.ok()).collect();
    let (runs, _) = crate::domains::doctor::run_healths(&payloads);
    forecast_declining_for(&runs)
}

// ── Evaluate all rules ────────────────────────────────────────────────────────

struct GoalContext {
    id: String,
    title: String,
}

fn active_goals(ctx: &AppContext) -> Vec<GoalContext> {
    let mut stmt = match ctx
        .runtime
        .db
        .prepare("SELECT id, title FROM goals WHERE status = 'accepted' ORDER BY id ASC")
    {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    stmt.query_map([], |r| {
        Ok(GoalContext {
            id: r.get(0)?,
            title: r.get(1)?,
        })
    })
    .map(|rows| rows.filter_map(|r| r.ok()).collect())
    .unwrap_or_default()
}

fn goal_context_for(rule_id: &str, goals: &[GoalContext]) -> Option<String> {
    if goals.is_empty() {
        return None;
    }
    // Map rule domains to relevant goal keywords
    let keywords: &[&str] = match rule_id {
        r if r.starts_with("health.") || r == "forecast.declining" => {
            &["stability", "health", "retire", "tool", "core"]
        }
        r if r.starts_with("security.") => &["security", "audit", "hardening"],
        "intent.overflow" => &["intent", "goal", "focus", "retire", "tool"],
        "checkpoint.stale" => &["resilience", "backup", "checkpoint", "snapshot"],
        _ => &[],
    };
    // Find first goal whose title contains any keyword
    for goal in goals {
        let title_lower = goal.title.to_lowercase();
        if keywords.iter().any(|k| title_lower.contains(k)) {
            return Some(format!("{} — {}", goal.id, goal.title));
        }
    }
    // If no keyword match, return first accepted goal as general context
    goals.first().map(|g| format!("{} — {}", g.id, g.title))
}

/// INT-379. The health the doctor measured, or None when it never ran. health.txt was read here
/// before and nothing writes it, so every gate below saw 95 on every machine.
fn current_health(_ctx: &AppContext) -> Option<u32> {
    zero_core::paths::read_health().map(u32::from)
}

fn health_text(health: Option<u32>) -> String {
    match health {
        Some(h) => format!("{h}%"),
        None => "not measured".to_string(),
    }
}

/// Whether the boundary of a rule class is open. Stability rules always fire. The other classes
/// need a measured health: with no doctor run on record their gates stay closed, because nothing
/// shows that the machine is healthy enough for them.
fn rule_allowed(class: Option<&RuleClass>, health: Option<u32>) -> bool {
    match class {
        Some(RuleClass::Stability) => true,
        Some(RuleClass::Maintenance) => health.is_some_and(|h| h >= 80),
        Some(RuleClass::Expansion) => health.is_some_and(|h| h >= 95),
        None => health.is_some_and(|h| h >= 80),
    }
}

fn evaluate_all(ctx: &AppContext) -> Vec<Reaction> {
    let evaluators: Vec<fn(&AppContext) -> Option<Reaction>> = vec![
        eval_health_advisory,
        eval_health_stale,
        eval_security_aging,
        eval_checkpoint_stale,
        eval_intent_overflow,
        eval_forecast_declining,
    ];

    let all_rules = rules();
    let toml_overrides = load_toml_overrides(&ctx.core_root);
    let health = current_health(ctx);
    let mut fired = vec![];

    for eval in evaluators {
        if let Some(mut reaction) = eval(ctx) {
            // Boundary gate — Rule 3
            let rule = all_rules.iter().find(|r| r.id == reaction.rule_id.as_str());
            let allowed = rule_allowed(rule.map(|r| &r.class), health);
            if !allowed {
                continue;
            }

            // Check if disabled in TOML
            let toml = toml_overrides.iter().find(|r| r.id == reaction.rule_id);
            if let Some(t) = toml {
                if t.enabled == Some(false) {
                    continue;
                }
                if let Some(p) = t.priority {
                    reaction.priority = p;
                }
            }

            // Cooldown
            let base_cooldown = rule.map(|r| r.cooldown_s).unwrap_or(1800);
            let cooldown = toml
                .and_then(|t| t.cooldown_m)
                .map(|m| m * 60)
                .unwrap_or(base_cooldown);
            if !is_on_cooldown(ctx, &reaction.rule_id, cooldown) {
                fired.push(reaction);
            }
        }
    }

    // Apply decay — suppress rules that fired long ago and were ignored
    let discipline = load_discipline(&ctx.core_root);
    let fired: Vec<Reaction> = fired
        .into_iter()
        .filter(|reaction| {
            let disc = discipline.iter().find(|d| d.rule_id == reaction.rule_id);
            let decay_h = disc.and_then(|d| d.decay_after_h).unwrap_or(48.0);
            !is_decayed(ctx, &reaction.rule_id, decay_h)
        })
        .collect();

    let mut fired = fired;
    fired.sort_by_key(|r| r.priority);
    fired
}

// ── CLI commands ──────────────────────────────────────────────────────────────

pub fn enable(ctx: &AppContext, id: &str) -> CoreResult<()> {
    toggle_rule(ctx, id, true)
}

pub fn disable(ctx: &AppContext, id: &str) -> CoreResult<()> {
    toggle_rule(ctx, id, false)
}

fn toggle_rule(_ctx: &AppContext, id: &str, enabled: bool) -> CoreResult<()> {
    let dir = zero_core::paths::reactions_dir();

    let mut found = false;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                if !text.contains(&format!("id = \"{}\"", id)) {
                    continue;
                }
                // Parse line by line, track which [[rule]] block we are in
                let mut out = String::new();
                let mut current_id = String::new();
                let mut patched = false;
                for line in text.lines() {
                    let trimmed = line.trim();
                    if trimmed == "[[rule]]" {
                        current_id = String::new();
                    } else if let Some(val) = trimmed.strip_prefix("id = \"") {
                        current_id = val.trim_end_matches('"').to_string();
                    } else if trimmed.starts_with("enabled = ") && current_id == id {
                        out.push_str(&format!("enabled = {}\n", enabled));
                        patched = true;
                        continue;
                    }
                    out.push_str(line);
                    out.push('\n');
                }
                if patched {
                    std::fs::write(&path, out).ok();
                    found = true;
                    break;
                }
            }
        }
    }

    if found {
        let state = if enabled {
            "enabled".bright_green()
        } else {
            "disabled".yellow()
        };
        println!("  {} rule {} {}", "✅".normal(), id.bright_white(), state);
    } else {
        println!(
            "  {} rule '{}' not found in runtime/reactions/",
            "✗".bright_red(),
            id
        );
        println!("  Rules must exist in a TOML file to be toggled");
    }
    Ok(())
}

pub fn add(
    _ctx: &AppContext,
    id: &str,
    description: &str,
    priority: u8,
    cooldown_m: i64,
) -> CoreResult<()> {
    let path = zero_core::paths::reactions_config();

    let entry = format!(
        "\n[[rule]]\nid = \"{}\"\ndescription = \"{}\"\npriority = {}\ncooldown_m = {}\nenabled = true\n",
        id, description, priority, cooldown_m
    );

    // Append to custom.toml
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(&path, format!("{}{}", existing, entry))
        .map_err(|e| crate::errors::CoreError::Runtime(e.to_string()))?;

    println!(
        "  {} rule added → {}",
        "✅".normal(),
        id.bright_green().bold()
    );
    println!("  {} runtime/reactions/custom.toml", "→".dimmed());
    println!("  {} core react run  — to evaluate now", "hint:".dimmed());
    Ok(())
}

pub fn rules_list(ctx: &AppContext) -> CoreResult<()> {
    let toml_overrides = load_toml_overrides(&ctx.core_root);
    let all_rules = rules();

    println!("{}", "Reaction Rules — Full Registry".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    for rule in &all_rules {
        let toml = toml_overrides.iter().find(|r| r.id == rule.id);
        let enabled = toml.and_then(|t| t.enabled).unwrap_or(true);
        let cooldown = toml
            .and_then(|t| t.cooldown_m)
            .unwrap_or(rule.cooldown_s / 60);
        let priority = toml.and_then(|t| t.priority).unwrap_or(rule.priority);

        let status = if enabled {
            "✅ enabled".green().to_string()
        } else {
            "○ disabled".dimmed().to_string()
        };

        let priority_icon = match priority {
            1 => "🔴",
            2 => "🟡",
            _ => "🟢",
        };

        println!(
            "  {} {}  {}  cooldown: {}m",
            priority_icon,
            rule.id.bright_white(),
            status,
            cooldown.to_string().dimmed(),
        );
        println!("    {}", rule.description.dimmed());
        println!();
    }

    // Show any custom rules
    let custom_path = zero_core::paths::reactions_config();
    if custom_path.exists() {
        if let Ok(text) = std::fs::read_to_string(&custom_path) {
            if let Ok(parsed) = toml::from_str::<TomlRuleFile>(&text) {
                if let Some(custom_rules) = parsed.rule {
                    if !custom_rules.is_empty() {
                        println!("  {}", "Custom rules:".dimmed());
                        for r in &custom_rules {
                            let enabled = r.enabled.unwrap_or(true);
                            let status = if enabled {
                                "✅ enabled".green().to_string()
                            } else {
                                "○ disabled".dimmed().to_string()
                            };
                            println!("  🔧 {}  {}", r.id.bright_white(), status,);
                            if let Some(ref d) = r.description {
                                println!("    {}", d.dimmed());
                            }
                            println!();
                        }
                    }
                }
            }
        }
    }

    println!("{}", "━".repeat(52).dimmed());
    println!(
        "  {} core react enable/disable <id>  — toggle a rule",
        "hint:".dimmed()
    );
    Ok(())
}

pub fn bounds(ctx: &AppContext) -> CoreResult<()> {
    let health = current_health(ctx);

    println!("{}", "Reaction Boundaries".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    let gate_status = |threshold: u32, _label: &str| match health {
        Some(h) if h >= threshold => format!("✅ OPEN  (health {}% ≥ {}%)", h, threshold)
            .green()
            .to_string(),
        Some(h) => format!("🔒 CLOSED (health {}% < {}%)", h, threshold)
            .yellow()
            .to_string(),
        None if threshold == 0 => "✅ OPEN  (needs no health)".green().to_string(),
        None => "🔒 CLOSED (health not measured)".yellow().to_string(),
    };

    println!(
        "  {} Current health: {}",
        "📊".normal(),
        match health {
            Some(h) if h >= 95 => health_text(health).bright_green(),
            Some(h) if h >= 80 => health_text(health).yellow(),
            Some(_) => health_text(health).bright_red(),
            None => health_text(health).dimmed(),
        }
    );
    println!();
    println!(
        "  {} Stability rules  (health.*, forecast.*)  {}",
        "🔴".normal(),
        gate_status(0, "0")
    );
    println!("     Always active — fire regardless of health");
    println!();
    println!(
        "  {} Maintenance rules (security.*, intent.*)  {}",
        "🟡".normal(),
        gate_status(80, "80")
    );
    println!("     Require health ≥ 80% to fire");
    println!();
    println!(
        "  {} Expansion rules  (checkpoint.*)  {}",
        "🟢".normal(),
        gate_status(95, "95")
    );
    println!("     Require health ≥ 95% to fire");
    println!();
    println!("{}", "━".repeat(52).dimmed());

    // Rule 1 — No reactions outside goal scope
    println!(
        "  {} Rule 1: Reactions bounded by accepted v9 goals",
        "🛡️ ".normal()
    );
    println!(
        "  {} Rule 2: Reactions propose, never execute",
        "🛡️ ".normal()
    );
    println!(
        "  {} Rule 3: Stability gates enforced in code",
        "🛡️ ".normal()
    );
    println!(
        "  {} Rule 4: Discipline (cooldown/decay) non-optional",
        "🛡️ ".normal()
    );
    println!();

    Ok(())
}

pub fn audit(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let health = current_health(ctx);
    let all_rules = rules();
    let toml_overrides = load_toml_overrides(&ctx.core_root);
    let goals = active_goals(ctx);
    let now = chrono::Local::now().timestamp();

    println!("{}", "Reaction Audit".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();
    println!("  Health: {}  Goals: {}", health_text(health), goals.len());
    println!();

    for rule in &all_rules {
        let toml = toml_overrides.iter().find(|r| r.id == rule.id);
        let enabled = toml.and_then(|t| t.enabled).unwrap_or(true);

        let boundary_ok = rule_allowed(Some(&rule.class), health);

        let cooldown_s = toml
            .and_then(|t| t.cooldown_m)
            .map(|m| m * 60)
            .unwrap_or(rule.cooldown_s);
        let last_fired: Option<i64> = ctx
            .runtime
            .db
            .query_row(
                "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
                rusqlite::params![rule.id],
                |r| r.get(0),
            )
            .ok();
        let on_cooldown = last_fired.map(|ts| now - ts < cooldown_s).unwrap_or(false);

        let class_label = match &rule.class {
            RuleClass::Stability => "stability  ",
            RuleClass::Maintenance => "maintenance",
            RuleClass::Expansion => "expansion  ",
        };

        let state = if !enabled {
            "○ disabled".dimmed().to_string()
        } else if !boundary_ok {
            "🔒 gated  ".yellow().to_string()
        } else if on_cooldown {
            "🔵 cooldown".dimmed().to_string()
        } else {
            "✅ ready   ".green().to_string()
        };

        println!(
            "  {} {} [{}]  {}",
            state,
            rule.id.bright_white(),
            class_label.dimmed(),
            goal_context_for(rule.id, &goals)
                .map(|g| format!("→ {}", g))
                .unwrap_or_default()
                .dimmed(),
        );
    }

    println!();
    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

pub fn story(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let today = chrono::Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp();

    let mut stmt = ctx.runtime.db.prepare(
        "SELECT id, rule_id, triggered_at, message, context
         FROM reaction_log
         WHERE triggered_at >= ?1
         ORDER BY triggered_at ASC",
    )?;

    let rows: Vec<(i64, String, i64, String, String)> = stmt
        .query_map(rusqlite::params![today], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .filter_map(|r| r.ok())
        .collect();

    println!("{}", "Reaction Story — Today".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    if rows.is_empty() {
        println!("  {} No reactions fired today", "○".dimmed());
        println!("  Project 0 has been quiet — run: core react run");
        println!();
        println!("{}", "━".repeat(52).dimmed());
        return Ok(());
    }

    let goals = active_goals(ctx);
    println!(
        "  {} reaction(s) today  •  {} active goal(s)",
        rows.len().to_string().bright_white(),
        goals.len().to_string().dimmed(),
    );
    println!();

    for (i, (id, rule_id, ts, message, _context)) in rows.iter().enumerate() {
        let time = chrono::DateTime::from_timestamp(*ts, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();

        let all_rules = rules();
        let rule = all_rules.iter().find(|r| r.id == rule_id.as_str());
        let priority_icon = match rule.map(|r| r.priority) {
            Some(1) => "🔴",
            Some(2) => "🟡",
            _ => "🟢",
        };

        let class_label = match rule.map(|r| &r.class) {
            Some(RuleClass::Stability) => "stability",
            Some(RuleClass::Maintenance) => "maintenance",
            Some(RuleClass::Expansion) => "expansion",
            None => "unknown",
        };

        // Narrative sentence
        let narrative = match rule_id.as_str() {
            "health.advisory" => "Project 0 noticed health declining across recent runs.",
            "health.stale" => "Project 0 detected no health check in over a day.",
            "security.aging" => "Project 0 flagged aging security scan data.",
            "checkpoint.stale" => "Project 0 suggested a snapshot — no checkpoint recently.",
            "intent.overflow" => "Project 0 detected too many intents in flight simultaneously.",
            "forecast.declining" => "Project 0 saw the health forecast trending downward.",
            _ => "Project 0 detected a condition worth surfacing.",
        };

        println!(
            "  {} {}  {} #{} [{}]",
            priority_icon,
            time.dimmed(),
            rule_id.bright_white(),
            id,
            class_label.dimmed(),
        );
        println!("     {}", narrative.dimmed());
        println!("     {}", message.white());

        if let Some(goal) = goal_context_for(rule_id, &goals) {
            println!("     {} {}", "🎯".dimmed(), goal.dimmed());
        }

        if i < rows.len() - 1 {
            println!();
        }
    }

    println!();
    println!("{}", "━".repeat(52).dimmed());

    // Summary sentence
    let high_count = rows
        .iter()
        .filter(|(_, rule_id, _, _, _)| {
            rules()
                .iter()
                .find(|r| r.id == rule_id.as_str())
                .map(|r| r.priority == 1)
                .unwrap_or(false)
        })
        .count();

    if high_count > 0 {
        println!(
            "  {} {} high-priority signal(s) today — review recommended",
            "⚠️ ".yellow(),
            high_count
        );
    } else {
        println!(
            "  {} Low-priority day — signals within normal range",
            "✅".green()
        );
    }
    println!();

    Ok(())
}

#[derive(Debug, serde::Deserialize)]
struct DisciplineRule {
    rule_id: String,
    decay_after_h: Option<f64>,
    coalesce: Option<bool>,
    escalate_if: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct DisciplineFile {
    discipline: Option<Vec<DisciplineRule>>,
}

fn load_discipline(_core_root: &str) -> Vec<DisciplineRule> {
    let path = zero_core::paths::runtime_dir().join("reaction-discipline.toml");
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| toml::from_str::<DisciplineFile>(&text).ok())
        .and_then(|f| f.discipline)
        .unwrap_or_default()
}

fn is_decayed(ctx: &AppContext, rule_id: &str, decay_after_h: f64) -> bool {
    let decay_s = (decay_after_h * 3600.0) as i64;
    let now = chrono::Local::now().timestamp();
    // Check if rule fired within decay window — if it did and we are past decay, suppress
    ctx.runtime
        .db
        .query_row(
            "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
            rusqlite::params![rule_id],
            |r| r.get::<_, i64>(0),
        )
        .ok()
        .map(|last| {
            let elapsed = now - last;
            // Decayed: fired more than decay_after_h ago — suppress silently
            elapsed > decay_s
        })
        .unwrap_or(false)
}

pub fn coalesce(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let discipline = load_discipline(&ctx.core_root);
    let all_rules = rules();
    let toml_overrides = load_toml_overrides(&ctx.core_root);
    let now = chrono::Local::now().timestamp();

    println!("{}", "Reaction Coalesce — Grouped Signals".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    let mut coalesce_groups: std::collections::HashMap<&str, Vec<String>> =
        std::collections::HashMap::new();

    for rule in &all_rules {
        let disc = discipline.iter().find(|d| d.rule_id == rule.id);
        if disc.and_then(|d| d.coalesce).unwrap_or(false) {
            // Check if this rule has a pending (fired but within cooldown) signal
            let last: Option<i64> = ctx
                .runtime
                .db
                .query_row(
                    "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
                    rusqlite::params![rule.id],
                    |r| r.get(0),
                )
                .ok();

            if let Some(ts) = last {
                let toml = toml_overrides.iter().find(|r| r.id == rule.id);
                let cooldown = toml
                    .and_then(|t| t.cooldown_m)
                    .map(|m| m * 60)
                    .unwrap_or(rule.cooldown_s);
                if now - ts < cooldown {
                    // Still on cooldown — coalescing candidate
                    let group = match rule.class {
                        RuleClass::Stability => "health",
                        RuleClass::Maintenance => "maintenance",
                        RuleClass::Expansion => "expansion",
                    };
                    coalesce_groups
                        .entry(group)
                        .or_default()
                        .push(rule.id.to_string());
                }
            }
        }
    }

    if coalesce_groups.is_empty() {
        println!(
            "  {} No coalescing candidates — no batched signals pending",
            "○".dimmed()
        );
    } else {
        for (group, rule_ids) in &coalesce_groups {
            println!("  {} group: {}", "📦".normal(), group.bright_white());
            for id in rule_ids {
                println!("    {} {}", "→".dimmed(), id.cyan());
            }
            println!();
        }
        println!(
            "  {} These signals would surface together in one notification",
            "hint:".dimmed()
        );
    }

    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

pub fn discipline_show(ctx: &AppContext) -> CoreResult<()> {
    let discipline = load_discipline(&ctx.core_root);
    let all_rules = rules();
    let now = chrono::Local::now().timestamp();

    println!("{}", "Reaction Discipline — Config".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    for rule in &all_rules {
        let disc = discipline.iter().find(|d| d.rule_id == rule.id);

        let decay_h = disc.and_then(|d| d.decay_after_h).unwrap_or(24.0);
        let coalesce = disc.and_then(|d| d.coalesce).unwrap_or(false);
        let escalate = disc.and_then(|d| d.escalate_if.as_deref()).unwrap_or("—");

        // Check decay status
        let last: Option<i64> = ctx
            .runtime
            .db
            .query_row(
                "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
                rusqlite::params![rule.id],
                |r| r.get(0),
            )
            .ok();

        let decay_status = match last {
            Some(ts) => {
                let elapsed_h = (now - ts) as f64 / 3600.0;
                if elapsed_h > decay_h {
                    format!("⏱  decayed ({:.1}h > {:.0}h)", elapsed_h, decay_h)
                        .dimmed()
                        .to_string()
                } else {
                    format!("✅ active  ({:.1}h of {:.0}h)", elapsed_h, decay_h)
                        .green()
                        .to_string()
                }
            }
            None => "✅ never fired".green().to_string(),
        };

        println!(
            "  {}  decay: {}h  coalesce: {}  escalate: {}",
            rule.id.bright_white(),
            decay_h.to_string().cyan(),
            if coalesce {
                "yes".green().to_string()
            } else {
                "no".dimmed().to_string()
            },
            escalate.dimmed(),
        );
        println!("    {}", decay_status);
        println!();
    }

    println!("{}", "━".repeat(52).dimmed());
    println!(
        "  {} Edit: runtime/reaction-discipline.toml",
        "hint:".dimmed()
    );
    Ok(())
}

pub fn list(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let all_rules = rules();
    let now = chrono::Local::now().timestamp();

    println!("{}", "Reaction Rules".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    for rule in &all_rules {
        let last_fired: Option<i64> = ctx
            .runtime
            .db
            .query_row(
                "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
                params![rule.id],
                |r| r.get(0),
            )
            .ok();

        let status = match last_fired {
            Some(ts) if (now - ts) < rule.cooldown_s => {
                let remaining = rule.cooldown_s - (now - ts);
                format!("🔵 cooldown {}m", remaining / 60)
                    .dimmed()
                    .to_string()
            }
            Some(ts) => {
                let ago = (now - ts) / 60;
                format!("✅ ready  (last fired {}m ago)", ago)
                    .green()
                    .to_string()
            }
            None => "✅ ready  (never fired)".green().to_string(),
        };

        let priority_icon = match rule.priority {
            1 => "🔴".to_string(),
            2 => "🟡".to_string(),
            _ => "🟢".to_string(),
        };

        println!("  {} {}  {}", priority_icon, rule.id.bright_white(), status,);
        println!(
            "    {}  cooldown: {}m",
            rule.description.dimmed(),
            (rule.cooldown_s / 60).to_string().dimmed(),
        );
        println!();
    }

    println!("{}", "━".repeat(52).dimmed());
    println!(
        "  {} core react run  — evaluate all rules now",
        "hint:".dimmed()
    );
    Ok(())
}

pub fn run(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    println!("{}", "Reaction Engine — Evaluating".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    let fired = evaluate_all(ctx);

    if fired.is_empty() {
        println!(
            "  {} No reactions triggered — Project 0 is stable",
            "✅".green()
        );
        println!("  All rules within bounds or on cooldown");
    } else {
        let goals = active_goals(ctx);
        println!(
            "  {} reaction(s) triggered",
            fired.len().to_string().bright_white()
        );
        if !goals.is_empty() {
            println!(
                "  {} {} active goal(s) in scope",
                "🎯".normal(),
                goals.len().to_string().dimmed(),
            );
        }
        println!();

        for r in &fired {
            let icon = match r.priority {
                1 => "🔴",
                2 => "🟡",
                _ => "🟢",
            };
            println!("  {}  {}", icon, r.message.bright_white());
            println!("      {} {}", "→".dimmed(), r.action.cyan());

            // Goal context enrichment
            if let Some(goal) = goal_context_for(&r.rule_id, &goals) {
                println!(
                    "      {} {}",
                    "🎯 goal:".dimmed(),
                    goal.bright_white().dimmed()
                );
            }
            println!();

            let _ = record_fired(ctx, &r.rule_id, &r.message, &r.context);
        }
    }

    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

pub fn history(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let mut stmt = ctx.runtime.db.prepare(
        "SELECT id, rule_id, triggered_at, message FROM reaction_log
         ORDER BY triggered_at DESC LIMIT 20",
    )?;

    let rows: Vec<(i64, String, i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .filter_map(|r| r.ok())
        .collect();

    println!("{}", "Reaction History".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    if rows.is_empty() {
        println!("  {} No reactions fired yet", "○".dimmed());
        println!("  Run: core react run");
        return Ok(());
    }

    for (id, rule_id, ts, message) in &rows {
        let time = chrono::DateTime::from_timestamp(*ts, 0)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        println!(
            "  {} {:6}  {}  {}",
            id.to_string().dimmed(),
            time.dimmed(),
            rule_id.bright_white(),
            message.dimmed(),
        );
    }

    println!();
    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

pub fn explain(ctx: &AppContext, id: &str) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let id_num: i64 = id.trim_start_matches('#').parse().unwrap_or(0);

    let row: Option<(String, i64, String, String)> = ctx
        .runtime
        .db
        .query_row(
            "SELECT rule_id, triggered_at, message, context FROM reaction_log WHERE id = ?1",
            params![id_num],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok();

    println!("{}", format!("Reaction {} — Explain", id).cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    match row {
        None => {
            println!("  {} Reaction #{} not found", "✗".bright_red(), id);
            println!("  Run: core react history  — to see valid IDs");
        }
        Some((rule_id, ts, message, context)) => {
            let time = chrono::DateTime::from_timestamp(ts, 0)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();

            let all_rules = rules();
            let rule = all_rules.iter().find(|r| r.id == rule_id.as_str());

            println!("  {}     #{}", "ID:".dimmed(), id);
            println!("  {}   {}", "Rule:".dimmed(), rule_id.bright_white());
            println!("  {}   {}", "Fired:".dimmed(), time.bright_white());
            println!();
            println!("  {}  {}", "Signal:".dimmed(), message.bright_white());
            println!();

            if let Some(r) = rule {
                println!("  {}  {}", "Rule def:".dimmed(), r.description.dimmed());
                println!(
                    "  {}  {}m",
                    "Cooldown:".dimmed(),
                    (r.cooldown_s / 60).to_string().dimmed()
                );
                let priority_label = match r.priority {
                    1 => "HIGH 🔴",
                    2 => "MEDIUM 🟡",
                    _ => "LOW 🟢",
                };
                println!("  {} {}", "Priority:".dimmed(), priority_label);
            }
            println!();
            println!("  {}  {}", "Context:".dimmed(), context.dimmed());
        }
    }

    println!();
    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

pub fn discipline(ctx: &AppContext) -> CoreResult<()> {
    ensure_tables(ctx)?;
    let now = chrono::Local::now().timestamp();
    let all_rules = rules();

    println!("{}", "Reaction Discipline — Cooldown Status".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());
    println!();

    let mut any_active = false;
    for rule in &all_rules {
        let last: Option<i64> = ctx
            .runtime
            .db
            .query_row(
                "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
                params![rule.id],
                |r| r.get(0),
            )
            .ok();

        if let Some(ts) = last {
            let elapsed = now - ts;
            if elapsed < rule.cooldown_s {
                any_active = true;
                let remaining = rule.cooldown_s - elapsed;
                println!(
                    "  🔵 {}  {}m remaining",
                    rule.id.bright_white(),
                    (remaining / 60).to_string().cyan(),
                );
            }
        }
    }

    if !any_active {
        println!(
            "  {} No active cooldowns — all rules ready to fire",
            "✅".green()
        );
    }

    println!();
    println!("{}", "━".repeat(52).dimmed());
    Ok(())
}

/// INT-379. The boundaries and the audit show the health the doctor measured, or "not measured".
/// Without a measured health the gates that need one stay closed.
#[cfg(test)]
mod int379_tests {
    use super::*;
    use crate::domains::int378_support::scratch_ctx;
    use crate::domains::int379_support as s;
    use rusqlite::Connection;

    #[test]
    fn int379_reaction_bounds_close_the_health_gates_when_not_measured() {
        if !s::in_child() {
            let text = s::run_child(
                module_path!(),
                "int379_reaction_bounds_close_the_health_gates_when_not_measured",
            );
            assert!(text.contains("Current health: not measured"), "{text}");
            assert!(text.contains("CLOSED (health not measured)"), "{text}");
            assert!(!text.contains("health 95%"), "{text}");
            assert!(!text.contains("Current health: 95"), "{text}");
            return;
        }
        let ctx = scratch_ctx(Connection::open_in_memory().unwrap());
        bounds(&ctx).unwrap();
    }

    #[test]
    fn int379_reaction_bounds_use_the_measured_health() {
        if !s::in_child() {
            let text = s::run_child(
                module_path!(),
                "int379_reaction_bounds_use_the_measured_health",
            );
            assert!(text.contains("Current health: 80%"), "{text}");
            assert!(text.contains("OPEN  (health 80% \u{2265} 80%)"), "{text}");
            assert!(text.contains("CLOSED (health 80% < 95%)"), "{text}");
            return;
        }
        s::set_health(Some(80));
        let ctx = scratch_ctx(Connection::open_in_memory().unwrap());
        bounds(&ctx).unwrap();
    }

    #[test]
    fn int379_reaction_audit_says_not_measured_without_a_doctor_run() {
        if !s::in_child() {
            let text = s::run_child(
                module_path!(),
                "int379_reaction_audit_says_not_measured_without_a_doctor_run",
            );
            assert!(text.contains("Health: not measured"), "{text}");
            assert!(!text.contains("Health: 95%"), "{text}");
            return;
        }
        let ctx = scratch_ctx(Connection::open_in_memory().unwrap());
        audit(&ctx).unwrap();
    }
}

/// INT-379. The boundary of each rule class, with and without a measured health.
#[cfg(test)]
mod int379_gate_tests {
    use super::*;

    #[test]
    fn int379_reaction_stability_rules_fire_whatever_the_health() {
        for h in [None, Some(0), Some(50), Some(100)] {
            assert!(rule_allowed(Some(&RuleClass::Stability), h), "{h:?}");
        }
    }

    #[test]
    fn int379_reaction_gates_that_need_health_stay_closed_when_not_measured() {
        assert!(!rule_allowed(Some(&RuleClass::Maintenance), None));
        assert!(!rule_allowed(Some(&RuleClass::Expansion), None));
        assert!(!rule_allowed(None, None));
    }

    #[test]
    fn int379_reaction_gates_open_at_their_thresholds() {
        assert!(!rule_allowed(Some(&RuleClass::Maintenance), Some(79)));
        assert!(rule_allowed(Some(&RuleClass::Maintenance), Some(80)));
        assert!(!rule_allowed(Some(&RuleClass::Expansion), Some(94)));
        assert!(rule_allowed(Some(&RuleClass::Expansion), Some(95)));
        assert!(rule_allowed(None, Some(80)));
    }
}

#[cfg(test)]
mod int391_reaction_tests {
    use super::*;
    use crate::domains::int378_support::{events_table, scratch_ctx};
    use rusqlite::Connection;

    #[test]
    fn int391_f0076_advisory_skips_a_run_without_health() {
        let db = Connection::open_in_memory().unwrap();
        events_table(&db);
        let payloads = [
            r#"{"detail":{"health":90}}"#,
            r#"{"detail":{"health":90}}"#,
            r#"{"detail":{"passed":1}}"#,
            r#"{"detail":{"passed":2}}"#,
            r#"{"detail":{"passed":3}}"#,
        ];
        for payload in payloads {
            let sql = [
                "INSERT",
                " INTO",
                " events ",
                "(domain, action, payload, timestamp) VALUES ('doctor', 'run', ?1, 1)",
            ]
            .concat();
            db.execute(&sql, rusqlite::params![payload]).unwrap();
        }
        let ctx = scratch_ctx(db);
        let got = eval_health_advisory(&ctx);
        let message = got.map(|r| r.message).unwrap_or_default();
        assert!(
            message.contains("2/2"),
            "two measured readings should advise on those two only: {message}"
        );
        assert!(
            !message.contains("2/5") && !message.contains("95, 95"),
            "unread runs were counted: {message}"
        );
    }
}

#[cfg(test)]
mod int393_tests {
    use super::{evaluate_all, forecast_declining_for};
    use crate::domains::events::EventWriter;
    use crate::domains::int378_support::{events_table, scratch_ctx};
    use crate::domains::int379_support as support;

    #[test]
    fn int393_f0015_a_falling_history_fires_the_rule() {
        let runs = [80, 92, 92, 98, 98, 98, 98, 98, 98, 98];
        let got = forecast_declining_for(&runs).expect("a trend of -10 fires");
        assert_eq!(got.rule_id, "forecast.declining");
        assert!(
            got.message.contains("Forecast trend -10.0"),
            "{}",
            got.message
        );
    }

    #[test]
    fn int393_f0015_the_rule_reads_the_doctor_run_events() {
        if !support::in_child() {
            let text = support::run_child(
                module_path!(),
                "int393_f0015_the_rule_reads_the_doctor_run_events",
            );
            assert!(
                text.contains("forecast.declining"),
                "the rule did not fire from the doctor run events: {text}"
            );
            return;
        }
        let db = rusqlite::Connection::open_in_memory().unwrap();
        events_table(&db);
        let writer = EventWriter::new(&db);
        for health in [98, 98, 98, 98, 98, 98, 98, 92, 92, 80] {
            let payload = format!(r#"{{"health":{health},"passed":1,"warnings":0,"failed":0}}"#);
            writer.write("doctor", "run", "core doctor run", "ok", Some(&payload));
        }
        let ctx = scratch_ctx(db);
        let fired: Vec<String> = evaluate_all(&ctx).into_iter().map(|r| r.rule_id).collect();
        println!("{}", fired.join(","));
    }

    #[test]
    fn int393_f0015_a_flat_history_does_not_fire() {
        assert!(forecast_declining_for(&[98; 10]).is_none());
    }

    #[test]
    fn int393_f0015_three_runs_do_not_fire() {
        assert!(forecast_declining_for(&[80, 80, 80]).is_none());
    }

    #[test]
    fn int393_f0015_a_rising_history_does_not_fire() {
        assert!(forecast_declining_for(&[98, 98, 98, 80, 80, 80, 70, 70, 70, 70]).is_none());
    }
}
