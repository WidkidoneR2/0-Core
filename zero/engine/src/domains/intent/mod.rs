use crate::app::context::AppContext;
use crate::capabilities::Capability;
use crate::errors::CoreResult;
use colored::*;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// INT-300: the bug report -- findings read as a derived report.
pub mod bug;
pub mod finder;
/// INT-266: findings -- one record per file under intents/findings/.
pub mod findings;
/// INT-307: the findings screen. ratatui and crossterm, the same framework as cheat.
pub mod findings_tui;
pub mod folders;
pub mod gates;
/// INT-330: `core intent list --json` and `show --json`.
pub mod ledger_json;
/// INT-330: `core intent panel`.
pub mod panel;
pub mod trace;
/// INT-307: the findings screen's rows, sort, filter, and color.
pub mod view;

#[derive(Debug, Clone)]
pub struct Intent {
    pub id: String,
    pub title: String,
    pub status: String,
    pub date: String,
    pub tags: Vec<String>,
    pub intent_type: String,
    /// INT-213 G10: declared in frontmatter, lowercased on read. Empty means undeclared,
    /// which is different from low -- an undeclared intent has simply never been ranked.
    pub priority: String,
    pub folder: String,
    pub filename: String,
    pub depends_on: Vec<String>,
    pub blocks: Vec<String>,
    pub relates: Vec<String>,
    /// INT-386. Format 3 may declare `fixes: [F-NNNN, ...]`, read the same way as depends_on.
    /// Empty when the line is absent. Close refuses until each id is solved on the branch.
    pub fixes: Vec<String>,
}

impl Intent {
    pub fn status_colored(&self) -> String {
        match self.status.as_str() {
            "complete" => format!("[{}]", "complete".bright_green()),
            "in-progress" => format!("[{}]", "in-progress".bright_yellow()),
            "planned" => format!("[{}]", "planned".bright_blue()),
            "cancelled" => format!("[{}]", "cancelled".dimmed()),
            "deferred" => format!("[{}]", "deferred".dimmed()),
            other => format!("[{}]", other.white()),
        }
    }
}

/// INT-379. The payload of the intent_started and intent_completed events: JSON, with the id as
/// a JSON string. It was written with the backslashes of a Rust string left in the text, so no
/// reader could parse it.
fn intent_event_payload(id: &str) -> String {
    format!(r#"{{"id":{}}}"#, crate::runtime::json_text(id))
}

fn intents_dir(ctx: &AppContext) -> PathBuf {
    ctx.fpath("intents")
}

/// The ledger's open shelf: zero/intents/open, the same directory the other intent commands read.
fn open_ledger_dir(ctx: &AppContext) -> PathBuf {
    intents_dir(ctx).join(zero_core::ledger::LIFECYCLE[0])
}

/// INT-213 G4 -- the ONE place that decides what satisfies a dependency.
///
/// Contract recorded in the intent before this code existed:
///   complete   -> satisfies
///   cancelled  -> satisfies, but the dependent is flagged as questionable
///   planned / in-progress / deferred -> does not satisfy
///   missing id -> an error, never a permanent block
///
/// Cancellation removes the blocking condition without retroactively making
/// the dependency assumption true. Proven by INT-223 depending on INT-175.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DepState {
    Satisfied,
    Questionable,
    Blocked,
    Missing,
}

impl DepState {
    /// Does this dependency stop the dependent from starting?
    pub fn clears(self) -> bool {
        matches!(self, DepState::Satisfied | DepState::Questionable)
    }
}

/// Shown against any dependent whose dependency was cancelled.
pub const CANCELLED_DEP_NOTE: &str =
    "depends on a cancelled intent -- the assumption behind this edge may no longer hold";

/// Resolve one dependency id against the loaded intent set.
///
/// An id that is not open is read from closed.tsv: complete satisfies, and
/// cancelled is questionable. An older complete that is only in
/// `completed_ids()` (the git archive of `complete/`) still satisfies.
/// Anything in none of those stays missing. A cancelled id that is only in
/// git, and not in closed.tsv, stays missing: there is no second walker.
pub fn dep_state(intents: &[Intent], dep_id: &str) -> DepState {
    match intents.iter().find(|i| i.id == dep_id) {
        Some(dep) => match dep.status.as_str() {
            "complete" => DepState::Satisfied,
            "cancelled" => DepState::Questionable,
            _ => DepState::Blocked,
        },
        None => dep_state_outside_open(dep_id),
    }
}

/// closed.tsv first, then completed_ids(). read_closed owns cancelled;
/// completed_ids() does not.
fn dep_state_outside_open(dep_id: &str) -> DepState {
    if let Ok(index) = zero_core::ledger::read_closed(&zero_core::paths::intents_dir()) {
        if let Some(row) = index
            .rows
            .iter()
            .find(|row| trace::same_intent_id(&row.id, dep_id))
        {
            return match row.status.as_str() {
                "complete" => DepState::Satisfied,
                "cancelled" => DepState::Questionable,
                _ => DepState::Missing,
            };
        }
    }
    if zero_core::ledger::completed_ids()
        .iter()
        .any(|id| trace::same_intent_id(id, dep_id))
    {
        return DepState::Satisfied;
    }
    DepState::Missing
}

/// The lines `start` prints for one intent's dependencies, and the unmet ones
/// that refuse the start. Satisfied prints nothing. Questionable prints the
/// cancelled note. Missing prints `names no intent`.
fn dependency_lines(intents: &[Intent], deps: &[String]) -> (Vec<String>, Vec<String>) {
    let mut notes = Vec::new();
    let mut unmet = Vec::new();
    for dep in deps {
        match dep_state(intents, dep) {
            DepState::Satisfied => {}
            DepState::Blocked => {
                let text = intents
                    .iter()
                    .find(|i| &i.id == dep)
                    .map(|i| format!("INT-{} -- {} [{}]", i.id, i.title, i.status))
                    .unwrap_or_else(|| format!("INT-{dep}"));
                unmet.push(text);
            }
            DepState::Questionable => {
                notes.push(format!("INT-{dep} (cancelled) -- {CANCELLED_DEP_NOTE}"));
            }
            DepState::Missing => {
                notes.push(format!(
                    "INT-{dep} names no intent -- the reference is invalid"
                ));
            }
        }
    }
    (notes, unmet)
}

/// INT-279 G10: the intents in progress, as INT-NNN, asked of the one loader that core intent
/// list reads. Status is the frontmatter line. The file stays in open/.
pub(crate) fn in_progress_ids(ctx: &AppContext) -> Vec<String> {
    load_all(ctx)
        .into_iter()
        .filter(|i| i.status == "in-progress")
        .map(|i| format!("INT-{}", i.id.trim_start_matches("INT-")))
        .collect()
}

/// One shelf read. ledger::load plus gates::read_gates.
pub struct OpenRead {
    pub intent: Intent,
    pub gates: gates::GateReport,
}

/// One ledger read, split into rows `parse_intent` accepted and the
/// `{folder}/{filename}` of every file it rejected.
fn split_ledger() -> (Vec<OpenRead>, Vec<String>) {
    let mut rows = Vec::new();
    let mut unread = Vec::new();
    for file in zero_core::ledger::load() {
        if let Some(intent) = parse_intent(&file.path, &file.folder) {
            let gates = gates::read_gates(&file.content);
            rows.push(OpenRead { intent, gates });
        } else if !is_index_frontmatter(&file.content) {
            let filename = file
                .path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            unread.push(format!("{}/{}", file.folder, filename));
        }
    }
    rows.sort_by(|a, b| a.intent.id.cmp(&b.intent.id));
    unread.sort();
    (rows, unread)
}

pub fn read_open() -> Vec<OpenRead> {
    split_ledger().0
}

pub fn unread_intent_files() -> Vec<String> {
    split_ledger().1
}

/// True when the frontmatter between the first two `---` has a line that trims
/// to `type: index`. The body is not consulted.
pub(crate) fn is_index_frontmatter(content: &str) -> bool {
    content
        .split("---")
        .nth(1)
        .map(|fm| fm.lines().any(|l| l.trim() == "type: index"))
        .unwrap_or(false)
}

fn load_all(ctx: &AppContext) -> Vec<Intent> {
    let _ = ctx;
    read_open().into_iter().map(|row| row.intent).collect()
}

pub(crate) fn parse_intent(path: &Path, folder: &str) -> Option<Intent> {
    let content = fs::read_to_string(path).ok()?;
    let filename = path.file_name()?.to_string_lossy().to_string();

    // INT-367: every field through zero_core::ledger's one reader -- frontmatter at
    // byte 0 only, the first line of a key, outer quotes off.
    let field = |k: &str| zero_core::ledger::frontmatter_value(&content, k);
    let list = |k: &str| -> Vec<String> {
        field(k)
            .map(|v| {
                v.trim_matches('[')
                    .trim_matches(']')
                    .split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };

    let id = field("id").unwrap_or_default();
    let title = field("title").unwrap_or_default();
    let mut status = field("status").unwrap_or_default();
    let date = field("date").unwrap_or_default();
    let tags: Vec<String> = field("tags")
        .map(|v| {
            v.trim_matches('[')
                .trim_matches(']')
                .split(',')
                .map(|t| t.trim().to_string())
                .collect()
        })
        .unwrap_or_default();
    let intent_type = field("type").unwrap_or_else(|| folder.to_string());
    // INT-213 G10: priority was written into 72 intents and read by nothing.
    let priority = field("priority").unwrap_or_default().to_lowercase();
    let depends_on = list("depends_on");
    let blocks_field = list("blocks");
    let relates = list("relates");
    let fixes = list("fixes");

    if id.is_empty() || title.is_empty() {
        return None;
    }
    if status.is_empty() {
        status = folder.to_string();
    }

    Some(Intent {
        id,
        title,
        status,
        date,
        tags,
        intent_type,
        folder: folder.to_string(),
        filename,
        priority,
        depends_on,
        blocks: blocks_field,
        relates,
        fixes,
    })
}

pub fn list(
    ctx: &AppContext,
    planned: bool,
    active: bool,
    complete: bool,
    all: bool,
    cancelled: bool,
    json: bool,
) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;
    if json {
        let built = ledger_json::build();
        for line in &built.warnings {
            eprintln!("{line}");
        }
        let text = serde_json::to_string_pretty(&built.value).map_err(|err| {
            crate::errors::CoreError::Domain {
                domain: "intent".to_string(),
                message: format!("intent list --json could not be encoded: {err}"),
            }
        })?;
        println!("{text}");
        return Ok(());
    }
    let intents: Vec<Intent> = read_open().into_iter().map(|row| row.intent).collect();

    let filtered: Vec<&Intent> = intents
        .iter()
        .filter(|i| {
            if complete {
                return i.status == "complete";
            }
            if planned {
                return i.status == "planned";
            }
            if active {
                return i.status == "in-progress";
            }
            if cancelled {
                return i.status == "cancelled";
            }
            if all {
                return true;
            }
            // default: only actionable intents
            // INT-332: in-progress/ folder must always show
            folders::ACTIVE.contains(&i.folder.as_str())
                && (i.status == "planned" || i.status == "in-progress")
        })
        .collect();

    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!("{}", "📋 Intent Ledger".bold());
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());

    // INT-332: ACTIVE first, then PLANNED -- no mixing by folder
    let mut active_items: Vec<&Intent> = filtered
        .iter()
        .filter(|i| i.status == "in-progress")
        .copied()
        .collect();
    let mut planned_items: Vec<&Intent> = filtered
        .iter()
        .filter(|i| i.status != "in-progress" && i.status != "complete" && i.status != "cancelled")
        .copied()
        .collect();
    let mut cancelled_items: Vec<&Intent> = filtered
        .iter()
        .filter(|i| i.status == "cancelled")
        .copied()
        .collect();
    let complete_items: Vec<&Intent> = filtered
        .iter()
        .filter(|i| i.status == "complete")
        .copied()
        .collect();
    active_items.sort_by_key(|i| i.id.parse::<i32>().unwrap_or(0));
    planned_items.sort_by_key(|i| i.id.parse::<i32>().unwrap_or(0));
    cancelled_items.sort_by_key(|i| i.id.parse::<i32>().unwrap_or(0));

    if !active_items.is_empty() {
        println!("{}:", "ACTIVE (in-progress)".bright_green().bold());
        for i in &active_items {
            let id_display = format!("{:>3}", i.id).bright_cyan();
            println!("  {}  {} {}", id_display, i.status_colored(), i.title);
        }
    }
    if !planned_items.is_empty() {
        println!("{}:", "PLANNED (next up)".bright_yellow().bold());
        for i in &planned_items {
            let id_display = format!("{:>3}", i.id).bright_cyan();
            println!("  {}  {} {}", id_display, i.status_colored(), i.title);
        }
    }
    if !cancelled_items.is_empty() {
        println!("{}:", "CANCELLED".red().bold());
        for i in &cancelled_items {
            let id_display = format!("{:>3}", i.id).bright_cyan();
            println!("  {}  {} {}", id_display, i.status_colored(), i.title);
        }
    }
    if !complete_items.is_empty() && all {
        println!("{}:", "COMPLETE".dimmed().bold());
        for i in &complete_items {
            let id_display = format!("{:>3}", i.id).bright_cyan();
            println!("  {}  {} {}", id_display, i.status_colored(), i.title);
        }
    }

    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!("  Total: {}", filtered.len());
    for line in unread_list_warning() {
        eprintln!("{line}");
    }
    Ok(())
}

/// Lines for `core intent list` when the loader dropped a file. Empty when every
/// file parsed. Stderr only, and only from the list command.
fn unread_list_warning() -> Vec<String> {
    let names = unread_intent_files();
    if names.is_empty() {
        return Vec::new();
    }
    vec![
        format!(
            "  ⚠ {} intent file(s) could not be read: {}",
            names.len(),
            names.join(", ")
        ),
        "    run core intent validate for the reason".to_string(),
    ]
}

pub fn stats(ctx: &AppContext) -> CoreResult<()> {
    let intents = load_all(ctx);
    let total = intents.len();
    let complete = intents.iter().filter(|i| i.status == "complete").count();
    let planned = intents.iter().filter(|i| i.status == "planned").count();
    let in_progress = intents.iter().filter(|i| i.status == "in-progress").count();
    let cancelled = intents.iter().filter(|i| i.status == "cancelled").count();
    let deferred = intents.iter().filter(|i| i.status == "deferred").count();

    let pct = (complete * 100).checked_div(total).unwrap_or(0);
    let bar_filled = pct / 5;
    let bar = format!(
        "{}{}",
        "█".repeat(bar_filled).bright_green(),
        "░".repeat(20 - bar_filled).dimmed()
    );

    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!("{}", "📊 Intent Statistics".bold());
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!("  Total:       {}", total.to_string().bright_white());
    println!(
        "  Complete:    {} ({}%)",
        complete.to_string().bright_green(),
        pct
    );
    println!("  In-progress: {}", in_progress.to_string().bright_yellow());
    println!("  Planned:     {}", planned.to_string().bright_blue());
    println!("  Deferred:    {}", deferred.to_string().dimmed());
    println!("  Cancelled:   {}", cancelled.to_string().dimmed());
    println!("  Progress: [{}] {}%", bar, pct);
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    Ok(())
}

pub fn show(ctx: &AppContext, id: &str, json: bool) -> CoreResult<()> {
    if json {
        return show_json(id);
    }
    let intents = load_all(ctx);
    let found: Vec<&Intent> = intents.iter().filter(|i| i.id == id).collect();

    if found.is_empty() {
        return show_closed(ctx, id);
    }

    let intent = found[0];
    let base = intents_dir(ctx);
    let path = base.join(&intent.folder).join(&intent.filename);
    let content = fs::read_to_string(&path).unwrap_or_default();

    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!(
        "{} {} — {}",
        "📋".bold(),
        intent.id.bright_cyan(),
        intent.title.bright_white().bold()
    );
    println!(
        "  Status: {}  Date: {}",
        intent.status_colored(),
        intent.date.dimmed()
    );
    if !intent.tags.is_empty() {
        println!("  Tags: {}", intent.tags.join(", ").dimmed());
    }
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());

    // Print body (skip frontmatter)
    let parts: Vec<&str> = content.splitn(3, "---").collect();
    if parts.len() >= 3 {
        println!("{}", parts[2].trim());
    }
    Ok(())
}

fn show_json(id: &str) -> CoreResult<()> {
    match ledger_json::show_at(
        &zero_core::paths::intents_dir(),
        &zero_core::paths::core_dir(),
        id,
    ) {
        ledger_json::Shown::Value(value) => {
            let text = serde_json::to_string_pretty(&value).map_err(|err| {
                crate::errors::CoreError::Domain {
                    domain: "intent".to_string(),
                    message: format!("intent show --json could not be encoded: {err}"),
                }
            })?;
            println!("{text}");
            Ok(())
        }
        ledger_json::Shown::Unknown => Err(crate::errors::CoreError::Reported(format!(
            "intent {id} not found"
        ))),
    }
}

/// An id that is only in closed.tsv. Prints the row and where its last text lives.
fn show_closed(ctx: &AppContext, id: &str) -> CoreResult<()> {
    match zero_core::ledger::read_closed(&intents_dir(ctx)) {
        Ok(index) => {
            if let Some(row) = index
                .rows
                .iter()
                .find(|row| trace::same_intent_id(&row.id, id))
            {
                println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
                println!(
                    "{} {} — {}",
                    "📋".bold(),
                    row.id.bright_cyan(),
                    row.title.bright_white().bold()
                );
                println!(
                    "  Status: {}  Closed: {}",
                    row.status.bright_green(),
                    row.closed.dimmed()
                );
                if let Some(reason) = &row.reason {
                    println!("  Reason: {reason}");
                }
                println!(
                    "  read the old text: {}",
                    trace::closed_text_command(Path::new(&ctx.core_root), &row.last_commit, id)
                );
                println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
                return Ok(());
            }
        }
        Err(err) => {
            println!("  {} closed.tsv could not be read: {err}", "✗".bright_red());
            return Ok(());
        }
    }
    println!("  {} Intent {} not found", "✗".bright_red(), id);
    Ok(())
}

pub fn search(ctx: &AppContext, term: &str) -> CoreResult<()> {
    let intents = load_all(ctx);
    let term_lower = term.to_lowercase();

    let matches: Vec<&Intent> = intents
        .iter()
        .filter(|i| {
            i.title.to_lowercase().contains(&term_lower)
                || i.tags
                    .iter()
                    .any(|t| t.to_lowercase().contains(&term_lower))
        })
        .collect();

    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!("🔍 Search: {}", term.bright_white().bold());
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());

    if matches.is_empty() {
        println!("  {} No results for '{}'", "○".dimmed(), term);
    } else {
        for i in &matches {
            println!(
                "  {} {} {}",
                i.id.bright_cyan(),
                i.status_colored(),
                i.title
            );
        }
        println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
        println!("  {} results", matches.len());
    }
    Ok(())
}

/// Lifecycle shelves an intent file may have lived in. Record shelves are not here:
/// decision 137 and intent 137 are different ids.
const HISTORIC_LIFECYCLE: &[&str] = &[
    "future",
    "planned",
    "in-progress",
    "complete",
    "cancelled",
    "open",
];

/// The numeric id in `zero/intents/<lifecycle>/<id>-*.md`. A record shelf is not an intent id.
fn intent_id_from_history_path(path: &str) -> Option<String> {
    let path = path.trim().trim_matches('"');
    let mut parts = path.split('/');
    if parts.next() != Some("zero") || parts.next() != Some("intents") {
        return None;
    }
    let folder = parts.next()?;
    let file = parts.next()?;
    if parts.next().is_some() || !HISTORIC_LIFECYCLE.contains(&folder) || !file.ends_with(".md") {
        return None;
    }
    let stem = &file[..file.len() - 3];
    let (num, rest) = stem.split_once('-')?;
    if rest.is_empty() || num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(num.to_string())
}

/// Intent ids git has ever stored under a lifecycle shelf. None when git cannot answer,
/// so the caller skips the archive and does not invent ids.
fn archived_intent_ids() -> Option<std::collections::HashSet<String>> {
    let repo = zero_core::paths::core_dir();
    let out = crate::git_env::git_scrubbed()
        .args([
            "-C",
            repo.to_string_lossy().as_ref(),
            "log",
            "--all",
            "--name-only",
            "--format=",
            "--",
            "zero/intents",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let mut ids = std::collections::HashSet::new();
    for line in text.lines() {
        if let Some(id) = intent_id_from_history_path(line) {
            ids.insert(id);
        }
    }
    Some(ids)
}

/// The first `format:` value in frontmatter, as a whole number.
///
/// Missing, blank, or not a canonical integer is 0, which takes the format 1
/// rules. `02` is not 2. A quoted `2` is 2, the same way the field reader
/// strips quotes. Format 2 or higher keeps the format 2 rules. A number above
/// 3 is unknown.
pub(crate) fn format_version(fm: &str) -> u32 {
    let Some(line) = fm.lines().find(|l| l.trim_start().starts_with("format:")) else {
        return 0;
    };
    let value = line
        .split_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    if value.len() > 1 && value.starts_with('0') {
        return 0;
    }
    value.parse().unwrap_or(0)
}

/// The ONE validator. Context-free: reads `zero_core::paths::intents_dir()`, the same
/// source doctor uses. Returns (intents_seen, issues). Callers decide how to present it.
///
/// decisions/137: intent lifecycle dirs share ONE id namespace (a file MOVES between them).
/// Each record dir owns its own sequence.
pub fn validate_issues() -> (usize, Vec<String>, Vec<String>) {
    use folders::LIFECYCLE;
    const VALID_STATUS: &[&str] = KNOWN_STATUS;
    let all_folders: Vec<&str> = LIFECYCLE.iter().chain(folders::RECORDS).copied().collect();

    let base = zero_core::paths::intents_dir();
    let mut issues: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    // ⚠️ AN ABSENT LEDGER IS NOT AN EMPTY ONE, and until 2026-08-23 this could not tell them apart.
    // Every folder below is read with `let Ok(entries) = read_dir(..) else { continue }`, so on a
    // machine without 0-Core all nine simply skip: count stays 0, issues stays empty, and the
    // doctor prints `✅ Intent Ledger -- 0 intents, all valid` about a directory that does not
    // exist. FOUND IN THE VM: a guest with the tools deployed but no ledger reported a green PASS.
    //
    // ⭐ Same defect as a services table that comes back empty because the service manager is
    // missing. The failure is indistinguishable from a legitimate empty result, so it is reported
    // as an issue -- which is what the existing type already means, and what both callers already
    // render correctly.
    if !base.exists() {
        issues.push(format!(
            "intent ledger not found at {} -- this machine has no 0-Core checkout",
            base.display()
        ));
        return (0, issues, Vec::new());
    }
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    // INT-213 G2/G3: (id, depends_on, where) -- resolved after every file is known.
    let mut edges: Vec<(String, Vec<String>, String)> = Vec::new();
    let mut count = 0usize;

    for folder in &all_folders {
        let dir = base.join(folder);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "README.md" {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            // Only the FRONTMATTER decides. A `content.contains("type: index")` here skipped
            // any charter that merely QUOTED the string -- including INT-135's own, which
            // documents this exemption. The validator could not see the intent that built it.
            if is_index_frontmatter(&content) {
                continue;
            }

            // Frontmatter MUST begin at byte 0. parse_intent() returns Option and would
            // silently drop this file -- which is exactly why complete/105 ('i---') hid
            // for months, and cancelled/058 ('\n---') beside it.
            if !content.starts_with("---") {
                issues.push(format!("Malformed frontmatter: {}/{}", folder, name));
                continue;
            }

            count += 1;
            let fm = content.split("---").nth(1).unwrap_or("");
            // INT-367: the ledger's one field reader; an empty value is a missing one.
            let field = |k: &str| -> Option<String> {
                zero_core::ledger::frontmatter_value(&content, k).filter(|v| !v.is_empty())
            };

            let id = field("id");
            let intent_id = id.clone().unwrap_or_default();
            for k in ["id", "title", "status", "date"] {
                if field(k).is_none() {
                    issues.push(format!("Missing '{}': {}/{}", k, folder, name));
                }
            }

            if let Some(st) = field("status") {
                if !VALID_STATUS.contains(&st.as_str()) {
                    issues.push(format!("Invalid status '{}': {}/{}", st, folder, name));
                }
                // INT-313 stage 1. The status line is the state. The folder is not
                // compared with it. A missing lifecycle directory is skipped above,
                // the same way load_all skips one: read_dir failing continues.
            }

            if let Some(id) = id {
                if let Some(prefix) = name.split('-').next() {
                    if prefix != id {
                        issues.push(format!(
                            "id '{}' != filename prefix '{}': {}/{}",
                            id, prefix, folder, name
                        ));
                    }
                }
                let ns = if LIFECYCLE.contains(folder) {
                    "lifecycle"
                } else {
                    folder
                };
                // INT-213 G2/G3: collect lifecycle edges for the second pass. An edge is only
                // meaningful inside one namespace -- decision 144 and intent 144 both exist.
                if LIFECYCLE.contains(folder) {
                    if let Some(raw) = field("depends_on") {
                        let deps: Vec<String> = raw
                            .trim_matches('[')
                            .trim_matches(']')
                            .split(',')
                            .map(|t| t.trim().to_string())
                            .filter(|t| !t.is_empty())
                            .collect();
                        if !deps.is_empty() {
                            edges.push((id.clone(), deps, format!("{}/{}", folder, name)));
                        }
                    }
                }
                *seen.entry((ns.to_string(), id)).or_insert(0) += 1;
            }
            let version = format_version(fm);
            if version > 3 {
                issues.push(format!("unknown format {version}: {folder}/{name}"));
            }
            let shape = old_shape_notes(&content);
            if version >= 2 {
                for note in shape {
                    issues.push(format!("format 2: {note}: {folder}/{name}"));
                }
            } else {
                for note in shape {
                    notes.push(format!("{note}: {folder}/{name}"));
                }
            }
            if version >= 3 {
                for issue in limits_issues(&content) {
                    issues.push(format!("format 3: {issue}: {folder}/{name}"));
                }
                // INT-386. Optional, and read like depends_on. A value that is not
                // exactly F- and four digits is named with the intent.
                if let Some(raw) = field("fixes") {
                    let values: Vec<String> = raw
                        .trim_matches('[')
                        .trim_matches(']')
                        .split(',')
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty())
                        .collect();
                    for value in values {
                        if !trace::is_finding_id(&value) {
                            issues.push(format!(
                                "INT-{intent_id} fixes: {value} is not F- and four digits: {folder}/{name}"
                            ));
                        }
                    }
                }
            }
        }
    }

    for ((ns, id), n) in &seen {
        if *n > 1 {
            issues.push(format!("Duplicate id {} within namespace '{}'", id, ns));
        }
    }

    // INT-213 G2: a depends_on naming an id that does not exist blocks its dependent
    // forever and renders as "not found". INT-313 stage 4: complete and cancelled
    // intents are no longer files. An id is known if a lifecycle file on disk has
    // it, or if git history has ever had zero/intents/<folder>/<id>-*.md. If git
    // cannot be asked, that archive lookup is skipped and only the disk counts.
    let on_disk: std::collections::HashSet<&str> = seen
        .keys()
        .filter(|(ns, _)| ns == "lifecycle")
        .map(|(_, id)| id.as_str())
        .collect();
    let archived = archived_intent_ids();
    for (id, deps, where_) in &edges {
        for dep in deps {
            let in_archive = archived.as_ref().is_some_and(|ids| ids.contains(dep));
            if !on_disk.contains(dep.as_str()) && !in_archive {
                issues.push(format!(
                    "INT-{} depends_on INT-{}, which does not exist: {}",
                    id, dep, where_
                ));
            }
        }
    }
    // INT-213 G3: a cycle does not hang -- deps_critical_path already guards that with a
    // visited set. It makes every intent in the cycle vanish from recommendations silently.
    let adjacency: HashMap<&str, &Vec<String>> = edges
        .iter()
        .map(|(id, deps, _)| (id.as_str(), deps))
        .collect();
    for (start, _, where_) in &edges {
        let mut stack = vec![start.as_str()];
        let mut visited: std::collections::HashSet<&str> = std::collections::HashSet::new();
        while let Some(node) = stack.pop() {
            if !visited.insert(node) {
                continue;
            }
            if let Some(deps) = adjacency.get(node) {
                for dep in deps.iter() {
                    if dep == start {
                        issues.push(format!(
                            "Dependency cycle reaching INT-{}: {}",
                            start, where_
                        ));
                    }
                    stack.push(dep.as_str());
                }
            }
        }
    }
    (count, issues, notes)
}

/// Old-shape notes. Listed by validate. Not the issues vector d reads, unless the file is format 2.
pub fn old_shape_notes(content: &str) -> Vec<String> {
    let mut notes = Vec::new();
    if content.contains("[What problem does this solve?]")
        || content.contains("[Describe the goal and desired outcome]")
        || content.contains("[High-level approach]")
    {
        notes.push("placeholder body".to_string());
    }
    if content.contains("INT-158 -- EVIDENCE CONVENTION")
        || content.contains("Delete this comment when the intent is written")
    {
        notes.push("INT-158 boilerplate".to_string());
    }
    if content
        .lines()
        .any(|line| line.trim_start().starts_with("- [~]"))
    {
        notes.push("[~] gate".to_string());
    }
    for section in [
        "## Vision",
        "## The Problem",
        "## The Solution",
        "## Success Criteria",
    ] {
        let present = content.lines().any(|line| {
            let t = line.trim();
            t == section || t.starts_with(&format!("{section} "))
        });
        if !present {
            notes.push(format!("missing section {section}"));
        }
    }
    notes
}

/// The five Limits labels. Each is a column-0 bullet with text after the colon.
/// `- Must not change:` is allowed and not required. Wrap lines are indented,
/// so they are not a substitute for text on the bullet line.
const LIMIT_LABELS: [&str; 5] = [
    "In scope",
    "Out of scope",
    "How deep",
    "Stop and ask",
    "Done means",
];

/// Format 3 and later. Empty when `## Limits` is present and every required
/// label is filled. A missing heading is one issue. Each empty or absent
/// label is named.
pub fn limits_issues(content: &str) -> Vec<String> {
    let lines: Vec<&str> = content.lines().collect();
    let Some(start) = lines.iter().position(|line| {
        let t = line.trim();
        t == "## Limits" || t.starts_with("## Limits ")
    }) else {
        return vec!["missing section ## Limits".to_string()];
    };
    let mut body = Vec::new();
    for line in &lines[start + 1..] {
        if line.starts_with("## ") {
            break;
        }
        body.push(*line);
    }
    let mut issues = Vec::new();
    for label in LIMIT_LABELS {
        let prefix = format!("- {label}:");
        let filled = body.iter().any(|line| {
            let Some(rest) = line.strip_prefix(prefix.as_str()) else {
                return false;
            };
            !rest.trim().is_empty()
        });
        if !filled {
            issues.push(format!("Limits missing \"{label}:\""));
        }
    }
    issues
}

pub fn validate(_ctx: &AppContext) -> CoreResult<()> {
    let (count, issues, notes) = validate_issues();

    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!("{}", "🔍 Intent Ledger Validation".bold());
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());

    for note in &notes {
        println!("  {} {}", "·".dimmed(), note.dimmed());
    }
    if issues.is_empty() {
        println!("  {} All {} intents valid", "✅".green(), count);
    } else {
        for msg in &issues {
            println!("  {} {}", "✗".bright_red(), msg);
        }
        println!("  {} {} issues found", "✗".bright_red(), issues.len());
    }
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    if !issues.is_empty() {
        return Err(crate::errors::CoreError::Reported(format!(
            "{} issue(s)",
            issues.len()
        )));
    }
    Ok(())
}

// ── Phase 2 — Focus + Workflow States ─────────────────────────────────────

// INT-250: THE WRITER delegates to paths.rs, so writer and five readers resolve identically.
//
// These two built the path themselves, in the file that DEFINES the focus format. Five readers
// then built it again, each with its own line-parser, each carrying a copy of the INT-071 note
// explaining that focus.toml is the source of truth. The knowledge propagated; the path did not.
fn intent_state_dir() -> PathBuf {
    zero_core::paths::zero_state_dir().join("intent")
}

fn focus_file() -> PathBuf {
    zero_core::paths::focus_file()
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct FocusState {
    id: String,
    title: String,
    started: String,
    workflow: String,
}

pub(crate) enum FocusRead {
    Absent,
    Set(FocusState),
    Unreadable(String),
}

/// A missing file is absent. A file that cannot be read or parsed is unreadable.
fn read_focus_at(path: &Path) -> FocusRead {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return FocusRead::Absent,
        Err(e) => return FocusRead::Unreadable(e.to_string()),
    };
    match toml::from_str::<FocusState>(&content) {
        Ok(state) => FocusRead::Set(state),
        Err(e) => FocusRead::Unreadable(e.to_string()),
    }
}

fn read_focus() -> Option<FocusState> {
    match read_focus_at(&focus_file()) {
        FocusRead::Set(state) => Some(state),
        FocusRead::Absent | FocusRead::Unreadable(_) => None,
    }
}

fn age_days(ts_text: &str, now: i64) -> Option<i64> {
    let ts = ts_text.trim().parse::<i64>().ok()?;
    if ts > 0 {
        Some((now - ts) / 86400)
    } else {
        None
    }
}

fn velocity_lines(remaining: usize, done_counts: &[usize]) -> Vec<String> {
    let mut lines = if done_counts.is_empty() {
        vec![
            "not measured".to_string(),
            "not measured (no per-session record)".to_string(),
        ]
    } else {
        let avg = done_counts.iter().sum::<usize>() as f64 / done_counts.len() as f64;
        vec![
            format!(
                "{:.1} gates per finished intent (from {} recent intents)",
                avg,
                done_counts.len()
            ),
            "not measured".to_string(),
        ]
    };
    if remaining == 0 {
        lines.push("All gates satisfied - ready to cicomplete!".to_string());
    }
    lines
}

/// The one line after the pace. A gate count is not a session count.
fn prediction_closing(remaining: usize) -> String {
    if remaining == 0 {
        "All gates satisfied - ready to cicomplete!".to_string()
    } else {
        "no session estimate: nothing records sessions".to_string()
    }
}

fn write_focus(state: &FocusState) -> crate::errors::CoreResult<()> {
    fs::create_dir_all(intent_state_dir()).map_err(crate::errors::CoreError::Io)?;
    let content = toml::to_string_pretty(state)
        .map_err(|e| crate::errors::CoreError::Runtime(e.to_string()))?;
    fs::write(focus_file(), content).map_err(crate::errors::CoreError::Io)?;
    Ok(())
}

