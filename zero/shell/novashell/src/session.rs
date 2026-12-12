// NovaShell — Session Memory
// INT-135 Pillar 1: The shell remembers where you left off.
//
// Reads from state.db:
//   - Last session timestamp
//   - Commit count at last session
//   - Last focused intent
//
// Produces: a personalized welcome message based on what changed.

use colored::*;

pub struct SessionMemory {
    pub last_commit_count: u64,
    pub current_commit_count: u64,
    #[allow(dead_code)]
    pub last_intent: Option<String>,
    pub last_session_ts: Option<i64>,
}

impl SessionMemory {
    pub fn load(core_root: &str, db: &crate::db::StateDb) -> Option<Self> {
        let conn = &db.conn;

        // Ensure session_state table exists
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS session_state (
                key TEXT PRIMARY KEY,
                value TEXT
            )
        ",
        )
        .ok()?;

        // Read last session data
        let last_commits: u64 = conn
            .query_row(
                "SELECT value FROM session_state WHERE key='last_commit_count'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);

        let last_intent: Option<String> = conn
            .query_row(
                "SELECT value FROM session_state WHERE key='last_intent'",
                [],
                |r| r.get(0),
            )
            .ok();

        let last_ts: Option<i64> = conn
            .query_row(
                "SELECT value FROM session_state WHERE key='last_session_ts'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| v.parse().ok());

        // Read current commit count — live from git
        let current_commits: u64 = std::process::Command::new("git")
            .args(["-C", core_root, "rev-list", "--count", "HEAD"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);

        Some(SessionMemory {
            last_commit_count: last_commits,
            current_commit_count: current_commits,
            last_intent,
            last_session_ts: last_ts,
        })
    }

    pub fn save(core_root: &str, current_intent: Option<&str>, db: &crate::db::StateDb) {
        {
            let conn = &db.conn;
            let _ = conn.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS session_state (
                    key TEXT PRIMARY KEY,
                    value TEXT
                )
            ",
            );

            let commits = std::process::Command::new("git")
                .args(["-C", core_root, "rev-list", "--count", "HEAD"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "0".to_string());
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs().to_string())
                .unwrap_or_default();

            let _ = conn.execute(
                "INSERT OR REPLACE INTO session_state (key, value) VALUES ('last_commit_count', ?1)",
                rusqlite::params![commits]
            );
            let _ = conn.execute(
                "INSERT OR REPLACE INTO session_state (key, value) VALUES ('last_session_ts', ?1)",
                rusqlite::params![ts],
            );
            // No last_dir is saved: nothing restores it any more (removed 2026-09-24, see main.rs
            // where the restore stood). Rows already in session_state are left alone -- a stale row
            // is harmless now, and deleting state is not this change.
            if let Some(intent) = current_intent {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO session_state (key, value) VALUES ('last_intent', ?1)",
                    rusqlite::params![intent],
                );
            }
        }
    }

    pub fn days_since(&self) -> Option<u64> {
        let ts = self.last_session_ts?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs() as i64;
        Some(((now - ts) / 86400) as u64)
    }

    pub fn hours_since(&self) -> Option<u64> {
        let ts = self.last_session_ts?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs() as i64;
        Some(((now - ts) / 3600) as u64)
    }

    pub fn new_commits(&self) -> u64 {
        self.current_commit_count
            .saturating_sub(self.last_commit_count)
    }
}

// ── Read active intents from filesystem ──────────────────────────────────────────

// INT-230: scanned future/ for `status: in-progress`, but cistart moves a
// started intent into in-progress/ -- so this returned an empty list for as
// long as that move has existed. The adapter reads the lifecycle folders.
fn active_intents(_core_root: &str) -> Vec<String> {
    let mut intents: Vec<String> = match crate::core_integration::ledger() {
        Some(l) => l.active().iter().map(|i| format!("INT-{}", i.id)).collect(),
        None => vec![],
    };
    intents.sort();
    intents
}

// ── Render session memory message ─────────────────────────────────────────────

// ── Shell Personality Modes — Pillar 2 ───────────────────────────────────────

#[derive(Debug, PartialEq)]
pub enum ShellMode {
    Recovery,  // health < 95% — calm, methodical
    Streak,    // 5+ commits since last session — encouraging
    Idle,      // 2+ days away — gentle reorientation
    Milestone, // 0 in-progress intents — something just completed
    Focused,   // normal, active work session
}

