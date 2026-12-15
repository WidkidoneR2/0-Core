#![allow(clippy::all)]
// NovaShell
// Structured shell environment for Project 0
// INT-120 Phase 1 — REPL skeleton
//
// "Project 0 deserves a shell that knows what it is running on."
// "Not text streams. Not configuration. Structured wisdom."

mod cheatsheet_tui;
mod commands;
mod core_integration;
mod cwd;
mod db;
/// INT-208: a failure is a value before it is a string.
mod diagnostic;
mod engine;
mod error;
mod exec;
mod git_tui;
mod health_tui;
mod history;
mod history_tui;
mod intent_tui;
/// INT-207: the one observability path. See observe.rs for why it is owned rather than
/// a dependency.
mod observe;
mod output;
/// INT-227: platform facts, answered once.
mod platform;
mod pty_exec;
mod record;
mod registry;
mod safety_guard;
#[cfg(test)]
mod test_env;
#[cfg(test)]
mod test_git;
#[cfg(test)]
mod tests;
use colored::Colorize;
mod completion;
mod config;
mod digest;
mod expand;
mod jobs;
mod nl;
mod prompt;
mod schema;
mod scripting;
mod semantic;
mod session;
mod spine;
mod triggers;
mod tty;
mod value;
use expand::*;

use anyhow::Result;
use chrono::{Datelike, Timelike};
use rustyline::{error::ReadlineError, CompletionType, Config, EditMode, Editor};
use std::collections::VecDeque;

/// Split a line on `;` separators, respecting quoted strings.
/// "cmd1; cmd2; cmd3" → ["cmd1", "cmd2", "cmd3"]
/// INT-124: refresh the doctor health event if it's stale (older than this boot).
/// Cheap on the common path -- a timestamp compare. Only runs `core doctor run`
/// (silently) when the latest doctor event predates the current boot, so the
/// splash never shows a pre-reboot health number. Output is captured/discarded --
/// we want the event written, not the dashboard printed on login.
fn refresh_health_if_stale(core_root: &str, db: &crate::db::StateDb) {
    let _ = core_root;
    // Latest doctor event timestamp (0 if none).
    let last_event_ts: i64 = db
        .conn
        .query_row(
            "SELECT timestamp FROM events WHERE domain='doctor' AND action='run' ORDER BY timestamp DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    // System boot time from /proc/stat (btime line).
    let boot_ts: i64 = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|txt| {
            txt.lines()
                .find(|l| l.starts_with("btime "))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|n| n.parse::<i64>().ok())
        })
        .unwrap_or(0);

    // Fresh = event recorded after this boot. Skip the doctor run (cheap path).
    if last_event_ts != 0 && last_event_ts >= boot_ts {
        return;
    }

    // Stale (or no event) -- refresh in the BACKGROUND so the prompt never blocks.
    // INT-176: this used to be .output() (spawn AND WAIT), which blocked the first
    // post-reboot prompt on the full ~696ms `core doctor run` health scan. Now we
    // spawn-and-detach: the doctor run writes its event async, the banner shows the
    // last-known health for that one launch, and the prompt renders immediately.
    // Reverses INT-124's fresh-at-splash blocking (recorded in both intents): a
    // one-launch-stale health number is invisible; a 700ms block is felt every reboot.
    if let Ok(mut child) = std::process::Command::new("core")
        .args(["doctor", "run"])
        .env("NO_COLOR", "1")
        // ⭐ DECLARE THE SILENCE THAT THE REDIRECTS BELOW ONLY HALF ACHIEVE. stdout and stderr
        // go to /dev/null, but notify::desktop speaks over busctl and does not pass through
        // either. Without this, a cache-warm nobody asked for can interrupt at critical
        // urgency -- measured 2026-09-20 (INT-254), four notifications per nsh-test run.
        .env("ZERO_NO_NOTIFY", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        // reaped on its own thread, so this long-running process leaves no zombie
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// INT-299 G5: the refresh decides whether health is stale from doctor RUN events only. Any other
/// doctor event (health_check_failed carries no health) would make a stale number look fresh.
#[cfg(test)]
mod health_refresh_tests {
    #[test]
    fn g5_refresh_decides_staleness_from_run_events_only() {
        let src = include_str!("main.rs");
        let start = src
            .find(concat!("fn refresh_health_", "if_stale("))
            .expect("the refresh exists");
        let rest = &src[start..];
        let end = rest.find("\n}\n").unwrap_or(rest.len());
        assert!(
            rest[..end].contains("action='run'"),
            "the refresh must look at run events only"
        );
    }
}

/// INT-200: pub(crate) so the migration audit can split an entry the SAME way the REPL does.
/// A second splitter in the audit would drift from this one the first time either changed --
/// and the audit measuring a program the shell never runs is a mistake already made six times.
/// Does this line address the REPL's own job state, rather than describing a program to run?
///
/// ★ ONE OWNER FOR THE RULE. INT-169's router claims any line the spine can parse, and `jobs`
/// parses perfectly well as a command -- so it was claimed, dispatched, and died as
/// "command not found" from the moment routing became the default. The table still filled and the
/// prompt still counted, which is why it went unnoticed: job control was half-dead, not dead.
///
/// ⚠️ THE CONDITIONS ARE NOT A NAME LIST, and that is the whole subtlety. `fg commit` must reach
/// the alias, and `kill <PID>` must reach the REAL kill -- INT-095 records what happens otherwise:
/// a PID parsed as a job id made `vm down` a silent no-op and risked two VMs. So the predicate
/// mirrors Phase 8's own guards, and Phase 8 CALLS THIS rather than repeating them. Two copies of
/// one rule is the split-brain INT-193 existed to end.
/// INT-196 M2-M4: the command word the SAFETY GUARD judges, derived from the parser.
///
/// THE AUTHORITY HIERARCHY, and it falls back ONE LAYER DOWN THE SAME PIPELINE rather than to a
/// text heuristic. That is the whole point of this intent: the guard never invents its own reading
/// of the line.
///   Complete            -- the first Word of the parsed Command, which is the strongest answer.
///   Incomplete/Refused  -- the scanner first Word token. Still parser-owned. A refusal means the
///                          parser declines OWNERSHIP, not that the input is harmless, and an
///                          incomplete multi-line paste still executes via pty_exec.
///   Invalid             -- None. No word, no guard decision, and no execution follows either.
///
/// ⚠️ THE SCANNER TOKEN IS TAKEN AS IT COMES. If it ever stops matching what the guard lists
/// expect, the answer is a SHARED REPRESENTATION -- never a second mini command_word here. That
/// would rebuild the exact derivation this intent removed, one layer lower.
///
/// ⚠️ An OPERATOR-leading line yields None. A line beginning with a pipe has no command word, and
/// inventing one would be a judgement the scanner deliberately refuses to make.
/// INT-197: the EXECUTABLE IDENTITY the safety policy matches on.
///
/// The three guard lists match BARE NAMES -- core, git, cargo, cat, ls, cd. An expanded alias can
/// present an absolute path: `d` expands to a full store path ending in core, and three of the 284
/// aliases do this. Without normalization, evaluating the expanded form would drop those out of the
/// safe list and start prompting on a harmless doctor run.
///
/// NORMALIZED ONCE, HERE, rather than teaching three lists to recognise paths. Three copies of one
/// rule is the disease this codebase has spent a month removing.
///
/// THE BOUNDARY, and it is deliberate rather than lossy by accident: policy identity is the
/// executable, normalized to its basename. ARGUMENTS ARE NOT RESOLVED RECURSIVELY, including
/// scripts passed to interpreters -- so `rebuild`, which expands to bash running a script, is
/// identified as `bash`. If the guard began interpreting scripts, wrappers or aliases semantically
/// it would have crossed from executable policy into command interpretation. Distinguishing bash
/// with a known script from arbitrary bash is a NEW CAPABILITY needing a richer command identity,
/// not something to smuggle into a basename.
fn policy_identity(word: &str) -> String {
    if !word.contains(std::path::MAIN_SEPARATOR) {
        return word.to_string();
    }
    std::path::Path::new(word)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| word.to_string())
}

fn guard_command_word(line: &str) -> Option<String> {
    // MEASURED 2026-08-12, and it bounds what the AST arm can be said to do. Disabling this
    // arm entirely and letting the scanner answer everything left the suite at 151/151,
    // including both gen-432 guard cases. So the two layers AGREE on every input the suite
    // contains, and no test here can distinguish them.
    //
    // THAT IS EQUIVALENCE, NOT CAUSAL NECESSITY. The AST word is the primary source in the
    // implementation; it has never been shown to matter observably. The hierarchy is kept
    // because it is the architecture -- and because this arm is what will carry a Word with
    // parts once expansion moves onto the spine, where the scanner token cannot follow.
    //
    // A property that holds only by coincidence between two layers is exactly the kind that
    // stops holding silently, which is why it is recorded here rather than assumed.
    use crate::spine::lexer::{LexResult, TokenKind};
    use crate::spine::parser::ParseResult;

    let from_tokens = || -> Option<String> {
        match crate::spine::lexer::lex(line) {
            LexResult::Complete(tokens) => tokens
                .first()
                .filter(|t| t.kind == TokenKind::Word)
                .map(|t| t.text.clone()),
            LexResult::Incomplete(_) => None,
        }
    };

    match crate::spine::parser::parse(line) {
        ParseResult::Complete(node) => match &node.node {
            crate::spine::ast::AstNode::Command(cmd) => cmd
                .words
                .first()
                .and_then(|w| match w.node.parts.first() {
                    Some(crate::spine::ast::WordPart::Literal { text, .. }) => Some(text.clone()),
                    _ => None,
                })
                .or_else(from_tokens),
            _ => from_tokens(),
        },
        ParseResult::Incomplete(_) | ParseResult::Refused(_) => from_tokens(),
        // ⭐ NO WORD, THEREFORE NO GUARD DECISION -- and that is safe because an Invalid line
        // does not execute. Measured 2026-09-02: `rm -rf /nonexistent >` renders the
        // missing-target diagnostic, does not run the rm, and exits 2 -- the same status bash
        // gives for the same shape. A line the parser refuses is refused, not passed to sh.
        //
        // So the ungated-parse gap is theoretical rather than live. If Invalid ever becomes
        // executable, this arm must fall through to from_tokens() like the two above it -- the
        // scanner has been measured to answer everything the AST arm does (see the note at the
        // top of this function), so the fallback is available and deliberately unused.
        ParseResult::Invalid(_) => None,
    }
}

pub(crate) fn is_repl_state_command(line: &str) -> bool {
    // INT-196: THE SECOND WORD COMES FROM THE TOKENIZER TOO. The command word was already derived
    // quote-aware; the word beside it was read off the raw line with split_whitespace, so a quoted
    // job spec arrived with its quote attached and the checks below failed on it.
    //
    // ⚠️ THIS DECIDES ROUTING EXCLUSION, and engine.rs asks it four times including the spine
    // router. A wrong answer routes a line that should have been excluded, so `kill "%1"` reached
    // the real kill with a job spec instead of a PID. Same shape as the gen 432 guard defect: the
    // command word quote-aware, its neighbour not.
    //
    // commands::tokenize is INT-171 gate 1, the single quote-aware tokenizer, and command_word is
    // built on it -- so both words now come from one owner rather than two derivations.
    let first = commands::command_word(line);
    let tokens = commands::tokenize(line);
    let second: &str = tokens.get(1).map(|s| s.as_str()).unwrap_or("");
    match first.as_str() {
        "jobs" => true,
        // Job-control `fg` takes a job id or nothing; anything else is a different command.
        "fg" => second.is_empty() || second.parse::<usize>().is_ok(),
        // Same rule as fg. A reserved job-control name must be reachable whatever the user
        // has aliased -- and without an arm here, `bg 1` would not even be CLASSIFIED as job
        // control, so the builtin would be unreachable by name the way fg was.
        "bg" => second.is_empty() || second.parse::<usize>().is_ok(),
        // ONLY `kill %N` is a job-spec. Every other form belongs to the real kill.
        "kill" => second.starts_with('%'),
        _ => false,
    }
}

/// How a LINE becomes the segments the shell executes: semicolon parts, each further split on
/// `&&`/`||` -- EXCEPT where the construct is atomic.
///
/// ★ ONE OWNER, TWO CALLERS. The REPL loop and the migration audit both need this, and when they
/// each did it inline they both got it wrong the same way: `split_semicolons` deliberately keeps
/// `if …; then …; fi`, `for …; do …; done` and piped whiles WHOLE (INT-285 BUG 2, because sh must
/// receive them as one unit), and running `split_logical` over the result cut them at the `&&`
/// anyway. `if true; then echo A && echo B; fi` became two fragments and sh reported a syntax
/// error. Four days live, missed because every chain test used simple commands.
///
/// ⚠️ THE ATOMIC RULES ARE NOT REPEATED HERE. `split_semicolons_marked` reports what it protected;
/// this only decides what to do about it. Teaching `split_logical` the same rules would be a
/// second owner of a rule that already has a bug history.
pub(crate) fn split_into_segments(line: &str) -> Vec<(String, Option<bool>)> {
    let mut out: Vec<(String, Option<bool>)> = Vec::new();
    for (seg, atomic) in split_semicolons_marked(line) {
        if atomic {
            // Internal `&&` belongs to the construct, not to the shell's chain.
            // A chain operator that follows the construct is applied below, when
            // the next piece starts with `&&` or `||`.
            out.push((seg, None));
            continue;
        }
        let (lead, rest) = leading_operator(&seg);
        if let Some(op) = lead {
            if let Some(prev) = out.last_mut() {
                if prev.1.is_none() {
                    prev.1 = Some(op);
                }
            }
        }
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        out.extend(split_logical(rest));
    }
    if out.is_empty() {
        let t = line.trim();
        if !t.is_empty() {
            out.push((t.to_string(), None));
        }
    }
    out
}

/// An `&&` or `||` left in front of a piece when a construct was lifted out of a chain.
fn leading_operator(seg: &str) -> (Option<bool>, &str) {
    let t = seg.trim_start();
    if let Some(rest) = t.strip_prefix("&&") {
        (Some(true), rest)
    } else if let Some(rest) = t.strip_prefix("||") {
        (Some(false), rest)
    } else {
        (None, seg)
    }
}