fn timestamp_now() -> String {
    let output = std::process::Command::new("date")
        .args(["+%Y-%m-%dT%H:%M:%S"])
        .output()
        .unwrap_or_else(|_| std::process::Output {
            stdout: b"unknown".to_vec(),
            stderr: vec![],
            status: std::process::ExitStatus::default(),
        });
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub fn focus(ctx: &AppContext, id: &str) -> CoreResult<()> {
    ctx.capabilities.require(
        "intent",
        &[
            Capability::FilesystemReadHome,
            Capability::FilesystemWriteHome,
        ],
    )?;

    if let FocusRead::Unreadable(reason) = read_focus_at(&focus_file()) {
        println!("  {} focus file unreadable: {reason}", "✗".bright_red());
    }

    let intents = load_all(ctx);
    let intent = intents
        .iter()
        .find(|i| i.id == id)
        .ok_or_else(|| crate::errors::CoreError::Runtime(format!("Intent {} not found", id)))?;

    if intent.status == "complete" || intent.status == "cancelled" {
        println!(
            "  {} Cannot focus a {} intent",
            "✗".bright_red(),
            intent.status
        );
        return Ok(());
    }

    let state = FocusState {
        id: intent.id.clone(),
        title: intent.title.clone(),
        started: timestamp_now(),
        workflow: intent.status.clone(),
    };

    write_focus(&state)?;

    println!("{}", "🎯 Intent Focused".bold());
    println!("{}", "━".repeat(50).dimmed());
    println!("  {} {}", "ID:    ".dimmed(), intent.id.bright_white());
    println!("  {} {}", "Title: ".dimmed(), intent.title.bright_white());
    println!("  {} {}", "State: ".dimmed(), intent.status_colored());
    println!("{}", "━".repeat(50).dimmed());
    println!(
        "  {} Use {} to check drift",
        "→".dimmed(),
        "core intent drift".bright_cyan()
    );

    Ok(())
}

pub fn unfocus(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities.require(
        "intent",
        &[
            Capability::FilesystemReadHome,
            Capability::FilesystemWriteHome,
        ],
    )?;

    let f = focus_file();
    if !f.exists() {
        println!("  {} No intent currently focused", "○".dimmed());
        return Ok(());
    }

    let current = read_focus();
    fs::remove_file(&f).map_err(crate::errors::CoreError::Io)?;

    if let Some(s) = current {
        println!("  {} Unfocused: {}", "○".dimmed(), s.title.bright_white());
    } else {
        println!("  {} Focus cleared", "○".dimmed());
    }

    Ok(())
}

pub fn focus_status(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;

    match read_focus_at(&focus_file()) {
        FocusRead::Unreadable(reason) => {
            println!("  {} focus file unreadable: {reason}", "✗".bright_red());
        }
        FocusRead::Absent => {
            println!("  {} No intent focused", "○".dimmed());
            println!(
                "  {} Use {} to set focus",
                "→".dimmed(),
                "core intent focus <id>".bright_cyan()
            );
        }
        FocusRead::Set(state) => {
            println!("{}", "🎯 Current Focus".bold());
            println!("{}", "━".repeat(50).dimmed());
            println!("  {} {}", "ID:      ".dimmed(), state.id.bright_white());
            println!("  {} {}", "Title:   ".dimmed(), state.title.bright_white());
            println!(
                "  {} {}",
                "State:   ".dimmed(),
                state.workflow.bright_yellow()
            );
            println!("  {} {}", "Since:   ".dimmed(), state.started.dimmed());
            println!("{}", "━".repeat(50).dimmed());
        }
    }

    Ok(())
}

pub fn drift(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;

    let focus = match read_focus() {
        None => {
            println!(
                "  {} No intent focused — nothing to drift from",
                "○".dimmed()
            );
            println!(
                "  {} Set a focus with {}",
                "→".dimmed(),
                "core intent focus <id>".bright_cyan()
            );
            return Ok(());
        }
        Some(f) => f,
    };

    // Read recent git commits to check drift
    let output = crate::git_env::git_scrubbed()
        .args([
            "-C",
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("/root"))
                .join("0-core")
                .to_string_lossy()
                .as_ref(),
            "log",
            "--oneline",
            "-10",
            "--format=%s",
        ])
        .output()
        .map_err(crate::errors::CoreError::Io)?;

    let commits = String::from_utf8_lossy(&output.stdout);
    let commit_lines: Vec<&str> = commits.lines().collect();

    // Simple drift detection: check if recent commits mention the focused intent
    let id_mentions = commit_lines
        .iter()
        .filter(|c| c.contains(&focus.id) || c.to_lowercase().contains("intent"))
        .count();

    let total = commit_lines.len();

    println!("{}", "🧭 Intent Drift Analysis".bold());
    println!("{}", "━".repeat(50).dimmed());
    println!("  {} {}", "Focus:   ".dimmed(), focus.title.bright_white());
    println!("  {} {}", "ID:      ".dimmed(), focus.id.bright_white());
    println!("{}", "━".repeat(50).dimmed());

    if total == 0 {
        println!("  {} No recent commits to analyze", "○".dimmed());
        return Ok(());
    }

    println!("  {} Last {} commits analyzed", "→".dimmed(), total);

    if id_mentions > 0 {
        println!(
            "  {} {} commit(s) relate to focused intent",
            "✅".green(),
            id_mentions
        );
        println!("  {} Project 0 is on course", "✓".bright_green());
    } else {
        println!(
            "  {} No recent commits reference focused intent",
            "⚠️ ".bright_yellow()
        );
        println!("  {} Possible drift detected — recent work:", "→".dimmed());
        for commit in commit_lines.iter().take(5) {
            println!("    {} {}", "·".dimmed(), commit.dimmed());
        }
    }

    println!("{}", "━".repeat(50).dimmed());

    Ok(())
}

/// Replace one frontmatter status line. A quote of the same words in the body is left alone.
/// `from` is the values this transition rewrites; any other status line stays.
fn set_frontmatter_status(content: &str, from: &[&str], to: &str) -> String {
    let Some(open) = content.find("---") else {
        return content.to_string();
    };
    let after = open + 3;
    let Some(close_rel) = content[after..].find("---") else {
        return content.to_string();
    };
    let fm_end = after + close_rel;
    let fm = &content[after..fm_end];
    let mut out = String::with_capacity(content.len() + to.len());
    out.push_str(&content[..after]);
    let mut replaced = false;
    for line in fm.split_inclusive('\n') {
        if !replaced {
            let bare = line.trim_end_matches(['\n', '\r']);
            let trimmed = bare.trim_start();
            if let Some(rest) = trimmed.strip_prefix("status:") {
                let value = rest.trim().trim_matches('"');
                if from.contains(&value) {
                    let indent = &bare[..bare.len() - trimmed.len()];
                    let nl = &line[bare.len()..];
                    out.push_str(indent);
                    out.push_str("status: ");
                    out.push_str(to);
                    out.push_str(nl);
                    replaced = true;
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    out.push_str(&content[fm_end..]);
    out
}

pub fn start(ctx: &AppContext, id: &str) -> CoreResult<()> {
    ctx.capabilities.require(
        "intent",
        &[
            Capability::FilesystemReadHome,
            Capability::FilesystemWriteHome,
        ],
    )?;

    let intents = load_all(ctx);
    let intent = intents
        .iter()
        .find(|i| i.id == id)
        .ok_or_else(|| crate::errors::CoreError::Runtime(format!("Intent {} not found", id)))?;

    if intent.status != "planned" && intent.status != "future" {
        println!(
            "  {} Intent is already {} — use complete to finish it",
            "⚠️ ".bright_yellow(),
            intent.status
        );
        return Ok(());
    }

    // INT-247 Phase 3: dependency check before starting
    {
        let intents_all = load_all(ctx);
        // INT-213 G4: only a genuinely blocking dependency refuses the start.
        // A cancelled dependency no longer stops the work -- it warns, because
        // cancellation removes the blocking condition without making the
        // assumption behind the edge true.
        let (notes, unmet) = dependency_lines(&intents_all, &intent.depends_on);
        if !notes.is_empty() {
            println!("  {} Dependency notes:", "!".bright_yellow());
            for note in &notes {
                println!("    {} {}", "~".dimmed(), note.bright_yellow());
            }
            println!();
        }
        if !unmet.is_empty() {
            println!("{}", "⚠️  Dependency Check Failed".bold().bright_yellow());
            println!("{}", "━".repeat(55).dimmed());
            println!("  {} INT-{} has unmet dependencies:", "🔒".dimmed(), id);
            for dep in &unmet {
                println!("    {} {}", "⬆".bright_yellow(), dep.bright_red());
            }
            println!();
            println!(
                "  {} Complete dependencies first, or override:",
                "→".dimmed()
            );
            println!("  {} cistart {} --override", "  ".dimmed(), id);
            println!("{}", "━".repeat(55).dimmed());
            return Ok(());
        }
    }
    // Auto-checkpoint before transition
    println!("  {} Auto-checkpointing before transition...", "→".dimmed());
    crate::domains::checkpoint::auto(ctx, &format!("intent-{}-start", id))?;
    // INT-251 v23: emit to unified event bus
    let _ = crate::domains::events::emit(
        ctx,
        "intent",
        "intent_started",
        &intent_event_payload(id),
        "core",
        None,
    );

    // Update frontmatter status in file
    let base = ctx.fpath("intents");
    let found_path = finder::find_intent_file(&base, id, folders::PENDING);

    if let Some(path) = found_path {
        let content = fs::read_to_string(&path).map_err(crate::errors::CoreError::Io)?;
        let updated =
            set_frontmatter_status(&content, &["planned", "future", "deferred"], "in-progress");
        fs::write(&path, updated).map_err(crate::errors::CoreError::Io)?;
    }

    // Set as focused intent
    let state = FocusState {
        id: intent.id.clone(),
        title: intent.title.clone(),
        started: timestamp_now(),
        workflow: "in-progress".to_string(),
    };
    write_focus(&state)?;

    println!("{}", "🚀 Intent Started".bold());
    println!("{}", "━".repeat(50).dimmed());
    println!("  {} {}", "ID:    ".dimmed(), intent.id.bright_white());
    println!("  {} {}", "Title: ".dimmed(), intent.title.bright_white());
    println!(
        "  {} planned → {}",
        "State: ".dimmed(),
        "in-progress".bright_yellow()
    );
    println!("  {} Intent is now focused", "🎯".green());
    println!("{}", "━".repeat(50).dimmed());
    println!(
        "  {} Commits for INT-{} carry Intent: and Seal:, note under refs/notes/seals",
        "🔏".green(),
        intent.id
    );
    for line in declared_finding_lines(ctx, &intent.fixes) {
        println!("  {line}");
    }

    Ok(())
}

/// INT-386. One line per declared finding, after cistart has started the intent.
/// The record comes from the one findings reader. The state comes from state_of.
/// A declared id with no record is named and does not stop the start.
fn declared_finding_lines(ctx: &AppContext, declared: &[String]) -> Vec<String> {
    if declared.is_empty() {
        return Vec::new();
    }
    let records = findings::read_records(&intents_dir(ctx).join("findings")).unwrap_or_default();
    let named = trace::fixes(&ctx.core_root);
    let mut lines = Vec::new();
    for id in declared {
        let Some(record) = records.iter().find(|r| &r.id == id) else {
            lines.push(format!("{id} has no record"));
            continue;
        };
        let state = bug::state_word(&trace::state_of(record, &named));
        let what: String = record.what.chars().take(70).collect();
        lines.push(format!("{id}  {}  {state}  {what}", record.severity));
    }
    lines
}

/// INT-271: how the close settles versions. Empty: ask in a terminal, refuse anywhere else.
#[derive(Debug, Default, Clone)]
pub struct BumpFlags {
    /// One `tool=patch|minor|major|skip` per --bump.
    pub bumps: Vec<String>,
    /// Every touched crate that no --bump names is recorded as skipped.
    pub skip_rest: bool,
}

/// A crate this intent's commits touched: its registry row's name (core, nsh, nsh-test), its
/// package and directory, and its Cargo.toml relative to the 0-core root (INT-287 G2).
struct TouchedCrate {
    tool: String,
    package: String,
    dir: String,
    rel: String,
}

impl TouchedCrate {
    /// The last segment of its directory: engine, novashell. --bump accepts it.
    fn folder(&self) -> &str {
        self.dir.rsplit('/').next().unwrap_or(&self.dir)
    }
}

/// One settled crate. `level` None means skipped.
struct VersionPlan {
    tool: String,
    rel: String,
    level: Option<zero_core::version::Level>,
}

/// True when `text` contains INT- followed by the id, and the next character is not a digit.
fn message_names(text: &str, id: &str) -> bool {
    let needle = format!("INT-{id}");
    let bytes = text.as_bytes();
    let n = needle.len();
    let mut i = 0;
    while i + n <= bytes.len() {
        if &bytes[i..i + n] == needle.as_bytes() {
            let after = i + n;
            if after == bytes.len() || !bytes[after].is_ascii_digit() {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// The values of Intent trailers in the last paragraph. Other trailer keys are skipped.
/// A line that is not a trailer ends the block.
fn intent_trailer_values(msg: &str) -> Vec<String> {
    let mut vals = Vec::new();
    for line in msg.lines().rev() {
        let t = line.trim();
        if t.is_empty() {
            if vals.is_empty() {
                continue;
            }
            break;
        }
        let Some((key, value)) = t.split_once(':') else {
            break;
        };
        if key.chars().any(|c| c.is_whitespace()) {
            break;
        }
        if key == "Intent" {
            vals.push(value.trim().to_string());
        }
    }
    vals.reverse();
    vals
}

/// A trailer value that is only ASCII digits names that intent and no longer or shorter one.
/// Any other value keeps the INT- match.
fn trailer_names(value: &str, id: &str) -> bool {
    let t = value.trim();
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return t == id;
    }
    message_names(value, id)
}

/// A commit belongs to an intent when an Intent trailer names it. A trailer that names only
/// other intents does not belong, even if the body mentions this one. No Intent trailer: the
/// message match used today, so old history still counts.
fn commit_belongs(msg: &str, id: &str) -> bool {
    let trailers = intent_trailer_values(msg);
    if !trailers.is_empty() {
        return trailers.iter().any(|v| trailer_names(v, id));
    }
    message_names(msg, id)
}

/// F-0049, F-0050: the `git log` arguments that pick out the commits of one intent, in one
/// place for touched_crates and intent_commits. The id must be followed by no digit, so INT-29
/// never matches INT-290 or INT-292 (F-0049). The window opens at the intent's own `date:`, not
/// at a fixed distance from today: an intent open longer than 60 days keeps its early commits
/// (F-0050), and an older intent that had the same number (INT-267 did) stays out. A date that
/// is not YYYY-MM-DD refuses: without it the two cannot be told apart.
fn intent_log_args(id: &str, started: &str) -> Result<Vec<String>, String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "intent id {:?} is not a number, so its commits cannot be selected",
            id
        ));
    }
    let b = started.as_bytes();
    let dated = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        });
    if !dated {
        return Err(format!(
            "INT-{} has no date: YYYY-MM-DD in its frontmatter (found {:?}), so its commits \
             cannot be told from an older intent that had the same number",
            id, started
        ));
    }
    Ok(vec![
        "-E".to_string(),
        format!("--grep=INT-{}([^0-9]|$)", id),
        format!("--since={} 00:00:00", started),
    ])
}

/// F-0049, F-0050, INT-328: `git log` for one intent. `shape` is what the caller wants printed.
///
/// `--diff-merges=first-parent` lists a merge's incoming paths and not the other
/// parent's. The `--since` window is the earlier of the frontmatter date and the
/// day the current intent file was added, still floored by a previous generation.
fn intent_git_log(
    core_root: &str,
    id: &str,
    started: &str,
    shape: &[&str],
) -> Result<std::process::Output, String> {
    let started = effective_since(core_root, id, started);
    let select = intent_log_args(id, &started)?;
    // --diff-merges prints a patch even with --format=%H, so the hash list omits it.
    // The caller's shape still gets --diff-merges=first-parent below.
    let listed = crate::git_env::git_scrubbed()
        .arg("-C")
        .arg(core_root)
        .args(["log", "--format=%H"])
        .args(&select)
        .output()
        .map_err(|e| format!("git log could not run: {}", e))?;
    if !listed.status.success() {
        return Ok(listed);
    }
    let mut hashes: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| l.len() == 40 && l.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string)
        .collect();
    // A trailer value that is only the id has no INT- prefix, so the grep above misses it.
    let bare = crate::git_env::git_scrubbed()
        .arg("-C")
        .arg(core_root)
        .args(["log", "--format=%H", "-E"])
        .arg(format!("--grep=Intent:[[:space:]]*{id}([^0-9]|$)"))
        .arg(format!("--since={started} 00:00:00"))
        .output()
        .map_err(|e| format!("git log could not run: {}", e))?;
    if !bare.status.success() {
        return Ok(bare);
    }
    for line in String::from_utf8_lossy(&bare.stdout).lines() {
        let hash = line.trim();
        if hash.len() == 40
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && !hashes.iter().any(|h| h == hash)
        {
            hashes.push(hash.to_string());
        }
    }
    let mut keep = Vec::new();
    for hash in hashes {
        let msg = crate::git_env::git_scrubbed()
            .arg("-C")
            .arg(core_root)
            .args(["log", "-1", "--format=%B"])
            .arg(&hash)
            .output()
            .map_err(|e| format!("git log could not run: {}", e))?;
        if !msg.status.success() {
            return Ok(msg);
        }
        if commit_belongs(&String::from_utf8_lossy(&msg.stdout), id) {
            keep.push(hash);
        }
    }
    if keep.is_empty() {
        use std::os::unix::process::ExitStatusExt;
        return Ok(std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
        });
    }
    let mut cmd = crate::git_env::git_scrubbed();
    cmd.arg("-C")
        .arg(core_root)
        .args(["log", "--no-walk", "--diff-merges=first-parent"])
        .args(shape);
    for hash in &keep {
        cmd.arg(hash);
    }
    cmd.output()
        .map_err(|e| format!("git log could not run: {}", e))
}

/// The day the window opens: the earlier of the frontmatter `date:` and the
/// author date of the latest commit that added `zero/intents/open/{id}-*.md`.
///
/// The latest addition is this generation. An earlier addition is a previous
/// generation of the same id (the file was deleted and added again, F-0050 /
/// INT-267) and is not used, so the window does not reach back through it.
/// No such file: the frontmatter date stands, which is the F-0050 floor.
fn effective_since(core_root: &str, id: &str, frontmatter: &str) -> String {
    match intent_file_added(core_root, id) {
        Some(added) if added.as_str() < frontmatter => added,
        _ => frontmatter.to_string(),
    }
}

/// Author date (YYYY-MM-DD) of the latest commit that added the current
/// generation's `zero/intents/open/{id}-*.md`. None when no such add exists.
fn intent_file_added(core_root: &str, id: &str) -> Option<String> {
    let spec = format!(":(glob)zero/intents/open/{id}-*.md");
    let out = crate::git_env::git_scrubbed()
        .arg("-C")
        .arg(core_root)
        .args(["log", "--diff-filter=A", "--format=%aI", "--"])
        .arg(&spec)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| {
            let date = line.get(0..10)?;
            let b = date.as_bytes();
            if b.len() == 10
                && b[4] == b'-'
                && b[7] == b'-'
                && b.iter().all(|c| c.is_ascii_digit() || *c == b'-')
            {
                Some(date.to_string())
            } else {
                None
            }
        })
}

/// F-0050: the day an intent was written, from its own frontmatter.
fn intent_started(ctx: &AppContext, id: &str) -> Result<String, String> {
    load_all(ctx)
        .into_iter()
        .find(|i| i.id == id)
        .map(|i| i.date)
        .ok_or_else(|| format!("Intent {} not found, so its commits cannot be selected", id))
}

/// INT-326 found the touched crates this way. INT-287 G2 names each crate by its registry row
/// (core, nsh, nsh-test), the name bump-versions and --bump both accept.
fn touched_crates(ctx: &AppContext, id: &str) -> Result<Vec<TouchedCrate>, String> {
    // F-0049, F-0050: this intent's own commits, from the day it was written.
    let started = intent_started(ctx, id)?;
    let touched = intent_git_log(&ctx.core_root, id, &started, &["--name-only", "--format="])
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())?;
    // INT-273: one rule for which crate a path is in, shared with the evidence at the question.
    let paths: Vec<&str> = touched.lines().collect();
    // INT-287 G2: the registry is read here, and an unreadable one stops the close: it is not
    // an empty one (Decision 149).
    let ws = zero_core::registry::resolve().map_err(|e| {
        format!(
            "the tool registry could not be read, so no version can be offered: {}",
            e
        )
    })?;
    crates_touched(&paths, &ws)
}

/// INT-287 G2: the crates a set of repo paths touches, in the workspace's directory order.
/// Pure: the paths and the workspace come in and nothing is read, so a test can call it.
/// The registry decides (F-0028): every versioned crate a path lies under is offered, and a
/// touched crate with no versioned row refuses the close and is named.
fn crates_touched(
    paths: &[&str],
    ws: &zero_core::registry::Workspace,
) -> Result<Vec<TouchedCrate>, String> {
    let touches = |dir: &str| paths.iter().any(|p| path_in_crate(p, dir));
    let unversioned: Vec<&str> = ws
        .unversioned
        .iter()
        .filter(|c| touches(&c.dir))
        .map(|c| c.package.as_str())
        .collect();
    if !unversioned.is_empty() {
        return Err(format!(
            "this intent touched {} with no versioned row in the tool registry, so no version can be offered. Add a [[tool]] row for each to zero/registry/tools.toml, then rerun the close",
            unversioned.join(", ")
        ));
    }
    Ok(ws
        .versioned
        .iter()
        .filter(|v| touches(&v.krate.dir))
        .map(|v| TouchedCrate {
            tool: v.row.name.clone(),
            package: v.krate.package.clone(),
            dir: v.krate.dir.clone(),
            rel: format!("{}/Cargo.toml", v.krate.dir),
        })
        .collect())
}

/// Check every --bump before anything is asked or written: the `tool=level` shape, a crate this
/// intent touched, a known level, no crate named twice. A crate answers to its registry row, its
/// package or its folder (core or engine, nsh or novashell) and is named by its row (INT-287 G2).
fn parse_bump_flags(
    raw: &[String],
    touched: &[TouchedCrate],
) -> Result<Vec<(String, Option<zero_core::version::Level>)>, String> {
    let mut out: Vec<(String, Option<zero_core::version::Level>)> = Vec::new();
    for r in raw {
        let (name, word) = r
            .split_once('=')
            .ok_or_else(|| format!("--bump {} is not tool=level", r))?;
        let tool = touched
            .iter()
            .find(|t| t.tool == name)
            .or_else(|| touched.iter().find(|t| t.package == name))
            .or_else(|| touched.iter().find(|t| t.folder() == name))
            .map(|t| t.tool.clone())
            .ok_or_else(|| {
                let seen: Vec<&str> = touched.iter().map(|t| t.tool.as_str()).collect();
                let seen = if seen.is_empty() {
                    "none".to_string()
                } else {
                    seen.join(", ")
                };
                format!(
                    "--bump {}: this intent's commits did not touch {} (touched: {})",
                    r, name, seen
                )
            })?;
        let level = if word == "skip" {
            None
        } else {
            Some(zero_core::version::Level::parse(word).ok_or_else(|| {
                format!("--bump {}: {} is not patch, minor, major or skip", r, word)
            })?)
        };
        if out.iter().any(|(t, _)| *t == tool) {
            return Err(format!("--bump names {} twice", tool));
        }
        out.push((tool, level));
    }
    Ok(out)
}

/// Ask on stderr until the answer is a level or skip. No default: the digit is a judgement about
/// the contract (INT-102 D4 and D5), so an empty or mistyped answer asks again.
fn ask_level(tool: &str, current: &str) -> Result<Option<zero_core::version::Level>, String> {
    use std::io::{BufRead, Write};
    loop {
        eprint!("    bump {} {}? [patch/minor/major/skip] > ", tool, current);
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        let n = std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("reading the answer for {}: {}", tool, e))?;
        if n == 0 {
            return Err(format!("no answer for {}: input closed", tool));
        }
        let word = line.trim();
        if matches!(word, "skip" | "s" | "n") {
            return Ok(None);
        }
        match zero_core::version::Level::parse(word) {
            Some(level) => return Ok(Some(level)),
            None => eprintln!("      '{}' is not patch, minor, major or skip", word),
        }
    }
}

/// INT-273, INT-287 ruling 2: whether a repo path lies inside the crate at `dir` (zero/engine,
/// zero/shell/novashell). Any file under the crate's folder counts. The close reads 60 days of
/// git log, whose paths keep the parent a crate had then, so the folder is also matched beneath
/// every parent in CRATE_PARENTS_HISTORY. The one rule: crates_touched decides with it and the
/// evidence shows with it, so the two cannot disagree. Whole segments only: novashell-x/ and
/// docs/novashell.md are not novashell.
fn path_in_crate(path: &str, dir: &str) -> bool {
    let folder = dir.rsplit('/').next().unwrap_or(dir);
    let under = |root: &str| {
        let key = format!("{}/", root);
        path.starts_with(&key) || path.contains(&format!("/{}", key))
    };
    under(dir)
        || zero_core::paths::CRATE_PARENTS_HISTORY
            .iter()
            .any(|parent| under(&format!("{}/{}", parent, folder)))
}

/// INT-273: one file a commit changed. `added` and `removed` are None for a binary file; `from` is
/// the old path when git detected a rename, and `path` is always the destination.
#[derive(Debug, Clone, PartialEq)]
struct EvFile {
    added: Option<u64>,
    removed: Option<u64>,
    path: String,
    from: Option<String>,
}

/// INT-273: one commit of this intent, as git log -z --numstat reports it.
#[derive(Debug, Clone, PartialEq)]
struct EvCommit {
    hash: String,
    subject: String,
    files: Vec<EvFile>,
}