// The binary's welcome goes through render_with_health. This wrapper stays
// so a caller asks for the banner's health in one place.
#[allow(dead_code)]
pub fn detect_mode(
    mem: &SessionMemory,
    core_root: &str,
    active_count: usize,
    _db: &crate::db::StateDb,
) -> ShellMode {
    detect_mode_with_health(
        mem,
        core_root,
        active_count,
        crate::core_integration::health().map(u32::from),
    )
}

pub fn detect_mode_with_health(
    mem: &SessionMemory,
    core_root: &str,
    active_count: usize,
    health: Option<u32>,
) -> ShellMode {
    let _ = core_root;
    // The banner reads core_integration::health(). Unknown is not an advisory.

    // Recovery: health degraded. A missing reading is unknown, not degraded.
    if health.is_some_and(|h| h < 95) {
        return ShellMode::Recovery;
    }

    // Idle — long gap
    if let Some(days) = mem.days_since() {
        if days >= 2 {
            return ShellMode::Idle;
        }
    }

    // Streak — lots of commits
    if mem.new_commits() >= 5 && mem.last_commit_count > 0 {
        return ShellMode::Streak;
    }

    // Milestone — no active intents (something just completed)
    if active_count == 0 && mem.last_commit_count > 0 {
        return ShellMode::Milestone;
    }

    ShellMode::Focused
}