pub(crate) fn split_semicolons_marked(line: &str) -> Vec<(String, bool)> {
    // INT-285 BUG 2 FIX: for/while/until loops are atomic -- never split at semicolons
    // The entire construct is passed to sh for execution as one unit
    let trimmed = line.trim();
    let is_loop = trimmed.starts_with("for ")
        || trimmed.starts_with("while ")
        || trimmed.starts_with("until ");
    if is_loop
        && (trimmed.contains("; do")
            || trimmed.contains(";do")
            || trimmed.contains(
                "
do",
            ))
    {
        // TRUE = atomic: sh must receive this construct whole. The caller uses this to
        // skip `split_logical`, which knows nothing about `then`/`fi`/`done`.
        return vec![(trimmed.to_string(), true)];
    }
    // if/then/else/fi constructs are atomic -- never split at semicolons
    let is_if = trimmed.starts_with("if ");
    if is_if && (trimmed.contains("; then") || trimmed.contains(";then")) && trimmed.ends_with("fi")
    {
        // TRUE = atomic: sh must receive this construct whole. The caller uses this to
        // skip `split_logical`, which knows nothing about `then`/`fi`/`done`.
        return vec![(trimmed.to_string(), true)];
    }
    // piped while loops are atomic: "cmd | while ...; do ...; done"
    let has_piped_while =
        trimmed.contains("| while ") && trimmed.contains("; do") && trimmed.ends_with("done");
    if has_piped_while {
        // TRUE = atomic: sh must receive this construct whole. The caller uses this to
        // skip `split_logical`, which knows nothing about `then`/`fi`/`done`.
        return vec![(trimmed.to_string(), true)];
    }
    // INT-328: the same constructs, and a grouping `( ... )`, are atomic anywhere
    // in the line, not only when the line starts with them. Quote-aware.
    if line_has_compound(line) {
        return split_around_compounds(line);
    }
    let mut segments = vec![];
    let mut current = String::new();
    let mut in_quote = false;
    let mut quote_char = ' ';
    let mut escaped = false;
    for ch in line.chars() {
        // INT-361: a backslash outside single quotes takes the next character
        // literally, so an escaped semicolon, quote or paren splits nothing.
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !(in_quote && quote_char == '\'') => {
                escaped = true;
                current.push(ch);
            }
            '"' | '\'' if !in_quote => {
                in_quote = true;
                quote_char = ch;
                current.push(ch);
            }
            c if in_quote && c == quote_char => {
                in_quote = false;
                current.push(ch);
            }
            ';' if !in_quote => {
                let seg = current.trim().to_string();
                if !seg.is_empty() {
                    segments.push((seg, false));
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let seg = current.trim().to_string();
    if !seg.is_empty() {
        segments.push((seg, false));
    }
    if segments.is_empty() {
        segments.push((line.trim().to_string(), false));
    }
    segments
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegionCloser {
    Done,
    Fi,
    Esac,
    Paren,
    Brace,
}

fn word_at(chars: &[char], i: usize) -> Option<&'static str> {
    const WORDS: &[&str] = &["for", "while", "until", "if", "case", "done", "fi", "esac"];
    for w in WORDS {
        let wc: Vec<char> = w.chars().collect();
        if i + wc.len() > chars.len() || chars[i..i + wc.len()] != wc[..] {
            continue;
        }
        if i + wc.len() < chars.len() {
            let c = chars[i + wc.len()];
            if c.is_ascii_alphanumeric() || c == '_' {
                continue;
            }
        }
        return Some(w);
    }
    None
}

fn word_start(chars: &[char], i: usize) -> bool {
    i == 0 || {
        let p = chars[i - 1];
        !(p.is_ascii_alphanumeric() || p == '_')
    }
}

fn command_position(chars: &[char], i: usize) -> bool {
    if !word_start(chars, i) {
        return false;
    }
    let mut j = i;
    while j > 0 && chars[j - 1].is_whitespace() {
        j -= 1;
    }
    j == 0 || matches!(chars[j - 1], ';' | '&' | '|' | '(')
}

/// INT-366: a `{` that opens a brace group, as bash reads the reserved word: at a command
/// position, right after another group's `{`, or after a `time` at a command position, and
/// followed by a blank or a newline. So `{a,b}`, `${X}`, `echo {`, `a{b` and `! {` are not
/// groups here.
fn opens_brace_group(chars: &[char], i: usize) -> bool {
    if chars.get(i) != Some(&'{') || !matches!(chars.get(i + 1), Some(' ' | '\t' | '\n')) {
        return false;
    }
    let mut j = i;
    while j > 0 && chars[j - 1].is_whitespace() {
        j -= 1;
    }
    let after_time = j >= 4
        && j < i
        && chars[j - 4..j] == ['t', 'i', 'm', 'e']
        && command_position(chars, j - 4);
    command_position(chars, i) || (j > 0 && chars[j - 1] == '{') || after_time
}

/// INT-366: a `}` that closes a brace group: the list before it has ended (`;`, `&`, a newline,
/// or the close of a nested group) and the `}` is a word of its own. `{ echo a }` and `a}` do
/// not close one.
fn closes_brace_group(chars: &[char], i: usize) -> bool {
    if chars.get(i) != Some(&'}') {
        return false;
    }
    let mut j = i;
    while j > 0 && (chars[j - 1] == ' ' || chars[j - 1] == '\t') {
        j -= 1;
    }
    j > 0
        && matches!(chars[j - 1], ';' | '&' | '\n' | '}' | ')')
        && matches!(
            chars.get(i + 1),
            None | Some(' ' | '\t' | '\n' | ';' | '&' | '|' | ')' | '>' | '<')
        )
}

/// A for/while/until/if at a command position, a grouping `(`, or a brace group `{` (INT-366),
/// outside quotes.
fn line_has_compound(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let mut in_quote = false;
    let mut quote = ' ';
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && !(in_quote && quote == '\'') {
            i += 2;
            continue;
        }
        if !in_quote && (ch == '"' || ch == '\'') {
            in_quote = true;
            quote = ch;
            i += 1;
            continue;
        }
        if in_quote && ch == quote {
            in_quote = false;
            i += 1;
            continue;
        }
        if in_quote {
            i += 1;
            continue;
        }
        if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '(' {
            i += 2;
            continue;
        }
        if ch == '(' || opens_brace_group(&chars, i) {
            return true;
        }
        if command_position(&chars, i) {
            if let Some(w) = word_at(&chars, i) {
                if matches!(w, "for" | "while" | "until" | "if" | "case") {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// INT-363: the byte offset just after the last `;`, `&&` or `||` outside quotes in `s`, or 0.
/// What follows it is the command a `time` or a `|` belongs to.
fn after_last_chain_operator(s: &str) -> usize {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut in_quote = false;
    let mut quote = ' ';
    let mut cut = 0;
    let mut k = 0;
    while k < chars.len() {
        let ch = chars[k].1;
        if ch == '\\' && !(in_quote && quote == '\'') {
            k += 2;
            continue;
        }
        if !in_quote && (ch == '"' || ch == '\'') {
            in_quote = true;
            quote = ch;
        } else if in_quote && ch == quote {
            in_quote = false;
        } else if !in_quote && ch == ';' {
            cut = chars[k].0 + 1;
        } else if !in_quote && (ch == '&' || ch == '|') {
            if let Some(&(at, next)) = chars.get(k + 1) {
                if next == ch {
                    cut = at + 1;
                    k += 2;
                    continue;
                }
            }
        }
        k += 1;
    }
    cut
}

/// INT-363: does the text in front of a top-level `(` make this group one that only sh can run?
/// `time (...)` and `cmd | (...)`. `prefix` is what was read since the last `;`.
fn group_head_needs_sh(prefix: &str) -> bool {
    let tail = prefix[after_last_chain_operator(prefix)..].trim();
    tail == "time" || (tail.ends_with('|') && !tail.ends_with("||"))
}

/// INT-363: does the text after the `)` that closes a top-level group make it one that only sh can
/// run? A redirect (`>`, `>>`, `<`, `2>`, `2>&1`), a pipe `|`, or a single `&`. A `;`, `&&`, `||`
/// or the end of the line does not, because nsh already runs a bare group itself.
fn group_tail_needs_sh(chars: &[char], after: usize) -> bool {
    let mut j = after;
    while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
        j += 1;
    }
    let Some(&c) = chars.get(j) else {
        return false;
    };
    let next = chars.get(j + 1).copied();
    match c {
        '>' | '<' => true,
        '|' => next != Some('|'),
        '&' => next != Some('&'),
        d if d.is_ascii_digit() => {
            let mut k = j;
            while k < chars.len() && chars[k].is_ascii_digit() {
                k += 1;
            }
            matches!(chars.get(k), Some('>') | Some('<'))
        }
        _ => false,
    }
}

/// INT-363: the first word of every simple command in `line`, as nsh would read it: cut at
/// `;`, `&`, `|`, parens and newlines outside quotes, then skip a leading `NAME=value`, `time`,
/// `!` or a shell keyword (`if`, `then`, `do`, ...) and a redirect-only piece. Used to find the
/// words nsh runs itself before a line is handed to sh.
pub(crate) fn command_words_in(line: &str) -> Vec<String> {
    simple_commands_in(line)
        .into_iter()
        .map(|(_, w)| w)
        .collect()
}

/// INT-364: every simple command in `line` as (its text, its first word), read the way
/// command_words_in reads it -- that function is this one, keeping only the word. A piece that
/// opens `for`, `case` or `select` has no command in it (the next word is a name or a value),
/// and `esac` is skipped like `fi` and `done`.
pub(crate) fn simple_commands_in(line: &str) -> Vec<(String, String)> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut quote = ' ';
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && !(in_quote && quote == '\'') {
            cur.push(ch);
            if let Some(n) = chars.next() {
                cur.push(n);
            }
            continue;
        }
        if !in_quote && (ch == '"' || ch == '\'') {
            in_quote = true;
            quote = ch;
            cur.push(ch);
        } else if in_quote && ch == quote {
            in_quote = false;
            cur.push(ch);
        } else if !in_quote
            && ch == '&'
            && (cur.ends_with(['>', '<']) || chars.peek() == Some(&'>'))
        {
            // `2>&1`, `<&3` and `&>file` are redirects, not the end of a command
            cur.push(ch);
        } else if !in_quote && matches!(ch, ';' | '&' | '|' | '(' | ')' | '\n') {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    parts.push(cur);
    const SKIP: &[&str] = &[
        "time", "!", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "{", "}",
        "esac",
    ];
    const NO_COMMAND: &[&str] = &["for", "case", "select"];
    let mut out = Vec::new();
    for part in parts {
        // The text starts at the command: a leading `do`, `then`, `if`, `!` is not part of it.
        let mut text = part.trim();
        while let Some((w, rest)) = text.split_once(char::is_whitespace) {
            if !SKIP.contains(&w) {
                break;
            }
            text = rest.trim_start();
        }
        for tok in crate::commands::tokenize(text) {
            let is_assignment = tok
                .split_once('=')
                .map(|(n, _)| {
                    !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
                .unwrap_or(false);
            if is_assignment || SKIP.contains(&tok.as_str()) {
                continue;
            }
            let redirect_only = tok
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .starts_with(['<', '>']);
            if !redirect_only && !NO_COMMAND.contains(&tok.as_str()) {
                out.push((text.to_string(), tok));
            }
            break;
        }
    }
    out
}

/// INT-364: the guard's answer for every simple command inside `piece`, for text nsh hands to
/// sh whole (a for/while/until/if/case line, or a `( )` group with a redirect, pipe, `&` or
/// `time`), where nsh's own segmenter never sees the commands. Each is judged on its own text
/// and its policy identity, the same check the line-level guard makes. All warnings are joined
/// into one, so a yes at the prompt is a yes to everything it names; a FORBIDDEN one wins alone.
/// It reads the text as written: what sh expands at run time (`$cmd`, `eval`, `sh -c '...'`)
/// is not seen, and a command in a branch that will not run is still judged.
pub(crate) fn guard_every_command(piece: &str) -> Option<String> {
    let warnings: Vec<String> = simple_commands_in(piece)
        .into_iter()
        .filter_map(|(text, word)| safety_guard::check(&text, &policy_identity(&word)))
        .collect();
    joined_warning(warnings)
}

/// INT-365: many guard warnings as one challenge: joined with "; and ", so a yes at the prompt
/// is a yes to everything it names, and a FORBIDDEN one returned alone so it is never asked.
fn joined_warning(warnings: Vec<String>) -> Option<String> {
    if let Some(w) = warnings
        .iter()
        .find(|w| w.starts_with(safety_guard::FORBIDDEN))
    {
        return Some(w.clone());
    }
    if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("; and "))
    }
}

/// INT-365: the guard's answer for one segment run_input is about to run. The segment's own
/// first word is judged when the door did not already judge it (`judge_first`: a line of two
/// or more segments, or a piece inside a group), the same check as before. Every pipeline stage
/// after the first is judged always: the door read only the first word of the line, so
/// `echo x | dd` reached the executor with the dd never seen.
fn guard_segment(line: &str, judge_first: bool) -> Option<String> {
    let mut warnings = Vec::new();
    if judge_first {
        if let Some(word) = guard_command_word(line).map(|w| policy_identity(&w)) {
            warnings.extend(safety_guard::check(line, &word));
        }
    }
    for (text, word) in later_pipeline_stages(line) {
        warnings.extend(safety_guard::check(&text, &policy_identity(&word)));
    }
    joined_warning(warnings)
}

/// INT-365: every stage of a pipeline after the first, as (its text, its command word). The
/// stages come from the spine parser, the reader route_through_spine runs the pipeline with, so
/// the guard and the executor agree on where each stage starts; a `|` inside quotes, after a
/// backslash or inside `$( )` is not a stage, and `||` is not a pipe. The word is read from the
/// stage text the way the line-level guard reads a line (guard_command_word), so a leading
/// `NAME=value` is skipped. A line that is not one complete pipeline has no later stage here.
pub(crate) fn later_pipeline_stages(line: &str) -> Vec<(String, String)> {
    use crate::spine::ast::AstNode;
    use crate::spine::parser::ParseResult;
    let ParseResult::Complete(node) = crate::spine::parser::parse(line) else {
        return Vec::new();
    };
    let AstNode::Pipeline(pipeline) = &node.node else {
        return Vec::new();
    };
    pipeline
        .stages
        .iter()
        .skip(1)
        .filter_map(|stage| {
            let text = line.get(stage.span.start..stage.span.end)?.trim();
            guard_command_word(text).map(|word| (text.to_string(), word))
        })
        .collect()
}

/// INT-363: true when `line` holds a `( )` group that only sh can run: `time ( )`, `cmd | ( )`,
/// or `( )` followed by a redirect, a pipe or `&`. It asks split_around_compounds, so the
/// splitter that keeps such a piece whole and the engine that hands it to sh cannot disagree.
/// A `\(`, a `$( )`, a `<( )` or `>( )` and a paren inside quotes are not such a group.
pub(crate) fn line_has_sh_only_group(line: &str) -> bool {
    line_has_compound(line) && scan_compounds(line).1
}

/// INT-366: the inside of a brace group `{ ...; }` that is the whole of `line`, read by
/// scan_compounds, the same scan that kept it one piece: one piece, closed, not one sh must run,
/// and it starts with the `{`. A `{ ...; } > f`, a `{ ...; } | cmd`, a `{ a; }; b`, an
/// unclosed `{ a; b` and every `{` that is a word are None.
pub(crate) fn brace_group_body(line: &str) -> Option<&str> {
    let t = line.trim();
    let chars: Vec<char> = t.chars().collect();
    if !opens_brace_group(&chars, 0) {
        return None;
    }
    let (segments, sh_only, closed) = scan_compounds(t);
    if sh_only || !closed || segments.len() != 1 || !segments[0].1 || !t.ends_with('}') {
        return None;
    }
    Some(t[1..t.len() - 1].trim())
}

fn push_marked(segments: &mut Vec<(String, bool)>, current: &mut String, atomic: bool) {
    let seg = current.trim().to_string();
    if !seg.is_empty() {
        segments.push((seg, atomic));
    }
    current.clear();
}

/// Split on `;` outside quotes, and lift for/while/until/if and `( ... )` out as
/// atomic pieces so a later `&&` split cannot cut them.
fn split_around_compounds(line: &str) -> Vec<(String, bool)> {
    scan_compounds(line).0
}

/// split_around_compounds, whether it kept a group together for sh (INT-363), and whether every
/// region it opened was closed by the end of the line (INT-366).
fn scan_compounds(line: &str) -> (Vec<(String, bool)>, bool, bool) {
    let mut sh_only = false;
    let chars: Vec<char> = line.chars().collect();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    let mut quote = ' ';
    let mut stack: Vec<RegionCloser> = Vec::new();
    // INT-363: `unit` is true while a `( )` group that only sh can run (see line_has_sh_only_group)
    // is being collected together with its redirect, pipe, `&` or `time`. It ends at the next `;`,
    // `&&`, `||` or `&` outside quotes and parens, and the piece is marked atomic for sh.
    let mut unit = false;
    let mut group_is_procsub = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && !(in_quote && quote == '\'') {
            current.push(ch);
            if let Some(&next) = chars.get(i + 1) {
                current.push(next);
            }
            i += 2;
            continue;
        }
        if !in_quote && (ch == '"' || ch == '\'') {
            in_quote = true;
            quote = ch;
            current.push(ch);
            i += 1;
            continue;
        }
        if in_quote && ch == quote {
            in_quote = false;
            current.push(ch);
            i += 1;
            continue;
        }
        if in_quote {
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '(' {
            current.push('$');
            current.push('(');
            i += 2;
            let mut depth = 1i32;
            while i < chars.len() && depth > 0 {
                let c = chars[i];
                current.push(c);
                if c == '(' {
                    depth += 1;
                } else if c == ')' {
                    depth -= 1;
                }
                i += 1;
            }
            continue;
        }
        if unit && stack.is_empty() {
            let next = chars.get(i + 1).copied();
            let prev = if i > 0 { chars[i - 1] } else { ' ' };
            if (ch == '&' && next == Some('&')) || (ch == '|' && next == Some('|')) {
                // the chain operator is left in `current` for the next piece
                push_marked(&mut segments, &mut current, true);
                unit = false;
            } else if ch == '&'
                && next != Some('>')
                && next != Some('&')
                && !matches!(prev, '>' | '<' | '|' | '&')
            {
                current.push('&');
                push_marked(&mut segments, &mut current, true);
                unit = false;
                i += 1;
                continue;
            }
        }
        if stack.is_empty() && ch == ';' {
            push_marked(&mut segments, &mut current, unit);
            unit = false;
            i += 1;
            continue;
        }
        if stack.is_empty() && ch == '(' {
            if unit {
                current.push('(');
                stack.push(RegionCloser::Paren);
                i += 1;
                continue;
            }
            group_is_procsub = i > 0 && matches!(chars[i - 1], '<' | '>');
            if !group_is_procsub && group_head_needs_sh(&current) {
                // `time (...)` or `cmd | (...)`: the piece starts after the last `&&` or `||`
                let cut = after_last_chain_operator(&current);
                let tail = current.split_off(cut);
                push_marked(&mut segments, &mut current, false);
                current = tail;
                unit = true;
                sh_only = true;
            } else {
                push_marked(&mut segments, &mut current, false);
            }
            current.push('(');
            stack.push(RegionCloser::Paren);
            i += 1;
            continue;
        }
        if stack.is_empty() && opens_brace_group(&chars, i) {
            // INT-366: a brace group is one piece, like a `( )` group: `time { }` and
            // `cmd | { }` start a piece only sh can run, as `time (` and `cmd | (` do.
            if !unit && group_head_needs_sh(&current) {
                let cut = after_last_chain_operator(&current);
                let tail = current.split_off(cut);
                push_marked(&mut segments, &mut current, false);
                current = tail;
                unit = true;
                sh_only = true;
            } else if !unit {
                push_marked(&mut segments, &mut current, false);
            }
            current.push('{');
            stack.push(RegionCloser::Brace);
            i += 1;
            continue;
        }
        if stack.is_empty() && command_position(&chars, i) {
            if let Some(w) = word_at(&chars, i) {
                if matches!(w, "for" | "while" | "until" | "if" | "case") {
                    if !unit {
                        push_marked(&mut segments, &mut current, false);
                    }
                    let n = w.chars().count();
                    for _ in 0..n {
                        current.push(chars[i]);
                        i += 1;
                    }
                    stack.push(match w {
                        "if" => RegionCloser::Fi,
                        "case" => RegionCloser::Esac,
                        _ => RegionCloser::Done,
                    });
                    continue;
                }
            }
        }
        if !stack.is_empty() && word_start(&chars, i) {
            if let Some(w) = word_at(&chars, i) {
                match w {
                    "for" | "while" | "until" if command_position(&chars, i) => {
                        stack.push(RegionCloser::Done);
                    }
                    "if" if command_position(&chars, i) => stack.push(RegionCloser::Fi),
                    "case" if command_position(&chars, i) => stack.push(RegionCloser::Esac),
                    "done" if stack.last() == Some(&RegionCloser::Done) => {
                        stack.pop();
                    }
                    "fi" if stack.last() == Some(&RegionCloser::Fi) => {
                        stack.pop();
                    }
                    "esac" if stack.last() == Some(&RegionCloser::Esac) => {
                        stack.pop();
                    }
                    _ => {}
                }
                let finished = stack.is_empty();
                let n = w.chars().count();
                for _ in 0..n {
                    current.push(chars[i]);
                    i += 1;
                }
                if finished && !unit {
                    push_marked(&mut segments, &mut current, true);
                }
                continue;
            }
        }
        if !stack.is_empty() && opens_brace_group(&chars, i) {
            stack.push(RegionCloser::Brace);
            current.push(ch);
            i += 1;
            continue;
        }
        if stack.last() == Some(&RegionCloser::Brace) && closes_brace_group(&chars, i) {
            // INT-366: the `}` that closes a brace group; at the top it ends the piece the same
            // way a `)` does, and a redirect, pipe or `&` after it keeps the piece for sh.
            stack.pop();
            current.push(ch);
            i += 1;
            if stack.is_empty() && !unit {
                if group_tail_needs_sh(&chars, i) {
                    unit = true;
                    sh_only = true;
                } else {
                    push_marked(&mut segments, &mut current, true);
                }
            }
            continue;
        }
        if !stack.is_empty() && ch == '(' {
            stack.push(RegionCloser::Paren);
            current.push(ch);
            i += 1;
            continue;
        }
        if !stack.is_empty() && ch == ')' && stack.last() == Some(&RegionCloser::Paren) {
            stack.pop();
            current.push(ch);
            i += 1;
            if stack.is_empty() && !unit {
                if !group_is_procsub && group_tail_needs_sh(&chars, i) {
                    unit = true;
                    sh_only = true;
                } else {
                    push_marked(&mut segments, &mut current, true);
                }
            }
            continue;
        }
        current.push(ch);
        i += 1;
    }
    if !current.trim().is_empty() {
        push_marked(&mut segments, &mut current, !stack.is_empty() || unit);
    }
    if segments.is_empty() {
        segments.push((line.trim().to_string(), false));
    }
    let closed = stack.is_empty();
    (segments, sh_only, closed)
}

/// INT-097: true if `needle` appears in `line` OUTSIDE any quotes.
/// Mirrors split_semicolons' quote tracking so operators (|||, etc.) inside
/// quoted strings (grep patterns, regexes) are NOT treated as shell operators.
fn contains_outside_quotes(line: &str, needle: &str) -> bool {
    let nbytes = needle.as_bytes();
    if nbytes.is_empty() {
        return false;
    }
    let chars: Vec<char> = line.chars().collect();
    let mut in_quote = false;
    let mut quote_char = ' ';
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if !in_quote && (ch == '"' || ch == '\'') {
            in_quote = true;
            quote_char = ch;
            i += 1;
            continue;
        }
        if in_quote && ch == quote_char {
            in_quote = false;
            i += 1;
            continue;
        }
        if !in_quote {
            // try to match needle starting at i
            let mut j = 0;
            let mut k = i;
            let mut matched = true;
            for nb in needle.chars() {
                if k >= chars.len() || chars[k] != nb {
                    matched = false;
                    break;
                }
                k += 1;
                j += 1;
            }
            let _ = nbytes;
            let _ = j;
            if matched {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Split a line on && and || operators (respecting quotes)
/// Returns Vec<(cmd, operator)> where operator is None for last cmd,
/// Some(true) for && (run next if success), Some(false) for || (run next if fail)

/// INT-267: Execute commands in parallel, return labeled output
fn run_parallel(commands: &[String]) -> bool {
    use std::sync::{Arc, Mutex};
    use std::thread;
    if commands.is_empty() {
        return true;
    }
    println!("  ∴ Running {} commands in parallel...", commands.len());
    let results: Arc<Mutex<Vec<(String, bool, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let mut handles = vec![];
    for cmd in commands {
        let cmd = cmd.trim().to_string();
        if cmd.is_empty() {
            continue;
        }
        let results = Arc::clone(&results);
        let label = cmd.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        let handle = thread::spawn(move || {
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(&cmd)
                .envs(std::env::vars())
                .output();
            match output {
                Ok(o) => {
                    let success = o.status.success();
                    let mut out = String::from_utf8_lossy(&o.stdout).to_string();
                    let err = String::from_utf8_lossy(&o.stderr).to_string();
                    if !err.is_empty() {
                        out.push_str(&err);
                    }
                    results.lock().unwrap().push((label, success, out));
                }
                Err(e) => {
                    results
                        .lock()
                        .unwrap()
                        .push((label, false, format!("error: {}", e)));
                }
            }
        });
        handles.push(handle);
    }
    for handle in handles {
        let _ = handle.join();
    }
    let results = results.lock().unwrap();
    let mut all_success = true;
    for (label, success, output) in results.iter() {
        let icon = if *success { "✅" } else { "❌" };
        println!("  {} [{}]", icon, label);
        for line in output.lines() {
            println!("    {}", line);
        }
        if !success {
            all_success = false;
        }
    }
    all_success
}
/// INT-267: Parse parallel { } block -- handles both multiline and single-line

/// INT-268: Natural language translation for ? prefix
/// Pattern-based translation without LLM -- Project 0-specific rules
/// What the REPL `?` prefix decided. Finding 7 and finding 8: only Run executes, and it
/// executes through run_input; every other answer is recorded with its own status.
enum NlAnswer {
    Usage,
    Unknown,
    Declined,
    Run(String),
}

impl NlAnswer {
    /// The status and record state of a `?` line that ran nothing.
    fn outcome(&self) -> (i32, Option<&'static str>) {
        match self {
            NlAnswer::Usage => (2, None),
            NlAnswer::Unknown => (1, None),
            // Declined, as a DELETE answered no is: blocked, nothing ran.
            NlAnswer::Declined => (1, Some(crate::db::EXEC_BLOCKED)),
            NlAnswer::Run(_) => (0, None),
        }
    }
}

/// Translate a `?` query and ask before running it. End of input is a no.
fn ask_natural_language(query: &str) -> NlAnswer {
    if query.is_empty() {
        println!("  usage: ? <natural language query>");
        println!("  examples: ? show health | ? what changed today | ? deploy everything");
        return NlAnswer::Usage;
    }
    let Some((cmd, confidence)) = translate_natural_language(query) else {
        println!("  Friday doesn't know how to translate: {}", query);
        println!("  Try: core friday ask \"{}\"", query);
        return NlAnswer::Unknown;
    };
    println!(
        "  Friday translates ({:.0}% confidence):",
        confidence * 100.0
    );
    println!("    -> {}", cmd);
    print!("  Run this? (y/N): ");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    if answer.trim().to_lowercase() == "y" {
        NlAnswer::Run(cmd)
    } else {
        println!("  Cancelled");
        NlAnswer::Declined
    }
}

fn translate_natural_language(input: &str) -> Option<(String, f64)> {
    let q = input.trim().to_lowercase();
    // Rule table: (pattern_words, command, confidence)
    let rules: &[(&[&str], &str, f64)] = &[
        // Build rules
        (&["build", "core"], "cargo build -p core", 0.95),
        (&["build", "shell"], "cargo build -p novashell", 0.95),
        (&["build", "everything"], "cargo build --workspace", 0.90),
        (&["build", "workspace"], "cargo build --workspace", 0.90),
        // Deploy rules
        (&["deploy", "core"], "deploy core", 0.95),
        (&["deploy", "shell"], "ship", 0.95),
        (
            &["deploy", "everything"],
            "parallel {deploy core; deploy novashell}",
            0.85,
        ),
        // Git rules
        (
            &["what", "changed", "today"],
            "git log --since=today --oneline",
            0.90,
        ),
        (
            &["show", "changed", "today"],
            "git log --since=today --oneline",
            0.90,
        ),
        (&["recent", "commits"], "git log --oneline -10", 0.88),
        (&["last", "commit"], "git log --oneline -1", 0.92),
        // Health/status
        (&["show", "health"], "d", 0.95),
        (&["check", "health"], "d", 0.95),
        (&["system", "status"], "d", 0.90),
        (&["how", "healthy"], "d", 0.88),
        // Intent
        (&["working", "on"], "intent show --active", 0.90),
        (&["active", "intent"], "intent show --active", 0.92),
        (
            &["what", "intents"],
            "intent list --status in-progress",
            0.88,
        ),
        // File operations
        (&["find", "rust", "file"], "fsearch", 0.80),
        (&["list", "files"], "list files in .", 0.85),
        (&["show", "files"], "list files in .", 0.85),
        // Friday
        (&["friday", "status"], "core friday status", 0.95),
        (&["friday", "decisions"], "core friday decisions", 0.95),
        (
            &["friday", "self", "review"],
            "core friday self-review",
            0.92,
        ),
        // Sessions
        (&["saved", "sessions"], "session list", 0.92),
        (&["show", "sessions"], "session list", 0.90),
        // Security
        (&["security", "scan"], "core security scan", 0.92),
        (&["audit"], "cargo audit", 0.88),
        // Misc
        (&["shell", "info"], "nsh", 0.90),
        (&["nsh", "info"], "nsh", 0.90),
        (&["cheatsheet"], "cheat", 0.95),
        (&["help"], "cheat", 0.88),
        (&["parallel", "deploy"], "ship", 0.85),
    ];
    // Score each rule by how many pattern words appear in the query
    let mut best_cmd = None;
    let mut best_score: f64 = 0.0;
    let mut best_conf: f64 = 0.0;
    for (patterns, cmd, conf) in rules {
        let matches = patterns.iter().filter(|p| q.contains(**p)).count();
        if matches == 0 {
            continue;
        }
        let score = (matches as f64 / patterns.len() as f64) * conf;
        if score > best_score {
            best_score = score;
            best_conf = *conf;
            best_cmd = Some(*cmd);
        }
    }
    if best_score >= 0.6 {
        Some((best_cmd.unwrap().to_string(), best_conf))
    } else {
        None
    }
}

/// Detect and strip redirection from a command line.
/// Returns (cleaned_line, Some((path, append))) or (line, None)

/// Expand $VAR and ${VAR} references in a line.
/// Reads from shell_vars first, then std::env.

/// INT-245 #8: token-level glob expansion within an unquoted segment.
/// Extracted from the original expand_globs body; logic unchanged for parts
/// that lack quotes.

pub(crate) fn expand_vars(
    line: &str,
    vars: &std::collections::HashMap<String, String>,
    last_exit: Option<i32>,
) -> String {
    let mut result = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    while i < chars.len() {
        // INT-245: track quote state so single-quoted regions suppress $-expansion
        // (matching POSIX). Double-quoted regions DO expand variables. Outside any
        // quotes also expands.
        if chars[i] == '\'' && !in_double {
            in_single = !in_single;
            result.push(chars[i]);
            i += 1;
            continue;
        }
        if chars[i] == '"' && !in_single {
            in_double = !in_double;
            result.push(chars[i]);
            i += 1;
            continue;
        }
        if in_single {
            // Inside single quotes: no expansion at all, even $? and $$.
            result.push(chars[i]);
            i += 1;
            continue;
        }
        // INT-245 #12: POSIX backslash escape inside double quotes — only handle \$
        // here because expand_vars is the only thing that expands $. The other escapes
        // (\" \\ \`) are left alone for sh to handle, since pre-expanding them here
        // would cause double-parsing problems (sh would re-interpret unescaped quotes).
        if in_double && chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == '$' {
            result.push('$');
            i += 2;
            continue;
        }
        if chars[i] == '$' && i + 1 < chars.len() {
            i += 1;
            // INT-245: special vars $? (exit code), $$ (pid). These are not alphanumeric
            // so they would otherwise fall into the empty-name branch and print literally.
            match chars[i] {
                '?' => {
                    let code = last_exit.unwrap_or(0);
                    result.push_str(&code.to_string());
                    i += 1;
                    continue;
                }
                '$' => {
                    result.push_str(&std::process::id().to_string());
                    i += 1;
                    continue;
                }
                _ => {}
            }
            // ${VAR} form
            if chars[i] == '{' {
                i += 1;
                let start = i;
                while i < chars.len() && chars[i] != '}' {
                    i += 1;
                }
                let name: String = chars[start..i].iter().collect();
                if i < chars.len() {
                    i += 1;
                } // skip }
                let val = vars
                    .get(&name)
                    .cloned()
                    .or_else(|| std::env::var(&name).ok())
                    .unwrap_or_default();
                result.push_str(&val);
            } else {
                // $VAR form — read until non-alphanumeric/underscore
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let name: String = chars[start..i].iter().collect();
                if name.is_empty() {
                    result.push('$');
                } else {
                    let val = vars
                        .get(&name)
                        .cloned()
                        .or_else(|| std::env::var(&name).ok())
                        .unwrap_or_default();
                    result.push_str(&val);
                }
            }
        } else {
            result.push(chars[i]);
            i += 1;
        }
    }
    result
}

// Strip # comments — only at start of line or after whitespace, never inside strings
/// INT-249b: detect if a multi-line buffer is a complete shell command.
#[allow(dead_code)]

/// INT-245 #13: replace single- and double-quoted regions with spaces so they
/// don't contribute to keyword counting in is_complete_command. Caller uses this
/// to avoid sentences like "files for deploy" tripping the for/done balance
/// check and hanging fsh in continuation mode.

#[allow(dead_code)]
#[allow(dead_code)]

// INT-045: apply direnv environment for the current directory.
// Uses "direnv export json" -- a flat JSON object mapping env var names to
// string values (set) or null (unset). direnv keeps its own DIRENV_DIFF and
// DIRENV_WATCHES bookkeeping vars in that object; setting them like any other
// key is what lets stateful unload work when leaving a direnv directory.
fn apply_direnv() {
    let cwd = std::env::current_dir().unwrap_or_default();
    let output = std::process::Command::new("direnv")
        .args(["export", "json"])
        .current_dir(&cwd)
        .output();
    let out = match output {
        Ok(o) => o,
        Err(_) => return,
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed) {
        for (key, val) in map {
            match val {
                serde_json::Value::Null => std::env::remove_var(&key),
                serde_json::Value::String(s) => std::env::set_var(&key, s),
                _ => {}
            }
        }
    }
}

/// INT-201 gate 4: is this process a `-c` invocation? Read by run_external so the one-deploy-cycle
/// measurement can tell a non-interactive fallback from an interactive one.
///
/// A static rather than a parameter because run_external sits at the bottom of the ordering, and
/// threading a flag through every caller would touch far more than the thing being measured.
/// INT-201: shell UI that must not contaminate a non-interactive stdout.
///
/// `-c`'s stdout belongs to the program being run. A progress line or an assignment confirmation on
/// it turns `fsh -c 'X=1; echo $X'` into two lines where a caller expects one. The diagnostics rule
/// already decided where this goes: any non-program output from a non-interactive invocation belongs
/// on stderr, so it is still visible to someone watching a script run and invisible to a pipe.
/// BUG-298-1 / INT-201: expand a leading or mid-string `~/` against HOME.
///
/// Lifted verbatim out of the base_cmd path so the assignment path can use the SAME rule. It was
/// inline there, which is why `x=~/test` stored a literal tilde while `cat ~/test` worked -- one
/// expander, one caller, and the other path silently without it.
///
/// ⚠️ THE TWO BRANCHES ARE NOT INTERCHANGEABLE and the else is not a fallback: a leading `~/` is
/// replaced positionally, while an interior one is matched on a PRECEDING SPACE so that a path like
/// /var/tmp~/x is left alone. Kept byte-identical to the original rather than tidied, because
/// changing base_cmd behaviour while fixing assignments is the sort of thing that hides for months.
/// INT-201: a child's status as a shell reports it -- code, or 128+signal when it was killed.
///
/// `.code()` is None on Unix for a signalled process, and this codebase wrote `.unwrap_or(1)` at more
/// than ten sites, so every interrupted command answered 1 no matter which signal ended it. The `-c`
/// handler had the same defect in its own copy and was fixed on its own in 3c5220be; this is the rest
/// of the family, given one owner so the next site cannot drift.
pub(crate) fn exit_status_code(status: &std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    match status.code() {
        Some(c) => c,
        None => status.signal().map(|s| 128 + s).unwrap_or(1),
    }
}

pub(crate) fn expand_tilde(s: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    if s.starts_with("~/") {
        format!("{}{}", home, &s[1..])
    } else {
        s.replace(" ~/", &format!(" {}/", home))
    }
}

pub(crate) fn ui_line(s: String) {
    if IS_DASH_C.load(std::sync::atomic::Ordering::SeqCst) {
        eprintln!("{}", s);
    } else {
        println!("{}", s);
    }
}

pub(crate) static IS_DASH_C: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// INT-167: the boot profiler, callable from anywhere rather than only from main.
/// Its own clock starts at first use, so a mark inside run_input measures from there.
pub(crate) fn mark(what: &str) {
    // INT-207: THIS NO LONGER OWNS A CLOCK. It had a lazy OnceLock starting at first use, main()
    // had its own Instant, and runtime_init() had a third with a different prefix -- so
    // "[boot] 6ms X" and "[boot] 6ms runtime_init: Y" were measured from different zeros and could
    // not be compared. All three now emit against the one process clock observe::init() starts.
    observe::emit(observe::Event {
        level: observe::Level::Debug,
        target: observe::Target::Boot,
        message: what,
        fields: &[],
    });
}

// INT-256-EXEMPT: INT-299. The SHELL must IGNORE SIGPIPE so its own writes return EPIPE and can be handled; children get SIG_DFL restored in spawn_pipeline pre_exec. A process-wide reset here turned a visible panic into a silent fatal signal once already.
fn main() -> Result<()> {
    // INT-182 profiled startup once and INT-176 found a 643ms doctor run inside it. This is
    // the same instrument, kept: fsh -c true costs 305ms in release against bash's 3ms, and
    // 158 of those is why the suite takes 155 seconds. Env-gated, so it costs nothing when off.
    // INT-207: THE PROCESS CLOCK STARTS HERE, explicitly and as early as observation can begin.
    // A lazily-started clock reports 0ms for its own first event no matter how much work preceded
    // it, which is not a boot clock. If something above this needs measuring, this call moves up.
    observe::init();
    let boot_mark = mark;
    boot_mark("main entered");
    // INT-188: THE SHELL'S OWN SIGNAL POSTURE, ESTABLISHED ONCE, HERE.
    //
    // TTOU/TTIN/TSTP ignored so the shell cannot be suspended by its own terminal handover or
    // by a stray background read or write. This used to happen LAZILY inside give_terminal, so
    // a shell that had not yet run a foreground command was still suspendable -- found with the
    // `signals` builtin, which exists because that class of question used to cost an afternoon.
    //
    // Cheap and unconditional: it is three libc::signal calls, and a non-interactive shell
    // wanting them makes no difference to anything it does.
    crate::tty::establish_shell_signals();

    // EPIPE IS NOT A CRASH. ONE HOOK, NOT EVERY PRINT SITE.
    //
    // The comment below explains why SIGPIPE stays IGNORED here, and that ruling is right:
    // resetting it process-wide traded a visible panic for an INVISIBLE DEATH. But
    // ignoring the signal only changes HOW the failure arrives: the write returns EPIPE,
    // and `println!` PANICS on that error. Nothing handled it.
    //
    // Measured 2026-09-15: `nsh -c '? show health' | head -3` printed
    // "failed printing to stdout: Broken pipe" and a backtrace note. A shell that
    // panics when you pipe it to `head` is a shell you cannot explore with.
    //
    // nsh-test solved this for itself at INT-219 and nsh never inherited the fix.
    // The payload is matched on TWO substrings rather than the whole message, because
    // the exact wording is a std implementation detail that moves between Rust versions.
    //
    // EXIT 141 -- 128 + SIGPIPE(13) -- BECAUSE A SHELL IS NOT A TEST HARNESS.
    // nsh-test chose 2 from its own vocabulary and said so; a shell's vocabulary is
    // POSIX's, and 141 is what every other program on this machine reports when a
    // pipeline consumer closes early. A script testing for 141 should find it.
    //
    // ⚠️ AND SILENTLY -- NO MESSAGE. The consumer closing the pipe is NORMAL
    // (`| head` does it every time). `head` itself says nothing; neither does `ls.
    // nsh-test prints a TRUNCATED marker because a half-run SUITE that looks
    // complete is a wrong answer; a half-printed listing is just what `head` means.
    {
        let prior = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let msg = info.to_string();
            if msg.contains("failed printing to stdout") && msg.contains("Broken pipe") {
                std::process::exit(141);
            }
            prior(info);
        }));
    }
    boot_mark("SIGPIPE + SHLVL + identity exports done");
    // INT-299: reset SIGPIPE to SIG_DFL — prevents REPL panic on broken pipe
    // ls ~/path | head -5 would previously panic with 'failed printing to stdout'
    // SUPERSEDED. The comment above describes an Arch-era panic: fsh captured
    // external output and re-printed it, so a println into a closed stdout blew
    // up. Both pipeline stages are real children with real pipes now, and fsh
    // never writes there -- but resetting SIGPIPE process-wide bought something
    // worse than the panic it removed. When a downstream stage exits early, the
    // write to the closed pipe delivered a FATAL signal and the shell died
    // silently: `fsearch deploy | head -3` closed the terminal, and a nested fsh
    // took its parent down with it. A visible panic traded for an invisible
    // death, citing an intent (299) that no longer exists.
    //
    // SIGPIPE now stays IGNORED here (Rust's default) so fsh's own writes return
    // EPIPE, and children get SIG_DFL restored individually via pre_exec in
    // spawn_pipeline -- otherwise they inherit the ignore across exec and
    // `yes | head -3` spins forever.
    // SHLVL: a shell counts itself. Measured 2026-08-21 -- this session had
    // SHLVL=0 exported at the TOP level, inherited from the login chain, and fsh
    // never touched it. Nothing in fsh mentions SHLVL, so the zero came
    // from greetd/PAM, but a shell that does not increment leaves every child
    // computing from a wrong base: a bash launched from here would read 0, add
    // one, and believe it was the outermost shell.
    //
    // Incrementing is correct whatever arrives: login becomes 1, a nested fsh
    // becomes 2, and anything spawned below counts up from there.
    {
        let next = std::env::var("SHLVL")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0)
            .saturating_add(1);
        unsafe { std::env::set_var("SHLVL", next.to_string()) }
    }

    // NSH_SESSION_ID: INT-191 built the generator and nothing ever exported it.
    // exec.rs states the defect outright -- read in three places, set in NONE -- and
    // records the damage: term_commands holds 42,376 rows under the fallback string
    // "unknown", because a missing variable became a shared session name instead of
    // triggering creation. The engine reads this from the ENVIRONMENT, so without the
    // export the generator and its readers never met.
    //
    // Unconditional, not set-if-absent: each fsh process IS a session, so a nested
    // shell earns its own id and anything it spawns is correctly attributed to it.
    // INT-167 P0a -- three existing readers start working the moment this is written.
    unsafe { std::env::set_var("NSH_SESSION_ID", crate::exec::session_id()) }

    // WHO AM I -- the BASH_VERSION pattern. A harness must be able to ASK the shell
    // which binary it reached, instead of trusting the path it passed. fsh-test could
    // not, and run_fsh's own doc records what that cost: a green suite read from a
    // shell that did not contain the change being tested.
    unsafe {
        std::env::set_var("NSH_VERSION", env!("CARGO_PKG_VERSION"));
        std::env::set_var("NSH_BUILD", crate::exec::build_identity());
    }

    // Spawn REPL with 64MB stack — prevents stack overflow in deep command chains
    // INT-299: -c flag -- fsh -c "cmd" runs non-interactively and exits
    {
        boot_mark("args collected");
        let args: Vec<String> = std::env::args().collect();
        // ⚠️ ONE HANDLER, MERGED FROM TWO (2026-08-03). A second copy lived in repl_main and
        // differed in three ways that mattered: it searched the args for `-c` rather than
        // requiring position 1, it used `/bin/sh` rather than PATH, and it exited 0 on a missing
        // operand. The tolerant search is kept because `-l ... -c` is a legitimate POSIX
        // invocation -- INT-299's comment cited `exec -l '$SHELL' -c ...` from a niri session that
        // no longer exists, but removing a guard because today's config does not need it is how
        // the next person gets locked out.
        //
        // ⚠️ STALE CLAIM DELETED 2026-09-06. This comment said, in double-warning capitals, that
        // the handler delegates to sh and so has no aliases, no spine router, no digit guard and no
        // job table. THAT STOPPED BEING TRUE at INT-201 gate 4 -- see the handler below, which calls
        // the SAME run_input the REPL calls, and the guard block above it. The text survived its own
        // fix and was copied outward: into the `spine conform` deprecation message (USER-FACING) and
        // into AGENTS.md, which carried a line whose only job was to say this comment is wrong.
        //
        // ⚠️ MEASURED 2026-09-06, and the first reading of it was WRONG:
        //   cd /tmp && nsh -c "echo test > 0.5"                 -> writes a file named 0.5
        //   cd /tmp && NSH_SPINE=0 nsh -c "echo test > 0.5"     -> refused; echo prints the text
        // This is NOT the spine missing legacy's digit guard. The spine HAS it --
        // ParseError::ComparisonNotRedirect, parser.rs:278 -- and deliberately narrowed it: the
        // guard fires only when a value verb or source appeared earlier in the line, so
        // `where cpu > 0.5` is a comparison while `echo test > 0.5` is an ordinary redirect,
        // as in bash. The reasoning is written at parser.rs:250. LEGACY is the over-broad one.
        //
        // ⚠️ WHAT IS ACTUALLY WRONG IS THE INSTRUMENT. `spine migrate` files this under
        // "unexpected: io: spine redirects, legacy does not" -- 52 rows, its largest single shape --
        // while ALSO reporting 24 rows as "deliberate divergence". compare.rs:127 is mechanical by
        // design: it compares rendered IoPlans and cannot see WHY legacy declined, so a ruled
        // improvement and a real defect share one bucket. compare.rs:123 warns about exactly this.
        // Those 52 rows are not a defect count and should not be read as one.
        boot_mark("reached -c handler");
        // --version and --help, because every tool has them and fsh had neither. Measured
        // 2026-08-22: `fsh --version` started an interactive shell and printed a banner,
        // which reads as broken on first contact -- and on another machine that IS first
        // contact. bash, zsh, fish and core all answer both.
        //
        // Placed ABOVE the -c handler: these exit before any runtime is built, so they cost
        // nothing and work even when 0-Core is absent.
        if args.iter().any(|a| a == "--version" || a == "-V") {
            println!("NovaShell {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        if args.iter().any(|a| a == "--help") {
            println!(
                "NovaShell {} -- speaks human first, UNIX as fallback",
                env!("CARGO_PKG_VERSION")
            );
            println!();
            println!("  nsh                 start an interactive shell");
            println!("  nsh -c COMMAND      run COMMAND and exit");
            println!("  nsh --version       print the version");
            println!("  nsh --help          print this");
            println!();
            // INT-207: NSH_TRACE and NSH_SPINE_TRACE are gone, replaced by ONE selector.
            // The help is the shell's public account of its own instruments, so a variable named
            // here that no longer exists sends the one person most likely to try it into silence.
            println!("  NSH_OBSERVE=TARGETS  trace the shell: router, lexer, expansion,");
            println!("                       executor, jobs, boot -- comma-separated, or all");
            println!("  NSH_OBSERVE_LEVEL=L  trace, debug (default), info, warn");
            println!("  NSH_BOOT_PROFILE=1  report startup and per-command timings");
            println!("  NSH_SPINE=0         route through the legacy executor");
            println!(
                "  NSH_KEEP_CWD=1      stay in the directory nsh was spawned in, HOME included"
            );
            println!(
                "                      default: HOME goes to ~/0-core, any other directory is kept"
            );
            return Ok(());
        }
        if let Some(c_pos) = args.iter().position(|a| a == "-c") {
            // ⚠️ A MISSING OPERAND IS A USAGE ERROR, NOT A SUCCESS. This exited 0, so `fsh -c` with
            // nothing after it reported that a command nobody supplied had run fine. bash exits 2
            // with a message and so does this now.
            let Some(cmd_str) = args.get(c_pos + 1) else {
                eprintln!("nsh: -c requires an argument");
                std::process::exit(2);
            };
            // ⭐ INT-201 GATE 4: `-c` EXECUTES fsh, NOT sh.
            //
            // This delegated the whole string to /bin/sh, so nothing fsh does applied to it: no
            // aliases, no spine router, no digit guard, no job table. The suite was structurally
            // blind to every bug below the router for months because it knocked on this door.
            //
            // It now calls the SAME run_input the REPL calls -- the same function, not a copy of the
            // ordering. Duplicating it here is the second-orderer problem this change exists to
            // prevent.
            //
            // ⚠️ NO `-c` FALLBACK, DELIBERATELY. The chain is run_input -> routing -> engine ->
            // run_external -> sh, so the delegation already has an owner one layer down. A second
            // one here would be another escape path rather than instrumentation of the first.
            //
            // ★ THE CWD REQUIREMENT IS MET BY CONSTRUCTION: this never reaches repl_main, so the
            // repo-home default never runs and the caller's directory is simply inherited.
            boot_mark("entering -c branch");
            IS_DASH_C.store(true, std::sync::atomic::Ordering::SeqCst);
            let cmd_str = cmd_str.clone();
            let RuntimeInit {
                db,
                cfg,
                applied: _,
                diagnostics,
                degraded,
            } = runtime_init()?;
            if let Some(why) = &degraded {
                eprintln!("{}", degraded_notice(why));
            }
            // Diagnostics on stderr: stdout belongs to the program, which is what keeps
            // `fsh -c 'echo hi' | wc -l` answering 1.
            match &diagnostics {
                Ok(errs) => {
                    for e in errs {
                        eprintln!("{}", e);
                    }
                }
                // INT-192: an unreadable config is reported, not read as clean.
                Err(skip) => eprintln!("{}", skip),
            }
            let core_root = db.core_root();
            let mut engine = crate::engine::Engine::new(db, core_root, cfg.before_rules);
            let mut job_table = jobs::JobTable::new();
            let mut shown: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut last_intent: Option<String> = None;
            // ⭐ THE GUARD IS ON THIS DOOR TOO. It was REPL-only, so `nsh -c 'rm -rf /etc'`
            // ran ungated while the same line typed at a prompt was challenged. The comment at
            // the REPL site said "BEFORE any execution path" and that was false for this one.
            //
            // ⚠️ THE CALL IS COPIED, NOT MOVED, and the REPL site says why: alias expansion lives
            // inside run_input, so a guard placed there would sit BELOW the multi-line branch and
            // leave a pasted block unguarded -- a property INT-196 M8 proved holds today. Moving
            // it would trade a covered path for this one. Two callers, one policy module.
            //
            // Same three steps as the REPL, in the same order: expand a COPY, derive the word
            // from the expansion, judge the expansion. INT-197 is why the expanded line is what
            // gets judged rather than the typed one.
            //
            // ⚠️ STILL NOT PER-SEGMENT. `a && zap` expands only the first word here, exactly as
            // at the REPL. Closing that needs a ruling on who owns segment enumeration, because
            // a second segmenter inside the security boundary can disagree with the executor.
            {
                let guard_line = engine.expand_aliases(&cmd_str);
                if let Some(word) = guard_command_word(&guard_line).map(|w| policy_identity(&w)) {
                    if let Some(warning) = safety_guard::check(&guard_line, &word) {
                        if !safety_guard::challenge_gate(&warning) {
                            // Finding 7: refused on this door too is an outcome: blocked.
                            crate::record::line(&mut engine, &cmd_str, |e| e.set_blocked());
                            std::process::exit(1);
                        }
                    }
                }
            }
            boot_mark("about to run_input");
            let _ = run_input(
                &mut engine,
                &cmd_str,
                &mut job_table,
                &mut shown,
                &mut last_intent,
                0,
            );
            boot_mark("run_input returned");
            std::process::exit(engine.last_exit().unwrap_or(0));
        }
    }
    // INT-092 Phase 3: --refresh-cheatsheet rebuilds command_registry and exits.
    // Called by ship after it ships nsh, so the cheatsheet never refossilizes.
    {
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--refresh-cheatsheet") {
            let db_path = zero_core::paths::state_db();
            match rusqlite::Connection::open(&db_path) {
                Ok(conn) => match cheatsheet_tui::refresh_registry(&conn) {
                    Ok(stats) => {
                        println!(
                            "  🔄 cheatsheet refreshed: {} aliases, {} builtins, {} keybinds synced",
                            stats.aliases, stats.builtins, stats.keybinds
                        );
                        std::process::exit(0);
                    }
                    Err(e) => {
                        eprintln!("  ✗ cheatsheet refresh failed: {}", e);
                        std::process::exit(1);
                    }
                },
                Err(e) => {
                    eprintln!("  ✗ could not open state.db: {}", e);
                    std::process::exit(1);
                }
            }
        }
    }

    let repl = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .name("nsh-repl".into())
        .spawn(|| repl_main())?;
    // INT-290: the thread has inherited an open mask; this thread now leaves SIGHUP to it.
    block_hangup_on_this_thread();
    // F-0096: A PANIC ON THE REPL THREAD ENDS THE PROCESS WITH 101, the status the bash handoff
    // falls back on. It used to come back from here as an ordinary error and end the process with
    // 1, so a REPL panic ended the bash session and closed the window instead of landing in bash.
    // The message is written without a macro that panics: a panic is likely to mean the terminal
    // is gone, and a failed write here must not turn 101 into 1 again.
    const REPL_PANIC_STATUS: i32 = 101;
    match repl.join() {
        Ok(result) => result,
        Err(_) => {
            let _ =
                std::io::Write::write_all(&mut std::io::stderr(), b"Error: REPL thread panicked\n");
            std::process::exit(REPL_PANIC_STATUS)
        }
    }
}

/// INT-286: is this read error the kernel saying the terminal is no longer this shell's?
/// rustyline reports EIO as Io (an io::Error) or as Errno (a nix errno). Both are checked by
/// number, so the test does not depend on which nix version rustyline links.
fn is_eio(e: &ReadlineError) -> bool {
    match e {
        ReadlineError::Io(err) => err.raw_os_error() == Some(libc::EIO),
        ReadlineError::Errno(errno) => *errno as i32 == libc::EIO,
        _ => false,
    }
}

/// INT-290: the terminal hung up (a closed window). The handler only sets a flag and wakes the
/// REPL thread; everything else happens on the REPL thread, in the exit path.
static HANGUP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// INT-290: where the hang-up handler tells the watcher thread (the write end of a pipe), and
/// whether the REPL thread is inside rl.readline() right now.
static WAKE_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
static IN_READLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The handler does two async-signal-safe things: set the flag, write one byte to the pipe.
extern "C" fn on_sighup(_: libc::c_int) {
    HANGUP.store(true, std::sync::atomic::Ordering::SeqCst);
    let fd = WAKE_FD.load(std::sync::atomic::Ordering::SeqCst);
    if fd >= 0 {
        let b: u8 = 1;
        unsafe {
            libc::write(fd, &b as *const u8 as *const libc::c_void, 1);
        }
    }
}

fn sigint_has_handler() -> bool {
    unsafe {
        let mut cur: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &mut cur) == 0
            && cur.sa_sigaction != libc::SIG_DFL
            && cur.sa_sigaction != libc::SIG_IGN
    }
}

/// INT-290: wakes a read that the hang-up flag alone cannot. rustyline blocks in read(2) and only
/// looks at its own signal pipe when that read returns EINTR, which only its own SIGINT handler
/// (installed without SA_RESTART, and only while a line is being read) both fills and causes.
/// Sent from here, after the SIGHUP handler has returned, SIGINT is a separate event, so the
/// read is not restarted. It is sent only while the REPL thread is in readline and only while a
/// SIGINT handler exists, so a foreground job never gets one and the default action never runs.
fn hangup_watcher(rd: libc::c_int, tid: usize) {
    unsafe {
        let mut all: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::pthread_sigmask(libc::SIG_BLOCK, &all, std::ptr::null_mut());
        let mut b = [0u8; 1];
        loop {
            let n = libc::read(rd, b.as_mut_ptr() as *mut libc::c_void, 1);
            if n == 1 {
                break;
            }
            if n == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                return;
            }
        }
    }
    let mut sent = false;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(25));
        if IN_READLINE.load(std::sync::atomic::Ordering::SeqCst) {
            if sigint_has_handler() {
                unsafe {
                    libc::pthread_kill(tid as libc::pthread_t, libc::SIGINT);
                }
                sent = true;
            }
        } else if sent {
            return;
        }
    }
}

/// INT-290: take SIGHUP ourselves, on the REPL thread's behalf. Called once, from repl_main,
/// only for a shell that owns its terminal, so `nsh -c` and scripts keep the default action.
fn install_hangup_handler() {
    let tid = unsafe { libc::pthread_self() } as usize;
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } == 0 {
        WAKE_FD.store(fds[1], std::sync::atomic::Ordering::SeqCst);
        let rd = fds[0];
        let _ = std::thread::Builder::new()
            .name("nsh-hup".into())
            .spawn(move || hangup_watcher(rd, tid));
    }
    unsafe {
        libc::signal(libc::SIGHUP, on_sighup as *const () as libc::sighandler_t);
    }
}

/// INT-290: the main thread only waits for the REPL thread. Blocking SIGHUP on it means the
/// kernel's process-directed SIGHUP can only be delivered to the REPL thread, so the flag is set
/// on that thread before its read can fail with EIO, and EIO never beats the flag.
fn block_hangup_on_this_thread() {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGHUP);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

fn hangup_seen() -> bool {
    HANGUP.load(std::sync::atomic::Ordering::SeqCst)
}

/// INT-290: end the way bash ends on a hang-up: the signal itself, with its default action, so
/// the parent sees signal 1 and not an exit code.
fn raise_hangup() -> ! {
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_DFL);
        libc::raise(libc::SIGHUP);
    }
    std::process::exit(129);
}