/// INT-273: this intent's commits with their numstat, read from the same commit set as
/// touched_crates (the same --grep and --since), so the evidence describes exactly the work the
/// question is about. Renames stay detected: a move counts its changed lines at its destination,
/// never the whole file twice.
fn intent_commits(core_root: &str, id: &str, started: &str) -> Result<Vec<EvCommit>, String> {
    let out = intent_git_log(
        core_root,
        id,
        started,
        &["-z", "--numstat", "--format=%x01%h%x09%s"],
    )?;
    if !out.status.success() {
        return Err(format!(
            "git log exited {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(parse_numstat_z(&String::from_utf8_lossy(&out.stdout)))
}

/// INT-273: parse git log -z --numstat --format=%x01%h%x09%s. A header is \x01, the hash, a TAB
/// and the subject. A file is added TAB removed TAB path; a rename has an empty path and is
/// followed by the old and the new path as their own NUL-separated fields.
fn parse_numstat_z(raw: &str) -> Vec<EvCommit> {
    let fields: Vec<&str> = raw.split('\0').collect();
    let mut commits: Vec<EvCommit> = Vec::new();
    let mut i = 0;
    while i < fields.len() {
        let f = fields[i].trim_start_matches('\n');
        i += 1;
        if f.is_empty() {
            continue;
        }
        if let Some(head) = f.strip_prefix('\u{1}') {
            let (hash, subject) = head.split_once('\t').unwrap_or((head, ""));
            commits.push(EvCommit {
                hash: hash.to_string(),
                subject: subject.to_string(),
                files: Vec::new(),
            });
            continue;
        }
        let mut parts = f.splitn(3, '\t');
        let added = parts.next().and_then(|n| n.parse().ok());
        let removed = parts.next().and_then(|n| n.parse().ok());
        let path = parts.next().unwrap_or("");
        let file = if path.is_empty() {
            let from = fields.get(i).map(|s| s.to_string());
            let to = fields.get(i + 1).copied().unwrap_or("");
            i += 2;
            EvFile {
                added,
                removed,
                path: to.to_string(),
                from,
            }
        } else {
            EvFile {
                added,
                removed,
                path: path.to_string(),
                from: None,
            }
        };
        if let Some(c) = commits.last_mut() {
            c.files.push(file);
        }
    }
    commits
}

/// INT-273: what is printed above the question for one crate: this intent's commits that touched
/// it, the files and lines they changed under it, the tier legend and the join-key note. It
/// informs the digit and never chooses it (INT-102 D4 and D5).
fn evidence_lines(commits: &[EvCommit], tool: &str, dir: &str, id: &str) -> Vec<String> {
    struct Total {
        path: String,
        from: Option<String>,
        added: u64,
        removed: u64,
        binary: bool,
    }
    const SHOWN: usize = 8;
    let mine: Vec<&EvCommit> = commits
        .iter()
        .filter(|c| c.files.iter().any(|f| path_in_crate(&f.path, dir)))
        .collect();
    let mut out = vec![format!(
        "    {}: {} commit(s) naming INT-{}",
        tool,
        mine.len(),
        id
    )];
    for c in mine.iter().take(SHOWN) {
        out.push(format!("      {} {}", c.hash, c.subject));
    }
    if mine.len() > SHOWN {
        out.push(format!("      ... and {} more", mine.len() - SHOWN));
    }
    let mut totals: Vec<Total> = Vec::new();
    for c in &mine {
        for f in c.files.iter().filter(|f| path_in_crate(&f.path, dir)) {
            let at = match totals.iter().position(|t| t.path == f.path) {
                Some(n) => n,
                None => {
                    totals.push(Total {
                        path: f.path.clone(),
                        from: None,
                        added: 0,
                        removed: 0,
                        binary: false,
                    });
                    totals.len() - 1
                }
            };
            let t = &mut totals[at];
            if t.from.is_none() {
                t.from = f.from.clone();
            }
            match (f.added, f.removed) {
                (Some(a), Some(r)) => {
                    t.added += a;
                    t.removed += r;
                }
                _ => t.binary = true,
            }
        }
    }
    totals.sort_by(|a, b| a.path.cmp(&b.path));
    let added: u64 = totals.iter().map(|t| t.added).sum();
    let removed: u64 = totals.iter().map(|t| t.removed).sum();
    out.push(format!(
        "    {} file(s) under {}, +{} -{}",
        totals.len(),
        tool,
        added,
        removed
    ));
    for t in totals.iter().take(SHOWN) {
        let size = if t.binary {
            "binary".to_string()
        } else {
            format!("+{} -{}", t.added, t.removed)
        };
        let moved = match &t.from {
            Some(f) => format!(" (renamed from {})", f),
            None => String::new(),
        };
        out.push(format!("      {:<10} {}{}", size, t.path, moved));
    }
    if totals.len() > SHOWN {
        out.push(format!("      ... and {} more files", totals.len() - SHOWN));
    }
    out.push(
        "    tiers: major breaks a promise, minor adds one, patch fixes one or touches nothing promised"
            .to_string(),
    );
    out.push(format!(
        "    counted: only commits from the last 60 days whose message names INT-{}",
        id
    ));
    out
}

#[cfg(test)]
mod int273_tests {
    use super::{evidence_lines, parse_numstat_z, path_in_crate};
    use zero_core::paths::{CRATE_PARENTS_HISTORY, SHELL_PARENT, TOOLS_PARENT};

    // The bytes git log -z --numstat --format=%x01%h%x09%s wrote for the INT-273 scratch tree.
    // Crate directories come from the owner (INT-267 L2), never from a literal.
    fn raw() -> String {
        let a = format!("{}/novashell/src/a.rs", SHELL_PARENT);
        let b = format!("{}/novashell/src/b.rs", SHELL_PARENT);
        [
            "\u{1}a13cd9e\tINT-999: novashell renames a.rs to b.rs with one edit".to_string(),
            "\n1\t1\t".to_string(),
            a.clone(),
            b,
            "\u{1}31ebd31\tINT-999: novashell edits a.rs, engine gains e.rs".to_string(),
            "\n5\t0\tzero/engine/src/e.rs".to_string(),
            format!("3\t2\t{}", a),
            "\u{1}f064548\tINT-999: novashell gains a.rs".to_string(),
            format!("\n10\t0\t{}", a),
        ]
        .join("\u{0}")
            + "\u{0}"
    }

    #[test]
    fn numstat_z_reads_a_rename_at_its_destination() {
        let commits = parse_numstat_z(&raw());
        assert_eq!(commits.len(), 3);
        let moved = &commits[0].files[0];
        assert_eq!(moved.path, format!("{}/novashell/src/b.rs", SHELL_PARENT));
        let from = format!("{}/novashell/src/a.rs", SHELL_PARENT);
        assert_eq!(moved.from.as_deref(), Some(from.as_str()));
        assert_eq!((moved.added, moved.removed), (Some(1), Some(1)));
        assert_eq!(commits[1].files.len(), 2);
        assert_eq!(commits[2].subject, "INT-999: novashell gains a.rs");
    }

    #[test]
    fn every_number_matches_the_scratch_tree() {
        let commits = parse_numstat_z(&raw());
        let dir = format!("{}/novashell", SHELL_PARENT);
        let ns = evidence_lines(&commits, "novashell", &dir, "999").join("\n");
        let renamed = format!("(renamed from {}/novashell/src/a.rs)", SHELL_PARENT);
        assert!(
            ns.contains("novashell: 3 commit(s) naming INT-999"),
            "{}",
            ns
        );
        assert!(ns.contains("2 file(s) under novashell, +14 -3"), "{}", ns);
        assert!(ns.contains("+13 -2"), "{}", ns);
        assert!(ns.contains(&renamed), "{}", ns);
        assert!(ns.contains("tiers: major breaks a promise"), "{}", ns);
        assert!(ns.contains("whose message names INT-999"), "{}", ns);
        let en = evidence_lines(&commits, "engine", "zero/engine", "999").join("\n");
        assert!(en.contains("engine: 1 commit(s) naming INT-999"), "{}", en);
        assert!(en.contains("1 file(s) under engine, +5 -0"), "{}", en);
        assert!(!en.contains("novashell/src"), "{}", en);
    }

    #[test]
    fn one_rule_places_a_path_in_a_crate() {
        let ns = format!("{}/novashell", SHELL_PARENT);
        for parent in CRATE_PARENTS_HISTORY {
            let p = format!("{}/novashell/src/main.rs", parent);
            assert!(path_in_crate(&p, &ns), "{}", p);
        }
        // A historical parent under an older root still matches, as touched_crates always did.
        let nested = format!("old/{}/novashell/Cargo.toml", CRATE_PARENTS_HISTORY[0]);
        assert!(path_in_crate(&nested, &ns), "{}", nested);
        assert!(path_in_crate("zero/engine/src/main.rs", "zero/engine"));
        assert!(path_in_crate("zero/engine/Cargo.toml", "zero/engine"));
        // INT-287 ruling 2: any file under a crate's folder touches it, not only src and Cargo.
        assert!(path_in_crate("zero/engine/README.md", "zero/engine"));
        let git = format!("{}/zero-git", TOOLS_PARENT);
        let lib = format!("{}/src/lib.rs", git);
        assert!(path_in_crate(&lib, &git), "{}", lib);
        // A folder that only starts with a crate's name, or a file named like one, is not in it.
        let longer = format!("{}/novashell-x/src/a.rs", SHELL_PARENT);
        assert!(!path_in_crate(&longer, &ns), "{}", longer);
        assert!(!path_in_crate("zero/docs/novashell.md", &ns));
        assert!(!path_in_crate("zero/intents/complete/272-x.md", &ns));
    }
}

#[cfg(test)]
mod f0049_f0050_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static N: AtomicUsize = AtomicUsize::new(0);

    fn git(dir: &Path, args: &[&str], date: &str) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {:?}: {:?}", args, out);
    }

    /// A throwaway repository. Each commit gets its own file, message and date.
    fn repo(commits: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "f0049-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"], "2026-01-01T12:00:00");
        git(
            &dir,
            &["config", "user.email", "t@example.com"],
            "2026-01-01T12:00:00",
        );
        git(&dir, &["config", "user.name", "t"], "2026-01-01T12:00:00");
        for (n, (msg, date)) in commits.iter().enumerate() {
            std::fs::write(dir.join(format!("f{}.txt", n)), msg).unwrap();
            git(&dir, &["add", "."], date);
            git(&dir, &["commit", "-q", "-m", msg], date);
        }
        dir
    }

    fn subjects(dir: &Path, id: &str, started: &str) -> Vec<String> {
        let out = intent_git_log(dir.to_str().unwrap(), id, started, &["--format=%s"]).unwrap();
        let mut got: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(String::from)
            .collect();
        got.sort();
        got
    }

    #[test]
    fn f0049_an_id_never_matches_a_longer_id() {
        let d = repo(&[
            ("INT-29: the one", "2026-10-01T12:00:00"),
            ("INT-290: not it", "2026-10-02T12:00:00"),
            ("INT-292: not it either", "2026-10-03T12:00:00"),
            ("close (INT-29)", "2026-10-04T12:00:00"),
            ("INT-2: shorter", "2026-10-05T12:00:00"),
            ("INT-290", "2026-10-06T12:00:00"),
        ]);
        let want = vec!["INT-29: the one".to_string(), "close (INT-29)".to_string()];
        assert_eq!(subjects(&d, "29", "2026-09-01"), want);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn f0049_the_id_in_a_trailer_line_matches_too() {
        let d = repo(&[("fix: a thing", "2026-10-01T12:00:00")]);
        git(
            &d,
            &[
                "commit",
                "-q",
                "--amend",
                "-m",
                "fix: a thing\n\nIntent: INT-29",
            ],
            "2026-10-01T12:00:00",
        );
        assert_eq!(
            subjects(&d, "29", "2026-09-01"),
            vec!["fix: a thing".to_string()]
        );
        assert!(subjects(&d, "2", "2026-09-01").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn f0050_an_intent_open_longer_than_sixty_days_keeps_its_early_commits() {
        let d = repo(&[
            ("INT-5: first", "2026-02-01T12:00:00"),
            ("INT-5: middle", "2026-05-01T12:00:00"),
            ("INT-5: last", "2026-10-01T12:00:00"),
        ]);
        assert_eq!(
            subjects(&d, "5", "2026-01-15"),
            vec![
                "INT-5: first".to_string(),
                "INT-5: last".to_string(),
                "INT-5: middle".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn f0050_an_older_intent_with_the_same_number_stays_out() {
        // INT-267 was two intents: one in May to July, one from 2026-09-28.
        let d = repo(&[
            ("INT-267: the old one", "2026-05-02T12:00:00"),
            ("INT-267: the old one again", "2026-07-30T12:00:00"),
            ("INT-267: the new one", "2026-09-28T09:00:00"),
            ("INT-267: closed", "2026-10-03T12:00:00"),
        ]);
        assert_eq!(
            subjects(&d, "267", "2026-09-28"),
            vec![
                "INT-267: closed".to_string(),
                "INT-267: the new one".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_arguments_are_exactly_these() {
        assert_eq!(
            intent_log_args("292", "2026-10-17").unwrap(),
            vec![
                "-E".to_string(),
                "--grep=INT-292([^0-9]|$)".to_string(),
                "--since=2026-10-17 00:00:00".to_string()
            ]
        );
    }

    #[test]
    fn an_id_or_date_that_cannot_select_refuses_and_says_why() {
        for bad_id in ["", "29;x", "INT-29", "2 9", ".*"] {
            let e = intent_log_args(bad_id, "2026-10-17").unwrap_err();
            assert!(e.contains("not a number"), "{}: {}", bad_id, e);
        }
        for bad_date in [
            "",
            "2026-9-28",
            "28-09-2026",
            "2026-09-28T00",
            "garbage",
            "2026/09/28",
        ] {
            let e = intent_log_args("29", bad_date).unwrap_err();
            assert!(
                e.contains("INT-29") && e.contains("date: YYYY-MM-DD"),
                "{}: {}",
                bad_date,
                e
            );
        }
    }

    fn init_repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "int328-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"], "2026-11-16T12:00:00");
        git(
            &dir,
            &["config", "user.email", "t@example.com"],
            "2026-11-16T12:00:00",
        );
        git(&dir, &["config", "user.name", "t"], "2026-11-16T12:00:00");
        dir
    }

    fn commit_file(dir: &Path, rel: &str, body: &str, msg: &str, date: &str) {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, body).unwrap();
        git(dir, &["add", "--", rel], date);
        git(dir, &["commit", "-q", "-m", msg], date);
    }

    fn zero_core_ws() -> zero_core::registry::Workspace {
        let rows =
            zero_core::registry::parse("[[tool]]\nname = \"zero-core\"\nversion = \"1.2.0\"\n")
                .expect("row");
        let crates = vec![zero_core::registry::Crate {
            package: "zero-core".to_string(),
            dir: format!("{}/zero-core", zero_core::paths::TOOLS_PARENT),
        }];
        zero_core::registry::match_rows(&rows, &crates).expect("workspace")
    }

    /// Paths and crate names `intent_git_log` + `crates_touched` see for one intent.
    fn offered(dir: &Path, id: &str, started: &str) -> (Vec<String>, Vec<String>) {
        let out = intent_git_log(
            dir.to_str().unwrap(),
            id,
            started,
            &["--name-only", "--format="],
        )
        .unwrap();
        assert!(
            out.status.success(),
            "git log: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let paths: Vec<String> = text
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let tools = crates_touched(&refs, &zero_core_ws())
            .unwrap()
            .into_iter()
            .map(|c| c.tool)
            .collect();
        (paths, tools)
    }

    /// INT-328 G1: a --no-ff merge of earlier Intent commits still offers those crates.
    /// The intent is dated 2026-11-18. The work that touched zero-core is 2026-11-17.
    #[test]
    fn a_merge_of_earlier_intent_commits_still_offers_zero_core() {
        let d = init_repo();
        commit_file(&d, "base.txt", "base\n", "base", "2026-11-16T12:00:00");
        git(
            &d,
            &["checkout", "-q", "-b", "topic"],
            "2026-11-17T12:00:00",
        );
        commit_file(
            &d,
            "zero/intents/open/328-bug-batch.md",
            "---\nid: 328\ndate: 2026-11-18\nstatus: planned\n---\n",
            "INT-328: work\n\nIntent: INT-328",
            "2026-11-17T13:46:00",
        );
        commit_file(
            &d,
            &format!("{}/zero-core/src/lib.rs", zero_core::paths::TOOLS_PARENT),
            "fn x() {}\n",
            "INT-328: zero-core\n\nIntent: INT-328",
            "2026-11-17T13:50:00",
        );
        git(&d, &["checkout", "-q", "main"], "2026-11-18T12:00:00");
        git(
            &d,
            &[
                "merge",
                "--no-ff",
                "topic",
                "-m",
                "INT-328: merge\n\nIntent: INT-328",
            ],
            "2026-11-18T17:34:00",
        );
        let (paths, tools) = offered(&d, "328", "2026-11-18");
        let _ = std::fs::remove_dir_all(&d);
        assert!(
            tools.iter().any(|t| t == "zero-core"),
            "touched: {tools:?} paths: {paths:?}"
        );
    }

    /// INT-328 G1: only the merge is inside `--since`. Incoming (first-parent) paths
    /// are listed. The other parent's files are not.
    #[test]
    fn a_merge_only_window_lists_the_incoming_side_not_the_other_parent() {
        let d = init_repo();
        commit_file(&d, "base.txt", "base\n", "base", "2026-11-16T12:00:00");
        git(
            &d,
            &["checkout", "-q", "-b", "topic"],
            "2026-11-17T12:00:00",
        );
        commit_file(
            &d,
            &format!("{}/zero-core/src/lib.rs", zero_core::paths::TOOLS_PARENT),
            "fn x() {}\n",
            "INT-328: work\n\nIntent: INT-328",
            "2026-11-17T13:46:00",
        );
        git(&d, &["checkout", "-q", "main"], "2026-11-18T12:00:00");
        commit_file(
            &d,
            "README.md",
            "other parent\n",
            "INT-327: readme",
            "2026-11-18T15:00:00",
        );
        commit_file(
            &d,
            "zero/intents/open/328-bug-batch.md",
            "---\nid: 328\ndate: 2026-11-18\nstatus: planned\n---\n",
            "add the intent file",
            "2026-11-18T16:00:00",
        );
        git(
            &d,
            &[
                "merge",
                "--no-ff",
                "topic",
                "-m",
                "INT-328: merge\n\nIntent: INT-328",
            ],
            "2026-11-18T17:34:00",
        );
        let (paths, tools) = offered(&d, "328", "2026-11-18");
        let _ = std::fs::remove_dir_all(&d);
        assert!(
            tools.iter().any(|t| t == "zero-core"),
            "touched: {tools:?} paths: {paths:?}"
        );
        assert!(
            paths.iter().all(|p| !p.contains("README")),
            "other parent leaked: {paths:?}"
        );
    }

    /// F-0050 floor: a previous generation that added and then removed its file
    /// stays out. The window uses the current file's addition, not the older one.
    #[test]
    fn a_previous_generation_of_the_same_id_stays_out() {
        let d = init_repo();
        commit_file(
            &d,
            "zero/intents/open/267-old.md",
            "old\n",
            "INT-267: the old one",
            "2026-05-02T12:00:00",
        );
        git(
            &d,
            &["rm", "-q", "--", "zero/intents/open/267-old.md"],
            "2026-07-30T12:00:00",
        );
        git(
            &d,
            &["commit", "-q", "-m", "INT-267: the old one again"],
            "2026-07-30T12:00:00",
        );
        commit_file(
            &d,
            "zero/intents/open/267-new.md",
            "---\ndate: 2026-09-28\n---\n",
            "INT-267: the new one",
            "2026-09-28T09:00:00",
        );
        commit_file(
            &d,
            &format!("{}/zero-core/src/new.rs", zero_core::paths::TOOLS_PARENT),
            "new\n",
            "INT-267: closed",
            "2026-10-03T12:00:00",
        );
        let subs = subjects(&d, "267", "2026-09-28");
        let _ = std::fs::remove_dir_all(&d);
        assert!(
            !subs.iter().any(|s| s.contains("old")),
            "previous generation leaked: {subs:?}"
        );
        assert!(
            subs.iter().any(|s| s.contains("the new one")),
            "current generation missing: {subs:?}"
        );
    }

    /// INT-328 G3: the lines cicomplete and write_versions print, plain (no tty).
    #[test]
    fn a_safe_stop_and_a_partway_stop_say_which() {
        let safe = zero_core::refuse::format_stop(
            &zero_core::refuse::Stop {
                safe: true,
                reason: "zero-docs is not on PATH, so the tools index cannot be refreshed",
                changed: &[],
                finish: "cicomplete 328",
            },
            false,
        );
        let part = zero_core::refuse::format_stop(
            &zero_core::refuse::Stop {
                safe: false,
                reason: "bump failed for zero-core: its registry row was not set",
                changed: &["zero-core 1.3.0"],
                finish: "bump-versions zero-core minor",
            },
            false,
        );
        assert_eq!(
            safe,
            "Stopped safely — nothing changed\n\
             zero-docs is not on PATH, so the tools index cannot be refreshed\n\
             cicomplete 328\n"
        );
        assert_eq!(
            part,
            "Stopped partway — something changed\n\
             bump failed for zero-core: its registry row was not set\n\
             zero-core 1.3.0\n\
             bump-versions zero-core minor\n"
        );
    }
}

/// INT-271: every version decision, made and checked before the first write. A --bump decides
/// first, --skip-bumps fills the rest, a terminal asks for what is left, and anywhere else an
/// undecided crate refuses the close. Each Cargo.toml passes plan_bump here, so a manifest the
/// writer would refuse stops the close before anything changes.
fn decide_versions(
    ctx: &AppContext,
    id: &str,
    flags: &BumpFlags,
) -> Result<Vec<VersionPlan>, String> {
    use std::io::IsTerminal;
    let touched = touched_crates(ctx, id)?;
    let explicit = parse_bump_flags(&flags.bumps, &touched)?;
    let interactive = std::io::stdin().is_terminal();
    // INT-273: the work this intent did, read once and shown above each question that is asked.
    let evidence = if interactive {
        Some(intent_started(ctx, id).and_then(|s| intent_commits(&ctx.core_root, id, &s)))
    } else {
        None
    };
    let mut plans = Vec::new();
    let mut undecided: Vec<&str> = Vec::new();
    for t in &touched {
        let full = std::path::Path::new(&ctx.core_root).join(&t.rel);
        let content = std::fs::read_to_string(&full)
            .map_err(|e| format!("cannot read {}: {}", full.display(), e))?;
        let current = zero_core::version::plan_bump(&content, zero_core::version::Level::Patch)
            .map_err(|e| format!("{}: {}", full.display(), e))?
            .old;
        let level = if let Some((_, l)) = explicit.iter().find(|(tool, _)| *tool == t.tool) {
            *l
        } else if flags.skip_rest {
            None
        } else if interactive {
            match &evidence {
                Some(Ok(commits)) => {
                    for line in evidence_lines(commits, &t.tool, &t.dir, id) {
                        eprintln!("{}", line);
                    }
                }
                Some(Err(e)) => eprintln!("    evidence unavailable: {}", e),
                None => {}
            }
            ask_level(&t.tool, &current)?
        } else {
            undecided.push(&t.tool);
            continue;
        };
        if let Some(l) = level {
            zero_core::version::plan_bump(&content, l)
                .map_err(|e| format!("{}: {}", full.display(), e))?;
        }
        plans.push(VersionPlan {
            tool: t.tool.clone(),
            rel: t.rel.clone(),
            level,
        });
    }
    if !undecided.is_empty() {
        let decide: Vec<String> = undecided
            .iter()
            .map(|t| format!("--bump {}=<patch|minor|major|skip>", t))
            .collect();
        return Err(format!(
            "no terminal to ask and no decision for {}. Decide with: cicomplete {} {} (or --skip-bumps)",
            undecided.join(", "),
            id,
            decide.join(" ")
        ));
    }
    Ok(plans)
}

/// INT-306: the commit message cicomplete suggests for a version bump. cicomplete does not
/// commit. The Release trailer is what makes that commit exempt.
fn release_commit_message(id: &str, versions: &[String]) -> String {
    let list = versions.join(", ");
    format!("INT-{id}: complete; {list}\n\nIntent: INT-{id}\nRelease: {list}\n")
}

/// The commit message cicomplete suggests. When the intent file was removed, the subject says so.
fn completion_commit_message(id: &str, versions: &[String], removed: Option<&str>) -> String {
    if versions.is_empty() {
        return match removed {
            Some(path) => format!("INT-{id}: complete; removed {path}\n\nIntent: INT-{id}\n"),
            None => String::new(),
        };
    }
    let mut msg = release_commit_message(id, versions);
    if let Some(path) = removed {
        if let Some(nl) = msg.find('\n') {
            msg.insert_str(nl, &format!("; removed {path}"));
        }
    }
    msg
}

/// What `close_file` did. Staged means the intent file is gone from the index and
/// closed.tsv is staged. Undetermined means nothing was staged and the file is still there.
#[derive(Debug, PartialEq, Eq)]
pub enum CloseOutcome {
    Staged {
        last_commit: String,
        rel_path: String,
    },
    Undetermined {
        reason: String,
    },
}

/// Append one closed.tsv row, `git rm` the intent file and stage closed.tsv.
///
/// The row's commit is the last one that still has the file, so `git show <commit>:<path>`
/// reads it after the removal commit. `-f` is required because cicomplete has already
/// rewritten the working tree copy. `reason` None writes five fields. Some writes a
/// sixth, with tabs and newlines turned into spaces. An untracked file, a directory
/// that is not a git repository, or a missing git answers UNDETERMINED and leaves the
/// file where it is.
pub fn close_file(
    repo: &Path,
    rel_path: &str,
    id: &str,
    status: &str,
    title: &str,
    closed_on: &str,
    reason: Option<&str>,
) -> CloseOutcome {
    close_file_with("git", repo, rel_path, id, status, title, closed_on, reason)
}

fn close_file_with(
    git: &str,
    repo: &Path,
    rel_path: &str,
    id: &str,
    status: &str,
    title: &str,
    closed_on: &str,
    reason: Option<&str>,
) -> CloseOutcome {
    match git_output(git, repo, &["rev-parse", "--is-inside-work-tree"]) {
        Err(reason) => return CloseOutcome::Undetermined { reason },
        Ok(out) if !out.status.success() => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return CloseOutcome::Undetermined {
                reason: format!("not a git repository: {err}"),
            };
        }
        Ok(_) => {}
    }
    let tracked = match git_output(git, repo, &["ls-files", "--error-unmatch", "--", rel_path]) {
        Err(reason) => return CloseOutcome::Undetermined { reason },
        Ok(out) => out,
    };
    if !tracked.status.success() {
        return CloseOutcome::Undetermined {
            reason: format!("{rel_path} is untracked"),
        };
    }
    let logged = match git_output(git, repo, &["log", "-1", "--format=%H", "--", rel_path]) {
        Err(reason) => return CloseOutcome::Undetermined { reason },
        Ok(out) if !out.status.success() => {
            return CloseOutcome::Undetermined {
                reason: format!(
                    "git log failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            };
        }
        Ok(out) => out,
    };
    let last_commit = String::from_utf8_lossy(&logged.stdout).trim().to_string();
    if last_commit.is_empty() {
        return CloseOutcome::Undetermined {
            reason: format!("no commit has {rel_path}"),
        };
    }
    let tsv_rel = "zero/intents/closed.tsv";
    let tsv = repo.join(tsv_rel);
    if let Some(parent) = tsv.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            return CloseOutcome::Undetermined {
                reason: format!("could not create {}: {err}", parent.display()),
            };
        }
    }
    let title = title.replace(['\t', '\n', '\r'], " ");
    let mut row = format!("{id}\t{status}\t{closed_on}\t{last_commit}\t{title}");
    if let Some(reason) = reason {
        let reason = reason.replace(['\t', '\n', '\r'], " ");
        row.push('\t');
        row.push_str(&reason);
    }
    row.push('\n');
    let existing = match fs::read_to_string(&tsv) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return CloseOutcome::Undetermined {
                reason: format!("closed.tsv could not be read: {err}"),
            };
        }
    };
    let mut body = existing;
    if body.is_empty() {
        body.push_str("id\tstatus\tclosed\tlast_commit\ttitle\treason\n");
    } else if !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(&row);
    if let Err(err) = fs::write(&tsv, body) {
        return CloseOutcome::Undetermined {
            reason: format!("closed.tsv could not be written: {err}"),
        };
    }
    if let Err(reason) = git_ok(git, repo, &["add", "--", tsv_rel]) {
        return CloseOutcome::Undetermined { reason };
    }
    if let Err(reason) = git_ok(git, repo, &["rm", "-f", "--", rel_path]) {
        return CloseOutcome::Undetermined { reason };
    }
    CloseOutcome::Staged {
        last_commit,
        rel_path: rel_path.to_string(),
    }
}

fn git_output(git: &str, repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = if git == "git" {
        crate::git_env::git_scrubbed()
    } else {
        std::process::Command::new(git)
    };
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|err| format!("git could not run: {err}"))
}

fn git_ok(git: &str, repo: &Path, args: &[&str]) -> Result<(), String> {
    let out = git_output(git, repo, args)?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "git {} failed: {}",
        args.first().copied().unwrap_or(""),
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

fn repo_relative(repo: &Path, path: &Path) -> Option<String> {
    let repo = repo.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    let rel = path.strip_prefix(&repo).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

/// INT-328: a close that stops says whether anything changed, then the reason and
/// the one command that finishes it.
fn stop_close(safe: bool, reason: &str, changed: &[&str], finish: &str) {
    zero_core::refuse::print_stop(&zero_core::refuse::Stop {
        safe,
        reason,
        changed,
        finish,
    });
}

/// INT-271: write every planned bump through the one owner, then sync Cargo.lock for it. Returns
/// the Versions receipt for the intent. A write that fails stops the close: the caller does not
/// move the intent, and the message names what was written and how to finish.
fn write_versions(
    ctx: &AppContext,
    id: &str,
    plans: &[VersionPlan],
) -> CoreResult<(String, Vec<String>)> {
    if plans.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let mut receipt = String::from("\n## Versions\n");
    let mut written: Vec<String> = Vec::new();
    let mut bumped: Vec<Bumped> = Vec::new();
    let registry = zero_core::paths::tools_registry();
    // INT-292: the tools index is refreshed after the last bump, so the binary that does it is
    // found before the first write. A close that bumps nothing runs no refresh.
    let docs = if plans.iter().any(|p| p.level.is_some()) {
        match find_in(&std::env::var("PATH").unwrap_or_default(), "zero-docs") {
            Some(found) => Some(found),
            None => {
                let finish = format!("cicomplete {id}");
                stop_close(
                    true,
                    "zero-docs is not on PATH, so the tools index cannot be refreshed",
                    &[],
                    &finish,
                );
                return Err(crate::errors::CoreError::Reported(
                    "zero-docs is not on PATH".to_string(),
                ));
            }
        }
    } else {
        None
    };
    // INT-287 G3: every planned row is checked before the first write, so a row the writer
    // cannot set refuses the close with no Cargo.toml bumped.
    if let Err(e) = rows_writable(&registry, plans) {
        let finish = format!("cicomplete {id}");
        stop_close(true, &e, &[], &finish);
        return Err(crate::errors::CoreError::Reported(e));
    }
    println!();
    println!("  {} Versions", "\u{1f4e6}".normal());
    for (i, p) in plans.iter().enumerate() {
        let Some(level) = p.level else {
            println!("    {} {} skipped", "\u{25e6}".dimmed(), p.tool);
            receipt.push_str(&format!("- {} skipped\n", p.tool));
            continue;
        };
        let full = std::path::Path::new(&ctx.core_root).join(&p.rel);
        match bump_one(Path::new(&ctx.core_root), &registry, p, level) {
            Ok((old, new)) => {
                println!(
                    "    {} {} {} -> {} ({})",
                    "\u{2713}".green(),
                    p.tool,
                    old,
                    new,
                    level.as_str()
                );
                receipt.push_str(&format!(
                    "- {} {} -> {} ({})\n",
                    p.tool,
                    old,
                    new,
                    level.as_str()
                ));
                written.push(format!("{} {}", p.tool, new));
                bumped.push(Bumped {
                    tool: p.tool.clone(),
                    rel: p.rel.clone(),
                    new: new.clone(),
                });
                if let Err(e) = sync_lock(ctx, &full, &p.tool, &new) {
                    let changed: Vec<&str> = written.iter().map(String::as_str).collect();
                    let reason = format!("bump failed for {}: {}", p.tool, e);
                    stop_close(
                        changed.is_empty(),
                        &reason,
                        &changed,
                        &format!("cicomplete {id}"),
                    );
                    return Err(crate::errors::CoreError::Reported(e));
                }
            }
            Err(failed) => {
                let (e, from) = match failed {
                    BumpFailed::Nothing(e) => (e, i),
                    BumpFailed::CargoOnly { new, why } => {
                        written.push(format!("{} {} in Cargo.toml only", p.tool, new));
                        let e = format!(
                            "its registry row was not set to {} ({}); set it in registry/tools.toml",
                            new, why
                        );
                        (e, i + 1)
                    }
                };
                let rest: Vec<String> = plans[from..]
                    .iter()
                    .filter_map(|q| {
                        q.level
                            .map(|l| format!("bump-versions {} {}", q.tool, l.as_str()))
                    })
                    .collect();
                let changed: Vec<&str> = written.iter().map(String::as_str).collect();
                let finish = if rest.len() == 1 {
                    rest[0].clone()
                } else if rest.is_empty() {
                    format!("cicomplete {id}")
                } else {
                    rest.join("; ")
                };
                let reason = format!("bump failed for {}: {}", p.tool, e);
                stop_close(changed.is_empty(), &reason, &changed, &finish);
                return Err(crate::errors::CoreError::Reported(format!(
                    "bump failed for {}",
                    p.tool
                )));
            }
        }
    }
    // INT-292: after the last bump the tools index is refreshed, then registry row, Cargo.lock
    // and index are checked against each bumped Cargo.toml. A disagreement stops the close.
    if let Some(docs) = docs {
        let root = Path::new(&ctx.core_root);
        let step =
            refresh_index(root, &docs).and_then(|_| verify_bumped(root, &registry, &docs, &bumped));
        match step {
            Ok(()) => println!(
                "      {} tools index refreshed and checked",
                "\u{2713}".green()
            ),
            Err(why) => {
                let changed: Vec<&str> = written.iter().map(String::as_str).collect();
                let reason = format!("bump written but the docs do not agree: {why}");
                stop_close(
                    changed.is_empty(),
                    &reason,
                    &changed,
                    "zero-docs readme-index",
                );
                return Err(crate::errors::CoreError::Reported(
                    "the tools index does not match the bump".to_string(),
                ));
            }
        }
    }
    Ok((receipt, written))
}

/// INT-292: one crate the close bumped, as it must now read in the registry, Cargo.lock and the
/// tools index.
struct Bumped {
    tool: String,
    rel: String,
    new: String,
}

/// INT-292: the first directory on `path_var` that holds an executable file called `name`.
fn find_in(path_var: &str, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    path_var
        .split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(name))
        .find(|p| {
            p.metadata()
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
}

/// INT-292: run `zero-docs readme-index` so the tools index states the versions just written.
/// The binary is a parameter so tests need no PATH change.
fn refresh_index(root: &Path, docs: &Path) -> Result<(), String> {
    let out = std::process::Command::new(docs)
        .arg("readme-index")
        .current_dir(root)
        .output()
        .map_err(|e| format!("cannot run {}: {}", docs.display(), e))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "{} readme-index exited {}: {}",
        docs.display(),
        out.status
            .code()
            .map_or("by signal".to_string(), |c| c.to_string()),
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

/// INT-292: the version of tool `tool` in the registry text, if its row has one.
fn registry_version(text: &str, tool: &str) -> Option<String> {
    let want = format!("name = \"{}\"", tool);
    text.split("[[tool]]")
        .find(|block| block.lines().any(|l| l.trim() == want))
        .and_then(|block| {
            block.lines().find_map(|l| {
                l.trim()
                    .strip_prefix("version = \"")
                    .map(|v| v.trim_end_matches('"').to_string())
            })
        })
}

/// INT-292: every version Cargo.lock holds for package `pkg`. Empty means the lock does not
/// list it.
fn lock_versions(lock: &str, pkg: &str) -> Vec<String> {
    let want = format!("name = \"{}\"", pkg);
    let mut found = Vec::new();
    let mut lines = lock.lines();
    while let Some(l) = lines.next() {
        if l.trim() == want {
            if let Some(v) = lines
                .next()
                .and_then(|n| n.trim().strip_prefix("version = \""))
            {
                found.push(v.trim_end_matches('"').to_string());
            }
        }
    }
    found
}

/// INT-292: the cargo package name in a crate's own Cargo.toml (the same read sync_lock uses).
fn cargo_pkg(toml: &Path) -> Option<String> {
    std::fs::read_to_string(toml).ok().and_then(|c| {
        c.lines()
            .find(|l| l.trim_start().starts_with("name = "))
            .map(|l| {
                l.trim()
                    .trim_start_matches("name = ")
                    .trim_matches('"')
                    .to_string()
            })
    })
}

/// INT-292: after the refresh, every bumped crate must read the same in the registry row,
/// Cargo.lock and the tools index. Returns every disagreement, so one refusal names them all.
/// A Cargo.lock that is missing or does not list the package is not a disagreement.
fn verify_bumped(
    root: &Path,
    registry: &Path,
    docs: &Path,
    bumped: &[Bumped],
) -> Result<(), String> {
    let mut bad: Vec<String> = Vec::new();
    let reg = std::fs::read_to_string(registry).unwrap_or_default();
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap_or_default();
    for b in bumped {
        match registry_version(&reg, &b.tool) {
            Some(v) if v == b.new => {}
            Some(v) => bad.push(format!(
                "{}: registry row says {}, Cargo.toml says {}",
                b.tool, v, b.new
            )),
            None => bad.push(format!(
                "{}: registry row has no version, Cargo.toml says {}",
                b.tool, b.new
            )),
        }
        if let Some(pkg) = cargo_pkg(&root.join(&b.rel)) {
            let held = lock_versions(&lock, &pkg);
            if !held.is_empty() && !held.contains(&b.new) {
                bad.push(format!(
                    "{}: Cargo.lock says {}, Cargo.toml says {}",
                    b.tool,
                    held.join("/"),
                    b.new
                ));
            }
        }
    }
    match std::process::Command::new(docs)
        .arg("check")
        .current_dir(root)
        .output()
    {
        Ok(o) if o.status.success() => {}
        Ok(o) => bad.push(format!(
            "tools index: zero-docs check exited {}: {}",
            o.status
                .code()
                .map_or("by signal".to_string(), |c| c.to_string()),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => bad.push(format!("tools index: cannot run {}: {}", docs.display(), e)),
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(bad.join("; "))
    }
}

#[cfg(test)]
mod int292_refresh_tests {
    use super::{find_in, lock_versions, refresh_index, registry_version, verify_bumped, Bumped};
    use std::path::{Path, PathBuf};

    /// `/bin/true` answers every subcommand with exit 0, `/bin/false` with exit 1, so the tests
    /// stand in for zero-docs without a script or a PATH change.
    const OK: &str = "/bin/true";
    const STALE: &str = "/bin/false";

    fn demo(
        tag: &str,
        reg_version: &str,
        lock_version: Option<&str>,
    ) -> (PathBuf, PathBuf, Vec<Bumped>) {
        let root = std::env::temp_dir().join(format!("zero-292-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("crates/demo")).unwrap();
        std::fs::write(
            root.join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"1.3.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let registry = root.join("tools.toml");
        std::fs::write(
            &registry,
            format!(
                "[[tool]]\nname = \"demo\"\nversion = \"{}\"\ntype = \"rust\"\n",
                reg_version
            ),
        )
        .unwrap();
        if let Some(v) = lock_version {
            std::fs::write(
                root.join("Cargo.lock"),
                format!("[[package]]\nname = \"other\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"demo\"\nversion = \"{}\"\n", v),
            )
            .unwrap();
        }
        let bumped = vec![Bumped {
            tool: "demo".into(),
            rel: "crates/demo/Cargo.toml".into(),
            new: "1.3.0".into(),
        }];
        (root, registry, bumped)
    }

    /// INT-292: a close that bumps must not finish while the index still states the old version.
    #[test]
    fn a_stale_index_refuses_the_close() {
        let (root, registry, bumped) = demo("stale", "1.3.0", Some("1.3.0"));
        let err = verify_bumped(&root, &registry, Path::new(STALE), &bumped).unwrap_err();
        assert!(err.contains("tools index"), "{}", err);
    }

    #[test]
    fn a_refresh_that_fails_refuses_the_close() {
        let (root, _, _) = demo("refresh", "1.3.0", None);
        let err = refresh_index(&root, Path::new(STALE)).unwrap_err();
        assert!(err.contains("readme-index exited 1"), "{}", err);
        assert!(refresh_index(&root, Path::new(OK)).is_ok());
    }

    /// The sync_lock warning-only gap: a lock entry left at the old version refuses.
    #[test]
    fn a_lock_entry_at_the_old_version_refuses_the_close() {
        let (root, registry, bumped) = demo("lock", "1.3.0", Some("1.2.9"));
        let err = verify_bumped(&root, &registry, Path::new(OK), &bumped).unwrap_err();
        assert!(err.contains("Cargo.lock says 1.2.9"), "{}", err);
    }

    #[test]
    fn a_registry_row_at_the_old_version_refuses_the_close() {
        let (root, registry, bumped) = demo("row", "1.2.9", Some("1.3.0"));
        let err = verify_bumped(&root, &registry, Path::new(OK), &bumped).unwrap_err();
        assert!(err.contains("registry row says 1.2.9"), "{}", err);
    }

    #[test]
    fn every_disagreement_is_named_in_one_refusal() {
        let (root, registry, bumped) = demo("all", "1.2.9", Some("1.2.9"));
        let err = verify_bumped(&root, &registry, Path::new(STALE), &bumped).unwrap_err();
        assert!(
            err.contains("registry row")
                && err.contains("Cargo.lock")
                && err.contains("tools index"),
            "{}",
            err
        );
    }

    #[test]
    fn agreement_everywhere_passes_and_a_missing_lock_is_not_a_disagreement() {
        let (root, registry, bumped) = demo("agree", "1.3.0", Some("1.3.0"));
        assert!(verify_bumped(&root, &registry, Path::new(OK), &bumped).is_ok());
        let (root, registry, bumped) = demo("nolock", "1.3.0", None);
        assert!(verify_bumped(&root, &registry, Path::new(OK), &bumped).is_ok());
    }

    #[test]
    fn the_parsers_read_the_row_and_the_lock() {
        let reg = "[[tool]]\nname = \"a\"\nversion = \"1.0.0\"\n\n[[tool]]\nname = \"demo\"\nversion = \"2.0.0\"\n";
        assert_eq!(registry_version(reg, "demo").as_deref(), Some("2.0.0"));
        assert_eq!(registry_version(reg, "missing"), None);
        let lock = "[[package]]\nname = \"demo\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"demo\"\nversion = \"2.0.0\"\n";
        assert_eq!(lock_versions(lock, "demo"), vec!["1.0.0", "2.0.0"]);
        assert!(lock_versions(lock, "nope").is_empty());
    }

    #[test]
    fn zero_docs_is_found_on_a_path_and_a_missing_one_is_none() {
        assert!(find_in("/nonexistent-292:/bin", "true").is_some());
        assert!(find_in("/nonexistent-292", "zero-docs").is_none());
        assert!(find_in("", "true").is_none());
    }
}

/// INT-287 G3: every planned row, checked against the registry before the close writes
/// anything. A row the one writer cannot set refuses here, so no Cargo.toml is bumped first.
fn rows_writable(registry: &Path, plans: &[VersionPlan]) -> Result<(), String> {
    let text = std::fs::read_to_string(registry)
        .map_err(|e| format!("cannot read {} -- {}", registry.display(), e))?;
    for p in plans.iter().filter(|p| p.level.is_some()) {
        zero_core::registry::can_set(&text, &p.tool)
            .map_err(|e| format!("{}: {}", registry.display(), e))?;
    }
    Ok(())
}

/// Why bump_one stopped, and whether the crate's Cargo.toml was already written.
#[derive(Debug)]
enum BumpFailed {
    /// Nothing was written for this crate.
    Nothing(String),
    /// Cargo.toml holds `new`; the registry row does not.
    CargoOnly { new: String, why: String },
}

/// INT-287 G3: one planned crate's writes under the repo root `root`: its Cargo.toml through
/// apply_bump, then its row in the registry at `registry` through the one writer, so the close
/// leaves the two agreeing (F-0029). Returns its old and new version.
fn bump_one(
    root: &Path,
    registry: &Path,
    p: &VersionPlan,
    level: zero_core::version::Level,
) -> Result<(String, String), BumpFailed> {
    let (old, new) =
        zero_core::version::apply_bump(&root.join(&p.rel), level).map_err(BumpFailed::Nothing)?;
    match zero_core::registry::write_version(registry, &p.tool, &new) {
        Ok(_) => Ok((old, new)),
        Err(why) => Err(BumpFailed::CargoOnly { new, why }),
    }
}

/// INT-125: keep Cargo.lock in step with a bump. The cargo package name comes from the crate's
/// own Cargo.toml, not the tool id. A missing name, a failed update, or no cargo stops the close
/// and names `tool`.
fn sync_lock(ctx: &AppContext, toml: &std::path::Path, tool: &str, new: &str) -> Result<(), String> {
    let pkg = std::fs::read_to_string(toml).ok().and_then(|c| {
        c.lines()
            .find(|l| l.trim_start().starts_with("name = "))
            .map(|l| {
                l.trim()
                    .trim_start_matches("name = ")
                    .trim_matches('"')
                    .to_string()
            })
    });
    let Some(pkg) = pkg else {
        return Err(format!(
            "{tool}: Cargo.toml has no name line, so Cargo.lock was not synced"
        ));
    };
    let lock = std::process::Command::new("cargo")
        .args(["update", "-p", &pkg, "--precise", new])
        .current_dir(&ctx.core_root)
        .output();
    match lock {
        Ok(o) if o.status.success() => {
            println!(
                "      {} Cargo.lock synced ({} {})",
                "\u{2713}".green(),
                pkg.dimmed(),
                new.dimmed()
            );
            Ok(())
        }
        Ok(o) => Err(format!(
            "{tool}: cargo update failed, so Cargo.lock was not synced: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!(
            "{tool}: cargo is not available, so Cargo.lock was not synced: {e}"
        )),
    }
}

#[cfg(test)]
mod int287_close_tests {
    use super::{bump_one, crates_touched, rows_writable, BumpFailed, VersionPlan};
    use std::path::{Path, PathBuf};
    use zero_core::paths::SHELL_PARENT;
    use zero_core::registry::{match_rows, parse, Crate};
    use zero_core::version::Level;

    /// F-0028: the close offered a version only to five crates named in code, so nsh-test
    /// changed in e1a19f83 and INT-285 closed without asking. A crate the registry versions is
    /// offered when the intent touched it, whatever its name.
    #[test]
    fn a_touched_crate_outside_the_old_five_is_offered() {
        let rows = parse(concat!(
            "[[tool]]\nname = \"nsh-test\"\nversion = \"2.0.3\"\n",
            "type = \"rust\"\nretired = false\n",
        ))
        .unwrap();
        let dir = format!("{}/nsh-test", SHELL_PARENT);
        let crates = vec![Crate {
            package: "nsh-test".into(),
            dir: dir.clone(),
        }];
        let ws = match_rows(&rows, &crates).unwrap();
        let path = format!("{}/src/main.rs", dir);
        let got: Vec<String> = crates_touched(&[path.as_str()], &ws)
            .unwrap()
            .iter()
            .map(|t| t.tool.to_string())
            .collect();
        assert_eq!(got, ["nsh-test"]);
    }

    /// A touched workspace crate the registry does not version stops the close and is named,
    /// rather than being left out of the question (INT-287 G2).
    #[test]
    fn a_touched_crate_with_no_versioned_row_refuses_and_names_it() {
        let rows = parse("[[tool]]\nname = \"nsh-test\"\nversion = \"2.0.3\"\n").unwrap();
        let crates = vec![
            Crate {
                package: "nsh-test".into(),
                dir: format!("{}/nsh-test", SHELL_PARENT),
            },
            Crate {
                package: "zero-unrowed".into(),
                dir: format!("{}/zero-unrowed", SHELL_PARENT),
            },
        ];
        let ws = match_rows(&rows, &crates).unwrap();
        let path = format!("{}/zero-unrowed/src/lib.rs", SHELL_PARENT);
        let err = crates_touched(&[path.as_str()], &ws)
            .err()
            .expect("a crate with no versioned row must refuse");
        assert!(err.contains("zero-unrowed"), "{}", err);
    }

    /// A temporary repo root with one crate, demo 1.2.3, and a registry at `registry_text`.
    fn demo_tree(tag: &str, registry_text: &str) -> (PathBuf, PathBuf, VersionPlan) {
        let root = std::env::temp_dir().join(format!("zero-close-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("crates/demo")).unwrap();
        std::fs::write(
            root.join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"1.2.3\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let registry = root.join("tools.toml");
        std::fs::write(&registry, registry_text).unwrap();
        let plan = VersionPlan {
            tool: "demo".into(),
            rel: "crates/demo/Cargo.toml".into(),
            level: Some(Level::Minor),
        };
        (root, registry, plan)
    }

    fn cargo_version(root: &Path) -> String {
        let toml = std::fs::read_to_string(root.join("crates/demo/Cargo.toml")).unwrap();
        toml.lines()
            .find_map(|l| l.strip_prefix("version = \""))
            .map(|v| v.trim_end_matches('"').to_string())
            .unwrap()
    }

    /// F-0029: the close bumped Cargo.toml and left the registry row at the old version, so
    /// every bump needed a follow-up registry commit, and nsh-test 2.0.1 stayed wrong until
    /// integrity's drift check caught it.
    #[test]
    fn a_bump_moves_the_registry_row_with_the_crate() {
        let (root, registry, plan) = demo_tree(
            "moves",
            "[[tool]]\nname = \"demo\"\nversion = \"1.2.3\"\ntype = \"rust\"\n",
        );
        let got = bump_one(&root, &registry, &plan, Level::Minor);
        let row = zero_core::registry::read_in(&registry).unwrap()[0]
            .version
            .clone();
        let cargo = cargo_version(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(got.unwrap(), ("1.2.3".to_string(), "1.3.0".to_string()));
        assert_eq!(cargo, "1.3.0");
        assert_eq!(row, "1.3.0", "the registry row moves with Cargo.toml");
    }

    /// A planned crate with no row the writer can set refuses before anything is written; a
    /// skipped crate is not asked about.
    #[test]
    fn a_planned_crate_with_no_row_refuses_before_any_write() {
        let (root, registry, plan) =
            demo_tree("norow", "[[tool]]\nname = \"other\"\nversion = \"1.0.0\"\n");
        let skipped = VersionPlan {
            tool: "demo".into(),
            rel: plan.rel.clone(),
            level: None,
        };
        let refused = rows_writable(&registry, std::slice::from_ref(&plan));
        let quiet = rows_writable(&registry, &[skipped]);
        let cargo = cargo_version(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let err = refused.unwrap_err();
        assert!(err.contains("no row named demo"), "{}", err);
        assert!(quiet.is_ok(), "a skipped crate has nothing to write");
        assert_eq!(cargo, "1.2.3", "nothing was bumped");
    }

    /// When the row cannot be set after Cargo.toml was written, the failure says so and
    /// carries the new version, so the message can tell the reader what is already on disk.
    #[test]
    fn a_row_that_cannot_be_set_after_the_bump_says_cargo_was_written() {
        let (root, registry, plan) = demo_tree(
            "cargoonly",
            "[[tool]]\nname = \"other\"\nversion = \"1.0.0\"\n",
        );
        let got = bump_one(&root, &registry, &plan, Level::Minor);
        let cargo = cargo_version(&root);
        std::fs::remove_dir_all(&root).unwrap();
        match got {
            Err(BumpFailed::CargoOnly { new, why }) => {
                assert_eq!(new, "1.3.0");
                assert!(why.contains("no row named demo"), "{}", why);
            }
            other => panic!("expected CargoOnly, got {:?}", other),
        }
        assert_eq!(cargo, "1.3.0");
    }
}

#[cfg(test)]
mod int271_close_tests {
    use super::{parse_bump_flags, TouchedCrate};
    use zero_core::paths::SHELL_PARENT;
    use zero_core::version::Level;

    /// The two crates this module always tested, named as the registry names them (INT-287 G2).
    fn touched() -> Vec<TouchedCrate> {
        [
            ("nsh", "novashell", format!("{}/novashell", SHELL_PARENT)),
            ("core", "core", "zero/engine".to_string()),
        ]
        .into_iter()
        .map(|(tool, package, dir)| TouchedCrate {
            tool: tool.into(),
            package: package.into(),
            rel: format!("{}/Cargo.toml", dir),
            dir,
        })
        .collect()
    }

    fn flags(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_bump_names_a_touched_crate_and_a_level() {
        let got = parse_bump_flags(&flags(&["novashell=minor", "core=skip"]), &touched()).unwrap();
        assert_eq!(
            got,
            vec![
                ("nsh".to_string(), Some(Level::Minor)),
                ("core".to_string(), None)
            ]
        );
    }

    #[test]
    fn a_crate_answers_to_its_row_package_or_folder() {
        for (name, row) in [
            ("nsh", "nsh"),
            ("novashell", "nsh"),
            ("core", "core"),
            ("engine", "core"),
        ] {
            let flag = format!("{}=patch", name);
            let got = parse_bump_flags(&flags(&[flag.as_str()]), &touched()).unwrap();
            assert_eq!(got, vec![(row.to_string(), Some(Level::Patch))], "{}", name);
        }
    }

    #[test]
    fn every_bad_bump_is_refused_before_anything_is_asked() {
        for bad in [
            "novashell",
            "novashell=ptach",
            "frob=patch",
            "db-browse=patch",
            "novashell=",
        ] {
            assert!(
                parse_bump_flags(&flags(&[bad]), &touched()).is_err(),
                "{} should be refused",
                bad
            );
        }
        assert!(
            parse_bump_flags(&flags(&["novashell=patch", "novashell=minor"]), &touched()).is_err()
        );
        // Two names for one crate are still one crate named twice.
        assert!(parse_bump_flags(&flags(&["nsh=patch", "novashell=minor"]), &touched()).is_err());
    }
}

/// INT-386. Err when a declared finding is not solved on this branch, or a commit of
/// this intent names F-NNNN in its subject or body without a Fixes: or Refs: trailer
/// for that same id. Nothing here writes.
fn close_findings_ok(ctx: &AppContext, intent: &Intent) -> Result<(), String> {
    let named = trace::fixes(&ctx.core_root).unwrap_or_default();
    let mut problems = Vec::new();
    for id in &intent.fixes {
        let solved = named.iter().any(|(fid, _)| fid == id);
        if !solved {
            problems.push(format!(
                "{id} is not solved on this branch. Add --trailer 'Fixes: {id}' to the commit that fixed it, or remove it from fixes: if this intent does not fix it"
            ));
        }
    }
    if let Ok(out) = intent_git_log(
        &ctx.core_root,
        &intent.id,
        &intent.date,
        &["--format=%H%x1f%B%x1e"],
    ) {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for record in text.split('\u{1e}') {
                let Some((hash, message)) = record.split_once('\u{1f}') else {
                    continue;
                };
                let hash = hash.trim();
                if hash.is_empty() {
                    continue;
                }
                for id in trace::unmarked_mentions(message) {
                    problems.push(format!(
                        "commit {hash} names {id} with no Fixes: or Refs: trailer"
                    ));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Ok(Some(title)) when this call completed the intent, Ok(None) when it was already
/// complete. The dispatcher hands the title to Friday (INT-368); Core does not call it.
pub fn complete_intent(
    ctx: &AppContext,
    id: &str,
    flags: &BumpFlags,
) -> CoreResult<Option<String>> {
    ctx.capabilities.require(
        "intent",
        &[
            Capability::FilesystemReadHome,
            Capability::FilesystemWriteHome,
        ],
    )?;

    let intents = load_all(ctx);
    let intent = intents
        .iter()
        .find(|i| i.id == id)
        .ok_or_else(|| crate::errors::CoreError::Runtime(format!("Intent {} not found", id)))?;

    if intent.status == "complete" {
        println!("  {} Intent {} is already complete", "✅".green(), id);
        return Ok(None);
    }

    // INT-332: block cicomplete if open gates exist without formal deferral
    let base = ctx.fpath("intents");
    let gate_file = match finder::find_intent_file(&base, id, folders::ACTIVE) {
        Some(p) => p,
        None => {
            let msg = format!(
                "intent {} has no file in {}",
                id,
                folders::ACTIVE.join(", ")
            );
            let finish = format!("cicomplete {id}");
            stop_close(true, &msg, &[], &finish);
            return Err(crate::errors::CoreError::Reported(msg));
        }
    };
    {
        let path = &gate_file;
        let file_content = std::fs::read_to_string(path).unwrap_or_default();
        if let Err(refusal) = gates::check_completion(&file_content) {
            let msg = gates::summary(&refusal);
            let finish = format!("cicomplete {id}");
            stop_close(true, &msg, &[], &finish);
            let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
            println!();
            for (n, line) in gates::explain(&refusal, &today).iter().enumerate() {
                if n == 0 {
                    println!("  {} {}", "🚫".normal(), line);
                } else {
                    println!("  {}", line);
                }
            }
            return Err(crate::errors::CoreError::Reported(msg));
        }
    }

    // INT-386. Before decide_versions writes anything. The same stop_close the gate uses.
    if let Err(msg) = close_findings_ok(ctx, intent) {
        let finish = format!("cicomplete {id}");
        stop_close(true, &msg, &[], &finish);
        return Err(crate::errors::CoreError::Reported(msg));
    }

    // INT-271: every version decision is made and checked here, before anything is written.
    let planned = match decide_versions(ctx, id, flags) {
        Ok(p) => p,
        Err(msg) => {
            let finish = format!("cicomplete {id}");
            stop_close(true, &msg, &[], &finish);
            return Err(crate::errors::CoreError::Reported(msg));
        }
    };

    // Auto-checkpoint before completion
    println!("  {} Auto-checkpointing before completion...", "→".dimmed());
    crate::domains::checkpoint::auto(ctx, &format!("intent-{}-complete", id))?;
    // INT-271: write every planned bump. A failure stops here and the intent is not moved.
    // INT-320: close_file runs only after this succeeds.
    let (receipt, written) = write_versions(ctx, id, &planned)?;

    // The gate check read this file. Status is written first, so a close that cannot
    // remove it leaves status complete exactly as before.
    let content = fs::read_to_string(&gate_file).map_err(crate::errors::CoreError::Io)?;
    let updated = set_frontmatter_status(
        &content,
        &["planned", "future", "in-progress", "deferred"],
        "complete",
    );
    // INT-271: the Versions receipt rides in the same write as the status.
    let updated = updated + &receipt;
    fs::write(&gate_file, updated).map_err(crate::errors::CoreError::Io)?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let outcome = match repo_relative(Path::new(&ctx.core_root), &gate_file) {
        Some(rel) => close_file(
            Path::new(&ctx.core_root),
            &rel,
            &intent.id,
            "complete",
            &intent.title,
            &today,
            None,
        ),
        None => CloseOutcome::Undetermined {
            reason: "the intent file is not inside the repository".to_string(),
        },
    };

    // INT-251 v23: emit to unified event bus. INT-271: after the move, so a close that stopped
    // on a failed bump never announces a completion.
    let _ = crate::domains::events::emit(
        ctx,
        "intent",
        "intent_completed",
        &intent_event_payload(id),
        "core",
        None,
    );

    // Clear focus if this was the focused intent
    if let Some(f) = read_focus() {
        if f.id == id {
            let _ = fs::remove_file(focus_file());
        }
    }

    println!("{}", "✅ Intent Complete".bold());
    println!("{}", "━".repeat(50).dimmed());
    println!("  {} {}", "ID:    ".dimmed(), intent.id.bright_white());
    println!("  {} {}", "Title: ".dimmed(), intent.title.bright_white());
    println!("  {} → {}", "State: ".dimmed(), "complete".bright_green());
    match &outcome {
        CloseOutcome::Staged {
            last_commit,
            rel_path,
        } => {
            println!(
                "  {} removed {} and staged closed.tsv",
                "📁".dimmed(),
                rel_path
            );
            println!(
                "  {} read the old text: git show {}:{}",
                "📁".dimmed(),
                last_commit,
                rel_path
            );
        }
        CloseOutcome::Undetermined { reason } => {
            println!("  {} removal UNDETERMINED: {}", "📁".dimmed(), reason);
            println!(
                "  {} Status is complete. The file stays in open/. Older finished intents: git log --diff-filter=D -- zero/intents",
                "📁".dimmed()
            );
        }
    }
    let removed = match &outcome {
        CloseOutcome::Staged { rel_path, .. } => Some(rel_path.as_str()),
        CloseOutcome::Undetermined { .. } => None,
    };
    if !written.is_empty() || removed.is_some() {
        println!();
        println!(
            "  {} cicomplete does not commit. Suggested commit message:",
            "\u{1f4dd}".normal()
        );
        print!("{}", completion_commit_message(id, &written, removed));
    }
    println!("{}", "━".repeat(50).dimmed());

    // INT-247 Phase 4: show newly unblocked intents + simple retrospective
    {
        let all = load_all(ctx);
        let newly_unblocked: Vec<String> = all
            .iter()
            .filter(|i| i.status == "planned")
            .filter(|i| {
                i.depends_on.contains(&intent.id)
                    && i.depends_on.iter().all(|dep| {
                        dep == id || all.iter().any(|x| &x.id == dep && x.status == "complete")
                    })
            })
            .map(|i| format!("INT-{} -- {}", i.id, i.title))
            .collect();
        if !newly_unblocked.is_empty() {
            println!();
            println!("  {} Newly unblocked:", "🔓".green());
            for u in &newly_unblocked {
                println!("    {} {} is now ready to start", "◦".bright_green(), u);
            }
        }
        let commits = crate::git_env::git_scrubbed()
            .args([
                "-C",
                &ctx.core_root,
                "log",
                "--oneline",
                &format!("--grep=INT-{}", id),
                "--since=30 days ago",
            ])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().count())
            .unwrap_or(0);
        println!();
        println!("  {} Retrospective:", "📋".dimmed());
        if commits > 0 {
            println!(
                "    {} ~{} commits referencing INT-{}",
                "◦".dimmed(),
                commits,
                id
            );
        }
        println!("    {} Run: core intent next", "◦".dimmed());
    }
    crate::domains::notify::desktop(&format!("Intent {} complete", id), &intent.title, false);
    Ok(Some(intent.title.clone()))
}
/// A category IS a directory. Nothing outside this list is creatable.
/// `banana` was accepted for months because `new_intent` matched templates, not categories,
/// and fell through `_ =>` to "future".
// Order matters: this IS the wizard menu. Matches rust-tools/intent's numbering so
// muscle memory survives the retirement. 1=decisions, 2=experiments, 3=philosophy,
// 4=future, 5=incidents.
/// Status words validate accepts. `add_with` refuses any other word before it writes.
pub const KNOWN_STATUS: &[&str] = &[
    "planned",
    "in-progress",
    "complete",
    "cancelled",
    "deferred",
    "resolved",
    "decided",
];

pub const CATEGORIES: &[&str] = &[
    "decisions",
    "experiments",
    "philosophy",
    "open",
    "incidents",
];

/// (template, type_tag, default_tags, default_status). `type` is SINGULAR -- what the
/// document IS. The wizard used to write `type: decisions` (the plural folder name) while
/// hand-written records said `type: decision`.
pub const TEMPLATES: &[(&str, &str, &str, &str)] = &[
    // No default names the retired project (INT-247 Layer 0); template_tests enforces it. An
    // empty default is fine: the wizard drops empty tags and offers tags from active work.
    ("feature", "feature", "feature, rust", "planned"),
    ("fix", "fix", "fix, bugfix", "planned"),
    ("arch", "arch", "architecture, rust, design", "planned"),
    ("study", "study", "study, research, learning", "planned"),
    ("future", "future", "", "planned"),
    ("decision", "decision", "decision", "decided"),
    ("incident", "incident", "incident", "resolved"),
    ("experiment", "experiment", "experiment", "complete"),
    ("philosophy", "philosophy", "philosophy", "complete"),
];

/// Chronological history. Ported from rust-tools/intent's cmd_timeline, which walked eight
/// folders and omitted `in-progress` -- it never once showed an active intent. load_all()
/// walks all nine.
pub fn timeline(ctx: &AppContext) -> CoreResult<()> {
    let mut intents: Vec<Intent> = load_all(ctx)
        .into_iter()
        .filter(|i| i.intent_type != "index" && !i.title.is_empty())
        .collect();
    intents.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));

    println!();
    println!("{}", "📅 Intent Timeline".bright_cyan().bold());
    println!("{}", "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed());
    println!();
    for i in &intents {
        println!(
            "{} - {} {} {}",
            i.date.dimmed(),
            format!("{:<4}", i.id).dimmed(),
            i.status_colored(),
            i.title
        );
    }
    println!();
    println!("  {} {}", "Total:".dimmed(), intents.len());
    Ok(())
}

/// `core intent add` -- the interactive wizard. Ported from rust-tools/intent's cmd_add,
/// which wrote `type: {plural folder name}`. This writes the SINGULAR type from TEMPLATES.
pub struct AddFlags {
    pub smart: bool,
    pub category: Option<String>,
    pub title: Option<String>,
    pub status: Option<String>,
    pub tags: Option<String>,
}

pub fn add(ctx: &AppContext, flags: &AddFlags) -> CoreResult<()> {
    ctx.capabilities.require(
        "intent",
        &[
            Capability::FilesystemReadHome,
            Capability::FilesystemWriteHome,
        ],
    )?;
    let flagged = flags.category.is_some()
        || flags.title.is_some()
        || flags.status.is_some()
        || flags.tags.is_some();
    if flagged {
        let (category, title, status, tags) =
            match (&flags.category, &flags.title, &flags.status, &flags.tags) {
                (Some(c), Some(t), Some(s), Some(g)) => {
                    (c.as_str(), t.as_str(), s.as_str(), g.as_str())
                }
                _ => {
                    return Err(crate::errors::CoreError::Runtime(
                        "core intent add needs --category, --title, --status and --tags together"
                            .into(),
                    ));
                }
            };
        let path = add_with(
            &zero_core::paths::intents_dir(),
            category,
            title,
            status,
            tags,
        )?;
        println!();
        println!("  {} {}", "✅".normal(), path.display());
        return Ok(());
    }
    let smart = flags.smart;

    println!("{}", "📝 Adding New Intent".bright_cyan().bold());
    println!();
    println!("Select category:");
    for (n, c) in CATEGORIES.iter().enumerate() {
        println!("  {}) {}", n + 1, c);
    }

    let Some(choice) = prompt("Choice (1-5): ") else {
        return Err(crate::errors::CoreError::Runtime(
            "core intent add requires a terminal, or --category --title --status --tags".into(),
        ));
    };
    let idx: usize = choice.parse().unwrap_or(0);
    if idx == 0 || idx > CATEGORIES.len() {
        return Err(crate::errors::CoreError::Runtime(format!(
            "invalid choice '{}'",
            choice
        )));
    }
    let category = CATEGORIES[idx - 1];

    // Default type + status for this category, from TEMPLATES.
    // Explicit map. Do NOT chop the trailing 's': philosophy -> philosoph.
    let want = match category {
        "decisions" => "decision",
        "experiments" => "experiment",
        "philosophy" => "philosophy",
        "incidents" => "incident",
        _ => "future",
    };
    let (_, type_tag, def_tags, def_status) = TEMPLATES
        .iter()
        .find(|(t, ..)| *t == want)
        // INT-247 Layer 0: the fallback IS the future row, never a copy of it. The copy that
        // lived here defaulted to the retired name, out of template_tests' reach.
        .or_else(|| TEMPLATES.iter().find(|(t, ..)| *t == "future"))
        .copied()
        .expect("TEMPLATES has a future row -- template_tests::future_row_exists pins it");

    let title = prompt("Title: ").unwrap_or_default();
    if title.is_empty() {
        return Err(crate::errors::CoreError::Runtime(
            "title is required".into(),
        ));
    }

    let status = prompt(&format!("Status [{}]: ", def_status))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| def_status.to_string());

    if smart {
        let intents = load_all(ctx);
        let mut freq: HashMap<String, usize> = HashMap::new();
        for i in intents.iter().filter(|i| i.status == "in-progress") {
            for t in &i.tags {
                *freq.entry(t.trim().to_string()).or_insert(0) += 1;
            }
        }
        let mut sug: Vec<String> = freq.into_keys().collect();
        sug.sort();
        sug.truncate(5);
        if !sug.is_empty() {
            println!(
                "  {} from active work: {}",
                "💡".normal(),
                sug.join(", ").dimmed()
            );
        }
    }

    let tags_in = prompt(&format!("Tags [{}]: ", def_tags)).unwrap_or_default();
    let tags: Vec<String> = if tags_in.is_empty() {
        def_tags
    } else {
        &tags_in
    }
    .split(',')
    .map(|t| t.trim().to_string())
    .filter(|t| !t.is_empty())
    .collect();

    let path = create(category, type_tag, &title, &status, &tags)?;
    println!();
    println!("  {} {}", "✅".normal(), path.display());
    Ok(())
}

/// The words a promoted bug puts in the new intent in place of the template's placeholders
/// (INT-300 G11): the finding as The Problem, and the first success criterion.
pub struct Seed {
    pub problem: String,
    pub gate: String,
}

/// The ONE creator. Nothing else writes an intent file. The wizard, `core intent new` and
/// `core bug promote` all end in `create_in`; this one files under the real ledger.
pub fn create(
    category: &str,
    type_tag: &str,
    title: &str,
    status: &str,
    tags: &[String],
) -> CoreResult<PathBuf> {
    create_in(
        &zero_core::paths::intents_dir(),
        category,
        type_tag,
        title,
        status,
        tags,
        None,
    )
}

/// Where the next intent of `category` is filed under `base`: its number, its path and its
/// cleaned title. `create_in` and the plan `core bug promote` prints both ask this, so the plan
/// names the file that will be written.
pub fn target_in(
    base: &std::path::Path,
    category: &str,
    title: &str,
) -> CoreResult<(u32, PathBuf, String)> {
    if !CATEGORIES.contains(&category) {
        return Err(crate::errors::CoreError::Runtime(format!(
            "unknown category '{}' -- expected one of {:?}",
            category, CATEGORIES
        )));
    }

    // A stray backspace (0x7f) from read_line landed inside a title during Gate 6 testing,
    // and the validator called it valid. Strip control characters before anything sees them.
    let title: String = title.chars().filter(|c| !c.is_control()).collect();
    let title = title.trim();
    if title.is_empty() {
        return Err(crate::errors::CoreError::Runtime(
            "title is empty after sanitizing".into(),
        ));
    }
    let id = folders::next_number(base, category);

    // One slug rule. `new_intent` only replaced spaces, which is why 136's filename kept a
    // colon and a comma. cmd_add filtered to alphanumeric+dash. This does the latter.
    let slug: String = title
        .to_lowercase()
        .replace(' ', "-")
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-')
        .collect();

    let filename = format!("{:03}-{}.md", id, slug);
    let path = base.join(category).join(&filename);
    if path.exists() {
        return Err(crate::errors::CoreError::Runtime(format!(
            "refusing to overwrite {}",
            path.display()
        )));
    }
    Ok((id, path, title.to_string()))
}

/// Files one intent under `base`. With a seed, the template's Problem and first criterion are the
/// seed's words. Without one, the file is the format 3 skeleton: Limits between The Solution and
/// Success Criteria, and no evidence-convention comment.
pub fn create_in(
    base: &std::path::Path,
    category: &str,
    type_tag: &str,
    title: &str,
    status: &str,
    tags: &[String],
    seed: Option<&Seed>,
) -> CoreResult<PathBuf> {
    let (id, path, title) = target_in(base, category, title)?;
    let date = std::process::Command::new("date")
        .args(["+%Y-%m-%d"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "1970-01-01".to_string());

    let tags_str = if tags.is_empty() {
        "[]".to_string()
    } else {
        format!("[{}]", tags.join(", "))
    };

    let problem = seed.map_or("[What problem does this solve?]", |s| s.problem.as_str());
    let criteria = seed.map_or(
        "- [ ] ...\n      ask:\n      ruling:\n      evidence:",
        |s| s.gate.as_str(),
    );
    let content = format!(
        "---\nid: {:03}\ndate: {}\ntype: {}\ntitle: \"{}\"\nstatus: {}\ntags: {}\nformat: 3\n---\n\n\
## Vision\n[Describe the goal and desired outcome]\n\n\
## The Problem\n{}\n\n\
## The Solution\n[High-level approach]\n\n\
## Limits\n\
- In scope:\n\
- Out of scope:\n\
- How deep:\n\
- Stop and ask:\n\
- Done means:\n\n\
## Success Criteria\n{}\n\n",
        id, date, type_tag, title, status, tags_str, problem, criteria
    );

    fs::create_dir_all(path.parent().unwrap()).map_err(crate::errors::CoreError::Io)?;
    fs::write(&path, content).map_err(crate::errors::CoreError::Io)?;
    Ok(path)
}

/// Non-interactive `core intent add`. The four flags, then `create_in`.
/// A bad flag returns before anything is written.
pub fn add_with(
    base: &std::path::Path,
    category: &str,
    title: &str,
    status: &str,
    tags: &str,
) -> CoreResult<PathBuf> {
    if !CATEGORIES.contains(&category) {
        return Err(crate::errors::CoreError::Runtime(format!(
            "unknown category '{category}'"
        )));
    }
    if !KNOWN_STATUS.contains(&status) {
        return Err(crate::errors::CoreError::Runtime(format!(
            "unknown status '{status}'"
        )));
    }
    let type_tag = match category {
        "decisions" => "decision",
        "experiments" => "experiment",
        "philosophy" => "philosophy",
        "incidents" => "incident",
        _ => "future",
    };
    let tags: Vec<String> = tags
        .split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    create_in(base, category, type_tag, title, status, &tags, None)
}

/// `core intent note`. Stores the plan under refs/notes/seals and prints the seal.
/// Does not push. `commit` defaults to HEAD.
pub fn note(
    repo: &std::path::Path,
    plan: &std::path::Path,
    commit: Option<&str>,
) -> CoreResult<String> {
    if !plan.is_file() {
        return Err(crate::errors::CoreError::Runtime(format!(
            "plan not found: {}",
            plan.display()
        )));
    }
    let bytes = fs::read(plan).map_err(crate::errors::CoreError::Io)?;
    let commit = commit.unwrap_or("HEAD");
    let verify = crate::git_env::git_scrubbed()
        .arg("-C")
        .arg(repo)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{commit}^{{commit}}"),
        ])
        .output()
        .map_err(crate::errors::CoreError::Io)?;
    if !verify.status.success() {
        return Err(crate::errors::CoreError::Runtime(format!(
            "commit not found: {commit}"
        )));
    }
    let added = crate::git_env::git_scrubbed()
        .arg("-C")
        .arg(repo)
        .args(["notes", "--ref=seals", "add", "--no-stripspace", "-F"])
        .arg(plan)
        .arg(commit)
        .output()
        .map_err(crate::errors::CoreError::Io)?;
    if !added.status.success() {
        return Err(crate::errors::CoreError::Runtime(format!(
            "could not store the note: {}",
            String::from_utf8_lossy(&added.stderr).trim()
        )));
    }
    let seal = trace::seal_digest(&bytes);
    println!("{seal}");
    Ok(seal)
}

/// Prompt on a TTY. Returns None when stdin is not a terminal -- never block a script.
fn prompt(label: &str) -> Option<String> {
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return None;
    }
    print!("{}", label);
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    Some(line.trim().to_string())
}

pub fn new_intent(ctx: &AppContext, category: &str, template: &str, title: &str) -> CoreResult<()> {
    ctx.capabilities.require(
        "intent",
        &[
            Capability::FilesystemReadHome,
            Capability::FilesystemWriteHome,
        ],
    )?;

    // `banana` used to work: the old match fell through to a catch-all arm,
    // silently filing an unknown template as a future intent. Now it is an error.
    let (_, type_tag, tags, status) = TEMPLATES
        .iter()
        .find(|(t, ..)| *t == template)
        .copied()
        .ok_or_else(|| {
            crate::errors::CoreError::Runtime(format!(
                "unknown template '{}' -- expected one of: {}",
                template,
                TEMPLATES
                    .iter()
                    .map(|(t, ..)| *t)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;

    let tags: Vec<String> = tags.split(',').map(|t| t.trim().to_string()).collect();
    let path = create(category, type_tag, title, status, &tags)?;
    println!("  {} {}", "✅".normal(), path.display());
    Ok(())
}

pub fn deps(ctx: &AppContext, id: &str) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;

    let intents = load_all(ctx);
    let intent = intents
        .iter()
        .find(|i| i.id == id)
        .ok_or_else(|| crate::errors::CoreError::Runtime(format!("Intent {} not found", id)))?;

    println!("{}", "🔗 Intent Dependencies".bold());
    println!("{}", "━".repeat(55).dimmed());
    println!(
        "  {} {} — {}",
        intent.id.bright_white(),
        intent.status_colored(),
        intent.title.bright_white()
    );
    println!("{}", "━".repeat(55).dimmed());

    // INT-213 G9 / law 3: blocks is the inverse of depends_on, so it is DERIVED, never stored.
    // Two copies of one fact can disagree, and only one of them can be authoritative. The
    // renderer below is unchanged -- only what it reads has changed.
    let derived_blocks: Vec<String> = intents
        .iter()
        .filter(|i| i.depends_on.contains(&intent.id))
        .map(|i| i.id.clone())
        .collect();
    let owned = Intent {
        blocks: derived_blocks,
        ..intent.clone()
    };
    let intent = &owned;
    if intent.depends_on.is_empty() && intent.blocks.is_empty() && intent.relates.is_empty() {
        println!("  {} No dependencies declared", "○".dimmed());
        println!(
            "  {} Add to frontmatter: depends_on: [052], relates: [099] -- blocks is derived",
            "→".dimmed()
        );
        return Ok(());
    }

    if !intent.depends_on.is_empty() {
        println!("  {} Depends on:", "⬆".bright_yellow());
        for dep_id in &intent.depends_on {
            if let Some(dep) = intents.iter().find(|i| &i.id == dep_id) {
                let ready = dep.status == "complete";
                let icon = if ready {
                    "✅".to_string()
                } else {
                    "⬜".to_string()
                };
                println!(
                    "    {} {} {} — {}",
                    icon,
                    dep.id.bright_white(),
                    dep.status_colored(),
                    dep.title.dimmed()
                );
            } else {
                println!("    {} {} — not found", "?".dimmed(), dep_id.bright_red());
            }
        }
    }

    if !intent.blocks.is_empty() {
        println!("  {} Blocks:", "⬇".bright_red());
        for bid in &intent.blocks {
            if let Some(b) = intents.iter().find(|i| &i.id == bid) {
                println!(
                    "    {} {} {} — {}",
                    "🔒".dimmed(),
                    b.id.bright_white(),
                    b.status_colored(),
                    b.title.dimmed()
                );
            } else {
                println!("    {} {} — not found", "?".dimmed(), bid.bright_red());
            }
        }
    }

    if !intent.relates.is_empty() {
        println!("  {} Relates to:", "↔".bright_cyan());
        for rid in &intent.relates {
            if let Some(r) = intents.iter().find(|i| &i.id == rid) {
                println!(
                    "    {} {} {} — {}",
                    "◦".dimmed(),
                    r.id.bright_white(),
                    r.status_colored(),
                    r.title.dimmed()
                );
            } else {
                println!("    {} {} — not found", "?".dimmed(), rid.bright_red());
            }
        }
    }

    println!("{}", "━".repeat(55).dimmed());
    Ok(())
}

pub fn burndown(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;

    let intents = load_all(ctx);

    // Group completions by month
    let mut monthly: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for intent in intents.iter().filter(|i| i.status == "complete") {
        // INT-380: `.get` is `None` where byte 7 is inside a character, so a date written
        // with a non-ASCII character is skipped instead of panicking.
        if let Some(month) = intent.date.get(..7) {
            *monthly.entry(month.to_string()).or_insert(0) += 1;
        }
    }

    let total = intents.len();
    let complete = intents.iter().filter(|i| i.status == "complete").count();
    let cancelled = intents.iter().filter(|i| i.status == "cancelled").count();
    let remaining = total - complete - cancelled;

    println!("{}", "📉 Intent Burndown".bold());
    println!("{}", "━".repeat(55).dimmed());
    println!(
        "  {} {}  {} {}  {} {}  {} {}",
        "Total:".dimmed(),
        total.to_string().bright_white(),
        "Complete:".dimmed(),
        complete.to_string().bright_green(),
        "Cancelled:".dimmed(),
        cancelled.to_string().dimmed(),
        "Remaining:".dimmed(),
        remaining.to_string().bright_yellow(),
    );
    println!("{}", "━".repeat(55).dimmed());

    if monthly.is_empty() {
        println!("  {} No dated completions found", "○".dimmed());
        return Ok(());
    }

    let max_count = *monthly.values().max().unwrap_or(&1);
    let bar_width = 30usize;

    for (month, count) in monthly
        .iter()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .iter()
        .rev()
    {
        let filled = (*count * bar_width) / max_count.max(1);
        let bar = format!(
            "{}{}",
            "█".repeat(filled).bright_green(),
            "░".repeat(bar_width - filled).dimmed()
        );
        println!(
            "  {} {} {}",
            month.bright_white(),
            bar,
            count.to_string().bright_green(),
        );
    }

    println!("{}", "━".repeat(55).dimmed());

    // Running total
    let mut running = 0usize;
    println!("  {} Completion milestones:", "→".dimmed());
    for (month, count) in &monthly {
        running += count;
        if running.is_multiple_of(10) || running == complete {
            println!(
                "    {} {} — {} total",
                "●".bright_cyan(),
                month.dimmed(),
                running.to_string().bright_white()
            );
        }
    }

    Ok(())
}

pub fn velocity(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;

    let intents = load_all(ctx);

    let mut monthly: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for intent in intents.iter().filter(|i| i.status == "complete") {
        // INT-380: `.get` is `None` where byte 7 is inside a character, so a date written
        // with a non-ASCII character is skipped instead of panicking.
        if let Some(month) = intent.date.get(..7) {
            *monthly.entry(month.to_string()).or_insert(0) += 1;
        }
    }

    let counts: Vec<usize> = monthly.values().cloned().collect();
    let total_months = counts.len();

    println!("{}", "⚡ Intent Velocity".bold());
    println!("{}", "━".repeat(55).dimmed());

    if total_months == 0 {
        println!("  {} No completion data available", "○".dimmed());
        return Ok(());
    }

    let avg = counts.iter().sum::<usize>() as f64 / total_months as f64;
    let max = *counts.iter().max().unwrap_or(&0);
    let min = *counts.iter().min().unwrap_or(&0);

    // Last 3 months trend
    let recent: Vec<usize> = monthly.values().rev().take(3).cloned().collect();
    let recent_avg = if !recent.is_empty() {
        recent.iter().sum::<usize>() as f64 / recent.len() as f64
    } else {
        0.0
    };

    println!(
        "  {} {:.1} intents/month",
        "Average velocity:    ".dimmed(),
        avg
    );
    println!(
        "  {} {:.1} intents/month (last 3)",
        "Recent velocity:     ".dimmed(),
        recent_avg
    );
    println!(
        "  {} {}",
        "Peak month:          ".dimmed(),
        max.to_string().bright_green()
    );
    println!(
        "  {} {}",
        "Slowest month:       ".dimmed(),
        min.to_string().dimmed()
    );
    println!(
        "  {} {}",
        "Months tracked:      ".dimmed(),
        total_months.to_string().bright_white()
    );
    println!("{}", "━".repeat(55).dimmed());

    // Trend direction
    if recent.len() >= 2 {
        let trend = recent[0] as f64 - recent[recent.len() - 1] as f64;
        if trend > 0.5 {
            println!("  {} Velocity accelerating", "📈".green());
        } else if trend < -0.5 {
            println!(
                "  {} Velocity slowing — check for blockers",
                "📉".bright_yellow()
            );
        } else {
            println!("  {} Velocity stable", "→".dimmed());
        }
    }

    // By type
    println!("{}", "━".repeat(55).dimmed());
    println!("  {} Completions by type:", "→".dimmed());
    let mut by_type: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for intent in intents.iter().filter(|i| i.status == "complete") {
        *by_type.entry(intent.intent_type.clone()).or_insert(0) += 1;
    }
    let mut by_type_vec: Vec<(String, usize)> = by_type.into_iter().collect();
    by_type_vec.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (t, count) in &by_type_vec {
        println!(
            "    {} {:<15} {}",
            "◦".dimmed(),
            t.bright_white(),
            count.to_string().bright_green()
        );
    }

    Ok(())
}

pub fn edit(ctx: &AppContext, id: &str) -> CoreResult<()> {
    let all = load_all(ctx);
    let id_norm = id.trim_start_matches("INT-").trim_start_matches("int-");
    let intent = all
        .iter()
        .find(|i| i.id.trim_start_matches("INT-").trim_start_matches("int-") == id_norm);
    match intent {
        Some(i) => {
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "nvim".to_string());
            let path = intents_dir(ctx).join(&i.folder).join(&i.filename);
            let status = std::process::Command::new(&editor)
                .arg(&path)
                .status()
                .map_err(crate::errors::CoreError::Io)?;
            if status.success() {
                println!("  ✅ INT-{} saved", i.id);
            }
            Ok(())
        }
        None => {
            eprintln!("  ❌ Intent {} not found", id);
            Ok(())
        }
    }
}

pub fn branch(ctx: &AppContext, id: &str) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;

    let intents = load_all(ctx);
    let intent = intents
        .iter()
        .find(|i| i.id == id)
        .ok_or_else(|| crate::errors::CoreError::Runtime(format!("Intent {} not found", id)))?;

    let slug = intent
        .title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>();

    // Collapse multiple dashes
    let slug = slug
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");

    let branch_name = format!("intent-{}-{}", id, crate::domains::clip(&slug, 40));

    println!("{}", "🌿 Intent Branch".bold());
    println!("{}", "━".repeat(55).dimmed());
    println!("  {} {}", "Intent: ".dimmed(), intent.title.bright_white());
    println!("  {} {}", "Branch: ".dimmed(), branch_name.bright_cyan());
    println!("{}", "━".repeat(55).dimmed());
    println!(
        "  {} git checkout -b {}",
        "→".dimmed(),
        branch_name.bright_cyan()
    );

    Ok(())
}

/// INT-212 G10: the gates done by the most recently numbered complete intents that have any,
/// newest first, at most `limit`. The number is the digits before the first dash of the file
/// name, so the sample does not depend on the order the directory lists its files.
fn recent_done_counts(ledger: &Path, limit: usize) -> Vec<usize> {
    let number = |p: &Path| -> u64 {
        p.file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.split(|c| c == char::from(45u8)).next())
            .and_then(|d| d.parse().ok())
            .unwrap_or(0)
    };
    let mut files = finder::files_in(ledger, folders::LIFECYCLE);
    files.sort_by_key(|p| std::cmp::Reverse(number(p)));
    files
        .iter()
        .map(|p| gates::count(&fs::read_to_string(p).unwrap_or_default()).done)
        .filter(|done| *done > 0)
        .take(limit)
        .collect()
}

#[cfg(test)]
mod recent_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn ledger(done_by_id: &[(u32, usize)]) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "core-recent-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(base.join("open")).unwrap();
        for (id, done) in done_by_id {
            let gates: String = (1..=*done).map(|g| format!("- [x] G{} g\n", g)).collect();
            let body = format!("---\ntitle: T\n---\n\n## Success Criteria\n\n{}", gates);
            let name = format!("{:03}-t.md", id);
            fs::write(base.join("open").join(name), body).unwrap();
        }
        base
    }

    #[test]
    fn the_ten_highest_numbers_are_sampled_newest_first() {
        let all: Vec<(u32, usize)> = (1..=15).map(|n| (n, n as usize)).collect();
        let l = ledger(&all);
        let got = recent_done_counts(&l, 10);
        let _ = fs::remove_dir_all(&l);
        assert_eq!(got, vec![15, 14, 13, 12, 11, 10, 9, 8, 7, 6]);
    }

    #[test]
    fn an_intent_with_no_done_gates_is_skipped_and_the_sample_stays_full() {
        let all: Vec<(u32, usize)> = (1..=12)
            .map(|n| (n, if n > 10 { 0 } else { n as usize }))
            .collect();
        let l = ledger(&all);
        let got = recent_done_counts(&l, 10);
        let _ = fs::remove_dir_all(&l);
        assert_eq!(got, vec![10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
    }

    #[test]
    fn fewer_intents_than_the_limit_returns_what_there_is() {
        let l = ledger(&[(3, 2), (5, 1)]);
        let got = recent_done_counts(&l, 10);
        let _ = fs::remove_dir_all(&l);
        assert_eq!(got, vec![1, 2]);
    }

    #[test]
    fn a_missing_complete_folder_gives_an_empty_sample() {
        let missing = std::env::temp_dir().join("core-recent-no-such-ledger");
        assert!(recent_done_counts(&missing, 10).is_empty());
    }
}

/// The title line of an intent file, for listings.
fn frontmatter_title(content: &str) -> String {
    content
        .lines()
        .find_map(|l| l.strip_prefix("title:"))
        .map(|t| t.trim().trim_matches(char::from(34u8)).to_string())
        .unwrap_or_default()
}

/// The folder and file name of an intent file, as folder/name.
fn folder_and_name(file: &Path) -> String {
    let part = |p: Option<&std::ffi::OsStr>| p.map(|n| n.to_string_lossy().to_string());
    format!(
        "{}/{}",
        part(file.parent().and_then(|p| p.file_name())).unwrap_or_default(),
        part(file.file_name()).unwrap_or_default()
    )
}

/// INT-212 G9: the text of core intent gates. One intent: its standing and each gate. A sweep:
/// the intents in the ACTIVE folders and in complete/ (never cancelled/) that have an open gate,
/// or an open box outside the section, as unmet, or no gate at all as none. A pure function of
/// the ledger folder.
fn gates_text(ledger: &Path, id: Option<&str>, unmet: bool, none: bool) -> String {
    use gates::GateState;
    let legacy = |s: &gates::Standing| {
        if s.legacy {
            " (legacy emoji marks)"
        } else {
            ""
        }
    };
    if let Some(id) = id {
        let Some(file) = finder::find_intent_file(ledger, id, folders::LIFECYCLE) else {
            return format!("Intent {} not found\n", id);
        };
        let content = fs::read_to_string(&file).unwrap_or_default();
        let s = gates::standing(&content);
        let report = gates::read_gates(&content);
        let mut out = format!(
            "{}  {}\ngates: {}/{} done, {} open, {} deferred{}\n",
            folder_and_name(&file),
            frontmatter_title(&content),
            s.done,
            s.total,
            s.open,
            s.deferred,
            legacy(&s)
        );
        for g in report.gates {
            let mark = match g.state {
                GateState::Done => "[x]",
                GateState::Open => "[ ]",
                GateState::Deferred => "[~]",
            };
            let text: String = g.text.chars().take(100).collect();
            out.push_str(&format!("  {} {}\n", mark, text));
        }
        if !report.stray_open.is_empty() {
            out.push_str(&format!(
                "outside the section: {} open\n",
                report.stray_open.len()
            ));
            for t in &report.stray_open {
                let text: String = t.chars().take(100).collect();
                out.push_str(&format!("  [ ] {}\n", text));
            }
        }
        return out;
    }
    if !unmet && !none {
        return "give an intent id, or --unmet, or --none\n".to_string();
    }
    let mut swept: Vec<&str> = folders::ACTIVE.to_vec();
    swept.push("complete");
    let (mut open_rows, mut bare_rows) = (Vec::new(), Vec::new());
    for file in finder::files_in(ledger, &swept) {
        let content = fs::read_to_string(&file).unwrap_or_default();
        let s = gates::standing(&content);
        let stray = gates::read_gates(&content).stray_open.len();
        let name = folder_and_name(&file);
        if s.open > 0 || stray > 0 {
            let outside = if stray > 0 {
                format!(", {} open outside the section", stray)
            } else {
                String::new()
            };
            open_rows.push(format!(
                "  {}  {} open of {}{}{}",
                name,
                s.open,
                s.total,
                legacy(&s),
                outside
            ));
        }
        if s.total == 0 {
            bare_rows.push(format!("  {}", name));
        }
    }
    let mut out = String::new();
    if unmet {
        out.push_str(&format!("Intents with unmet gates: {}\n", open_rows.len()));
        open_rows
            .iter()
            .for_each(|r| out.push_str(&format!("{}\n", r)));
    }
    if none {
        out.push_str(&format!("Intents with no gates: {}\n", bare_rows.len()));
        bare_rows
            .iter()
            .for_each(|r| out.push_str(&format!("{}\n", r)));
    }
    out
}

/// core intent gates \[id\] \[--unmet\] \[--none\]
pub fn gates_query(ctx: &AppContext, id: Option<&str>, unmet: bool, none: bool) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;
    print!("{}", gates_text(&intents_dir(ctx), id, unmet, none));
    Ok(())
}

#[cfg(test)]
mod gates_query_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn ledger() -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "core-gates-query-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let open = char::from_u32(0x2B1C).unwrap();
        let done = char::from_u32(0x2705).unwrap();
        let section = "---\ntitle: T\n---\n\n## Success Criteria\n\n";
        let files = [
            (
                "open",
                "212-alpha.md",
                format!("{}- [x] G1 first\n- [ ] G2 second\n", section),
            ),
            (
                "open",
                "196-beta.md",
                format!("{}- [ ] G1 left open\n", section),
            ),
            (
                "open",
                "10-gamma.md",
                "---\ntitle: T\n---\nno gates here\n".to_string(),
            ),
            ("open", "5-delta.md", format!("{}- [x] G1 ok\n", section)),
            (
                "open",
                "20-zeta.md",
                format!("{}- [x] G1 ok\n\n## Other\n\n- [ ] M8 left over\n", section),
            ),
            (
                "cancelled",
                "9-eps.md",
                format!("{}- [ ] G1 never\n", section),
            ),
            (
                "open",
                "7-legacy.md",
                format!("---\ntitle: T\n---\n{} a\n{} b\n", open, done),
            ),
        ];
        for (folder, name, body) in files {
            fs::create_dir_all(base.join(folder)).unwrap();
            fs::write(base.join(folder).join(name), body).unwrap();
        }
        base
    }

    #[test]
    fn the_unmet_sweep_lists_open_gates_in_active_and_complete() {
        let l = ledger();
        let out = gates_text(&l, None, true, false);
        let _ = fs::remove_dir_all(&l);
        for want in ["open/212-alpha.md", "open/196-beta.md", "open/7-legacy.md"] {
            assert!(out.contains(want), "{} missing: {}", want, out);
        }
        for not in ["open/5-delta.md", "open/10-gamma.md", "cancelled/9-eps.md"] {
            assert!(!out.contains(not), "{} listed: {}", not, out);
        }
    }

    #[test]
    fn the_none_sweep_lists_intents_with_no_gates_only() {
        let l = ledger();
        let out = gates_text(&l, None, false, true);
        let _ = fs::remove_dir_all(&l);
        assert!(out.contains("open/10-gamma.md"), "{}", out);
        for not in [
            "open/212-alpha.md",
            "open/196-beta.md",
            "cancelled/9-eps.md",
        ] {
            assert!(!out.contains(not), "{} listed: {}", not, out);
        }
    }

    #[test]
    fn one_intent_prints_its_standing_and_each_gate() {
        let l = ledger();
        let out = gates_text(&l, Some("212"), false, false);
        let _ = fs::remove_dir_all(&l);
        for want in [
            "open/212-alpha.md",
            "1/2 done",
            "1 open",
            "[x] G1 first",
            "[ ] G2 second",
        ] {
            assert!(out.contains(want), "{} missing: {}", want, out);
        }
    }

    #[test]
    fn a_legacy_intent_says_its_marks_are_emoji() {
        let l = ledger();
        let out = gates_text(&l, Some("7"), false, false);
        let _ = fs::remove_dir_all(&l);
        assert!(out.contains("1/2 done"), "{}", out);
        assert!(out.contains("legacy emoji marks"), "{}", out);
    }

    #[test]
    fn an_unknown_intent_is_reported_not_found() {
        let l = ledger();
        let out = gates_text(&l, Some("999"), false, false);
        let _ = fs::remove_dir_all(&l);
        assert!(out.contains("not found"), "{}", out);
    }

    #[test]
    fn an_open_box_outside_the_section_makes_an_intent_unmet() {
        let l = ledger();
        let out = gates_text(&l, None, true, false);
        let _ = fs::remove_dir_all(&l);
        assert!(out.contains("open/20-zeta.md"), "{}", out);
        assert!(out.contains("outside the section"), "{}", out);
    }

    #[test]
    fn one_intent_lists_its_open_boxes_outside_the_section() {
        let l = ledger();
        let out = gates_text(&l, Some("20"), false, false);
        let _ = fs::remove_dir_all(&l);
        assert!(out.contains("1/1 done"), "{}", out);
        assert!(out.contains("outside the section: 1 open"), "{}", out);
        assert!(out.contains("M8 left over"), "{}", out);
    }

    #[test]
    fn no_id_and_no_flag_says_what_to_give() {
        let l = ledger();
        let out = gates_text(&l, None, false, false);
        let _ = fs::remove_dir_all(&l);
        assert!(out.contains("give an intent id"), "{}", out);
    }
}

pub fn health(ctx: &AppContext, stale_only: bool) -> CoreResult<()> {
    use colored::*;
    let _root = std::path::PathBuf::from(&ctx.core_root);
    let ledger = zero_core::paths::intents_dir();
    let now = chrono::Utc::now().timestamp();
    let mut intents: Vec<(String, String, String, f64, Vec<String>)> = Vec::new();
    let in_flight = finder::in_progress_files(&ledger);
    if !in_flight.is_empty() {
        for path in in_flight {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let dir = path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let id = name.split('-').next().unwrap_or("?").to_string();
            let title = content
                .lines()
                .find(|l| l.starts_with("title:"))
                .map(|l| {
                    l.trim_start_matches("title:")
                        .trim()
                        .trim_matches('"')
                        .to_string()
                })
                .unwrap_or_else(|| name.clone());
            let gate_count = gates::count(&content);
            let total_gates = gate_count.total;
            let done_gates = gate_count.done;
            let gate_pct = (done_gates * 100).checked_div(total_gates).unwrap_or(0);
            let days_since = {
                let out = crate::git_env::git_scrubbed()
                    .args(["-C", &dir, "log", "-1", "--format=%ct", "--", &name])
                    .output()
                    .ok();
                let ts_text = out
                    .as_ref()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_default();
                age_days(&ts_text, now)
            };
            let mut score = gate_pct as f64;
            let mut issues: Vec<String> = Vec::new();
            match days_since {
                Some(days) if days > 14 => {
                    score -= 20.0;
                    issues.push(format!("stalled {} days", days));
                }
                None => {
                    issues.push("age unknown (git gave no commit time)".to_string());
                }
                Some(_) => {}
            }
            score = score.clamp(0.0, 100.0);
            let unknown = days_since.is_none();
            if !stale_only || unknown || days_since.unwrap_or(0) > 14 {
                intents.push((
                    id,
                    title,
                    format!(
                        "{}/{}{}",
                        done_gates,
                        total_gates,
                        if gate_count.legacy { " legacy" } else { "" }
                    ),
                    score,
                    issues,
                ));
            }
        }
    }
    println!();
    println!("  💊 Intent Health");
    println!("  {}", "─".repeat(56).dimmed());
    if intents.is_empty() {
        println!("  ✅ All active intents healthy");
        println!();
        return Ok(());
    }
    intents.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal));
    for (id, title, gates, score, issues) in &intents {
        let s = if *score >= 70.0 {
            format!("{:.0}%", score).bright_green().to_string()
        } else if *score >= 40.0 {
            format!("{:.0}%", score).yellow().to_string()
        } else {
            format!("{:.0}%", score).bright_red().to_string()
        };
        println!(
            "  INT-{:<6} {:<36} {} gates  {}",
            id.bright_white(),
            title.dimmed(),
            gates,
            s
        );
        for issue in issues {
            println!("    ⚠  {}", issue.bright_yellow());
        }
    }
    println!();
    Ok(())
}

pub fn predict_completion(ctx: &AppContext, id: &str) -> CoreResult<()> {
    use colored::*;
    // Find the intent file in every lifecycle folder, by number (INT-212 G7)
    let found = finder::find_intent_file(&intents_dir(ctx), id, folders::LIFECYCLE);
    let intent_name = found
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let intent_content = found.and_then(|p| std::fs::read_to_string(p).ok());
    let content = match intent_content {
        None => {
            println!("  {} Intent {} not found", "✗".bright_red(), id);
            return Ok(());
        }
        Some(c) => c,
    };
    let title = content
        .lines()
        .find(|l| l.starts_with("title:"))
        .map(|l| {
            l.trim_start_matches("title:")
                .trim()
                .trim_matches('"')
                .to_string()
        })
        .unwrap_or_else(|| intent_name.clone());
    let gate_count = gates::count(&content);
    let total_gates = gate_count.total;
    let done_gates = gate_count.done;
    let remaining = total_gates.saturating_sub(done_gates);
    let pace = velocity_lines(
        remaining,
        &recent_done_counts(&zero_core::paths::intents_dir(), 10),
    );
    println!();
    println!("  {} Completion Prediction: INT-{}", "🎯".normal(), id);
    println!("  {}", "─".repeat(56).dimmed());
    println!("  {:<24} {}", "Intent:".dimmed(), title.bright_white());
    println!(
        "  {:<24} {}/{} gates done ({}%)",
        "Gates:".dimmed(),
        done_gates,
        total_gates,
        (done_gates * 100).checked_div(total_gates).unwrap_or(0)
    );
    println!(
        "  {:<24} {} gates remaining",
        "Remaining:".dimmed(),
        remaining.to_string().bright_yellow()
    );
    println!(
        "  {:<24} {}",
        "Velocity:".dimmed(),
        pace.first().map(String::as_str).unwrap_or("")
    );
    println!(
        "  {:<24} {}",
        "Estimated:".dimmed(),
        pace.get(1).map(String::as_str).unwrap_or("")
    );
    println!("  {}", prediction_closing(remaining));
    println!();
    Ok(())
}
pub fn auto_link(ctx: &AppContext, id: &str) -> CoreResult<()> {
    use colored::*;
    // Find source intent
    let mut source_content = String::new();
    let mut source_title = String::new();
    for dir in std::iter::once(open_ledger_dir(ctx)) {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(id) && name.ends_with(".md") {
                    source_content = std::fs::read_to_string(entry.path()).unwrap_or_default();
                    source_title = source_content
                        .lines()
                        .find(|l| l.starts_with("title:"))
                        .map(|l| {
                            l.trim_start_matches("title:")
                                .trim()
                                .trim_matches('"')
                                .to_string()
                        })
                        .unwrap_or_default();
                    break;
                }
            }
        }
    }
    if source_title.is_empty() {
        println!("  {} Intent {} not found", "✗".bright_red(), id);
        return Ok(());
    }
    // Extract tags from source
    let source_tags: Vec<String> = source_content
        .lines()
        .find(|l| l.starts_with("tags:"))
        .map(|l| l.to_lowercase())
        .unwrap_or_default()
        .split(',')
        .map(|t| {
            t.trim()
                .trim_matches('[')
                .trim_matches(']')
                .trim_matches('"')
                .to_string()
        })
        .filter(|t| !t.is_empty())
        .collect();
    // Find related intents by tag overlap
    let mut related: Vec<(String, String, usize)> = Vec::new(); // (id, title, overlap)
    for dir in std::iter::once(open_ledger_dir(ctx)) {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.ends_with(".md") || name.starts_with(id) {
                    continue;
                }
                let c = std::fs::read_to_string(entry.path()).unwrap_or_default();
                let other_tags: Vec<String> = c
                    .lines()
                    .find(|l| l.starts_with("tags:"))
                    .map(|l| l.to_lowercase())
                    .unwrap_or_default()
                    .split(',')
                    .map(|t| {
                        t.trim()
                            .trim_matches('[')
                            .trim_matches(']')
                            .trim_matches('"')
                            .to_string()
                    })
                    .filter(|t| !t.is_empty())
                    .collect();
                let overlap = source_tags
                    .iter()
                    .filter(|t| other_tags.contains(t))
                    .count();
                if overlap >= 2 {
                    let other_id = name.split('-').next().unwrap_or("?").to_string();
                    let other_title = c
                        .lines()
                        .find(|l| l.starts_with("title:"))
                        .map(|l| {
                            l.trim_start_matches("title:")
                                .trim()
                                .trim_matches('"')
                                .to_string()
                        })
                        .unwrap_or_default();
                    related.push((other_id, other_title, overlap));
                }
            }
        }
    }
    related.sort_by_key(|a| std::cmp::Reverse(a.2));
    println!();
    println!("  {} Auto-Link Analysis: INT-{}", "🔗".normal(), id);
    println!("  {}", "─".repeat(56).dimmed());
    println!("  Source: {}", source_title.bright_white());
    println!("  Tags:   {}", source_tags.join(", ").dimmed());
    println!();
    if related.is_empty() {
        println!("  {} No strongly related intents found", "○".dimmed());
    } else {
        println!("  {} Related intents (by tag overlap):", "▶".bright_cyan());
        for (rid, rtitle, overlap) in related.iter().take(5) {
            println!(
                "    {} INT-{:<6} {} ({} shared tags)",
                "·".dimmed(),
                rid.bright_white(),
                rtitle.dimmed(),
                overlap.to_string().bright_cyan()
            );
        }
    }
    println!();
    Ok(())
}

#[allow(unused_assignments)]
pub fn story(ctx: &AppContext, id: &str) -> CoreResult<()> {
    use colored::*;
    // Find intent in every lifecycle folder, by number (INT-212 G7)
    let intent_path =
        finder::find_intent_file(&intents_dir(ctx), id, folders::LIFECYCLE).unwrap_or_default();
    let intent_content = std::fs::read_to_string(&intent_path).ok();
    let content = match intent_content {
        None => {
            println!("  {} Intent {} not found", "✗".bright_red(), id);
            return Ok(());
        }
        Some(c) => c,
    };
    let title = content
        .lines()
        .find(|l| l.starts_with("title:"))
        .map(|l| {
            l.trim_start_matches("title:")
                .trim()
                .trim_matches('"')
                .to_string()
        })
        .unwrap_or_default();
    let date = content
        .lines()
        .find(|l| l.starts_with("date:"))
        .map(|l| l.trim_start_matches("date:").trim().to_string())
        .unwrap_or_default();
    let status = content
        .lines()
        .find(|l| l.starts_with("status:"))
        .map(|l| l.trim_start_matches("status:").trim().to_string())
        .unwrap_or_default();
    let tags: Vec<String> = content
        .lines()
        .find(|l| l.starts_with("tags:"))
        .map(|l| {
            l.trim_start_matches("tags:")
                .trim()
                .trim_matches('[')
                .trim_matches(']')
                .split(',')
                .map(|t| t.trim().trim_matches('"').to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let gate_count = gates::count(&content);
    let total_gates = gate_count.total;
    let done_gates = gate_count.done;
    // Get git commits touching this intent
    let commit_log = crate::git_env::git_scrubbed()
        .args([
            "-C",
            &ctx.core_root,
            "log",
            "--oneline",
            "--",
            &format!(":(glob)zero/intents/**/{id}-*"),
        ])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let commit_count = commit_log.lines().count();
    // Find related intents
    let mut related_ids: Vec<String> = Vec::new();
    for dir in std::iter::once(open_ledger_dir(ctx)) {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.ends_with(".md") || name.starts_with(id) {
                    continue;
                }
                let c = std::fs::read_to_string(entry.path()).unwrap_or_default();
                // Check if this intent references our id
                if c.contains(&format!("INT-{}", id)) {
                    let rid = name.split('-').next().unwrap_or("?").to_string();
                    related_ids.push(rid);
                }
            }
        }
    }
    println!();
    println!(
        "  {} INT-{} — {}",
        "📖".normal(),
        id.bright_white(),
        title.bright_white()
    );
    println!("  {}", "═".repeat(60).dimmed());
    println!();
    println!("  {:<16} {}", "Date:".dimmed(), date.bright_cyan());
    println!(
        "  {:<16} {}",
        "Status:".dimmed(),
        if status == "complete" {
            "✅ complete".bright_green().to_string()
        } else {
            status.bright_yellow().to_string()
        }
    );
    println!(
        "  {:<16} {}/{} gates",
        "Gates:".dimmed(),
        done_gates,
        total_gates
    );
    println!("  {:<16} {}", "Tags:".dimmed(), tags.join(", ").dimmed());
    if commit_count > 0 {
        println!(
            "  {:<16} {} commits touch this intent",
            "History:".dimmed(),
            commit_count.to_string().bright_cyan()
        );
    }
    println!();
    println!("  {} What this intent built:", "▶".bright_cyan());
    // Extract completed gates as the story
    let completed: Vec<String> = content
        .lines()
        .filter(|l| l.contains("✅"))
        .map(|l| l.trim().trim_start_matches("✅").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    for item in &completed {
        println!("    {} {}", "✅".normal(), item.bright_white());
    }
    if !related_ids.is_empty() {
        println!();
        println!("  {} Referenced by:", "▶".bright_cyan());
        for rid in &related_ids {
            println!("    {} INT-{}", "·".dimmed(), rid.bright_white());
        }
    }
    // Show the phrase if it exists
    if let Some(phrase_start) = content.find("**\"") {
        let phrase_end = content[phrase_start + 3..]
            .find("\"**")
            .map(|i| phrase_start + 3 + i)
            .unwrap_or(content.len());
        let phrase = &content[phrase_start + 3..phrase_end];
        if phrase.len() < 300 {
            println!();
            println!("  {}", "─".repeat(60).dimmed());
            for line in phrase.lines() {
                println!("  {}", line.bright_white().italic());
            }
        }
    }
    println!();
    Ok(())
}

// ── Smart Intent Creation (INT-198) ──────────────────────────────────────────
// ── Critical Path Analysis (INT-198) ─────────────────────────────────────────
pub fn deps_critical_path(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;
    let intents = load_all(ctx);
    println!();
    println!("{}", "🔗 Critical Path Analysis".bright_cyan().bold());
    println!("{}", "━".repeat(56).dimmed());
    println!();
    // Find in-progress and planned intents
    let active: Vec<&Intent> = intents
        .iter()
        .filter(|i| i.status == "in-progress" || i.status == "planned")
        .collect();
    if active.is_empty() {
        println!("  {} No active or planned intents found", "○".dimmed());
        return Ok(());
    }
    // Build dependency chains
    // For each intent, compute chain length by following depends_on
    let mut chains: Vec<Vec<String>> = Vec::new();
    for intent in &active {
        let mut chain = vec![intent.id.clone()];
        let mut current_deps = intent.depends_on.clone();
        let mut visited = std::collections::HashSet::new();
        visited.insert(intent.id.clone());
        loop {
            let unmet: Vec<String> = current_deps
                .iter()
                .filter(|dep_id| {
                    !visited.contains(*dep_id)
                        && intents
                            .iter()
                            .find(|i| &i.id == *dep_id)
                            .map(|i| i.status != "complete")
                            .unwrap_or(false)
                })
                .cloned()
                .collect();
            if unmet.is_empty() {
                break;
            }
            let next = unmet[0].clone();
            visited.insert(next.clone());
            chain.push(next.clone());
            current_deps = intents
                .iter()
                .find(|i| i.id == next)
                .map(|i| i.depends_on.clone())
                .unwrap_or_default();
        }
        if chain.len() > 1 {
            chains.push(chain);
        }
    }
    // Find the longest chain — that's the critical path
    chains.sort_by_key(|b| std::cmp::Reverse(b.len()));
    if chains.is_empty() {
        println!(
            "  {} No dependency chains found in active intents",
            "○".dimmed()
        );
        println!(
            "  {} Add depends_on: [INT-NNN] to intent frontmatter to build the graph",
            "→".dimmed()
        );
    } else {
        println!(
            "  {} Critical path ({} steps):",
            "🔴".normal(),
            chains[0].len()
        );
        for (i, id) in chains[0].iter().enumerate() {
            if let Some(intent) = intents.iter().find(|x| &x.id == id) {
                let arrow = if i == 0 {
                    "▶".bright_red().to_string()
                } else if i == chains[0].len() - 1 {
                    "🏁".to_string()
                } else {
                    "→".bright_yellow().to_string()
                };
                println!(
                    "    {} INT-{} — {} [{}]",
                    arrow,
                    intent.id.bright_white(),
                    intent.title.normal(),
                    intent.status_colored()
                );
            }
        }
        println!();
        if chains.len() > 1 {
            println!("  {} Other dependency chains:", "▶".bright_cyan());
            for chain in chains.iter().skip(1).take(3) {
                let chain_str: Vec<String> = chain.iter().map(|id| format!("INT-{}", id)).collect();
                println!(
                    "    {} {} ({} steps)",
                    "·".dimmed(),
                    chain_str.join(" → ").dimmed(),
                    chain.len()
                );
            }
            println!();
        }
    }
    // Show all active intents with their blocker status
    println!("  {} Active intent status:", "▶".bright_cyan());
    for intent in &active {
        let unmet_deps: Vec<String> = intent
            .depends_on
            .iter()
            .filter(|dep_id| {
                intents
                    .iter()
                    .find(|i| &i.id == *dep_id)
                    .map(|i| i.status != "complete")
                    .unwrap_or(false)
            })
            .map(|id| format!("INT-{}", id))
            .collect();
        let status_icon = if unmet_deps.is_empty() {
            "✅".to_string()
        } else {
            "⏳".to_string()
        };
        println!(
            "    {} INT-{} — {}",
            status_icon,
            intent.id.bright_white(),
            intent.title.dimmed()
        );
        if !unmet_deps.is_empty() {
            println!(
                "       {} waiting on: {}",
                "⬆".bright_yellow(),
                unmet_deps.join(", ").bright_red()
            );
        }
    }
    println!();
    println!("{}", "━".repeat(56).dimmed());
    Ok(())
}

// ── INT-247: Intent Ledger v2 -- New commands ─────────────────────────────
/// Show all blocked intents and exactly what is blocking them
pub fn blocked(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;
    let intents = load_all(ctx);
    // INT-213 G4: dep_state is the single owner of what satisfies a dependency.
    let mut blocked_list: Vec<(&Intent, Vec<String>)> = Vec::new();
    let mut flagged_list: Vec<(&Intent, Vec<String>)> = Vec::new();
    for intent in intents
        .iter()
        .filter(|i| i.status == "planned" || i.status == "in-progress")
    {
        let mut unmet: Vec<String> = Vec::new();
        let mut flags: Vec<String> = Vec::new();
        for dep in &intent.depends_on {
            match dep_state(&intents, dep) {
                DepState::Satisfied => {}
                DepState::Blocked => {
                    let status = intents
                        .iter()
                        .find(|i| &i.id == dep)
                        .map(|i| i.status.clone())
                        .unwrap_or_default();
                    unmet.push(format!("INT-{} ({})", dep, status));
                }
                DepState::Questionable => {
                    flags.push(format!("INT-{} (cancelled) -- {}", dep, CANCELLED_DEP_NOTE));
                }
                DepState::Missing => {
                    flags.push(format!(
                        "INT-{} names no intent -- the reference is invalid",
                        dep
                    ));
                }
            }
        }
        if !unmet.is_empty() {
            blocked_list.push((intent, unmet));
        }
        if !flags.is_empty() {
            flagged_list.push((intent, flags));
        }
    }
    println!("{}", "🔒 Blocked Intents".bold());
    println!("{}", "━".repeat(60).dimmed());
    if !flagged_list.is_empty() {
        println!(
            "  {} {} intent(s) have edges needing attention",
            "!".bright_yellow(),
            flagged_list.len()
        );
        for (intent, flags) in &flagged_list {
            println!(
                "  {} INT-{} -- {}",
                "?".dimmed(),
                intent.id.bright_white(),
                intent.title.bright_white()
            );
            for flag in flags {
                println!("       {} {}", "~".bright_yellow(), flag.bright_yellow());
            }
        }
        println!();
    }
    if blocked_list.is_empty() {
        println!(
            "  {} No blocked intents -- all dependencies satisfied",
            "✅".green()
        );
        return Ok(());
    }
    println!(
        "  {} {} intents blocked by incomplete dependencies",
        "⚠".bright_yellow(),
        blocked_list.len()
    );
    println!();
    for (intent, blockers) in &blocked_list {
        println!(
            "  {} INT-{} -- {}",
            "🔒".dimmed(),
            intent.id.bright_white(),
            intent.title.bright_white()
        );
        for blocker in blockers {
            println!(
                "       {} waiting on: {}",
                "⬆".bright_yellow(),
                blocker.bright_red()
            );
        }
    }
    println!("{}", "━".repeat(60).dimmed());
    Ok(())
}
/// Recommend the next intent with explanation
pub fn next_intent(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;
    let intents = load_all(ctx);
    // INT-213 G4/G5: dep_state owns satisfaction, and a skipped intent is never silent.
    let mut scored: Vec<(&Intent, u32, Vec<String>)> = Vec::new();
    let mut skipped: Vec<(&Intent, Vec<String>)> = Vec::new();
    for intent in intents.iter().filter(|i| i.status == "planned") {
        let mut unmet: Vec<String> = Vec::new();
        for dep in &intent.depends_on {
            match dep_state(&intents, dep) {
                DepState::Satisfied | DepState::Questionable => {}
                DepState::Blocked => unmet.push(format!("INT-{}", dep)),
                DepState::Missing => {
                    unmet.push(format!("INT-{} (names no intent -- invalid edge)", dep))
                }
            }
        }
        if !unmet.is_empty() {
            skipped.push((intent, unmet));
            continue;
        }
        let mut score = 0u32;
        let mut reasons = Vec::new();
        // How many intents does this unblock?
        let unblocks: usize = intents
            .iter()
            .filter(|other| other.status == "planned" && other.depends_on.contains(&intent.id))
            .count();
        if unblocks > 0 {
            score += (unblocks as u32 * 15).min(30);
            reasons.push(format!("unblocks {} other intent(s)", unblocks));
        }
        // INT-213 G10 / decision 142: declared priority, not tag string-matching.
        // The tag bonuses are gone deliberately -- a security tag added 20 on top of a
        // declared priority, counting the same intent twice, and no reader ever declared
        // that a tag should rank anything. An empty priority scores nothing: undeclared
        // is not low, it means the intent has never been ranked.
        match intent.priority.as_str() {
            "high" => {
                score += 40;
                reasons.push("declared priority: high".to_string());
            }
            "medium" => {
                score += 20;
                reasons.push("declared priority: medium".to_string());
            }
            "low" => {
                score += 5;
                reasons.push("declared priority: low".to_string());
            }
            "" => {}
            other => {
                reasons.push(format!("unrecognised priority '{}' -- not scored", other));
            }
        }
        // Base score for being unblocked
        score += 10;
        reasons.push("no blocking dependencies".to_string());
        scored.push((intent, score, reasons));
    }
    scored.sort_by_key(|a| std::cmp::Reverse(a.1));
    println!("{}", "Next Intent Recommendation".bold());
    println!("{}", "━".repeat(60).dimmed());
    if scored.is_empty() {
        println!("  {} No unblocked planned intents found", "○".dimmed());
    }
    if let Some((top, score, reasons)) = scored.first() {
        println!(
            "  {} Recommended: INT-{}",
            "→".bright_green(),
            top.id.bright_white()
        );
        println!("  {} {}", "  ".dimmed(), top.title.bright_white());
        println!(
            "  {} Priority score: {}/100",
            "  ".dimmed(),
            score.to_string().bright_green()
        );
        println!();
        println!("  {} Why this intent:", "→".dimmed());
        for reason in reasons {
            println!("    {} {}", "◦".dimmed(), reason.bright_white());
        }
        if scored.len() > 1 {
            println!();
            println!("{}", "  Other ready intents:".dimmed());
            for (intent, score, _) in scored.iter().skip(1).take(3) {
                println!(
                    "    {} INT-{} -- {} (score: {})",
                    "◦".dimmed(),
                    intent.id.dimmed(),
                    intent.title.dimmed(),
                    score.to_string().dimmed()
                );
            }
        }
        println!("{}", "━".repeat(60).dimmed());
    }
    if !skipped.is_empty() {
        println!();
        println!("  {} Not recommended, and why:", "!".dimmed());
        for (intent, blockers) in &skipped {
            println!(
                "    {} INT-{} -- waiting on {}",
                "~".dimmed(),
                intent.id.dimmed(),
                blockers.join(", ").bright_yellow()
            );
        }
        println!("{}", "━".repeat(60).dimmed());
    }
    Ok(())
}
/// Session brief -- what to work on, context from last session
pub fn brief(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;
    let intents = load_all(ctx);
    let active: Vec<&Intent> = intents
        .iter()
        .filter(|i| i.status == "in-progress")
        .collect();
    let planned_count = intents.iter().filter(|i| i.status == "planned").count();
    // A count of finished intents, not a dependency question -- not dep_state's job.
    let complete_count = intents.iter().filter(|i| i.status == "complete").count();
    println!("{}", "Session Brief".bold());
    println!("{}", "━".repeat(60).dimmed());
    // Active intents
    if active.is_empty() {
        println!("  {} No active intents", "○".dimmed());
    } else {
        println!("  {} Active:", "▸".bright_cyan());
        for intent in &active {
            println!(
                "    {} INT-{} -- {}",
                "→".bright_green(),
                intent.id.bright_white(),
                intent.title.bright_white()
            );
        }
    }
    println!();
    // State
    println!("  {} State:", "→".dimmed());
    println!(
        "    {} {} complete  {} planned",
        "◦".dimmed(),
        complete_count.to_string().bright_green(),
        planned_count.to_string().bright_white()
    );
    // What's ready to start
    let ready: Vec<&Intent> = intents
        .iter()
        .filter(|i| i.status == "planned")
        .filter(|i| {
            i.depends_on
                .iter()
                .all(|dep| dep_state(&intents, dep).clears())
        })
        .collect();
    println!();
    println!("  {} Ready to start ({}):", "✅".green(), ready.len());
    for intent in ready.iter().take(5) {
        println!(
            "    {} INT-{} -- {}",
            "◦".dimmed(),
            intent.id.bright_white(),
            intent.title.dimmed()
        );
    }
    if ready.len() > 5 {
        println!("    {} ...and {} more", "◦".dimmed(), ready.len() - 5);
    }
    println!();
    println!(
        "  {} Run: core intent next -- for priority recommendation",
        "→".dimmed()
    );
    println!("{}", "━".repeat(60).dimmed());
    Ok(())
}
/// ASCII dependency graph of planned intents
pub fn graph(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemReadHome])?;
    let intents = load_all(ctx);
    let planned: Vec<&Intent> = intents
        .iter()
        .filter(|i| i.status == "planned" || i.status == "in-progress")
        .collect();
    println!("{}", "Intent Dependency Graph".bold());
    println!("{}", "━".repeat(60).dimmed());
    println!(
        "  {} complete  {} in-progress  {} planned  {} blocked",
        "✅".green(),
        "▸".bright_cyan(),
        "○".bright_white(),
        "🔒".dimmed()
    );
    println!("{}", "━".repeat(60).dimmed());
    for intent in &planned {
        let status_icon = match intent.status.as_str() {
            "in-progress" => "▸".bright_cyan().to_string(),
            "complete" => "✅".to_string(),
            _ => {
                let blocked = intent
                    .depends_on
                    .iter()
                    .any(|dep| !dep_state(&intents, dep).clears());
                if blocked {
                    "🔒".to_string()
                } else {
                    "○".bright_white().to_string()
                }
            }
        };
        println!(
            "  {} INT-{} -- {}",
            status_icon,
            intent.id.bright_white(),
            intent.title.dimmed()
        );
        for dep in &intent.depends_on {
            if !dep_state(&intents, dep).clears() {
                if let Some(d) = intents.iter().find(|i| &i.id == dep) {
                    println!(
                        "       {} needs: INT-{} [{}]",
                        "⬆".bright_yellow(),
                        d.id.bright_red(),
                        d.status.dimmed()
                    );
                }
            }
        }
    }
    println!("{}", "━".repeat(60).dimmed());
    Ok(())
}

pub fn cancel_intent(ctx: &AppContext, id: &str, reason: &str) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemWriteHome])?;
    if reason.trim().is_empty() {
        return Err(crate::errors::CoreError::Domain {
            domain: "intent".to_string(),
            message: "cancel requires a non-empty --reason: a cancelled intent must record why"
                .to_string(),
        });
    }
    let base = intents_dir(ctx);
    // Active folders only -- you cancel work in flight, not something already done.
    let found_path = finder::find_intent_file(&base, id, folders::ACTIVE);
    let path = found_path.ok_or_else(|| crate::errors::CoreError::Domain {
        domain: "intent".to_string(),
        message: format!(
            "Active intent {} not found (already complete or cancelled?)",
            id
        ),
    })?;
    let content = std::fs::read_to_string(&path)?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let updated = set_frontmatter_status(
        &content,
        &["in-progress", "planned", "future", "deferred"],
        "cancelled",
    );
    let stamp = format!(
        "🚫 {} -- cancelled: {} -- approved by: christian {}",
        id, reason, today
    );
    let stamped = if updated.contains("## Gate Check") {
        updated.replace("## Gate Check", &format!("## Gate Check\n{}", stamp))
    } else {
        format!("{}\n\n## Gate Check\n{}\n", updated.trim_end(), stamp)
    };
    let title = content
        .split("---")
        .nth(1)
        .unwrap_or("")
        .lines()
        .find_map(|line| line.strip_prefix("title:"))
        .map(|value| value.trim().trim_matches('"').to_string())
        .unwrap_or_default();
    // INT-321: the same close as cicomplete. An undetermined close leaves the file.
    std::fs::write(&path, stamped)?;
    let outcome = match repo_relative(Path::new(&ctx.core_root), &path) {
        Some(rel) => close_file(
            Path::new(&ctx.core_root),
            &rel,
            id,
            "cancelled",
            &title,
            &today,
            Some(reason),
        ),
        None => CloseOutcome::Undetermined {
            reason: "the intent file is not inside the repository".to_string(),
        },
    };
    // Clear focus if the cancelled intent was the focused one.
    if let Some(state) = read_focus() {
        if state.id == id {
            let _ = std::fs::remove_file(focus_file());
        }
    }
    println!("{}", "🚫 Intent cancelled".red().bold());
    println!("  Intent:  INT-{}", id);
    println!("  Reason:  {}", reason);
    println!("  Date:    {}", today);
    match &outcome {
        CloseOutcome::Staged {
            last_commit,
            rel_path,
        } => {
            println!(
                "  {} removed {} and staged closed.tsv",
                "📁".dimmed(),
                rel_path
            );
            println!(
                "  {} read the old text: git show {}:{}",
                "📁".dimmed(),
                last_commit,
                rel_path
            );
        }
        CloseOutcome::Undetermined { reason } => {
            println!("  {} removal UNDETERMINED: {}", "📁".dimmed(), reason);
            println!(
                "  {} Status is cancelled. The file stays in open/. Older cancelled intents: git log --diff-filter=D -- zero/intents",
                "📁".dimmed()
            );
        }
    }
    // INT-066 criterion 8: warn about active intents that still depend on this one.
    let dependents: Vec<String> = load_all(ctx)
        .iter()
        .filter(|i| i.status != "cancelled" && i.depends_on.iter().any(|d| d.as_str() == id))
        .map(|i| format!("INT-{} -- {} [{}]", i.id, i.title, i.status))
        .collect();
    if !dependents.is_empty() {
        println!();
        println!(
            "  {} {} intent(s) still depend on INT-{}:",
            "⚠".yellow().bold(),
            dependents.len(),
            id
        );
        for d in &dependents {
            println!("    {} {}", "→".yellow(), d);
        }
        println!(
            "  {} Review these -- their dependency now points at a cancelled intent.",
            "→".dimmed()
        );
    }
    Ok(())
}

/// What `core intent park` did. INT-359.
#[derive(Debug, Clone)]
pub struct ParkReport {
    pub rel_path: String,
    pub suggested_commit: String,
    pub cleared_focus: bool,
}

/// The subject and the Intent trailer. Park does not invent a seal.
fn park_commit_message(id: &str, reason: &str) -> String {
    format!("INT-{id}: park; {reason}\n\nIntent: INT-{id}\n")
}

/// INT-359. Rewrite an open in-progress intent's status line to planned.
/// Clears focus only when this id is the focused one.
/// Nothing here stages, commits, moves the file, or touches closed.tsv.
pub fn park_intent(ctx: &AppContext, id: &str, reason: &str) -> CoreResult<ParkReport> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemWriteHome])?;
    if reason.trim().is_empty() {
        return Err(crate::errors::CoreError::Domain {
            domain: "intent".to_string(),
            message: "park requires a non-empty --reason".to_string(),
        });
    }
    let path = finder::find_intent_file(&intents_dir(ctx), id, folders::ACTIVE).ok_or_else(
        || crate::errors::CoreError::Domain {
            domain: "intent".to_string(),
            message: format!(
                "Active intent {} not found (already complete or cancelled?)",
                id
            ),
        },
    )?;
    let content = std::fs::read_to_string(&path)?;
    let status = zero_core::ledger::frontmatter_value(&content, "status");
    if status.as_deref() != Some("in-progress") {
        let named = status.unwrap_or_else(|| "absent".to_string());
        return Err(crate::errors::CoreError::Domain {
            domain: "intent".to_string(),
            message: format!("intent {id} is {named}, not in-progress"),
        });
    }
    let updated = set_frontmatter_status(&content, &["in-progress"], "planned");
    std::fs::write(&path, updated)?;
    let rel_path = repo_relative(Path::new(&ctx.core_root), &path).unwrap_or_default();
    let mut cleared_focus = false;
    if let Some(state) = read_focus() {
        if state.id == id {
            let _ = std::fs::remove_file(focus_file());
            cleared_focus = true;
        }
    }
    Ok(ParkReport {
        rel_path,
        suggested_commit: park_commit_message(id, reason),
        cleared_focus,
    })
}