// Session truecolor helpers
#[allow(dead_code)]
fn sc(r: u8, g: u8, b: u8, text: &str) -> String {
    format!("\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, text)
}
fn sc_bold(r: u8, g: u8, b: u8, text: &str) -> String {
    format!("\x1b[1m\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, text)
}
fn sc_dim(r: u8, g: u8, b: u8, text: &str) -> String {
    format!("\x1b[2m\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, text)
}

pub fn render(mem: &SessionMemory, core_root: &str, db: &crate::db::StateDb) -> String {
    render_with_health(
        mem,
        core_root,
        db,
        crate::core_integration::health().map(u32::from),
    )
}

pub(crate) fn mode_welcome_text(mode: &ShellMode, mem: &SessionMemory) -> String {
    match mode {
        ShellMode::Recovery => format!(
            "  {} {}",
            "⚕".yellow(),
            "Health advisory — let\'s see what needs attention.".yellow()
        ),
        ShellMode::Streak => format!(
            "  {} {}",
            sc_bold(57, 255, 20, "↺"),
            sc_bold(57, 255, 20, "Strong streak. Project 0 is growing fast.")
        ),
        ShellMode::Idle => {
            if let Some(days) = mem.days_since() {
                format!(
                    "  {} {} {}",
                    sc_bold(50, 220, 255, "↺"),
                    sc_bold(200, 240, 255, &format!("{} days away.", days)),
                    sc_dim(140, 200, 255, "Project 0 waited patiently.")
                )
            } else {
                format!(
                    "  {} {}",
                    sc_bold(50, 220, 255, "↺"),
                    sc_dim(140, 200, 255, "Welcome back.")
                )
            }
        }
        ShellMode::Milestone => format!(
            "  {} {}",
            sc_bold(255, 230, 50, "✦"),
            sc_bold(255, 215, 0, "All intents complete. What grows next?")
        ),
        ShellMode::Focused => {
            if let Some(hours) = mem.hours_since() {
                if hours == 0 {
                    format!(
                        "  {} {}",
                        sc_bold(50, 220, 255, "↺"),
                        sc_dim(140, 200, 255, "Welcome back.")
                    )
                } else if hours < 2 {
                    format!(
                        "  {} {}",
                        "↺".bright_cyan(),
                        "Welcome back — picking up where you left off.".dimmed()
                    )
                } else if hours < 24 {
                    format!(
                        "  {} {}",
                        sc_bold(50, 220, 255, "↺"),
                        sc_dim(
                            140,
                            200,
                            255,
                            &format!("{} hours since last session.", hours)
                        )
                    )
                } else {
                    format!(
                        "  {} {}",
                        sc_bold(50, 220, 255, "↺"),
                        sc_dim(140, 200, 255, "Welcome back.")
                    )
                }
            } else {
                format!(
                    "  {} {}",
                    sc_bold(50, 220, 255, "↺"),
                    sc_dim(140, 200, 255, "Welcome back.")
                )
            }
        }
    }
}

pub fn render_with_health(
    mem: &SessionMemory,
    core_root: &str,
    _db: &crate::db::StateDb,
    health: Option<u32>,
) -> String {
    let mut lines: Vec<String> = vec![];
    let intents = active_intents(core_root);
    let mode = detect_mode_with_health(mem, core_root, intents.len(), health);

    let welcome = mode_welcome_text(&mode, mem);
    lines.push(welcome);

    // Active intents
    if !intents.is_empty() {
        let intent_str = intents
            .iter()
            .map(|i| i.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "  {} {}",
            sc_dim(120, 200, 100, "Working on:"),
            sc_bold(50, 220, 255, &intent_str)
        ));
    }

    // New commits since last session
    let new = mem.new_commits();
    if new > 0 && mem.last_commit_count > 0 {
        lines.push(format!(
            "  {} {} {}",
            sc_dim(120, 200, 100, "Since last session:"),
            sc_bold(57, 255, 20, &new.to_string()),
            if new == 1 {
                sc_dim(120, 200, 100, "new commit")
            } else {
                sc_dim(120, 200, 100, "new commits")
            }
        ));
    }

    // Pillar 3 — momentum detection
    let momentum = detect_momentum(core_root);
    if let Some(mom_str) = render_momentum(&momentum) {
        lines.push(mom_str);
    }

    if lines.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    out
}
// ── Pillar 3 — Momentum Detection ────────────────────────────────────────────

pub struct Momentum {
    pub feat_commits_today: usize,
    pub total_commits_today: usize,
    pub total_commits_week: usize,
}

pub fn detect_momentum(core_root: &str) -> Momentum {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let week_ago = (chrono::Local::now() - chrono::Duration::days(7))
        .format("%Y-%m-%d")
        .to_string();

    // Use git log to count commits
    let today_log = std::process::Command::new("git")
        .args([
            "-C",
            core_root,
            "log",
            "--oneline",
            &format!("--since={} 00:00:00", today),
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let week_log = std::process::Command::new("git")
        .args([
            "-C",
            core_root,
            "log",
            "--oneline",
            &format!("--since={} 00:00:00", week_ago),
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let total_today = today_log.lines().count();
    let feat_today = today_log
        .lines()
        .filter(|l| l.contains("feat:") || l.contains("feat("))
        .count();
    let total_week = week_log.lines().count();

    Momentum {
        feat_commits_today: feat_today,
        total_commits_today: total_today,
        total_commits_week: total_week,
    }
}

pub fn render_momentum(m: &Momentum) -> Option<String> {
    use colored::*;
    // Only show if meaningful activity
    if m.total_commits_today == 0 {
        return None;
    }

    let mut parts: Vec<String> = vec![];

    if m.feat_commits_today >= 5 {
        parts.push(format!(
            "  {} {} feat commits today — {}",
            "🔥".normal(),
            m.feat_commits_today.to_string().bright_green().bold(),
            "strong build session.".dimmed()
        ));
    } else if m.feat_commits_today >= 2 {
        parts.push(format!(
            "  {} {} feat commits today.",
            "⚡".normal(),
            m.feat_commits_today.to_string().bright_green()
        ));
    }

    if m.total_commits_week >= 20 {
        parts.push(format!(
            "  {} {} commits this week — {}",
            "↗".bright_green(),
            m.total_commits_week.to_string().bright_green().bold(),
            "Project 0 is growing fast.".dimmed()
        ));
    } else if m.total_commits_week >= 10 {
        parts.push(format!(
            "  {} {} commits this week.",
            "↗".bright_cyan(),
            m.total_commits_week.to_string().bright_white()
        ));
    }

    if parts.is_empty() && m.total_commits_today > 0 {
        parts.push(format!(
            "  {} {} commit{} today.",
            "○".dimmed(),
            m.total_commits_today.to_string().bright_white(),
            if m.total_commits_today == 1 { "" } else { "s" }
        ));
    }

    if parts.is_empty() {
        return None;
    }
    Some(parts.join("\n"))
}

#[cfg(test)]
mod int388_session_tests {
    use super::*;

    fn quiet_memory() -> SessionMemory {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        SessionMemory {
            last_commit_count: 0,
            current_commit_count: 0,
            last_intent: None,
            last_session_ts: Some(now),
        }
    }

    #[test]
    fn int388_missing_health_is_not_recovery_mode() {
        let mode = detect_mode_with_health(&quiet_memory(), "/tmp/not-a-repo", 1, None);
        assert_ne!(
            mode,
            ShellMode::Recovery,
            "unknown health was treated as Recovery"
        );
    }

    #[test]
    fn int388_missing_health_prints_no_health_advisory() {
        let db = crate::db::StateDb::open_in_memory().unwrap();
        let text = render_with_health(&quiet_memory(), "/tmp/not-a-repo", &db, None);
        assert!(
            !text.contains("Health advisory"),
            "unknown health printed Health advisory: {text}"
        );
    }

    #[test]
    fn int388_health_below_95_is_recovery_and_95_or_above_is_not() {
        let mem = quiet_memory();
        assert_eq!(
            detect_mode_with_health(&mem, "/tmp/not-a-repo", 1, Some(80)),
            ShellMode::Recovery,
            "health 80 was not Recovery"
        );
        assert_ne!(
            detect_mode_with_health(&mem, "/tmp/not-a-repo", 1, Some(95)),
            ShellMode::Recovery,
            "health 95 was Recovery"
        );
        assert_ne!(
            detect_mode_with_health(&mem, "/tmp/not-a-repo", 1, Some(100)),
            ShellMode::Recovery,
            "health 100 was Recovery"
        );
        assert_ne!(
            detect_mode_with_health(&mem, "/tmp/not-a-repo", 1, None),
            ShellMode::Recovery,
            "unknown health was Recovery"
        );
    }
}

#[cfg(test)]
mod int394_tests {
    use super::{mode_welcome_text, render_momentum, Momentum, SessionMemory, ShellMode};

    fn plain(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(ch) = chars.next() {
            if ch == '\u{1b}' {
                if chars.next() == Some('[') {
                    for next in chars.by_ref() {
                        if next.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                continue;
            }
            out.push(ch);
        }
        out
    }

    fn after_icon(s: &str) -> String {
        let text = plain(s);
        let trimmed = text.trim();
        trimmed
            .split_once(' ')
            .map(|(_, rest)| rest.trim().to_string())
            .unwrap_or_default()
    }

    fn mem_with(last: u64, current: u64) -> SessionMemory {
        SessionMemory {
            last_commit_count: last,
            current_commit_count: current,
            last_intent: None,
            last_session_ts: None,
        }
    }

    #[test]
    fn int394_f0207_no_intent_in_progress_is_not_called_complete() {
        let text = mode_welcome_text(&ShellMode::Milestone, &mem_with(0, 0));
        let plain = plain(&text);
        assert!(!plain.contains("complete"), "{plain}");
        assert!(!plain.contains("grows"), "{plain}");
    }

    #[test]
    fn int394_f0207_milestone_says_what_was_measured() {
        let text = mode_welcome_text(&ShellMode::Milestone, &mem_with(0, 0));
        assert_eq!(after_icon(&text), "No intent is in progress.");
    }

    #[test]
    fn int394_f0208_streak_does_not_praise() {
        let text = mode_welcome_text(&ShellMode::Streak, &mem_with(0, 7));
        let body = after_icon(&text);
        assert!(!body.contains("growing"), "{body}");
        assert!(!body.contains("Strong"), "{body}");
        assert!(body.contains('7'), "{body}");
        assert_eq!(body, "7 commits since the last session.");
    }

    #[test]
    fn int394_f0208_momentum_does_not_praise() {
        let text = render_momentum(&Momentum {
            feat_commits_today: 6,
            total_commits_today: 6,
            total_commits_week: 25,
        })
        .unwrap_or_default();
        let body = plain(&text);
        assert!(body.contains("25 commits this week"), "{body}");
        assert!(body.contains("6 feat commits today"), "{body}");
        assert!(!body.contains("growing fast"), "{body}");
        assert!(!body.contains("strong build session"), "{body}");
    }

    #[test]
    fn int394_f0208_momentum_thresholds_are_unchanged() {
        assert!(render_momentum(&Momentum {
            feat_commits_today: 0,
            total_commits_today: 0,
            total_commits_week: 30,
        })
        .is_none());
        let week = plain(
            &render_momentum(&Momentum {
                feat_commits_today: 0,
                total_commits_today: 1,
                total_commits_week: 12,
            })
            .unwrap_or_default(),
        );
        assert!(week.contains("12 commits this week"), "{week}");
        let feat = plain(
            &render_momentum(&Momentum {
                feat_commits_today: 3,
                total_commits_today: 3,
                total_commits_week: 3,
            })
            .unwrap_or_default(),
        );
        assert!(feat.contains("3 feat commits today"), "{feat}");
        let mem = mem_with(0, 0);
        let recovery = plain(&mode_welcome_text(&ShellMode::Recovery, &mem));
        assert!(recovery.contains("Health advisory"), "{recovery}");
        let idle = plain(&mode_welcome_text(&ShellMode::Idle, &mem));
        assert!(idle.contains("Welcome back."), "{idle}");
        let focused = plain(&mode_welcome_text(&ShellMode::Focused, &mem));
        assert!(focused.contains("Welcome back."), "{focused}");
    }
}