/// INT-290: the hang-up line in nsh_exit_log(), INT-286's format with error=SIGHUP. Unlike
/// record_gave_up it never writes to stderr: the terminal is dead and a write there can panic.
fn record_hangup() {
    use std::io::Write;
    let path = zero_core::paths::nsh_exit_log();
    let tty = std::fs::read_link("/proc/self/fd/0")
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "?".to_string());
    let line = format!(
        "{} pid={} tty={} eio_retries=0 error=SIGHUP\n",
        chrono::Local::now().to_rfc3339(),
        std::process::id(),
        tty
    );
    let _ = path
        .parent()
        .map(std::fs::create_dir_all)
        .unwrap_or(Ok(()))
        .and_then(|_| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
        })
        .and_then(|mut f| f.write_all(line.as_bytes()));
}

/// INT-286: one line in nsh_exit_log() saying why this shell stopped reading its terminal.
/// Best effort: a record that cannot be written is said on stderr, and the shell still exits 74.
fn record_gave_up(e: &ReadlineError, eio_retries: u32) {
    use std::io::Write;
    let path = zero_core::paths::nsh_exit_log();
    let tty = std::fs::read_link("/proc/self/fd/0")
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "?".to_string());
    let line = format!(
        "{} pid={} tty={} eio_retries={} error={}\n",
        chrono::Local::now().to_rfc3339(),
        std::process::id(),
        tty,
        eio_retries,
        e
    );
    let written = path
        .parent()
        .map(std::fs::create_dir_all)
        .unwrap_or(Ok(()))
        .and_then(|_| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
        })
        .and_then(|mut f| f.write_all(line.as_bytes()));
    if let Err(err) = written {
        eprintln!(
            "nsh: could not record why it stopped in {}: {}",
            path.display(),
            err
        );
    }
}

/// Everything the fsh LANGUAGE needs in order to execute correctly, and nothing an interactive
/// session wants. INT-200.
///
/// ★ THE BOUNDARY THIS ENCODES: a shell start used to mean "begin an interactive session", with no
/// other option available -- the clearest evidence being that startup changes the working directory
/// to the repo root. Correct when you are opening a terminal; fatal for `fsh -c 'pwd'`, which
/// must inherit the caller's directory. Splitting the two is what lets one binary mean one
/// language without every non-interactive invocation paying for a prompt it will never draw.
///
/// ⚠️ THIS FUNCTION PRINTS NOTHING. It returns what it did and lets the caller announce it, because
/// any non-program output from a non-interactive invocation belongs on stderr and only the front
/// end knows which front end it is.
///
/// ⚠️ NOT HERE, ON PURPOSE: the cwd change, direnv, the welcome banner, the health refresh, session
/// bookkeeping, the two startup subprocesses, the line editor, history and keybinds.
struct RuntimeInit {
    db: db::StateDb,
    cfg: config::ShellConfig,
    applied: config::ApplyReport,
    diagnostics: zero_core::check::Checked<Vec<String>>,
    /// F-0097: why state.db could not be used, when this run is on a temporary database.
    degraded: Option<String>,
}

/// F-0097: the one line a caller prints when runtime_init fell back to a temporary database.
/// A shell that cannot read its history still owes the user a prompt, and the user a reason.
fn degraded_notice(why: &str) -> String {
    format!(
        "  {} state.db is unusable ({}); history and session memory last only for this session. The file was left untouched.",
        colored::Colorize::bright_yellow("!"),
        why
    )
}

/// Printed when history still will not save after the retries in
/// `StateDb::save_history_entry`. The database in the suggested command is
/// whatever `zero_core::paths::state_db` returns. That function is the only
/// place a state.db path is decided; a hardcoded `runtime/state.db` is wrong
/// once `runtime_dir` prefers `~/.local/state/zero`.
fn history_save_retry_hint(err: &impl std::fmt::Display) -> String {
    format!(
        "warning: history save failed after retry ({}): consider running: sqlite3 {} \"PRAGMA wal_checkpoint(TRUNCATE)\"",
        err,
        zero_core::paths::state_db().display()
    )
}

/// The hint names the database `state_db()` resolves, not a hardcoded runtime path.
#[cfg(test)]
mod history_save_hint_tests {
    use super::history_save_retry_hint;

    #[test]
    fn hint_uses_state_db_path() {
        let db = zero_core::paths::state_db().display().to_string();
        let hint = history_save_retry_hint(&"busy");
        assert_eq!(
            hint,
            format!(
                "warning: history save failed after retry (busy): consider running: sqlite3 {db} \"PRAGMA wal_checkpoint(TRUNCATE)\""
            )
        );
        let src = include_str!("main.rs");
        assert!(
            src.contains("eprintln!(\"{}\", history_save_retry_hint("),
            "the history-save failure must print history_save_retry_hint"
        );
        let hardcoded = concat!("~/", "0-core/runtime/state.db");
        assert!(
            !src.contains(hardcoded),
            "the history hint must not hardcode a state.db path"
        );
    }
}

fn runtime_init() -> Result<RuntimeInit> {
    // INT-207: was a third clock with its own zero and a "runtime_init:" prefix. The prefix is
    // kept in the message so the stage is still named, but the NUMBER now shares one origin with
    // every other boot mark, which is what makes them comparable.
    let mark = |what: &str| crate::mark(&format!("runtime_init: {}", what));
    // F-0097: an unusable state.db no longer ends the process. Under the bash handoff an end
    // with any status outside 101, 132, 134, 135 and 139 exits bash, so the terminal would close
    // with no prompt. The file is left exactly as it was; nothing here writes to it.
    let (db, degraded) = match db::StateDb::open() {
        Ok(db) => (db, None),
        Err(e) => (db::StateDb::open_in_memory()?, Some(format!("{:#}", e))),
    };
    mark("db open");
    let created = config::ensure_default();
    mark("ensure_default");
    let cfg = config::load();
    mark("config load");
    // ⚠️ ORDER IS LOAD-BEARING: `apply` WRITES shell_aliases, and the command registry READS it.
    let applied = config::apply(&cfg, &db, !created);
    mark("config apply (writes shell_aliases)");
    // Diagnostics, not control flow -- validate reports on the runtime, it does not change it.
    let diagnostics = config::validate();
    mark("validate");
    Ok(RuntimeInit {
        db,
        cfg,
        applied,
        diagnostics,
        degraded,
    })
}

/// INT-206: may the shell stay in the directory it was SPAWNED in?
///
/// fsh starts in the repo home on purpose, and restores its last directory on purpose. Both are
/// deliberate and neither is being removed. What was missing is a way OUT: a harness that spawns fsh
/// with a chosen working directory had no way to make that stick, so fsh-test asked for /tmp and
/// silently got the repository -- which is how two conformance files came to be written into it on
/// every run.
///
/// ⚠️ AN EXPLICIT SIGNAL IS THE ONLY HONEST MECHANISM HERE. A spawned process cannot tell a chosen
/// working directory from an inherited one, and the obvious heuristic -- honour it unless this is an
/// interactive login shell -- does not work either, because fsh-test drives a REAL PTY, so stdin is
/// a terminal inside the harness too.
///
/// Defaults to false: unset, the startup rule in cwd::startup_dir decides (INT-301).
fn keep_launch_cwd() -> bool {
    std::env::var("NSH_KEEP_CWD")
        .map(|v| v != "0")
        .unwrap_or(false)
}

/// INT-201 gate 4: the ONE implementation of input -> routing -> execution ordering.
///
/// Extracted from repl_main VERBATIM -- the ordering and behaviour are unchanged, and the
/// INT-196 derivations moved with it rather than being cleaned on the way. That separation is
/// deliberate: cleaning them here would smuggle a different change into this one.
///
/// WHY IT EXISTS AT ALL: `-c` needs something to call. The alternative was duplicating this
/// ordering for the non-interactive door, which is the second-orderer problem INT-171, INT-193
/// and INT-196 all exist to eliminate. Moving it costs nothing; duplicating it costs the
/// invariant.
///
/// The engine is the eventual owner. It is not the owner yet because four main.rs free
/// functions -- split_into_segments, detect_redirect, expand_vars and
/// friday_next_cmd_hint -- would have to cross the crate boundary in the same change.
/// Finding 10: what a typed line asks of history.
#[derive(Debug, PartialEq)]
enum HistoryRef {
    /// Not `!!` or `!pattern`: the line runs as typed.
    NotARef,
    /// The command it names, to run.
    Found(String),
    /// It names nothing, or only a line stored with its secret removed. The message says which.
    Refused(String),
}

/// Finding 10: resolve `!!` and `!pattern` for running only; the history row keeps what was typed.
/// This session's lines come first, newest first, as bash keeps them: they are the lines as run,
/// held in memory and never written. Older lines come from shell_history, where a secret is
/// stored redacted (finding 9), so a line that lost its secret is refused rather than run with
/// `***` in its place.
fn resolve_history_ref(
    typed: &str,
    session_lines: &[String],
    db: &crate::db::StateDb,
) -> HistoryRef {
    let t = typed.trim();
    let (found, missing) = if t == "!!" {
        (
            session_lines
                .last()
                .cloned()
                .or_else(|| db.get_last_command()),
            "  nsh: no previous command".to_string(),
        )
    } else if t.starts_with('!') && t.len() > 1 && !t.starts_with("!!") {
        let pattern = &t[1..];
        (
            session_lines
                .iter()
                .rev()
                .find(|l| l.contains(pattern))
                .cloned()
                .or_else(|| db.get_command_matching(pattern)),
            format!("  nsh: no history match for: {}", pattern),
        )
    } else {
        return HistoryRef::NotARef;
    };
    match found {
        None => HistoryRef::Refused(missing),
        Some(cmd) if !session_lines.contains(&cmd) && crate::db::holds_redacted_secret(&cmd) => {
            HistoryRef::Refused(format!(
                "  nsh: `{}` had a secret removed when it was stored -- type it again",
                cmd
            ))
        }
        Some(cmd) => HistoryRef::Found(cmd),
    }
}

/// The chain mark. None is a skipped part. Colour is applied by the caller.
fn chain_part_line(n: usize, total: usize, text: Option<&str>) -> String {
    match text {
        None => format!("  [{n}/{total}] skipped"),
        Some(body) => format!("  [{n}/{total}] {body}"),
    }
}

pub(crate) fn run_input(
    engine: &mut crate::engine::Engine,
    line: &str,
    job_table: &mut jobs::JobTable,
    shown_friday_suggestions: &mut std::collections::HashSet<String>,
    last_friday_intent: &mut Option<String>,
    session_commands: usize,
) -> crate::engine::SegmentOutcome {
    let segments: Vec<(String, Option<bool>)> = split_into_segments(&line);
    // INT-201 ownership: owned by the current command line execution.
    // Tracks &&/|| chaining state and is reset for each input line, so it is
    // deliberately NOT engine state -- it never outlives one line.
    let mut prev_op: Option<bool> = None;
    let segment_count = segments.len();
    if segment_count > 2 {
        ui_line(format!(
            "  {} {} commands",
            "○".bright_cyan(),
            segment_count
        ));
    }
    for (seg_idx, (segment, op)) in segments.iter().enumerate() {
        // INT-307: restore power profile after compilation
        if seg_idx == 0 {
            if let Ok(prev) = engine.db().conn.query_row(
                "SELECT value FROM shell_state WHERE key = 'power_profile_prev'",
                [],
                |r| r.get::<_, String>(0),
            ) {
                if !prev.is_empty() {
                    let _ = std::process::Command::new("powerprofilesctl")
                        .args(["set", &prev])
                        .status();
                    let _ = engine.db().conn.execute(
                                    "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('power_profile', ?1)",
                                    rusqlite::params![prev],
                                );
                    let _ = engine.db().conn.execute(
                        "DELETE FROM shell_state WHERE key = 'power_profile_prev'",
                        [],
                    );
                    eprintln!("  Friday: restored {} profile", prev);
                }
            }
        }
        let mut _children_pre: Vec<std::process::Child> = Vec::new(); // ensures children is fresh each segment iteration

        // INT-169: THE SKIP DECISION -- all that remains of the boolean-chain
        // branch that used to live here. It ran its OWN reduced dispatch, so a chained
        // command never reached variable expansion, alias resolution, `export`, the
        // spine router, or any of the ~1,100 lines below. `cd` had been hand-patched
        // into it and worked; nothing else was. Splitting on `&&` now happens ABOVE the
        // loop, so each part flows through the SAME path a standalone command does and
        // the duplication is gone rather than relocated.
        //
        // The operator belongs to the part BEFORE it, so the decision uses the PREVIOUS
        // part's operator against the previous result: `&&` runs on success, `||` on
        // failure. `prev_op` is updated before either branch, because the tail below has
        // its own early exits and would otherwise skip the update.
        //
        // ⚠️ `;` needs no special case: split_logical gives the last part of each
        // semicolon group `None`, so the chain resets at every boundary by construction.
        // ★ THE SINGLE SOURCE OF TRUTH FOR FLOW, inherited from INT-171 gate 5. That gate put it
        // in CommandResult::is_failure() after bug 968c7be5, where a failure returned a non-Error
        // variant and a scattered inline check read it as success. The method is gone -- this was
        // its only caller -- but the RULE it existed to enforce is not: whether a command failed
        // is decided in ONE place, and that place is now `last_exit_code`, which is also what `$?`
        // reports and what bash consults for the same decision. Do NOT re-derive success from a
        // result variant at another call site; that divergence IS the bug 968c7be5 was.
        if engine.chain_skips(prev_op) {
            if segment_count >= 2 {
                ui_line(format!(
                    "{}",
                    chain_part_line(seg_idx + 1, segment_count, None).dimmed()
                ));
            }
            prev_op = *op;
            continue;
        }
        if segment_count > 2 {
            ui_line(format!(
                "{}",
                chain_part_line(seg_idx + 1, segment_count, Some(segment)).dimmed()
            ));
        }
        prev_op = *op;
        // Findings 6 to 14 and 23: the record owner opens this segment's row before anything
        // can claim it and closes it once, from the engine, however run_segment returns.
        let outcome = crate::record::segment(engine, segment, |engine| {
            run_segment(
                engine,
                segment,
                segment_count,
                job_table,
                shown_friday_suggestions,
                last_friday_intent,
            )
        });
        if let crate::engine::SegmentOutcome::ExitShell = outcome {
            return outcome;
        }
        let _ = session_commands;
    }
    crate::engine::SegmentOutcome::Next
}

/// A directory this process may use for yazi: a real directory, not a symlink,
/// owned by us, mode 0700. `symlink_metadata` does not follow a link.
fn yazi_dir_is_ours(dir: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    let kind = meta.file_type();
    kind.is_dir()
        && !kind.is_symlink()
        && meta.uid() == unsafe { libc::getuid() }
        && (meta.mode() & 0o777) == 0o700
}

fn yazi_slot() -> &'static std::sync::Mutex<std::path::PathBuf> {
    use std::sync::{Mutex, OnceLock};
    static HELD: OnceLock<Mutex<std::path::PathBuf>> = OnceLock::new();
    HELD.get_or_init(|| Mutex::new(std::path::PathBuf::new()))
}

/// The cwd file inside a private directory this process created. Empty when no
/// safe directory could be made, and yazi then runs without --cwd-file.
fn yazi_cwd_file() -> std::path::PathBuf {
    let mut held = yazi_slot().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(dir) = held.parent() {
        if yazi_dir_is_ours(dir) {
            return held.clone();
        }
    }
    let Some(file) = yazi_cwd_create() else {
        *held = std::path::PathBuf::new();
        return std::path::PathBuf::new();
    };
    *held = file.clone();
    file
}

/// The next free `nsh-yazi-<pid>-<n>`. An existing path is never trusted:
/// `create` refuses it, including a symlink, and the next counter is tried.
fn yazi_cwd_create() -> Option<std::path::PathBuf> {
    for n in 0..100 {
        let path = std::env::temp_dir().join(format!("nsh-yazi-{}-{n}", std::process::id()));
        if std::fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        let mut builder = std::fs::DirBuilder::new();
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
        match builder.create(&path) {
            Ok(()) => {
                if yazi_dir_is_ours(&path) {
                    return Some(path.join("cwd"));
                }
                let _ = std::fs::remove_dir(&path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                eprintln!(
                    "yazi cwd directory could not be created ({e}); continuing without --cwd-file"
                );
                return None;
            }
        }
    }
    eprintln!("yazi cwd directory could not be created; continuing without --cwd-file");
    None
}

/// Remove the cwd file and directory only when they are still the ones this
/// process created. A symlink is not followed and not removed.
pub(crate) fn yazi_cwd_clear(path: &std::path::Path) {
    let mut held = yazi_slot().lock().unwrap_or_else(|e| e.into_inner());
    if path.as_os_str().is_empty() || held.as_path() != path {
        return;
    }
    let Some(dir) = path.parent() else {
        *held = std::path::PathBuf::new();
        return;
    };
    if !yazi_dir_is_ours(dir) {
        *held = std::path::PathBuf::new();
        return;
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            *held = std::path::PathBuf::new();
            return;
        }
        let _ = std::fs::remove_file(path);
    }
    if yazi_dir_is_ours(dir) {
        let _ = std::fs::remove_dir(dir);
    }
    *held = std::path::PathBuf::new();
}