/// INT-359. The report `core intent park` prints. ASCII only.
pub fn print_park(id: &str, reason: &str, report: &ParkReport) {
    println!("Intent parked");
    println!("Intent:  INT-{id}");
    println!("Reason:  {reason}");
    println!("State:   in-progress -> planned");
    println!("{}", report.rel_path);
    if report.cleared_focus {
        println!("Focus cleared");
    }
    println!("park does not commit. Suggested commit message:");
    print!("{}", report.suggested_commit);
    println!("Add Seal: of that intent's plan (16 lowercase hex).");
}

pub fn defer_intent(ctx: &AppContext, id: &str, reason: &str) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemWriteHome])?;
    let base = intents_dir(ctx);
    // Finished work stays on the live shelf. complete/ is not a directory.
    let found_path = finder::find_intent_file(&base, id, folders::LIFECYCLE);
    let path = found_path.ok_or_else(|| crate::errors::CoreError::Domain {
        domain: "intent".to_string(),
        message: format!("Intent {} not found", id),
    })?;
    let content = std::fs::read_to_string(&path)?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let deferral = format!(
        "\n⏸ {} -- deferred: {} -- approved by: christian {}\n",
        id, reason, today
    );
    let new_content = if content.contains("## Gate Check") {
        content.replace(
            "## Gate Check",
            &format!("## Gate Check\n{}", deferral.trim()),
        )
    } else {
        format!("{}\n## Gate Check\n{}", content.trim(), deferral.trim())
    };
    std::fs::write(&path, new_content)?;
    println!("{}", "⏸ Gate deferred".yellow().bold());
    println!("  Intent:  INT-{}", id);
    println!("  Reason:  {}", reason);
    println!("  Date:    {}", today);
    Ok(())
}

pub fn override_intent(ctx: &AppContext, id: &str, reason: &str) -> CoreResult<()> {
    ctx.capabilities
        .require("intent", &[Capability::FilesystemWriteHome])?;
    let base = intents_dir(ctx);
    // Finished work stays on the live shelf. complete/ is not a directory.
    let found_path = finder::find_intent_file(&base, id, folders::LIFECYCLE);
    let path = found_path.ok_or_else(|| crate::errors::CoreError::Domain {
        domain: "intent".to_string(),
        message: format!("Intent {} not found", id),
    })?;
    let content = std::fs::read_to_string(&path)?;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    // Log override to state.db
    if let Ok(conn) = zero_core::state_db::open_state_db() {
        let _ = conn.execute(
            "INSERT INTO integrity_log (category, check_name, severity, description, weight, fixed, detected_at)
             VALUES ('intent', 'gate_override', 'propose', ?1, 1, 1, strftime('%s','now'))",
            rusqlite::params![format!("INT-{} gate overridden: {}", id, reason)],
        );
    }
    let override_note = format!(
        "\n✅ OVERRIDE: {} -- approved by: christian {} -- reason: {}\n",
        id, today, reason
    );
    let new_content = if content.contains("## Gate Check") {
        content.replace(
            "## Gate Check",
            &format!("## Gate Check\n{}", override_note.trim()),
        )
    } else {
        format!(
            "{}\n## Gate Check\n{}",
            content.trim(),
            override_note.trim()
        )
    };
    std::fs::write(&path, new_content)?;
    println!("{}", "✅ Gate overridden".green().bold());
    println!("  Intent:  INT-{}", id);
    println!("  Reason:  {}", reason);
    println!("  Date:    {}", today);
    println!(
        "{}",
        "  ⚠️  Override logged to integrity audit trail".yellow()
    );
    Ok(())
}