/// One segment of run_input. Findings 6 to 14 and 23: it records nothing itself; the record
/// owner (record.rs) wraps it. Every early return is `Next` (the old loop `continue`) or
/// `ExitShell`.
#[allow(clippy::too_many_arguments)]
fn run_segment(
    mut engine: &mut crate::engine::Engine,
    segment: &str,
    segment_count: usize,
    mut job_table: &mut jobs::JobTable,
    mut shown_friday_suggestions: &mut std::collections::HashSet<String>,
    mut last_friday_intent: &mut Option<String>,
) -> crate::engine::SegmentOutcome {
    let line = segment;
    // INT-191: the USER BOUNDARY, captured once and never mutated. Everything
    // below rebinds `line` -- vars, subshells, globs, then aliases -- and Rust
    // shadowing creates NEW bindings rather than rewriting this one, so this value
    // survives intact to the execution boundary.
    // ⚠️ Deliberately NOT named `original_line`: that name is already taken at ~2472
    // by a value captured AFTER all four expansions, and its drift from "original"
    // to "original relative to what follows" is the exact confusion this records
    // against. `raw` means exactly what the user typed, including any FOO=1 prefix,
    // because that is what the ExecContext field it feeds is documented to hold.
    let raw_line = segment.to_string();
    // INT-167 P0 / INT-191 / finding 7: the lifecycle row is opened above every path that can
    // claim the segment, by the record owner (record.rs) in run_input, before this runs.
    // The timer feeds record_timing on the spine path.
    let spine_timer = std::time::Instant::now();
    // INT-322 Phase 4: auto-snapshot before destructive commands
    {
        // INT-195: canonical, quote-aware derivation. `"rmdir" /path` used to
        // present `"rmdir`, which is absent from the destructive list below, so NO
        // snapshot was captured. Witnessed on gen 432 against command_snapshots:
        // the bare form produced auto-rmdir, the quoted form produced no row.
        let snap_word = commands::command_word(line);
        let _snap_tok = snap_word.as_str();
        let _is_destructive = [
            "rm",
            "rmdir",
            "mv",
            "deploy",
            "cicomplete",
            "dc",
            "sudo",
            "dd",
        ]
        .contains(&_snap_tok)
            || (_snap_tok == "git" && (line.contains(" push") || line.contains(" reset")));
        if _is_destructive {
            let _iid = engine.db().get_focus_intent();
            engine.db().capture_snapshot(line, _iid.as_deref());
        }
        // INT-307 Phase 2: Friday power switching on compilation
        {
            let _compile_tok_owned = commands::command_word(line);
            let _compile_tok = _compile_tok_owned.as_str();
            let _is_compile = _compile_tok == "cargo"
                && (line.contains(" build")
                    || line.contains(" check")
                    || line.contains(" test")
                    || line.contains(" nextest"));
            if _is_compile {
                let _prev = engine
                    .db()
                    .conn
                    .query_row(
                        "SELECT value FROM shell_state WHERE key = 'power_profile'",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap_or_else(|_| "balanced".to_string());
                let _ = engine.db().conn.execute(
                            "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('power_profile_prev', ?1)",
                            rusqlite::params![_prev],
                        );
                let _ = std::process::Command::new("powerprofilesctl")
                    .args(["set", "performance"])
                    .status();
                eprintln!("  Friday: switching to performance for compilation");
            }
        }
    }
    // Phase 18b — Flow mode: earliest intercept
    {
        // INT-195: canonical, quote-aware derivation -- see the census in 195.
        let ftok_owned = commands::command_word(line);
        let ftok = ftok_owned.as_str();
        if ftok == "flow" {
            let sub = line.split_whitespace().nth(1).unwrap_or("");
            let arg = line.split_whitespace().nth(2).unwrap_or("");
            {
                let fdb = engine.db();
                match sub {
                    "focus" => {
                        if arg.is_empty() {
                            println!("  {} usage: flow focus INT-NNN", "\u{2717}".bright_red());
                        } else if !arg.starts_with("INT-") {
                            println!("  {} must be INT-NNN format", "\u{2717}".bright_red());
                        } else {
                            if let Err(e) = fdb.set_focus_intent(arg) {
                                eprintln!("warning: failed to set focus intent: {}", e);
                            }
                            println!(
                                "  {} focus set -> {}",
                                "\u{1f332}".normal(),
                                arg.bright_green().bold()
                            );
                        }
                    }
                    "clear" => {
                        if let Err(e) = fdb.clear_focus_intent() {
                            eprintln!("warning: failed to clear focus intent: {}", e);
                        }
                        println!("  {} focus cleared", "\u{25cb}".dimmed());
                    }
                    "status" | "" => match fdb.get_focus_intent() {
                        Some(intent) => {
                            println!();
                            println!(
                                "  {} {}",
                                "Active focus:".dimmed(),
                                intent.bright_green().bold()
                            );
                            println!("  {} flow clear  to release", "hint:".dimmed());
                            println!();
                        }
                        None => {
                            println!(
                                "  {} no active focus -- use: flow focus INT-NNN",
                                "\u{25cb}".dimmed()
                            );
                        }
                    },
                    _ => {
                        println!("  {} unknown subcommand: {}", "\u{2717}".bright_red(), sub);
                        println!("  usage: flow | flow focus INT-NNN | flow clear");
                    }
                }
            }
            // INT-169: record the status rather than leaving the PREVIOUS command's.
            // the flow command completed. A stale code here is invisible today, but `&&`
            // is about to read this value to decide whether the next part runs.
            engine.set_last_exit(Some(0));
            return crate::engine::SegmentOutcome::Next;
        }
    }

    // INT-220 Gate 11 -- friday dismiss: negative learning
    if let Some(outcome) = engine.try_friday_dismiss(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-203 fix -- route friday subcommands to core friday
    if let Some(outcome) = engine.try_friday_subcommand(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-220 -- friday <question>: ask Friday about Project 0
    // INT-342: db-browse -- launch state.db TUI browser
    if let Some(outcome) = engine.try_db_browse(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-279 FQL: friday where/show/explain/recall direct queries
    if let Some(outcome) = engine.try_friday_query(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-278 -- friday chat: launch Friday Chat TUI (intercept first)
    if let Some(outcome) = engine.try_friday_chat(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    if let Some(outcome) = engine.try_friday_ask(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    // Natural language ?prefix
    if let Some(outcome) = engine.try_nl_query(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    // Execute
    // `trimmed` moved into the engine with the assignment body, but the spine-exec
    // debug entry below still wants it. A one-line derivation is cheaper to repeat
    // than to thread back out, and it cannot drift from what the method computes.
    let trimmed = line.trim();
    if let Some(outcome) = engine.try_let(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    if let Some(outcome) = engine.try_export(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    if let Some(outcome) = engine.try_unset(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // persist VAR — save variable to state.db for cross-session persistence
    if let Some(outcome) = engine.try_persist(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-262: unpersist NAME -- the inverse of persist; removes the stored entry only.
    if let Some(outcome) = engine.try_unpersist(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-169 DEBUG ENTRY: run one line through the SPINE path end to end --
    // parse, lower with the real session variables, then execute with the SAME
    // preexec/postexec hooks the text path gets.
    //
    // DELIBERATELY OPT-IN. The REPL still routes every normal command through
    // the text path. Whether to route user commands through the spine is a
    // MIGRATION decision, separate from proving the path works, and the first
    // real flip should be a one-line routing change rather than a discovery
    // exercise.
    //
    // PLACED HERE ON PURPOSE: above expand_vars, so the line arrives UNEXPANDED
    // and the spine's own resolver actually does the work. Below it, $MY_VAR
    // would already be a literal and the test would prove nothing -- the same
    // way `spine parse` cannot demonstrate variable recognition.
    //
    // Hyphenated because `spine exec` (with a space) is caught by the builtin
    // dispatch in commands/mod.rs, which has no session state. Two entry points,
    // two capabilities: `spine exec` = no vars, no hooks; `spine-exec` = the
    // full path. The former becomes redundant once the flip lands.
    if let Some(outcome) = engine.try_spine_exec(trimmed) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    // INT-285 BUG 2 FIX: shell control structures bypass fsh expansion
    // for/while/until/if/case go to sh with variables unexpanded
    // INT-195: canonical, quote-aware derivation. Bound first because a String
    // will not match &str literal patterns inside matches!.
    if let Some(outcome) = engine.try_shell_construct(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // BUG-298-2: heredoc — route << blocks to sh -c before
    // alias expansion or any other processing touches the line.
    if let Some(outcome) = engine.try_heredoc(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-169 blocker 6: MOVED ABOVE THE EXPANSIONS. This ran last, AFTER
    // vars, substitutions and globs -- so an alias BODY was a separate,
    // entirely unexpanded language fragment. Measured on the deployed shell:
    // `alias t='echo [$HOME]'; t` printed [$HOME] literally, and the same for
    // $(...) and *.md. The typed line was expanded before the alias was even
    // known, and the body it produced was never expanded at all.
    //
    // ⚠️ Placed BELOW the two sh -c escape hatches on purpose: shell
    // constructs and heredocs both inspect the RAW line and delegate before
    // any processing, so moving above them would change what they catch.
    //
    // ⚠️ The cat_with_redirect decision travels WITH the call because the
    // bypass mechanism IS not-expanding: leaving it below would leave nothing
    // to bypass and would reintroduce BUG-298-4.
    // Expand aliases before pipeline parsing
    // INT-171 gate 2: command word is quote-aware (`"ll" foo` -> ll), so the
    // alias lookup below resolves a quoted command instead of missing it.
    mark("aliases expanded");
    // ⭐ RESERVED NAMES WIN OVER ALIASES, AND THIS IS THE PRECEDENCE POINT.
    //
    // `fg` was an alias for zero-git, so `fg 1` became `zero-git 1` HERE --
    // and try_fg below then asked `command_word`, got `zero-git`, and declined.
    // The job control builtin was unreachable by name. Measured 2026-09-13:
    // `fg 1` -> `error: unrecognized subcommand '1'` from git.
    //
    // ⚠️ RENAMING THE ALIAS WOULD NOT FIX THIS. It would remove one collision and
    // leave the shape intact: any user aliasing `fg`, `bg` or `jobs` would make the
    // shell's own job control disappear. Reserved names must be a property of the
    // SHELL, not of a config file.
    //
    // ⭐ AND THE TEST IS THE RAW LINE, NOT THE EXPANDED ONE. Once expansion has run the
    // evidence is gone -- which is why the question is asked first.
    //
    // Scoped to what is_repl_state_command actually claims, so `fg commit` and
    // `fg push` still expand to the git alias. ONLY `fg <n>`, bare `fg`, `jobs` and
    // `kill %N` are reserved.
    let line = if is_repl_state_command(line) {
        line.to_string()
    } else {
        engine.expand_aliases(line)
    };
    let line = line.as_str();
    // INT-169 blocker 6: THE ROUTING POINT. Placed HERE, above expand_vars,
    // because the spine performs variable, substitution and glob expansion
    // ITSELF -- routing below these would hand it text legacy had already
    // transformed, making its three capabilities dead code and rebuilding the
    // string re-inspection the spine exists to end. Aliases are already
    // resolved above, which is what the alias-order move earlier today was for.
    //
    // `None` means NOT MINE: fall through with the source untouched, exactly as
    // if routing did not exist. Legacy must receive what it would have received.
    // INT-169: DEFAULT ON, and INT-201 (2026-08-05) settled what the variable MEANS. It is not a
    // fallback shell and cannot be one: the inline redirect and pipeline executors were deleted
    // once the spine claimed every form of both, so legacy no longer implements them. NSH_SPINE=0
    // is a MIGRATION AID -- a way to compare routing -- and lines legacy cannot run are refused
    // with a message naming what is missing. Generation rollback is the real escape hatch.
    // Flipped once the evidence stopped improving from testing: 107/107 through the
    // router, the migration audit at zero unexpected and zero feature gaps, and the
    // counters showing the spine claims what it owns and declines what it refuses.
    // What remains is answerable only by real use, which needs the default to be on.
    // ⚠️ REPL-STATE COMMANDS ARE NOT ROUTABLE. `jobs`, `fg <n>` and `kill %n` read and mutate
    // the JobTable that lives in this loop, which spine dispatch has no path to -- so the
    // spine can PARSE them and can never RUN them. Excluded before the attempt rather than
    // handled inside it: the router's contract is that a claim means ownership.
    // THE SEGMENT BOUNDARY IS A SECURITY BOUNDARY, and it was not one until now.
    //
    // Measured 2026-09-02: `alias zzc3 = 'rm -rf /nonexistent'` then `zzc3` CHALLENGES,
    // and `true && zzc3` runs SILENTLY. The line-level guard judges the whole line, so
    // guard_command_word answers `true` -- the first word -- and the rm rule needs the
    // word AND the flags. Neither half arrives. Every segment after the first was
    // outside the gate.
    //
    // ⭐ FOUR CONSTRAINTS, EACH FROM THE CODE RATHER THAN CHOSEN:
    //
    // 1. split_into_segments STAYS THE SOLE SEGMENTER. The guard consumes its output and
    //    does not learn about `&&`. The ast.rs note at AstNode::Background already ruled
    //    that a second reading of the language is how a scope gets claimed that was never
    //    observed; the earlier objection here declined a second SEGMENTER, not a second
    //    call site.
    //
    // 2. AFTER chain_skips, so only segments that WILL RUN are judged. `false && rm -rf x`
    //    never reaches this line for the rm, and a challenge for a command that cannot
    //    execute is the loud-shell failure the philosophy names -- an alarm answered yes
    //    every time teaches the answer.
    //
    // 3. AFTER expand_aliases at ~1492, because INT-197 ruled the guard judges what WILL
    //    RUN rather than what was typed. That is the same three-step shape both existing
    //    call sites use: expand, derive the word from the expansion, judge the expansion.
    //
    // 4. ONLY WHEN segment_count > 1. A single-segment line was already judged by the
    //    line-level guard above run_input, and asking twice would challenge the same word
    //    twice for no reason other than passing through two layers.
    //
    // ⚠️ THE OUTER GUARD IS NOT REDUNDANT AND MUST STAY. It sits ABOVE the multi-line
    // branch, so it covers a pasted block that never reaches run_input at all -- the
    // property INT-196 M8 proved holds. This closes the compound gap; it does not replace
    // what already works.
    //
    // INT-364: AND INSIDE A GROUP. try_grouping runs `( ... )` through run_input, and the
    // line-level guard judged the `(`, which is no word at all. So a single piece inside a
    // group was never judged: `(rm -rf /x)` and `true && (dd of=f)` ran ungated.
    //
    // INT-365: AND AFTER EVERY `|`. A pipeline is one segment, and both the door and the
    // check above read its first word only, so `echo x | dd of=f` ran ungated. Every stage
    // after the first is judged here on every line; the first word still only when the door
    // did not judge it, so `dd | cat` is asked once, not twice.
    if let Some(warning) = guard_segment(line, segment_count > 1 || engine.in_group()) {
        if !safety_guard::challenge_gate(&warning) {
            // INT-371 / finding 7: a refusal is an outcome, not an absence: blocked, status 1,
            // no process ran. The record owner writes it from the engine.
            engine.set_blocked();
            return crate::engine::SegmentOutcome::Next;
        }
    }
    // WHICH EXECUTOR CLAIMED THIS LINE? The question cost hours on 2026-08-21, when a
    // command's path could only be inferred from which side effects appeared. There are
    // three answers -- spine, legacy, or sh -- and nothing reported them.
    mark("about to route");
    match engine.route_through_spine(line, &mut job_table) {
        crate::engine::RouteOutcome::Handled => {
            crate::observe::emit(crate::observe::Event {
                level: crate::observe::Level::Debug,
                target: crate::observe::Target::Router,
                message: "spine ran (post-alias)",
                fields: &[("line", format!("{:?}", line))],
            });
            // CLOSE THE RECORD: a spine-claimed line once left 339 rows `started`. Findings 6
            // to 14 and 23: the record owner (record.rs) closes the row when this segment
            // returns, from what this reports (finding 12: `stopped` when suspended).
            engine.report_outcome(Some(line.to_string()));
            // INT-247: the timing intelligence execute_and_record owned, on the path commands take
            crate::engine::record_timing(&engine, line, spine_timer.elapsed().as_millis() as i64);

            // INT-251: WRITE THE CARET STATUS HERE TOO, for exactly the reason the lifecycle
            // close above sits here rather than in execute_and_record.
            //
            // ⚠️ THE CARET FILE HAD ONE WRITER, INSIDE execute_and_record, WHICH THIS BRANCH
            // SKIPS VIA THE `continue` BELOW. So the caret only ever reflected legacy-routed
            // commands, and a spine-claimed `false` left whatever the previous legacy command
            // had written. Measured 2026-09-18: the prompt showed [✗ 1] while the file still
            // said "success" -- the shell KNEW, and the file disagreed.
            //
            // This is the same two-door split that cost 339 lifecycle rows and three days of
            // records, found again in a second piece of state. The lesson the comment above
            // states -- ONE OWNER, ABOVE OR BESIDE THE FORK, NEVER INSIDE ONE BRANCH -- was
            // applied to the record and not to the caret.
            //
            // The VALUE is unchanged: engine.last_exit(), the same source execute_and_record
            // reads, with the same unwrap_or(true) meaning. INT-251 does not decide pipeline
            // semantics -- measured against bash, nsh already agrees (`false | true` -> 0 in
            // both), so there was nothing to decide, only something to reach.
            {
                let exit_ok = engine.last_exit().map(|c| c == 0).unwrap_or(true);
                let status_val = if exit_ok { "success" } else { "failure" };
                let status_file = zero_core::paths::last_exit_status_file();
                if let Some(dir) = status_file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&status_file, status_val);
            }
            return crate::engine::SegmentOutcome::Next;
        }
        crate::engine::RouteOutcome::ExitShell => return crate::engine::SegmentOutcome::ExitShell,
        crate::engine::RouteOutcome::Declined => {
            crate::observe::emit(crate::observe::Event {
                level: crate::observe::Level::Debug,
                target: crate::observe::Target::Router,
                message: "spine declined, legacy takes it (post-alias)",
                fields: &[("line", format!("{:?}", line))],
            });
        }
    }
    // INT-169 INCREMENT 3: THE ASSIGNMENT PREFIX MOVED BELOW THE ROUTER.
    //
    // This ran at the TOP of the loop, so `VAR=x cmd` never reached the spine -- the last
    // demonstrated route to legacy on this build. The spine now owns the common form and puts
    // the value on the CHILD, so nothing global is mutated and nothing needs restoring.
    //
    // THE HANDLER STAYS, AND IS NOT A DUPLICATE. The spine deliberately refuses two shapes and
    // legacy is the right owner of both: a BARE `FOO=1`, which persists for the session and
    // describes no process, and a value expanding to several words, which bash keeps as a
    // literal pattern. Deleting this would break the first and silently change the second.
    //
    // EXACTLY ONE BEHAVIOUR CHANGES, and it was ruled before the move rather than discovered
    // after it: `FOO=1 echo $FOO` now prints the OLD value, matching bash. Expansion happens
    // in the shell before the child exists, which is what a prefix assignment means. Legacy
    // set the variables first and expanded afterwards, so it printed the new one.
    //
    // AN ALIAS CHANGE WAS EXPECTED HERE AND DOES NOT HAPPEN, which is worth recording because
    // the reasoning that predicted it was wrong. `expand_aliases` looks up
    // `command_word(line)`, and for `FOO=1 ll` that word is `FOO=1` -- so the prefix hides the
    // alias from the LOOKUP, not from the routing. Measured on gen 484 and on this tree:
    // unexpanded on both. fsh therefore still diverges from bash here, for a reason that has
    // nothing to do with where this handler sits, and closing it is its own question.
    if let Some(outcome) = engine.try_inline_assignment(line, &raw_line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    // INT-201: the expansion pipeline moved to the engine; the REPL keeps the
    // continue, because a failglob refusal is control flow and this loop owns it.
    let line = match engine.expand_line(line) {
        Some(l) => l,
        None => return crate::engine::SegmentOutcome::Next,
    };
    let line = line.as_str();

    // INT-265: value/query pipelines. Moved into the engine 2026-08-05 (INT-201) --
    // dispatch deliberately unchanged; the REPL still asks, the engine now answers.
    if let Some(outcome) = engine.try_query_executor(line) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    // Parse pipeline — only split on | when NOT inside quotes
    // Helper: check if ANY pipe is outside quotes
    let has_unquoted_pipe = || -> bool {
        let mut inside = false;
        let bytes = line.as_bytes();
        for i in 0..bytes.len().saturating_sub(2) {
            if bytes[i] == b'"' {
                inside = !inside;
            }
            if !inside
                && bytes[i] == b' '
                && bytes[i + 1] == b'|'
                && bytes.get(i + 2) == Some(&b' ')
            {
                return true;
            }
        }
        false
    };
    let in_quotes = !has_unquoted_pipe();
    // Save original line (with quotes) before redirect stripping
    let original_line = line;
    // Handle redirects natively — no sh delegation
    let (line_stripped, redirect_info) = detect_redirect(line);

    // A TRAILING `&` CANNOT SURVIVE detect_redirect. It splits at the last unquoted `>`
    // and takes everything right of it as the TARGET, so `cmd > f &` yields a target of
    // `f &` -- a file whose NAME ends in an ampersand. The stripped line then no longer
    // ends with ` &`, so try_background never fires: the command runs in the FOREGROUND,
    // registers no job, writes to the junk filename, and reports nothing. Four wrong
    // things, all silent. Same family as the quoted-`>` bug that created a file named `b"`.
    //
    // REFUSE RATHER THAN GUESS. Fixing it here would mean teaching the legacy background
    // path to apply redirects, duplicating configure_file_io -- the second owner that
    // background_command's doc exists to prevent. The real fix is the spine backgrounding
    // a pipeline, which deletes the decline that sends these lines here at all.
    //
    // SAFE BY CONSTRUCTION: the spine's background attempt sits ~200 lines above and
    // `continue 'segments` on success, so this can only ever see a line the spine declined.
    if let Some((ref t, _)) = redirect_info {
        if t.trim_end().ends_with('&') {
            eprintln!(
                            "{} backgrounding a redirected command is not supported here -- the `&` was absorbed into the redirect target ({:?})",
                            "x".bright_red(),
                            t
                        );
            eprintln!(
                "  the spine handles `cmd > file &`; a backgrounded PIPELINE is not supported yet"
            );
            engine.set_last_exit(Some(1));
            return crate::engine::SegmentOutcome::Next;
        }
    }
    // EXECUTOR (a) WAS HERE -- two hundred and one lines of file opening, append handling, a
    // hundred-and-nineteen-line match over the opened file, and INT-172's sh delegation for `2>`.
    // The spine claims every redirect form probed with the router trace on: `> f`, `>> f`, `2> f`,
    // `2>&1`, `> f 2>&1`, `< f`, and a pipe into a file. `echo a >` is reported by the spine itself
    // since 23a6e306. So under default routing nothing arrives here.
    //
    // ⚠️ AND IT TOOK A DEAD PARAMETER WITH IT. This block ended in an unconditional
    // `continue 'segments`, so the `redirect` handed to execute_and_record was permanently None and
    // the write hoisted into it never ran. Deleting the block is what makes that visible.
    //
    // NSH_SPINE=0 still arrives, and says what it does not implement rather than half-doing it --
    // the migration-aid contract, same as pipelines.
    if redirect_info.is_some() {
        engine.refuse_unimplemented("redirects");
        return crate::engine::SegmentOutcome::Next;
    }
    let line = line_stripped.as_str();
    let has_pipe = !in_quotes && line.contains(" | ");
    let pipeline_ops = if has_pipe {
        value::parse_pipeline(line)
    } else {
        vec![]
    };
    // If any pipeline op is external (e.g. head, tail, wc),
    // pass the entire command to sh instead of handling natively
    let has_external_op = pipeline_ops
        .iter()
        .any(|op| matches!(op, value::PipeOp::External(_)));

    // A BACKGROUNDED PIPELINE IS REFUSED, NOT HALF-RUN. The spine claims `cmd &` and runs it
    // correctly, but try_spine_background_command returns None for a MULTI-STAGE pipeline --
    // "a pipeline cannot be backgrounded yet: it needs every stage spawned and only the LAST
    // child registered, which is a different executor" -- and AstNode::Background refuses at
    // both lowering entries. So the line lands here, where the pipeline executor splits on
    // " | " and hands the final stage its arguments with the `&` still attached.
    //
    // Measured 2026-08-05 on the deployed shell: `echo hi | cat &` printed
    // `cat: '&': No such file or directory`, ran in the FOREGROUND, and registered no job,
    // while `sleep 4 &` was claimed by the spine and registered correctly. The boundary is
    // exactly "the spine will not background a pipeline".
    //
    // Refusing trades a confusing half-result for a stated limitation. The repair is the
    // spine learning to background a pipeline -- spawn every stage, register only the last
    // child -- which deletes both this branch and the decline that routes here.
    //
    // SAFE BY CONSTRUCTION: has_pipe is already `!in_quotes && contains(" | ")`, so
    // `echo "a | b" &` cannot reach it, and anything the spine CLAIMED left the segment
    // loop some four hundred lines above.
    if has_pipe && line.trim_end().ends_with(" &") {
        eprintln!(
                        "{} backgrounding a pipeline is not supported yet -- the `&` would reach the last stage as an argument",
                        "x".bright_red()
                    );
        eprintln!("  the spine backgrounds a single command (`cmd &`); a PIPELINE cannot be backgrounded yet");
        engine.set_last_exit(Some(1));
        return crate::engine::SegmentOutcome::Next;
    }
    // Native pipe execution -- no sh fallback for external pipe chains
    // If any pipe stage is a shell construct (while/for/if/until), pass to sh
    let has_shell_construct = has_pipe
        && original_line.split(" | ").skip(1).any(|stage| {
            let s = stage.trim();
            s.starts_with("while ")
                || s.starts_with("for ")
                || s.starts_with("if ")
                || s.starts_with("until ")
        });
    if has_shell_construct {
        // INT-189: sh ran this; sh knows how it ended. The status was discarded.
        engine.set_last_exit(
            match std::process::Command::new("sh")
                .arg("-c")
                .arg(segment) // use raw unexpanded segment
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit())
                .envs(std::env::vars())
                .status()
            {
                Ok(status) => Some(crate::exit_status_code(&status)),
                Err(_) => Some(1),
            },
        );
        return crate::engine::SegmentOutcome::Next;
    }
    // EXECUTOR (b) WAS HERE -- two hundred and forty-seven lines that built a child chain by
    // splitting the raw line on " | " and wiring the pipes by hand. The spine owns pipelines now:
    // two and a half thousand of them in the migration audit, every form probed with the router
    // trace was claimed, and backgrounded pipelines joined them at bb4adb88.
    //
    // SO THIS POINT IS UNREACHABLE UNDER DEFAULT ROUTING -- a claimed line left the segment loop
    // four hundred lines above. Only NSH_SPINE=0 arrives here, and that variable is a MIGRATION
    // AID rather than a fallback shell: its job is to let you compare routing, not to be a second
    // implementation of the shell. So legacy names what it no longer implements instead of
    // splitting text and hoping, which is how `echo hi | cat &` came to hand `cat` an ampersand.
    //
    // ⚠️ THE CONDITION IS EXACTLY THE ONE THE EXECUTOR USED. execute_and_record still receives
    // pipeline_ops and has_external_op, so refusing on any pipe would take work that still runs.
    if has_external_op {
        engine.refuse_unimplemented("pipelines");
        return crate::engine::SegmentOutcome::Next;
    }
    let base_cmd = if has_pipe {
        line.split(" | ").next().unwrap_or(line).to_string()
    } else {
        line.to_string()
    };

    // Phase 9: a `| watch` pipeline streams until interrupted. INT-201 moved the
    // body into the engine; the caller keeps the continue.
    if let Some(outcome) = engine.try_streaming(&base_cmd, &pipeline_ops) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    // Phase 8 — Job control commands
    // INT-195: canonical, quote-aware derivation.
    if let Some(outcome) = engine.try_jobs(line, Some(&mut job_table)) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    if let Some(outcome) = engine.try_fg(line, Some(&mut job_table)) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    if let Some(outcome) = engine.try_bg(line, Some(&mut job_table)) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }
    if let Some(outcome) = engine.try_kill(line, Some(&mut job_table)) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    // Phase 8 — Background job: detect trailing &
    if let Some(outcome) = engine.try_background(line, Some(&mut job_table)) {
        match outcome {
            crate::engine::SegmentOutcome::Next => return crate::engine::SegmentOutcome::Next,
            crate::engine::SegmentOutcome::ExitShell => {
                return crate::engine::SegmentOutcome::ExitShell
            }
        }
    }

    // Phase 13 — Redirection: already done early, use redirect_early
    let line = line;
    // Re-parse pipeline after stripping redirect
    // Helper: check if ANY pipe is outside quotes
    let has_unquoted_pipe2 = || -> bool {
        let mut inside = false;
        let bytes = line.as_bytes();
        for i in 0..bytes.len().saturating_sub(2) {
            if bytes[i] == b'"' {
                inside = !inside;
            }
            if !inside
                && bytes[i] == b' '
                && bytes[i + 1] == b'|'
                && bytes.get(i + 2) == Some(&b' ')
            {
                return true;
            }
        }
        false
    };
    let in_quotes2 = !has_unquoted_pipe2();
    let has_pipe2 = !in_quotes2 && line.contains(" | ");
    let pipeline_ops = if has_pipe2 {
        value::parse_pipeline(line)
    } else {
        pipeline_ops
    };
    let base_cmd = if has_pipe2 {
        line.split(" | ").next().unwrap_or(line).to_string()
    } else {
        // Use redirect-stripped line as base_cmd
        line.to_string()
    };

    // Resolve join ops — execute right-side tables before pipeline runs
    let pipeline_ops: Vec<value::PipeOp> = pipeline_ops
        .into_iter()
        .map(|op| {
            if let value::PipeOp::Join { table, on } = op {
                let right_result = commands::execute(&table, engine.db(), engine.core_root());
                if let commands::CommandResult::Value(value::Value::Table(rows)) = right_result {
                    value::PipeOp::JoinData { rows, on }
                } else {
                    value::PipeOp::JoinData { rows: vec![], on }
                }
            } else {
                op
            }
        })
        .collect();

    // Phase 20b: inject --cwd-file for yazi before execute
    let is_yazi_cmd = {
        // INT-195: canonical command derivation. Lowercasing is intentionally
        // preserved until flip blocker 8 revisits normalization policy.
        let fc = commands::command_word(&base_cmd).to_lowercase();
        fc == "yazi"
    };
    // Only a yazi command creates the private directory. Every other command
    // used to leave an empty one behind for the life of the session.
    let yazi_cwd_file = if is_yazi_cmd {
        yazi_cwd_file()
    } else {
        std::path::PathBuf::new()
    };
    let base_cmd = if is_yazi_cmd && yazi_cwd_file.parent().is_some_and(yazi_dir_is_ours) {
        format!("{} --cwd-file {}", base_cmd, yazi_cwd_file.display())
    } else {
        base_cmd
    };
    // Raw shell pipe (not value pipe ops) — run entire line via sh
    // This prevents E_EXIT_NONZERO noise when left side of pipe fails
    if has_pipe2 && pipeline_ops.is_empty() {
        // INT-189: this is THE path for an ordinary shell pipeline -- `ls | wc`,
        // `false | cat` -- and it short-circuits before the CommandResult match, so
        // none of the arms below ever see it. `spawn_sh_with_leak_check` returns
        // io::Result<ExitStatus>; the call site used to discard it with `let _ =`,
        // leaving `last_exit_code` carrying the PREVIOUS command's result on the
        // most common pipeline form in the shell.
        if let Some(warning) = crate::guard_every_command(line) {
            if !safety_guard::challenge_gate(&warning) {
                yazi_cwd_clear(&yazi_cwd_file);
                engine.set_last_exit(Some(1));
                return crate::engine::SegmentOutcome::Next;
            }
        }
        engine.set_last_exit(match crate::db::spawn_sh_with_leak_check(line) {
            Ok(status) => Some(crate::exit_status_code(&status)),
            // sh could not be launched. Same reasoning as the pipeline arms below:
            // leaving the code untouched recreates the stale-state bug.
            Err(_) => Some(1),
        });
        yazi_cwd_clear(&yazi_cwd_file);
        return crate::engine::SegmentOutcome::Next;
    }
    // BUG-298-1: expand tilde in base_cmd before dispatch.
    let base_cmd = expand_tilde(&base_cmd);
    // INT-201: per-execution work. Advisories stay BELOW, in their current order.
    crate::observe::emit(crate::observe::Event {
        level: crate::observe::Level::Debug,
        target: crate::observe::Target::Router,
        message: "entering execute_and_record",
        fields: &[],
    });
    let outcome = engine::execute_and_record(
        &mut engine,
        &raw_line,
        &base_cmd,
        original_line,
        &pipeline_ops,
        has_external_op,
        is_yazi_cmd,
        &yazi_cwd_file,
    );
    if outcome == engine::SegmentOutcome::ExitShell {
        return crate::engine::SegmentOutcome::ExitShell;
    }
    // INT-194 — Prediction-aware suggestions (pattern detection)
    // INT-191: THE NEXT-COMMAND HINT IS GONE, and the measurement is why.
    //
    // It asked "what usually follows this?" by self-joining shell_history on id + 1.
    // Measured 2026-08-22 across real history, its qualifying pairs at freq >= 3 were:
    //   c -> clear 21,339 · cd ~/0-core -> cd /home/christian/0-core 2,768
    //   d -> core doctor run 612 · fg commit -> the old git script's commit 370
    //
    // Those are TYPED -> EXECUTED pairs: the two halves of one command, not a workflow.
    // INT-191 already documents this failure mode for zero-daemon -- "it is learning
    // the alias table" -- and this consumer had the same defect at a WEAKER threshold.
    // The rest of the top twelve were fsh-test artefacts, including the suite's own
    // exit -> echo loop boundary.
    //
    // A second predictor in postexec was deleted the same day for the same reason. Two
    // owners of one idea, both learning the alias table.
    //
    // NOT DEFERRED, DELETED. Lacking a trustworthy sequence source is a reason not to
    // implement the feature, not a reason to keep an incorrect one. When id + 1 is
    // replaced by an explicit execution sequence, prediction returns as a NEW
    // implementation with its own evidence -- not as this machinery reconnected.
    // INT-296 Phase 5 (pre-migration citation): consecutive failure detection.
    friday_failure_hint(&engine, &base_cmd, &mut shown_friday_suggestions);
    // Phase 17 — evaluate triggers after every command
    triggers::ensure_schema(engine.db());
    let health = engine.db().health_score();
    let trigger_ctx = triggers::TriggerContext {
        last_command: base_cmd.clone(),
        health_score: health,
        last_domain: None,
    };
    triggers::evaluate(engine.db(), &trigger_ctx, engine.core_root());
    // INT-220 -- Send FridayEvent to daemon socket (fire and forget)
    friday_daemon_event(
        &mut engine,
        &base_cmd,
        health,
        &mut shown_friday_suggestions,
        &mut last_friday_intent,
    );
    // Surface insightd insights after every command
    {
        let insight: Option<(i64, String, String, f64)> = engine
            .db()
            .conn
            .query_row(
                "SELECT id, signal, detail, importance FROM insights
                         WHERE shown = 0 AND importance >= 0.65
                         ORDER BY importance DESC, created_at DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        if let Some((id, _signal, detail, importance)) = insight {
            use colored::Colorize;
            let icon = if importance >= 0.85 { "⚡" } else { "💬" };
            println!();
            println!(
                "  {} {} {}",
                icon,
                "insight:".bright_cyan().dimmed(),
                detail.bright_white()
            );
            let _ = engine.db().conn.execute(
                "UPDATE insights SET shown = 1 WHERE id = ?1",
                rusqlite::params![id],
            );
        }
    }
    crate::engine::SegmentOutcome::Next
}

fn repl_main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();

    mark("login shell phase");
    // Phase 19 — Login shell support
    // If invoked as login shell (argv[0] starts with '-' or --login flag),
    // source /etc/profile and ~/.profile to set up environment
    let is_login = args.get(0).map(|a| a.starts_with('-')).unwrap_or(false)
        || args.contains(&"--login".to_string())
        || args.contains(&"-l".to_string());
    if is_login {
        // Source /etc/profile
        if std::path::Path::new("/etc/profile").exists() {
            let _ = std::process::Command::new("sh")
                .args(["-c", "source /etc/profile 2>/dev/null || true"])
                .status();
        }
        // Source ~/.profile if it exists
        if let Ok(home) = std::env::var("HOME") {
            let profile = std::path::PathBuf::from(&home).join(".profile");
            if profile.exists() {
                let _ = std::process::Command::new("sh")
                    .args([
                        "-c",
                        &format!("source {} 2>/dev/null || true", profile.display()),
                    ])
                    .status();
            }
        }
        // ~/.cargo/bin leads PATH, added once per process tree: a nested nsh finds it first already.
        if let Ok(home) = std::env::var("HOME") {
            let cargo_bin = format!("{}/.cargo/bin", home);
            let current_path = std::env::var("PATH").unwrap_or_default();
            if current_path.split(':').next() != Some(cargo_bin.as_str()) {
                std::env::set_var("PATH", format!("{}:{}", cargo_bin, current_path));
            }
        }
    }
    // INT-045: direnv hook -- apply environment for the startup directory
    apply_direnv();
    // Connect to state.db
    // INT-200: RUNTIME INIT, and it is deliberately everything the LANGUAGE needs and nothing
    // the SESSION wants. Destructured immediately so the two hundred lines below keep using the
    // same local names -- the diff stays in the init block instead of spreading through the
    // whole function.
    let RuntimeInit {
        db,
        cfg,
        applied,
        diagnostics,
        degraded,
    } = runtime_init()?;
    if let Some(why) = &degraded {
        eprintln!("{}", degraded_notice(why));
    }
    // ⚠️ INT-204: SAY IT WHEN THE DATABASE IS NOT THE CANONICAL ONE. ZERO_STATE_DB exists so the
    // test harness can give each run its own database instead of borrowing the user's, but a variable
    // that redirects the database is the more dangerous cousin of the one that started this intent --
    // NSH_CONFIG leaked out of an inline assignment into a child process and silently changed
    // behaviour. A leak here costs history, aliases and session memory, and would look like amnesia
    // rather than a misconfiguration.
    //
    // So it is announced rather than resolved quietly. This compares the RESOLVED path against the
    // default instead of reading the variable again: the decision keeps one owner in paths.rs, and
    // this message cannot drift out of agreement with it.
    {
        let resolved = zero_core::paths::state_db();
        if resolved != zero_core::paths::runtime_dir().join("state.db") {
            eprintln!(
                "  {} using a NON-CANONICAL database: {}",
                colored::Colorize::bright_yellow("!"),
                resolved.display()
            );
            eprintln!(
                "    history, aliases and session memory come from there, not your usual one."
            );
            eprintln!("    unset ZERO_STATE_DB to go back.");
        }
    }
    let core_root = db.core_root();
    // Start in ~/0-core by default. INT-201 2026-08-07: this call was here twice, identically,
    // with the comment between the two copies -- one was dead and is deleted.
    //
    // THE ONE STARTUP DIRECTORY RULE, and cwd::startup_dir is where it lives (INT-301). A directory
    // a terminal handed over is kept, so a new window or split opens where you were. A start in HOME
    // or in a directory that cannot be used goes to the core root (INT-261). INT-206: NSH_KEEP_CWD
    // keeps the spawn directory whatever it is, so a caller that chose one (nsh-test) gets it.
    //
    // There used to be a second override -- a restore of the remembered last_dir after the banner.
    // Removed 2026-09-24; the note where it stood says why.
    let launch = std::env::current_dir().ok();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if let Some(dir) = cwd::startup_dir(
        keep_launch_cwd(),
        launch.as_deref(),
        home.as_deref(),
        std::path::Path::new(&core_root),
    ) {
        let _ = cwd::chdir(dir);
    }

    // INT-201: the engine takes ownership of the resources from here down. core_root is
    // computed first because it is derived from db, which moves.
    let mut engine = crate::engine::Engine::new(db, core_root, cfg.before_rules);

    mark("health refresh: entering");
    // INT-124: refresh health BEFORE the welcome header renders, so the splash
    // never shows a stale (pre-boot) health number. Cheap unless the event is stale.
    refresh_health_if_stale(engine.core_root(), engine.db());
    mark("health: refresh_health_if_stale returned");
    // Print welcome
    print_welcome(engine.core_root(), engine.db());
    mark("health: welcome printed");
    // Write journal session-start entry
    let _ = std::process::Command::new("core")
        .args(["journal", "session-start"])
        .output();
    mark("health: core journal session-start returned");
    let _session_start = std::time::Instant::now();
    let mut _session_commands: usize = 0;
    let mut _session_pipelines: usize = 0;
    // INT-246: session deduplication -- suggestions never repeated in same session
    let mut shown_friday_suggestions: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    // INT-246: once per context switch -- Friday speaks when intent changes, not every command
    let mut last_friday_intent: Option<String> = None;
    let mut _session_deploys: usize = 0;
    let mut _session_commits: usize = 0;
    let mut _session_failed: usize = 0;

    mark("editor config read");
    // Phase 16 — configured interactive editor
    // INT-134 Lane UX: `set edit_mode = vi` in config.nsh selects modal editing. Emacs stays the
    // default -- and note that "emacs" here means READLINE KEYBINDINGS (Ctrl+A, Ctrl+E, Ctrl+K,
    // Ctrl+W), not the editor. Nothing is installed and nothing is required; it is what this shell
    // has always done and what every readline shell does unless told otherwise.
    //
    // A TYPO MUST NOT BE SILENT. An unrecognised value warns and falls back rather than quietly
    // doing nothing -- a setting that accepts anything and honours only some values is a trap, and
    // the user would have no way to tell `edit_mode = vim` from `edit_mode = vi` failing.
    let edit_mode = match cfg
        .settings
        .iter()
        .find(|(k, _)| k == "edit_mode")
        .map(|(_, v)| v.trim().to_lowercase())
    {
        None => EditMode::Emacs,
        Some(v) if v == "vi" || v == "vim" => EditMode::Vi,
        Some(v) if v == "emacs" => EditMode::Emacs,
        Some(other) => {
            eprintln!(
                "  config: edit_mode '{}' is not recognised -- using emacs (valid: vi, emacs)",
                other
            );
            EditMode::Emacs
        }
    };
    let rl_config = Config::builder()
        .max_history_size(10000)?
        .history_ignore_dups(true)?
        .history_ignore_space(true)
        .completion_type(CompletionType::List)
        .completion_show_all_if_ambiguous(true)
        .edit_mode(edit_mode)
        .build();
    // INT-201: the helper takes its OWN handle. Borrowing it from the engine here would
    // hold an immutable borrow for the entire session, since rustyline keeps the helper.
    let db_handle = engine.db_handle();
    let helper = completion::ShellHelper::new(&db_handle);
    mark("line editor: constructed");
    let mut rl: Editor<completion::ShellHelper<'_>, _> = Editor::with_config(rl_config)?;
    rl.set_helper(Some(helper));
    // Ctrl+L handled in REPL loop via clear command

    // Apply config aliases and settings
    // The announcement moved OUT of `apply` (INT-200): a runtime step must not emit UI, or a
    // non-interactive caller inherits it on stdout. Printed here, unchanged, so the interactive
    mark("banner: about to render");
    // banner is byte-identical to before.
    if applied.pruned > 0 {
        println!(
            "  {} reconciled - {} runtime alias{} pruned to config.nsh",
            "✓".bright_green(),
            applied.pruned,
            if applied.pruned == 1 { "" } else { "es" }
        );
    }
    if applied.aliases > 0 || applied.settings > 0 {
        println!(
            "  {} config.nsh — {} alias{}  {} setting{}",
            "✓".bright_green(),
            applied.aliases,
            if applied.aliases == 1 { "" } else { "es" },
            applied.settings,
            if applied.settings == 1 { "" } else { "s" },
        );
    }
    // INT-233 -- validate config.nsh on load, surface errors immediately.
    //
    // ⚠️ THE INTERACTIVE FRONT END PRINTS THESE TO STDOUT, where the user is looking. A
    // non-interactive invocation must send the same diagnostics to STDERR instead: stdout is
    // program output, and a broken config must not appear in a caller's pipeline.
    match &diagnostics {
        Ok(errs) if !errs.is_empty() => {
            println!("  {} config.nsh syntax errors:", "⚠️".normal());
            for e in errs {
                println!("{}", e);
            }
        }
        Ok(_) => {}
        // INT-192: an unreadable config is reported, not read as clean.
        Err(skip) => println!("  {} {}", "⚠️".normal(), skip),
    }

    // INT-173 — build command registry on startup
    let mut registry = registry::Registry::new();
    mark("registry: populate starting");
    registry.populate(engine.db(), engine.core_root());
    mark("registry: populated");

    // Load history from state.db
    engine.db().load_history(&mut rl);
    mark("history: loaded into the line editor");
    // INT-250: bind Ctrl+R to a custom ConditionalEventHandler that sets a flag
    // and accepts the line. After readline returns, we check the flag and run TUI.
    use rustyline::{Cmd, KeyCode as RKeyCode, KeyEvent as RKeyEvent, Modifiers};
    use rustyline::{ConditionalEventHandler, Event, EventContext, EventHandler, RepeatCount};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct HSearchHandler {
        triggered: Arc<AtomicBool>,
    }
    impl ConditionalEventHandler for HSearchHandler {
        fn handle(
            &self,
            _evt: &Event,
            _n: RepeatCount,
            _positive: bool,
            _ctx: &EventContext,
        ) -> Option<Cmd> {
            self.triggered.store(true, Ordering::SeqCst);
            Some(Cmd::AcceptLine)
        }
    }

    let hsearch_triggered = Arc::new(AtomicBool::new(false));
    rl.bind_sequence(
        RKeyEvent(RKeyCode::Char('r'), Modifiers::CTRL),
        EventHandler::Conditional(Box::new(HSearchHandler {
            triggered: hsearch_triggered.clone(),
        })),
    );
    // INT-258: Ctrl+D opens health TUI
    struct HHealthHandler {
        triggered: Arc<AtomicBool>,
    }
    impl ConditionalEventHandler for HHealthHandler {
        fn handle(
            &self,
            _evt: &Event,
            _n: RepeatCount,
            _positive: bool,
            _ctx: &EventContext,
        ) -> Option<Cmd> {
            self.triggered.store(true, Ordering::SeqCst);
            Some(Cmd::AcceptLine)
        }
    }
    let hhealth_triggered = Arc::new(AtomicBool::new(false));
    rl.bind_sequence(
        RKeyEvent(RKeyCode::Char('d'), Modifiers::CTRL),
        EventHandler::Conditional(Box::new(HHealthHandler {
            triggered: hhealth_triggered.clone(),
        })),
    );
    // INT-253: Ctrl+G opens git TUI
    struct HGitHandler {
        triggered: Arc<AtomicBool>,
    }
    impl ConditionalEventHandler for HGitHandler {
        fn handle(
            &self,
            _evt: &Event,
            _n: RepeatCount,
            _positive: bool,
            _ctx: &EventContext,
        ) -> Option<Cmd> {
            self.triggered.store(true, Ordering::SeqCst);
            Some(Cmd::AcceptLine)
        }
    }
    let hgit_triggered = Arc::new(AtomicBool::new(false));
    rl.bind_sequence(
        RKeyEvent(RKeyCode::Char('g'), Modifiers::CTRL),
        EventHandler::Conditional(Box::new(HGitHandler {
            triggered: hgit_triggered.clone(),
        })),
    );

    // Phase 8 — job table
    // INT-201 ownership: owned by the shell session.
    // Passed into line execution as Option<&mut JobTable> when executing a command
    // line -- None for non-interactive callers, where a backgrounded job would die
    // with the process. The parameter arrives with the executor extraction.
    let mut job_table = jobs::JobTable::new();

    // Phase 17 — prompt context tracking
    #[allow(unused_assignments)]
    let mut last_duration_ms: Option<u64> = None;
    let mut last_dir: std::path::PathBuf = std::path::PathBuf::new();
    // Finding 10: the entered line's history row, saved by the record owner, completed once.
    let mut last_history_id: Option<crate::record::EnteredLine> = None;

    mark("shell vars: restore starting");
    // Phase 10 — shell variable table
    // Restore persisted variables from state.db
    {
        {
            // INT-262: shell_persist is created by StateDb::open (db.rs), which runtime_init calls
            // for BOTH doors. This restore only reads it. Creating it here left nsh -c without the
            // table, and persist reported success into a table that did not exist.
            // INT-201: collect first, insert after. The prepared statement borrows the engine's
            // database and the Result temporary lives to the end of the block, so inserting
            // inside it would need &mut engine while that borrow is still outstanding.
            // INT-262: an unreadable store is reported, never restored as an empty one. Every
            // failure -- the statement, the query, a single row -- lands in the one Err below.
            let read: Result<Vec<(String, String)>, rusqlite::Error> = engine
                .db()
                .conn
                .prepare("SELECT key, value FROM shell_persist")
                .and_then(|mut stmt| {
                    let rows = stmt
                        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>();
                    rows
                });
            let persisted = match read {
                Ok(rows) => rows,
                Err(e) => {
                    eprintln!("  x persist: stored variables could not be read -- {}", e);
                    Vec::new()
                }
            };
            for (k, v) in persisted {
                std::env::set_var(&k, &v);
                engine.set_var(k, v);
            }
        }
    }

    // REPL loop
    // INT-099: queue for multi-command paste blocks (run each as if typed)
    let mut pending: VecDeque<String> = VecDeque::new();
    // Finding 10: the lines this session ran, newest last, for `!!` and `!pattern`. Memory only:
    // shell_history holds them redacted (finding 9), and a redacted line cannot be run again.
    let mut session_lines: Vec<String> = Vec::new();
    // INT-286: whether this shell owned its terminal when the REPL began (G1: only such a shell
    // takes it back after an EIO), the run of EIOs so far, and the exit code once it gives up.
    let owned_at_start = crate::tty::is_interactive();
    // INT-290: only a shell that owns its terminal takes SIGHUP as a flag; `nsh -c` is unchanged.
    if owned_at_start {
        install_hangup_handler();
    }
    let mut eio_retries: u32 = 0;
    let mut gave_up: Option<i32> = None;
    // F-0091: set when the read ended because the terminal itself is gone (EIO after the
    // retries), so the exit path tells the jobs and writes nothing to that terminal.
    let mut terminal_lost = false;
    // F-0089: the status a typed `exit N` asked for. The engine stores it in last_exit before it
    // returns ExitShell, and the break below is the one place that knows the loop ended that way.
    let mut typed_exit: Option<i32> = None;
    'repl: loop {
        // INT-290: a hang-up that arrived while a command ran is taken here, before a prompt.
        if hangup_seen() {
            break;
        }
        // INT-250: backfill completion data for the prior command.
        // Compute duration from start time captured at submit.
        let elapsed = last_history_id
            .take()
            .map(|entered| entered.complete(engine.db(), engine.last_exit()));
        // INT-296: record CommandBlock to state.db
        if let Some(ref cmd) = last_history_id.as_ref().map(|_| ()).and(None::<String>) {
            let _ = cmd; // placeholder
        }
        {
            let cwd = std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let session = std::env::var("NSH_SESSION_ID").unwrap_or_else(|_| "unknown".to_string());
            let _ = record_term_command(
                &engine.db().conn,
                &session,
                &cwd,
                elapsed.is_some(),
                engine.last_exit(),
                elapsed.map(|e| e as i64),
            );
        }
        // INT-296: OSC 133 D -- command end with exit code
        let exit_for_osc = engine.last_exit().unwrap_or(0);
        print!("{}", prompt::osc133_command_end(exit_for_osc));
        last_duration_ms = elapsed;
        // Phase 8 — announce completed background jobs before prompt
        job_table.check_completed();

        // Phase 17 — render the context line above input
        let ctx = prompt::PromptContext {
            last_duration_ms,
            last_exit_code: engine.last_exit(),
            job_count: job_table.job_count(),
        };
        print!("{}", prompt::terminal_marks());
        print!("{}", prompt::OSC133_PROMPT_START);
        prompt::render_context(engine.db(), &ctx);

        // INT-045: re-evaluate direnv when the working directory changes
        if let Ok(cur_dir) = std::env::current_dir() {
            if cur_dir != last_dir {
                apply_direnv();
                last_dir = cur_dir;
            }
        }
        let prompt_str = prompt::render_line(engine.db(), engine.last_exit());

        // INT-249b: multi-line aware read - accumulates until command is complete
        // INT-099: run any queued paste-block command as if freshly typed.
        let read_result = if let Some(queued) = pending.pop_front() {
            Ok(queued)
        } else {
            {
                let mut buffer = String::new();
                let mut first = true;
                let mut heredoc_delim: Option<String> = None;
                loop {
                    let p_owned = if !first {
                        heredoc_delim
                            .as_ref()
                            .map(|delim| format!("  heredoc({})> ", delim))
                    } else {
                        None
                    };
                    let p = if first {
                        prompt_str.as_str()
                    } else if let Some(ref s) = p_owned {
                        // BUG-298-2: show delimiter so user knows what to type
                        s.as_str()
                    } else {
                        "  ... "
                    };
                    // INT-290: the watcher wakes this read on a hang-up, and only while it is here.
                    IN_READLINE.store(true, std::sync::atomic::Ordering::SeqCst);
                    let readline_result = rl.readline(p);
                    IN_READLINE.store(false, std::sync::atomic::Ordering::SeqCst);
                    match readline_result {
                        Ok(line) => {
                            // INT-286: a good read ends any run of EIOs.
                            eio_retries = 0;
                            // INT-250: check Ctrl+R flag set by HSearchHandler
                            if hsearch_triggered.swap(false, Ordering::SeqCst) {
                                // line contains whatever user had typed before Ctrl+R - use as initial query
                                if let Some(selected) = history_tui::run_history_search(&line) {
                                    break Ok(selected);
                                } else {
                                    // Cancelled - return empty to skip dispatch, fresh prompt next iteration
                                    break Ok(String::new());
                                }
                            }
                            // INT-258: Ctrl+D opens health TUI
                            if hhealth_triggered.swap(false, Ordering::SeqCst) {
                                health_tui::run_health_tui(engine.core_root());
                                break Ok(String::new());
                            }
                            // INT-253: Ctrl+G opens git TUI
                            if hgit_triggered.swap(false, Ordering::SeqCst) {
                                let active =
                                    engine.db().get_focus_intent().map(|i| format!("INT-{}", i));
                                git_tui::run_git_tui(engine.core_root(), active.as_deref());
                                break Ok(String::new());
                            }
                            if !buffer.is_empty() {
                                buffer.push('\n');
                            }
                            buffer.push_str(&line);
                            let (complete, reason) = is_complete_command(&buffer);
                            if complete {
                                // INT-099: split a multi-command block; first now, rest queued.
                                let mut cmds = split_into_commands(&buffer);
                                if cmds.len() > 1 {
                                    let first = cmds.remove(0);
                                    for c in cmds.into_iter().rev() {
                                        pending.push_front(c);
                                    }
                                    break Ok(first);
                                }
                                break Ok(buffer);
                            }
                            // BUG-298-2: track heredoc delimiter for prompt
                            if reason == "unclosed heredoc" && heredoc_delim.is_none() {
                                heredoc_delim = find_heredoc_delimiter(&buffer);
                            }
                            first = false;
                        }
                        // INT-286: a read from a terminal this shell owned at startup and has
                        // since lost fails with EIO. Take it back and read again, at most three
                        // times in a row; anything else ends the read as it always did.
                        Err(e)
                            if owned_at_start
                                && !hangup_seen()
                                && is_eio(&e)
                                && eio_retries < 3 =>
                        {
                            eio_retries += 1;
                            if !crate::tty::take_terminal() {
                                break Err(e);
                            }
                        }
                        Err(e) => break Err(e),
                    }
                }
            }
        };
        // INT-290: whatever the read returned (a line, Eof, the wake-up, EIO), a hang-up wins:
        // a line read from a dead window is not run, and EIO is not a terminal to take back.
        if hangup_seen() {
            break 'repl;
        }
        match read_result {
            Ok(line) => {
                // Check reload signal at TOP of loop — before any processing
                // INT-296: OSC 133 B -- command input received
                print!("{}", prompt::OSC133_PROMPT_END);
                // INT-209: THE COMMENT PRE-PASS IS GONE. The canonical scanner recognises a comment
                // as a lexical state, so stripping here made two owners implement one rule -- and
                // this one ran FIRST, which is why both doors agreed for the wrong reason: not
                // because the scanner governed both, but because a pre-pass beat it to the REPL.
                //
                // Measured before removing: a probe on this line fired for `echo hi # tail` and for
                // a comment-only line, so it was live rather than already-dead code.
                let line = line.trim().to_string();
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }

                // Finding 10: THE HISTORY ROW IS THE LINE AS TYPED, written here, first, once.
                // It was written about a hundred lines down, after `!!` and `!pattern` had been
                // replaced by the command they named and after the gc/gp/dep/ds/dc abbreviations,
                // so the row held something the user never typed; and cheat, findings, it and gt
                // returned before it, so those lines had no row at all. Secrets are redacted by
                // save_history_entry, which only the record owner calls (finding 9).
                let typed = line.clone();
                mark("REPL: about to save input history");
                match crate::record::enter_line(engine.db(), &typed) {
                    Ok(entered) => last_history_id = Some(entered),
                    Err(e) => eprintln!("{}", history_save_retry_hint(&e)),
                }
                // !! -- the last command; !<pattern> -- the newest command containing it.
                // Expanded for running only.
                let line = match resolve_history_ref(&typed, &session_lines, engine.db()) {
                    HistoryRef::NotARef => line,
                    HistoryRef::Found(cmd) => {
                        println!("  {}", cmd.as_str());
                        cmd
                    }
                    HistoryRef::Refused(why) => {
                        eprintln!("{}", why);
                        crate::record::line(&mut engine, &typed, |e| e.set_last_exit(Some(1)));
                        continue;
                    }
                };
                // This session's lines as run, for `!!` and `!pattern`. Memory only.
                session_lines.push(line.clone());
                // Up-arrow in this session offers the command as run, as bash does.
                let _ = rl.add_history_entry(&line);
                _session_commands += 1;
                if line.starts_with("deploy") {
                    _session_deploys += 1;
                }
                if line.starts_with("zg commit") {
                    _session_commits += 1;
                }
                if line.contains(" | ") {
                    _session_pipelines += 1;
                }
                // INT-229: abbreviation expansion
                // INT-260: cheat opens cheatsheet TUI
                // INT-092: cheat --refresh rebuilds command_registry from live sources
                // Finding 7: each screen below is one recorded line, with its status.
                if line.trim() == "cheat --refresh" {
                    crate::record::line(&mut engine, &typed, |engine| {
                        let db_path = zero_core::paths::state_db();
                        let code = match rusqlite::Connection::open(&db_path) {
                            Ok(conn) => match cheatsheet_tui::refresh_registry(&conn) {
                                Ok(stats) => {
                                    println!(
                                        "  🔄 cheatsheet refreshed: {} aliases, {} builtins, {} keybinds synced",
                                        stats.aliases, stats.builtins, stats.keybinds
                                    );
                                    0
                                }
                                Err(e) => {
                                    eprintln!("  ✗ refresh failed: {}", e);
                                    1
                                }
                            },
                            Err(e) => {
                                eprintln!("  ✗ could not open state.db: {}", e);
                                1
                            }
                        };
                        engine.set_last_exit(Some(code));
                        engine.report_outcome(Some(line.clone()));
                    });
                    continue 'repl;
                }
                if line.trim() == "cheat" {
                    crate::record::line(&mut engine, &typed, |engine| {
                        cheatsheet_tui::run_cheatsheet_tui(engine.core_root());
                        engine.set_last_exit(Some(0));
                        engine.report_outcome(Some(line.clone()));
                    });
                    continue 'repl;
                }
                // INT-307: findings opens the findings screen. The reader lives
                // in core, so the screen runs there and nsh hands it the terminal.
                // A missing core, or a screen that exits, returns to the prompt.
                if line.trim() == "findings" {
                    crate::record::line(&mut engine, &typed, |engine| {
                        let code = match std::process::Command::new("core").arg("findings").status()
                        {
                            Ok(status) if !status.success() => {
                                let code = status.code().unwrap_or(1);
                                eprintln!("  x findings: core findings exited {}", code);
                                code
                            }
                            Err(e) => {
                                eprintln!("  x findings: core is not on PATH ({e})");
                                127
                            }
                            Ok(_) => 0,
                        };
                        engine.set_last_exit(Some(code));
                        engine.report_outcome(Some("core findings".to_string()));
                    });
                    continue 'repl;
                }
                // INT-254: it opens intent ledger TUI
                if line.trim() == "it" {
                    // INT-230 G4: refuse BEFORE the alternate screen. An absent
                    // 0-Core opened a full-screen ledger with nothing in it and no
                    // reason. Printed in the shape main.rs uses for a failed
                    // command; this arm sits above dispatch, so $? is not set here.
                    crate::record::line(&mut engine, &typed, |engine| {
                        if !crate::core_integration::present() {
                            eprintln!("  x it: needs 0-Core, which is not present");
                            engine.set_last_exit(Some(1));
                            return;
                        }
                        intent_tui::run_intent_tui(engine.core_root());
                        engine.set_last_exit(Some(0));
                        engine.report_outcome(Some(line.clone()));
                    });
                    continue 'repl;
                }
                // INT-253: gt opens git TUI
                if line.trim() == "gt" {
                    crate::record::line(&mut engine, &typed, |engine| {
                        let active = engine.db().get_focus_intent().map(|i| format!("INT-{}", i));
                        git_tui::run_git_tui(engine.core_root(), active.as_deref());
                        engine.set_last_exit(Some(0));
                        engine.report_outcome(Some(line.clone()));
                    });
                    continue 'repl;
                }
                let line = match line.trim() {
                    "gc" => {
                        println!("  {} fg commit", "→".bright_cyan());
                        "zg commit".to_string()
                    }
                    "gp" => {
                        println!("  {} git push", "→".bright_cyan());
                        "git push".to_string()
                    }
                    "dep" => {
                        println!("  {} deploy", "→".bright_cyan());
                        "deploy".to_string()
                    }
                    s if s.starts_with("ds ") => {
                        let rest = &s[3..];
                        let expanded = format!("cistart {}", rest);
                        println!("  {} {}", "→".bright_cyan(), expanded);
                        expanded
                    }
                    s if s.starts_with("dc ") => {
                        let rest = &s[3..];
                        let expanded = format!("cicomplete {}", rest);
                        println!("  {} {}", "→".bright_cyan(), expanded);
                        expanded
                    }
                    _ => line,
                };
                // INT-296: OSC 133 C -- output start
                print!("{}", prompt::OSC133_OUTPUT_START);
                let line = normalize_input(&line);
                let line = normalize_input(&line);
                mark("REPL: line read, about to process");
                let line = crate::expand::expand_braces(&line);
                crate::observe::emit(crate::observe::Event {
                    level: crate::observe::Level::Debug,
                    target: crate::observe::Target::Expansion,
                    message: "after expand_braces",
                    fields: &[("line", format!("{:?}", line))],
                });
                // INT-196 M1-M4: THE GUARD WORD COMES FROM THE PARSER, and the fallback goes
                // ONE LAYER DOWN THE SAME PIPELINE rather than back to source heuristics.
                //   Complete            -> the first Word of the parsed Command
                //   Incomplete/Refused  -> the scanner first token, which is still parser-owned
                //   Invalid             -> no word, and therefore no guard decision
                //
                // M1: this is the only parse performed for the guard. The router parses again at
                // main.rs:1329, and that is NOT this parse -- it runs later, inside run_input, on
                // one alias-expanded SEGMENT rather than on the whole raw line.
                // INT-197: THE GUARD JUDGES THE EXPANDED LINE, not the line as typed.
                //
                // The gap this closes: an alias whose expansion is a gated command was not gated.
                // The word derived from `chx -R /etc/x` is chx, which matches no deny entry, no
                // allow entry and no safe entry -- so the guard returned None and the executor then
                // expanded it to a recursive chmod on /etc and ran it.
                //
                // THE CALL DOES NOT MOVE, which the intent warned against. Alias expansion lives in
                // run_input, called AFTER this, so moving the guard there would put it below the
                // multi-line branch and leave a pasted block unguarded -- a property INT-196 M8
                // proved holds today. Instead the guard expands a COPY here and judges that.
                //
                // ⚠️ STATED LIMITATION: COMPOUND COMMANDS ARE NOT PER-SEGMENT EXPANDED.
                // expand_aliases resolves the first command word of the string it is given, and
                // run_input later processes segments independently. So in `a && zap`, the alias zap
                // is OUTSIDE this gate guarantee. Closing that means the guard enumerating segments
                // itself, which would put a SECOND command-segmentation path inside the security
                // boundary, able to disagree with the executor. That is its own intent, and it
                // needs a ruling on who owns segment enumeration -- not a wider input string here.
                let guard_line = engine.expand_aliases(&line);
                crate::observe::emit(crate::observe::Event {
                    level: crate::observe::Level::Debug,
                    target: crate::observe::Target::Expansion,
                    message: "after expand_aliases",
                    fields: &[("line", format!("{:?}", guard_line))],
                });
                let guard_word = guard_command_word(&guard_line).map(|w| policy_identity(&w));
                // INT-196 M6: RECORD WHAT THE UNIVERSAL GUARD JUDGED, so the heredoc site below can
                // assert it is asking about the SAME string. Reading the control flow says `line` is
                // not rebound between the two; this makes the shell say so at runtime, under the pty
                // suite, which is the evidence the gate asks for.
                let m6_universal_line = line.clone();
                let m6_universal_word = guard_word.clone();
                // INT-246: safety_guard -- check BEFORE any execution path
                // ⭐ THE EXPANDED LINE, NOT THE TYPED ONE. guard_line is computed three lines
                // above and was logged and then discarded here, which meant the guard judged
                // two different strings at once: an EXPANDED word and a TYPED line.
                //
                // A word-only rule survived that. mkfs.zzz behind an alias still challenged,
                // because safety_guard.rs:100 reads first_word alone. A rule needing BOTH
                // halves did not: line 69 is first_word == "rm" && lower.contains("-rf"), and
                // behind an alias the word matched while the line -- `zzguard` -- carried no
                // -rf. The rule failed open, silently, and INT-197's gate was ticked over it.
                //
                // Proven red first: repl_197_alias_expansion_reaches_the_safety_guard timed
                // out at 20s waiting for a challenge that never came.
                if let Some(word) = guard_word.as_deref() {
                    if let Some(warning) = safety_guard::check(&guard_line, word) {
                        if !safety_guard::challenge_gate(&warning) {
                            // Finding 7: a refusal is an outcome: blocked, nothing ran.
                            crate::record::line(&mut engine, &typed, |e| e.set_blocked());
                            continue 'repl;
                        }
                    }
                }
                // INT-249b/Path-3: multi-line buffer (heredoc, control structure, backslash
                // continuation). Route through pty_exec so we get colored output AND
                // line-by-line scanning for INT-249 delimiter-leak warnings.
                if line.contains('\n') {
                    // INT-371: the line was already saved above, before the guard, and
                    // last_history_id points at that row. This path never reaches run_input,
                    // so it records itself, through the one helper the REPL's own paths share.
                    crate::record::line(&mut engine, &typed, |e| {
                        let exit = pty_exec::run_with_capture_and_scan(&guard_line);
                        e.set_last_exit(Some(exit));
                        e.report_outcome(Some(line.clone()));
                    });
                    continue 'repl;
                }
                let mut heredoc_handled = false;
                // Heredoc: detect << and delegate to sh with inherited stdin
                // INT-196: ASK THE OWNER, DO NOT RE-DERIVE. This tested the raw string for the
                // pattern, then split the raw string to name a delimiter, then checked quoting with
                // starts_with -- three derivations of one question that find_heredoc_intro already
                // answers, and answers quote-aware since the scanner fix.
                //
                // THE COST WAS VISIBLE, not theoretical. A quoted pair inside an ordinary argument
                // matched the raw test, so the branch fired on a line with no heredoc at all: it
                // printed a tip naming a delimiter cut out of quoted text, and it routed the command
                // through pty_exec instead of the normal path. It worked by luck rather than by
                // design.
                if let Some((delimiter, is_quoted)) = crate::expand::find_heredoc_intro(&line) {
                    // Warn if delimiter is unquoted -- sh will expand backticks
                    if !is_quoted && !delimiter.is_empty() {
                        println!(
                            "  {} heredoc tip: use << '{}'  to prevent backtick expansion",
                            "💡".normal(),
                            delimiter
                        );
                    }
                    // INT-249b/Path-3: run the heredoc via PTY so we get colored output
                    // AND the chance to scan each line for delimiter-leak warnings.
                    //
                    // INT-196: the word is derived by the SAME helper the universal guard uses, so
                    // there is one derivation rule rather than two. M6 asks whether this call is
                    // redundant at all -- `line` is not reassigned between the universal guard and
                    // here -- and that gate stays OPEN deliberately. An attempt to delete it was
                    // reverted once already because both verification probes were unrunnable, and
                    // reading the control flow is not the evidence the gate asks for.
                    // INT-196 M6: A TRIPWIRE ON A PATH PROVEN UNREACHABLE, kept deliberately.
                    // Four probes and a static check showed no genuine heredoc reaches here -- the
                    // multi-line branch above takes them all. These assertions cost nothing in
                    // release, and if anything ever DOES arrive they fail loudly rather than
                    // silently guarding a line the universal guard never saw.
                    //
                    // ⚠️ THESE ASSERTIONS NOW DESCRIBE A DIFFERENT ARRANGEMENT THAN THE UNIVERSAL
                    // SITE USES. Since 2026-09-02 that site judges guard_line -- the ALIAS-EXPANDED
                    // line -- because passing the typed one let an alias hide the payload from any
                    // rule needing both a word and a line. This site still asks about `line`, and
                    // m6_universal_word was derived from the expansion, so the second assertion
                    // compares an expanded word against a typed one. It cannot fire on a path
                    // nothing reaches; if a heredoc ever DOES arrive here, expect it to fail on
                    // that mismatch first and read this note before assuming a regression.
                    debug_assert_eq!(
                        m6_universal_line, line,
                        "M6: the heredoc site sees a DIFFERENT line than the universal guard judged"
                    );
                    debug_assert_eq!(
                        m6_universal_word,
                        guard_command_word(&line),
                        "M6: the heredoc site derives a DIFFERENT word than the universal guard did"
                    );
                    if let Some(warning) = guard_command_word(&line)
                        .as_deref()
                        .and_then(|w| safety_guard::check(&line, w))
                    {
                        if !safety_guard::challenge_gate(&warning) {
                            crate::record::line(&mut engine, &typed, |e| e.set_blocked());
                            continue 'repl;
                        }
                    }
                    // Finding 7: recorded like the multi-line path above, if this is ever reached.
                    crate::record::line(&mut engine, &typed, |e| {
                        let exit = pty_exec::run_with_capture_and_scan(&guard_line);
                        e.set_last_exit(Some(exit));
                        e.report_outcome(Some(line.clone()));
                    });
                    heredoc_handled = true;
                }
                if heredoc_handled {
                    continue 'repl;
                }
                // INT-268: natural language ? prefix
                // Finding 8: the translated command is NOT written to shell_history as a second
                // row (it was, with SQLite's clock and no cwd or intent). The line typed is the
                // history row; what ran is executed_text on its one command_execution row.
                // Finding 7: an accepted translation runs through run_input like any typed line,
                // so the safety guard, aliases and the record apply to it. It ran through
                // commands::execute, which skipped the guard and recorded anything else as ok.
                let line = if line.trim_start().starts_with('?') {
                    let query = line.trim_start().trim_start_matches('?').trim().to_string();
                    match ask_natural_language(&query) {
                        NlAnswer::Run(cmd) => {
                            // The same line-level guard a typed line meets above, on what will run.
                            let nl_guard_line = engine.expand_aliases(&cmd);
                            let refused = guard_command_word(&nl_guard_line)
                                .map(|w| policy_identity(&w))
                                .and_then(|w| safety_guard::check(&nl_guard_line, &w))
                                .is_some_and(|warning| !safety_guard::challenge_gate(&warning));
                            if refused {
                                crate::record::line(&mut engine, &typed, |e| e.set_blocked());
                                continue 'repl;
                            }
                            cmd
                        }
                        refused => {
                            crate::record::line(&mut engine, &typed, |e| {
                                let (code, state) = refused.outcome();
                                if state == Some(crate::db::EXEC_BLOCKED) {
                                    e.set_blocked();
                                } else {
                                    e.set_last_exit(Some(code));
                                }
                            });
                            continue 'repl;
                        }
                    }
                } else {
                    line
                };
                // INT-267: parallel { } block detection
                if line.trim_start().starts_with("parallel") {
                    if let Some(cmds) = parse_parallel_block(&line) {
                        crate::record::line(&mut engine, &typed, |e| {
                            let ok = run_parallel(&cmds);
                            e.set_last_exit(Some(if ok { 0 } else { 1 }));
                            e.report_outcome(Some(line.clone()));
                        });
                        continue 'repl;
                    }
                }
                // INT-267: ||| parallel operator
                if contains_outside_quotes(&line, "|||") {
                    let parts: Vec<String> = line
                        .split("|||")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if parts.len() >= 2 {
                        crate::record::line(&mut engine, &typed, |e| {
                            let ok = run_parallel(&parts);
                            e.set_last_exit(Some(if ok { 0 } else { 1 }));
                            e.report_outcome(Some(line.clone()));
                        });
                        continue 'repl;
                    }
                }
                // Phase 14 — multi-command: split on ; before execution
                // Phase 14 -- every command the shell runs is ONE entry here: semicolon
                // parts, then boolean-chain parts within each. Flattened deliberately so a chained
                // command takes the identical path a standalone one does.
                // Finding 10: when what runs is not what was typed (`!!`, `!pattern`, `gc`), the
                // record of each top-level segment keeps the typed text.
                engine.set_typed_line((line != typed).then(|| typed.clone()));
                let outcome = run_input(
                    &mut engine,
                    &line,
                    &mut job_table,
                    &mut shown_friday_suggestions,
                    &mut last_friday_intent,
                    _session_commands,
                );
                engine.set_typed_line(None);
                match outcome {
                    crate::engine::SegmentOutcome::ExitShell => {
                        typed_exit = engine.last_exit();
                        break 'repl;
                    }
                    crate::engine::SegmentOutcome::Next => {}
                }
            }
            Err(ReadlineError::Interrupted) => {
                // Ctrl+C — clear line, return to prompt
                println!();
                continue;
            }
            Err(ReadlineError::Eof) => {
                break;
            }
            Err(e) => {
                // INT-286: the REPL gives up. Today's stderr line stays; the reason also goes to a
                // record that outlives the window, and the shell exits 74 after its exit path --
                // never 0, which told a person and INT-277's fallback that nothing went wrong.
                // F-0091: this write cannot panic. A closed window makes stderr fail with EIO, and
                // eprintln! panics on a failed write: that panic ended the REPL thread before the
                // record below was written, and main turned it into exit status 1.
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!("Error: {}\n", e),
                );
                record_gave_up(&e, eio_retries);
                gave_up = Some(74);
                terminal_lost = is_eio(&e);
                break;
            }
        }
    }

    // INT-290: after a hang-up only the F steps below run (journal, session memory, patterns).
    // The jobs are told first and the record is written before the slow steps, so a hard kill
    // that follows the hang-up still leaves it. Nothing here prints: the terminal is gone.
    let hung_up = hangup_seen();
    // F-0091: a terminal lost with EIO is a window that closed while this shell was not the
    // session leader (the bash handoff), so no SIGHUP came. Its jobs are told here, and nothing
    // below writes to the dead terminal. Only a real hang-up is recorded as one: the give-up
    // record was already written.
    let terminal_gone = hung_up || terminal_lost;
    if terminal_gone {
        job_table.hangup_all();
    }
    if hung_up {
        record_hangup();
    }
    // Write journal daily summary on exit
    let _ = std::process::Command::new("core")
        .args(["journal", "daily-summary"])
        .output();
    // Save session state on exit
    session::SessionMemory::save(engine.core_root(), None, engine.db());
    // INT-208: Log session pattern with focus_score
    let _session_duration = _session_start.elapsed().as_secs() / 60;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let dow = chrono::Local::now().weekday().num_days_from_monday() as i64;
    let hour = chrono::Local::now().hour() as i64;
    // Compute focus_score: 1.0 = all commits on one intent, lower = spread across many
    let session_start_ts = now - (_session_duration as i64 * 60);
    if !terminal_gone {
        mark("EXIT: start");
    }
    let distinct_intents: i64 = engine.db().conn.query_row(
        "SELECT COUNT(DISTINCT intent_id) FROM commit_patterns WHERE timestamp > ?1 AND intent_id != ''",
        rusqlite::params![session_start_ts],
        |r| r.get(0),
    ).unwrap_or(1);
    let focus_score: f64 = if distinct_intents <= 1 {
        1.0
    } else {
        1.0 / distinct_intents as f64
    };
    let _ = engine.db().conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_patterns (
            id TEXT PRIMARY KEY,
            day_of_week INTEGER,
            hour_start INTEGER,
            hour_end INTEGER,
            commit_count INTEGER,
            recorded_at INTEGER,
            focus_score REAL,
            deploy_count INTEGER,
            command_count INTEGER,
            duration_minutes INTEGER
        );",
    );
    let _ = engine.db().conn.execute(
        "INSERT OR REPLACE INTO session_patterns (id, day_of_week, hour_start, hour_end, commit_count, recorded_at, focus_score, deploy_count, command_count, duration_minutes) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        rusqlite::params![now.to_string(), dow, hour, hour, _session_commits as i64, now, focus_score, _session_deploys as i64, _session_commands as i64, _session_duration as i64],
    );
    if !terminal_gone {
        mark("EXIT: session_patterns written");
    }
    // INT-229: Session summary on exit (INT-290: skipped on a hang-up, it is only for the eye)
    if !terminal_gone {
        use colored::Colorize;
        let dur_str = if _session_duration >= 60 {
            format!("{}h{}m", _session_duration / 60, _session_duration % 60)
        } else {
            format!("{}m", _session_duration)
        };
        // INT-230: this one was ALREADY CORRECT -- right folder, right
        // predicate. Migrated so the shell has one definition of an active
        // intent, not because it was wrong.
        let active_intent: String = crate::core_integration::ledger()
            .map(|l| {
                l.active()
                    .iter()
                    .map(|i| format!("INT-{}", i.id))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        println!();
        // INT-169: MIGRATION, not compatibility. A green suite proves a command behaved the
        // same; it cannot say whether the spine ran it or the router declined and legacy did.
        // Printed once per session and only on request, so normal use stays quiet.
        if std::env::var_os("NSH_SPINE_METRICS").is_some() {
            if let Some(report) = exec::spine_routing_report() {
                println!("{report}");
            }
        }
        mark("EXIT: active_intent scanned");
        println!("  Session complete");
        println!(
            "  {} commands  ·  {} deploys  ·  {} commits  ·  {}",
            _session_commands,
            _session_deploys,
            _session_commits,
            dur_str.bright_green()
        );
        if !active_intent.is_empty() {
            println!("  Active: {}", active_intent.bright_cyan());
        }
        println!();
    }
    if hung_up {
        raise_hangup();
    }
    // F-0091: no farewell line to a terminal that is gone (the write would panic and the exit
    // status would be lost); leave with the status the give-up chose.
    if terminal_lost {
        std::process::exit(gave_up.unwrap_or(74));
    }
    println!("{}", colored::Colorize::dimmed("  Project 0 remembers."));
    mark("EXIT: main returning");
    // INT-286: a REPL that gave up on its terminal exits 74, never 0. main() does nothing after
    // this thread returns, so exiting here skips nothing but the line editor's drop.
    // F-0089: a typed `exit N` leaves through here too, with the status it asked for.
    if let Some(code) = gave_up.or(typed_exit) {
        std::process::exit(code);
    }
    Ok(())
}

// Truecolor helpers -- neon candy palette
#[allow(dead_code)]
fn fc(r: u8, g: u8, b: u8, text: &str) -> String {
    format!("\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, text)
}
fn fc_bold(r: u8, g: u8, b: u8, text: &str) -> String {
    format!("\x1b[1m\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, text)
}
fn fc_dim(r: u8, g: u8, b: u8, text: &str) -> String {
    format!("\x1b[2m\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, text)
}

/// stdout of a git command, or None when git cannot answer. A non-zero exit
/// is a failure even when stdout is empty: that used to count as zero.
fn git_stdout(core_root: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(core_root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn welcome_legacy(text: &str, color: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                let mut sequence = String::from("\x1b[");
                for part in chars.by_ref() {
                    sequence.push(part);
                    if ('@'..='~').contains(&part) {
                        break;
                    }
                }
                if color
                    && sequence.ends_with('m')
                    && sequence[2..sequence.len() - 1]
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == ';' || c == ':')
                {
                    out.push_str(&sequence);
                }
            } else if chars.peek() == Some(&']') {
                chars.next();
                loop {
                    match chars.next() {
                        Some('\x07') | None => break,
                        Some('\x1b') if chars.peek() == Some(&'\\') => {
                            chars.next();
                            break;
                        }
                        Some(_) => {}
                    }
                }
            } else {
                for part in chars.by_ref() {
                    if ('@'..='~').contains(&part) {
                        break;
                    }
                }
            }
        } else if c == '\n' || !c.is_control() {
            out.push(c);
        }
    }

    out
}

// Suppress only an identical active-intent presentation, never other digest facts.
fn welcome_distinct_digest(session: &str, digest: &str) -> String {
    fn active_line(line: &str) -> Option<String> {
        let plain = welcome_legacy(line, false);
        plain
            .trim()
            .trim_start_matches('\u{00b7}')
            .trim_start()
            .strip_prefix("Working on:")
            .map(|s| s.trim().to_owned())
    }
    let active: Vec<_> = session.lines().filter_map(active_line).collect();
    digest
        .lines()
        .filter(|line| active_line(line).map_or(true, |ids| !active.contains(&ids)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn suite_style(suite: &str) -> &'static str {
    let Some(score) = suite.strip_suffix(" (recorded HEAD match)") else {
        return "93";
    };
    let Some((passed, total)) = score.split_once('/') else {
        return "93";
    };
    match (passed.parse::<u64>(), total.parse::<u64>()) {
        (Ok(p), Ok(t)) if t > 0 && p == t => "96",
        (Ok(p), Ok(t)) if p < t => "91",
        _ => "93",
    }
}
#[cfg(test)]
mod welcome397_tests {
    use super::*;

    #[test]
    fn colored_welcome_preserves_legitimate_sgr() {
        let input = "\x1b[32mWelcome\x1b[0m";
        assert_eq!(welcome_legacy(input, true), input);
    }

    #[test]
    fn colored_welcome_rejects_unsafe_terminal_sequences() {
        let input = "safe\x1b[2J\x1b]52;c;payload\x07text";
        assert_eq!(welcome_legacy(input, true), "safetext");
    }

    #[test]
    fn plain_welcome_removes_ansi_and_control_characters() {
        let input = "safe\x1b[32m green\x1b[0m\x07text";
        assert_eq!(welcome_legacy(input, false), "safe greentext");
    }

    #[test]
    fn welcome_preserves_newlines() {
        let input = "first\nsecond";
        assert_eq!(welcome_legacy(input, true), input);
        assert_eq!(welcome_legacy(input, false), input);
    }
    #[test]
    fn suite_colors_require_passing_current_results() {
        assert_eq!(suite_style("343/343 (recorded HEAD match)"), "96");
        assert_eq!(suite_style("342/343 (recorded HEAD match)"), "91");
        assert_eq!(suite_style("343/343 (commit unverified)"), "93");
        assert_eq!(suite_style("0/0 (recorded HEAD match)"), "93");
    }
    #[test]
    fn duplicate_briefing_preserves_distinct_facts() {
        let session = "  \x1b[32mWorking on:\x1b[0m INT-396, INT-397";
        let digest = "    \u{00b7} Working on: INT-396, INT-397\n    22 intents ready";
        assert_eq!(
            welcome_distinct_digest(session, digest),
            "    22 intents ready"
        );
        let distinct = "    \u{00b7} Working on: INT-398";
        assert_eq!(welcome_distinct_digest(session, distinct), distinct);
        assert_eq!(welcome_distinct_digest("", digest), digest);
        let header = welcome_header(
            "tty",
            "christian",
            None,
            "?",
            &[],
            "",
            "git unknown",
            "bugs: unknown",
            72,
            false,
        );
        assert!(header.contains("Welcome back, Christian."));
    }
    #[test]
    fn header_zero_width_preserves_truth_lines() {
        let render = |health, width| {
            welcome_header(
                "tty",
                "Christian",
                health,
                "?",
                &[],
                "",
                "git unknown",
                "bugs: 7 open (2 high)",
                width,
                false,
            )
        };
        let unknown = render(None, 0);
        assert_eq!(unknown, render(None, 72));
        assert!(unknown.contains("health unknown"));
        assert!(unknown.contains("bugs: 7 open (2 high)"));
        let measured = render(Some(61), 0);
        assert!(measured.contains("61%"));
        assert!(!measured.contains("health unknown"));
    }
    #[test]
    fn header_plain_width_and_control_safety() {
        for width in [1, 20, 40, 80, 120] {
            let text = welcome_header(
                "tty\x1b",
                "Christian",
                None,
                "?",
                &[("?", "active")],
                "",
                "git unknown",
                "bugs: unknown",
                width,
                false,
            );
            assert!(!text.contains('\x1b'));
            assert!(text
                .lines()
                .all(|l| ratatui::text::Line::raw(l).width() <= width));
        }
    }
}
// Integration candidate: presentation only. Existing collectors remain authoritative.
fn welcome_header(
    compositor: &str,
    username: &str,
    health: Option<u8>,
    suite: &str,
    ledger: &[(&str, &str)],
    blocked: &str,
    git: &str,
    bugs: &str,
    width: usize,
    color: bool,
) -> String {
    use std::fmt::Write;
    let width = if width == 0 { 72 } else { width.min(72) };
    let mut out = String::new();
    let mut emit = |text: &str, style: &str| {
        let mut row = String::new();
        for ch in text.chars().map(|c| if c.is_control() { ' ' } else { c }) {
            row.push(ch);
            if ratatui::text::Line::raw(row.as_str()).width() > width {
                row.pop();
                if !row.is_empty() {
                    if color {
                        let _ = writeln!(out, "\x1b[{style}m{row}\x1b[0m");
                    } else {
                        let _ = writeln!(out, "{row}");
                    }
                }
                row.clear();
                if ratatui::text::Line::raw(ch.to_string()).width() > width {
                    row.push('?');
                } else {
                    row.push(ch);
                }
            }
        }
        if !row.is_empty() {
            if color {
                let _ = writeln!(out, "\x1b[{style}m{row}\x1b[0m");
            } else {
                let _ = writeln!(out, "{row}");
            }
        }
    };
    let rule = if color { "\u{2501}" } else { "-" }.repeat(width);
    emit(
        if color {
            "\u{25c8} N O V A S H E L L"
        } else {
            "N O V A S H E L L"
        },
        "1;96",
    );
    emit(
        &format!(
            "PROJECT 0 / {} / v{}",
            compositor,
            env!("CARGO_PKG_VERSION")
        ),
        "90",
    );
    let mut letters = username.chars();
    let greeting_name = match letters.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), letters.as_str()),
        None => String::new(),
    };
    emit(&format!("Welcome back, {greeting_name}."), "1;97");
    emit("Intelligent by design. Verifiable by principle.", "90");
    emit(&rule, "90");
    match health {
        Some(h @ 0..=100) => emit(
            &format!("Health: {h}%"),
            if h >= 95 {
                "92"
            } else if h >= 80 {
                "93"
            } else {
                "91"
            },
        ),
        _ => emit("health unknown -- run d", "93"),
    }
    // The legacy suite collector supplies a display string, not a typed freshness result.
    // HEAD correlation is not verification of the deployed binary.
    emit(&format!("Shell tests: {suite}"), suite_style(suite));
    emit(&rule, "90");
    emit("INTENT LEDGER", "1;96");
    let joined = ledger
        .iter()
        .map(|(count, label)| format!("{count} {label}"))
        .collect::<Vec<_>>()
        .join(" | ");
    if ratatui::text::Line::raw(joined.as_str()).width() <= width {
        emit(&joined, "96");
    } else {
        for (count, label) in ledger {
            emit(
                &format!("{count} {label}"),
                if *count == "?" { "93" } else { "96" },
            );
        }
    }
    if !blocked.is_empty() {
        emit(blocked, "91");
    }
    emit(&format!("Git: {git}"), "93");
    emit(bugs, "97");
    emit(&rule, "90");
    out
}

fn print_welcome(core_root: &str, db: &crate::db::StateDb) {
    use colored::Colorize;
    use std::io::IsTerminal;

    // None means the doctor has never run here. The banner says so rather than
    // inventing a number -- it used to fall back to 95 twice over.
    let health_opt = crate::core_integration::health();

    // Planned and done come from the ledger, the same counts intl and the doctor use.
    // planned: live frontmatter status planned. done: completed_ids (live status
    // complete, plus every id git recorded under zero/intents/complete/).
    // ABSENT IS NOT EMPTY. present() is false when the shelf is not there, and the
    // banner prints ? rather than 0. ledger() is None in that case, so the zeros
    // below are never shown.
    mark("welcome: intent scan starting");
    let counts = crate::core_integration::ledger()
        .map(|l| (l.done_count(), l.planned_count(), l.active_count()));
    mark("welcome: intent scan done");
    let quotes = [
        "Nothing runs without explicit human authorization.",
        "Project 0 remembers. The human decides.",
        "Every tool is understood. Nothing is installed blindly.",
        "Freedom without structure is not empowerment — it is entropy.",
        "A system that knows itself can survive anything.",
        "The roots hold. The branches grow.",
        "Every commit is intentional. Every tool has a purpose.",
        "Understanding over convenience. Always.",
        "Project 0 does not fear the crash. It knows how to start from zero.",
        "Every commit is a ring. Project 0 reads them all.",
        "The last sibling came home.",
        "Not text streams. Not configuration. Structured wisdom.",
    ];
    // Rotate quotes via state.db — never repeat consecutively
    mark("welcome: quote block starting");
    let quote = {
        let _ = db.conn.execute(
            "CREATE TABLE IF NOT EXISTS shell_state (key TEXT PRIMARY KEY, value TEXT)",
            [],
        );
        let last_idx: usize = db
            .conn
            .query_row(
                "SELECT value FROM shell_state WHERE key='last_quote_idx'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(999);
        // Pick next quote (skip last shown)
        let next_idx = {
            let mut idx = (last_idx + 1) % quotes.len();
            if idx == last_idx {
                idx = (idx + 1) % quotes.len();
            }
            idx
        };
        let _ = db.conn.execute(
            "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('last_quote_idx', ?1)",
            rusqlite::params![next_idx.to_string()],
        );
        quotes[next_idx]
    };
    println!();
    // ── detect current compositor from WAYLAND_DISPLAY / XDG_SESSION_DESKTOP ──
    let compositor = std::env::var("XDG_SESSION_DESKTOP")
        .or_else(|_| std::env::var("XDG_CURRENT_DESKTOP"))
        .unwrap_or_else(|_| {
            std::env::var("WAYLAND_DISPLAY")
                .map(|_| "wayland".to_string())
                .unwrap_or_else(|_| "tty".to_string())
        });
    // -- fsh-test: the suite score, read rather than run --
    // The pre-push hook runs fsh-test on every push, so state.db always holds a fresh
    // result and the banner never has to spawn anything. Rows from one run share a
    // timestamp; the newest group is the latest run.
    mark("welcome: quote block done");
    let fsh_score = {
        let row: Option<(i64, i64, String)> = db
            .conn
            .query_row(
                "SELECT COUNT(*), SUM(passed), commit_hash FROM nsh_test_results \
                 WHERE timestamp = (SELECT MAX(timestamp) FROM nsh_test_results)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        match row {
            Some((total, passed, hash)) if total > 0 => {
                let head = git_stdout(core_root, &["rev-parse", "HEAD"]);
                let valid = hash.len() >= 8
                    && hash.len() <= 40
                    && hash.bytes().all(|b| b.is_ascii_hexdigit());
                match head {
                    Some(head)
                        if valid
                            && head.trim().len() == 40
                            && head.trim().bytes().all(|b| b.is_ascii_hexdigit()) =>
                    {
                        if head.trim().starts_with(&hash) {
                            format!("{passed}/{total} (recorded HEAD match)")
                        } else {
                            format!("{passed}/{total} (at {})", hash.get(..8).unwrap_or(hash.as_str()))
                        }
                    }
                    _ => format!("{passed}/{total} (commit unverified)"),
                }
            }
            // ABSENT IS NOT ZERO. A suite that has never run here is unknown, not failing.
            _ => "?".to_string(),
        }
    };

    // -- in-progress intents, counted the same way planned already is --
    mark("welcome: score block done");
    // INT-230: counted .md FILES across in-progress/ and "active" -- a folder
    // that does not exist. It agreed with the status count only because cistart
    // keeps folder and status in sync; a status edited without moving the file
    // would have made the banner and the ledger disagree. Now one definition.
    // Measured before swapping: deferred/ does not exist, so this is
    // behaviour-preserving.
    let (complete_display, planned_display, active_display) = counts
        .map(|(done, planned, active)| (done.to_string(), planned.to_string(), active.to_string()))
        .unwrap_or_else(|| ("?".into(), "?".into(), "?".into()));
    // -- blocked: only shown when there is something to act on --
    // ONE COMPUTATION, TWO READERS. digest::blocked_ready owns this; it used to be
    // inline in digest::render, which meant the count appeared only after a four-hour
    // gap or in the morning. A second copy here would have been the two-owners defect.
    let blocked_note = {
        let (blocked, _ready) = digest::blocked_ready();
        if blocked > 0 {
            format!("Blocked intents: {}", blocked)
        } else {
            String::new()
        }
    };

    // -- git, and only what is actionable. 4383 total commits is not.
    // A failed status or rev-list cannot be read as zero. That used to print
    // "clean and pushed" when git could not answer.
    let git_line = {
        let dirty = git_stdout(core_root, &["status", "--porcelain"])
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count());
        let ahead = git_stdout(core_root, &["rev-list", "--count", "origin/main..HEAD"])
            .and_then(|s| s.trim().parse::<usize>().ok());
        match (dirty, ahead) {
            (Some(dirty), Some(ahead)) => {
                let mut parts: Vec<String> = Vec::new();
                if dirty > 0 {
                    parts.push(format!("{} uncommitted", dirty));
                }
                if ahead > 0 {
                    parts.push(format!("{} unpushed", ahead));
                }
                if parts.is_empty() {
                    "clean and pushed".to_string()
                } else {
                    parts.join(" \u{00b7} ")
                }
            }
            _ => "git unknown".to_string(),
        }
    };

    // -- header --
    let bugs_display =
        crate::core_integration::bugs_line().unwrap_or_else(|| "bugs: unknown".to_string());
    let width = crossterm::terminal::size()
        .map(|(w, _)| usize::from(w))
        .unwrap_or(80);
    let username = std::env::var("USER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "operator".into());
    let color = std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").as_deref() != Ok("dumb");
    print!(
        "{}",
        welcome_header(
            &compositor,
            &username,
            health_opt,
            &fsh_score,
            &[
                (&active_display, "active"),
                (&planned_display, "planned"),
                (&complete_display, "done")
            ],
            &blocked_note,
            &git_line,
            &bugs_display,
            width,
            color
        )
    );
    println!("SESSION BRIEFING");
    // Today's Focus — lowest audit score tool
    // INT-230: a _focus binding was computed here from the tools registry and
    // then DISCARDED -- the underscore said so. It read and parsed the registry
    // on every banner render to produce a value nobody used. And it did not do
    // what its comment claimed: that said lowest audit score tool, while the
    // code took the FIRST name line in file order and read no score at all.
    // A computation shaped like a measurement, deleted rather than migrated.

    // Show today's focus from actual in-progress intents only
    // INT-230: read future/ for `status: in-progress`. cistart moves a started
    // intent into in-progress/, so this comment -- "today's focus from actual
    // in-progress intents only" -- described something that could never fire.
    // ⚠️ THE ID STAYS BARE. Twenty lines below, focus persistence takes the
    // first whitespace token and requires it to be all ASCII digits before
    // writing `INT-{id}` to the database. Formatting the id as "INT-230" here
    // makes that guard fail silently -- inside an `if`, with no error -- and the
    // prompt reads focus from that write. The display and the extraction are
    // coupled, so the coupling is written down rather than rediscovered.
    // INT-230: THE FOCUS, NOT THE ACTIVE LIST. This line's own comment always
    // said "today's focus" -- singular -- but it rendered every in-progress
    // intent, duplicating the "Working on" line below it and wrapping three
    // lines with four active intents. focus.toml is what cistart writes and
    // what every reader reads.
    //
    // The auto-persist block that sat here is DELETED: it called
    // set_focus_intent, which writes a shell_state key NO READER READS, guarded
    // by an all-digits test the old display could never satisfy, deriving a
    // "focus" from the first of N active intents -- a fact nobody stated.
    // See INT-242.
    if let Some((id, title)) = crate::core_integration::focus() {
        let shown = if title.is_empty() {
            id
        } else {
            format!("{} {}", id, title)
        };
        println!(
            "  {}  {}",
            welcome_legacy(&fc_dim(255, 180, 50, "Today:"), color),
            welcome_legacy(&fc_bold(255, 230, 100, &shown), color)
        );
    }
    println!();
    // Session memory + digest
    if let Some(mem) = session::SessionMemory::load(core_root, db) {
        // NO RESTORE. Removed 2026-09-24. "Resume where I left off" sent every new terminal to
        // wherever the previous session happened to exit -- found when one opened in
        // ~/.local/state/zero after the flip session ended there. A fresh session starts in the
        // core root, set once by the startup rule above, and nothing overrides it afterwards.
        // Guarded by nsh-test repl_start_directory_ignores_remembered_last_dir.
        let msg = session::render_with_health(&mem, core_root, db, health_opt.map(u32::from));
        if !msg.is_empty() {
            println!("{}", welcome_legacy(&msg, color));
        }
        // INT-143 Phase 1 — digest on long gaps
        if digest::should_show(&mem) {
            {
                let d = welcome_distinct_digest(&msg, &digest::render(&mem, db, core_root));
                if !d.is_empty() {
                    println!("{}", welcome_legacy(&d, color));
                }
            }
        }
    }

    println!("{}", welcome_legacy(&quote, color));

    // INT-207 L1 — Show alignment score on session start
    {
        let align: Option<f64> = db.conn.query_row(
            "SELECT AVG(score) FROM alignment_checks WHERE checked_at > (strftime('%s','now') - 604800)",
            [], |r| r.get(0)
        ).ok().flatten();
        if let Some(score) = align {
            let pct = (score * 100.0) as i64;
            let colored = if pct >= 80 {
                format!("{}%", pct).bright_green()
            } else if pct >= 60 {
                format!("{}%", pct).bright_yellow()
            } else {
                format!("{}%", pct).bright_red()
            };
            println!("  {} alignment: {}", "🧭".normal(), colored);
        }
    }
    println!(
        "  {} for commands  ·  {} to exit",
        welcome_legacy(&"help".bright_cyan().to_string(), color),
        welcome_legacy(&"q".dimmed().to_string(), color)
    );
    println!();
}

/// Friday's consecutive-failure hint -- ADVISORY, interactive-only.
///
/// ⚠️ INT-201: lifted out of the postexec tail so its inputs are STATED rather than ambient.
/// The dedupe set is session state and belongs to the REPL, not to execution -- a `-c` caller
/// must never reach this. The INT-296 citation is pre-migration and is kept verbatim.
/// A prompt row only when a command ran. An unknown exit is NULL, not 0.
fn record_term_command(
    conn: &rusqlite::Connection,
    session: &str,
    cwd: &str,
    ran: bool,
    exit: Option<i32>,
    elapsed_ms: Option<i64>,
) -> rusqlite::Result<usize> {
    if !ran {
        return Ok(0);
    }
    conn.execute(
        "INSERT INTO term_commands (session_id, working_dir, exit_code, duration_ms, command) \
         SELECT ?, ?, ?, ?, command FROM shell_history WHERE command NOT LIKE 'TIMING:%' ORDER BY id DESC LIMIT 1",
        rusqlite::params![session, cwd, exit, elapsed_ms],
    )
}

fn friday_failure_hint(
    engine: &engine::Engine,
    base_cmd: &str,
    shown: &mut std::collections::HashSet<String>,
) {
    let fail_cmd = commands::command_word(&base_cmd);
    let consecutive: i64 = engine
        .db()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM (
            SELECT exit_code FROM term_commands
            WHERE command LIKE ?1
            ORDER BY id DESC LIMIT 3
        ) AS recent WHERE exit_code != 0",
            rusqlite::params![format!("{}%", fail_cmd)],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if consecutive >= 3 {
        let fail_key = format!("fail3_{}", fail_cmd);
        if !shown.contains(&fail_key) {
            shown.insert(fail_key);
            println!(
                "  Friday: {} failed {} times in a row -- check the command",
                fail_cmd, consecutive
            );
        }
    }
}

/// INT-220 -- Send FridayEvent to daemon socket (fire and forget)
///
/// Returns `true` only when the caller must skip the rest of the segment. A THROTTLED MESSAGE
/// DOES NOT: it stops printing and nothing else. Until INT-201 this returned early from four
/// levels inside the reply handler, which abandoned the insights display and the periodic
/// session message for that segment -- a quiet Friday silently cost you the rest of postexec.
fn friday_daemon_event(
    engine: &mut engine::Engine,
    base_cmd: &str,
    health: Option<i64>,
    shown: &mut std::collections::HashSet<String>,
    last_intent: &mut Option<String>,
) {
    let cmd_str = base_cmd;
    // The caret file is written from engine.last_exit() just before this call, with this same
    // mapping. Take the value from its source instead of re-reading the shared file.
    let exit_code: i32 = if engine.last_exit().map(|c| c == 0).unwrap_or(true) {
        0
    } else {
        1
    };
    engine.set_last_exit(Some(exit_code));
    let now_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let sock_path_buf = zero_core::paths::daemon_socket().display().to_string();
    let sock_path = sock_path_buf.as_str();
    // Build JSON safely -- escape special chars in command
    let cmd_escaped = cmd_str
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    let event_json = format!(
        "{{\"id\":1,\"payload\":{{\"FridayEvent\":{{\"command\":\"{}\",\"exit_code\":{},\"duration_ms\":0,\"intent\":null,\"health\":{},\"timestamp\":{}}}}}}}",
        cmd_escaped,
        exit_code,
        health.map(|h| h.to_string()).unwrap_or_else(|| "null".to_string()),
        now_ts
    );
    if std::path::Path::new(sock_path).exists() {
        use std::io::{BufRead, BufReader, Write};
        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(sock_path) {
            stream
                .set_write_timeout(Some(std::time::Duration::from_millis(100)))
                .ok();
            stream
                .set_read_timeout(Some(std::time::Duration::from_millis(1000)))
                .ok();
            let _ = stream.write_all(event_json.as_bytes());
            let _ = stream.write_all(b"\n");
            // Gate 7 -- read FridaySpeak response inline
            let mut reader = BufReader::new(&stream);
            let mut resp = String::new();
            if reader.read_line(&mut resp).is_ok() && resp.contains("FridaySpeak") {
                if (resp.contains("\"low\"")
                    || resp.contains("\"medium\"")
                    || resp.contains("\"high\""))
                    && resp.contains("\"message\":\"")
                {
                    if let Some(msg) = resp.split("\"message\":\"").nth(1) {
                        if let Some(msg) = msg.split('"').next() {
                            if !msg.is_empty() && msg != "null" {
                                // INT-246: once per intent -- only speak when intent changed
                                let current_intent =
                                    engine.db().get_focus_intent().map(|i| format!("{}", i));
                                if current_intent == *last_intent && last_intent.is_some() {
                                    return; // throttled: stay quiet, but let postexec run
                                }
                                // INT-246: never repeat same suggestion in a session
                                if shown.contains(msg) {
                                    return; // throttled: stay quiet, but let postexec run
                                }
                                shown.insert(msg.to_string());
                                *last_intent = current_intent;
                                println!();
                                let tier = if resp.contains("\"high\"") {
                                    ("RECOMMEND", "78%")
                                } else if resp.contains("\"medium\"") {
                                    ("SUGGEST", "62%")
                                } else {
                                    ("SUGGEST", "54%")
                                };
                                println!("  Friday: {}  ·  {} · {}", msg, tier.0, tier.1);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// INT-196 SITE 1: is_repl_state_command derives the command word quote-aware and then reads its
/// SECOND word from the raw line with split_whitespace. These cases measure whether that matters.
///
/// The predicate decides ROUTING EXCLUSION -- engine.rs asks it four times, including the spine
/// router at 977 -- so a wrong answer routes a line that should have been excluded, or excludes one
/// that should have routed.
#[cfg(test)]
mod repl_state_command_tests {
    use super::is_repl_state_command;

    #[test]
    fn bare_jobs_is_repl_state() {
        assert!(is_repl_state_command("jobs"));
    }

    #[test]
    fn a_job_spec_kill_is_repl_state() {
        assert!(is_repl_state_command("kill %1"));
    }

    #[test]
    fn a_pid_kill_is_not_repl_state() {
        assert!(
            !is_repl_state_command("kill 1234"),
            "INT-095: a PID belongs to the real kill"
        );
    }

    #[test]
    fn fg_with_a_job_id_is_repl_state() {
        assert!(is_repl_state_command("fg 1"));
    }

    #[test]
    fn fg_commit_is_not_repl_state() {
        assert!(
            !is_repl_state_command("zg commit"),
            "zg commit must reach the alias"
        );
    }

    /// THE QUESTION. bash treats a quoted job spec as a job spec. Here the second word is read from
    /// the raw line, so it arrives with the quote still attached and the check fails.
    #[test]
    fn a_quoted_job_spec_kill_is_still_repl_state() {
        assert!(is_repl_state_command("kill \"%1\""));
    }

    /// Same question for fg, where the second word must parse as a number.
    #[test]
    fn a_quoted_fg_job_id_is_still_repl_state() {
        assert!(is_repl_state_command("fg \"1\""));
    }
}

/// INT-196 M10: the measured cost of the guard parse, stated as a number.
///
/// Measured HERE rather than at the REPL, because instrumentation in the loop is invisible to the
/// dash-c door and a single keystroke is not a repeatable sample. This calls the same function the
/// guard calls, on shapes taken from real use.
#[cfg(test)]
mod guard_cost {
    #[test]
    fn measure_guard_parse_cost() {
        let lines = [
            "echo one",
            "ls -la /tmp",
            "git status --short",
            "cargo build -p novashell",
            "grep -rn pattern src/",
        ];
        let iters = 2000;
        let t0 = std::time::Instant::now();
        let mut sink = 0usize;
        for _ in 0..iters {
            for l in lines.iter() {
                if let Some(w) = super::guard_command_word(l) {
                    sink += w.len();
                }
            }
        }
        let total = t0.elapsed();
        let calls = iters * lines.len();
        let per = total.as_nanos() as f64 / calls as f64;
        println!(
            "GUARD PARSE COST: {calls} calls, {per:.0} ns each, {total:?} total (sink {sink})"
        );
        assert!(sink > 0, "the calls must have produced words");
    }
}

/// INT-315 G2: the every-tenth-command path and the failure popup are still here.
#[cfg(test)]
mod int315 {
    #[test]
    fn attention_every_tenth_command_is_gone() {
        let src = include_str!("main.rs");
        // Split so this test does not count as the path it is looking for.
        let call = concat!("friday_", "proactive_message(");
        let tenth = concat!("session_commands % ", "10");
        let mut still = Vec::new();
        if src.contains(call) {
            still.push("friday proactive message");
        }
        if src.contains(tenth) {
            still.push("every tenth command");
        }
        assert!(
            still.is_empty(),
            "expected the every-tenth-command Friday path to be gone; observed still present: {}",
            still.join(", ")
        );
    }

    #[test]
    fn friday_failure_hint_raises_no_popup() {
        let src = include_str!("main.rs");
        let header = concat!("fn friday_", "failure_hint");
        let popup = concat!("notify-", "send");
        let Some(start) = src.find(header) else {
            return;
        };
        let rest = &src[start..];
        let end = rest[header.len()..]
            .find("\nfn ")
            .map(|i| header.len() + i)
            .unwrap_or(rest.len());
        let body = &rest[..end];
        assert!(
            !body.contains(popup),
            "expected friday_failure_hint to raise no desktop popup; observed a popup spawn still in the function"
        );
    }
}

#[cfg(test)]
mod int328_split {
    use super::split_into_segments;

    #[test]
    fn a_mid_chain_for_is_one_segment() {
        let line = "true && for x in a b; do echo $x; done && echo z";
        let segs: Vec<String> = split_into_segments(line)
            .into_iter()
            .map(|(s, _)| s)
            .collect();
        assert_eq!(segs.len(), 3, "segments: {segs:?}");
        let whole = segs
            .iter()
            .any(|s| s.contains("for x in a b") && s.contains("; do") && s.contains("done"));
        assert!(whole, "the for construct was split: {segs:?}");
        assert!(
            segs.iter().any(|s| s == "true"),
            "the command before the for was lost: {segs:?}"
        );
        assert!(
            segs.iter().any(|s| s == "echo z"),
            "the command after the for was lost: {segs:?}"
        );
    }

    #[test]
    fn a_grouping_is_one_segment() {
        let line = "(cd DIR && export FOO=1 && pwd)";
        let segs: Vec<String> = split_into_segments(line)
            .into_iter()
            .map(|(s, _)| s)
            .collect();
        assert_eq!(segs, vec![line.to_string()]);
    }

    #[test]
    fn a_mid_chain_while_and_if_stay_whole() {
        for line in [
            "true && while false; do echo a; done && echo z",
            "true && if true; then echo a; fi && echo z",
            "true && until false; do echo a; done && echo z",
        ] {
            let segs: Vec<String> = split_into_segments(line)
                .into_iter()
                .map(|(s, _)| s)
                .collect();
            assert_eq!(segs.len(), 3, "{line} -> {segs:?}");
            assert!(segs.iter().any(|s| s == "true"), "{segs:?}");
            assert!(segs.iter().any(|s| s == "echo z"), "{segs:?}");
        }
    }

    #[test]
    fn a_line_that_starts_with_for_stays_one_segment() {
        let line = "for x in a; do echo $x; done";
        let segs: Vec<String> = split_into_segments(line)
            .into_iter()
            .map(|(s, _)| s)
            .collect();
        assert_eq!(segs, vec![line.to_string()]);
    }
}

#[cfg(test)]
mod int361_split {
    use super::split_into_segments;

    fn segs(line: &str) -> Vec<String> {
        split_into_segments(line)
            .into_iter()
            .map(|(s, _)| s)
            .collect()
    }

    #[test]
    fn int361_escaped_semicolon_is_not_a_split() {
        let line = "find . -name x -exec echo found {} \\;";
        assert_eq!(segs(line), vec![line.to_string()]);
        let line = "echo a\\;b";
        assert_eq!(segs(line), vec![line.to_string()]);
        let got = segs("echo x && find . -name x -exec echo {} \\;");
        assert_eq!(
            got,
            vec![
                "echo x".to_string(),
                "find . -name x -exec echo {} \\;".to_string()
            ]
        );
    }

    #[test]
    fn int361_escaped_quote_does_not_end_the_quote() {
        let line = "echo \"a\\\"b; c\"";
        assert_eq!(segs(line), vec![line.to_string()]);
        let line = "echo \"a\\\"b && c\"";
        assert_eq!(segs(line), vec![line.to_string()]);
    }

    #[test]
    fn int361_escaped_paren_is_not_a_group() {
        let line = "find . \\( -name a -o -name b \\) -print";
        assert_eq!(segs(line), vec![line.to_string()]);
    }

    #[test]
    fn int361_case_is_one_segment() {
        let line = "case x in a) echo A;; x) echo X;; esac";
        assert_eq!(segs(line), vec![line.to_string()]);
        let got = segs("echo pre; case x in x) echo X;; esac && echo after");
        assert_eq!(
            got,
            vec![
                "echo pre".to_string(),
                "case x in x) echo X;; esac".to_string(),
                "echo after".to_string()
            ]
        );
    }

    #[test]
    fn int361_plain_splits_are_unchanged() {
        assert_eq!(segs("echo a; echo b"), vec!["echo a", "echo b"]);
        assert_eq!(segs("echo 'a\\'; echo b"), vec!["echo 'a\\'", "echo b"]);
        assert_eq!(
            segs("echo \"a\\\\\"; echo b"),
            vec!["echo \"a\\\\\"", "echo b"]
        );
        assert_eq!(segs("echo case; echo esac"), vec!["echo case", "echo esac"]);
        assert_eq!(segs("echo a && echo b"), vec!["echo a", "echo b"]);
    }
}

#[cfg(test)]
mod int363_split {
    use super::{command_words_in, line_has_sh_only_group, split_into_segments};

    fn segs(line: &str) -> Vec<String> {
        split_into_segments(line)
            .into_iter()
            .map(|(s, _)| s)
            .collect()
    }

    #[test]
    fn int363_group_with_redirect_pipe_or_amp_is_one_piece() {
        for line in [
            "(echo hi) > g.txt",
            "(echo hi)>g.txt",
            "(echo a; echo b) >> g.txt",
            "(cat) < i.txt",
            "(echo oops 1>&2) 2> e.txt",
            "(echo oops 1>&2) 2>&1 | wc -c",
            "(echo a; echo b) | wc -l",
            "(echo a; echo b)|wc -l",
            "(echo a; echo b) | sort -r | head -1",
            "(echo hi) &",
            "((echo deep)) > g.txt",
            "(case x in x) echo X;; esac) | cat",
        ] {
            assert_eq!(segs(line), vec![line.to_string()], "{line}");
        }
        assert_eq!(
            segs("(echo a) > g.txt; echo b"),
            vec!["(echo a) > g.txt", "echo b"]
        );
        assert_eq!(
            segs("(echo a) | cat && echo b"),
            vec!["(echo a) | cat", "echo b"]
        );
        assert_eq!(
            segs("true && (echo a) > g.txt"),
            vec!["true", "(echo a) > g.txt"]
        );
        let got = split_into_segments("(false) | cat || echo fb");
        assert_eq!(got[0], ("(false) | cat".to_string(), Some(false)));
        assert_eq!(got[1].0, "echo fb");
    }

    #[test]
    fn int363_time_and_pipe_into_a_group_are_one_piece() {
        for line in [
            "time (echo t1; echo t2)",
            "time (echo t1) > t.txt",
            "echo x | (cat; echo y)",
        ] {
            assert_eq!(segs(line), vec![line.to_string()], "{line}");
        }
        assert_eq!(
            segs("echo pre; time (echo t1)"),
            vec!["echo pre", "time (echo t1)"]
        );
        assert_eq!(
            segs("true && echo x | (cat; echo y)"),
            vec!["true", "echo x | (cat; echo y)"]
        );
        assert_eq!(
            segs("(echo a) > g.txt; (echo b) | cat; (echo c) &"),
            vec!["(echo a) > g.txt", "(echo b) | cat", "(echo c) &"]
        );
    }

    #[test]
    fn int363_plain_groups_quotes_and_substitutions_are_unchanged() {
        assert_eq!(segs("(echo a; echo b)"), vec!["(echo a; echo b)"]);
        assert_eq!(segs("(echo a) && echo b"), vec!["(echo a)", "echo b"]);
        assert_eq!(segs("(false) || echo b"), vec!["(false)", "echo b"]);
        assert_eq!(segs("(echo a); echo b"), vec!["(echo a)", "echo b"]);
        assert_eq!(segs("echo a; (echo b)"), vec!["echo a", "(echo b)"]);
        assert_eq!(
            segs("(echo a > g.txt); echo b"),
            vec!["(echo a > g.txt)", "echo b"]
        );
        for line in [
            "echo \"(x) > q.txt\"",
            "echo '(a) | b'",
            "echo \"(a) &\"",
            "echo \"time (x)\"",
            "echo \\(x\\) > e.txt",
            "echo $(echo hi) > c.txt",
            "echo $(echo a) | cat",
            "echo time | cat",
            "find . \\( -name a -o -name b \\) -print",
        ] {
            assert_eq!(segs(line), vec![line.to_string()], "{line}");
        }
    }

    #[test]
    fn int363_which_lines_need_sh_for_a_group() {
        for line in [
            "(echo hi) > g.txt",
            "(a) | b",
            "(a) &",
            "(a) 2>&1",
            "time (a)",
            "echo x | (cat)",
            "true && echo x | (cat)",
            "echo pre; time (a)",
            "(a) > f; echo z",
            "(case x in x) echo X;; esac) | cat",
            // INT-366: a brace group with a redirect is handed to sh whole, as a ( ) group is.
            "{ echo a; echo b; } > f",
        ] {
            assert!(line_has_sh_only_group(line), "{line}");
        }
        for line in [
            "(echo a; echo b)",
            "(echo a) && echo b",
            "(echo a) || echo b",
            "(echo a); echo b",
            "(echo a > f)",
            "(echo a | cat)",
            "(sleep 1 &)",
            "echo \"(x) > f\"",
            "echo '(x) | f'",
            "echo \"time (x)\"",
            "echo \\(x\\) > f",
            "echo $(echo a) > f",
            "echo $(echo a; echo b) | cat",
            "diff <(echo a) <(echo b)",
            "echo hi > >(cat)",
            "echo time | cat",
            "echo timer; (echo a)",
            "for x in 1 2; do echo $x; done > f",
        ] {
            assert!(!line_has_sh_only_group(line), "{line}");
        }
    }

    #[test]
    fn int363_command_words_are_read_from_each_simple_command() {
        assert_eq!(
            command_words_in("(gs; ll) | head"),
            vec!["gs", "ll", "head"]
        );
        assert_eq!(
            command_words_in("X=1 intents > f; time (d --help) 2>&1"),
            vec!["intents", "d"]
        );
        assert_eq!(
            command_words_in("if intents; then echo \"ll\"; fi"),
            vec!["intents", "echo"]
        );
        assert_eq!(command_words_in("echo 'a; ll' | cat"), vec!["echo", "cat"]);
    }
}

#[cfg(test)]
mod int364_guard_pieces {
    use super::simple_commands_in;

    fn words(line: &str) -> Vec<String> {
        simple_commands_in(line)
            .into_iter()
            .map(|(_, w)| w)
            .collect()
    }

    #[test]
    fn int364_every_simple_command_in_an_sh_piece_is_listed() {
        assert_eq!(
            simple_commands_in("for x in 1; do rm -rf /zz; done"),
            vec![("rm -rf /zz".to_string(), "rm".to_string())]
        );
        assert_eq!(
            simple_commands_in("if ! dd of=f; then X=1 mkfs.x /zz; fi"),
            vec![
                ("dd of=f".to_string(), "dd".to_string()),
                ("X=1 mkfs.x /zz".to_string(), "mkfs.x".to_string())
            ]
        );
        assert_eq!(words("while dd of=f; do break; done"), vec!["dd", "break"]);
        assert_eq!(
            words("until false; do mkfs.x; done"),
            vec!["false", "mkfs.x"]
        );
        assert_eq!(
            words("if a; then b; elif c; then d; else e; fi"),
            vec!["a", "b", "c", "d", "e"]
        );
        assert_eq!(words("case z in z) dd of=f;; esac"), vec!["dd"]);
        assert_eq!(words("(rm -rf /zz) > g.txt"), vec!["rm"]);
        assert_eq!(words("echo x | (dd of=f) | cat"), vec!["echo", "dd", "cat"]);
        assert_eq!(words("((dd of=f)) &"), vec!["dd"]);
        assert_eq!(words("time (X=1 dd of=f 2>&1)"), vec!["dd"]);
        assert_eq!(words("(for x in 1; do dd of=f; done) > g"), vec!["dd"]);
    }

    #[test]
    fn int364_words_that_are_not_commands_are_not_listed() {
        assert_eq!(words("for dd in 1 2; do echo $dd; done"), vec!["echo"]);
        assert_eq!(words("case dd in dd) echo y;; esac"), vec!["echo"]);
        assert_eq!(words("(echo 'dd of=f; rm -rf /') > g"), vec!["echo"]);
        assert_eq!(words("echo \"(dd)\" | cat"), vec!["echo", "cat"]);
        assert_eq!(words("(echo a) 2>&1 > g"), vec!["echo"]);
    }
}

#[cfg(test)]
mod int365_pipeline_guard_tests {
    use crate::db::StateDb;
    use crate::engine::Engine;

    /// The INT-364 scratch: `sudo` in a scratch dir is a symlink to touch. safety_guard refuses
    /// `.../sudo rm` as FORBIDDEN on every door without asking and before it reads any list, so
    /// no stdin and no state.db are needed. If the guard misses, touch only creates files here.
    fn scratch(tag: &str) -> (std::path::PathBuf, String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("nsh-int365-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let touch = std::process::Command::new("sh")
            .arg("-c")
            .arg("command -v touch")
            .output()
            .expect("sh");
        let touch = String::from_utf8_lossy(&touch.stdout).trim().to_string();
        std::os::unix::fs::symlink(&touch, dir.join("sudo")).expect("symlink");
        let marker = dir.join("marker");
        let cmd = format!(
            "{}/sudo {}/rm {}",
            dir.display(),
            dir.display(),
            marker.display()
        );
        (dir, cmd, marker)
    }

    /// Each line runs through run_input on a fresh engine, as `nsh -c` runs it after the
    /// line-level guard, which judged only the first word of the line.
    fn assert_refused(lines: &[String], marker: &std::path::Path) {
        for line in lines {
            let db = StateDb::open_in_memory().expect("in-memory db");
            let mut e = Engine::new(db, "/tmp".to_string(), Vec::new());
            let _ = std::fs::remove_file(marker);
            let _ = crate::run_input(
                &mut e,
                line,
                &mut crate::jobs::JobTable::new(),
                &mut std::collections::HashSet::new(),
                &mut None,
                0,
            );
            assert!(!marker.exists(), "the guard let a pipe stage run: {line}");
            assert_eq!(e.last_exit(), Some(1), "{line}");
        }
    }

    #[test]
    fn int365_a_command_after_a_pipe_is_judged() {
        let (dir, cmd, marker) = scratch("pipe");
        assert_refused(
            &[
                format!("echo x | {cmd}"),
                format!("echo x|{cmd}"),
                format!("echo x | cat | {cmd}"),
                format!("echo x | {cmd} | cat"),
                format!("echo x 2>&1 | LC_ALL=C {cmd}"),
            ],
            &marker,
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn int365_a_pipe_after_a_chain_or_inside_a_group_is_judged() {
        let (dir, cmd, marker) = scratch("chain");
        assert_refused(
            &[
                format!("true && echo x | {cmd}"),
                format!("true; echo x | {cmd}"),
                format!("false || echo x | {cmd}"),
                format!("(echo x | {cmd})"),
            ],
            &marker,
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod int365_pipeline_stages {
    use super::later_pipeline_stages;

    fn words(line: &str) -> Vec<String> {
        later_pipeline_stages(line)
            .into_iter()
            .map(|(_, w)| w)
            .collect()
    }

    #[test]
    fn int365_every_stage_after_the_first_is_listed_with_its_text() {
        assert_eq!(
            later_pipeline_stages("echo x | dd of=f bs=1 2>/dev/null"),
            vec![("dd of=f bs=1 2>/dev/null".to_string(), "dd".to_string())]
        );
        assert_eq!(
            later_pipeline_stages("echo x|rm -rf /zz"),
            vec![("rm -rf /zz".to_string(), "rm".to_string())]
        );
        assert_eq!(words("echo x | cat | dd of=f"), vec!["cat", "dd"]);
        assert_eq!(words("echo x | dd of=f | cat"), vec!["dd", "cat"]);
        assert_eq!(words("echo x 2>&1 | LC_ALL=C dd of=f"), vec!["dd"]);
        assert_eq!(words("echo x | /usr/bin/dd of=f"), vec!["/usr/bin/dd"]);
        assert_eq!(words("echo x | \"dd\" of=f"), vec!["dd"]);
    }

    #[test]
    fn int365_what_is_not_a_later_stage_is_not_listed() {
        assert!(words("dd of=f").is_empty());
        assert_eq!(words("dd of=f | cat"), vec!["cat"]);
        assert!(words("echo \"x | dd of=f\"").is_empty());
        assert!(words("echo 'x | rm -rf /'").is_empty());
        assert!(words("echo x \\| dd").is_empty());
        assert!(words("true || dd of=f").is_empty());
        assert!(words("echo $(echo x | dd of=f)").is_empty());
        assert_eq!(words("echo dd | grep dd"), vec!["grep"]);
    }
}

#[cfg(test)]
mod int366_brace_group_tests {
    use crate::db::StateDb;
    use crate::engine::Engine;

    /// The INT-364 scratch: `sudo` in a scratch dir is a symlink to touch. safety_guard refuses
    /// `.../sudo rm` as FORBIDDEN on every door without asking and before it reads any list, so
    /// no stdin and no state.db are needed. If the guard misses, touch only creates files here.
    fn scratch(tag: &str) -> (std::path::PathBuf, String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("nsh-int366-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let touch = std::process::Command::new("sh")
            .arg("-c")
            .arg("command -v touch")
            .output()
            .expect("sh");
        let touch = String::from_utf8_lossy(&touch.stdout).trim().to_string();
        std::os::unix::fs::symlink(&touch, dir.join("sudo")).expect("symlink");
        let marker = dir.join("marker");
        let cmd = format!(
            "{}/sudo {}/rm {}",
            dir.display(),
            dir.display(),
            marker.display()
        );
        (dir, cmd, marker)
    }

    /// One line through run_input on `e`, as `nsh -c` runs it after the line-level guard.
    fn run(e: &mut Engine, line: &str) {
        let _ = crate::run_input(
            e,
            line,
            &mut crate::jobs::JobTable::new(),
            &mut std::collections::HashSet::new(),
            &mut None,
            0,
        );
    }

    fn engine() -> Engine {
        let db = StateDb::open_in_memory().expect("in-memory db");
        Engine::new(db, "/tmp".to_string(), Vec::new())
    }

    #[test]
    fn int366_a_brace_group_runs_in_this_session() {
        let (dir, _, _) = scratch("run");
        let f = dir.join("f.txt");
        let f = f.display();
        let cases = [
            (format!("{{ ZZ366A=kept; }}; echo $ZZ366A > {f}"), "kept\n"),
            (
                format!("{{ echo a; echo b; }} > /dev/null; echo b > {f}"),
                "b\n",
            ),
            (
                format!("false && {{ echo no > {f}; }} || {{ echo yes > {f}; }}"),
                "yes\n",
            ),
            (format!("{{ false; true; }}; echo $? > {f}"), "0\n"),
            (format!("{{ {{ echo deep > {f}; }}; }}"), "deep\n"),
        ];
        for (line, want) in cases {
            let mut e = engine();
            let _ = std::fs::write(dir.join("f.txt"), "");
            run(&mut e, &line);
            let got = std::fs::read_to_string(dir.join("f.txt")).unwrap_or_default();
            assert_eq!(
                got, want,
                "the brace group did not run in this session: {line}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn int366_every_command_in_a_brace_group_is_judged() {
        let (dir, cmd, marker) = scratch("guard");
        let lines = [
            format!("{{ {cmd}; }}"),
            format!("{{ echo a; {cmd}; }}"),
            format!("{{ true && {cmd}; }}"),
            format!("true && {{ {cmd}; }}"),
            format!("{{ {{ {cmd}; }}; }}"),
            format!("( {{ {cmd}; }} )"),
            format!("{{ echo x | {cmd}; }}"),
        ];
        for line in &lines {
            let mut e = engine();
            let _ = std::fs::remove_file(&marker);
            run(&mut e, line);
            assert!(
                !marker.exists(),
                "the guard let a brace group command run: {line}"
            );
            assert_eq!(
                e.last_exit(),
                Some(1),
                "a brace group with a guarded command did not end refused: {line}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod int366_brace_group_reader {
    use super::{brace_group_body, line_has_sh_only_group, split_into_segments};

    fn segs(line: &str) -> Vec<(String, Option<bool>)> {
        split_into_segments(line)
    }

    #[test]
    fn int366_a_brace_group_is_one_piece_and_its_inside_is_read() {
        assert_eq!(
            brace_group_body("{ echo a; echo b; }"),
            Some("echo a; echo b;")
        );
        assert_eq!(brace_group_body("  { echo a;}  "), Some("echo a;"));
        assert_eq!(brace_group_body("{ { echo a; }; }"), Some("{ echo a; };"));
        assert_eq!(brace_group_body("{ (echo a) }"), Some("(echo a)"));
        assert_eq!(brace_group_body("{ echo '}'; }"), Some("echo '}';"));
        assert_eq!(
            brace_group_body("{ for x in 1; do echo $x; done; }"),
            Some("for x in 1; do echo $x; done;")
        );
        assert_eq!(
            segs("true && { echo a; echo b; } || { echo c; }; echo d"),
            vec![
                ("true".to_string(), Some(true)),
                ("{ echo a; echo b; }".to_string(), Some(false)),
                ("{ echo c; }".to_string(), None),
                ("echo d".to_string(), None),
            ]
        );
        for line in [
            "{ echo a; } > f",
            "{ echo a; } 2>&1",
            "{ echo a; } | cat",
            "echo x | { cat; }",
            "{ echo a; } &",
            "time { echo a; }",
        ] {
            assert!(line_has_sh_only_group(line), "{line}");
        }
    }

    #[test]
    fn int366_a_brace_that_is_not_a_group_is_not_read_as_one() {
        for line in [
            "echo {",
            "echo }",
            "echo { dd }",
            "echo {a,b}",
            "echo ${HOME}",
            "{echo a; }",
            "{ echo a }",
            "{ echo a; b",
            "echo \"{ a; }\"",
            "echo '{ a; }'",
            "echo \\{ a; \\}",
            "! { false; }",
            "f() { echo a; }",
            "find . -exec echo {} \\;",
            "{ echo a; } > f",
            "{ echo a; }; echo b",
        ] {
            assert_eq!(brace_group_body(line), None, "{line}");
        }
        for line in [
            "{ echo a; }",
            "{ echo a; } && echo b",
            "{ echo a > f; }",
            "{ echo a | cat; }",
            "echo '{ a; } > f'",
        ] {
            assert!(!line_has_sh_only_group(line), "{line}");
        }
        assert_eq!(segs("echo {; echo }").len(), 2);
    }
}

#[cfg(test)]
mod int373 {
    //! Truth-pass findings 7, 9, 10, 11, 12, 13, 14 and 23, through the same run_input both doors
    //! call. Each test fails on c206bb57 and passes with the fix. Findings 6 and 8 and the REPL
    //! half of 10 live in repl_main, which a unit test cannot drive; they are proved in a pty.
    use crate::db::StateDb;
    use crate::engine::{Engine, SegmentOutcome};

    fn engine() -> Engine {
        let db = StateDb::open_in_memory().expect("in-memory db");
        Engine::new(db, "/tmp".to_string(), Vec::new())
    }

    fn run(e: &mut Engine, line: &str) -> SegmentOutcome {
        crate::run_input(
            e,
            line,
            &mut crate::jobs::JobTable::new(),
            &mut std::collections::HashSet::new(),
            &mut None,
            0,
        )
    }

    /// (typed_text, execution_state, exit_code) for every command_execution row, oldest first.
    fn rows(e: &Engine) -> Vec<(String, String, Option<i32>)> {
        let mut st = e
            .db()
            .conn
            .prepare(
                "SELECT typed_text, execution_state, exit_code FROM command_execution \
                 ORDER BY started_at, execution_id",
            )
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    fn all_text(e: &Engine, sql: &str) -> Vec<String> {
        let mut st = e.db().conn.prepare(sql).unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    /// Finding 7: every segment that runs gets exactly one row, and it is closed.
    #[test]
    fn int373_every_segment_that_runs_gets_one_closed_row() {
        let _env = crate::test_env::lock();
        for line in [
            "export ZZ373A=x",
            "let ZZ373B = 5",
            "unset ZZ373A",
            "ZZ373C=1",
            "for i in 1; do true; done",
            "flow",
            "unpersist ZZ373B",
        ] {
            let mut e = engine();
            let _ = run(&mut e, line);
            let got = rows(&e);
            assert_eq!(got.len(), 1, "`{line}` left rows {got:?}");
            assert_eq!(got[0].0, line, "`{line}` typed_text");
            assert_ne!(got[0].1, crate::db::EXEC_STARTED, "`{line}` left open");
        }
    }

    /// Finding 11: an assignment that worked is status 0, whatever ran before it.
    #[test]
    fn int373_an_assignment_that_worked_is_status_zero() {
        let _env = crate::test_env::lock();
        for line in [
            "false; ZZ373D=1",
            "false; export ZZ373E=1",
            "false; let ZZ373F = 1",
            "false; unset ZZ373NOPE",
        ] {
            let mut e = engine();
            let _ = run(&mut e, line);
            assert_eq!(
                e.last_exit(),
                Some(0),
                "`{line}` left $? at {:?}",
                e.last_exit()
            );
        }
        let mut e = engine();
        let _ = run(&mut e, "false; export ZZ373G=1 && ZZ373H=ran");
        assert_eq!(
            e.var("ZZ373H").map(String::as_str),
            Some("ran"),
            "&& after export skipped"
        );
    }

    /// Finding 14: every NAME=VALUE word is set; an invalid one is refused, status 1, and the
    /// valid ones still are set (bash). `export NAME` keeps NAME's value. `unset A B` unsets both.
    #[test]
    fn int373_export_and_unset_take_every_word() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        let _ = run(&mut e, "export ZZ373I=1 ZZ373J=2");
        assert_eq!(e.var("ZZ373I").map(String::as_str), Some("1"));
        assert_eq!(e.var("ZZ373J").map(String::as_str), Some("2"));
        assert_eq!(std::env::var("ZZ373J").ok().as_deref(), Some("2"));

        let _ = run(&mut e, "export ZZ373K=\"x y\" ZZ373L=2");
        assert_eq!(e.var("ZZ373K").map(String::as_str), Some("x y"));
        assert_eq!(e.var("ZZ373L").map(String::as_str), Some("2"));

        let _ = run(&mut e, "export ZZ373M=1 =x");
        assert_eq!(e.var("ZZ373M").map(String::as_str), Some("1"));
        assert_eq!(e.last_exit(), Some(1), "`=x` must still be refused");

        let _ = run(&mut e, "ZZ373N=keep; export ZZ373N");
        assert_eq!(e.var("ZZ373N").map(String::as_str), Some("keep"));
        assert_eq!(std::env::var("ZZ373N").ok().as_deref(), Some("keep"));

        let _ = run(&mut e, "unset ZZ373I ZZ373J");
        assert_eq!(e.var("ZZ373I"), None);
        assert_eq!(e.var("ZZ373J"), None);
        assert!(std::env::var("ZZ373J").is_err());
        for k in ["ZZ373K", "ZZ373L", "ZZ373M", "ZZ373N"] {
            std::env::remove_var(k);
        }
    }

    /// Finding 13: `exit` alone leaves with the last status; `exit abc` is an error (2); `exit 1 2`
    /// does not leave (bash: too many arguments, status 1).
    #[test]
    fn int373_exit_without_a_number_keeps_the_last_status() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        assert!(matches!(
            run(&mut e, "false; exit"),
            SegmentOutcome::ExitShell
        ));
        assert_eq!(e.last_exit(), Some(1));

        let mut e = engine();
        assert!(matches!(run(&mut e, "exit abc"), SegmentOutcome::ExitShell));
        assert_eq!(e.last_exit(), Some(2));

        let mut e = engine();
        assert!(matches!(run(&mut e, "exit 1 2"), SegmentOutcome::Next));
        assert_eq!(e.last_exit(), Some(1));

        let mut e = engine();
        assert!(matches!(run(&mut e, "exit 3"), SegmentOutcome::ExitShell));
        assert_eq!(e.last_exit(), Some(3));
    }

    /// Finding 12: a job stopped with Ctrl-Z is status 148 (128 + SIGTSTP), as in bash, not 0.
    #[test]
    fn int373_a_stopped_job_is_status_148() {
        let mut e = engine();
        let mut jobs = crate::jobs::JobTable::new();
        e.set_last_exit(Some(0));
        let _ = e.absorb_result_with_jobs(
            crate::commands::CommandResult::Empty {
                suspension: Some(crate::commands::Suspension {
                    pgid: 4_000_000,
                    label: "sleep 20".to_string(),
                }),
            },
            "test",
            Some(&mut jobs),
        );
        assert_eq!(e.last_exit(), Some(148));
    }

    /// Finding 23: timing bookkeeping does not land in shell_history.
    #[test]
    fn int373_timing_is_not_written_to_shell_history() {
        let _env = crate::test_env::lock();
        let e = engine();
        crate::engine::record_timing(&e, "sleep 1", 900);
        let n: i64 = e
            .db()
            .conn
            .query_row("SELECT COUNT(*) FROM shell_history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    /// Finding 9: the history row, and so the audit copy the trigger makes of it, hold the
    /// redacted line. A row already in the table is not rewritten.
    #[test]
    fn int373_history_and_audit_hold_the_redacted_line() {
        let e = engine();
        e.db()
            .conn
            .execute(
                "INSERT INTO shell_history (command, timestamp) VALUES ('export OLD_TOKEN=old373', 1)",
                [],
            )
            .unwrap();
        for line in [
            "export MY_PASSWORD=hunter2xyz",
            "echo --token=abc123 done",
            "curl -H 'Authorization: Bearer sk-live-FAKE123' http://127.0.0.1:9",
        ] {
            e.db().save_history_entry(line).unwrap();
        }
        for table in ["shell_history", "shell_history_audit"] {
            let all = all_text(&e, &format!("SELECT command FROM {table} ORDER BY rowid"));
            let joined = all.join("\n");
            for secret in ["hunter2xyz", "abc123", "sk-live-FAKE123"] {
                assert!(!joined.contains(secret), "{table} holds {secret}: {all:?}");
            }
            assert!(joined.contains("MY_PASSWORD=***"), "{table}: {all:?}");
        }
        let old = all_text(&e, "SELECT command FROM shell_history WHERE timestamp = 1");
        assert_eq!(
            old,
            vec!["export OLD_TOKEN=old373".to_string()],
            "an old row was rewritten"
        );
    }

    /// Finding 9: failure memory in shell_state does not keep a secret either.
    #[test]
    fn int373_failure_memory_holds_no_secret() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        let _ = run(&mut e, "false --token=abc373secret");
        let all = all_text(&e, "SELECT value FROM shell_state");
        assert!(
            all.iter().any(|v| v.contains("--token=***")),
            "the failure was not remembered: {all:?}"
        );
        assert!(
            !all.join("\n").contains("abc373secret"),
            "shell_state: {all:?}"
        );
    }

    /// Finding 10: a `!!` or `!pattern` row is what the user typed, so the lookups that answer
    /// `!!`, `!pattern` and up-arrow skip it rather than hand back another reference.
    #[test]
    fn int373_history_lookups_skip_history_references() {
        let e = engine();
        for (c, ts) in [("echo one", 10), ("!!", 11), ("!ech", 12)] {
            e.db()
                .conn
                .execute(
                    "INSERT INTO shell_history (command, timestamp) VALUES (?1, ?2)",
                    rusqlite::params![c, ts],
                )
                .unwrap();
        }
        assert_eq!(e.db().get_last_command().as_deref(), Some("echo one"));
        assert_eq!(
            e.db().get_command_matching("ech").as_deref(),
            Some("echo one")
        );
        let mut rl: rustyline::Editor<(), rustyline::history::FileHistory> =
            rustyline::Editor::new().expect("editor");
        e.db().load_history(&mut rl);
        let loaded: Vec<String> = rl.history().iter().map(|s| s.to_string()).collect();
        assert_eq!(loaded, vec!["echo one".to_string()]);
    }
}

#[cfg(test)]
mod int373_contract {
    //! The pieces the fix adds: the history-reference resolver, the REPL's one record helper, the
    //! group rule, the typed-text override, a failed exec, and the export word reader.
    use crate::db::StateDb;
    use crate::engine::Engine;
    use crate::{resolve_history_ref, HistoryRef};

    fn engine() -> Engine {
        Engine::new(
            StateDb::open_in_memory().expect("db"),
            "/tmp".to_string(),
            Vec::new(),
        )
    }

    fn run(e: &mut Engine, line: &str) {
        let _ = crate::run_input(
            e,
            line,
            &mut crate::jobs::JobTable::new(),
            &mut std::collections::HashSet::new(),
            &mut None,
            0,
        );
    }

    fn rows(e: &Engine) -> Vec<(String, Option<String>, String, Option<i32>)> {
        let mut st = e
            .db()
            .conn
            .prepare(
                "SELECT typed_text, executed_text, execution_state, exit_code FROM command_execution \
                 ORDER BY started_at, execution_id",
            )
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn int373_history_refs_resolve_from_this_session_first() {
        let db = StateDb::open_in_memory().expect("db");
        db.save_history_entry("export MY_TOKEN=old-session-value")
            .unwrap();
        db.save_history_entry("echo older").unwrap();
        let session = vec!["export MY_TOKEN=s3cr3t".to_string(), "echo one".to_string()];
        assert_eq!(
            resolve_history_ref("echo hi", &session, &db),
            HistoryRef::NotARef
        );
        assert_eq!(
            resolve_history_ref("!!x", &session, &db),
            HistoryRef::NotARef
        );
        assert_eq!(
            resolve_history_ref("!!", &session, &db),
            HistoryRef::Found("echo one".into())
        );
        // This session's line keeps its secret: it never left memory.
        assert_eq!(
            resolve_history_ref("!export", &session, &db),
            HistoryRef::Found("export MY_TOKEN=s3cr3t".into())
        );
        // Nothing this session: the stored row, which lost its secret, is refused, not run.
        assert!(matches!(
            resolve_history_ref("!export", &[], &db),
            HistoryRef::Refused(m) if m.contains("secret removed")
        ));
        assert_eq!(
            resolve_history_ref("!older", &[], &db),
            HistoryRef::Found("echo older".into())
        );
        assert!(matches!(
            resolve_history_ref("!zzz373", &session, &db),
            HistoryRef::Refused(_)
        ));
        let empty = StateDb::open_in_memory().expect("db");
        assert!(matches!(
            resolve_history_ref("!!", &[], &empty),
            HistoryRef::Refused(_)
        ));
    }

    #[test]
    fn int373_a_repl_line_is_one_closed_row_with_its_outcome() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        crate::record::line(&mut e, "? last commit", |e| {
            e.set_last_exit(Some(0));
            e.report_outcome(Some("git log --oneline -1".into()));
        });
        crate::record::line(&mut e, "? deploy", |e| e.set_blocked());
        assert_eq!(
            rows(&e),
            vec![
                (
                    "? last commit".into(),
                    Some("git log --oneline -1".into()),
                    "ok".into(),
                    Some(0)
                ),
                ("? deploy".into(), None, "blocked".into(), None),
            ]
        );
    }

    #[test]
    fn int373_a_group_is_recorded_by_its_pieces_once() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        run(&mut e, "(echo a; echo b)");
        let typed: Vec<String> = rows(&e).into_iter().map(|r| r.0).collect();
        assert_eq!(typed, vec!["echo a".to_string(), "echo b".to_string()]);
        let mut e = engine();
        run(&mut e, "{ echo a; }");
        let typed: Vec<String> = rows(&e).into_iter().map(|r| r.0).collect();
        assert_eq!(typed, vec!["echo a".to_string()]);
        let e = engine();
        assert!(e.runs_as_group("(echo a)"));
        assert!(!e.runs_as_group("()"));
        assert!(!e.runs_as_group("echo (a)"));
    }

    #[test]
    fn int373_the_typed_text_survives_an_expansion() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        e.set_typed_line(Some("!!".into()));
        run(&mut e, "echo one");
        e.set_typed_line(None);
        let got = rows(&e);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "!!");
        assert_eq!(got[0].1.as_deref(), Some("echo one"));
    }

    /// Finding 6, the half a unit test can run: exec() that fails leaves the row closed with the
    /// error, never `started` and never `exit`. (A successful exec replaces the test process.)
    #[test]
    fn int373_an_exec_that_fails_is_closed_as_an_error() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        run(&mut e, "exec /nonexistent-int373/prog");
        let got = rows(&e);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].2, "error", "{got:?}");
        assert_eq!(e.last_exit(), Some(1));
    }

    #[test]
    fn int373_reclose_changes_only_a_row_in_the_named_state() {
        let db = StateDb::open_in_memory().expect("db");
        for (id, state) in [(1u64, "exit"), (2, "ok")] {
            db.begin_command_execution(&crate::db::ExecutionStart {
                session_id: "s",
                execution_id: id,
                typed_text: "x",
                cwd: "/",
                intent_id: None,
                started_at: 1,
            })
            .unwrap();
            db.close_command_execution_if_open(&crate::db::ExecutionCompletion {
                session_id: "s",
                execution_id: id,
                executed_text: None,
                state,
                exit_code: None,
                duration_ms: None,
                finished_at: 2,
            })
            .unwrap();
        }
        let done = |id| crate::db::ExecutionCompletion {
            session_id: "s",
            execution_id: id,
            executed_text: None,
            state: "error",
            exit_code: Some(1),
            duration_ms: None,
            finished_at: 3,
        };
        assert_eq!(db.reclose_command_execution(&done(1), "exit").unwrap(), 1);
        assert_eq!(db.reclose_command_execution(&done(2), "exit").unwrap(), 0);
    }

    #[test]
    fn int373_a_stopped_command_is_recorded_stopped_until_the_next_status() {
        let mut e = engine();
        e.set_stopped();
        assert_eq!(e.last_exit(), Some(148));
        assert_eq!(e.last_state(), crate::db::EXEC_STOPPED);
        e.set_last_exit(Some(148));
        assert_eq!(
            e.last_state(),
            crate::db::EXEC_ERROR,
            "a program that exits 148 did not stop"
        );
        e.set_last_exit(Some(0));
        assert_eq!(e.last_state(), crate::db::EXEC_OK);
    }

    #[test]
    fn int373_export_words_follow_shell_quoting() {
        use crate::engine::{assignment_words, expand_word};
        assert_eq!(assignment_words("A=1 B=2"), vec!["A=1", "B=2"]);
        assert_eq!(
            assignment_words("A=\"x y\"  B='p q'"),
            vec!["A=\"x y\"", "B='p q'"]
        );
        assert_eq!(
            assignment_words("A=$(echo a b) B=${X:-c d}"),
            vec!["A=$(echo a b)", "B=${X:-c d}"]
        );
        let mut vars = std::collections::HashMap::new();
        vars.insert("X373".to_string(), "v".to_string());
        assert_eq!(expand_word("\"$X373 w\"", &vars, None), "v w");
        assert_eq!(expand_word("'$X373'", &vars, None), "$X373");
        assert_eq!(expand_word("a\\ b", &vars, None), "a b");
    }

    #[test]
    fn int373_secret_shapes_are_recognised_once_redacted() {
        assert!(crate::db::holds_redacted_secret("export MY_TOKEN=***"));
        assert!(crate::db::holds_redacted_secret(
            "curl -H 'Authorization: Bearer ***' x"
        ));
        assert!(!crate::db::holds_redacted_secret("export MY_TOKEN=abc"));
        assert!(!crate::db::holds_redacted_secret("echo ***"));
    }
}

#[cfg(test)]
mod int373_repair {
    //! Rows written before the fix (findings 6, 8, 9, 23), the `let` secret shape, the stopped
    //! row closed under fg or kill (finding 12), and a bare `export` (finding 14). Fake values.
    use crate::db::{redact_secrets, repair_recorded_rows, StateDb, RECORDED_ROWS_REPAIR_KEY};
    use crate::engine::Engine;

    fn engine() -> Engine {
        Engine::new(
            StateDb::open_in_memory().expect("db"),
            "/tmp".to_string(),
            Vec::new(),
        )
    }

    fn texts(db: &StateDb, sql: &str) -> Vec<String> {
        let mut st = db.conn.prepare(sql).unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    fn audit_guard_sql(db: &StateDb) -> String {
        db.conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'trg_audit_no_update'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// A state.db as the shell before the fix left it: open, then forget the repair ran, then
    /// write rows the old way (straight SQL, no redaction).
    fn legacy_db() -> StateDb {
        let db = StateDb::open_in_memory().expect("db");
        db.conn
            .execute(
                "DELETE FROM shell_state WHERE key = ?1",
                [RECORDED_ROWS_REPAIR_KEY],
            )
            .unwrap();
        let hist = |cmd: &str, cwd: Option<&str>| {
            db.conn
                .execute(
                    "INSERT INTO shell_history (command, timestamp, cwd) VALUES (?1, 1, ?2)",
                    rusqlite::params![cmd, cwd],
                )
                .unwrap();
        };
        hist("export MY_PASSWORD=fake-hunter2", Some("/w"));
        hist("echo plain", Some("/w"));
        hist("TIMING:sleep:1031", None);
        hist("? last commit", Some("/w"));
        hist("git log --oneline -1", None);
        hist("echo kept-no-cwd", None);
        hist(
            "curl -H 'Authorization: Bearer fake-sk-123' http://127.0.0.1:9",
            Some("/w"),
        );
        let ce = |id: i64, typed: &str, state: &str| {
            db.conn
                .execute(
                    "INSERT INTO command_execution (session_id, execution_id, typed_text, \
                     execution_state, started_at) VALUES ('old', ?1, ?2, ?3, 1)",
                    rusqlite::params![id, typed, state],
                )
                .unwrap();
        };
        ce(1, "reload", "started");
        ce(2, "exec true", "started");
        ce(3, "sleep 30", "started");
        ce(4, "echo --token=fake-tok", "ok");
        // Already redacted at insert (INT-315): not counted, not rewritten.
        ce(5, "echo --token=***", "ok");
        db.conn
            .execute_batch(
                "INSERT INTO shell_state (key, value) VALUES
                   ('last_failed_command', 'curl --password fake-pw x'),
                   ('failure_log_1', 'export API_KEY=fake-key|  exited 1'),
                   ('last_commit_count', 'MY_TOKEN=not-a-command-store');
                 INSERT INTO command_snapshots (name, timestamp, command)
                   VALUES ('s', 1, 'rm -rf x --token=fake-tok');
                 CREATE TABLE nsh_sessions (name TEXT PRIMARY KEY, directory TEXT, intent TEXT,
                   commands TEXT, env_vars TEXT, created_at INTEGER, updated_at INTEGER);
                 INSERT INTO nsh_sessions VALUES ('w', '/w', '',
                   '[\"export GH_TOKEN=fake-gh\",\"ls\"]',
                   '{\"PATH\":\"/bin\",\"ZERO_API_TOKEN\":\"fake-zero\"}', 1, 1);",
            )
            .unwrap();
        db
    }

    #[test]
    fn int373_repair_redacts_every_stored_copy_and_keeps_the_audit_guard() {
        let db = legacy_db();
        let guard_before = audit_guard_sql(&db);
        let counts = repair_recorded_rows(&db.conn)
            .unwrap()
            .expect("first run repairs");
        assert_eq!(counts.history_redacted, 2);
        assert_eq!(counts.audit_redacted, 2);
        assert_eq!(counts.executions_redacted, 1);
        assert_eq!(
            counts.state_redacted, 2,
            "only failure memory keys, not other state"
        );
        assert_eq!(counts.snapshots_redacted, 1);
        assert_eq!(counts.sessions_redacted, 1);
        let all = [
            texts(&db, "SELECT command FROM shell_history"),
            texts(&db, "SELECT command FROM shell_history_audit"),
            texts(&db, "SELECT typed_text FROM command_execution"),
            texts(
                &db,
                "SELECT value FROM shell_state WHERE key NOT LIKE 'last_commit%'",
            ),
            texts(&db, "SELECT command FROM command_snapshots"),
            texts(&db, "SELECT commands || env_vars FROM nsh_sessions"),
        ]
        .concat();
        for t in &all {
            assert!(!t.contains("fake-"), "a fake secret survived: {t}");
        }
        assert!(all.iter().any(|t| t == "export MY_PASSWORD=***"));
        // Untouched: a state key that is not failure memory.
        assert_eq!(
            texts(
                &db,
                "SELECT value FROM shell_state WHERE key = 'last_commit_count'"
            ),
            vec!["MY_TOKEN=not-a-command-store".to_string()]
        );
        // The audit guard is back, byte for byte, and still refuses.
        assert_eq!(audit_guard_sql(&db), guard_before);
        assert!(db
            .conn
            .execute("UPDATE shell_history_audit SET command = 'x'", [])
            .is_err());
        assert!(db
            .conn
            .execute("DELETE FROM shell_history_audit", [])
            .is_err());
    }

    #[test]
    fn int373_repair_removes_timing_and_nl_copies_and_closes_exec_rows() {
        let db = legacy_db();
        let audit_before = texts(&db, "SELECT command FROM shell_history_audit").len();
        let counts = repair_recorded_rows(&db.conn)
            .unwrap()
            .expect("first run repairs");
        assert_eq!(counts.timing_deleted, 1);
        assert_eq!(counts.nl_copies_deleted, 1);
        assert_eq!(counts.exec_rows_closed, 2);
        let history = texts(&db, "SELECT command FROM shell_history ORDER BY id");
        assert!(!history.iter().any(|c| c.starts_with("TIMING:")));
        assert!(!history.contains(&"git log --oneline -1".to_string()));
        assert!(history.contains(&"? last commit".to_string()));
        assert!(
            history.contains(&"echo kept-no-cwd".to_string()),
            "no `?` before it"
        );
        assert_eq!(
            texts(&db, "SELECT command FROM shell_history_audit").len(),
            audit_before,
            "the audit keeps every row"
        );
        assert_eq!(
            texts(&db, "SELECT typed_text || ':' || execution_state FROM command_execution ORDER BY execution_id"),
            vec![
                "reload:exit",
                "exec true:exit",
                "sleep 30:started",
                "echo --token=***:ok",
                "echo --token=***:ok"
            ]
        );
        // Once only, and it says what it did.
        assert!(repair_recorded_rows(&db.conn).unwrap().is_none());
        let note = texts(
            &db,
            &format!("SELECT value FROM shell_state WHERE key = '{RECORDED_ROWS_REPAIR_KEY}'"),
        );
        assert_eq!(note.len(), 1);
        assert!(note[0].contains("timing_deleted=1") && note[0].contains("exec_rows_closed=2"));
    }

    #[test]
    fn int373_a_fresh_database_is_marked_repaired_and_has_the_slow_index() {
        let db = StateDb::open_in_memory().expect("db");
        assert!(repair_recorded_rows(&db.conn).unwrap().is_none());
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
                 AND name = 'idx_command_execution_slow'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn int373_let_with_a_secret_name_is_redacted() {
        assert_eq!(
            redact_secrets("let MY_TOKEN = fake-abc"),
            "let MY_TOKEN = ***"
        );
        assert_eq!(
            redact_secrets("let MY_TOKEN = \"fake abc\""),
            "let MY_TOKEN = \"***\""
        );
        assert_eq!(redact_secrets("let B1 = 5"), "let B1 = 5");
        assert_eq!(redact_secrets("letter MY_TOKEN = x"), "letter MY_TOKEN = x");
        assert!(crate::db::holds_redacted_secret("let MY_TOKEN = ***"));
    }

    #[test]
    fn int373_fg_or_kill_closes_the_stopped_row() {
        let e = engine();
        let sid = crate::exec::session_id();
        for (id, state) in [(901i64, "stopped"), (902, "ok")] {
            e.db()
                .conn
                .execute(
                    "INSERT INTO command_execution (session_id, execution_id, typed_text, \
                     execution_state, exit_code, duration_ms, started_at) \
                     VALUES (?1, ?2, 'sleep 20', ?3, 148, 700, 1)",
                    rusqlite::params![sid, id, state],
                )
                .unwrap();
        }
        crate::record::close_stopped(e.db(), Some(901), 0);
        crate::record::close_stopped(e.db(), Some(902), 143);
        crate::record::close_stopped(e.db(), None, 1);
        let got = texts(
            e.db(),
            "SELECT execution_state || ':' || exit_code || ':' || duration_ms \
             FROM command_execution ORDER BY execution_id",
        );
        assert_eq!(
            got,
            vec!["ok:0:700", "ok:148:700"],
            "only the stopped row changes"
        );
    }

    #[test]
    fn int373_a_declined_command_is_recorded_blocked() {
        let mut e = engine();
        e.set_blocked();
        assert_eq!(e.last_exit(), Some(1));
        assert_eq!(e.last_state(), crate::db::EXEC_BLOCKED);
        e.set_last_exit(Some(1));
        assert_eq!(e.last_state(), crate::db::EXEC_ERROR);
    }

    #[test]
    fn int373_a_bare_export_lists_and_succeeds() {
        let _env = crate::test_env::lock();
        let mut e = engine();
        e.set_last_exit(Some(1));
        let _ = crate::run_input(
            &mut e,
            "export",
            &mut crate::jobs::JobTable::new(),
            &mut std::collections::HashSet::new(),
            &mut None,
            0,
        );
        assert_eq!(e.last_exit(), Some(0));
    }
}

#[cfg(test)]
mod int388_welcome_tests {
    fn fn_body(src: &str, needle: &str) -> String {
        let start = src
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} is missing"));
        let rest = &src[start..];
        let end = rest[1..].find("\nfn ").map(|i| i + 1).unwrap_or(rest.len());
        rest[..end].to_string()
    }

    #[test]
    fn int388_welcome_says_git_unknown_when_a_git_call_fails() {
        let body = fn_body(include_str!("main.rs"), "fn print_welcome(");
        let git = body
            .find("// -- git")
            .expect("the git section of print_welcome");
        let block = &body[git..];
        let header = block
            .find("// -- header")
            .expect("the header that follows the git section");
        let section = &block[..header];
        assert!(
            section.contains("git unknown"),
            "a failed git call did not print git unknown: {section}"
        );
    }

    #[test]
    fn int388_skipped_chain_part_is_marked_before_it_could_print_a_header() {
        let body = fn_body(include_str!("main.rs"), "pub(crate) fn run_input(");
        let header = body.find("seg_idx + 1").expect("the [n/m] header");
        let skip = body.find("chain_skips(").expect("the skip decision");
        assert!(
            skip < header,
            "the skip decision is not before the part header"
        );
    }

    #[test]
    fn chain_part_line_names_a_skip_and_a_running_part() {
        assert_eq!(super::chain_part_line(2, 2, None), "  [2/2] skipped");
        assert_eq!(super::chain_part_line(1, 3, Some("true")), "  [1/3] true");
    }

    fn scratch_dir(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("nsh-git-{label}-{}-{}", std::process::id(), nanos));
        std::fs::create_dir(&dir).expect("scratch dir");
        dir
    }

    fn cleared(test: &str) -> bool {
        if std::env::var_os("NSH_NO_GIT_ENV").is_some() {
            return false;
        }
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([test, "--exact", "--test-threads=1"]);
        crate::test_git::drop_git_env(&mut cmd);
        cmd.env("NSH_NO_GIT_ENV", "1");
        let status = cmd.status().unwrap();
        assert!(status.success(), "{test} child {status}");
        true
    }

    #[test]
    fn git_stdout_is_none_when_the_directory_does_not_exist() {
        if cleared("int388_welcome_tests::git_stdout_is_none_when_the_directory_does_not_exist") {
            return;
        }
        let missing =
            std::env::temp_dir().join(format!("nsh-git-missing-{}-absent", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        assert_eq!(
            super::git_stdout(missing.to_str().unwrap(), &["status", "--porcelain"]),
            None
        );
    }

    #[test]
    fn git_stdout_is_none_for_a_directory_that_is_not_a_repo() {
        if cleared("int388_welcome_tests::git_stdout_is_none_for_a_directory_that_is_not_a_repo") {
            return;
        }
        let dir = scratch_dir("plain");
        let got = super::git_stdout(dir.to_str().unwrap(), &["status", "--porcelain"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, None);
    }

    #[test]
    fn git_stdout_is_empty_for_a_fresh_repository() {
        if cleared("int388_welcome_tests::git_stdout_is_empty_for_a_fresh_repository") {
            return;
        }
        let dir = scratch_dir("repo");
        let init = crate::test_git::git()
            .args(["init", "-q"])
            .arg(&dir)
            .status()
            .expect("git init");
        assert!(init.success(), "git init");
        let got = super::git_stdout(dir.to_str().unwrap(), &["status", "--porcelain"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, Some(String::new()));
    }
}

#[cfg(test)]
mod int392_yazi_tests {
    use std::os::unix::fs::MetadataExt;

    fn yazi_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn int392_f0027_the_cwd_file_is_private_to_this_session() {
        let _hold = yazi_test_lock();
        let p = super::yazi_cwd_file();
        assert_ne!(p, std::env::temp_dir().join("nsh-cwd.tmp"));
        let parent = p.parent().expect("a parent");
        assert!(parent.exists(), "{}", parent.display());
        let meta = std::fs::metadata(parent).unwrap();
        assert_eq!(meta.uid(), unsafe { libc::getuid() });
        assert_eq!(meta.mode() & 0o077, 0, "mode {:o}", meta.mode());
        assert_eq!(super::yazi_cwd_file(), p);
        super::yazi_cwd_clear(&p);
        assert!(
            !parent.exists(),
            "the private directory is removed with the file"
        );
        let again = super::yazi_cwd_file();
        assert_eq!(again, p);
        let meta = std::fs::metadata(parent).unwrap();
        assert_eq!(meta.mode() & 0o077, 0, "mode {:o}", meta.mode());
        super::yazi_cwd_clear(&again);
    }

    /// A symlink planted at the next cwd directory must not be reused, and
    /// cleanup must not delete the file it points at.
    #[test]
    fn int392_f0027_a_planted_symlink_is_not_reused() {
        let _hold = yazi_test_lock();
        let first = super::yazi_cwd_file();
        let planted = first.parent().expect("a parent").to_path_buf();
        super::yazi_cwd_clear(&first);

        let victim = std::env::temp_dir().join(format!("nsh-yazi-victim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&victim);
        std::fs::create_dir_all(&victim).unwrap();
        let victim_cwd = victim.join("cwd");
        std::fs::write(&victim_cwd, "keep\n").unwrap();
        let _ = std::fs::remove_file(&planted);
        std::os::unix::fs::symlink(&victim, &planted).unwrap();

        let got = super::yazi_cwd_file();
        let used = got.parent().expect("the directory that was used");
        let meta = std::fs::symlink_metadata(used).expect("metadata without following");
        assert!(
            meta.file_type().is_dir() && !meta.file_type().is_symlink(),
            "used {} which is not a real directory",
            used.display()
        );
        assert_ne!(used, planted.as_path(), "the planted symlink was used");
        assert_eq!(meta.uid(), unsafe { libc::getuid() });
        assert_eq!(meta.mode() & 0o777, 0o700, "mode {:o}", meta.mode());
        assert!(
            victim_cwd.is_file(),
            "the victim cwd file is gone before cleanup"
        );
        super::yazi_cwd_clear(&got);
        assert!(victim_cwd.is_file(), "cleanup removed the victim cwd file");
        let _ = std::fs::remove_file(&planted);
        let _ = std::fs::remove_dir_all(&victim);
        super::yazi_cwd_clear(&got);
    }
}

#[cfg(test)]
mod int394_term_tests {
    use super::record_term_command;

    fn db() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE shell_history (id INTEGER PRIMARY KEY, command TEXT, timestamp INTEGER);
             CREATE TABLE term_commands (
                id INTEGER PRIMARY KEY,
                session_id TEXT,
                working_dir TEXT,
                exit_code INTEGER,
                duration_ms INTEGER,
                command TEXT
             );
             INSERT INTO shell_history (command, timestamp) VALUES ('echo hi', 1);",
        )
        .unwrap();
        conn
    }

    fn stored(conn: &rusqlite::Connection) -> (i64, Option<i32>, Option<String>) {
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM term_commands", [], |r| r.get(0))
            .unwrap();
        if n == 0 {
            return (0, None, None);
        }
        let (code, cmd): (Option<i32>, String) = conn
            .query_row("SELECT exit_code, command FROM term_commands", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        (n, code, Some(cmd))
    }

    #[test]
    fn int394_f0141_no_row_when_no_command_ran() {
        let conn = db();
        let n = record_term_command(&conn, "s", "/tmp", false, None, None).unwrap();
        assert_eq!(n, 0);
        assert_eq!(stored(&conn).0, 0);
    }

    #[test]
    fn int394_f0141_an_unknown_exit_is_null() {
        let conn = db();
        record_term_command(&conn, "s", "/tmp", true, None, Some(4)).unwrap();
        let (n, code, cmd) = stored(&conn);
        assert_eq!(n, 1);
        assert_eq!(code, None, "stored {code:?} for {cmd:?}");
    }

    #[test]
    fn int394_f0141_a_real_exit_is_kept() {
        let conn = db();
        record_term_command(&conn, "s", "/tmp", true, Some(3), Some(4)).unwrap();
        let (n, code, cmd) = stored(&conn);
        assert_eq!(n, 1);
        assert_eq!(code, Some(3));
        assert_eq!(cmd.as_deref(), Some("echo hi"));
    }

    #[test]
    fn int394_f0141_zero_is_still_zero() {
        let conn = db();
        record_term_command(&conn, "s", "/tmp", true, Some(0), Some(4)).unwrap();
        assert_eq!(stored(&conn).1, Some(0));
    }
}