#[cfg(test)]
mod absent_ledger_tests {
    /// ⚠️ FOUND IN THE VM, 2026-08-23. A guest with the tools deployed but no 0-Core checkout ran
    /// the doctor and got `✅ Intent Ledger -- 0 intents, all valid` about a directory that does
    /// not exist. Nine folders, each read with `let Ok(entries) = read_dir(..) else { continue }`,
    /// so an absent ledger and an empty one produced identical output.
    ///
    /// ⭐ THE TEST DRIVES THE REAL FUNCTION THROUGH `HOME`, because that is what
    /// `paths::intents_dir()` reads -- the same technique that proved the platform degrades in
    /// INT-227, and it needs no second machine.
    #[test]
    fn an_absent_ledger_is_an_issue_not_a_clean_bill() {
        let dir =
            std::env::temp_dir().join(format!("core_absent_ledger_test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp home");
        // Shares the lock with the doctor's registry tests -- see its comment. Both mutate HOME,
        // and cargo runs them in parallel.
        let _guard = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("HOME").ok();
        // SAFETY: single-threaded test, restored below.
        unsafe { std::env::set_var("HOME", &dir) };
        let (count, issues, _notes) = super::validate_issues();
        match prev {
            Some(h) => unsafe { std::env::set_var("HOME", h) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(count, 0, "nothing was counted, which is true");
        assert!(
            !issues.is_empty(),
            "but silence about it is the defect: an absent ledger must not read as a clean bill"
        );
        assert!(
            issues[0].contains("not found"),
            "and it must name the real problem: {}",
            issues[0]
        );
    }
}

#[cfg(test)]
mod status_line_edit_tests {
    use super::set_frontmatter_status;

    #[test]
    fn the_status_line_changes_and_a_body_quote_does_not() {
        let src = "---\nid: 308\ntitle: \"q\"\nstatus: planned\ndate: 2026-11-13\n---\n\nbecomes \"status: in-progress\".\n";
        let got = set_frontmatter_status(src, &["planned", "future", "deferred"], "in-progress");
        assert!(got.contains("\nstatus: in-progress\n"), "{got}");
        assert!(!got.contains("status: planned"), "{got}");
        assert!(
            got.contains("becomes \"status: in-progress\"."),
            "the body quote stays: {got}"
        );
        let again = set_frontmatter_status(&got, &["planned", "future", "deferred"], "in-progress");
        assert_eq!(again, got, "a second start does not rewrite a quote");
    }

    #[test]
    fn a_status_this_transition_does_not_own_stays() {
        let src = "---\nstatus: complete\n---\nstatus: planned\n";
        let got = set_frontmatter_status(src, &["planned"], "in-progress");
        assert!(got.starts_with("---\nstatus: complete\n---\n"));
        assert!(got.ends_with("status: planned\n"));
    }
}

#[cfg(test)]
mod status_is_not_the_folder_tests {
    pub(super) fn with_home<T>(home: &std::path::Path, f: impl FnOnce() -> T) -> T {
        let _guard = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("HOME").ok();
        unsafe { std::env::set_var("HOME", home) };
        let out = f();
        match prev {
            Some(h) => unsafe { std::env::set_var("HOME", h) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        out
    }

    /// INT-313 stage 1. A known status in another folder is valid. An unknown
    /// status is not. A lifecycle directory that is not on disk is not an issue.
    #[test]
    fn a_known_status_need_not_match_its_folder_and_a_missing_dir_is_skipped() {
        let dir =
            std::env::temp_dir().join(format!("core_status_folder_test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let future = dir.join("0-core/zero/intents/open");
        std::fs::create_dir_all(&future).expect("ledger");
        std::fs::write(
            future.join("313-live.md"),
            "---\nid: 313\ntitle: \"live\"\nstatus: in-progress\ndate: 2026-11-13\n---\n\n",
        )
        .unwrap();
        std::fs::write(
            future.join("314-bad.md"),
            "---\nid: 314\ntitle: \"bad\"\nstatus: nope\ndate: 2026-11-13\n---\n\n",
        )
        .unwrap();
        let (count, issues, _notes) = with_home(&dir, super::validate_issues);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(count, 2);
        assert!(
            !issues.iter().any(|i| i.contains("!= directory")),
            "folder is not status: {:?}",
            issues
        );
        assert!(
            !issues.iter().any(|i| i.contains("in-progress")),
            "a missing in-progress directory is skipped: {:?}",
            issues
        );
        assert!(
            issues.iter().any(|i| i.contains("Invalid status 'nope'")),
            "an unknown status is still refused: {:?}",
            issues
        );
    }

    fn scratch_ctx(root: &std::path::Path) -> crate::app::context::AppContext {
        crate::app::context::AppContext {
            runtime: crate::runtime::Runtime {
                root: root.to_path_buf(),
                logs: root.join("logs"),
                cache: root.join("cache"),
                snapshots: root.join("snapshots"),
                locks: root.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: root.display().to_string(),
            core_root: root.display().to_string(),
            source_root: root.join("zero").display().to_string(),
        }
    }

    fn ledger_home(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "core-f0054-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("0-core/zero/intents/open")).unwrap();
        dir
    }

    /// F-0054. Any issue, not only a format 2 issue, makes validate return Err.
    /// A malformed frontmatter is not a format 2 issue. Today validate returns Ok.
    #[test]
    fn f0054_validate_errs_on_any_issue() {
        let dir = ledger_home("bad");
        std::fs::write(
            dir.join("0-core/zero/intents/open/901-bad.md"),
            "this file has no frontmatter\n",
        )
        .unwrap();
        let ctx = scratch_ctx(&dir);
        let (result, issues) = with_home(&dir, || {
            let result = super::validate(&ctx);
            let (_count, issues, _notes) = super::validate_issues();
            (result, issues)
        });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!issues.is_empty(), "the planted ledger produced no issue");
        assert!(
            issues.iter().all(|issue| !issue.starts_with("format 2:")),
            "the only defect must not be a format 2 issue: {issues:?}"
        );
        assert!(
            result.is_err(),
            "validate returned Ok while the ledger had issues: {issues:?}"
        );
    }

    /// A ledger whose only file is valid: validate returns Ok.
    #[test]
    fn f0054_validate_ok_on_clean_ledger() {
        let dir = ledger_home("clean");
        std::fs::write(
            dir.join("0-core/zero/intents/open/901-clean.md"),
            "---\nid: 901\ntitle: \"clean\"\nstatus: planned\ndate: 2026-11-15\nformat: 2\n---\n\n\
## Vision\nA clean ledger.\n\n\
## The Problem\nNone.\n\n\
## The Solution\nStay valid.\n\n\
## Success Criteria\n- [ ] G1 stays open.\n      ask:\n      ruling:\n      evidence:\n",
        )
        .unwrap();
        let ctx = scratch_ctx(&dir);
        let (result, issues) = with_home(&dir, || {
            let result = super::validate(&ctx);
            let (_count, issues, _notes) = super::validate_issues();
            (result, issues)
        });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(issues.is_empty(), "clean ledger had issues: {issues:?}");
        assert!(result.is_ok(), "clean ledger: {result:?}");
    }
}

#[cfg(test)]
mod f0002_tests {
    fn ledger_home() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "core-f0002-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("0-core/zero/intents/open")).unwrap();
        dir
    }

    /// F-0002. ledger::load returns a file with no title. parse_intent rejects it,
    /// and read_open drops it without a name. The valid file beside it still loads.
    #[test]
    fn f0002_read_open_names_dropped_file() {
        let dir = ledger_home();
        let open = dir.join("0-core/zero/intents/open");
        std::fs::write(
            open.join("900-kept.md"),
            "---\nid: 900\ntitle: \"kept\"\nstatus: planned\ndate: 2026-11-15\n---\n\n",
        )
        .unwrap();
        std::fs::write(
            open.join("901-notitle.md"),
            "---\nid: 901\nstatus: planned\ndate: 2026-11-15\n---\n\n",
        )
        .unwrap();
        let (rows, unread) = super::status_is_not_the_folder_tests::with_home(&dir, || {
            (super::read_open(), super::unread_intent_files())
        });
        let _ = std::fs::remove_dir_all(&dir);
        let loaded: Vec<&str> = rows
            .iter()
            .map(|row| row.intent.filename.as_str())
            .collect();
        assert!(
            loaded.contains(&"900-kept.md"),
            "the valid row still loads: {loaded:?}"
        );
        assert!(
            !loaded.contains(&"901-notitle.md"),
            "a file with no title was loaded: {loaded:?}"
        );
        assert!(
            unread
                .iter()
                .any(|name| name.contains("open/901-notitle.md")),
            "dropped file open/901-notitle.md is named, got {unread:?}"
        );
    }

    /// F-0002. `core intent list` names a file parse_intent rejected, on the
    /// same ledger the loader test plants.
    #[test]
    fn f0002_list_names_the_dropped_file() {
        let dir = ledger_home();
        let open = dir.join("0-core/zero/intents/open");
        std::fs::write(
            open.join("900-kept.md"),
            "---\nid: 900\ntitle: \"kept\"\nstatus: planned\ndate: 2026-11-15\n---\n\n",
        )
        .unwrap();
        std::fs::write(
            open.join("901-notitle.md"),
            "---\nid: 901\nstatus: planned\ndate: 2026-11-15\n---\n\n",
        )
        .unwrap();
        let lines =
            super::status_is_not_the_folder_tests::with_home(&dir, super::unread_list_warning);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            lines,
            vec![
                "  ⚠ 1 intent file(s) could not be read: open/901-notitle.md".to_string(),
                "    run core intent validate for the reason".to_string(),
            ]
        );
    }

    /// F-0002. An index file is not an intent. validate_issues skips `type: index`
    /// in the frontmatter, and the unread list does too. A file with no title
    /// beside it is still named.
    #[test]
    fn f0002_index_frontmatter_is_not_unread() {
        let dir = ledger_home();
        let incidents = dir.join("0-core/zero/intents/incidents");
        std::fs::create_dir_all(&incidents).unwrap();
        std::fs::write(
            incidents.join("00-INDEX.md"),
            "---\ntype: index\n---\ntitle: \"Incident Log Index\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("0-core/zero/intents/open/901-notitle.md"),
            "---\nid: 901\nstatus: planned\ndate: 2026-11-15\n---\n\n",
        )
        .unwrap();
        let unread =
            super::status_is_not_the_folder_tests::with_home(&dir, super::unread_intent_files);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            unread.iter().any(|name| name == "open/901-notitle.md"),
            "the no-title file is still unread: {unread:?}"
        );
        assert!(
            unread.iter().all(|name| !name.contains("00-INDEX")),
            "an index file was named unread: {unread:?}"
        );
    }
}

#[cfg(test)]
mod depends_on_archive_tests {
    use super::intent_id_from_history_path;
    fn git(repo: &std::path::Path, args: &[&str]) {
        let out = crate::git_env::git()
            .current_dir(repo)
            .args(["-c", "user.email=test@example.com", "-c", "user.name=test"])
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{:?}\n{}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn a_history_path_is_an_intent_id_and_anything_else_is_not() {
        assert_eq!(
            intent_id_from_history_path("zero/intents/complete/277-done.md").as_deref(),
            Some("277")
        );
        assert_eq!(
            intent_id_from_history_path("zero/intents/open/313-live.md").as_deref(),
            Some("313")
        );
        assert_eq!(
            intent_id_from_history_path("zero/intents/findings/F-0001.md"),
            None
        );
        assert_eq!(
            intent_id_from_history_path("zero/intents/decisions/137-x.md"),
            None
        );
        assert_eq!(
            intent_id_from_history_path(
                "zero/intents/findings/303-ai-help-preflight-review-and-hermes-evaluation.md"
            ),
            None
        );
        assert_eq!(intent_id_from_history_path("zero/intents/README.md"), None);
        assert_eq!(intent_id_from_history_path("docs/TREE.md"), None);
    }

    /// INT-213 G2, kept at stage 4. An id git has stored and then dropped is known.
    /// An id neither on disk nor in history is still "does not exist".
    #[test]
    fn an_archived_id_passes_and_a_typo_still_fails() {
        let dir = std::env::temp_dir().join(format!(
            "core-dep-archive-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("0-core");
        let archived = repo.join("zero/intents/complete");
        let open = repo.join("zero/intents/open");
        std::fs::create_dir_all(&archived).unwrap();
        std::fs::create_dir_all(&open).unwrap();
        std::fs::write(
            archived.join("277-done.md"),
            "---\nid: 277\ntitle: \"done\"\nstatus: complete\ndate: 2026-11-01\n---\n\n",
        )
        .unwrap();
        git(&repo, &["init"]);
        git(&repo, &["add", "zero/intents/complete/277-done.md"]);
        git(&repo, &["commit", "-m", "archive 277"]);
        std::fs::remove_file(archived.join("277-done.md")).unwrap();
        git(&repo, &["add", "-u"]);
        git(&repo, &["commit", "-m", "drop 277"]);
        std::fs::write(
            open.join("288-live.md"),
            "---\nid: 288\ntitle: \"live\"\nstatus: planned\ndate: 2026-11-14\ndepends_on: [277]\n---\n\n",
        )
        .unwrap();
        std::fs::write(
            open.join("289-typo.md"),
            "---\nid: 289\ntitle: \"typo\"\nstatus: planned\ndate: 2026-11-14\ndepends_on: [999]\n---\n\n",
        )
        .unwrap();
        let (_count, issues, _notes) =
            super::status_is_not_the_folder_tests::with_home(&dir, super::validate_issues);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !issues.iter().any(|i| i.contains("INT-277")),
            "an archived id is known: {:?}",
            issues
        );
        assert!(
            issues
                .iter()
                .any(|i| i.contains("INT-289 depends_on INT-999, which does not exist")),
            "a typo is still missing: {:?}",
            issues
        );
    }
}

#[cfg(test)]
mod template_tests {
    /// INT-247 LAYER 0: NOTHING NEW TAKES THE RETIRED NAME. The wizard broke that rule on every use:
    /// `inta` offered the retired name as its default tag, so pressing Enter filed it into the
    /// ledger that is being renamed. Found 2026-09-24.
    ///
    /// Checks EVERY template, not the one that was noticed -- `feature` carried it too. And it
    /// matches any tag CONTAINING the name, so a hyphenated variant cannot slip past.
    #[test]
    fn no_template_defaults_to_the_retired_name() {
        let offenders: Vec<&str> = super::TEMPLATES
            .iter()
            .filter(|(_, _, tags, _)| {
                tags.split(',')
                    .any(|t| t.trim().to_lowercase().contains(concat!("fae", "light")))
            })
            .map(|(name, _, _, _)| *name)
            .collect();
        assert!(
            offenders.is_empty(),
            "templates still default to the retired name: {:?}",
            offenders
        );
    }

    /// The wizard's fallback is TEMPLATES' future row (INT-247 Layer 0), so the row must
    /// exist. Without it inta would panic instead of offering a default.
    #[test]
    fn future_row_exists() {
        assert!(super::TEMPLATES.iter().any(|(t, ..)| *t == "future"));
    }
}

/// INT-306 G5. Ignored until the guard exists, so a bare cargo test stays green.
#[cfg(test)]
mod g5_release_tests {
    #[test]
    fn g5_release_commit_message_names_the_versions() {
        let msg = super::release_commit_message(
            "295",
            &[
                "nsh 5.3.12".to_string(),
                "nsh-test 2.0.15".to_string(),
                "zero-doctor 0.1.4".to_string(),
            ],
        );
        assert_eq!(
            msg,
            "INT-295: complete; nsh 5.3.12, nsh-test 2.0.15, zero-doctor 0.1.4\n\nIntent: INT-295\nRelease: nsh 5.3.12, nsh-test 2.0.15, zero-doctor 0.1.4\n"
        );
    }
}

#[cfg(test)]
mod format2_note_tests {
    #[test]
    fn a_v1_placeholder_is_listed_and_not_a_hard_error() {
        let content = "---\nid: 001\ntitle: \"T\"\nstatus: planned\ndate: 2026-11-14\n---\n\n## The Problem\n[What problem does this solve?]\n";
        let notes = super::old_shape_notes(content);
        assert!(
            notes.iter().any(|n| n.contains("placeholder")),
            "the placeholder is listed: {notes:?}"
        );
    }
}

/// INT-329 G2. `validate_issues` on a temp ledger, never the live one.
#[cfg(test)]
mod format3_limits_tests {
    fn ledger(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "core-int329-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("0-core/zero/intents/open")).unwrap();
        dir
    }

    fn body(format: &str, between: &str) -> String {
        format!(
            "---\nid: 901\ntitle: \"t\"\nstatus: planned\ndate: 2026-11-19\nformat: {format}\n---\n\n\
## Vision\nA goal.\n\n\
## The Problem\nA problem.\n\n\
## The Solution\nAn approach.\n\n\
{between}\
## Success Criteria\n- [ ] G1 stays open.\n      ask: q\n      ruling:\n      evidence:\n"
        )
    }

    const FULL: &str = "\
## Limits\n\
- In scope: the check\n\
- Out of scope: the rest\n\
- How deep: one file\n\
- Stop and ask: a second file\n\
- Done means: the gates\n\
- Must not change: format 1 and format 2\n\n";

    fn verdict(tag: &str, format: &str, between: &str) -> (Vec<String>, Vec<String>) {
        let dir = ledger(tag);
        std::fs::write(
            dir.join("0-core/zero/intents/open/901-t.md"),
            body(format, between),
        )
        .unwrap();
        let (_count, issues, notes) =
            super::status_is_not_the_folder_tests::with_home(&dir, super::validate_issues);
        let _ = std::fs::remove_dir_all(&dir);
        (issues, notes)
    }

    #[test]
    fn format_3_requires_limits_and_format_4_is_unknown() {
        let mut failures = Vec::new();

        let (issues, _) = verdict("nolimits", "3", "");
        if !issues.iter().any(|i| i.contains("## Limits")) {
            failures.push(format!(
                "format 3 with no ## Limits was not an issue: {issues:?}"
            ));
        }

        let (issues, _) = verdict("full", "3", FULL);
        if !issues.is_empty() {
            failures.push(format!(
                "format 3 with the five labels was not clean: {issues:?}"
            ));
        }

        let partial = "\
## Limits\n\
- In scope: the check\n\
- Out of scope: the rest\n\
- How deep: one file\n\
- Done means: the gates\n\n";
        let (issues, _) = verdict("partial", "3", partial);
        if !issues.iter().any(|i| i.contains("Stop and ask")) {
            failures.push(format!(
                "a missing Stop and ask label was not named: {issues:?}"
            ));
        }
        if issues.iter().any(|i| {
            i.contains("In scope")
                || i.contains("Out of scope")
                || i.contains("How deep")
                || i.contains("Done means")
        }) {
            failures.push(format!("a filled label was named missing: {issues:?}"));
        }

        let empty_stop = "\
## Limits\n\
- In scope: the check\n\
- Out of scope: the rest\n\
- How deep: one file\n\
- Stop and ask:\n\
- Done means: the gates\n\n";
        let (issues, _) = verdict("empty", "3", empty_stop);
        if !issues.iter().any(|i| i.contains("Stop and ask")) {
            failures.push(format!(
                "Stop and ask with no text after the colon was not named: {issues:?}"
            ));
        }

        let (issues, notes) = verdict("v2", "2", "");
        if !issues.is_empty() {
            failures.push(format!("format 2 with no Limits was not clean: {issues:?}"));
        }
        if notes.iter().any(|n| n.contains("Limits")) {
            failures.push(format!("format 2 noted Limits: {notes:?}"));
        }

        let (issues, _) = verdict("v4", "4", FULL);
        if !issues.iter().any(|i| i.contains("unknown format 4")) {
            failures.push(format!(
                "format 4 was not an unknown-format issue: {issues:?}"
            ));
        }

        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}

#[cfg(test)]
mod add_and_note_tests {
    use super::{add_with, note};
    use crate::domains::intent::trace::seal_digest;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "int308-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn four_flags_and_no_terminal_write_status_and_tags() {
        let base = scratch("add");
        let path = add_with(&base, "open", "A flagged intent", "planned", "ledger, git")
            .expect("the four flags write a file");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\nstatus: planned\n"), "{text}");
        assert!(text.contains("tags: [ledger, git]"), "{text}");
        assert!(text.contains("title: \"A flagged intent\""));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_bad_status_writes_nothing() {
        let base = scratch("bad");
        let err = add_with(&base, "open", "Nope", "banana", "ledger").unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("unknown status"),
            "a bad flag names the status: {msg}"
        );
        let n = std::fs::read_dir(base.join("open"))
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(n, 0, "a bad flag writes nothing");
        let _ = std::fs::remove_dir_all(&base);
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo(name: &str) -> std::path::PathBuf {
        let dir = scratch(name);
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.email", "t@example.com"]);
        git(&dir, &["config", "user.name", "Test"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
        dir
    }

    #[test]
    fn the_stored_note_hashes_to_the_printed_seal() {
        let dir = repo("note");
        let plan = dir.join("plan.txt");
        let bytes = b"line one  \nline two\n";
        std::fs::write(&plan, bytes).unwrap();
        let seal = note(&dir, &plan, None).expect("note stored");
        assert_eq!(seal, seal_digest(bytes));
        let shown = crate::git_env::git()
            .args([
                "-C",
                dir.to_str().unwrap(),
                "notes",
                "--ref=seals",
                "show",
                "HEAD",
            ])
            .output()
            .unwrap();
        assert!(
            shown.status.success(),
            "{}",
            String::from_utf8_lossy(&shown.stderr)
        );
        assert_eq!(shown.stdout, bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_plan_or_commit_is_refused() {
        let dir = repo("miss");
        let missing = dir.join("no-such-plan.txt");
        let err = note(&dir, &missing, None).unwrap_err();
        assert!(err.to_string().contains("plan"), "{err}");
        let plan = dir.join("plan.txt");
        std::fs::write(&plan, b"plan\n").unwrap();
        let err = note(
            &dir,
            &plan,
            Some("deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("commit"), "{err}");
        let listed = crate::git_env::git()
            .args(["-C", dir.to_str().unwrap(), "notes", "--ref=seals", "list"])
            .output()
            .unwrap();
        assert!(listed.stdout.is_empty(), "a refusal stores nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod read_open_tests {
    use super::read_open;

    #[test]
    fn read_open_attaches_the_gate_reader() {
        let dir = std::env::temp_dir().join(format!(
            "read-open-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let open = dir.join("0-core/zero/intents/open");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::write(
            open.join("010-one.md"),
            "---\nid: 10\ntitle: \"One\"\nstatus: in-progress\ndate: 2026-11-15\n---\n\n## Success Criteria\n- [x] G1 shown\n      evidence: done\n- [ ] G2 open\n",
        )
        .unwrap();
        let _guard = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var("HOME").ok();
        unsafe { std::env::set_var("HOME", &dir) };
        let rows = read_open();
        match prev {
            Some(h) => unsafe { std::env::set_var("HOME", h) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].gates.gates.len(), 2, "read_gates is attached");
    }
}

#[cfg(test)]
mod int320_close_tests {
    use super::{close_file, close_file_with, completion_commit_message, CloseOutcome};
    use std::path::Path;
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "int320-close-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(repo: &Path, args: &[&str]) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo(name: &str) -> std::path::PathBuf {
        let dir = scratch(name);
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "t@example.com"]);
        git(&dir, &["config", "user.name", "test"]);
        dir
    }

    fn write_intent(repo: &Path) -> String {
        let rel = "zero/intents/open/318-one.md".to_string();
        let path = repo.join(&rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "---\nid: 318\ntitle: \"One\"\nstatus: in-progress\ndate: 2026-11-17\n---\n\n",
        )
        .unwrap();
        rel
    }

    #[test]
    fn a_committed_open_file_is_removed_and_closed_tsv_is_staged() {
        let repo = repo("staged");
        let rel = write_intent(&repo);
        git(&repo, &["add", &rel]);
        git(&repo, &["commit", "-q", "-m", "add 318"]);
        let head = String::from_utf8(
            crate::git_env::git()
                .args(["-C", repo.to_str().unwrap(), "rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let head = head.trim().to_string();
        let outcome = close_file(&repo, &rel, "318", "complete", "One", "2026-11-18", None);
        let file = repo.join(&rel);
        match outcome {
            CloseOutcome::Staged {
                last_commit,
                rel_path,
            } => {
                assert_eq!(last_commit, head);
                assert_eq!(rel_path, rel);
                assert!(!file.exists(), "the intent file is removed");
                let staged = crate::git_env::git()
                    .args([
                        "-C",
                        repo.to_str().unwrap(),
                        "diff",
                        "--cached",
                        "--name-status",
                    ])
                    .output()
                    .unwrap();
                let text = String::from_utf8_lossy(&staged.stdout).to_string();
                assert!(
                    text.lines().any(|l| l.starts_with("D") && l.contains(&rel)),
                    "the file is staged for deletion: {text}"
                );
                assert!(
                    text.contains("zero/intents/closed.tsv"),
                    "closed.tsv is staged: {text}"
                );
                let tsv = std::fs::read_to_string(repo.join("zero/intents/closed.tsv")).unwrap();
                assert!(tsv.starts_with("id\t"), "{tsv}");
                assert!(
                    tsv.contains(&format!("318\tcomplete\t2026-11-18\t{head}\tOne")),
                    "{tsv}"
                );
            }
            CloseOutcome::Undetermined { reason } => {
                panic!("expected the file staged for deletion, got UNDETERMINED: {reason}")
            }
        }
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn an_untracked_file_is_undetermined_and_stays() {
        let repo = repo("untracked");
        let rel = write_intent(&repo);
        let outcome = close_file(&repo, &rel, "318", "complete", "One", "2026-11-18", None);
        let file = repo.join(&rel);
        match outcome {
            CloseOutcome::Undetermined { reason } => {
                assert!(
                    reason.contains("untracked"),
                    "the reason must say the file is untracked: {reason}"
                );
            }
            CloseOutcome::Staged { .. } => panic!("an untracked file must not be removed"),
        }
        assert!(file.exists(), "the file stays");
        assert!(
            !repo.join("zero/intents/closed.tsv").exists(),
            "nothing was written"
        );
        let staged = crate::git_env::git()
            .args([
                "-C",
                repo.to_str().unwrap(),
                "diff",
                "--cached",
                "--name-only",
            ])
            .output()
            .unwrap();
        assert!(
            staged.stdout.is_empty(),
            "nothing is staged: {}",
            String::from_utf8_lossy(&staged.stdout)
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn a_non_repo_directory_is_undetermined_and_the_file_stays() {
        let dir = scratch("norepo");
        let rel = write_intent(&dir);
        let outcome = close_file(&dir, &rel, "318", "complete", "One", "2026-11-18", None);
        match outcome {
            CloseOutcome::Undetermined { reason } => {
                assert!(
                    reason.contains("not a git"),
                    "the reason must say this is not a git repository: {reason}"
                );
            }
            CloseOutcome::Staged { .. } => panic!("a non-repo directory must not remove the file"),
        }
        assert!(dir.join(&rel).exists(), "the file stays");
        assert!(!dir.join("zero/intents/closed.tsv").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_missing_is_undetermined_and_the_file_stays() {
        let repo = repo("nogit");
        let rel = write_intent(&repo);
        git(&repo, &["add", &rel]);
        git(&repo, &["commit", "-q", "-m", "add 318"]);
        let outcome = close_file_with(
            "/nonexistent/git-binary",
            &repo,
            &rel,
            "318",
            "complete",
            "One",
            "2026-11-18",
            None,
        );
        match outcome {
            CloseOutcome::Undetermined { reason } => {
                assert!(
                    reason.contains("could not run"),
                    "a missing git is reported: {reason}"
                );
            }
            CloseOutcome::Staged { .. } => panic!("a missing git must not remove the file"),
        }
        assert!(repo.join(&rel).exists(), "the file stays");
        assert!(!repo.join("zero/intents/closed.tsv").exists());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn the_suggested_commit_message_says_the_file_was_removed() {
        let msg = completion_commit_message(
            "320",
            &["core 5.2.0".to_string()],
            Some("zero/intents/open/320-x.md"),
        );
        assert!(
            msg.contains("removed"),
            "the suggested commit message must say the file was removed: {msg}"
        );
        assert!(msg.contains("zero/intents/open/320-x.md"), "{msg}");
    }

    #[test]
    fn close_file_runs_only_after_the_gate_check_and_write_versions() {
        let src = include_str!("mod.rs");
        let start = src.find("pub fn complete_intent").expect("complete_intent");
        let body = &src[start..];
        let end = body[1..]
            .find("\npub fn ")
            .map(|i| i + 1)
            .unwrap_or(body.len());
        let body = &body[..end];
        assert!(
            body.contains("check_completion"),
            "the gate check is in complete_intent"
        );
        assert!(
            body.contains("write_versions"),
            "write_versions is in complete_intent"
        );
        let gate = body.find("check_completion").unwrap();
        let versions = body.find("write_versions").unwrap();
        let close = body
            .find("close_file(")
            .expect("complete_intent never calls close_file");
        assert!(
            gate < versions,
            "the gate check must come before write_versions"
        );
        assert!(
            versions < close,
            "close_file must run only after write_versions succeeded"
        );
    }
}

#[cfg(test)]
mod cancel_closes_like_complete_tests {
    use super::{cancel_intent, close_file};
    use std::path::Path;
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "int321-cancel-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(repo: &Path, args: &[&str]) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo(name: &str) -> std::path::PathBuf {
        let dir = scratch(name);
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "t@example.com"]);
        git(&dir, &["config", "user.name", "test"]);
        dir
    }

    fn write_open(repo: &Path, name: &str, id: &str, title: &str) -> std::path::PathBuf {
        let path = repo.join(format!("zero/intents/open/{name}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "---\nid: {id}\ntitle: \"{title}\"\nstatus: planned\ndate: 2026-11-19\n---\n\n"
            ),
        )
        .unwrap();
        path
    }

    fn ctx(repo: &Path) -> crate::app::context::AppContext {
        crate::app::context::AppContext {
            runtime: crate::runtime::Runtime {
                root: repo.to_path_buf(),
                logs: repo.join("logs"),
                cache: repo.join("cache"),
                snapshots: repo.join("snapshots"),
                locks: repo.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: repo.display().to_string(),
            core_root: repo.display().to_string(),
            source_root: repo.join("zero").display().to_string(),
        }
    }

    fn with_scratch_state<T>(repo: &Path, f: impl FnOnce() -> T) -> T {
        let _guard = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_state = std::env::var("ZERO_STATE_DIR").ok();
        let prev_xdg = std::env::var("XDG_STATE_HOME").ok();
        let state = repo.join("state");
        std::fs::create_dir_all(&state).unwrap();
        unsafe {
            std::env::set_var("ZERO_STATE_DIR", &state);
            std::env::set_var("XDG_STATE_HOME", &state);
        }
        let out = f();
        match prev_state {
            Some(v) => unsafe { std::env::set_var("ZERO_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("ZERO_STATE_DIR") },
        }
        match prev_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_STATE_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_STATE_HOME") },
        }
        out
    }

    fn head(repo: &Path) -> String {
        let out = crate::git_env::git()
            .args(["-C", repo.to_str().unwrap(), "rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn cancel_body() -> &'static str {
        let src = include_str!("mod.rs");
        let start = src.find("pub fn cancel_intent").expect("cancel_intent");
        let body = &src[start..];
        let end = body[1..]
            .find("\npub fn ")
            .map(|i| i + 1)
            .unwrap_or(body.len());
        &body[..end]
    }

    #[test]
    fn cancel_writes_a_cancelled_row_and_stages_the_removal() {
        let repo = repo("staged");
        let path = write_open(&repo, "181-one.md", "181", "One");
        let rel = "zero/intents/open/181-one.md";
        git(&repo, &["add", rel]);
        git(&repo, &["commit", "-q", "-m", "add 181"]);
        let sha = head(&repo);
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        with_scratch_state(&repo, || {
            cancel_intent(&ctx(&repo), "181", "the inquire wizard").expect("cancel");
        });
        let tsv = std::fs::read_to_string(repo.join("zero/intents/closed.tsv")).unwrap_or_default();
        assert!(
            tsv.contains(&format!("181\tcancelled\t{today}\t{sha}\tOne")),
            "cancel must write a cancelled closed.tsv row with the last commit, same as complete. got: {tsv:?}"
        );
        assert!(
            !path.exists(),
            "cancel must remove the open file, same as complete"
        );
        let staged = crate::git_env::git()
            .args([
                "-C",
                repo.to_str().unwrap(),
                "diff",
                "--cached",
                "--name-status",
            ])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&staged.stdout).to_string();
        assert!(
            text.lines().any(|l| l.starts_with('D') && l.contains(rel)),
            "the removal is staged: {text}"
        );
        assert!(
            text.contains("zero/intents/closed.tsv"),
            "closed.tsv is staged: {text}"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn cancel_of_an_untracked_file_is_undetermined() {
        let repo = repo("untracked");
        let path = write_open(&repo, "187-one.md", "187", "One");
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        with_scratch_state(&repo, || {
            cancel_intent(&ctx(&repo), "187", "not a felt need").expect("cancel");
        });
        assert!(
            path.exists(),
            "when the last commit is unknown the file stays"
        );
        assert!(
            !repo.join("zero/intents/closed.tsv").exists(),
            "an unknown last commit writes no closed.tsv row"
        );
        let staged = crate::git_env::git()
            .args([
                "-C",
                repo.to_str().unwrap(),
                "diff",
                "--cached",
                "--name-only",
            ])
            .output()
            .unwrap();
        assert!(
            staged.stdout.is_empty(),
            "nothing is staged: {}",
            String::from_utf8_lossy(&staged.stdout)
        );
        let body = cancel_body();
        assert!(
            body.contains("close_file("),
            "cancel must reuse close_file, the same helper cicomplete uses"
        );
        assert!(
            body.contains("UNDETERMINED"),
            "cancel must report UNDETERMINED when the last commit is unknown, same as cicomplete"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn cancel_writes_the_reason_as_the_sixth_field() {
        let repo = repo("reason");
        let _path = write_open(&repo, "181-one.md", "181", "One");
        let rel = "zero/intents/open/181-one.md";
        git(&repo, &["add", rel]);
        git(&repo, &["commit", "-q", "-m", "add 181"]);
        let sha = head(&repo);
        with_scratch_state(&repo, || {
            cancel_intent(&ctx(&repo), "181", "kept\treason\nmore").expect("cancel");
        });
        let tsv = std::fs::read_to_string(repo.join("zero/intents/closed.tsv")).unwrap_or_default();
        let row = tsv
            .lines()
            .find(|line| line.starts_with("181\t"))
            .unwrap_or_else(|| panic!("cancel must write a row for 181: {tsv:?}"))
            .to_string();
        let fields: Vec<&str> = row.split('\t').collect();
        assert_eq!(fields.len(), 6, "the reason is the sixth field: {row:?}");
        assert_eq!(fields[0], "181");
        assert_eq!(fields[1], "cancelled");
        assert_eq!(fields[3], sha);
        assert_eq!(fields[4], "One");
        assert_eq!(
            fields[5], "kept reason more",
            "tabs and newlines in a reason become spaces: {row:?}"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn a_complete_row_stays_five_fields() {
        let repo = repo("complete");
        let rel = "zero/intents/open/320-one.md";
        let path = repo.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "---\nid: 320\ntitle: \"One\"\nstatus: in-progress\ndate: 2026-11-19\n---\n\n",
        )
        .unwrap();
        git(&repo, &["add", rel]);
        git(&repo, &["commit", "-q", "-m", "add 320"]);
        let sha = head(&repo);
        let outcome = close_file(&repo, rel, "320", "complete", "One", "2026-11-19", None);
        match outcome {
            super::CloseOutcome::Staged { .. } => {}
            super::CloseOutcome::Undetermined { reason } => {
                panic!("a committed file must close: {reason}")
            }
        }
        let tsv = std::fs::read_to_string(repo.join("zero/intents/closed.tsv")).unwrap();
        let row = tsv
            .lines()
            .find(|line| line.starts_with("320\t"))
            .unwrap_or_else(|| panic!("cicomplete must write a row: {tsv}"))
            .to_string();
        let fields: Vec<&str> = row.split('\t').collect();
        assert_eq!(
            fields,
            vec!["320", "complete", "2026-11-19", sha.as_str(), "One"],
            "a complete row stays five fields, byte for byte: {row:?}"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn show_prints_the_reason() {
        let src = include_str!("mod.rs");
        let start = src.find("fn show_closed").expect("show_closed");
        let body = &src[start..];
        let end = body[1..]
            .find("\npub fn ")
            .map(|i| i + 1)
            .unwrap_or(body.len());
        let body = &body[..end];
        assert!(
            body.contains("Reason:"),
            "show must print Reason: for a closed row that has one"
        );
    }
}

/// INT-359. Park is a stub, so these fail on the assertion and do not error.
#[cfg(test)]
mod int359_park_tests {
    use super::{park_commit_message, park_intent, set_frontmatter_status};
    use std::path::Path;
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "int359-park-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(repo: &Path, args: &[&str]) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo(name: &str) -> std::path::PathBuf {
        let dir = scratch(name);
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "t@example.com"]);
        git(&dir, &["config", "user.name", "test"]);
        dir
    }

    fn write_open(repo: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = repo.join(format!("zero/intents/open/{name}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        path
    }

    fn intent_text(id: &str, status: &str, extra: &str) -> String {
        format!("---\nid: {id}\ntitle: \"Park\"\nstatus: {status}\ndate: 2026-11-27\n---\n\n{extra}")
    }

    fn ctx(repo: &Path) -> crate::app::context::AppContext {
        crate::app::context::AppContext {
            runtime: crate::runtime::Runtime {
                root: repo.to_path_buf(),
                logs: repo.join("logs"),
                cache: repo.join("cache"),
                snapshots: repo.join("snapshots"),
                locks: repo.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: repo.display().to_string(),
            core_root: repo.display().to_string(),
            source_root: repo.join("zero").display().to_string(),
        }
    }

    fn with_scratch_state<T>(repo: &Path, f: impl FnOnce() -> T) -> T {
        let _guard = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_state = std::env::var("ZERO_STATE_DIR").ok();
        let prev_xdg = std::env::var("XDG_STATE_HOME").ok();
        let state = repo.join("state");
        std::fs::create_dir_all(&state).unwrap();
        unsafe {
            std::env::set_var("ZERO_STATE_DIR", &state);
            std::env::set_var("XDG_STATE_HOME", &state);
        }
        let out = f();
        match prev_state {
            Some(v) => unsafe { std::env::set_var("ZERO_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("ZERO_STATE_DIR") },
        }
        match prev_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_STATE_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_STATE_HOME") },
        }
        out
    }

    fn head(repo: &Path) -> String {
        let out = crate::git_env::git()
            .args(["-C", repo.to_str().unwrap(), "rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn focus_path(repo: &Path) -> std::path::PathBuf {
        repo.join("state/0-core/intent/focus.toml")
    }

    fn write_focus(repo: &Path, id: &str) {
        let path = focus_path(repo);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "id = \"{id}\"\ntitle = \"Park\"\nstarted = \"2026-11-27T00:00:00\"\nworkflow = \"standard\"\n"
            ),
        )
        .unwrap();
    }

    fn status_is_planned(text: &str) -> bool {
        text.split("---")
            .nth(1)
            .unwrap_or("")
            .lines()
            .any(|line| line.trim() == "status: planned")
    }

    #[test]
    fn int359_park_rewrites_only_the_status_line() {
        let repo = repo("rewrite");
        let name = "312-park.md";
        let src = intent_text(
            "312",
            "in-progress",
            "A body quote of status: planned stays.\n\n## Gate Check\ndeferred: kept\n",
        );
        let path = write_open(&repo, name, &src);
        let report = with_scratch_state(&repo, || {
            park_intent(&ctx(&repo), "312", "taking a break").expect("park")
        });
        let after = std::fs::read_to_string(&path).unwrap();
        let expected = set_frontmatter_status(&src, &["in-progress"], "planned");
        let _ = std::fs::remove_dir_all(&repo);
        assert_eq!(after, expected, "park must change only the status line");
        assert!(
            after.contains("status: planned stays."),
            "the body quote was rewritten"
        );
        assert!(
            after.contains("## Gate Check\ndeferred: kept"),
            "the gate block was rewritten"
        );
        assert_eq!(report.rel_path, format!("zero/intents/open/{name}"));
    }

    #[test]
    fn int359_park_refuses_an_id_not_open() {
        let missing = repo("missing");
        let missing_err = with_scratch_state(&missing, || park_intent(&ctx(&missing), "312", "x"));
        let _ = std::fs::remove_dir_all(&missing);
        assert!(
            missing_err.is_err(),
            "an id with no open file must be refused, got {missing_err:?}"
        );
        assert!(
            missing_err.unwrap_err().to_string().contains("not found"),
            "the refusal must say the active intent was not found"
        );

        let repo = repo("decisions");
        let path = repo.join("zero/intents/decisions/312-decided.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let body = intent_text("312", "in-progress", "kept\n");
        std::fs::write(&path, &body).unwrap();
        let before = std::fs::read(&path).unwrap();
        let err = with_scratch_state(&repo, || park_intent(&ctx(&repo), "312", "x"));
        let after = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&repo);
        assert!(
            err.is_err(),
            "a file only in decisions/ must be refused, got {err:?}"
        );
        assert_eq!(after, before, "the decisions file was written");
    }

    #[test]
    fn int359_park_refuses_already_planned_and_any_other_status() {
        let repo = repo("status");
        let planned = write_open(
            &repo,
            "312-planned.md",
            &intent_text("312", "planned", "stay\n"),
        );
        let deferred = write_open(
            &repo,
            "313-deferred.md",
            &intent_text("313", "deferred", "stay\n"),
        );
        let planned_before = std::fs::read(&planned).unwrap();
        let deferred_before = std::fs::read(&deferred).unwrap();
        let planned_err = with_scratch_state(&repo, || park_intent(&ctx(&repo), "312", "x"));
        let deferred_err = with_scratch_state(&repo, || park_intent(&ctx(&repo), "313", "x"));
        let planned_after = std::fs::read(&planned).unwrap();
        let deferred_after = std::fs::read(&deferred).unwrap();
        let _ = std::fs::remove_dir_all(&repo);
        let planned_text = planned_err
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        let deferred_text = deferred_err
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            planned_text.contains("planned"),
            "a planned file must be refused and name planned, got {planned_err:?}"
        );
        assert!(
            deferred_text.contains("deferred"),
            "a deferred file must be refused and name deferred, got {deferred_err:?}"
        );
        assert_eq!(planned_after, planned_before, "the planned file was written");
        assert_eq!(
            deferred_after, deferred_before,
            "the deferred file was written"
        );
    }

    #[test]
    fn int359_park_refuses_an_empty_reason() {
        let repo = repo("reason");
        let path = write_open(
            &repo,
            "312-park.md",
            &intent_text("312", "in-progress", "stay\n"),
        );
        let before = std::fs::read(&path).unwrap();
        let empty = with_scratch_state(&repo, || park_intent(&ctx(&repo), "312", ""));
        let spaces = with_scratch_state(&repo, || park_intent(&ctx(&repo), "312", "   "));
        let after = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&repo);
        for (label, err) in [("empty", empty), ("spaces", spaces)] {
            let text = err.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
            assert!(
                text.contains("non-empty --reason"),
                "{label} reason must name a non-empty --reason, got {err:?}"
            );
        }
        assert_eq!(after, before, "an empty reason wrote the file");
    }

    #[test]
    fn int359_park_clears_focus_when_focused_and_leaves_other_focus() {
        {
        let repo = repo("focus-self");
        let path = write_open(
            &repo,
            "312-park.md",
            &intent_text("312", "in-progress", "stay\n"),
        );
        let report = with_scratch_state(&repo, || {
            write_focus(&repo, "312");
            park_intent(&ctx(&repo), "312", "taking a break").expect("park")
        });
        let text = std::fs::read_to_string(&path).unwrap();
        let gone = !focus_path(&repo).exists();
        let _ = std::fs::remove_dir_all(&repo);
        assert!(report.cleared_focus, "parking the focused intent must clear focus");
        assert!(gone, "focus.toml for this id must be removed");
        assert!(status_is_planned(&text), "status is not planned:\n{text}");
        }

        let repo = repo("focus-other");
        let path = write_open(
            &repo,
            "312-park.md",
            &intent_text("312", "in-progress", "stay\n"),
        );
        let report = with_scratch_state(&repo, || {
            write_focus(&repo, "999");
            let focus_before = std::fs::read(focus_path(&repo)).unwrap();
            let report = park_intent(&ctx(&repo), "312", "taking a break").expect("park");
            let focus_after = std::fs::read(focus_path(&repo)).unwrap();
            assert_eq!(focus_after, focus_before, "another id's focus was changed");
            report
        });
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&repo);
        assert!(
            !report.cleared_focus,
            "a focus on another id must be left alone"
        );
        assert!(status_is_planned(&text), "status is not planned:\n{text}");
    }

    #[test]
    fn int359_park_does_not_commit_or_stage_and_suggests_a_message() {
        let repo = repo("nocommit");
        let name = "312-park.md";
        let rel = format!("zero/intents/open/{name}");
        let src = intent_text("312", "in-progress", "stay\n");
        write_open(&repo, name, &src);
        git(&repo, &["add", &rel]);
        git(&repo, &["commit", "-q", "-m", "add 312"]);
        let before = head(&repo);
        let report = with_scratch_state(&repo, || {
            park_intent(&ctx(&repo), "312", "taking a break").expect("park")
        });
        let after_head = head(&repo);
        let staged = crate::git_env::git()
            .args(["-C", repo.to_str().unwrap(), "diff", "--cached", "--name-only"])
            .output()
            .unwrap();
        let diff = crate::git_env::git()
            .args(["-C", repo.to_str().unwrap(), "diff", "-U0", "--", &rel])
            .output()
            .unwrap();
        let diff_text = String::from_utf8(diff.stdout).unwrap();
        let changed: Vec<&str> = diff_text
            .lines()
            .filter(|line| {
                (line.starts_with('+') || line.starts_with('-'))
                    && !line.starts_with("+++")
                    && !line.starts_with("---")
            })
            .collect();
        let still_open = repo.join(&rel).is_file();
        let tsv = repo.join("zero/intents/closed.tsv").exists();
        let _ = std::fs::remove_dir_all(&repo);
        assert_eq!(after_head, before, "park committed");
        assert!(
            staged.stdout.is_empty(),
            "park staged {}",
            String::from_utf8_lossy(&staged.stdout)
        );
        assert!(!tsv, "park wrote closed.tsv");
        assert!(still_open, "park moved the file out of open/");
        assert_eq!(
            changed,
            vec!["-status: in-progress", "+status: planned"],
            "only the status line should be dirty: {diff_text}"
        );
        assert_eq!(
            report.suggested_commit,
            park_commit_message("312", "taking a break")
        );
    }
}

/// INT-330. `--json` returns before any of the text banner is printed, so the
/// text path stays the lines it already printed.
#[cfg(test)]
mod list_json_does_not_touch_the_text_path {
    #[test]
    fn json_returns_before_the_text_banner() {
        let src = include_str!("mod.rs");
        let start = src.find("pub fn list(").expect("list");
        let body = &src[start..];
        let end = body[1..]
            .find("\npub fn ")
            .map(|i| i + 1)
            .unwrap_or(body.len());
        let body = &body[..end];
        let json_return = body.find("return Ok(())").expect("json return");
        let banner = body.find("Intent Ledger").expect("text banner");
        assert!(
            json_return < banner,
            "list --json must return before the text banner is printed"
        );
        assert!(
            body.contains("PLANNED (next up)"),
            "the planned heading is still the text path"
        );
        assert!(
            body.contains("Total:"),
            "the total line is still the text path"
        );
    }

    #[test]
    fn show_json_returns_before_the_text_banner() {
        let src = include_str!("mod.rs");
        let start = src.find("pub fn show(").expect("show");
        let body = &src[start..];
        let end = body[1..].find("\nfn ").map(|i| i + 1).unwrap_or(body.len());
        let body = &body[..end];
        let json_return = body.find("return show_json").expect("json return");
        let banner = body
            .find("Status:")
            .expect("show still prints the status line");
        assert!(json_return < banner, "{body}");
    }
}

/// INT-331 G1 and G2. A temp ledger, HOME held for the whole read.
#[cfg(test)]
mod int331_closed_deps_and_readonly_list {
    use super::{list, start, CANCELLED_DEP_NOTE};
    use crate::capabilities::Capability;
    use std::path::{Path, PathBuf};
    struct HoldEnv {
        slots: Vec<(&'static str, Option<String>)>,
    }

    impl HoldEnv {
        fn isolate(home: &Path) -> Self {
            let keys = ["HOME", "ZERO_STATE_DIR", "ZERO_STATE_DB", "XDG_STATE_HOME"];
            let slots = keys
                .into_iter()
                .map(|key| (key, std::env::var(key).ok()))
                .collect();
            let state = home.join("state");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::create_dir_all(home.join("xdg")).unwrap();
            unsafe {
                std::env::set_var("HOME", home);
                std::env::set_var("ZERO_STATE_DIR", &state);
                std::env::set_var("ZERO_STATE_DB", state.join("state.db"));
                std::env::set_var("XDG_STATE_HOME", home.join("xdg"));
            }
            Self { slots }
        }
    }

    impl Drop for HoldEnv {
        fn drop(&mut self) {
            for (key, prev) in &self.slots {
                unsafe {
                    match prev {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("int331-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("0-core/zero/intents/open")).unwrap();
        dir
    }

    fn git(repo: &Path, args: &[&str]) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.email=int331@example.com",
                "-c",
                "user.name=int331",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "safe.directory=*",
            ])
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{args:?}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn planned(id: &str, title: &str, dep: Option<&str>) -> String {
        let depends = match dep {
            Some(dep) => format!("depends_on: [{dep}]\n"),
            None => String::new(),
        };
        format!("---\nid: {id}\ntitle: \"{title}\"\nstatus: planned\ndate: 2026-11-24\n{depends}---\n\n")
    }

    fn ctx_at(
        root: &Path,
        caps: crate::capabilities::CapabilityContext,
    ) -> crate::app::context::AppContext {
        crate::app::context::AppContext {
            runtime: crate::runtime::Runtime {
                root: root.to_path_buf(),
                logs: root.join("logs"),
                cache: root.join("cache"),
                snapshots: root.join("snapshots"),
                locks: root.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: caps,
            home: root.display().to_string(),
            core_root: root.join("0-core").display().to_string(),
            source_root: root.join("0-core/zero").display().to_string(),
        }
    }

    /// INT-331 G1. closed.tsv complete is Satisfied, cancelled is Questionable
    /// with the existing note, an unknown id stays Missing, and a complete id
    /// that exists only in completed_ids() is Satisfied. start does not call
    /// a finished dependency "names no intent".
    #[test]
    fn closed_dependency_states_and_start_notes() {
        let home = scratch("deps");
        let repo = home.join("0-core");
        let intents = repo.join("zero/intents");
        let open = intents.join("open");
        let archived = intents.join("complete");
        std::fs::create_dir_all(&archived).unwrap();
        std::fs::write(
            archived.join("405-archived.md"),
            "---\nid: 405\ntitle: \"Archived\"\nstatus: complete\ndate: 2026-11-01\n---\n\n",
        )
        .unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["add", "zero/intents/complete/405-archived.md"]);
        git(&repo, &["commit", "-q", "-m", "archive 405"]);
        std::fs::remove_file(archived.join("405-archived.md")).unwrap();
        git(&repo, &["add", "-u"]);
        git(&repo, &["commit", "-q", "-m", "drop 405"]);
        std::fs::write(
            open.join("400-needs-done.md"),
            planned("400", "Needs done", Some("401")),
        )
        .unwrap();
        std::fs::write(
            open.join("403-needs-stopped.md"),
            planned("403", "Needs stopped", Some("402")),
        )
        .unwrap();
        let tsv = "\
id\tstatus\tclosed\tlast_commit\ttitle
401\tcomplete\t2026-11-01\tabc401\tDone dep
402\tcancelled\t2026-11-02\tdef402\tStopped dep
";
        std::fs::write(intents.join("closed.tsv"), tsv).unwrap();
        let names: Vec<String> = std::fs::read_dir(&open)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names
                .iter()
                .all(|name| !name.starts_with("401") && !name.starts_with("402")),
            "the closed ids are not files in open/: {names:?}"
        );
        assert!(
            !archived.join("405-archived.md").exists(),
            "405 lives in git, not on disk"
        );

        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        let ctx = ctx_at(
            &home,
            crate::capabilities::CapabilityContext::unprivileged(),
        );
        let loaded = super::load_all(&ctx);
        assert!(
            loaded
                .iter()
                .any(|i| i.id == "400" && i.depends_on == ["401"]),
            "400 is open and depends on the closed complete id: {loaded:?}"
        );
        assert!(
            loaded
                .iter()
                .all(|i| i.id != "401" && i.id != "402" && i.id != "405"),
            "401, 402 and 405 are not open intents: {loaded:?}"
        );
        let completed = zero_core::ledger::completed_ids();
        assert!(
            completed.contains("405"),
            "fixture: 405 is present only via completed_ids(), got {completed:?}"
        );
        assert!(
            !completed.contains("402"),
            "a cancelled row is not a completed id: {completed:?}"
        );
        assert_eq!(
            super::dep_state(&loaded, "401"),
            super::DepState::Satisfied,
            "a complete row in closed.tsv satisfies"
        );
        assert_eq!(
            super::dep_state(&loaded, "402"),
            super::DepState::Questionable,
            "a cancelled row is questionable, not missing"
        );
        assert_eq!(
            super::dep_state(&loaded, "404"),
            super::DepState::Missing,
            "an id in neither open/ nor closed.tsv nor completed_ids stays missing"
        );
        assert_eq!(
            super::dep_state(&loaded, "405"),
            super::DepState::Satisfied,
            "a complete id present only in completed_ids() satisfies"
        );

        let (done_notes, done_unmet) = super::dependency_lines(&loaded, &["401".to_string()]);
        assert!(
            done_unmet.is_empty() && done_notes.is_empty(),
            "a finished dependency prints nothing: notes={done_notes:?} unmet={done_unmet:?}"
        );
        assert!(
            done_notes
                .iter()
                .all(|note| !note.contains("names no intent")),
            "start must not print names no intent for a complete row: {done_notes:?}"
        );
        let (stopped_notes, stopped_unmet) = super::dependency_lines(&loaded, &["402".to_string()]);
        assert!(stopped_unmet.is_empty(), "{stopped_unmet:?}");
        assert!(
            stopped_notes
                .iter()
                .any(|note| note.contains(CANCELLED_DEP_NOTE)),
            "a cancelled dependency keeps the existing note: {stopped_notes:?}"
        );
        assert!(
            stopped_notes
                .iter()
                .all(|note| !note.contains("names no intent")),
            "cancelled is not missing: {stopped_notes:?}"
        );
        let started = start(&ctx, "400");
        assert!(
            started.is_ok(),
            "start proceeds past a closed complete: {started:?}"
        );
        let body = std::fs::read_to_string(open.join("400-needs-done.md")).unwrap();
        assert!(
            body.contains("\nstatus: in-progress\n"),
            "start wrote the transition: {body}"
        );
        let started = start(&ctx, "403");
        assert!(
            started.is_ok(),
            "start proceeds past a cancelled dependency: {started:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// INT-331 G2. list and list --json succeed with only FilesystemReadHome.
    /// The text list still prints the ledger banner, the planned row and the total.
    #[test]
    fn list_and_list_json_need_only_read() {
        let home = scratch("list");
        let open = home.join("0-core/zero/intents/open");
        let path = open.join("7-listed.md");
        std::fs::write(&path, planned("7", "Listed", None)).unwrap();
        let before = std::fs::read(&path).unwrap();

        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        let caps =
            crate::capabilities::CapabilityContext::granting(&[Capability::FilesystemReadHome]);
        assert!(
            !caps.has(&Capability::FilesystemWriteHome),
            "the fixture grants read and not write"
        );
        let ctx = ctx_at(&home, caps);
        let text_result = list(&ctx, false, false, false, false, false, false);
        assert!(
            text_result.is_ok(),
            "list with only read must succeed, got {text_result:?}"
        );
        let json_result = list(&ctx, false, false, false, false, false, true);
        assert!(
            json_result.is_ok(),
            "list --json with only read must succeed, got {json_result:?}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "list and list --json do not write the ledger"
        );

        let src = include_str!("mod.rs");
        let start = src.find("pub fn list(").expect("list");
        let body = &src[start..];
        let end = body[1..].find("\nfn ").map(|i| i + 1).unwrap_or(body.len());
        let body = &body[..end];
        let json_at = body.find("if json").expect("json branch");
        let require = &body[..json_at];
        assert!(
            require.contains("FilesystemReadHome"),
            "list asks for read: {require}"
        );
        assert!(
            !require.contains("FilesystemWriteHome"),
            "list does not ask for write: {require}"
        );
        assert!(body.contains("Intent Ledger"), "{body}");
        assert!(body.contains("PLANNED (next up)"), "{body}");
        assert!(body.contains("Total:"), "{body}");
        let _ = std::fs::remove_dir_all(&home);
    }
}

/// INT-367 G1. The intent domain's readers give the status and id that
/// zero_core::ledger gives, for files `core intent validate` accepts.
#[cfg(test)]
mod int367_one_reader_tests {
    use std::path::{Path, PathBuf};

    /// (file name, content). Every one passes `core intent validate`.
    const CASES: &[(&str, &str)] = &[
        ("901-plain.md", "---\nid: 901\ntitle: \"t\"\ndate: 2026-11-28\nstatus: in-progress\n---\nbody\n"),
        ("902-quoted.md", "---\nid: 902\ntitle: \"t\"\ndate: 2026-11-28\nstatus: \"in-progress\"\n---\nbody\n"),
        ("903-quoted-planned.md", "---\nid: 903\ntitle: \"t\"\ndate: 2026-11-28\nstatus: \"planned\"\n---\nbody\n"),
        ("904-quoted-id.md", "---\nid: \"904\"\ntitle: \"t\"\ndate: 2026-11-28\nstatus: planned\n---\nbody\n"),
        ("905-indented.md", "---\nid: 905\ntitle: \"t\"\ndate: 2026-11-28\n  status: in-progress\n---\nbody\n"),
        ("906-no-space.md", "---\nid: 906\ntitle: \"t\"\ndate: 2026-11-28\nstatus:in-progress\n---\nbody\n"),
        ("907-two-lines.md", "---\nid: 907\ntitle: \"t\"\ndate: 2026-11-28\nstatus: planned\nstatus: in-progress\n---\nbody\n"),
        ("908-late.md", "---\nid: 908\ntitle: \"t\"\ndate: 2026-11-28\nn1: x\nn2: x\nn3: x\nn4: x\nn5: x\nn6: x\nn7: x\nn8: x\nn9: x\nn10: x\nn11: x\nn12: x\nn13: x\nn14: x\nn15: x\nn16: x\nn17: x\nn18: x\nstatus: in-progress\n---\nbody\n"),
        ("909-body-quote.md", "---\nid: 909\ntitle: \"t\"\ndate: 2026-11-28\nstatus: planned\n---\nstatus: in-progress\n"),
    ];

    /// A scratch intents directory with CASES in open/.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("int367-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("open")).unwrap();
        for (name, content) in CASES {
            std::fs::write(dir.join("open").join(name), content).unwrap();
        }
        dir
    }

    fn name_of(path: &Path) -> String {
        path.file_name().unwrap().to_string_lossy().to_string()
    }

    #[test]
    fn int367_parse_intent_reads_what_the_ledger_reads() {
        let dir = scratch("parse");
        let mut want = Vec::new();
        let mut got = Vec::new();
        for file in zero_core::ledger::load_from(&dir) {
            let name = name_of(&file.path);
            want.push(format!("{name} id={} status={}", file.id, file.status));
            match super::parse_intent(&file.path, &file.folder) {
                Some(i) => got.push(format!("{name} id={} status={}", i.id, i.status)),
                None => got.push(format!("{name} not read")),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        want.sort();
        got.sort();
        assert_eq!(want.len(), CASES.len());
        assert_eq!(got, want, "parse_intent and zero_core::ledger disagree");
    }

    #[test]
    fn int367_in_flight_files_are_the_ledgers_in_progress() {
        let dir = scratch("flight");
        let mut want: Vec<String> = zero_core::ledger::load_from(&dir)
            .into_iter()
            .filter(|file| file.status == "in-progress")
            .map(|file| name_of(&file.path))
            .collect();
        let mut got: Vec<String> = super::finder::in_progress_files(&dir)
            .iter()
            .map(|p| name_of(p))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        want.sort();
        got.sort();
        assert_eq!(
            want,
            vec![
                "901-plain.md",
                "902-quoted.md",
                "905-indented.md",
                "906-no-space.md",
                "908-late.md"
            ]
        );
        assert_eq!(
            got, want,
            "in_progress_files and zero_core::ledger disagree"
        );
    }

    /// INT-367 G2. A file whose frontmatter does not start at byte 0 has none, as
    /// `core intent validate` says ("Malformed frontmatter"): no reader takes a
    /// status from it, and a body line is never a status.
    #[test]
    fn int367_no_frontmatter_at_byte_0_is_no_status() {
        let dir = std::env::temp_dir().join(format!("int367-nofm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("open")).unwrap();
        let files = [
            (
                "911-blank-first.md",
                "\n---\nid: 911\ntitle: \"t\"\nstatus: in-progress\n---\nbody\n",
            ),
            (
                "912-no-fence.md",
                "id: 912\ntitle: \"t\"\nstatus: in-progress\n\nbody\n",
            ),
            (
                "913-body-only.md",
                "---\nid: 913\ntitle: \"t\"\n---\nstatus: in-progress\n",
            ),
        ];
        for (name, content) in files {
            std::fs::write(dir.join("open").join(name), content).unwrap();
        }
        let ledger: Vec<String> = zero_core::ledger::load_from(&dir)
            .into_iter()
            .map(|f| format!("{} [{}]", name_of(&f.path), f.status))
            .collect();
        let flight = super::finder::in_progress_files(&dir);
        let parsed: Vec<String> = files
            .iter()
            .filter_map(|(name, _)| super::parse_intent(&dir.join("open").join(name), "open"))
            .map(|i| format!("{} [{}]", i.id, i.status))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ledger.iter().all(|l| l.ends_with("[]")), "{ledger:?}");
        assert!(flight.is_empty(), "{flight:?}");
        // 913 has an id and a title and no status: the folder stands in, as before.
        assert_eq!(parsed, vec!["913 [open]".to_string()]);
    }
}

/// INT-379. The payload of the intent events is JSON.
#[cfg(test)]
mod int379_tests {
    use super::*;

    #[test]
    fn int379_intent_event_payload_is_json_with_the_id_as_a_string() {
        let v: serde_json::Value = serde_json::from_str(&intent_event_payload("379")).unwrap();
        assert_eq!(v["id"], "379");
        assert_eq!(intent_event_payload("379"), r#"{"id":"379"}"#);
    }

    #[test]
    fn int379_intent_event_payload_is_json_for_any_id_text() {
        let v: serde_json::Value = serde_json::from_str(&intent_event_payload("a\"b\\c")).unwrap();
        assert_eq!(v["id"], "a\"b\\c");
    }
}

/// INT-386. Start names each declared finding. Close refuses an unsolved one, and a
/// commit that names a finding with no Fixes: or Refs: trailer.
#[cfg(test)]
mod int386_findings_close_tests {
    use super::complete_intent;
    use super::validate_issues;
    use super::BumpFlags;
    use crate::app::context::AppContext;
    use std::path::{Path, PathBuf};
    struct HoldEnv {
        slots: Vec<(&'static str, Option<String>)>,
    }

    impl HoldEnv {
        fn isolate(home: &Path) -> Self {
            let keys = ["HOME", "ZERO_STATE_DIR", "ZERO_STATE_DB", "XDG_STATE_HOME"];
            let slots = keys
                .into_iter()
                .map(|key| (key, std::env::var(key).ok()))
                .collect();
            let state = home.join("state");
            std::fs::create_dir_all(&state).unwrap();
            unsafe {
                std::env::set_var("HOME", home);
                std::env::set_var("ZERO_STATE_DIR", &state);
                std::env::set_var("ZERO_STATE_DB", state.join("state.db"));
                std::env::set_var("XDG_STATE_HOME", home.join("xdg"));
            }
            Self { slots }
        }
    }

    impl Drop for HoldEnv {
        fn drop(&mut self) {
            for (key, prev) in &self.slots {
                unsafe {
                    match prev {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let home = std::env::temp_dir().join(format!("int386-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let repo = home.join("0-core");
        std::fs::create_dir_all(repo.join("zero/intents/open")).unwrap();
        std::fs::create_dir_all(repo.join("zero/intents/findings")).unwrap();
        std::fs::create_dir_all(repo.join(zero_core::paths::TOOLS_PARENT)).unwrap();
        std::fs::create_dir_all(repo.join(zero_core::paths::SHELL_PARENT)).unwrap();
        std::fs::create_dir_all(repo.join("zero/engine")).unwrap();
        std::fs::create_dir_all(repo.join("zero/registry")).unwrap();
        std::fs::write(
            repo.join("zero/engine/Cargo.toml"),
            "[package]\nname = \"core\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(
            repo.join("zero/registry/tools.toml"),
            "[[tool]]\nname = \"core\"\nversion = \"0.0.0\"\ncrate = \"core\"\n",
        )
        .unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "test"]);
        home
    }

    fn repo_of(home: &Path) -> PathBuf {
        home.join("0-core")
    }

    fn git(repo: &Path, args: &[&str]) {
        let out = crate::git_env::git()
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn ctx(home: &Path) -> AppContext {
        let repo = repo_of(home);
        AppContext {
            runtime: crate::runtime::Runtime {
                root: repo.clone(),
                logs: repo.join("logs"),
                cache: repo.join("cache"),
                snapshots: repo.join("snapshots"),
                locks: repo.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: home.display().to_string(),
            core_root: repo.display().to_string(),
            source_root: repo.join("zero").display().to_string(),
        }
    }

    fn write_intent(repo: &Path, name: &str, body: &str) {
        let path = repo.join("zero/intents/open").join(name);
        std::fs::write(&path, body).unwrap();
    }

    fn write_finding(repo: &Path, id: &str, severity: &str, what: &str) {
        let body = format!(
            "---\nid: {id}\nwhat: {what}\nat: a.rs:1\nfound_by: INT-386\nfound_on: 2026-12-04\nclosed_without_fix: no\nseverity: {severity}\n---\n"
        );
        std::fs::write(repo.join(format!("zero/intents/findings/{id}.md")), body).unwrap();
    }

    fn limits() -> &'static str {
        "\
## Limits
- In scope: the header
- Out of scope: the cases
- How deep: one change
- Stop and ask: a new law
- Done means: the close knows the finding
"
    }

    fn gates() -> &'static str {
        "\
## Success Criteria
- [x] G1 the work
      evidence: shown
"
    }

    fn commit_intent(repo: &Path, rel: &str, message: &str) {
        git(repo, &["add", rel]);
        git(repo, &["commit", "-q", "-m", message]);
    }

    #[test]
    fn int386_format3_names_a_fixes_value_that_is_not_an_id() {
        let home = scratch("validate");
        let repo = repo_of(&home);
        write_intent(
            &repo,
            "901-fixes.md",
            "---\nid: 901\ntitle: \"Fixes line\"\nstatus: planned\ndate: 2026-12-01\nformat: 3\nfixes: [F-0001, nope]\n---\n\n",
        );
        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        let (_count, issues, _notes) = validate_issues();
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            issues.iter().any(|i| i.contains("901") && i.contains("nope")),
            "a fixes value that is not F- and four digits is a validate issue naming the intent and the value: {issues:?}"
        );
        assert!(
            !issues
                .iter()
                .any(|i| i.contains("F-0001") && i.contains("not")),
            "F-0001 is a real id and must not be the issue: {issues:?}"
        );
    }

    #[test]
    fn int386_cistart_prints_each_declared_finding() {
        let src = include_str!("mod.rs");
        let start = src.find("pub fn start(").expect("start");
        let body = &src[start..];
        let end = body[1..]
            .find("\npub fn ")
            .map(|i| i + 1)
            .unwrap_or(body.len());
        let body = &body[..end];
        let banner = body.find("Intent Started").expect("the start banner");
        let missing = body
            .find("has no record")
            .expect("cistart prints that a declared id has no record");
        assert!(
            banner < missing,
            "the finding lines are printed after the intent has started"
        );
        assert!(
            body.contains("read_records"),
            "the lines are read through the one findings reader"
        );
        assert!(
            body.contains("state_of"),
            "the state is state_of, not a stored field"
        );
    }

    #[test]
    fn int386_declared_finding_line_names_state_and_cuts_what() {
        let home = scratch("lines");
        let repo = repo_of(&home);
        let what = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789extra";
        write_finding(&repo, "F-0001", "high", what);
        git(&repo, &["add", "zero/intents/findings/F-0001.md"]);
        git(&repo, &["commit", "-q", "-m", "add the finding"]);
        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        let lines = super::declared_finding_lines(&ctx(&home), &["F-0001".into(), "F-0099".into()]);
        let _ = std::fs::remove_dir_all(&home);
        let shown: String = what.chars().take(70).collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0], format!("F-0001  high  open  {shown}"));
        assert!(!lines[0].contains("extra"), "{lines:?}");
        assert_eq!(lines[1], "F-0099 has no record");
    }

    #[test]
    fn int386_close_refuses_an_unsolved_declared_finding() {
        let home = scratch("unsolved");
        let repo = repo_of(&home);
        let body = format!(
            "---\nid: 903\ntitle: \"Close\"\nstatus: in-progress\ndate: 2026-01-01\nformat: 3\nfixes: [F-0001]\n---\n\n{}{}\n",
            limits(),
            gates()
        );
        write_finding(&repo, "F-0001", "high", "the guard lets a path through");
        write_intent(&repo, "903-close.md", &body);
        commit_intent(
            &repo,
            "zero/intents/open/903-close.md",
            "INT-903: open the intent\n\nIntent: INT-903\n",
        );
        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        let err = complete_intent(&ctx(&home), "903", &BumpFlags::default()).unwrap_err();
        let text = err.to_string();
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            text.contains("F-0001") && text.contains("Fixes: F-0001") && text.contains("fixes:"),
            "an unsolved declared finding refuses and names the trailer to add, or removing it from fixes:: {text}"
        );
    }

    #[test]
    fn int386_close_refuses_a_commit_that_names_a_finding_with_no_trailer() {
        let home = scratch("mention");
        let repo = repo_of(&home);
        let body = format!(
            "---\nid: 904\ntitle: \"Mention\"\nstatus: in-progress\ndate: 2026-01-01\nformat: 3\n---\n\n{}{}\n",
            limits(),
            gates()
        );
        write_intent(&repo, "904-mention.md", &body);
        commit_intent(
            &repo,
            "zero/intents/open/904-mention.md",
            "INT-904: open the intent\n\nIntent: INT-904\n",
        );
        git(
            &repo,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "INT-904: the note names F-0007 in the body\n\nIntent: INT-904\n",
            ],
        );
        let sha = {
            let out = crate::git_env::git()
                .args(["-C", repo.to_str().unwrap(), "rev-parse", "HEAD"])
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        let err = complete_intent(&ctx(&home), "904", &BumpFlags::default()).unwrap_err();
        let text = err.to_string();
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            text.contains(&sha) && text.contains("F-0007"),
            "a commit that names a finding with no Fixes: or Refs: trailer is refused by commit and id: {text}"
        );
    }

    #[test]
    fn int386_a_refs_trailer_does_not_solve_a_declared_finding() {
        let home = scratch("refs");
        let repo = repo_of(&home);
        let body = format!(
            "---\nid: 905\ntitle: \"Refs\"\nstatus: in-progress\ndate: 2026-01-01\nformat: 3\nfixes: [F-0001]\n---\n\n{}{}\n",
            limits(),
            gates()
        );
        write_finding(&repo, "F-0001", "low", "mentioned only");
        write_intent(&repo, "905-refs.md", &body);
        commit_intent(
            &repo,
            "zero/intents/open/905-refs.md",
            "INT-905: open the intent\n\nIntent: INT-905\nRefs: F-0001\n",
        );
        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        let err = complete_intent(&ctx(&home), "905", &BumpFlags::default()).unwrap_err();
        let text = err.to_string();
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            text.contains("F-0001") && text.contains("not solved"),
            "Refs: mentions a finding and does not solve it: {text}"
        );
    }

    #[test]
    fn int386_an_intent_with_no_fixes_and_no_mention_closes() {
        let home = scratch("plain");
        let repo = repo_of(&home);
        let body = format!(
            "---\nid: 385\ntitle: \"Shaped\"\nstatus: in-progress\ndate: 2026-01-01\nformat: 3\n---\n\n{}{}\n",
            limits(),
            gates()
        );
        write_intent(&repo, "385-shaped.md", &body);
        commit_intent(
            &repo,
            "zero/intents/open/385-shaped.md",
            "INT-385: file the intent\n\nIntent: INT-385\n",
        );
        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        complete_intent(&ctx(&home), "385", &BumpFlags::default())
            .expect("an intent with no fixes line and no commit naming a finding closes as before");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn int386_close_passes_once_the_finding_is_solved() {
        let home = scratch("solved");
        let repo = repo_of(&home);
        let body = format!(
            "---\nid: 906\ntitle: \"Solved\"\nstatus: in-progress\ndate: 2026-01-01\nformat: 3\nfixes: [F-0001]\n---\n\n{}{}\n",
            limits(),
            gates()
        );
        write_finding(&repo, "F-0001", "high", "the guard lets a path through");
        write_intent(&repo, "906-solved.md", &body);
        commit_intent(
            &repo,
            "zero/intents/open/906-solved.md",
            "INT-906: open the intent\n\nIntent: INT-906\n",
        );
        git(
            &repo,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "INT-906: the fix\n\nIntent: INT-906\nFixes: F-0001\n",
            ],
        );
        let _lock = crate::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = HoldEnv::isolate(&home);
        complete_intent(&ctx(&home), "906", &BumpFlags::default())
            .expect("a declared finding solved by a Fixes trailer lets the close pass");
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod int393_tests {
    use super::{
        age_days, focus_status, health, predict_completion, prediction_closing, velocity_lines,
        FocusRead,
    };
    use crate::domains::int378_support::scratch_ctx;
    use crate::domains::int379_support as support;

    #[test]
    fn int393_f0065_the_pace_is_not_invented() {
        let lines = velocity_lines(5, &[]);
        let joined = lines.join("\n");
        assert!(joined.contains("not measured"), "{joined}");
        assert!(lines.iter().all(|l| !l.contains("3.0")), "{joined}");
        assert!(
            lines.iter().all(|l| !l.contains("gates/session")),
            "{joined}"
        );
        assert!(lines.iter().all(|l| !l.contains("session(s)")), "{joined}");
    }

    #[test]
    fn int393_f0065_the_pace_is_the_measured_average() {
        let lines = velocity_lines(5, &[4, 6]);
        let joined = lines.join("\n");
        assert!(
            lines.iter().any(|l| {
                l.contains("5.0 gates per finished intent") && l.contains("from 2 recent intents")
            }),
            "{joined}"
        );
        assert!(lines.iter().all(|l| !l.contains("session")), "{joined}");
    }

    #[test]
    fn int393_f0065_zero_remaining_still_says_ready() {
        let joined = velocity_lines(0, &[4]).join("\n");
        assert!(joined.contains("ready"), "{joined}");
    }

    #[test]
    fn int393_f0065_the_closing_line_never_counts_sessions() {
        let ten = prediction_closing(10);
        assert!(ten.contains("no session estimate"), "{ten}");
        assert!(!ten.contains("sessions estimated"), "{ten}");
        assert!(!ten.contains("One focused"), "{ten}");
        let one = prediction_closing(1);
        assert!(one.contains("no session estimate"), "{one}");
        assert!(!one.contains("sessions estimated"), "{one}");
        assert!(!one.contains("One focused"), "{one}");
        assert!(prediction_closing(0).contains("ready"));
    }

    #[test]
    fn int393_f0065_the_predict_screen_has_no_session_count() {
        if !support::in_child() {
            let text = support::run_child(
                module_path!(),
                "int393_f0065_the_predict_screen_has_no_session_count",
            );
            assert!(text.contains("no session estimate"), "{text}");
            assert!(!text.contains("sessions estimated"), "{text}");
            return;
        }
        let home = std::env::var("HOME").unwrap();
        let open = std::path::Path::new(&home).join("0-core/zero/intents/open");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::write(
            open.join("0001-one.md"),
            "---\ntitle: One\nstatus: in-progress\n---\n\n## Success Criteria\n- [ ] one\n- [ ] two\n- [ ] three\n",
        )
        .unwrap();
        let mut ctx = scratch_ctx(rusqlite::Connection::open_in_memory().unwrap());
        ctx.source_root = std::path::Path::new(&home)
            .join("0-core/zero")
            .display()
            .to_string();
        predict_completion(&ctx, "0001").unwrap();
    }

    #[test]
    fn int393_f0007_an_unanswered_git_log_is_not_zero_days() {
        assert_eq!(age_days("", 1_700_000_000), None);
        assert_eq!(age_days("garbage", 1_700_000_000), None);
    }

    #[test]
    fn int393_f0007_a_real_commit_time_gives_days() {
        assert_eq!(age_days("1700000000", 1_700_000_000 + 3 * 86400), Some(3));
    }

    #[test]
    fn int393_f0007_an_unknown_age_is_listed_and_named() {
        if !support::in_child() {
            let text = support::run_child(
                module_path!(),
                "int393_f0007_an_unknown_age_is_listed_and_named",
            );
            assert!(text.contains("age unknown"), "{text}");
            assert!(!text.contains("stalled"), "{text}");
            return;
        }
        let home = std::env::var("HOME").unwrap();
        let open = std::path::Path::new(&home).join("0-core/zero/intents/open");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::write(
            open.join("0001-one.md"),
            "---\nstatus: in-progress\ntitle: One\n---\n",
        )
        .unwrap();
        let ctx = scratch_ctx(rusqlite::Connection::open_in_memory().unwrap());
        health(&ctx, false).unwrap();
    }

    #[test]
    fn int393_f0004_an_unparsable_focus_file_is_unreadable() {
        let path =
            std::env::temp_dir().join(format!("int393-bad-focus-{}.toml", std::process::id()));
        std::fs::write(&path, "not = [toml").unwrap();
        let got = super::read_focus_at(&path);
        let _ = std::fs::remove_file(&path);
        assert!(
            matches!(got, FocusRead::Unreadable(_)),
            "expected Unreadable"
        );
    }

    #[test]
    fn int393_f0004_a_missing_file_is_absent() {
        let path =
            std::env::temp_dir().join(format!("int393-no-focus-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(matches!(super::read_focus_at(&path), FocusRead::Absent));
    }

    #[test]
    fn int393_f0004_a_good_file_is_set() {
        let path =
            std::env::temp_dir().join(format!("int393-good-focus-{}.toml", std::process::id()));
        std::fs::write(
            &path,
            "id = \"1\"\ntitle = \"t\"\nstarted = \"s\"\nworkflow = \"w\"\n",
        )
        .unwrap();
        let got = super::read_focus_at(&path);
        let _ = std::fs::remove_file(&path);
        assert!(matches!(got, FocusRead::Set(_)));
    }

    #[test]
    fn int393_f0004_the_focus_command_names_an_unreadable_file() {
        if !support::in_child() {
            let text = support::run_child(
                module_path!(),
                "int393_f0004_the_focus_command_names_an_unreadable_file",
            );
            assert!(text.contains("focus file unreadable"), "{text}");
            assert!(!text.to_lowercase().contains("no intent focused"), "{text}");
            return;
        }
        let state = std::env::var("XDG_STATE_HOME").unwrap();
        let dir = std::path::Path::new(&state).join("0-core/intent");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("focus.toml"), "not = [toml").unwrap();
        let ctx = scratch_ctx(rusqlite::Connection::open_in_memory().unwrap());
        focus_status(&ctx).unwrap();
    }
}

#[cfg(test)]
mod int394_tests {
    #[test]
    fn int394_f0003_intent_mod_has_no_module_wide_dead_code_allow() {
        let src = include_str!("mod.rs");
        let first = src.lines().next().unwrap_or("");
        assert!(
            !first.contains("allow(dead_code)"),
            "the module allow is still the first line: {first}"
        );
    }
}

#[cfg(test)]
mod int395_tests {
    use super::{commit_belongs, touched_crates, write_versions, VersionPlan};
    use crate::domains::int379_support::{in_child, run_child};
    use std::path::{Path, PathBuf};

    fn home_root() -> PathBuf {
        PathBuf::from(std::env::var("HOME").unwrap()).join("0-core")
    }

    /// A path under zero/ built so no one literal names a crate parent.
    fn z(rest: &str) -> String {
        format!("{}{}", "zero/", rest)
    }

    fn ctx_at(root: &Path) -> crate::app::context::AppContext {
        crate::app::context::AppContext {
            runtime: crate::runtime::Runtime {
                root: root.to_path_buf(),
                logs: root.join("logs"),
                cache: root.join("cache"),
                snapshots: root.join("snapshots"),
                locks: root.join("locks"),
                db: rusqlite::Connection::open_in_memory().unwrap(),
            },
            capabilities: crate::capabilities::CapabilityContext::unprivileged(),
            home: root.display().to_string(),
            core_root: root.display().to_string(),
            source_root: root.join("zero").display().to_string(),
        }
    }

    fn set_path(extra: &str) {
        let path = if extra.is_empty() {
            "/usr/bin:/bin".to_string()
        } else {
            format!("{extra}:/usr/bin:/bin")
        };
        std::env::set_var("PATH", path);
    }

    fn git(root: &Path, args: &[&str]) {
        let st = crate::git_env::git_scrubbed()
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.email=test@example.com",
                "-c",
                "user.name=test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        assert!(st.success(), "git {args:?} exited {st}");
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    fn intent_file(id: &str) -> String {
        format!("---\nid: {id}\ndate: 2020-01-01\ntitle: \"Ask\"\nstatus: planned\n---\n\nbody\n")
    }

    /// A fixture that is both the git repo and HOME/0-core, so load and the registry agree.
    fn selection_repo(asking: &str, other: &str, with_trailer: bool) -> PathBuf {
        set_path("");
        let root = home_root();
        write(
            &root.join("zero/registry/tools.toml"),
            "[[tool]]\nname = \"core\"\nversion = \"1.0.0\"\n\n[[tool]]\nname = \"nsh\"\nversion = \"1.0.0\"\ncrate = \"novashell\"\n",
        );
        write(
            &root.join("zero/engine/Cargo.toml"),
            "[package]\nname = \"core\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
        );
        write(
            &root.join(z("shell/novashell/Cargo.toml")),
            "[package]\nname = \"novashell\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
        );
        std::fs::create_dir_all(root.join(z("tools"))).unwrap();
        write(
            &root.join(format!("zero/intents/open/{asking}-ask.md")),
            &intent_file(asking),
        );
        git(&root, &["init", "-b", "main"]);
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "open the ask"]);
        let shell_msg = if with_trailer {
            format!("touch the shell\n\nThis names INT-{asking} in the body.\n\nIntent: INT-{other}\n")
        } else {
            format!("INT-{asking} touch\n")
        };
        let touched = z("shell/novashell/src/x.rs");
        write(&root.join(&touched), "fn x() {}\n");
        write(&root.join("msg.txt"), &shell_msg);
        git(&root, &["add", &touched]);
        git(&root, &["commit", "-F", "msg.txt"]);
        if with_trailer {
            write(&root.join("zero/engine/src/y.rs"), "fn y() {}\n");
            write(
                &root.join("msg.txt"),
                &format!("touch the engine\n\nIntent: INT-{asking}\n"),
            );
            git(&root, &["add", "zero/engine/src/y.rs"]);
            git(&root, &["commit", "-F", "msg.txt"]);
        }
        root
    }

    fn offered(root: &Path, id: &str) -> String {
        match touched_crates(&ctx_at(root), id) {
            Ok(crates) => crates
                .iter()
                .map(|c| format!("OFFERED {}", c.tool))
                .collect::<Vec<_>>()
                .join("\n"),
            Err(e) => format!("ERR {e}"),
        }
    }

    #[test]
    fn int395_f0019_a_commit_of_another_intent_that_names_this_one_is_not_counted() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0019_a_commit_of_another_intent_that_names_this_one_is_not_counted",
            );
            assert!(
                text.contains("OFFERED core"),
                "the fixture did not offer core:\n{text}"
            );
            assert!(
                !text.contains("OFFERED nsh"),
                "nsh was counted:\n{text}"
            );
            return;
        }
        let root = selection_repo("243", "230", true);
        let body = "touch the shell\n\nThis names INT-243 in the body.\n\nIntent: INT-230\n";
        assert!(
            !commit_belongs(body, "243"),
            "a trailer for another intent must not count"
        );
        println!("{}", offered(&root, "243"));
    }

    #[test]
    fn int395_f0067_int212_is_not_offered_the_nsh_bump_of_int230() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0067_int212_is_not_offered_the_nsh_bump_of_int230",
            );
            assert!(
                text.contains("OFFERED core"),
                "the fixture did not offer core:\n{text}"
            );
            assert!(
                !text.contains("OFFERED nsh"),
                "nsh was offered to 212:\n{text}"
            );
            return;
        }
        let root = selection_repo("212", "230", true);
        println!("{}", offered(&root, "212"));
    }

    /// A trailer whose value is only digits names that intent. INT-396 still matches, a
    /// different trailer still excludes the commit, and a message with no trailer still matches.
    #[test]
    fn int395_a_bare_number_trailer_names_that_intent() {
        let bare = "work\n\nIntent: 396\n";
        assert!(
            commit_belongs(bare, "396"),
            "a digit-only trailer must name that intent"
        );
        assert!(
            !commit_belongs(bare, "39"),
            "a shorter id is not that trailer"
        );
        assert!(
            !commit_belongs(bare, "3960"),
            "a longer id is not that trailer"
        );
        assert!(commit_belongs("work\n\nIntent: INT-396\n", "396"));
        assert!(!commit_belongs(
            "body names INT-396\n\nIntent: 397\n",
            "396"
        ));
        assert!(commit_belongs("INT-396 touch\n", "396"));

        set_path("");
        let root = std::env::temp_dir().join(format!("int395-bare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        std::fs::write(root.join("f.txt"), "x\n").unwrap();
        git(&root, &["add", "f.txt"]);
        std::fs::write(root.join("msg.txt"), "bare trailer\n\nIntent: 396\n").unwrap();
        git(&root, &["commit", "-F", "msg.txt"]);
        let out = super::intent_git_log(
            root.to_str().unwrap(),
            "396",
            "2020-01-01",
            &["--format=%s"],
        )
        .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            text.contains("bare trailer"),
            "selection missed the bare trailer:\n{text}"
        );
    }

    #[test]
    fn int395_f0019_a_commit_with_no_trailer_that_names_the_intent_still_counts() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0019_a_commit_with_no_trailer_that_names_the_intent_still_counts",
            );
            assert!(
                text.contains("OFFERED nsh"),
                "a message with no trailer was dropped:\n{text}"
            );
            return;
        }
        let root = selection_repo("243", "230", false);
        assert!(commit_belongs("INT-243 touch\n", "243"));
        println!("{}", offered(&root, "243"));
    }

    fn docs_bin() -> PathBuf {
        let bin = PathBuf::from(std::env::var("HOME").unwrap()).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let link = bin.join("zero-docs");
        if !link.exists() {
            std::os::unix::fs::symlink("/bin/true", &link).unwrap();
        }
        bin
    }

    fn demo_row() {
        let root = home_root();
        write(
            &root.join("zero/registry/tools.toml"),
            "[[tool]]\nname = \"demo\"\nversion = \"1.0.0\"\n",
        );
    }

    fn bump_demo(named: bool) {
        let root = home_root();
        demo_row();
        let mut toml = String::from("[package]\n");
        if named {
            toml.push_str("name = \"demo\"\n");
        }
        toml.push_str("version = \"1.0.0\"\nedition = \"2021\"\n");
        write(&root.join("Cargo.toml"), &toml);
        write(&root.join("src/lib.rs"), "\n");
        let plans = [VersionPlan {
            tool: "demo".into(),
            rel: "Cargo.toml".into(),
            level: Some(zero_core::version::Level::Patch),
        }];
        match write_versions(&ctx_at(&root), "395", &plans) {
            Ok(_) => println!("RESULT ok"),
            Err(e) => println!("RESULT err {e}"),
        }
    }

    /// A cargo program that exits 1, placed ahead of every other directory.
    fn failing_cargo_dir() -> PathBuf {
        let dir = PathBuf::from(std::env::var("HOME").unwrap())
            .join(format!("fail-cargo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("cargo");
        std::fs::write(&script, "#!/bin/sh\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mut mode = std::fs::metadata(&script).unwrap().permissions();
        mode.set_mode(0o755);
        std::fs::set_permissions(&script, mode).unwrap();
        dir
    }

    #[test]
    fn int395_f0041_a_failed_lock_sync_stops_the_close() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0041_a_failed_lock_sync_stops_the_close",
            );
            assert!(
                text.contains("RESULT err") && text.contains("demo"),
                "expected an error naming demo:\n{text}"
            );
            return;
        }
        let fail = failing_cargo_dir();
        set_path(&format!("{}:{}", fail.display(), docs_bin().display()));
        bump_demo(true);
    }

    #[test]
    fn int395_f0041_a_cargo_toml_with_no_name_line_stops_the_close() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0041_a_cargo_toml_with_no_name_line_stops_the_close",
            );
            assert!(
                text.contains("RESULT err") && text.contains("demo"),
                "expected an error naming demo:\n{text}"
            );
            return;
        }
        set_path(&docs_bin().display().to_string());
        bump_demo(false);
    }

    /// The cargo binary this process was given: CARGO if set, otherwise the first
    /// cargo on PATH. A missing one is a failure, not a skip.
    fn cargo_program() -> PathBuf {
        if let Ok(c) = std::env::var("CARGO") {
            let p = PathBuf::from(&c);
            assert!(p.is_file(), "CARGO is set but is not a cargo binary: {c}");
            return p;
        }
        let path = std::env::var("PATH").unwrap_or_default();
        for dir in path.split(':').filter(|d| !d.is_empty()) {
            let p = Path::new(dir).join("cargo");
            if p.is_file() {
                return p;
            }
        }
        panic!("cargo is not on PATH and CARGO is not set");
    }

    /// Like run_child, and the child can see PATH, CARGO, CARGO_HOME and RUSTUP_HOME.
    fn run_child_keeping_toolchain(module: &str, name: &str) -> String {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "core-int395-cargo-{}-{}-{}",
            std::process::id(),
            nanos,
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(base.join("home")).unwrap();
        std::fs::create_dir_all(base.join("cache")).unwrap();
        std::fs::create_dir_all(base.join("state")).unwrap();
        std::fs::create_dir_all(base.join("zero-state")).unwrap();
        let path = module.split_once("::").map(|p| p.1).unwrap_or("");
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            &format!("{path}::{name}"),
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ])
        .env_clear()
        .env("CORE_INT379_CHILD", "1")
        .env("HOME", base.join("home"))
        .env("XDG_CACHE_HOME", base.join("cache"))
        .env("XDG_STATE_HOME", base.join("state"))
        .env("ZERO_STATE_DIR", base.join("zero-state"));
        if let Ok(v) = std::env::var("PATH") {
            cmd.env("PATH", v);
        }
        for key in ["CARGO", "CARGO_HOME", "RUSTUP_HOME"] {
            if let Ok(v) = std::env::var(key) {
                cmd.env(key, v);
            }
        }
        let out = cmd.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        let _ = std::fs::remove_dir_all(&base);
        assert!(out.status.success(), "child {}: {text}", out.status);
        assert!(text.contains("1 passed"), "the child test did not run: {text}");
        text
    }

    #[test]
    fn int395_f0041_a_normal_lock_sync_still_succeeds() {
        if !in_child() {
            let text = run_child_keeping_toolchain(
                module_path!(),
                "int395_f0041_a_normal_lock_sync_still_succeeds",
            );
            assert!(
                text.contains("Cargo.lock synced") && text.contains("RESULT ok"),
                "a present cargo did not sync:\n{text}"
            );
            return;
        }
        let cargo = cargo_program();
        let cargo_dir = cargo.parent().unwrap().display().to_string();
        set_path(&format!("{}:{cargo_dir}", docs_bin().display()));
        let root = home_root();
        demo_row();
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
        );
        write(&root.join("src/lib.rs"), "\n");
        let st = std::process::Command::new("cargo")
            .args(["generate-lockfile"])
            .current_dir(&root)
            .status()
            .unwrap_or_else(|e| panic!("generate-lockfile: {e}"));
        assert!(st.success(), "generate-lockfile exited {st}");
        let plans = [VersionPlan {
            tool: "demo".into(),
            rel: "Cargo.toml".into(),
            level: Some(zero_core::version::Level::Patch),
        }];
        match write_versions(&ctx_at(&root), "395", &plans) {
            Ok(_) => println!("RESULT ok"),
            Err(e) => println!("RESULT err {e}"),
        }
    }

    fn open_intent(root: &Path, name: &str, body: &str) {
        write(&root.join("zero/intents/open").join(name), body);
    }

    #[test]
    fn int395_f0056_auto_link_finds_an_intent_in_the_ledger() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0056_auto_link_finds_an_intent_in_the_ledger",
            );
            assert!(
                !text.contains("not found"),
                "the ledger intent was missed:\n{text}"
            );
            assert!(text.contains("INT-234"), "the other intent was not printed:\n{text}");
            return;
        }
        let root = home_root();
        // The overlap rule already requires two shared tags, so the fixture shares two.
        let one = "---\nid: 233\ntitle: \"Ask\"\ntags: [alpha, beta]\nstatus: planned\n---\n";
        let two = "---\nid: 234\ntitle: \"Other\"\ntags: [alpha, beta]\nstatus: planned\n---\n";
        open_intent(&root, "233-x.md", one);
        open_intent(&root, "234-y.md", two);
        super::auto_link(&ctx_at(&root), "233").unwrap();
    }

    #[test]
    fn int395_f0057_story_lists_related_intents_from_the_ledger() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0057_story_lists_related_intents_from_the_ledger",
            );
            assert!(
                !text.contains("not found"),
                "the ledger intent was missed:\n{text}"
            );
            assert!(
                text.contains("INT-231"),
                "231 was not listed:\n{text}"
            );
            return;
        }
        let root = home_root();
        open_intent(
            &root,
            "233-x.md",
            "---\nid: 233\ntitle: \"Ask\"\ndate: 2020-01-01\nstatus: planned\n---\n",
        );
        open_intent(
            &root,
            "231-y.md",
            "---\nid: 231\ntitle: \"Other\"\nstatus: planned\n---\n\nSee INT-233.\n",
        );
        super::story(&ctx_at(&root), "233").unwrap();
    }

    #[test]
    fn int395_f0058_story_counts_only_this_intents_ledger_commits() {
        if !in_child() {
            let text = run_child(
                module_path!(),
                "int395_f0058_story_counts_only_this_intents_ledger_commits",
            );
            assert!(
                !text.contains("not found"),
                "the ledger intent was missed:\n{text}"
            );
            assert!(
                text.contains("2 commits touch this intent"),
                "history count was not 2:\n{text}"
            );
            return;
        }
        set_path("");
        let root = home_root();
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        let old_place = "intents/engine/233-old.md";
        write(&root.join(old_place), "old\n");
        git(&root, &["add", old_place]);
        git(&root, &["commit", "-m", "old place"]);
        open_intent(
            &root,
            "233-x.md",
            "---\nid: 233\ntitle: \"Ask\"\ndate: 2020-01-01\nstatus: planned\n---\n",
        );
        git(&root, &["add", "zero/intents/open/233-x.md"]);
        git(&root, &["commit", "-m", "ledger"]);
        write(
            &root.join("zero/intents/open/233-x.md"),
            "---\nid: 233\ntitle: \"Ask\"\ndate: 2020-01-01\nstatus: planned\n---\n\nedited\n",
        );
        git(&root, &["add", "zero/intents/open/233-x.md"]);
        git(&root, &["commit", "-m", "edit"]);
        super::story(&ctx_at(&root), "233").unwrap();
    }

    #[test]
    fn int395_story_headings_stay() {
        let src = include_str!("mod.rs");
        assert!(src.contains("History:"), "History heading is gone");
        assert!(
            src.contains("Referenced by:"),
            "Referenced by heading is gone"
        );
    }
}
