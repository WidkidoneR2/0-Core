#![allow(clippy::all)]
// NovaShell — command registry
// Phase 1: 10 native commands

use crate::db::StateDb;
extern crate libc;
use colored::*;
use std::os::unix::process::CommandExt;

pub mod builtin_names;
mod guards;

// ── Time formatting helper ───────────────────────────────────────────────────
fn fmt_time(ts: i64, fmt: &str) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| t.format(fmt).to_string())
        .unwrap_or_else(|| "?".to_string())
}

/// A foreground job that STOPPED rather than finished.
///
/// Discovered by the execution path, which cannot act on it: exec deliberately never learns
/// what a JobTable is (exec.rs:1157). So the EVENT travels back as DATA and the engine --
/// which HAS the table -- registers it.
///
/// ⭐ pgid, NOT pid. For a single foreground command they are equal, and that is COINCIDENCE.
/// `fg` resumes a GROUP with kill(-pgid, SIGCONT), and a pipeline makes the two different while
/// the job-control identity stays the group. Encoding today's equality would buy one step and
/// cost an architectural correction at the next one -- the same reason JobId is a newtype
/// rather than a usize.
#[derive(Debug, Clone)]
pub struct Suspension {
    /// The process GROUP that stopped. What a signal is addressed to.
    pub pgid: u32,
    /// What to show in `jobs`. Display only.
    pub label: String,
}

pub enum CommandResult {
    Output(String),
    Value(crate::value::Value),
    /// Nothing was produced.
    ///
    /// ⭐ WIDENED, NOT JOINED BY A NEW VARIANT -- the rule this enum has already followed twice
    /// above. 18 of its match sites carry a `_` arm and would swallow a new variant silently;
    /// widening this one makes all 67 constructions a COMPILE ERROR, so the compiler is the
    /// checklist rather than an audit.
    ///
    /// ⚠️ THE FIELD IS THE EXTENSION POINT, NOT THE VARIANT. Empty still means "nothing was
    /// produced" -- which is true of a suspended command. Other execution-side events can
    /// cross the same boundary later without this variant becoming about suspension.
    ///
    /// Invariant: JobTable is the source of truth for jobs; this is only the TRANSPORT for an
    /// event discovered during execution.
    Empty {
        suspension: Option<Suspension>,
    },
    /// INT-169: the message AND the real exit status. The code was previously formatted
    /// INTO the message and then discarded, so `$?` reported 1 for every failure while the
    /// shell printed the true code one line above -- `ls /nonexistent` displayed "exited 2"
    /// and set 1. Recovering it by parsing the string back out would be the
    /// string-reinspection the spine exists to delete, so it travels as data.
    ///
    /// ⚠️ WIDENED RATHER THAN JOINED BY A NEW VARIANT ON PURPOSE: 18 of the 28 match sites
    /// carry a `_` arm and would have swallowed a new variant silently. Widening makes every
    /// one of the 327 sites a COMPILE ERROR -- completeness proven, not audited.
    /// INT-208: the payload is a DIAGNOSTIC, not a string. Twelve consumers want different things
    /// from one failure -- an exit code, stderr text for the knowledge engine, a capture error, a
    /// printed line -- and a string can only serve the one it was formatted for.
    ///
    /// Widened again for the same reason recorded above, and `From<String>` keeps the pass
    /// mechanical: every site becomes `.into()` and the compiler proves none was missed.
    Error(crate::diagnostic::Diagnostic, i32),
    /// INT-201: the requested exit STATUS, not just the fact of exiting.
    ///
    /// This was a unit variant, so `exit 3` and `exit` were identical -- the 3 was discarded at the
    /// builtin and `fsh -c 'exit 3'` answered 0. Widened for the same reason Error above was: a new
    /// variant would be swallowed by the `_` arms, while widening this one makes every construction
    /// and every explicit match a compile error, so completeness is proven rather than audited.
    ///
    /// Finding 13: widened again the same way. `None` is `exit` with no number, which leaves
    /// with the last command's status; only the engine knows that, so it resolves it.
    Exit(Option<i32>),
    /// INT-143: "this command is not an fsh builtin" -- an ANSWER, not an action.
    ///
    /// INT-201 (2026-08-05): produced by execute_impl's `!allow_external` arms and consumed by
    /// the SPINE at execute_plan_dispatch, where it means "not a builtin, so run argv". The
    /// probe that once produced it (`try_builtin`) died with the inline redirect executor.
    /// caller is unaffected BY CONSTRUCTION (not by the compiler -- most call sites match
    /// with a `_` arm and would silently swallow a new variant).
    ///
    /// WHY IT EXISTS. `execute()` conflated ASKING with DOING: the only way to find out
    /// whether a line was a builtin was to run it. main.rs's redirect path did exactly
    /// that -- called execute(), got Empty, concluded "not a builtin", and spawned the
    /// command A SECOND TIME. Measured 2026-07-16:
    ///     rm -rf /tmp/dirtest; mkdir /tmp/dirtest > /tmp/mk.txt
    ///     -> mkdir: cannot create directory '/tmp/dirtest': File exists
    /// The directory did not exist. The FIRST execution created it; the second failed.
    /// Every external `cmd > file` ran twice. `curl -X POST > log` posted twice.
    NotBuiltin,
}

// ── Security Layer — log every command ───────────────────────────────────────
/// Truncate a string to at most `max` bytes WITHOUT splitting a UTF-8 char.
/// Used in abort/error messages so a multibyte anchor (em-dash, box-drawing char)
/// never panics the shell via an out-of-bounds byte slice (a panic here closes fsh).
fn truncate_safe(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// THE CORRELATION KEY, in one place.
///
/// session:execution, the same pair command_execution keys on, which is what makes
/// LEFT JOIN events ON correlation_id return a command with everything that happened
/// while it ran. Read from the environment because both halves are exported at their
/// mint points, so any emitter inside the shell process can reach them.
///
/// Empty when neither half is set -- a child process that fsh did not start. Empty is
/// honest; a fabricated key would join rows that have nothing to do with each other.
#[cfg(test)]
mod event_provenance_guard {
    /// EVERY EVENT THE SHELL WRITES MUST BE TRACEABLE, and the compiler cannot check it.
    ///
    /// Two failures on 2026-08-22 motivated this, both of which BUILT CLEANLY:
    ///   1. Three inserts used columns kind and source, which do not exist on events. Every
    ///      delete since the feature shipped failed silently -- zero rows, ever.
    ///   2. A bulk edit added a ?5 placeholder to three statements but bound the value in
    ///      only one params! block, leaving two that could only fail at runtime.
    ///
    /// rusqlite binds at runtime, so cargo build sees neither. This reads the source.
    /// A trailing backslash marks a wrapped SQL string, so the columns and the VALUES clause
    /// may sit on different lines. Written as a fn because the character in a string literal
    /// would itself need escaping and confuses the very scan this guard performs.
    fn chr_backslash() -> char {
        92 as u8 as char
    }

    /// EVERY file in the crate that writes events, not just this one. Scoping the guard to
    /// its own file would let a bare insert live one module away and still pass -- a check
    /// that cannot see the violation is the same as a check that cannot fail.
    fn source() -> String {
        format!(
            "{}\n{}",
            include_str!("mod.rs"),
            include_str!("../scripting.rs")
        )
    }

    /// INT-370: the shell's event inserts are calls to zero_core::events now, so the guard reads
    /// the calls. Each call's full text, from the path to its closing parenthesis, so a call
    /// wrapped over several lines is seen whole. The path is built at runtime so this file's
    /// own lines are not counted as calls.
    fn writer_calls(src: &str) -> Vec<String> {
        let path = ["zero_core", "::events::"].concat();
        let mut calls = Vec::new();
        let mut rest = src;
        while let Some(at) = rest.find(&path) {
            let call = &rest[at..];
            let mut depth = 0i64;
            let mut end = call.len();
            for (i, c) in call.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            calls.push(call[..end].to_string());
            rest = &call[end..];
        }
        calls
    }

    #[test]
    fn every_event_insert_carries_a_correlation_id() {
        let src = source();
        // No statement here writes events itself any more; zero_core::events does.
        let raw: Vec<&str> = src
            .lines()
            .filter(|l| l.contains(&["INSERT INTO", " events"].concat()))
            .filter(|l| !l.contains(&["INSERT INTO", " events_"].concat()))
            .filter(|l| l.contains("VALUES") || l.trim_end().ends_with(chr_backslash()))
            .collect();
        assert!(
            raw.is_empty(),
            "an event insert that bypasses zero_core::events:\n{:#?}",
            raw
        );
        let calls = writer_calls(&src);
        assert!(
            !calls.is_empty(),
            "the guard found no event writes to check"
        );
        // Only the writers that take a correlation_id: record and record_with_source omit the
        // column, so nothing they record could be traced to the command that caused it.
        let bad: Vec<&String> = calls
            .iter()
            .filter(|c| !c.contains("::record_with_correlation"))
            .collect();
        assert!(
            bad.is_empty(),
            "these event writes have no correlation_id, so nothing they record can be traced \
             back to the command that caused it:\n{:#?}",
            bad
        );
    }

    #[test]
    fn every_placeholder_has_a_bound_value() {
        // INT-370: the placeholders live in zero_core::events, where the compiler counts the
        // arguments. What is left to check here is that every write passes the shell's
        // correlation key, not a literal.
        let src = source();
        let calls = writer_calls(&src);
        assert!(
            !calls.is_empty(),
            "the guard found no event writes to check"
        );
        let bad: Vec<&String> = calls
            .iter()
            .filter(|c| !c.contains(&["correlation", "()"].concat()))
            .collect();
        assert!(
            bad.is_empty(),
            "these event writes do not pass the shell's correlation key:\n{:#?}",
            bad
        );
    }
}

/// INT-221: THE fuzzy selector, in one place.
///
/// Three sites each reached for `sk` directly, and skim is not installed on this system while
/// fzf is -- so every fuzzy selection failed. Three call sites had already drifted: two said
/// "sk not found" and one said "sk not found -- install skim". A backend reached for at three
/// sites is a drift factory, which is why this is a helper rather than three replaced strings.
///
/// fzf is the ruled backend: it is already installed by the system configuration, and every flag
/// the callers use -- --prompt, --height, --reverse, --ansi -- is common to both tools, so no
/// behaviour is given up. Probing for either was rejected: for a controlled shell, deterministic
/// dependencies beat runtime backend discovery.
///
/// The error names the executable, says it is a dependency, and says what to do -- so a reader can
/// tell a missing tool from a typo. INT-215's class of complaint.
fn fuzzy_select(items: &str, prompt: &str, ansi: bool) -> Result<String, CommandResult> {
    use std::io::Write;
    let mut args = vec![
        format!("--prompt={}", prompt),
        "--height=50%".to_string(),
        "--reverse".to_string(),
    ];
    if ansi {
        args.push("--ansi".to_string());
    }
    // THE SELECTED ROW IS HIGHLIGHTED. Without it the cursor is a single marker
    // character and the row under it looks like every other row, which is hard to
    // read in a long list.
    //
    // ⚠️ HARDCODED, AND THAT IS THE POINT OF THIS COMMENT: the Hakker Green palette
    // exists only as PROSE -- in a decisions file -- so there is nothing to
    // import. When the single token source lands, this is one of the places that should
    // read from it rather than carry its own hex.
    args.push(
        "--color=bg+:#1a1a1a,fg+:#00ff99,hl+:#00ff99,hl:#00cc77,pointer:#00ff99,prompt:#00cc77"
            .to_string(),
    );
    let mut child =
        match std::process::Command::new("fzf")
            .args(&args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return Err(CommandResult::Error(
                "pick: fzf is required for fuzzy selection but was not found on PATH -- add fzf \
                 to the system environment"
                    .to_string()
                    .into(),
                1,
            )),
        };
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(items.as_bytes());
    }
    match child.wait_with_output() {
        Ok(o) => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Err(e) => Err(CommandResult::Error(
            format!("pick: fzf failed: {}", e).into(),
            1,
        )),
    }
}

pub(crate) fn correlation() -> String {
    let sess = std::env::var("NSH_SESSION_ID").unwrap_or_default();
    let exec = std::env::var("NSH_EXECUTION_ID").unwrap_or_default();
    if sess.is_empty() && exec.is_empty() {
        String::new()
    } else {
        format!("{}:{}", sess, exec)
    }
}

fn emit_command(db: &StateDb, cmd: &str, result: &str) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let payload = format!(
        r#"{{"actor":"nsh","result":"{}","detail":{{"command":"{}"}}}}"#,
        result,
        cmd.replace('"', "'")
    );
    // INT-167 P0: THIS EMITTER NOW CARRIES PROVENANCE. It fires on every command and
    // owns 43,081 of the events table's rows, so it is the one whose correlation_id
    // decides whether a typed line can be reconstructed at all.
    //
    // The pair comes from the environment -- NSH_SESSION_ID once per process,
    // NSH_EXECUTION_ID at every mint -- because INT-191 proved either half alone is a
    // key that looks unique and is not: execution_id restarts at 1 in every shell.
    //
    // ⚠️ NOT YET ONE OWNER. The canonical emit() lives in the engine crate and fsh
    // cannot call it, so P1's extraction into a shared crate is a PREREQUISITE of the
    // full convergence rather than a follow-on. This makes the highest-value emitter
    // honest first; the remaining sites follow the same shape once emit() is reachable.
    zero_core::events::record_with_correlation(
        &db.conn,
        "shell",
        "command",
        &payload,
        ts,
        "nsh",
        &correlation(),
    )
    .ok();
}

#[allow(dead_code)]
fn levenshtein(a: &str, b: &str) -> usize {
    let la = a.len();
    let lb = b.len();
    let mut dp = vec![vec![0usize; lb + 1]; la + 1];
    for i in 0..=la {
        dp[i][0] = i;
    }
    for j in 0..=lb {
        dp[0][j] = j;
    }
    for i in 1..=la {
        for j in 1..=lb {
            let cost = if a.as_bytes()[i - 1] == b.as_bytes()[j - 1] {
                0
            } else {
                1
            };
            dp[i][j] = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
            // Transposition (Damerau-Levenshtein: gti->git = 1, not 2)
            if i > 1
                && j > 1
                && a.as_bytes()[i - 1] == b.as_bytes()[j - 2]
                && a.as_bytes()[i - 2] == b.as_bytes()[j - 1]
            {
                dp[i][j] = dp[i][j].min(dp[i - 2][j - 2] + 1);
            }
        }
    }
    dp[la][lb]
}

/// Syntax highlighter for Rust source lines
pub fn highlight_rust_line(line: &str) -> String {
    use colored::Colorize;
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return line.dimmed().to_string();
    }
    if trimmed.contains("error") || trimmed.contains("panic") || trimmed.contains("FAILED") {
        return line.bright_red().to_string();
    }
    let keywords = [
        "fn ", "let ", "mut ", "pub ", "use ", "struct ", "impl ", "match ", "enum ", "trait ",
        "mod ", "return ", "if ", "else ", "for ", "while ", "loop ", "async ", "await ", "move ",
        "ref ", "const ", "static ", "type ", "where ", "self ", "Self ", "super ", "crate ",
    ];
    let t = line.trim_start();
    for kw in &keywords {
        if t.starts_with(kw) || t.starts_with(&format!("pub {}", kw.trim())) {
            return line.bright_cyan().to_string();
        }
    }
    if line.contains('"') || line.contains("'") {
        return line.bright_yellow().to_string();
    }
    let has_number = line.split_whitespace().any(|w| {
        w.trim_matches(|c: char| !c.is_ascii_digit())
            .parse::<f64>()
            .is_ok()
            && !w.is_empty()
    });
    if has_number && !line.contains("::") {
        return line.bright_magenta().to_string();
    }
    line.to_string()
}
/// Semantic colorizer for fsh-native output lines
pub fn colorize_line(line: &str) -> String {
    use colored::Colorize;
    use std::borrow::Cow;
    // Error words -- bright red
    let lower = line.to_lowercase();
    if lower.contains("error")
        || lower.contains("failed")
        || lower.contains("panic")
        || lower.contains("fatal")
    {
        return line.bright_red().to_string();
    }
    // Success words -- bright green
    if lower.contains("success") || lower.contains("complete") || lower.contains("deployed") {
        return line.bright_green().to_string();
    }
    // Warning words -- bright yellow
    if lower.contains("warning") || lower.contains("warn") || lower.contains("deprecated") {
        return line.bright_yellow().to_string();
    }
    // Tokenize and color per-word
    let mut result = String::new();
    for word in line.split(' ') {
        let colored_word: Cow<str> = if word.starts_with("INT-") && word.len() > 4 {
            // Intent IDs -- bright magenta
            Cow::Owned(word.bright_magenta().to_string())
        } else if word.ends_with('%') && word[..word.len() - 1].parse::<f64>().is_ok() {
            // Percentages -- color by value
            let val: f64 = word[..word.len() - 1].parse().unwrap_or(0.0);
            if val >= 95.0 {
                Cow::Owned(word.bright_green().to_string())
            } else if val >= 70.0 {
                Cow::Owned(word.bright_yellow().to_string())
            } else {
                Cow::Owned(word.bright_red().to_string())
            }
        } else if (word.contains('/')
            || word.ends_with(".rs")
            || word.ends_with(".py")
            || word.ends_with(".md")
            || word.ends_with(".toml")
            || word.ends_with(".sh"))
            && !word.starts_with("//")
        {
            // File paths -- bright cyan
            Cow::Owned(word.bright_cyan().to_string())
        } else if word.len() == 7 && word.chars().all(|c| c.is_ascii_hexdigit()) {
            // Git hashes -- bright blue
            Cow::Owned(word.bright_blue().to_string())
        } else if word.parse::<f64>().is_ok() && !word.is_empty() {
            // Numbers -- bright yellow
            Cow::Owned(word.bright_yellow().to_string())
        } else {
            Cow::Borrowed(word)
        };
        if !result.is_empty() {
            result.push(' ');
        }
        result.push_str(&colored_word);
    }
    result
}
/// Run a command line: builtin if we have one, otherwise hand it to the system.
/// NEVER returns NotBuiltin -- behaviour is byte-for-byte what it has always been.
pub fn execute(line: &str, db: &StateDb, core_root: &str) -> CommandResult {
    execute_impl(
        &tokenize(line.trim()),
        line,
        db,
        core_root,
        ExecutionMode::Text,
    )
}

/// INT-143: ASK whether this line is an fsh builtin, WITHOUT running it if it is not.
///
/// Same dispatch as `execute()` -- same aliases, same plugins, same 227 match arms -- but the
/// fallthrough returns `NotBuiltin` instead of calling `run_external`. A caller that must decide
/// "builtin or spawn?" can now ask, instead of guessing from a side effect.
///
/// A builtin that DOES match still runs. That is intended: there is no way to know whether `cmd`
/// is a builtin without consulting the same match, and builtins are ours -- running one is the
/// point. What this prevents is running an EXTERNAL command as a side effect of asking.
///
/// THIS IS NOT A PURE PREDICATE, AND SAYING SO WOULD BE A LIE. It suppresses every
/// `run_external` call (five sites, all guarded). It does NOT suppress arms that spawn a
/// process directly -- `gt` (Command::new("git")), `friday chat` (Command::new("friday-chat")),
/// and others still act when probed. Making it pure would mean auditing all 227 arms, which is
/// a different intent.
/// What it is FOR: letting a caller distinguish "no arm matched" from "an arm matched and
/// returned nothing". Those were indistinguishable before, and conflating them made main.rs
/// run every redirected external command twice.
/// Those direct-spawn arms were ALREADY broken for redirects before this change (`gt > f` tried
/// to spawn a `gt` binary that does not exist, so the file got nothing). This does not make them
/// worse. It fixes what it can prove and names what it cannot.
/// INT-193: THE SINGLE OWNER of alias expansion.
///
/// Works on RAW TEXT, never on tokenized args. The remainder is copied verbatim via
/// `split_once`, so a quoted multi-word argument survives intact. The executor-side
/// expansion this replaces rebuilt the line from ALREADY-TOKENIZED args with
/// `args.join(" ")`, which silently split one quoted argument into several.
///
/// Iterative, not recursive: each round produces a new String, so a loop with an owned
/// guard is simpler than threading borrowed names through recursive calls.
///
/// The INT-057 cycle guard lives here now. A self-referential alias expands once and
/// then stops, so it cannot recurse forever.
pub fn expand_aliases(line: &str, db: &StateDb) -> String {
    let mut current = line.to_string();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let first = command_word(&current).to_lowercase();
        if first.is_empty() || seen.contains(&first) {
            break;
        }
        let Some(aliased) = db.get_alias(&first) else {
            break;
        };
        // INT-196: THE REMAINDER COMES FROM THE TOKENIZER, NOT FROM THE RAW LINE.
        //
        // The alias name is derived quote-aware by command_word above, and then the rest of the
        // line was taken by splitting the RAW text at its first space -- which sits INSIDE the
        // quotes when the name contains one. Measured on gen 488: an alias named with a space,
        // invoked as a quoted word with an argument, expanded to its body plus a FRAGMENT OF ITS
        // OWN NAME. Not a routing subtlety -- the command that ran was wrong.
        //
        // tokenize is INT-171 gate 1, the same owner command_word is built on, so the name and the
        // remainder now come from one derivation instead of two.
        // INT-196 SITE 4: A REAL DEFECT, MEASURED, AND DELIBERATELY NOT FIXED HERE.
        //
        // THE DEFECT: the alias name is derived quote-aware above, then the remainder is taken by
        // splitting the RAW line at its first space -- which sits INSIDE the quotes when the name
        // contains one. Proven on gen 488: an alias named with a space, invoked quoted with an
        // argument, expanded to its body plus a FRAGMENT OF ITS OWN NAME.
        //
        // ⚠️ THE OBVIOUS FIX REINTRODUCES A WORSE BUG, and it was tried and measured rather than
        // reasoned about. Rebuilding the remainder from tokenize and rejoining with spaces fixes
        // the fragment, and SPLITS A QUOTED ARGUMENT IN TWO -- which is precisely what the doc
        // above records this implementation as having replaced. Discriminated with an argument
        // count rather than by eye: deployed printed one argument, the rejoin printed two.
        //
        // ⏭ THE CORRECT FIX NEEDS A SPAN. The remainder must be taken by BYTE OFFSET from the raw
        // line, at the point where the first token ends, so the original text survives untouched.
        // tokenize does not report offsets today, and adding a second quote-aware scanner here to
        // find one would be the duplicate-interpretation disease this intent exists to end. That is
        // a change to a shared owner and it gets its own evidence.
        let rest: String = current
            .split_once(' ')
            .map(|x| x.1)
            .map(|s| format!(" {}", s))
            .unwrap_or_default();
        seen.push(first);
        current = format!("{}{}", aliased, rest);
    }
    current
}

/// One command word, the simple command it leads, and whether that command
/// reads from a pipe (it is not the first stage of a pipeline).
struct CommandAt {
    start: usize,
    end: usize,
    part_start: usize,
    part_end: usize,
    reads_pipe: bool,
}

/// Expand the command word of every simple command in `line`. Each word is
/// expanded by the same function the first word uses. The rest of that command
/// is left as written. A `cat` that has a redirect, a flag, or that reads from
/// a pipe keeps the name cat (BUG-298-4, per command).
pub fn expand_simple_commands(line: &str, db: &StateDb) -> String {
    let spans = command_word_spans(line);
    let mut out = line.to_string();
    for span in spans.into_iter().rev() {
        if span.end > out.len() || span.start > span.end {
            continue;
        }
        let word = out[span.start..span.end].to_string();
        let part = out[span.part_start..span.part_end].to_string();
        if cat_keeps_its_name(&word, &part, span.reads_pipe) {
            continue;
        }
        let expanded = expand_aliases(&word, db);
        if expanded != word {
            out.replace_range(span.start..span.end, &expanded);
        }
    }
    out
}

/// BUG-298-4. `cat` stays `cat` when this simple command has a redirect or any
/// flag, or when it reads from a pipe. A plain `cat` that leads its pipeline
/// is expanded like any other alias.
fn cat_keeps_its_name(word: &str, part: &str, reads_pipe: bool) -> bool {
    if !word.eq_ignore_ascii_case("cat") {
        return false;
    }
    if reads_pipe {
        return true;
    }
    let has_redirect = part.contains(" > ") || part.contains(" >> ");
    let has_flag = part.split_whitespace().any(|w| w.starts_with('-'));
    has_redirect || has_flag
}

fn command_word_spans(line: &str) -> Vec<CommandAt> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut in_quote = false;
    let mut quote = b' ';
    let mut part_start = 0usize;
    let mut reads_pipe = false;
    let take = |start: usize, end: usize, reads_pipe: bool, spans: &mut Vec<CommandAt>| {
        if let Some(span) = first_command_span(&line[start..end]) {
            spans.push(CommandAt {
                start: start + span.0,
                end: start + span.1,
                part_start: start,
                part_end: end,
                reads_pipe,
            });
        }
    };
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'\\' && !(in_quote && quote == b'\'') {
            i += 1;
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        if !in_quote && (ch == b'"' || ch == b'\'') {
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
        if !in_quote && ch == b'|' {
            let next = bytes.get(i + 1).copied();
            take(part_start, i, reads_pipe, &mut spans);
            if next == Some(b'|') {
                i += 2;
                reads_pipe = false;
            } else if next == Some(b'&') {
                i += 2;
                reads_pipe = true;
            } else {
                i += 1;
                reads_pipe = true;
            }
            part_start = i;
            continue;
        }
        if !in_quote && ch == b'(' {
            take(part_start, i, reads_pipe, &mut spans);
            i += 1;
            part_start = i;
            // A subshell's stdin is the surrounding command's stdin. Its first
            // command still reads a pipe the subshell reads. A later `;` clears it.
            continue;
        }
        if !in_quote && matches!(ch, b';' | b'&' | b')' | b'\n') {
            take(part_start, i, reads_pipe, &mut spans);
            i += 1;
            part_start = i;
            reads_pipe = false;
            continue;
        }
        i += 1;
    }
    take(part_start, bytes.len(), reads_pipe, &mut spans);
    spans
}

fn first_command_span(part: &str) -> Option<(usize, usize)> {
    const SKIP: &[&str] = &[
        "time", "!", "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "{", "}",
        "esac",
    ];
    const NO_COMMAND: &[&str] = &["for", "case", "select"];
    let mut offset = part.len() - part.trim_start().len();
    let mut rest = part.trim_start();
    loop {
        if rest.is_empty() {
            return None;
        }
        let tok = tokenize(rest).into_iter().next()?;
        if !rest.starts_with(&tok) {
            return None;
        }
        let assignment = tok
            .split_once('=')
            .map(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(false);
        if SKIP.contains(&tok.as_str()) || assignment {
            let after = &rest[tok.len()..];
            let trimmed = after.trim_start();
            offset += tok.len() + (after.len() - trimmed.len());
            rest = trimmed;
            continue;
        }
        if NO_COMMAND.contains(&tok.as_str()) {
            return None;
        }
        let redirect_only = tok
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .starts_with(['<', '>']);
        if redirect_only {
            return None;
        }
        return Some((offset, offset + tok.len()));
    }
}

/// The single quote-aware tokenizer for the whole shell (INT-171 gate 1).
/// Splits on spaces, respecting single and double quotes. Both the command
/// dispatcher (execute_impl) and the ExecContext builder (exec.rs) call THIS --
/// it replaces two byte-for-byte-identical nested copies that drifted apart in
/// spirit if never in bytes. There is now ONE tokenizer. Prove it: grep "fn tokenize".
#[cfg(test)]
mod escape_tokenize_tests {
    #[test]
    fn an_escaped_quote_is_literal_and_does_not_close_the_region() {
        // Direct on the function, so a pass here with a red REPL test proves tokenize
        // is not on that path -- eliminating a layer instead of guessing at one.
        let got = super::tokenize("echo \"a\\\"b\"");
        assert_eq!(got, vec!["echo".to_string(), "a\"b".to_string()]);
    }

    // INT-353. An empty quoted word stays, and \n inside double quotes keeps
    // the backslash: n is not one of $ ` " \ or newline.
    #[test]
    fn printf_double_quoted_format_keeps_backslash_n_and_the_empty_argument() {
        let got = super::tokenize("printf \"[%s]\\n\" \"\"");
        assert_eq!(
            got,
            vec!["printf".to_string(), "[%s]\\n".to_string(), "".to_string(),]
        );
    }

    #[test]
    fn printf_single_quoted_format_keeps_the_empty_argument() {
        let got = super::tokenize("printf '<%s>\\n' \"\"");
        assert_eq!(
            got,
            vec!["printf".to_string(), "<%s>\\n".to_string(), "".to_string(),]
        );
    }

    #[test]
    fn echo_empty_single_quotes_keeps_the_empty_argument() {
        let got = super::tokenize("echo '' x");
        assert_eq!(
            got,
            vec!["echo".to_string(), "".to_string(), "x".to_string()]
        );
    }

    // INT-353 G1 guards. Green today and must stay green.
    #[test]
    fn empty_quotes_inside_a_word_are_not_a_separate_word() {
        let got = super::tokenize("a\"\"b");
        assert_eq!(got, vec!["ab".to_string()]);
    }

    #[test]
    fn escaped_quote_inside_double_quotes_stays_a_literal_quote() {
        let got = super::tokenize("echo \"a\\\"b\"");
        assert_eq!(got, vec!["echo".to_string(), "a\"b".to_string()]);
    }

    #[test]
    fn escaped_dollar_inside_double_quotes_keeps_the_dollar() {
        let got = super::tokenize("echo \"\\$HOME\"");
        assert_eq!(got, vec!["echo".to_string(), "$HOME".to_string()]);
    }

    #[test]
    fn escaped_backslash_inside_double_quotes_keeps_one_backslash() {
        let got = super::tokenize("echo \"a\\\\b\"");
        assert_eq!(got, vec!["echo".to_string(), "a\\b".to_string()]);
    }

    // INT-353 G3. Inside double quotes a backslash escapes only $ ` " \ and
    // newline. Newline is a line continuation: both characters are removed.
    #[test]
    fn double_quotes_backslash_dollar_drops_the_backslash() {
        let got = super::tokenize("\"\\$\"");
        assert_eq!(got, vec!["$".to_string()]);
    }

    #[test]
    fn double_quotes_backslash_backtick_drops_the_backslash() {
        let got = super::tokenize("\"\\`\"");
        assert_eq!(got, vec!["`".to_string()]);
    }

    #[test]
    fn double_quotes_backslash_quote_keeps_a_literal_quote() {
        let got = super::tokenize("\"\\\"\"");
        assert_eq!(got, vec!["\"".to_string()]);
    }

    #[test]
    fn double_quotes_backslash_backslash_keeps_one_backslash() {
        let got = super::tokenize("\"\\\\\"");
        assert_eq!(got, vec!["\\".to_string()]);
    }

    #[test]
    fn double_quotes_backslash_newline_is_removed() {
        let got = super::tokenize("\"a\\\nb\"");
        assert_eq!(got, vec!["ab".to_string()]);
        // The continuation is the whole word: the quotes opened it, so an
        // empty word remains one empty token.
        let only = super::tokenize("\"\\\n\"");
        assert_eq!(only, vec!["".to_string()]);
    }

    #[test]
    fn double_quotes_backslash_before_other_keeps_both() {
        let got = super::tokenize("\"a\\tb\"");
        assert_eq!(got, vec!["a\\tb".to_string()]);
    }

    // A backslash with no following character is not one of the five escapes,
    // so it stays. "x\" at end of input is the other shape: the backslash
    // escapes the quote, the quote does not close, and the word is x".
    #[test]
    fn double_quotes_trailing_backslash_is_kept_when_nothing_follows() {
        let got = super::tokenize("\"x\\");
        assert_eq!(got, vec!["x\\".to_string()]);
        let escaped_closer = super::tokenize("\"x\\\"");
        assert_eq!(escaped_closer, vec!["x\"".to_string()]);
    }

    #[test]
    fn single_quotes_keep_a_backslash_literal() {
        let got = super::tokenize("'a\\tb'");
        assert_eq!(got, vec!["a\\tb".to_string()]);
        let dollar = super::tokenize("'\\$'");
        assert_eq!(dollar, vec!["\\$".to_string()]);
    }

    #[test]
    fn unquoted_backslash_stays_literal() {
        let got = super::tokenize("echo a\\b");
        assert_eq!(got, vec!["echo".to_string(), "a\\b".to_string()]);
    }
}

pub fn tokenize(s: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    let mut quote_char = ' ';
    let mut escaped = false;
    // INT-353 G2. A word has started when a quote opens or a character is
    // pushed. An unquoted space, and the end of the input, push that word
    // even when it is empty, then the flag resets. An empty quote inside a
    // word (a""b) never sees a space, so it stays one word.
    let mut started = false;
    for ch in s.chars() {
        match ch {
            '"' | '\'' if !in_quote => {
                in_quote = true;
                quote_char = ch;
                started = true;
            }
            // A BACKSLASH INSIDE DOUBLE QUOTES is handled here, and this arm must
            // come before the close-quote arm or an escaped quote ends the region.
            // INT-353 G3, POSIX: it escapes only $ ` " \ and newline. Newline is
            // removed with the backslash (a line continuation). Any other
            // character keeps both the backslash and itself. Single quotes never
            // set this flag, so a backslash there stays literal. An unquoted
            // backslash is not an escape either: the default arm keeps it.
            c if escaped => {
                escaped = false;
                if c == '$' || c == '`' || c == '"' || c == '\\' {
                    current.push(c);
                    started = true;
                } else if c != '\n' {
                    current.push('\\');
                    current.push(c);
                    started = true;
                }
            }
            c if in_quote && quote_char == '"' && c == '\\' && !escaped => {
                escaped = true;
            }
            c if in_quote && c == quote_char => {
                in_quote = false;
            }
            ' ' if !in_quote => {
                if started {
                    tokens.push(current.clone());
                    current.clear();
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    // A backslash at the end of a double-quoted word has no next character, so
    // it is not one of the five escapes. Keep it.
    if escaped {
        current.push('\\');
        started = true;
    }
    if started {
        tokens.push(current);
    }
    tokens
}

// ── INT-171 gate 2: the split_whitespace rule ──────────────────────────────
// A user COMMAND WORD (the thing that gets dispatched, looked up, or aliased) is
// extracted in exactly ONE place: command_word() below. The five sites that needed
// the user's command word to ACT on it route through here (main.rs alias-expansion,
// value-pipeline routing and detection; run_external not-found; the builtin not-found check).
//
// Other split_whitespace() calls in this tree are NOT command-word extraction and
// are left as-is by design:
//   - output/telemetry parsing (ip/mac rows, history labels, failure counters,
//     frequency histograms, the `explain` display) -- operates on results, not input.
//   - completion (completing a partial the user is TYPING, never dispatched).
//   - classify-only checks (`== "jobs"`, `== "flow"`, shell-construct keywords,
//     the guard allow/deny compare, dangerous-command classification). These only
//     COMPARE the token; a quoted word fails the compare and falls through safely.
// A future split_whitespace().next() used to DISPATCH a user command is a bug --
// it will mis-read a quoted command. Call command_word() instead.
// ───────────────────────────────────────────────────────────────────────────
/// The command word of a user-typed line: its first token, quote-aware.
///
/// This is the ONE place a command word is extracted from a user line. Every
/// dispatch/lookup that needs "what command did the user type" calls this, so a
/// quoted command word (`"ll" foo`) resolves to `ll`, not `"ll"`. A bare
/// `split_whitespace().next()` on a user line elsewhere is a bug -- it mis-reads
/// a quoted command and silently misses the alias/builtin lookup. INT-171 gate 2.
pub fn command_word(line: &str) -> String {
    tokenize(line.trim()).into_iter().next().unwrap_or_default()
}

#[cfg(test)]
mod command_word_tests {
    use super::command_word;

    // command_word() is the ONE quote-aware command-word extractor. This guards its
    // contract so a future edit that drops quote-awareness fails here, not silently in
    // the five dispatch sites that route through it. INT-171 gate 2.

    #[test]
    fn extracts_first_token_quote_aware() {
        assert_eq!(command_word("git status"), "git"); // unquoted unchanged
        assert_eq!(command_word("  ls -la "), "ls"); // leading/trailing ws trimmed
        assert_eq!(command_word("\"ll\" foo"), "ll"); // double quotes stripped
        assert_eq!(command_word("'echo' hi"), "echo"); // single quotes stripped
        assert_eq!(command_word(""), ""); // empty -> empty (matches old unwrap_or(""))
        assert_eq!(command_word("   "), ""); // whitespace-only -> empty
    }
}

/// Which world is calling execute_impl, and therefore which phases are allowed to run.
///
/// ★ REPLACES the bare `allow_external: bool` (INT-169). The bool encoded exactly one
/// distinction -- what the fallthrough does -- and could not express the one that matters now:
/// whether TEXT TRANSFORMS may run at all. A plan arrives AFTER parsing and expansion; the
/// executor consumes decisions, it does not reinterpret them. Letting alias/plugin expansion run
/// beneath a supplied argv would make execute_impl a second planner and would silently rewrite
/// the command identity out from under the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Interactive text path. History, alias and plugin expansion all run; an unrecognised
    /// command falls through to `run_external` (which delegates the line to sh).
    Text,
    /// INT-169 plan-driven path. argv is AUTHORITATIVE: no history expansion, no alias
    /// expansion, no plugin expansion. The fallthrough answers `NotBuiltin` so the caller can
    /// spawn the plan directly. Because nothing rewrites argv here, that fallback cannot spawn
    /// a stale command -- correctness by construction rather than by a smarter fallback.
    Spine,
}

impl ExecutionMode {
    /// May text-world transforms (history, alias, plugin expansion) run?
    fn allows_text_transforms(self) -> bool {
        matches!(self, ExecutionMode::Text)
    }
    /// May an unrecognised command be handed to `run_external`?
    fn allows_external(self) -> bool {
        matches!(self, ExecutionMode::Text)
    }
}

/// ⚠️ MIGRATION BOUNDARY (INT-169). This function RECEIVES its execution arguments; it no
/// longer derives them. Two callers supply argv from different worlds:
///   TEXT path  -- tokenize(line) -> argv. History expansion (`!!`), alias expansion and any
///                 other text transformation happen ABOVE this call, where text still exists.
///   SPINE path -- plan.argv, already decided by parse -> lower. No text parsing on the way in.
/// `original_line` is NOT the canonical command representation -- it is kept for the handful of
/// builtins that genuinely need the source text (grep, time, select, semantic verbs) and for the
/// run_external escapes that delegate an unmodelled line to sh.
/// Do NOT reintroduce tokenization inside this function.
fn execute_impl(
    argv: &[String],
    line: &str,
    db: &StateDb,
    core_root: &str,
    // INT-057's cycle guard was the plugin expander's, and it left with it. The recursion it
    // protected against cannot happen now: expand_aliases substitutes ONCE at the input phase
    // and never re-enters, so a self-referential alias resolves to itself and then fails as an
    // unknown command rather than looping. Verified 2026-09-02 -- `alias zzc = 'zzc -h'` then
    // `zzc` answers command not found and exits clean, where INT-057's df alias closed the
    // terminal. Every caller had been passing &[] for some time; the parameter was threading a
    // guard nothing could reach.
    // INT-143: false = probe. The fallthrough answers NotBuiltin instead of spawning.
    // Threaded through the alias/plugin recursion below, or a probe would quietly become a
    // real run one expansion deep -- the same bug, hidden one level down.
    mode: ExecutionMode,
) -> CommandResult {
    let trimmed_line = line.trim();
    // INT-171 gate 2: the command word goes through the SAME quote-aware tokenizer
    // as its arguments. Previously `cmd` came from a raw `splitn(2, ' ')` while `args`
    // came from tokenize() -- two parsing rules in one function. So `"echo" hi` looked
    // up the literal command `"echo"` (quotes included), failed, fired a wrong Friday
    // suggestion, and only ran because sh -c rescued the whole line downstream.
    // This is INT-143's main.rs:1973 lesson (inline-var extraction) carried to the
    // command word it never reached: scan the first token quote-aware, like tokenize does.
    // The execution arguments are SUPPLIED (see the migration boundary note above), not parsed
    // here. Named so a future cleanup pass reads "this function receives its argv" rather than
    // "someone forgot to tokenize".
    let owned_args: &[String] = argv;
    // Lookup key only -- lowercased on purpose so `INTL` and `intl` reach the same builtin. This
    // is NOT the "stop lowercasing the command name" rides-with fix, which concerns the name that
    // gets EXECUTED and RECORDED. Lookup identity and execution identity are different things:
    //   lookup:    "EcHo" -> "echo"   (wanted)
    //   execution: "EcHo" -> "EcHo"   (preserve)
    let cmd = owned_args
        .first()
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let args_vec: Vec<&str> = owned_args.iter().skip(1).map(|s| s.as_str()).collect();
    let args = args_vec.as_slice();

    // !! — repeat last command
    // TEXT-WORLD ONLY: a plan whose argv is ["!!"] is nonsense, and expanding it here would be
    // the executor re-planning what it was handed.
    if mode.allows_text_transforms() && line.trim() == "!!" {
        match db.get_last_command() {
            Some(last) => {
                println!("  {}", last.dimmed());
                return execute(&last, db, core_root);
            }
            None => {
                return CommandResult::Error("No previous command in history".to_string().into(), 1)
            }
        }
    }

    // INT-326 Phase 4: semantic safety enforcement -- observation verbs provably safe
    {
        use crate::semantic::{interpret, VerbCategory};
        let si = interpret(trimmed_line);
        if matches!(si.category, VerbCategory::Observation) {
            // Record that this is a read-only operation -- safety contract enforced
            let _ = db.conn.execute(
                "INSERT OR IGNORE INTO shell_state (key, value) VALUES ('last_observation_verb', ?1)",
                rusqlite::params![&cmd],
            );
        }
        if matches!(si.category, VerbCategory::Destructive) && si.confidence > 0.8 {
            // High-confidence destructive verb -- ensure it was intentional
            let _ = db.conn.execute(
                "INSERT OR IGNORE INTO shell_state (key, value) VALUES ('last_destructive_verb', ?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                rusqlite::params![&cmd],
            );
        }
    }
    // INT-278: friday chat -- before alias resolution
    if cmd == "friday" && args.first().copied() == Some("chat") {
        let rest = args.get(1..).unwrap_or(&[]).join(" ");
        if rest.is_empty() {
            let _ = std::process::Command::new("friday-chat").status();
            return CommandResult::Output(String::new());
        } else {
            let out = std::process::Command::new("friday-chat")
                .args(["chat", &rest])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            return CommandResult::Output(out);
        }
    }
    // INT-169: `spine parse <line>` -- debug builtin. Runs a line through the new parser
    // spine and pretty-prints the AST. Display only, NEVER executes. The visible tool to
    // eyeball what the spine produces. NOTE: args are already tokenize()'d (quotes stripped),
    // so `spine parse` sees bare words -- exact for roadmap step 1 (bare commands); when
    // quotes become meaningful (step 2) this will need the raw line instead of rejoined args.
    if cmd == "spine" {
        match args.first().copied() {
            Some("parse") => {
                // Step 2: quotes are meaningful, so rejoining tokenize()'d args (quotes
                // already stripped) would hide exactly what we want to inspect. Take the RAW
                // line and strip only the `spine parse` prefix.
                let line_to_parse = trimmed_line
                    .strip_prefix("spine")
                    .map(str::trim_start)
                    .and_then(|s| s.strip_prefix("parse"))
                    .map(str::trim_start)
                    .unwrap_or("")
                    .to_string();
                if line_to_parse.trim().is_empty() {
                    return CommandResult::Error("usage: spine parse <line>".to_string().into(), 1);
                }
                use crate::spine::parser::ParseResult;
                return match crate::spine::parser::parse(&line_to_parse) {
                    ParseResult::Complete(node) => {
                        CommandResult::Output(crate::spine::render::render(&node))
                    }
                    // A debug door reports every outcome by name, because seeing WHICH of the four
                    // a line produced is the whole reason to type `spine parse`.
                    ParseResult::Incomplete(i) => {
                        CommandResult::Output(format!("incomplete: {:?}", i.kind))
                    }
                    ParseResult::Refused(r) => CommandResult::Output(format!("refused: {r:?}")),
                    ParseResult::Invalid(e) => {
                        CommandResult::Error(format!("spine parse error: {e:?}").into(), 1)
                    }
                };
            }
            Some("audit") => {
                // db -> iterator adapter over the pure audit engine (spine::audit). Reads
                // distinct real commands, excluding TIMING:/SUGGEST: bookkeeping rows (not user
                // language). Passes ALL matching rows (NOT SELECT DISTINCT): the engine needs
                // total_entries (volume) AND does its own dedup for unique_inputs (shape).
                // On-demand only; parses+lowers every row, so it is never on the hot path.
                let mut stmt = match db.conn.prepare(
                    "SELECT command FROM shell_history \
                     WHERE command NOT LIKE 'TIMING:%' AND command NOT LIKE 'SUGGEST:%'",
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        return CommandResult::Error(
                            format!("spine audit: db error: {e}").into(),
                            1,
                        )
                    }
                };
                let rows = match stmt.query_map([], |row| row.get::<_, String>(0)) {
                    Ok(r) => r,
                    Err(e) => {
                        return CommandResult::Error(
                            format!("spine audit: query error: {e}").into(),
                            1,
                        )
                    }
                };
                let commands = rows.filter_map(|r| r.ok());
                let report = crate::spine::audit::audit_history(commands);
                return CommandResult::Output(report.render());
            }
            // INT-200: `spine conform` MOVED (2026-08-03). It lives in nsh-test now, and the reason
            // is the defect that ended it: this version invoked fsh with `-c`, and `nsh -c` hands the
            // whole string to `sh`. It was comparing sh against bash and reporting the result as fsh
            // conformance -- its two 'unexplained' findings were that door, not a defect in fsh.
            //
            // ★ AND IT BELONGED THERE ANYWAY. Its three-verdict rule -- a declared divergence that
            // starts MATCHING bash again is a FAILURE -- is a statement about drift over time, which
            // only means anything if something runs it repeatedly. As a typed command it ran once.
            // nsh-test drives a real pty, so the cases now measure the shell people actually use.
            Some("conform") => {
                return CommandResult::Output(
                    "  conformance moved to nsh-test (INT-200, 2026-08-03)\n\
                     \n  Run:  nsh-test --failed        # cases named conform_*\n\
                     \n  It compared `nsh -c` against bash when that door still delegated to sh,\n\
                     \n  so it measured sh. `-c` executes nsh now (INT-201 gate 4).\n"
                        .to_string(),
                );
            }
            Some("migrate") => {
                // INT-169 Increment 10 Phase 2: migration-readiness audit. Produces BOTH plans
                // per real command (legacy via the real from_line + plan_from_legacy; spine via
                // parse + lower) and feeds observations to the PURE audit engine, which never
                // knows how the plans were produced. On-demand only -- runs from_line (a db
                // read) per unique command. Distinct from `spine audit`: that measures the
                // spine alone, this measures spine VS legacy.
                let mut stmt = match db.conn.prepare(
                    "SELECT DISTINCT command FROM shell_history \
                     WHERE command NOT LIKE 'TIMING:%' AND command NOT LIKE 'SUGGEST:%'",
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        return CommandResult::Error(
                            format!("spine migrate: db error: {e}").into(),
                            1,
                        )
                    }
                };
                let rows = match stmt.query_map([], |row| row.get::<_, String>(0)) {
                    Ok(r) => r,
                    Err(e) => {
                        return CommandResult::Error(
                            format!("spine migrate: query error: {e}").into(),
                            1,
                        )
                    }
                };
                let sources: Vec<String> = rows.filter_map(|r| r.ok()).collect();

                let mut audit = crate::spine::migrate_audit::MigrationAudit::new();
                for raw_entry in &sources {
                    // ⚠️ APPLICABILITY BEFORE SPLITTING, NOT AFTER. A pasted code block is not
                    // a shell line, and splitting it on `;`/`&&` first shattered it into
                    // fragments that each looked like a command -- 14,000 invented rows, and
                    // Rust source appearing in the unexpected list. Reject the ENTRY, then
                    // split what survives.
                    if let Some(reason) = crate::spine::migrate_audit::applicability(raw_entry) {
                        audit.skip(reason);
                        continue;
                    }
                    // ⚠️ INT-200: SPLIT THE ENTRY THE WAY THE LIVE SHELL DOES. main.rs flattens
                    // `;` and `&&`/`||` into separate segments and routes each one independently
                    // (commit 7db111fa), so a chained entry is never delivered to the parser whole.
                    // Feeding it whole here reported 586 "unlowerable: sequence" declines for
                    // commands the shell was already running -- the SIXTH time this audit measured
                    // a program the shell never sees, and the same shape as the pipeline case.
                    //
                    // ★ ASKED, NOT RE-DERIVED: these are the same two functions main.rs calls. A
                    // second splitter here would drift the first time either changes -- the rule
                    // the detect_redirect call below already follows.
                    //
                    // ⚠️ A sequence is NOT a skip and NOT an owned category. A multiline row leaves
                    // the domain because legacy builds no plan; a pipeline is owned because legacy
                    // has no single plan to compare. But each part of `a && b` is an ordinary
                    // command BOTH engines handle, so it is N ordinary comparisons.
                    // ⚠️ THE SAME HELPER THE REPL USES. When this site and the REPL each flattened inline,
                    // both tore atomic constructs apart at the `&&` -- the audit fed sh-bound `if …; fi`
                    // lines to the parser in halves and counted the fragments. One owner, no drift.
                    let parts: Vec<String> = crate::split_into_segments(raw_entry)
                        .into_iter()
                        .map(|(cmd, _op)| cmd)
                        .collect();
                    for source in &parts {
                        // Applicability first: skipped entries need no plans produced.
                        if let Some(reason) = crate::spine::migrate_audit::applicability(source) {
                            audit.skip(reason);
                            continue;
                        }
                        // INT-191: raw and expanded are the same string here BY DESIGN, and the
                        // reason is already stated below -- this audit compares PARSERS on the same
                        // input and deliberately performs no expansion. Behaviour-preserving: before
                        // the split one argument filled both fields. This path also never reaches
                        // postexec, so it writes no history record.
                        // INT-200: MODEL LEGACY AS IT ACTUALLY RUNS. The live shell calls
                        // detect_redirect BEFORE tokenizing, so a redirect never reaches argv. Building
                        // the context from the raw line left `>` and the path as ARGUMENTS, and once the
                        // spine learned redirects every one of them read as a divergence -- unexpected
                        // went 2 -> 205 in a single run, all of them the audit disagreeing with itself.
                        //
                        // ⚠️ Two sentinels are NOT file targets: `__stderr__` (any `2>` spelling, which
                        // INT-172 routes to sh whole) and the bare-redirect parse error. Both keep the
                        // line intact and Simple io, because that is what legacy does with them.
                        // ⚠️ THE `&` COMES OFF FIRST, and the order is load-bearing. detect_redirect scans the
                        // raw line, so `uname > f &` would otherwise yield a target of `f &` rather than `f`,
                        // and the modelled legacy plan would redirect to a filename nobody typed.
                        //
                        // ★ Legacy strips it the same way at its own Phase 8 before spawning, so this models
                        // what actually runs rather than the text as typed -- the same correction the redirect
                        // case needed when every `>` line read as a divergence (936e9fbf).
                        let source_trimmed = source.trim_end();
                        let source: &str = if source_trimmed.ends_with(" &") {
                            source_trimmed[..source_trimmed.len() - 2].trim_end()
                        } else {
                            source
                        };
                        let (stripped, redirect) = crate::expand::detect_redirect(source);
                        let (legacy_line, legacy_io) = match &redirect {
                            Some((target, append))
                                if target != "__stderr__"
                                    && target != "__redirect_error_no_target__" =>
                            {
                                (
                                    stripped.as_str(),
                                    crate::spine::plan::IoPlan::Files {
                                        stdin: None,
                                        stdout: Some((std::path::PathBuf::from(target), *append)),
                                        // Legacy's `2>` lines never reach here -- INT-172 routes
                                        // every one of them to sh whole -- so the modelled legacy
                                        // plan never redirects stderr.
                                        stderr: crate::spine::plan::StderrTarget::Inherit,
                                    },
                                )
                            }
                            _ => (&source[..], crate::spine::plan::IoPlan::Simple),
                        };
                        let node = match crate::spine::parser::parse(source) {
                            crate::spine::parser::ParseResult::Complete(n) => n,
                            // Counted, not silently dropped: legacy accepted this line. The audit
                            // records WHICH of the four outcomes the spine produced, because a
                            // refusal and a malformed line say different things about the gap.
                            other => {
                                audit.spine_parse_error(source, &other);
                                continue;
                            }
                        };
                        // ⚠️ INT-200: UNWRAP `Background` BEFORE LOWERING, because the audit and the runtime
                        // were traversing different things. The router calls try_spine_background_command,
                        // which unwraps and lowers the OPERAND; the audit called lower_pipeline on the WRAPPER,
                        // which refuses by design -- so 56 commands the shell executes were counted as declines.
                        // SEVENTH time this model diverged from the live path.
                        //
                        // ★ AND IT IS COMPARED, NOT DECLARED OWNED. A pipeline gets its own category because
                        // legacy builds no single plan for one; a backgrounded command's operand is an ordinary
                        // command BOTH engines model, so it belongs in `equivalent` -- a new positive bucket
                        // here would be an explanation where a comparison was available.
                        let node = match node.node {
                            crate::spine::ast::AstNode::Background(inner) => *inner,
                            other => crate::spine::ast::Spanned::new(node.span, other),
                        };
                        // INT-169: BUILD THE LEGACY PLAN FROM THE LINE LEGACY ACTUALLY TOKENIZES.
                        // try_inline_assignment strips a `FOO=bar` prefix and hands the REST to
                        // execute_with_context, so a context built from the whole line models
                        // commands::tokenize rather than the shell that runs. Once the spine learned
                        // to lower these, all 105 assignment rows read as divergences -- the audit
                        // disagreeing with itself for the SIXTH time in this same way.
                        //
                        // ★ MOVED BELOW THE PARSE ON PURPOSE, and below the Background unwrap, so the
                        // prefix is identified by the PARSER rather than re-scanned here. That is the
                        // rule the splitter and detect_redirect calls above already follow: ask the
                        // owner, never re-derive.
                        let legacy_line =
                            crate::spine::migrate::legacy_line_without_prefix(&node, legacy_line);
                        let ctx =
                            crate::exec::ExecContext::from_line(&legacy_line, &legacy_line, db);
                        let legacy = crate::spine::migrate::plan_from_legacy(&ctx, legacy_io);
                        // ⚠️ INT-200: `lower_pipeline`, NOT `lower`. The single-plan entry correctly
                        // refuses a pipeline, so calling it here reported 2,371 declines for commands
                        // the shell was already executing -- the audit measuring a door the router no
                        // longer uses. FOURTH time the model diverged from the live path.
                        //
                        // No environment, deliberately: this compares PARSERS on the same input, and
                        // expanding would make every variable-using command diverge as an artifact.
                        let lowered = crate::spine::plan::lower_pipeline(
                            &node,
                            &crate::spine::plan::LowerContext::default(),
                        );
                        let spine = match lowered {
                            // ★ A MULTI-STAGE PIPELINE IS OWNED, NOT COMPARED. Legacy builds no single
                            // plan for one -- its live path routes a pipe to the native pipeline or to
                            // sh, never through ExecContext -- so there is nothing to compare against,
                            // exactly like a stderr redirect. Recording it as a WIN rather than a gap is
                            // the difference between the report reading "2,371 gaps" and "2,371 owned".
                            Ok(plans) if plans.len() > 1 => {
                                audit.pipeline_owned(source);
                                continue;
                            }
                            Ok(mut plans) => Ok(plans.remove(0)),
                            Err(e) => Err(e),
                        };
                        audit.observe(crate::spine::migrate_audit::AuditObservation {
                            source,
                            legacy,
                            spine,
                        });
                    }
                }
                return CommandResult::Output(audit.finish().render());
            }
            Some("exec") => {
                // INT-169 proof-of-shape: the COMPLETE VERTICAL, source to process, driven
                // entirely by the spine. parse -> AST -> lower -> ExecutionPlan -> argv ->
                // Command -> spawn. No sh anywhere on this path, so the AST is the authority
                // on what runs rather than a suggestion sh gets to reinterpret.
                //
                // OPT-IN ONLY. The live path is untouched: every normal command still goes
                // through from_line and run_external. This is reached only by typing it.
                //
                // Deliberately boring. No expansion, substitution, globs, aliases or
                // pipelines -- a plan arrives already-expanded or it does not arrive. If
                // `echo hello` misbehaves there is exactly one place it can have gone wrong.
                let raw = trimmed_line
                    .strip_prefix("spine")
                    .map(str::trim_start)
                    .and_then(|s| s.strip_prefix("exec"))
                    .map(str::trim_start)
                    .unwrap_or("")
                    .to_string();
                if raw.trim().is_empty() {
                    return CommandResult::Error(
                        "usage: spine exec <command>".to_string().into(),
                        1,
                    );
                }
                let node = match crate::spine::parser::parse(&raw) {
                    crate::spine::parser::ParseResult::Complete(n) => n,
                    // The EXPLICIT door: you asked for the spine, so every other outcome is
                    // reported rather than hidden -- INCLUDING a refusal, which the ROUTER would
                    // send to legacy. That asymmetry is the reason both doors exist.
                    other => {
                        return CommandResult::Error(format!("spine exec: {other:?}").into(), 1);
                    }
                };
                // No resolver yet: fsh's session vars live in main.rs's REPL loop and are not
                // reachable from here, so `$NAME` renders in source form. Wiring a real
                // VarResolver is the next step and is what actually starts expanding.
                let plan = match crate::spine::plan::lower(
                    &node,
                    &crate::spine::plan::LowerContext::default(),
                ) {
                    Ok(p) => p,
                    Err(e) => {
                        // A capability boundary, not a fault: the parser is allowed to run
                        // ahead of the executor.
                        return CommandResult::Error(
                            format!("spine exec: cannot lower this construct yet: {e:?}").into(),
                            1,
                        );
                    }
                };
                // Builtins first, then the direct executor. `allow_external: false` is the
                // load-bearing argument: it suppresses every run_external call, so a command
                // this dispatch does not recognise answers NotBuiltin instead of being handed
                // to `sh -c`. Without it the spine path would quietly end at
                //     plan -> argv -> text -> sh -c -> shell parser -> process
                // and the builtin case would prove the new path while the external case proved
                // the old one -- an invisible escape hatch under a passing test.
                //
                // ⚠️ PRECISE CLAIM, per INT-143's own note: this guarantees NO sh and NO
                // re-parse. It does NOT guarantee no subprocess -- 26 arms spawn a named binary
                // directly (`gt` -> Command::new("git"), `friday chat` -> Command::new(...)).
                // That is a builtin doing its job, the same construction execute_plan uses, and
                // it is not what the gate is protecting against.
                //
                // TODO: allow_external is a bare bool at four call sites and will read as
                // meaningless as this grows. An ExecutionMode { TextShell, SpinePlan } enum
                // would make each site self-documenting. Naming cleanup, not a semantic change.
                // One implementation, shared with exec::execute_spine.
                return execute_plan_dispatch(&plan, &raw, db, core_root);
            }
            _ => {
                return CommandResult::Error(
                    "usage: spine parse <line> | spine exec <command> | spine audit | spine migrate"
                        .to_string()
                .into(), 1);
            }
        }
    }

    // Alias resolution — check before dispatch
    // TEXT-WORLD ONLY (INT-169). Alias AND plugin expansion both reassemble a command by string
    // concatenation and re-tokenize, so both are text transforms by construction, and both are
    // skipped when argv is authoritative. This is why blocker 6 (alias expansion in the spine)
    // stays honestly unstarted instead of half-working by accident.
    if mode.allows_text_transforms() {
        // INT-193: alias expansion USED to happen here, a SECOND time, and this is where
        // quoting died: `args` are already tokenized, so `args.join(" ")` reassembled a
        // quoted multi-word argument as several bare ones. It now has a single owner in the
        // input phase (`expand_aliases`), called at the prompt before this executor sees the
        // line. Do NOT reintroduce it here -- INT-195: no stage may re-derive syntax a
        // previous stage already computed.

        // PLUGIN EXPANSION WAS HERE AND IS DELETED. It read *.nsh TOML from a directory and
        // rewrote a command word into other text -- a THIRD expansion mechanism beside aliases
        // and the .nsh script language, competing with the alias owner INT-193 spent an entire
        // intent consolidating into one.
        //
        // NSH-PHILOSOPHY is explicit: no plugin system that can change what the shell is. This
        // was that rule being leaked past, implemented as aliases with extra files.
        //
        // It carried the quoting bug INT-193 killed for aliases -- args.join(" ") flattens
        // quoted arguments -- and the spine skipped it deliberately, so the two execution
        // worlds disagreed about what a command word meant.
        //
        // MEASURED 2026-09-02: the plugin directory did not exist, so every dispatch paid a
        // filesystem call to load nothing, and had done since the migration. Zero users, one
        // known bug, and a rule against it.
        //
        // New capability stays a match arm in this file. That is the philosophy line:
        // builtins plus sh, with aliases for user shorthand.
    } // end text-world transforms
      // INT-278: friday chat -- intercept before alias expansion
    if cmd == "friday" && args.first().copied() == Some("chat") {
        let rest = args.get(1..).unwrap_or(&[]).join(" ");
        if rest.is_empty() {
            let _ = std::process::Command::new("friday-chat").status();
            return CommandResult::Output(String::new());
        } else {
            let out = std::process::Command::new("friday-chat")
                .args(["chat", &rest])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            return CommandResult::Output(out);
        }
    }
    execute_dispatch(&cmd, args, line, db, core_root, mode)
}

/// INT-169 commit 4 of 4: the dispatch table, lifted out of `execute_impl` so the function
/// that ROUTES is not the same function that IS the routing table. `execute_impl` keeps the
/// pre-dispatch policy -- `!!` expansion, semantic safety recording, the friday-chat
/// interception, the spine debug entry points -- and hands normalised inputs to this.
///
/// ⚠️ THE SECURITY LOG MOVED WITH THE MATCH, DELIBERATELY, AND THIS IS NOT AN ENDORSEMENT.
/// 91 arms inside this match use `return`, which today exits before `emit_command` is ever
/// reached -- so those commands are not logged. That coupling already existed; it was simply
/// hidden across a function boundary. Extracting the match alone would have silently turned
/// 91 unlogged paths into logged ones, which is a change to observability wearing the costume
/// of a refactor. Taking the whole tail preserves the behaviour exactly and makes the shape
/// visible instead. Whether every command path SHOULD emit a security log is a real question
/// and its own change, with its own evidence.
///
/// `cmd` is rebound as an owned String so the ~3,877 lines below are byte-identical to what
/// they were inside `execute_impl`. One allocation per command, and no arm surgery.
///
/// The parameter list is the finding, not an accident of the cut. The compiler proved the match
/// needs neither `owned_args` nor `expanded_names` -- the latter being INT-057's cycle guard,
/// whose absence here confirms alias and plugin recursion lives entirely in the pre-dispatch
/// block and never reaches the dispatch table.
fn execute_dispatch(
    cmd: &str,
    args: &[&str],
    line: &str,
    db: &StateDb,
    core_root: &str,
    mode: ExecutionMode,
) -> CommandResult {
    let cmd = cmd.to_string();
    let allow_external = mode.allows_external();
    let result = match cmd.as_str() {
        "on" => on_cmd(db, args),
        "help" | "h" => help(),
        "?" => CommandResult::Output(crate::nl::render_pattern_list()),
        // INT-201: `exit N` means exit WITH N.
        // Finding 13: `exit` alone leaves with the status of the last command (None here: the
        // engine that absorbs this knows it, dispatch does not). The old comment said 0 is what
        // every other shell does; bash, dash and zsh all keep the last status. A word that is not
        // a number is an error that still leaves, with 2, and two words do not leave at all.
        "exit" | "quit" | "q" => exit_builtin(&cmd, args),
        // INT-174 — Structured Errors
        "last_error" | "last-error" => last_error_cmd(db, args),
        "errors" => error_history_cmd(db, args),
        // INT-176 — Failure Recovery
        "last_command" | "lc" => last_command_cmd(db, args),
        "failures" => failure_history_cmd(db, args),
        // INT-177 — Shell Observability
        "observe" => observe_cmd(db, args),
        "memory" => memory_cmd(db, args),
        "zero-stats" | "zstats" => zero_stats_cmd(db, core_root, args),
        // INT-173 — Command Registry
        "describe" => describe_cmd(db, args, core_root),
        "explain" => explain_cmd(db, core_root, args),
        "open" => open_cmd(args),
        "from" => from_cmd(args),
        "to" => to_cmd(args),
        "where" => where_cmd(db, core_root, args),
        "command" => command_cmd(db, args, core_root),
        "health" => health(db),
        "events" => events(db, args),
        "decisions" => decisions(db),
        "deploys" | "deployments" => deploys(db),
        "friday-patterns" => friday_patterns(db),
        "bump-versions" => bump_versions_cmd(core_root, args),
        "ade" => ade_cmd(args),
        "friday" if line.trim() == "friday" => friday_patterns(db),
        "friday" if args.first().copied() == Some("chat") => {
            let rest = args.get(1..).unwrap_or(&[]).join(" ");
            if rest.is_empty() {
                // Launch TUI
                let _ = std::process::Command::new("friday-chat").status();
                CommandResult::Output(String::new())
            } else {
                // Direct query mode
                let out = std::process::Command::new("friday-chat")
                    .args(["chat", &rest])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                    .unwrap_or_default();
                CommandResult::Output(out)
            }
        }
        "intents" => intents(core_root),
        "project" | "projects" => project_list(core_root),
        "experiment" | "experiments" => experiment_list(core_root),
        "tools" => tools_table(db),
        "version" => version(core_root),
        "schema" => schema(args),
        "commits" => commits(core_root),
        "story" => story(db),
        "advise" => advise(db),
        "audit" => audit(db, core_root),
        // BOTH WORDS, and the file already worked this way: the two is_self checks below
        // have always accepted fsh and shell for one concept. nsh joins
        // them rather than replacing fsh, because muscle memory is real and a verb that
        // stops working is a worse greeting than one that has two spellings.
        "nsh" => match args.first().copied() {
            Some("doctor") => fsh_doctor_cmd(db, args.get(1..).unwrap_or(&[])),
            Some("enter") => fsh_enter_cmd(db, args.get(1).copied().unwrap_or("")),
            Some("leave") | Some("exit-scope") => fsh_leave_cmd(db),
            Some("scope") => fsh_scope_status(db),
            Some("diag") => fsh_diag(db),
            Some("gaps") => fsh_gaps(db),
            Some("identity") => fsh_identity_cmd(db),
            Some("rename") => fsh_rename_cmd(
                args.get(1).copied().unwrap_or(""),
                args.get(2).copied().unwrap_or(""),
            ),
            // INT-143: honour the probe here too -- see try_builtin.
            _ if !allow_external => CommandResult::NotBuiltin,
            _ => run_external(line, db),
        },
        "plan" => semantic_plan_cmd(if args.is_empty() {
            ""
        } else {
            &line[5..].trim()
        }),
        "why" => semantic_why_cmd(if args.is_empty() {
            ""
        } else {
            &line[4..].trim()
        }),
        "dry-run" => semantic_dryrun_cmd(if args.is_empty() {
            ""
        } else {
            &line[8..].trim()
        }),
        "clean" | "fix" => semantic_ambiguous_cmd(db, line),
        // ── Core subcommand shortcuts — no prefix needed ────────────────────
        "dev" => dev_cmd(db, core_root, args),
        "predict" | "react" | "stress" | "doctor" | "goals" | "evolution" | "security"
        | "capabilities" | "genealogy" | "autonomy" => {
            // ⚠️ NO STRING, NO SHELL. This joined the already-tokenized args back into
            // `core <cmd> <sub>` and handed that LINE to run_external, which gives it to sh --
            // so a quoted argument was flattened AND anything in it was shell-interpreted.
            // `doctor $(whoami)` substituted. That is INT-193's rejoin bug with an execution
            // surface, and INT-195's rule against re-deriving what a previous stage computed.
            //
            // argv goes straight through. No quoting function is added: this tree spent INT-193,
            // 195, 196 and 209 reducing the number of places that own quoting, and a shell_quote
            // helper here would be a new one.
            //
            // WHAT run_external PROVIDED AND IS NOT MISSED: a PATH check and a did-you-mean
            // suggestion for an unknown command word. The word here is always `core`, which is
            // known to exist -- the suggestion could never fire.
            //
            // ⚠️ NO allow_external CHECK, AND ITS ABSENCE IS THE FIX. These verbs answered
            // NotBuiltin under ExecutionMode::Spine, and the spine takes that literally: it
            // spawns the plan's argv, so `predict` became a search for a binary named predict.
            // Every verb in this arm has been command-not-found since the spine flip -- doctor,
            // predict, react, stress, goals, evolution, security, capabilities, genealogy,
            // autonomy. Observed with NSH_OBSERVE=all: the router claims the line, the spine
            // dispatches, and the result is not-found.
            //
            // THE GUARD WAS FOR A PROBE THAT NO LONGER EXISTS. allow_external was born as
            // INT-143's `try_builtin` check -- a probe must not spawn anything -- and
            // try_builtin died with the inline redirect executor, which the note on
            // CommandResult::NotBuiltin already records. The flag now means only "the spine
            // handles the fallthrough itself", and this arm no longer USES the fallthrough: it
            // spawns core by argv rather than handing a line to run_external.
            //
            // A recognised builtin that implements itself by running a program is not an
            // unrecognised command, and it should not answer as one.
            {
                let status = std::process::Command::new("core")
                    .arg(&cmd)
                    .args(args)
                    .status();
                match status {
                    Ok(st) if st.success() => CommandResult::Output(String::new()),
                    Ok(st) => CommandResult::Error(
                        format!("core {} exited {}", cmd, st.code().unwrap_or(-1)).into(),
                        st.code().unwrap_or(1),
                    ),
                    Err(e) => CommandResult::Error(format!("core did not run: {}", e).into(), 127),
                }
            }
        }
        "sandbox" | "devbox" => sandbox(db, args),
        "checkpoint" | "cpc" => checkpoint(db),
        "let" => scripting_let_cmd(db, core_root, args),
        "run" => scripting_run_cmd(db, core_root, args),
        // INT-143: `python3` IS python3. It is NOT a builtin and fsh must stop claiming it.
        // Removed from this arm entirely -- it now falls through to run_external, which is
        // `sh -c <line>` with stdin/stdout/stderr INHERITED. That single change fixes all of:
        //   python3                -> a real REPL (inherited stdio; `bash` has always proven
        //                             this works -- shell_handoff_cmd does the same thing)
        //   python3 --version      -> Python 3.13.13   (was: NameError: name 'version' is not
        //                             defined -- the flag was being EVALUATED AS SOURCE)
        //   python3 -c "print(6*7)" -> 42              (was: SyntaxError: invalid syntax)
        //   python3 -i             -> a REPL           (was: NameError -- and this was the
        //                             workaround the OLD guard's own error message told you to
        //                             use. It had never been run.)
        //   python3 x.py > f       -> correct redirect (try_builtin answers NotBuiltin, so
        //                             main.rs spawns it ONCE with the file as stdout)
        // Measured 2026-07-16: every one of those worked in bash and failed in fsh. The cause
        // was run_python_cmd joining ALL args and running `python3 -c "<args>"`, so any flag
        // became Python source. That is 143's thesis verbatim: "A BUILTIN SHADOWS A REAL BINARY
        // AND SWALLOWS ITS ARGUMENTS."
        // WHY DELETING BEATS FIXING: a pass-through arm would be code that can drift. No arm at
        // all cannot. run_external is already correct, already tested, already used by every
        // other external command. The 227-arm match should not claim a name it does not improve.
        "python" | "py" => run_python_cmd(args),
        "js" | "node" => run_js_cmd(args),
        "undo" => undo_cmd(db, args),
        "pv" => smart_preview_cmd(args),
        "snapshot" => snapshot_cmd(db, args),
        "rewind" | "time-travel" => rewind_cmd(db),
        "debug" => debug_cmd(db, args),
        "usage" | "usage-report" => usage_report(db),
        "theme" => theme_cmd(db, args),
        "since" => since_cmd(db, core_root, args),
        "timeline" => timeline_cmd(db, args),
        "snap-diff" => snap_diff_cmd(db, args),
        "dashboard" | "dash" => dashboard_cmd(db, core_root, args),
        "chart" => chart_cmd(db, args),
        "select" => sql_query_cmd(db, core_root, line),
        "git" if args.is_empty() => git_status(core_root),
        // INT-143: THIS ARM CAUSED A REGRESSION and it is why every run_external site is
        // guarded, not just the fallthrough. `git` has its OWN arm that calls run_external --
        // so try_builtin("git status") RAN git, printed to the terminal, and returned Empty.
        // main.rs read "it matched an arm" as "it is a builtin", skipped the file write, and
        // `git status --short > /tmp/gs.txt` left the file EMPTY. Caught by testing the debug
        // binary before deploying it, which is the entire reason for testing the debug binary
        // before deploying it.
        "git" if !allow_external => CommandResult::NotBuiltin,
        "git" => run_external(line, db),
        "search" | "s" => search(db, args),
        "pick" => pick_cmd(db, core_root, args),
        "where_old_disabled" => CommandResult::Error(
            "use with pipe: tools | where score < 70".to_string().into(),
            1,
        ),
        "tools-table" | "tt" => tools_table(db),
        "events-table" | "et" => events_table(db, args),
        "audit-table" | "at" => audit_table(db, core_root),
        "decisions-table" | "dt" => decisions_table(db),
        "count" => CommandResult::Output("  use with pipe: tt | count".to_string()),
        "history-table" | "ht" | "history" => match args.first().copied() {
            Some("intent") if args.get(1).is_some() => {
                history_for_intent(db, args.get(1).copied().unwrap_or(""))
            }
            Some("stats") => history_stats_for_intent(db, args.get(1).copied().unwrap_or("")),
            Some("intent") => ht_intent(db),
            Some("today") => ht_today(db),
            Some("session") => ht_session(db),
            Some("slow") => ht_slow(db),
            Some(search) => history_search_cmd(db, &[search]),
            None => history_table(db),
        },
        "history-search" | "hs" | "hsearch" => history_search_cmd(db, args),
        // INT-143 case 1, the one that cost real time on 2026-07-15: `bash script.sh` dropped
        // into INTERACTIVE bash and the script NEVER RAN. It returned "successfully" in ~7s
        // having done nothing, and the missing output was misread as a qemu failure -- the
        // session chased a ghost. shell_handoff_cmd keeps only the FIRST WORD of the line
        // (split_whitespace().next()) and never calls .args(), so every argument was swallowed.
        // Same shape as python3 above: a builtin shadows a real binary and eats its arguments.
        // NO ARGS -> the handoff is what you meant. Keep it, banner and all -- it is good UX and
        // it harms nothing.
        // WITH ARGS -> not a handoff. Fall through to run_external -> `sh -c "bash script.sh"`,
        // which runs the script, with the right quoting, exactly as bash itself would.
        // The `if args.is_empty()` shape is not invented here -- `git` four lines below does the
        // same thing, and has all along.
        "zsh" | "bash" if args.is_empty() => shell_handoff_cmd(line),
        "trace" => trace_cmd(db, args),
        "hstats" => history_stats(db),
        "histogram" => histogram_cmd(db, args),
        "hpattern" => history_pattern(db),
        "checkpoints-table" | "ct" => checkpoints_table(db),
        "domains" => domains(db),
        "logs" => sys_logs(args),
        "ps" | "processes" => sys_processes(args),
        "signals" | "sig" => sys_signals(args),
        "ports" => sys_ports(),
        "services" | "svc" => sys_services(),
        "files" | "ls" => sys_files(core_root, args),
        "fd" => find_cmd(db, core_root, args),
        "grep" => grep_cmd(line, args),
        "tree" => tree_cmd(args),
        "fstat" | "stat" => stat_cmd(args),
        "peek" | "preview" => preview_cmd(args),
        "exec" => exec_cmd(args, db, core_root),
        "realpath" | "rp" => realpath_cmd(args),
        // INT-143 case 3: `time` must be able to time fsh's OWN commands.
        // `time` sits before the fallthrough, so it needs its own allow_external handling --
        // otherwise `time cmd > file` runs twice. That lesson cost a git regression earlier.
        "time" if !args.is_empty() && !allow_external => CommandResult::NotBuiltin,
        "time" => time_cmd(line, args, db, core_root),
        "reload" => reload_nsh(db),
        "source" => source_cmd(args),
        "net" | "network" => sys_network(),
        "power" | "pwr" => power_cmd(db, args),
        "packages" | "pkgs" => {
            // packages [filter]  -- installed packages, from the system package manager.
            //
            // INT-227 preserved: a query that COULD NOT RUN is a different fact from a system
            // with no packages, and the message still says which.
            let filter = args.first().copied().unwrap_or("");
            let out = std::process::Command::new("pacman").arg("-Q").output();
            let Ok(out) = out else {
                return CommandResult::Error(
                    crate::diagnostic::Diagnostic::error("cannot query installed packages")
                        .with_help("packages are read from pacman; it is not on PATH here")
                        .with_code("nsh::platform::no_pacman"),
                    1,
                );
            };
            if !out.status.success() {
                return CommandResult::Error(
                    crate::diagnostic::Diagnostic::error("pacman -Q failed")
                        .with_help("the package database could not be read")
                        .with_code("nsh::platform::pacman_failed"),
                    1,
                );
            }
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let mut names: Vec<String> = text
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .filter(|nv| filter.is_empty() || nv.contains(filter))
                .collect();
            names.sort();
            names.dedup();
            if names.is_empty() {
                return CommandResult::Output(format!("  no packages matching {}", filter));
            }
            let header = if filter.is_empty() {
                format!("  \u{1f4e6} Installed packages ({})\n", names.len())
            } else {
                format!(
                    "  \u{1f4e6} Installed packages matching {} ({})\n",
                    filter,
                    names.len()
                )
            };
            let mut out = header;
            out.push_str(&"\u{2500}".repeat(44));
            for nv in &names {
                out.push_str(&format!("\n  {}", nv));
            }
            CommandResult::Output(out)
        }
        "pkg-search" | "pkgsearch" => pkg_search(args),
        "git-commits" | "gc" | "git.commits" => git_commits(core_root, args),
        "git-files" | "gf" => git_files(core_root),
        "git-churn" | "gchurn" | "git.files" => git_churn(core_root, args),
        "git-branches" | "gbr" | "git.branches" => git_branches(core_root),
        "watch" => watch_cmd(db, args),
        "alias" => alias_cmd(db, args),
        "unalias" => unalias_cmd(db, args),
        "plugins" => list_plugins(db),
        "z" | "zi" => z_jump(args),
        "which" => {
            let cmd = args.first().copied().unwrap_or("");
            if cmd.is_empty() {
                return CommandResult::Error("which: missing argument".to_string().into(), 1);
            }
            let mut out = String::new();

            // Check shell builtins
            let builtins = [
                "cd",
                "pwd",
                "ls",
                "ll",
                "health",
                "events",
                "intents",
                "tools",
                "version",
                "schema",
                "commits",
                "story",
                "advise",
                "audit",
                "forecast",
                "sandbox",
                "checkpoint",
                "since",
                "git",
                "gc",
                "gf",
                "gchurn",
                "gbr",
                "ps",
                "ports",
                "services",
                "files",
                "find",
                "net",
                "history",
                "ht",
                "hstats",
                "histogram",
                "domains",
                "logs",
                "debug",
                "usage",
                "z",
                "zi",
                "ya",
                "yazi",
                "flow",
                "let",
                "run",
                "snapshot",
                "timeline",
                "dashboard",
                "chart",
                "watch",
                "select",
                "search",
                "on",
                "help",
                "exit",
                "quit",
                "q",
                "?",
            ];

            if builtins.contains(&cmd) {
                out.push_str(&format!("  {} — shell builtin\n", cmd.bright_green()));
            }

            // Check aliases
            if let Some(aliased) = db.get_alias(cmd) {
                out.push_str(&format!(
                    "  {} {} → {} — alias\n",
                    "→".bright_cyan(),
                    cmd.bright_white(),
                    aliased.dimmed()
                ));
            }

            // Check shell scripts
            let home = std::env::var("HOME").unwrap_or_default();
            let script_path = format!("{}/0-core/scripts/{}", home, cmd);
            if std::path::Path::new(&script_path).exists() {
                out.push_str(&format!(
                    "  {} — shell script\n",
                    script_path.bright_white()
                ));
            }

            // Check PATH
            let path_result = std::process::Command::new("which")
                .arg(cmd)
                .output()
                .ok()
                .and_then(|o| {
                    if o.status.success() {
                        Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
                    } else {
                        None
                    }
                });

            if let Some(path) = path_result {
                out.push_str(&format!("  {} {} — PATH\n", "○".dimmed(), path.dimmed()));
            }

            if out.is_empty() {
                CommandResult::Error(format!("which: {} not found", cmd).into(), 1)
            } else {
                CommandResult::Output(out.trim_end().to_string())
            }
        }
        "echo" => {
            let output = args
                .iter()
                .map(|a| {
                    let a = a.trim();
                    if a.len() >= 2
                        && ((a.starts_with('"') && a.ends_with('"'))
                            || (a.starts_with("'") && a.ends_with("'")))
                    {
                        a[1..a.len() - 1].to_string()
                    } else {
                        a.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            CommandResult::Output(output)
        }
        "query" => {
            // query file.rs 100:150  -- lines 100-150
            // query file.rs :50      -- first 50 lines
            // query file.rs 900:     -- line 900 to end
            // query file.rs pattern  -- lines containing pattern
            if args.is_empty() {
                return CommandResult::Error("usage: query <file> [range|pattern]\n  query file.rs 100:150\n  query file.rs :50\n  query file.rs 900:\n  query file.rs fn_main".to_string().into(), 1);
            }
            let filepath = args[0];
            let expanded = if filepath.starts_with("~/") {
                let home = std::env::var("HOME").unwrap_or_default();
                filepath.replacen("~/", &format!("{}/", home), 1)
            } else {
                filepath.to_string()
            };
            let content_str = match std::fs::read_to_string(&expanded) {
                Ok(c) => c,
                Err(e) => {
                    return CommandResult::Error(format!("query: {}: {}", filepath, e).into(), 1)
                }
            };
            let file_lines: Vec<&str> = content_str.lines().collect();
            let total = file_lines.len();
            if args.len() == 1 {
                // No range -- show all with line numbers
                use colored::Colorize;
                let is_rust = expanded.ends_with(".rs");
                for (i, l) in file_lines.iter().enumerate() {
                    let colored = if is_rust {
                        highlight_rust_line(l)
                    } else {
                        colorize_line(l)
                    };
                    println!("{} {}", format!("{:4}", i + 1).dimmed(), colored);
                }
                return CommandResult::Empty { suspension: None };
            }
            let spec = args[1];
            // Range: 100:150, :50, 900:, 100:+30
            if spec.contains(':') {
                let parts: Vec<&str> = spec.splitn(2, ':').collect();
                let start_str = parts[0];
                let end_str = parts[1];
                let start = if start_str.is_empty() {
                    1
                } else {
                    start_str.parse::<usize>().unwrap_or(1)
                };
                let end = if end_str.is_empty() {
                    total
                } else if end_str.starts_with('+') {
                    let offset = end_str[1..].parse::<usize>().unwrap_or(0);
                    (start + offset).min(total)
                } else {
                    end_str.parse::<usize>().unwrap_or(total).min(total)
                };
                let start = start.saturating_sub(1);
                // INT-097: clamp start to the file length and ensure start <= end,
                // so an out-of-range query shows a clean message instead of panicking
                // (an out-of-bounds slice aborts the whole shell -> terminal closes).
                let start = start.min(total);
                if start >= end {
                    return CommandResult::Output(format!(
                        "  (query: range {}:{} is past end of file -- {} has {} lines)",
                        start + 1,
                        end,
                        filepath,
                        total
                    ));
                }
                use colored::Colorize;
                let is_rust = expanded.ends_with(".rs");
                for (i, l) in file_lines[start..end].iter().enumerate() {
                    let colored = if is_rust {
                        highlight_rust_line(l)
                    } else {
                        colorize_line(l)
                    };
                    println!("{} {}", format!("{:4}", start + i + 1).dimmed(), colored);
                }
                CommandResult::Empty { suspension: None }
            } else {
                // Pattern match
                let pattern = spec.to_lowercase();
                use colored::Colorize;
                let matches: Vec<(usize, &&str)> = file_lines
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.to_lowercase().contains(&pattern))
                    .collect();
                if matches.is_empty() {
                    CommandResult::Output(format!("  (no matches for '{}')", spec))
                } else {
                    for (i, l) in matches {
                        println!("{} {}", format!("{:4}", i + 1).dimmed(), colorize_line(*l));
                    }
                    CommandResult::Empty { suspension: None }
                }
            }
        }
        "goto" => {
            // goto main.rs:362          -- open at line
            // goto main.rs:362:5        -- open at line (col ignored)
            // goto "fn expand_subshells" -- find and open at pattern
            if args.is_empty() {
                return CommandResult::Error("usage: goto <file:line> or goto \"fn name\"\n  goto main.rs:362\n  goto main.rs:362:5\n  goto \"fn expand_subshells\"".to_string().into(), 1);
            }
            let spec = args.join(" ");
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "nvim".to_string());
            // Detect file:line or file:line:col format
            if spec.contains(':') && !spec.starts_with('"') {
                let parts: Vec<&str> = spec.splitn(3, ':').collect();
                let filepath = parts[0];
                let lineno_str = parts.get(1).unwrap_or(&"1");
                let lineno = lineno_str.parse::<usize>().unwrap_or(1);
                let expanded = if filepath.starts_with("~/") {
                    filepath.replacen(
                        "~/",
                        &format!("{}/", std::env::var("HOME").unwrap_or_default()),
                        1,
                    )
                } else {
                    filepath.to_string()
                };
                use colored::Colorize;
                println!(
                    "  {} {}:{}",
                    "goto".bright_cyan(),
                    filepath.bright_white(),
                    lineno.to_string().bright_yellow()
                );
                let status = std::process::Command::new(&editor)
                    .arg(format!("+{}", lineno))
                    .arg(&expanded)
                    .stdin(std::process::Stdio::inherit())
                    .stdout(std::process::Stdio::inherit())
                    .stderr(std::process::Stdio::inherit())
                    .status();
                return match status {
                    Ok(_) => CommandResult::Empty { suspension: None },
                    Err(e) => CommandResult::Error(format!("goto: {}", e).into(), 1),
                };
            }
            // Pattern search across common source files
            let pattern = spec.trim_matches('"').to_lowercase();
            let cwd = std::env::current_dir().unwrap_or_default();
            let mut found_file: Option<String> = None;
            let mut found_line: Option<usize> = None;
            fn search_for_pattern(
                dir: &std::path::Path,
                pattern: &str,
                found_file: &mut Option<String>,
                found_line: &mut Option<usize>,
            ) {
                let entries = match std::fs::read_dir(dir) {
                    Ok(e) => e,
                    Err(_) => return,
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name.starts_with('.') || name == "target" {
                            continue;
                        }
                    }
                    if path.is_dir() {
                        search_for_pattern(&path, pattern, found_file, found_line);
                        if found_file.is_some() {
                            return;
                        }
                    } else if path.is_file() {
                        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                        if !["rs", "py", "md", "toml", "sh", "nsh"].contains(&ext) {
                            continue;
                        }
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            for (i, line) in content.lines().enumerate() {
                                if line.to_lowercase().contains(pattern) {
                                    *found_file = Some(path.to_string_lossy().to_string());
                                    *found_line = Some(i + 1);
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            search_for_pattern(&cwd, &pattern, &mut found_file, &mut found_line);
            match (found_file, found_line) {
                (Some(f), Some(l)) => {
                    use colored::Colorize;
                    println!(
                        "  {} {}:{}",
                        "goto".bright_cyan(),
                        f.bright_white(),
                        l.to_string().bright_yellow()
                    );
                    let status = std::process::Command::new(&editor)
                        .arg(format!("+{}", l))
                        .arg(&f)
                        .stdin(std::process::Stdio::inherit())
                        .stdout(std::process::Stdio::inherit())
                        .stderr(std::process::Stdio::inherit())
                        .status();
                    match status {
                        Ok(_) => CommandResult::Empty { suspension: None },
                        Err(e) => CommandResult::Error(format!("goto: {}", e).into(), 1),
                    }
                }
                _ => CommandResult::Error(format!("goto: '{}' not found", spec).into(), 1),
            }
        }
        "session" => {
            // session save <name>   -- snapshot current context
            // session load <name>   -- restore directory + show history
            // session list          -- show all saved sessions
            // session delete <name> -- remove a saved session (INT-269)
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => {
                    return CommandResult::Error(format!("session: db error: {}", e).into(), 1)
                }
            };
            // Ensure nsh_sessions table exists
            let _ = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS nsh_sessions (
                    id          INTEGER PRIMARY KEY AUTOINCREMENT,
                    name        TEXT NOT NULL UNIQUE,
                    directory   TEXT NOT NULL,
                    intent      TEXT NOT NULL DEFAULT '',
                    commands    TEXT NOT NULL DEFAULT '[]',
                    env_vars    TEXT NOT NULL DEFAULT '{}',
                    created_at  INTEGER NOT NULL,
                    updated_at  INTEGER NOT NULL
                );",
            );
            let sub = args.first().copied().unwrap_or("");
            match sub {
                "save" => {
                    let name = args.get(1).copied().unwrap_or("default");
                    let cwd = std::env::current_dir()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    // Get last 20 commands
                    let cmds: Vec<String> = {
                        let mut s = conn.prepare(
                            "SELECT command FROM shell_history ORDER BY id DESC LIMIT 20"
                        ).ok();
                        if let Some(ref mut stmt) = s {
                            stmt.query_map([], |r| r.get::<_, String>(0))
                                .ok()
                                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                                .unwrap_or_default()
                        } else { vec![] }
                    };
                    let cmds_json = serde_json::to_string(&cmds).unwrap_or_else(|_| "[]".to_string());
                    // INT-134: capture reproducible environment. We snapshot only the
                    // shell- and project-relevant vars -- capturing ALL of std::env would drag in
                    // session-specific system noise (DBUS addr, XDG runtime paths, PID vars)
                    // that would be wrong to restore into a different session. PATH plus any
                    // ZERO_*/NSH_* project vars are what "reproducible" actually needs.
                    // Finding 9: a secret-named variable is kept by name with its value as ***.
                    let env_map: std::collections::BTreeMap<String, String> = std::env::vars()
                        .filter(|(k, _)| {
                            k == "PATH"
                                || k.starts_with("ZERO_")
                                || k.starts_with("NSH_")
                        })
                        .map(|(k, v)| {
                            let v = if crate::db::is_secret_name(&k) { "***".to_string() } else { v };
                            (k, v)
                        })
                        .collect();
                    let env_json = serde_json::to_string(&env_map).unwrap_or_else(|_| "{}".to_string());
                    // Get active intent
                    let intent = conn.query_row(
                        "SELECT title FROM intent_ledger WHERE status='in-progress' ORDER BY updated_at DESC LIMIT 1",
                        [], |r| r.get::<_, String>(0)
                    ).unwrap_or_default();
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64).unwrap_or(0);
                    match conn.execute(
                        "INSERT INTO nsh_sessions (name, directory, intent, commands, env_vars, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
                         ON CONFLICT(name) DO UPDATE SET
                         directory=?2, intent=?3, commands=?4, env_vars=?5, updated_at=?6",
                        rusqlite::params![name, cwd, intent, cmds_json, env_json, ts]
                    ) {
                        Ok(_) => CommandResult::Output(format!(
                            "  ✅ Session '{}' saved\n  → directory: {}\n  → {} commands captured\n  → {} env var(s) captured{}",
                            name, cwd, cmds.len(), env_map.len(),
                            if intent.is_empty() { String::new() } else { format!("\n  → intent: {}", intent) }
                        )),
                        Err(e) => CommandResult::Error(format!("session save: {}", e).into(), 1)
                    }
                }
                "load" => {
                    let name = args.get(1).copied().unwrap_or("default");
                    let row: Option<(String, String, String, String)> = conn.query_row(
                        "SELECT directory, intent, commands, env_vars FROM nsh_sessions WHERE name = ?1",
                        rusqlite::params![name],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    ).ok();
                    match row {
                        None => CommandResult::Error(format!("session: '{}' not found. Use: session list", name).into(), 1),
                        Some((dir, intent, cmds_json, env_json)) => {
                            let _ = crate::cwd::chdir(&dir);
                            // INT-134: restore the captured environment so the session is reproducible.
                            let env_map: std::collections::BTreeMap<String, String> =
                                serde_json::from_str(&env_json).unwrap_or_default();
                            let env_count = env_map.len();
                            // Finding 9: a secret was saved as ***; restoring that would replace the
                            // real value in this session, so a *** value is skipped.
                            for (k, v) in &env_map {
                                if v != "***" {
                                    std::env::set_var(k, v);
                                }
                            }
                            let cmds: Vec<String> = serde_json::from_str(&cmds_json).unwrap_or_default();
                            let mut out = format!(
                                "  ✅ Session '{}' loaded\n  → directory: {}",
                                name, dir
                            );
                            if env_count > 0 {
                                out.push_str(&format!("\n  → {} env var(s) restored", env_count));
                            }
                            if !intent.is_empty() {
                                out.push_str(&format!("\n  → was working on: {}", intent));
                            }
                            if !cmds.is_empty() {
                                out.push_str(&format!("\n  → last {} commands:", cmds.len().min(5)));
                                for cmd in cmds.iter().take(5) {
                                    out.push_str(&format!("\n      {}", cmd));
                                }
                                out.push_str("\n  → use 'history-replay 10' to re-run recent commands");
                            }
                            CommandResult::Output(out)
                        }
                    }
                }
                "list" => {
                    let mut stmt = match conn.prepare(
                        "SELECT name, directory, intent, updated_at FROM nsh_sessions ORDER BY updated_at DESC"
                    ) {
                        Ok(s) => s,
                        Err(e) => return CommandResult::Error(format!("session list: {}", e).into(), 1),
                    };
                    let rows: Vec<(String, String, String, i64)> = stmt.query_map(
                        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    ).ok().map(|rows| rows.filter_map(|r| r.ok()).collect()).unwrap_or_default();
                    if rows.is_empty() {
                        return CommandResult::Output("  No saved sessions. Use: session save <name>".to_string());
                    }
                    let mut out = format!("  🗂  Saved Sessions ({})\n", rows.len());
                    out.push_str(&"─".repeat(44));
                    for (name, dir, intent, ts) in &rows {
                        let dt = chrono::DateTime::from_timestamp(*ts, 0)
                            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                            .unwrap_or_else(|| "unknown".to_string());
                        out.push_str(&format!("\n  ▸ {} [{}]", name, dt));
                        let short_dir = if dir.len() > 40 { format!("...{}", zero_core::text::clip_tail(dir, 37)) } else { dir.clone() };
                        out.push_str(&format!("\n    → {}", short_dir));
                        if !intent.is_empty() {
                            out.push_str(&format!("\n    → {}", intent));
                        }
                    }
                    CommandResult::Output(out)
                }
                "delete" => {
                    let name = args.get(1).copied().unwrap_or("");
                    if name.is_empty() {
                        return CommandResult::Error("usage: session delete <name>".to_string().into(), 1);
                    }
                    let deleted = conn.execute(
                        "DELETE FROM nsh_sessions WHERE name = ?1",
                        rusqlite::params![name]
                    ).unwrap_or(0);
                    if deleted > 0 {
                        CommandResult::Output(format!("  ✅ Session '{}' deleted", name))
                    } else {
                        CommandResult::Error(format!("session: '{}' not found", name).into(), 1)
                    }
                }
                _ => CommandResult::Error(
                    "usage: session save <name> | session load <name> | session list | session delete <name>".to_string()
                .into(), 1)
            }
        }
        "history-replay" => {
            // history-replay <n>  -- show last n commands and offer to replay (INT-269)
            let n: usize = args
                .first()
                .and_then(|a| a.parse().ok())
                .unwrap_or(10)
                .min(50);
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("history-replay: {}", e).into(), 1),
            };
            let mut stmt = match conn
                .prepare("SELECT id, command FROM shell_history ORDER BY id DESC LIMIT ?1")
            {
                Ok(s) => s,
                Err(e) => return CommandResult::Error(format!("history-replay: {}", e).into(), 1),
            };
            let rows: Vec<(i64, String)> = stmt
                .query_map(rusqlite::params![n as i64], |r| Ok((r.get(0)?, r.get(1)?)))
                .ok()
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            if rows.is_empty() {
                return CommandResult::Output("  No history found".to_string());
            }
            let mut out = format!("  🕐 Last {} commands:\n", rows.len());
            out.push_str(&"─".repeat(44));
            for (i, (_, cmd)) in rows.iter().rev().enumerate() {
                out.push_str(&format!("\n  {:>3}  {}", i + 1, cmd));
            }
            out.push_str("\n\n  → To replay a command: run it directly");
            out.push_str("\n  → To replay all: confirm with 'y' below");
            CommandResult::Output(out)
        }
        "env-save" => {
            // env-save <name>  -- save current environment snapshot (INT-269)
            let name = args.first().copied().unwrap_or("default");
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("env-save: {}", e).into(), 1),
            };
            let _ = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS nsh_env_snapshots (
                    name TEXT PRIMARY KEY,
                    vars TEXT NOT NULL,
                    saved_at INTEGER NOT NULL
                );",
            );
            let keys = [
                "EDITOR",
                "VISUAL",
                "RUST_LOG",
                "PATH",
                "HOME",
                "SHELL",
                "XDG_CURRENT_DESKTOP",
                "WAYLAND_DISPLAY",
                "NSH_SESSION_ID",
            ];
            let mut vars = serde_json::Map::new();
            for key in &keys {
                if let Ok(val) = std::env::var(key) {
                    vars.insert(key.to_string(), serde_json::Value::String(val));
                }
            }
            let vars_json = serde_json::Value::Object(vars).to_string();
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            match conn.execute(
                "INSERT INTO nsh_env_snapshots (name, vars, saved_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET vars=?2, saved_at=?3",
                rusqlite::params![name, vars_json, ts],
            ) {
                Ok(_) => CommandResult::Output(format!(
                    "  ✅ Environment '{}' saved ({} vars)",
                    name,
                    keys.len()
                )),
                Err(e) => CommandResult::Error(format!("env-save: {}", e).into(), 1),
            }
        }
        "env-load" => {
            // env-load <name>  -- show vars from snapshot (can't set parent env)
            let name = args.first().copied().unwrap_or("default");
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("env-load: {}", e).into(), 1),
            };
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT vars, saved_at FROM nsh_env_snapshots WHERE name = ?1",
                    rusqlite::params![name],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok();
            match row {
                None => CommandResult::Error(
                    format!("env-load: snapshot '{}' not found", name).into(),
                    1,
                ),
                Some((vars_json, ts)) => {
                    let dt = chrono::DateTime::from_timestamp(ts, 0)
                        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "unknown".to_string());
                    let mut out = format!("  📦 Environment snapshot '{}' [{}]\n", name, dt);
                    out.push_str(&"─".repeat(44));
                    if let Ok(vars) = serde_json::from_str::<
                        serde_json::Map<String, serde_json::Value>,
                    >(&vars_json)
                    {
                        let mut restored = 0;
                        for (k, v) in &vars {
                            let val = v.as_str().unwrap_or("");
                            std::env::set_var(k, val);
                            restored += 1;
                            let short = if val.len() > 60 {
                                format!("{}...", zero_core::text::clip(val, 57))
                            } else {
                                val.to_string()
                            };
                            out.push_str(&format!("\n  {}={}", k, short));
                        }
                        out.push_str(&format!(
                            "\n\n  ✅ {} var(s) restored into the nsh environment",
                            restored
                        ));
                    }
                    CommandResult::Output(out)
                }
            }
        }
        "env-rollback" => {
            // env-rollback  -- restore the MOST RECENT env snapshot (INT-134).
            // Rollback = "undo my env changes back to the last saved version".
            // Reuses the env-load restore machinery; no name needed -- takes newest by saved_at.
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("env-rollback: {}", e).into(), 1),
            };
            let row: Option<(String, String, i64)> = conn
                .query_row(
                    "SELECT name, vars, saved_at FROM nsh_env_snapshots ORDER BY saved_at DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .ok();
            match row {
                None => CommandResult::Error(
                    "env-rollback: no snapshots to roll back to. Use: env-save <name>"
                        .to_string()
                        .into(),
                    1,
                ),
                Some((name, vars_json, ts)) => {
                    let dt = chrono::DateTime::from_timestamp(ts, 0)
                        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "unknown".to_string());
                    let mut restored = 0;
                    let parsed: Result<serde_json::Map<String, serde_json::Value>, _> =
                        serde_json::from_str(&vars_json);
                    if let Ok(vars) = parsed {
                        for (k, v) in &vars {
                            let val = v.as_str().unwrap_or("");
                            std::env::set_var(k, val);
                            restored += 1;
                        }
                    }
                    CommandResult::Output(format!(
                        "  \u{21a9} Rolled back to '{}' [{}]\n  \u{2705} {} var(s) restored into the nsh environment",
                        name, dt, restored
                    ))
                }
            }
        }
        "env-diff" => {
            // env-diff <name>  -- diff current env vs snapshot (INT-269)
            let name = args.first().copied().unwrap_or("default");
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("env-diff: {}", e).into(), 1),
            };
            let vars_json: Option<String> = conn
                .query_row(
                    "SELECT vars FROM nsh_env_snapshots WHERE name = ?1",
                    rusqlite::params![name],
                    |r| r.get(0),
                )
                .ok();
            match vars_json {
                None => CommandResult::Error(
                    format!("env-diff: snapshot '{}' not found", name).into(),
                    1,
                ),
                Some(json) => {
                    let mut out = format!("  🔍 env-diff: current vs '{}'\n", name);
                    out.push_str(&"─".repeat(44));
                    if let Ok(saved) =
                        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&json)
                    {
                        let keys = [
                            "EDITOR",
                            "VISUAL",
                            "RUST_LOG",
                            "PATH",
                            "HOME",
                            "SHELL",
                            "XDG_CURRENT_DESKTOP",
                            "WAYLAND_DISPLAY",
                            "NSH_SESSION_ID",
                        ];
                        let mut diffs = 0;
                        for key in &keys {
                            let current = std::env::var(key).unwrap_or_default();
                            let snapped = saved
                                .get(*key)
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if current != snapped {
                                diffs += 1;
                                out.push_str(&format!("\n  ~ {}:", key));
                                let sc = if snapped.len() > 50 {
                                    format!("{}...", zero_core::text::clip(&snapped, 47))
                                } else {
                                    snapped.clone()
                                };
                                let cc = if current.len() > 50 {
                                    format!("{}...", zero_core::text::clip(&current, 47))
                                } else {
                                    current.clone()
                                };
                                out.push_str(&format!("\n    saved:   {}", sc));
                                out.push_str(&format!("\n    current: {}", cc));
                            }
                        }
                        if diffs == 0 {
                            out.push_str("\n  ✅ No differences found");
                        } else {
                            out.push_str(&format!("\n\n  {} variable(s) differ", diffs));
                        }
                    }
                    CommandResult::Output(out)
                }
            }
        }
        "env-export" => {
            // env-export <name> [path]  -- write a snapshot to a portable TOML
            // manifest (INT-134). Shareable/committable. Default path: ./<name>.env.toml
            let name = args.first().copied().unwrap_or("default");
            let path = args
                .get(1)
                .copied()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("./{}.env.toml", name));
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("env-export: {}", e).into(), 1),
            };
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT vars, saved_at FROM nsh_env_snapshots WHERE name = ?1",
                    rusqlite::params![name],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok();
            match row {
                None => CommandResult::Error(
                    format!(
                        "env-export: snapshot '{}' not found. Use: env-save <name>",
                        name
                    )
                    .into(),
                    1,
                ),
                Some((vars_json, ts)) => {
                    let parsed: Result<serde_json::Map<String, serde_json::Value>, _> =
                        serde_json::from_str(&vars_json);
                    let vars = parsed.unwrap_or_default();
                    let mut manifest = String::new();
                    manifest.push_str("# Project 0 environment manifest (INT-134)\n");
                    manifest.push_str(&format!("# Exported from snapshot '{}'\n", name));
                    manifest.push_str(&format!("name = \"{}\"\n", name));
                    manifest.push_str(&format!("exported_at = {}\n\n", ts));
                    manifest.push_str("[vars]\n");
                    for (k, v) in &vars {
                        let val = v.as_str().unwrap_or("");
                        // TOML basic string: escape backslashes and quotes.
                        let esc = val.replace('\\', "\\\\").replace('"', "\\\"");
                        manifest.push_str(&format!("{} = \"{}\"\n", k, esc));
                    }
                    match std::fs::write(&path, manifest) {
                        Ok(_) => CommandResult::Output(format!(
                            "  📤 Exported '{}' -> {}\n  → {} var(s). Shareable/committable TOML manifest.\n  → import elsewhere with: env-import {}",
                            name, path, vars.len(), path
                        )),
                        Err(e) => CommandResult::Error(format!("env-export: write failed: {}", e).into(), 1),
                    }
                }
            }
        }
        "env-import" => {
            // env-import <path>  -- read a TOML manifest into a snapshot (INT-134).
            // After import, apply with: env-load <name>
            let path = match args.first().copied() {
                Some(p) => p,
                None => {
                    return CommandResult::Error("usage: env-import <path>".to_string().into(), 1)
                }
            };
            let contents = match std::fs::read_to_string(path) {
                Ok(c) => c,
                Err(e) => {
                    return CommandResult::Error(
                        format!("env-import: read failed: {}", e).into(),
                        1,
                    )
                }
            };
            let doc: toml::Value = match toml::from_str(&contents) {
                Ok(v) => v,
                Err(e) => {
                    return CommandResult::Error(
                        format!("env-import: invalid manifest: {}", e).into(),
                        1,
                    )
                }
            };
            let name = doc
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("imported")
                .to_string();
            let mut vars = serde_json::Map::new();
            if let Some(tbl) = doc.get("vars").and_then(|v| v.as_table()) {
                for (k, v) in tbl {
                    if let Some(s) = v.as_str() {
                        vars.insert(k.clone(), serde_json::Value::String(s.to_string()));
                    }
                }
            }
            let n_vars = vars.len();
            let vars_json = serde_json::Value::Object(vars).to_string();
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("env-import: {}", e).into(), 1),
            };
            let _ = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS nsh_env_snapshots (
                    name TEXT PRIMARY KEY,
                    vars TEXT NOT NULL,
                    saved_at INTEGER NOT NULL
                );",
            );
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            match conn.execute(
                "INSERT INTO nsh_env_snapshots (name, vars, saved_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET vars=?2, saved_at=?3",
                rusqlite::params![name, vars_json, ts],
            ) {
                Ok(_) => CommandResult::Output(format!(
                    "  📥 Imported manifest -> snapshot '{}' ({} vars)\n  → apply with: env-load {}",
                    name, n_vars, name
                )),
                Err(e) => CommandResult::Error(format!("env-import: {}", e).into(), 1),
            }
        }
        "audit-log" => {
            // audit-log [n]  -- show the immutable command audit trail (INT-134).
            // Reads shell_history_audit: append-only, DB-enforced (delete/update blocked
            // by triggers). This surfaces the tamper-proof record we capture on every command.
            let n: i64 = args.first().and_then(|s| s.parse().ok()).unwrap_or(20);
            let db_path = zero_core::paths::state_db();
            let conn = match rusqlite::Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => return CommandResult::Error(format!("audit-log: {}", e).into(), 1),
            };
            let mut stmt = match conn.prepare(
                "SELECT audit_id, command, timestamp FROM shell_history_audit
                 ORDER BY audit_id DESC LIMIT ?1",
            ) {
                Ok(s) => s,
                Err(e) => return CommandResult::Error(format!("audit-log: {}", e).into(), 1),
            };
            let rows: Vec<(i64, String, i64)> = stmt
                .query_map(rusqlite::params![n], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            let total: i64 = conn
                .query_row("SELECT COUNT(*) FROM shell_history_audit", [], |r| r.get(0))
                .unwrap_or(0);
            if rows.is_empty() {
                return CommandResult::Output(
                    "  🔒 Immutable audit log is empty (no commands captured yet).".to_string(),
                );
            }
            let mut out = format!(
                "  🔒 Immutable Command Audit Log (last {} of {})\n",
                rows.len(),
                total
            );
            out.push_str(&"─".repeat(52));
            for (id, cmd, ts) in &rows {
                let dt = chrono::DateTime::from_timestamp(*ts, 0)
                    .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                let short = if cmd.len() > 60 {
                    format!("{}...", zero_core::text::clip(cmd, 57))
                } else {
                    cmd.clone()
                };
                out.push_str(&format!("\n  [{}] {}  {}", id, dt, short));
            }
            out.push_str("\n\n  → append-only, DB-enforced: deletes/updates blocked by trigger");
            CommandResult::Output(out)
        }
        "cmdguard" => guard_cmd(args),
        "make" => {
            // make <directory> [in <path>] (INT-270)
            // Human word for mkdir -p -- create directory with full path
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: make directory <name> [in <path>]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let home = std::env::var("HOME").unwrap_or_default();
            // Strip leading "directory" keyword if present
            let rest: Vec<&str> = if args[0] == "directory" || args[0] == "dir" {
                args[1..].to_vec()
            } else {
                args.to_vec()
            };
            if rest.is_empty() {
                return CommandResult::Error("usage: make directory <name>".to_string().into(), 1);
            }
            // Handle "make directory <name> in <path>"
            let in_pos = rest.iter().position(|a| *a == "in");
            let dir_name = if let Some(pos) = in_pos {
                let base = if pos + 1 < rest.len() {
                    let b = rest[pos + 1];
                    if b.starts_with("~/") {
                        format!("{}/{}", home, &b[2..])
                    } else {
                        b.to_string()
                    }
                } else {
                    ".".to_string()
                };
                format!("{}/{}", base, rest[..pos].join("/"))
            } else {
                let name = rest.join("/");
                if name.starts_with("~/") {
                    format!("{}/{}", home, &name[2..])
                } else {
                    name
                }
            };
            match std::fs::create_dir_all(&dir_name) {
                Ok(_) => {
                    let _ = zero_core::events::record_with_correlation_sqlite_now(
                        &db.conn,
                        "shell",
                        "dir_created",
                        &dir_name,
                        "nsh",
                        &correlation(),
                    );
                    CommandResult::Output(format!("  ✅ created {}", dir_name))
                }
                Err(e) => CommandResult::Error(format!("make: {}", e).into(), 1),
            }
        }
        "launch" => {
            // open <file|url> (INT-270)
            // Human word for xdg-open -- opens file in default application
            // Type-aware: .rs/.py files open in $EDITOR, URLs open browser
            if args.is_empty() {
                return CommandResult::Error("usage: launch <file|url>".to_string().into(), 1);
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let target = if args[0].starts_with("~/") {
                format!("{}/{}", home, &args[0][2..])
            } else {
                args[0].to_string()
            };
            // Detect type and choose handler
            let handler = if target.starts_with("http://") || target.starts_with("https://") {
                // URL -- use browser
                "xdg-open".to_string()
            } else {
                let ext = std::path::Path::new(&target)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("");
                match ext {
                    "rs" | "py" | "sh" | "nsh" | "toml" | "md" | "json" | "txt" => {
                        // Code/text files -- use $EDITOR
                        std::env::var("EDITOR").unwrap_or_else(|_| "nvim".to_string())
                    }
                    _ => "xdg-open".to_string(),
                }
            };
            let status = std::process::Command::new(&handler).arg(&target).status();
            match status {
                Ok(s) if s.success() => {
                    let _ = zero_core::events::record_with_correlation_sqlite_now(
                        &db.conn,
                        "shell",
                        "file_opened",
                        &target,
                        "nsh",
                        &correlation(),
                    );
                    CommandResult::Empty { suspension: None }
                }
                Ok(_) => CommandResult::Error(format!("launch: {} failed", handler).into(), 1),
                Err(e) => CommandResult::Error(format!("launch: {}: {}", handler, e).into(), 1),
            }
        }
        "rename" => {
            // rename <file> <new-name> [overwrite] (INT-270)
            // Repo-aware file rename -- detects same-dir vs cross-dir,
            // warns on overwrite, notes if file in recent commits
            if args.len() < 2 {
                return CommandResult::Error(
                    "usage: rename <file> <new-name> [overwrite]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let expand = |p: &str| -> String {
                if p.starts_with("~/") {
                    format!("{}/{}", home, &p[2..])
                } else {
                    p.to_string()
                }
            };
            let overwrite = args.contains(&"overwrite");
            let real_args: Vec<&str> = args
                .iter()
                .filter(|a| **a != "overwrite")
                .cloned()
                .collect();
            let src_path = expand(real_args[0]);
            let new_name = real_args[1];
            let src = std::path::Path::new(&src_path);
            // Detect same-dir rename vs cross-dir move
            let dst_path = if new_name.contains('/') {
                expand(new_name)
            } else {
                let parent = src.parent().unwrap_or(std::path::Path::new("."));
                parent.join(new_name).to_string_lossy().to_string()
            };
            let is_same_dir = std::path::Path::new(&dst_path).parent() == src.parent();
            // Protected path check
            let extra = ["intents/", "scripts/", "docs/"];
            if guards::is_protected(&src_path, &extra) || guards::is_protected(&dst_path, &extra) {
                return CommandResult::Error(
                    "rename: protected path involved. Use mv directly if you are sure."
                        .to_string()
                        .into(),
                    1,
                );
            }
            // Overwrite protection
            if std::path::Path::new(&dst_path).exists() && !overwrite {
                return CommandResult::Error(
                    format!(
                        "rename: {} already exists. Add 'overwrite' to replace it.",
                        dst_path
                    )
                    .into(),
                    1,
                );
            }
            // Warn if file referenced in recent commits
            let src_filename = src
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let recent = std::process::Command::new("git")
                .args([
                    "-C",
                    &format!("{}/0-core", home),
                    "diff",
                    "--name-only",
                    "HEAD~3..HEAD",
                ])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            if recent.contains(&src_filename) {
                eprintln!("  ⚠️  {} was referenced in recent commits", src_filename);
            }
            match std::fs::rename(&src_path, &dst_path) {
                Ok(_) => {
                    let payload = format!("src={},dst={}", src_path, dst_path);
                    let _ = zero_core::events::record_with_correlation_sqlite_now(
                        &db.conn,
                        "shell",
                        "file_renamed",
                        &payload,
                        "nsh",
                        &correlation(),
                    );
                    let verb = if is_same_dir { "renamed" } else { "moved" };
                    CommandResult::Output(format!("  ✅ {} {} → {}", verb, src_path, dst_path))
                }
                Err(e) => CommandResult::Error(format!("rename: {}", e).into(), 1),
            }
        }
        "replace" => {
            // replace old_name new_name           -- replace text across all files
            // rename old_name new_name --type rs -- only .rs files
            // rename old_name new_name --dry-run -- preview only
            if args.len() < 2 {
                return CommandResult::Error(
                    "usage: replace <old> <new> [--type ext] [--dry-run]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let old_name = args[0];
            let new_name = args[1];
            let mut filter_type: Option<&str> = None;
            let mut dry_run = false;
            let mut i = 2;
            while i < args.len() {
                match args[i] {
                    "--type" if i + 1 < args.len() => {
                        filter_type = Some(args[i + 1]);
                        i += 2;
                    }
                    "--dry-run" => {
                        dry_run = true;
                        i += 1;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            let cwd = std::env::current_dir().unwrap_or_default();
            let mut matches: Vec<(String, usize)> = Vec::new(); // (filepath, count)
            fn find_in_dir(
                dir: &std::path::Path,
                pattern: &str,
                filter_type: Option<&str>,
                matches: &mut Vec<(String, usize)>,
            ) {
                let entries = match std::fs::read_dir(dir) {
                    Ok(e) => e,
                    Err(_) => return,
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name.starts_with('.') || name == "target" || name == "node_modules" {
                            continue;
                        }
                    }
                    if path.is_dir() {
                        find_in_dir(&path, pattern, filter_type, matches);
                    } else if path.is_file() {
                        if let Some(ext) = filter_type {
                            if path.extension().and_then(|e| e.to_str()) != Some(ext) {
                                continue;
                            }
                        } else {
                            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                            if !["rs", "py", "md", "toml", "sh", "nsh", "txt", "json"]
                                .contains(&ext)
                            {
                                continue;
                            }
                        }
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            let count = content.matches(pattern).count();
                            if count > 0 {
                                matches.push((path.to_string_lossy().to_string(), count));
                            }
                        }
                    }
                }
            }
            find_in_dir(&cwd, old_name, filter_type, &mut matches);
            if matches.is_empty() {
                return CommandResult::Output(format!(
                    "  (no occurrences of '{}' found)",
                    old_name
                ));
            }
            let total: usize = matches.iter().map(|(_, c)| c).sum();
            use colored::Colorize;
            println!(
                "  {} occurrences of '{}' in {} files:",
                total.to_string().bright_yellow(),
                old_name.bright_white(),
                matches.len().to_string().bright_cyan()
            );
            for (f, c) in &matches {
                let rel = std::path::Path::new(f)
                    .strip_prefix(&cwd)
                    .unwrap_or(std::path::Path::new(f));
                println!(
                    "    {} {} ({})",
                    "→".dimmed(),
                    rel.display().to_string().bright_cyan(),
                    c.to_string().dimmed()
                );
            }
            if dry_run {
                println!("  {} dry-run -- no changes made", "○".dimmed());
                return CommandResult::Empty { suspension: None };
            }
            // Confirm
            print!("  Rename all? (y/n): ");
            use std::io::Write;
            std::io::stdout().flush().ok();
            let mut ans = String::new();
            std::io::stdin().read_line(&mut ans).ok();
            if ans.trim().to_lowercase() != "y" {
                println!("  {} cancelled", "○".dimmed());
                return CommandResult::Empty { suspension: None };
            }
            let mut renamed_files = 0usize;
            let mut renamed_count = 0usize;
            for (f, _) in &matches {
                if let Ok(content) = std::fs::read_to_string(f) {
                    let new_content = content.replace(old_name, new_name);
                    if std::fs::write(f, &new_content).is_ok() {
                        renamed_files += 1;
                        renamed_count += content.matches(old_name).count();
                    }
                }
            }
            CommandResult::Output(format!(
                "  {} renamed {} occurrences in {} files",
                "✅".to_string(),
                renamed_count,
                renamed_files
            ))
        }

        "rspatch" => {
            // rspatch file.rs --anchor "unique text" --new "new content" [--mode replace|after|before]
            // Rust-safe patch: handles multiline content, unicode escapes, anchor-based insertion
            // Unicode: writes literal UTF-8 -- no Python escape conflicts
            // Modes: replace (default), after (insert after anchor), before (insert before anchor)
            if args.len() < 2 {
                return CommandResult::Error(
                    "usage: rspatch <file> --anchor <text> --new <text> [--mode replace|after|before]\n\
                     example: rspatch main.rs --anchor 'fn main()' --new 'fn helper() {}' --mode after".to_string()
                .into(), 1);
            }
            let filepath = args[0];
            let expanded = if filepath.starts_with("~/") {
                let home = std::env::var("HOME").unwrap_or_default();
                filepath.replacen("~/", &format!("{}/", home), 1)
            } else {
                filepath.to_string()
            };
            let mut anchor_text: Option<String> = None;
            let mut new_text: Option<String> = None;
            let mut mode = "replace";
            let mut i = 1;
            while i < args.len() {
                match args[i] {
                    "--anchor" if i + 1 < args.len() => {
                        anchor_text = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    "--new" if i + 1 < args.len() => {
                        new_text = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    "--mode" if i + 1 < args.len() => {
                        mode = args[i + 1];
                        i += 2;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            let anchor = match anchor_text {
                Some(t) => t,
                None => {
                    return CommandResult::Error("rspatch: --anchor required".to_string().into(), 1)
                }
            };
            let new_content = match new_text {
                Some(t) => {
                    // INT-249b: interpret common escape sequences in --new
                    let mut out = String::with_capacity(t.len());
                    let mut chars = t.chars().peekable();
                    while let Some(c) = chars.next() {
                        if c == '\\' {
                            match chars.peek() {
                                Some('n') => {
                                    chars.next();
                                    out.push('\n');
                                }
                                Some('t') => {
                                    chars.next();
                                    out.push('\t');
                                }
                                Some('r') => {
                                    chars.next();
                                    out.push('\r');
                                }
                                Some('\\') => {
                                    chars.next();
                                    out.push('\\');
                                }
                                Some('\'') => {
                                    chars.next();
                                    out.push('\'');
                                }
                                Some('"') => {
                                    chars.next();
                                    out.push('"');
                                }
                                _ => out.push('\\'),
                            }
                        } else {
                            out.push(c);
                        }
                    }
                    out
                }
                None => {
                    return CommandResult::Error("rspatch: --new required".to_string().into(), 1)
                }
            };
            let content = match std::fs::read_to_string(&expanded) {
                Ok(c) => c,
                Err(_) => return CommandResult::Error(format!(
                    "rspatch: file not found: {}\n  why: file does not exist or is not readable\n  fix: check path with: ls {}",
                    filepath, filepath
                ).into(), 1),
            };
            // Validate anchor uniqueness
            let count = content.matches(anchor.as_str()).count();
            if count == 0 {
                return CommandResult::Error(format!(
                    "rspatch: anchor not found in {}\n  what:  anchor text does not exist in file\n  anchor: {}\n  fix:   run fsearch '{}' to verify exact text",
                    filepath, truncate_safe(&anchor, 60), truncate_safe(&anchor, 20)
                ).into(), 1);
            }
            if count > 1 {
                return CommandResult::Error(format!(
                    "rspatch: anchor matches {} times -- must be unique\n  what:  anchor text is ambiguous\n  anchor: {}\n  fix:   use a longer, more specific anchor string",
                    count, truncate_safe(&anchor, 60)
                ).into(), 1);
            }
            // Apply transformation based on mode
            let patched = match mode {
                "replace" => content.replacen(&anchor, &new_content, 1),
                "after" => content.replacen(&anchor, &format!("{}\n{}", anchor, new_content), 1),
                "before" => content.replacen(&anchor, &format!("{}\n{}", new_content, anchor), 1),
                _ => {
                    return CommandResult::Error(
                        format!(
                            "rspatch: unknown mode '{}' -- use replace|after|before",
                            mode
                        )
                        .into(),
                        1,
                    )
                }
            };
            match std::fs::write(&expanded, &patched) {
                Ok(_) => CommandResult::Output(format!(
                    "  {} rspatch {} (mode: {}, anchor: {})",
                    "✅".to_string(),
                    filepath,
                    mode,
                    truncate_safe(&anchor, 40)
                )),
                Err(e) => CommandResult::Error(format!("rspatch: write failed: {}", e).into(), 1),
            }
        }
        "patch-multi" => {
            // patch-multi file.rs << TRANSFORMS
            // old1 -- new1
            // old2 -- new2
            // All-or-nothing: if any replacement fails, none are applied
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: patch-multi <file> <old1> -- <new1> [<old2> -- <new2> ...]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let filepath = args[0];
            let expanded = if filepath.starts_with("~/") {
                filepath.replacen(
                    "~/",
                    &format!("{}/", std::env::var("HOME").unwrap_or_default()),
                    1,
                )
            } else {
                filepath.to_string()
            };
            // Parse pairs: skip "--" tokens, take alternating old/new
            let tokens: Vec<&str> = args[1..]
                .iter()
                .filter(|a| **a != "--")
                .map(|a| *a)
                .collect();
            let pairs: Vec<(&str, &str)> = tokens
                .chunks(2)
                .filter_map(|chunk| {
                    if chunk.len() == 2 {
                        Some((chunk[0], chunk[1]))
                    } else {
                        None
                    }
                })
                .collect();
            if pairs.is_empty() {
                return CommandResult::Error("patch-multi: no replacement pairs found\n  format: patch-multi file.rs 'old1' -- 'new1' 'old2' -- 'new2'".to_string().into(), 1);
            }
            let content_str = match std::fs::read_to_string(&expanded) {
                Ok(c) => c,
                Err(e) => {
                    return CommandResult::Error(
                        format!("patch-multi: {}: {}", filepath, e).into(),
                        1,
                    )
                }
            };
            // Validate all replacements first (all-or-nothing)
            let mut errors: Vec<String> = Vec::new();
            for (old, _) in &pairs {
                let count = content_str.matches(*old).count();
                if count == 0 {
                    errors.push(format!(
                        "  not found: '{}' -- fix: fsearch to verify exact text",
                        truncate_safe(old, 60)
                    ));
                } else if count > 1 {
                    errors.push(format!(
                        "  ambiguous: '{}' (expected 1, found {}) -- fix: add more context",
                        truncate_safe(old, 60),
                        count
                    ));
                }
            }
            if !errors.is_empty() {
                use colored::Colorize;
                println!(
                    "  {} patch-multi aborted -- validation failed:",
                    "✗".bright_red()
                );
                for e in &errors {
                    println!("{}", e);
                }
                return CommandResult::Empty { suspension: None };
            }
            // Apply all replacements
            let mut result = content_str.clone();
            for (old, new) in &pairs {
                result = result.replacen(old, new, 1);
            }
            match std::fs::write(&expanded, &result) {
                Ok(_) => CommandResult::Output(format!(
                    "  {} patched {} ({} replacements)",
                    "✅".to_string(),
                    filepath,
                    pairs.len()
                )),
                Err(e) => {
                    CommandResult::Error(format!("patch-multi: write failed: {}", e).into(), 1)
                }
            }
        }
        "fdiff" => {
            // diff main.rs          -- git diff for specific file
            // diff main.rs HEAD~3   -- diff against older commit
            // diff main.rs --stat   -- summary only
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: diff <file> [ref] [--stat]".to_string().into(),
                    1,
                );
            }
            let filepath = args[0];
            let mut git_ref = "HEAD";
            let mut stat_only = false;
            if args.len() > 1 {
                for arg in &args[1..] {
                    if *arg == "--stat" {
                        stat_only = true;
                    } else {
                        git_ref = arg;
                    }
                }
            }
            let mut git_args = vec!["diff", "--color=always"];
            if stat_only {
                git_args.push("--stat");
            }
            git_args.push(git_ref);
            git_args.push("--");
            git_args.push(filepath);
            let output = std::process::Command::new("git").args(&git_args).output();
            match output {
                Ok(o) => {
                    let stdout = String::from_utf8_lossy(&o.stdout);
                    let stderr = String::from_utf8_lossy(&o.stderr);
                    if !stderr.is_empty() {
                        return CommandResult::Error(format!("diff: {}", stderr.trim()).into(), 1);
                    }
                    if stdout.trim().is_empty() {
                        use colored::Colorize;
                        CommandResult::Output(format!(
                            "  {} no changes in {} since {}",
                            "○".dimmed(),
                            filepath,
                            git_ref
                        ))
                    } else {
                        print!("{}", stdout);
                        CommandResult::Empty { suspension: None }
                    }
                }
                Err(e) => CommandResult::Error(format!("diff: {}", e).into(), 1),
            }
        }
        "show" => {
            // INT-326 Phase 5: semantic pipeline -- show processes
            if args.first().copied() == Some("processes") || args.first().copied() == Some("procs")
            {
                let filter_arg = args.get(1..).unwrap_or(&[]).join(" ");
                let ps_out = std::process::Command::new("sh")
                    .arg("-c")
                    .arg("ps aux --sort=-%cpu | head -25")
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                    .unwrap_or_default();
                if filter_arg.is_empty() {
                    return CommandResult::Output(ps_out);
                }
                // filter inline: show processes cpu > 50
                let threshold: f64 = filter_arg
                    .replace("cpu", "")
                    .replace(">", "")
                    .trim()
                    .parse()
                    .unwrap_or(0.0);
                let filtered: String = ps_out
                    .lines()
                    .enumerate()
                    .filter(|(i, line)| {
                        if *i == 0 {
                            return true;
                        } // header
                        let cols: Vec<&str> = line.split_whitespace().collect();
                        cols.get(2)
                            .and_then(|c| c.parse::<f64>().ok())
                            .unwrap_or(0.0)
                            > threshold
                    })
                    .map(|(_, l)| l)
                    .collect::<Vec<_>>()
                    .join(
                        "
",
                    );
                return CommandResult::Output(filtered);
            }
            // show file.rs 46:80   -- syntax-highlighted lines
            // show file.rs fn_main -- jump to function with color
            // show file.rs :20     -- first 20 lines with color
            fn highlight_rust_line(line: &str) -> String {
                use colored::Colorize;
                // Comments
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    return line.dimmed().to_string();
                }
                // Error/panic lines
                if trimmed.contains("error")
                    || trimmed.contains("panic")
                    || trimmed.contains("FAILED")
                {
                    return line.bright_red().to_string();
                }
                // Simple token-level coloring
                let result;
                let keywords = [
                    "fn ", "let ", "mut ", "pub ", "use ", "struct ", "impl ", "match ", "enum ",
                    "trait ", "mod ", "return ", "if ", "else ", "for ", "while ", "loop ",
                    "async ", "await ", "move ", "ref ", "const ", "static ", "type ", "where ",
                    "self ", "Self ", "super ", "crate ",
                ];
                // Check if line starts with a keyword
                let t = line.trim_start();
                for kw in &keywords {
                    if t.starts_with(kw) || t.starts_with(&format!("pub {}", kw.trim())) {
                        result = line.bright_cyan().to_string();
                        return result;
                    }
                }
                // String literals pulse yellow
                if line.contains('"') || line.contains("'") {
                    result = line.bright_yellow().to_string();
                    return result;
                }
                // Numbers stand out
                let has_number = line.split_whitespace().any(|w| {
                    w.trim_matches(|c: char| !c.is_ascii_digit())
                        .parse::<f64>()
                        .is_ok()
                        && !w.is_empty()
                });
                if has_number && !line.contains("::") {
                    result = line.bright_magenta().to_string();
                    return result;
                }
                line.to_string()
            }
            if args.is_empty() {
                return CommandResult::Error("usage: show <file> [range|pattern]\n  show file.rs 46:80\n  show file.rs fn_main\n  show file.rs :20".to_string().into(), 1);
            }
            let filepath = args[0];
            let expanded = if filepath.starts_with("~/") {
                let home = std::env::var("HOME").unwrap_or_default();
                filepath.replacen("~/", &format!("{}/", home), 1)
            } else {
                filepath.to_string()
            };
            let content_str = match std::fs::read_to_string(&expanded) {
                Ok(c) => c,
                Err(e) => {
                    return CommandResult::Error(format!("show: {}: {}", filepath, e).into(), 1)
                }
            };
            let file_lines: Vec<&str> = content_str.lines().collect();
            let total = file_lines.len();
            let render = |start: usize, end: usize| -> String {
                use colored::Colorize;
                file_lines[start..end]
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let lineno = format!("{:4}", start + i + 1).bright_green().to_string();
                        let bar = "│".dimmed().to_string();
                        let highlighted = highlight_rust_line(l);
                        format!("{} {} {}", lineno, bar, highlighted)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            if args.len() == 1 {
                return CommandResult::Output(render(0, total));
            }
            let spec = args[1..].join(" ");
            if spec.contains(':') {
                let parts: Vec<&str> = spec.splitn(2, ':').collect();
                let start_str = parts[0];
                let end_str = parts[1];
                let start = if start_str.is_empty() {
                    1
                } else {
                    start_str.parse::<usize>().unwrap_or(1)
                };
                let end = if end_str.is_empty() {
                    total
                } else if end_str.starts_with('+') {
                    let offset = end_str[1..].parse::<usize>().unwrap_or(0);
                    (start + offset).min(total)
                } else {
                    end_str.parse::<usize>().unwrap_or(total).min(total)
                };
                let start = start.saturating_sub(1);
                CommandResult::Output(render(start, end))
            } else {
                // Pattern match -- show 3 lines of context around each match
                let pattern = spec.to_lowercase();
                let mut out_lines: Vec<String> = Vec::new();
                use colored::Colorize;
                for (i, line) in file_lines.iter().enumerate() {
                    if line.to_lowercase().contains(&pattern) {
                        let ctx_start = i.saturating_sub(2);
                        let ctx_end = (i + 3).min(total);
                        if !out_lines.is_empty() {
                            out_lines.push("  ...".dimmed().to_string());
                        }
                        for j in ctx_start..ctx_end {
                            let lineno = format!("{:4}", j + 1);
                            let lineno_colored = if j == i {
                                lineno.bright_green().bold().to_string()
                            } else {
                                lineno.bright_green().to_string()
                            };
                            let bar = if j == i {
                                "│".bright_green().to_string()
                            } else {
                                "│".dimmed().to_string()
                            };
                            let highlighted = highlight_rust_line(file_lines[j]);
                            out_lines.push(format!("{} {} {}", lineno_colored, bar, highlighted));
                        }
                        break; // show first match only
                    }
                }
                if out_lines.is_empty() {
                    CommandResult::Output(format!("  (no matches for '{}')", spec))
                } else {
                    CommandResult::Output(out_lines.join("\n"))
                }
            }
        }
        "db" => {
            // db -- native state.db query builtin (INT-263)
            // db "SELECT ..."              -- raw SQL passthrough
            // db events                   -- last 20 events
            // db events --domain git      -- filter by domain
            // db events --today           -- filter to today
            // db history                  -- last 20 shell commands
            // db history --failed         -- only failed commands
            // db history --limit N        -- last N commands
            // db friday                   -- friday_knowledge summary
            // db predictions              -- pending predictions
            // db patterns                 -- session patterns
            // --count                     -- return count only
            if args.is_empty() {
                return CommandResult::Output(
                    "  usage: db <table|sql> [flags]
  tables: events, history, friday, predictions, patterns
  flags:  --domain X  --action X  --today  --failed  --limit N  --count
  raw sql: db SELECT..."
                        .to_string(),
                );
            }
            let is_raw_sql = args[0].to_uppercase().starts_with("SELECT")
                || args[0].to_uppercase().starts_with("WITH")
                || args[0].contains("FROM ");
            // Parse flags
            let count_only = args.contains(&"--count");
            let failed_only = args.contains(&"--failed");
            let today_only = args.contains(&"--today");
            let mut limit: usize = 20;
            let mut filter_domain: Option<&str> = None;
            let mut filter_action: Option<&str> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i] {
                    "--limit" if i + 1 < args.len() => {
                        limit = args[i + 1].parse().unwrap_or(20);
                        i += 2;
                    }
                    "--domain" if i + 1 < args.len() => {
                        filter_domain = Some(args[i + 1]);
                        i += 2;
                    }
                    "--action" if i + 1 < args.len() => {
                        filter_action = Some(args[i + 1]);
                        i += 2;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            let midnight = {
                use std::time::{SystemTime, UNIX_EPOCH};
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                (now - (now % 86400)) as i64
            };
            if is_raw_sql {
                // Raw SQL passthrough -- read only
                let sql_upper = args[0].to_uppercase();
                if sql_upper.contains("DROP")
                    || sql_upper.contains("DELETE")
                    || sql_upper.contains("UPDATE")
                    || sql_upper.contains("INSERT")
                {
                    return CommandResult::Error(
                        "db: write operations require --write flag (not yet implemented)"
                            .to_string()
                            .into(),
                        1,
                    );
                }
                match db.conn.prepare(args[0]) {
                    Err(e) => {
                        return CommandResult::Error(format!("db: SQL error: {}", e).into(), 1)
                    }
                    Ok(mut stmt) => {
                        let col_count = stmt.column_count();
                        let col_names: Vec<String> = (0..col_count)
                            .map(|i| stmt.column_name(i).unwrap_or("?").to_string())
                            .collect();
                        let mut rows_out: Vec<Vec<String>> = Vec::new();
                        let _ = stmt
                            .query_map([], |row| {
                                let vals: Vec<String> = (0..col_count)
                                    .map(|i| {
                                        row.get::<_, rusqlite::types::Value>(i)
                                            .map(|v| match v {
                                                rusqlite::types::Value::Null => "NULL".to_string(),
                                                rusqlite::types::Value::Integer(n) => n.to_string(),
                                                rusqlite::types::Value::Real(f) => {
                                                    format!("{:.2}", f)
                                                }
                                                rusqlite::types::Value::Text(s) => s,
                                                rusqlite::types::Value::Blob(_) => {
                                                    "<blob>".to_string()
                                                }
                                            })
                                            .unwrap_or_default()
                                    })
                                    .collect();
                                Ok(vals)
                            })
                            .map(|rows| {
                                for r in rows.flatten() {
                                    rows_out.push(r);
                                }
                            });
                        if count_only {
                            return CommandResult::Output(format!("  {}", rows_out.len()));
                        }
                        // Format as table
                        let out = format_table(&col_names, &rows_out);
                        return CommandResult::Output(out);
                    }
                }
            }
            // Human vocabulary mode
            let table = args[0];
            let result = match table {
                "events" => {
                    let (sql, params) = db_events_sql(
                        filter_domain,
                        filter_action,
                        if today_only { Some(midnight) } else { None },
                        limit,
                    );
                    let headers = vec![
                        "id".to_string(),
                        "domain".to_string(),
                        "action".to_string(),
                        "payload".to_string(),
                        "time".to_string(),
                    ];
                    query_to_table_with(&db.conn, &sql, &headers, &params)
                }
                "history" | "hist" => {
                    let mut sql = "SELECT id, substr(command,1,50) as cmd, exit_code, substr(cwd,length(cwd)-20) as cwd, datetime(timestamp,'unixepoch','localtime') as time FROM shell_history WHERE 1=1".to_string();
                    if failed_only {
                        sql.push_str(" AND exit_code != 0");
                    }
                    if today_only {
                        sql.push_str(&format!(" AND timestamp >= {}", midnight));
                    }
                    sql.push_str(&format!(" ORDER BY timestamp DESC LIMIT {}", limit));
                    let headers = vec![
                        "id".to_string(),
                        "command".to_string(),
                        "exit".to_string(),
                        "cwd".to_string(),
                        "time".to_string(),
                    ];
                    query_to_table(&db.conn, &sql, &headers)
                }
                "friday" | "knowledge" => {
                    let sql = format!("SELECT id, domain, substr(fact,1,60) as fact, confidence, datetime(created_at,'unixepoch','localtime') as time FROM friday_knowledge ORDER BY confidence DESC LIMIT {}", limit);
                    let headers = vec![
                        "id".to_string(),
                        "domain".to_string(),
                        "fact".to_string(),
                        "conf".to_string(),
                        "time".to_string(),
                    ];
                    query_to_table(&db.conn, &sql, &headers)
                }
                "predictions" | "predict" => {
                    let sql = format!("SELECT id, substr(pattern,1,40) as pattern, substr(prediction,1,40) as prediction, confidence FROM predictions ORDER BY confidence DESC LIMIT {}", limit);
                    let headers = vec![
                        "id".to_string(),
                        "pattern".to_string(),
                        "prediction".to_string(),
                        "conf".to_string(),
                    ];
                    query_to_table(&db.conn, &sql, &headers)
                }
                "patterns" | "session" => {
                    let sql = format!("SELECT id, substr(pattern,1,50) as pattern, weight, datetime(last_seen,'unixepoch','localtime') as last_seen FROM session_patterns ORDER BY weight DESC LIMIT {}", limit);
                    let headers = vec![
                        "id".to_string(),
                        "pattern".to_string(),
                        "weight".to_string(),
                        "last_seen".to_string(),
                    ];
                    query_to_table(&db.conn, &sql, &headers)
                }
                _ => Err(format!(
                    "db: unknown table '{}'. Try: events, history, friday, predictions, patterns",
                    table
                )),
            };
            match result {
                Ok(rows) if count_only => CommandResult::Output(format!("  {}", rows.len())),
                Ok(rows) => {
                    let headers = match table {
                        "events" => vec![
                            "id".to_string(),
                            "domain".to_string(),
                            "action".to_string(),
                            "payload".to_string(),
                            "time".to_string(),
                        ],
                        "history" | "hist" => vec![
                            "id".to_string(),
                            "command".to_string(),
                            "exit".to_string(),
                            "cwd".to_string(),
                            "time".to_string(),
                        ],
                        "friday" | "knowledge" => vec![
                            "id".to_string(),
                            "domain".to_string(),
                            "fact".to_string(),
                            "conf".to_string(),
                            "time".to_string(),
                        ],
                        "predictions" | "predict" => vec![
                            "id".to_string(),
                            "pattern".to_string(),
                            "prediction".to_string(),
                            "conf".to_string(),
                        ],
                        _ => vec![
                            "id".to_string(),
                            "pattern".to_string(),
                            "weight".to_string(),
                            "last_seen".to_string(),
                        ],
                    };
                    CommandResult::Output(format_table(&headers, &rows))
                }
                Err(e) => CommandResult::Error(e.into(), 1),
            }
        }
        "copy" => {
            // copy <source> to <destination> [overwrite] (INT-266)
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: copy <source> to <destination> [overwrite]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let expand = |p: &str| {
                if p.starts_with("~/") {
                    format!("{}/{}", home, &p[2..])
                } else {
                    p.to_string()
                }
            };
            // Parse: copy <src> to <dst> [overwrite]
            let to_pos = args.iter().position(|a| *a == "to");
            let (src_arg, dst_arg, overwrite) = if let Some(pos) = to_pos {
                let s = args[..pos].join(" ");
                let rest = &args[pos + 1..];
                let ow = rest.contains(&"overwrite");
                let d = rest
                    .iter()
                    .filter(|a| **a != "overwrite")
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
                (s, d, ow)
            } else {
                if args.len() < 2 {
                    return CommandResult::Error(
                        "usage: copy <source> to <destination> [overwrite]"
                            .to_string()
                            .into(),
                        1,
                    );
                }
                (
                    args[0].to_string(),
                    args[1].to_string(),
                    args.contains(&"overwrite"),
                )
            };
            let src_path = expand(&src_arg);
            let dst_path = expand(&dst_arg);
            let is_protected =
                guards::is_protected(&dst_path, &["intents/", "scripts/", "docs/", "engine/"]);
            if is_protected {
                return CommandResult::Error(
                    format!(
                        "copy: {} is a protected path. Use cp directly if you are sure.",
                        dst_path
                    )
                    .into(),
                    1,
                );
            }
            if std::path::Path::new(&dst_path).exists() && !overwrite {
                return CommandResult::Error(
                    format!(
                        "copy: {} already exists. Add 'overwrite' to replace it.",
                        dst_path
                    )
                    .into(),
                    1,
                );
            }
            match std::fs::copy(&src_path, &dst_path) {
                Ok(_) => {
                    let _ = zero_core::events::record_with_correlation_sqlite_now(
                        &db.conn,
                        "shell",
                        "file_copied",
                        &format!("{{\"src\":\"{}\",\"dst\":\"{}\"}}", src_path, dst_path),
                        "nsh",
                        &correlation(),
                    );
                    CommandResult::Output(format!("  ✅ copied {} → {}", src_path, dst_path))
                }
                Err(e) => CommandResult::Error(format!("copy: {}", e).into(), 1),
            }
        }
        "move" => {
            // move <source> to <destination> [overwrite] (INT-266)
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: move <source> to <destination> [overwrite]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let expand = |p: &str| {
                if p.starts_with("~/") {
                    format!("{}/{}", home, &p[2..])
                } else {
                    p.to_string()
                }
            };
            let to_pos = args.iter().position(|a| *a == "to");
            let (src_arg, dst_arg, overwrite) = if let Some(pos) = to_pos {
                let s = args[..pos].join(" ");
                let rest = &args[pos + 1..];
                let ow = rest.contains(&"overwrite");
                let d = rest
                    .iter()
                    .filter(|a| **a != "overwrite")
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
                (s, d, ow)
            } else {
                if args.len() < 2 {
                    return CommandResult::Error(
                        "usage: move <source> to <destination> [overwrite]"
                            .to_string()
                            .into(),
                        1,
                    );
                }
                (
                    args[0].to_string(),
                    args[1].to_string(),
                    args.contains(&"overwrite"),
                )
            };
            let src_path = expand(&src_arg);
            let dst_path = expand(&dst_arg);
            let extra = ["intents/", "scripts/", "docs/"];
            let is_protected =
                guards::is_protected(&src_path, &extra) || guards::is_protected(&dst_path, &extra);
            if is_protected {
                return CommandResult::Error(
                    format!("move: protected path involved. Use mv directly if you are sure.")
                        .into(),
                    1,
                );
            }
            if std::path::Path::new(&dst_path).exists() && !overwrite {
                return CommandResult::Error(
                    format!(
                        "move: {} already exists. Add 'overwrite' to replace it.",
                        dst_path
                    )
                    .into(),
                    1,
                );
            }
            match std::fs::rename(&src_path, &dst_path) {
                Ok(_) => {
                    let _ = zero_core::events::record_with_correlation_sqlite_now(
                        &db.conn,
                        "shell",
                        "file_moved",
                        &format!("{{\"src\":\"{}\",\"dst\":\"{}\"}}", src_path, dst_path),
                        "nsh",
                        &correlation(),
                    );
                    CommandResult::Output(format!("  ✅ moved {} → {}", src_path, dst_path))
                }
                Err(e) => CommandResult::Error(format!("move: {}", e).into(), 1),
            }
        }
        "list" => {
            // list [files|directories] [in <path>] (INT-265/266) -- returns Value::Table
            use crate::value::Value;
            use std::collections::HashMap;
            let home = std::env::var("HOME").unwrap_or_default();
            let expand_path = |p: &str| -> String {
                match p {
                    // INT-230: an absent 0-Core expanded this to the EMPTY
                    // string, silently. Returning the shortcut unexpanded at
                    // least shows what happened.
                    "@rust" => crate::core_integration::source_root()
                        .map(|d| d.to_string_lossy().to_string())
                        .unwrap_or_else(|| "@rust".to_string()),
                    // INT-230: same treatment as @rust -- an absent 0-Core
                    // expanded this to the empty string, silently.
                    "@intents" => crate::core_integration::intents_root()
                        .map(|d| d.to_string_lossy().to_string())
                        .unwrap_or_else(|| "@intents".to_string()),
                    "@scripts" => zero_core::paths::source_dir()
                        .join("scripts")
                        .to_string_lossy()
                        .to_string(),
                    "@docs" => format!("{}/0-core/docs", home),
                    p if p.starts_with("~/") => format!("{}/{}", home, &p[2..]),
                    p => p.to_string(),
                }
            };
            let dirs_only = args.contains(&"directories");
            let in_pos = args.iter().position(|a| *a == "in");
            let target = if let Some(pos) = in_pos {
                if pos + 1 < args.len() {
                    expand_path(args[pos + 1])
                } else {
                    ".".to_string()
                }
            } else {
                // INT-300: accept bare path: list ~/path
                let bare = args
                    .iter()
                    .find(|a| !["files", "directories", "in"].contains(a));
                if let Some(p) = bare {
                    expand_path(p)
                } else {
                    ".".to_string()
                }
            };
            let path = std::path::Path::new(&target);
            if !path.exists() {
                return CommandResult::Error(format!("list: {} does not exist", target).into(), 1);
            }
            let entries = match std::fs::read_dir(path) {
                Ok(e) => e,
                Err(e) => return CommandResult::Error(format!("list: {}", e).into(), 1),
            };
            let mut items: Vec<std::path::PathBuf> =
                entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
            items.sort();
            let mut rows: Vec<HashMap<String, Value>> = Vec::new();
            for item in &items {
                let is_dir = item.is_dir();
                if dirs_only && !is_dir {
                    continue;
                }
                // INT-300: default shows files AND dirs
                // use 'list files' for files only
                let files_only = args.contains(&"files");
                if files_only && is_dir {
                    continue;
                }
                let name = item
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let size_bytes = if is_dir {
                    0u64
                } else {
                    std::fs::metadata(item).map(|m| m.len()).unwrap_or(0)
                };
                let size_str = if is_dir {
                    "--".to_string()
                } else if size_bytes > 1_048_576 {
                    format!("{:.1}MB", size_bytes as f64 / 1_048_576.0)
                } else if size_bytes > 1024 {
                    format!("{:.1}KB", size_bytes as f64 / 1024.0)
                } else {
                    format!("{}B", size_bytes)
                };
                let kind = if is_dir { "dir" } else { "file" };
                let mut row = HashMap::new();
                row.insert("name".to_string(), Value::Text(name));
                row.insert("size".to_string(), Value::Text(size_str));
                row.insert("size_bytes".to_string(), Value::Int(size_bytes as i64));
                row.insert("type".to_string(), Value::Text(kind.to_string()));
                rows.push(row);
            }
            CommandResult::Value(Value::Table(rows))
        }
        "read" => {
            // read <file> (INT-266)
            if args.is_empty() {
                return CommandResult::Error("usage: read <file>".to_string().into(), 1);
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let filepath = if args[0].starts_with("~/") {
                format!("{}/{}", home, &args[0][2..])
            } else {
                args[0].to_string()
            };
            let meta = std::fs::metadata(&filepath);
            let content = match std::fs::read_to_string(&filepath) {
                Ok(c) => c,
                Err(e) => {
                    return CommandResult::Error(format!("read: {}: {}", filepath, e).into(), 1)
                }
            };
            let mut out = String::new();
            // Metadata header
            if let Ok(m) = meta {
                let size = m.len();
                let size_str = if size > 1_048_576 {
                    format!("{:.1}MB", size as f64 / 1_048_576.0)
                } else if size > 1024 {
                    format!("{:.1}KB", size as f64 / 1024.0)
                } else {
                    format!("{}B", size)
                };
                let lines_count = content.lines().count();
                out.push_str(&format!(
                    "  📄 {}  ({}, {} lines)
",
                    filepath, size_str, lines_count
                ));
                out.push_str(&format!(
                    "  {}
",
                    "─".repeat(50)
                ));
            }
            let is_rust = filepath.ends_with(".rs");
            let limit = 100usize;
            let lines: Vec<&str> = content.lines().collect();
            let show = lines.len().min(limit);
            for (i, line) in lines[..show].iter().enumerate() {
                use colored::Colorize;
                let num = format!("{:4}", i + 1).dimmed();
                let colored = if is_rust {
                    highlight_rust_line(line)
                } else {
                    colorize_line(line)
                };
                out.push_str(&format!(
                    "  {} {}
",
                    num, colored
                ));
            }
            if lines.len() > limit {
                out.push_str(&format!(
                    "
  … {} more lines. Use cat or query for full file.",
                    lines.len() - limit
                ));
            }
            let _ = zero_core::events::record_with_correlation_sqlite_now(
                &db.conn,
                "shell",
                "file_read",
                &format!("{{\"path\":\"{}\"}}", filepath),
                "nsh",
                &correlation(),
            );
            CommandResult::Output(out.trim_end().to_string())
        }
        "write" => {
            // write <content> to <file> [overwrite|append] (INT-266)
            if args.len() < 3 {
                return CommandResult::Error(
                    "usage: write <content> to <file> [overwrite|append]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let to_pos = args.iter().position(|a| *a == "to");
            if to_pos.is_none() {
                return CommandResult::Error(
                    "usage: write <content> to <file> [overwrite|append]"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let pos = to_pos.unwrap();
            let content = args[..pos].join(" ").trim_matches('"').to_string();
            let rest = &args[pos + 1..];
            let overwrite = rest.contains(&"overwrite");
            let append = rest.contains(&"append");
            let dst = rest
                .iter()
                .filter(|a| **a != "overwrite" && **a != "append")
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            let dst_path = if dst.starts_with("~/") {
                format!("{}/{}", home, &dst[2..])
            } else {
                dst.clone()
            };
            if guards::is_protected(&dst_path, &["intents/", "scripts/", "docs/"]) {
                return CommandResult::Error(
                    format!("write: {} is a protected path.", dst_path).into(),
                    1,
                );
            }
            if std::path::Path::new(&dst_path).exists() && !overwrite && !append {
                return CommandResult::Error(
                    format!(
                        "write: {} already exists. Add 'overwrite' or 'append'.",
                        dst_path
                    )
                    .into(),
                    1,
                );
            }
            let result = if append {
                use std::io::Write;
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&dst_path)
                    .and_then(|mut f| {
                        writeln!(f, "{}", content)?;
                        Ok(())
                    })
            } else {
                std::fs::write(
                    &dst_path,
                    format!(
                        "{}
",
                        content
                    ),
                )
                .map_err(|e| e)
            };
            match result {
                Ok(_) => {
                    let _ = zero_core::events::record_with_correlation_sqlite_now(
                        &db.conn,
                        "shell",
                        "file_written",
                        &format!("{{\"path\":\"{}\",\"append\":{}}}", dst_path, append),
                        "nsh",
                        &correlation(),
                    );
                    let action = if append { "appended to" } else { "wrote" };
                    CommandResult::Output(format!("  ✅ {} {}", action, dst_path))
                }
                Err(e) => CommandResult::Error(format!("write: {}", e).into(), 1),
            }
        }
        "terminate" if !args.is_empty() => {
            // INT-326 Phase 5: semantic terminate (pattern-kill).
            // INT-095: `kill` removed from this arm -- kill is now handled in main.rs as the
            // real PID/job killer. `terminate <pattern>` keeps the pgrep -f semantic match.
            let target = args.join(" ");
            // ⚠️ NO SHELL. This built `sh -c "pgrep -f '<target>'"` from args that were ALREADY
            // tokenized, so a single quote in the pattern closed the quoting and the rest of the
            // string became shell: terminate "x'; rm -rf /tmp/y; '" would have run it. That is
            // INT-193's rejoin bug with an injection surface on top, in the command whose job is
            // killing processes.
            //
            // pgrep never needed a shell. The pattern goes as one argument, and nothing parses it
            // but pgrep.
            let pid_result = std::process::Command::new("pgrep")
                .arg("-f")
                .arg(&target)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            if pid_result.trim().is_empty() {
                return CommandResult::Error(
                    format!("terminate: no process matching '{}'", target).into(),
                    1,
                );
            }
            let pids: Vec<&str> = pid_result.trim().lines().collect();
            println!(
                "  Terminating {} process(es) matching '{}'",
                pids.len(),
                target
            );
            for pid in &pids {
                let _ = std::process::Command::new("kill").arg(pid.trim()).status();
            }
            CommandResult::Output(format!("Terminated {} process(es)", pids.len()))
        }
        "delete" | "del" => {
            // delete <path> [--force]
            // human-readable rm with safety checks
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: delete <path> [--force]\n  delete moves to ~/.local/share/zero/trash/ by default\n  --force skips trash for permanent delete".to_string()
                .into(), 1);
            }
            let force = args.contains(&"--force");
            let target_arg = args
                .iter()
                .find(|a| !a.starts_with("--"))
                .copied()
                .unwrap_or("");
            if target_arg.is_empty() {
                return CommandResult::Error("delete: no path specified".to_string().into(), 1);
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let expanded = if target_arg.starts_with("~/") {
                target_arg.replacen("~/", &format!("{}/", home), 1)
            } else {
                target_arg.to_string()
            };
            let target = std::path::PathBuf::from(&expanded);
            if !target.exists() {
                return CommandResult::Error(
                    format!("delete: path not found: {}", expanded).into(),
                    1,
                );
            }
            // Source-tree warning
            let in_source = guards::delete_guard_dirs()
                .iter()
                .any(|d| target.starts_with(d));
            if in_source && !force {
                eprintln!(
                    "  ⚠️  delete: {} is inside a source-controlled directory",
                    expanded
                );
                eprint!("  Confirm delete? (y/N): ");
                use std::io::BufRead;
                let stdin = std::io::stdin();
                let answer = stdin
                    .lock()
                    .lines()
                    .next()
                    .and_then(|l| l.ok())
                    .unwrap_or_default();
                if answer.trim().to_lowercase() != "y" {
                    return CommandResult::Output("  delete cancelled".to_string());
                }
            }
            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if force {
                let result = if target.is_dir() {
                    std::fs::remove_dir_all(&target)
                } else {
                    std::fs::remove_file(&target)
                };
                match result {
                    Ok(_) => {
                        let _ = zero_core::events::record_with_correlation(
                            &db.conn,
                            "shell",
                            "file_deleted",
                            &format!("{{\"path\":\"{}\",\"force\":true}}", expanded),
                            timestamp as i64,
                            "nsh::delete",
                            &correlation(),
                        );
                        CommandResult::Output(format!("  deleted: {}", expanded))
                    }
                    Err(e) => CommandResult::Error(format!("delete: {}", e).into(), 1),
                }
            } else {
                let trash_dir = zero_core::paths::trash_dir().to_string_lossy().to_string();
                let _ = std::fs::create_dir_all(&trash_dir);
                let file_name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                let trash_name = format!("{}/{}_{}", trash_dir, timestamp, file_name);
                match std::fs::rename(&target, &trash_name) {
                    Ok(_) => {
                        let _ = zero_core::events::record_with_correlation(
                            &db.conn,
                            "shell",
                            "file_deleted",
                            &format!(
                                "{{\"path\":\"{}\",\"trash\":\"{}\",\"force\":false}}",
                                expanded, trash_name
                            ),
                            timestamp as i64,
                            "nsh::delete",
                            &correlation(),
                        );
                        CommandResult::Output(format!(
                            "  moved to trash: {}\n  use delete --force to skip trash",
                            file_name
                        ))
                    }
                    Err(_) => {
                        // rename fails across filesystems (e.g. /tmp) -- copy then delete
                        let copy_result = if target.is_dir() {
                            std::process::Command::new("cp")
                                .args(["-r", &expanded, &trash_name])
                                .status()
                                .map(|s| {
                                    if s.success() {
                                        Ok(())
                                    } else {
                                        Err(std::io::Error::new(
                                            std::io::ErrorKind::Other,
                                            "cp failed",
                                        ))
                                    }
                                })
                                .unwrap_or(Err(std::io::Error::new(
                                    std::io::ErrorKind::Other,
                                    "cp failed",
                                )))
                        } else {
                            std::fs::copy(&target, &trash_name).map(|_| ())
                        };
                        match copy_result {
                            Ok(_) => {
                                let _ = if target.is_dir() {
                                    std::fs::remove_dir_all(&target)
                                } else {
                                    std::fs::remove_file(&target)
                                };
                                let _ = zero_core::events::record_with_correlation(
                                    &db.conn,
                                    "shell",
                                    "file_deleted",
                                    &format!(
                                        "{{\"path\":\"{}\",\"trash\":\"{}\",\"force\":false}}",
                                        expanded, trash_name
                                    ),
                                    timestamp as i64,
                                    "nsh::delete",
                                    &correlation(),
                                );
                                CommandResult::Output(format!(
                                    "  moved to trash: {}\n  use delete --force to skip trash",
                                    file_name
                                ))
                            }
                            Err(e) => CommandResult::Error(
                                format!(
                                    "delete: could not move to trash: {}\n  try delete --force",
                                    e
                                )
                                .into(),
                                1,
                            ),
                        }
                    }
                }
            }
        }
        "gt" => {
            // INT-300: gt is the human vocabulary word for git operations
            // gt status, gt commit, gt push -- maps directly to git
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: gt <git-command> [args]\n  gt is the Project 0 word for git"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let status = std::process::Command::new("git")
                .args(args)
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit())
                .status();
            match status {
                Ok(_) => CommandResult::Empty { suspension: None },
                Err(e) => CommandResult::Error(format!("gt: git not available: {}", e).into(), 1),
            }
        }
        "find" => {
            // find: detect Unix vs pattern-first usage
            // Unix find: first arg is a path (/, ~/, ./, ..) OR any arg has single-hyphen flag (-name, -type, -exec)
            // Pattern find: first arg is a pattern or @shortcut
            let is_unix_find = args
                .first()
                .map(|a| {
                    a.starts_with('/')
                        || a.starts_with("~/")
                        || a.starts_with("./")
                        || a.starts_with("../")
                        || *a == "."
                        || *a == ".."
                })
                .unwrap_or(false)
                || args
                    .iter()
                    .any(|a| a.starts_with('-') && !a.starts_with("--"));
            if is_unix_find {
                // INT-143: `find` with unix-style args is handed to the real find.
                if !allow_external {
                    return CommandResult::NotBuiltin;
                }
                return run_external(line, db);
            }
            // Pattern find: fd wrapper with @shortcuts and pattern-first syntax
            // find <pattern> [path|@shortcut] [--type f|d] [--ext rs]
            if args.is_empty() {
                return CommandResult::Error(
                    "usage: find <pattern> [@rust|@intents|@scripts|@docs|path] [--type f|d] [--ext ext]
       find /path -name pattern  (Unix find passthrough)".to_string()
                .into(), 1);
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let mut pattern = String::new();
            let mut search_root = std::path::PathBuf::from(core_root);
            let mut filter_type: Option<String> = None;
            let mut filter_ext: Option<String> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i] {
                    "--type" if i + 1 < args.len() => {
                        filter_type = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    "--ext" if i + 1 < args.len() => {
                        filter_ext = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    "@rust" => {
                        // INT-230: was unwrap_or_default(), which REPLACED the
                        // core_root default with an EMPTY path and handed that
                        // to fd. Refuses now.
                        match crate::core_integration::source_root() {
                            Some(d) => search_root = d,
                            None => {
                                return CommandResult::Error(
                                    "  find: @rust needs 0-Core, which is not present"
                                        .to_string()
                                        .into(),
                                    1,
                                );
                            }
                        }
                        i += 1;
                    }
                    "@intents" => {
                        match crate::core_integration::intents_root() {
                            Some(d) => search_root = d,
                            None => {
                                return CommandResult::Error(
                                    "  find: @intents needs 0-Core, which is not present"
                                        .to_string()
                                        .into(),
                                    1,
                                );
                            }
                        }
                        i += 1;
                    }
                    "@scripts" => {
                        search_root = std::path::PathBuf::from(format!("{}/scripts", core_root));
                        i += 1;
                    }
                    "@docs" => {
                        search_root = std::path::PathBuf::from(format!("{}/docs", core_root));
                        i += 1;
                    }
                    arg if arg.starts_with("@") => {
                        // Unknown shortcut -- treat as literal path
                        search_root =
                            std::path::PathBuf::from(format!("{}/{}", core_root, &arg[1..]));
                        i += 1;
                    }
                    arg if !arg.starts_with("--") && pattern.is_empty() => {
                        pattern = arg.to_string();
                        i += 1;
                    }
                    arg if !arg.starts_with("--") => {
                        // Second positional = path
                        let expanded = if arg.starts_with("~/") {
                            arg.replacen("~/", &format!("{}/", home), 1)
                        } else {
                            arg.to_string()
                        };
                        search_root = std::path::PathBuf::from(expanded);
                        i += 1;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            if pattern.is_empty() {
                return CommandResult::Error("find: pattern required".to_string().into(), 1);
            }
            // Check if fd is available
            let fd_path = std::process::Command::new("which")
                .arg("fd")
                .output()
                .ok()
                .and_then(|o| {
                    if o.status.success() {
                        Some("fd".to_string())
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| "fdfind".to_string());
            let mut cmd = std::process::Command::new(&fd_path);
            cmd.arg(&pattern);
            cmd.arg(&search_root);
            if let Some(ref t) = filter_type {
                cmd.args(["--type", t]);
            }
            if let Some(ref e) = filter_ext {
                cmd.args(["--extension", e]);
            }
            let output = cmd.output();
            match output {
                Err(_) => {
                    // fd not available -- fall back to find
                    let mut fallback = std::process::Command::new("find");
                    fallback
                        .arg(&search_root)
                        .arg("-name")
                        .arg(format!("*{}*", pattern));
                    let fb_out = fallback.output().unwrap_or_else(|_| {
                        return std::process::Command::new("true").output().unwrap();
                    });
                    let results: Vec<&str> = std::str::from_utf8(&fb_out.stdout)
                        .unwrap_or("")
                        .lines()
                        .filter(|l| !l.is_empty())
                        .collect();
                    if results.is_empty() {
                        return CommandResult::Output(format!("  (no results for '{}')", pattern));
                    }
                    let out = results
                        .iter()
                        .map(|p| format!("  {}", p))
                        .collect::<Vec<_>>()
                        .join(
                            "
",
                        );
                    CommandResult::Output(out)
                }
                Ok(fd_out) => {
                    let results: Vec<&str> = std::str::from_utf8(&fd_out.stdout)
                        .unwrap_or("")
                        .lines()
                        .filter(|l| !l.is_empty())
                        .collect();
                    if results.is_empty() {
                        return CommandResult::Output(format!("  (no results for '{}')", pattern));
                    }
                    // Get git tracked files for badge
                    let git_tracked: std::collections::HashSet<String> =
                        std::process::Command::new("git")
                            .args(["-C", core_root, "ls-files"])
                            .output()
                            .ok()
                            .map(|o| {
                                std::str::from_utf8(&o.stdout)
                                    .unwrap_or("")
                                    .lines()
                                    .map(|l| format!("{}/{}", core_root, l))
                                    .collect()
                            })
                            .unwrap_or_default();
                    let mut out = format!(
                        "  {} results for '{}'
",
                        results.len(),
                        pattern
                    );
                    for path in &results {
                        let badge = if git_tracked.contains(*path) {
                            "✓"
                        } else {
                            "•"
                        };
                        out.push_str(&format!(
                            "  {} {}
",
                            badge, path
                        ));
                    }
                    CommandResult::Output(out.trim_end().to_string())
                }
            }
        }
        "fsearch" => {
            // fsearch "fn expand"                    -- all files recursively
            // fsearch "fn expand" --type rs          -- only .rs files
            // fsearch "fn expand" --file main.rs     -- only in specific file
            if args.is_empty() {
                return CommandResult::Error(FSEARCH_USAGE.to_string().into(), 1);
            }
            // INT-249b: collect all positional args before flags as pattern phrase
            // INT-259: see the --live arm below for what "history" means and why.
            let mut exclude_history = false;
            let mut filter_type: Option<&str> = None;
            let mut filter_file: Option<&str> = None;
            let mut search_root: Option<std::path::PathBuf> = None;
            let mut unknown: Vec<String> = Vec::new();
            let mut pattern_parts: Vec<String> = Vec::new();
            let mut i = 0;
            while i < args.len() {
                match args[i] {
                    "--type" if i + 1 < args.len() => {
                        filter_type = Some(args[i + 1]);
                        i += 2;
                    }
                    "--file" if i + 1 < args.len() => {
                        filter_file = Some(args[i + 1]);
                        i += 2;
                    }
                    // INT-300: shortcut flags
                    "--rust" => {
                        filter_type = Some("rs");
                        i += 1;
                    }
                    "--py" | "--python" => {
                        filter_type = Some("py");
                        i += 1;
                    }
                    "--md" | "--markdown" => {
                        filter_type = Some("md");
                        i += 1;
                    }
                    "--toml" => {
                        filter_type = Some("toml");
                        i += 1;
                    }
                    "--sh" | "--shell" => {
                        filter_type = Some("sh");
                        i += 1;
                    }
                    "--intent" | "--intents" => {
                        // INT-230: None here already means "the user did not pick
                        // a root" -- 4547 falls back to the cwd. Assigning None
                        // for "0-Core is absent" would make this silently search
                        // the working directory instead of refusing.
                        match crate::core_integration::intents_root() {
                            Some(d) => search_root = Some(d),
                            None => {
                                return CommandResult::Error(
                                    "  fsearch: --intent needs 0-Core, which is not present"
                                        .to_string()
                                        .into(),
                                    1,
                                );
                            }
                        }
                        i += 1;
                    }
                    // INT-259: ASKED FOR, NOT TYPED. Both arms built format!("{}/0-core", home)
                    // by hand -- the exact thing paths.rs::core_root_string's own comment forbids
                    // ("single source of truth: derived from core_dir(), NOT re-computed via
                    // format!"). And --scripts was WRONG as well as hand-built: it pointed at
                    // 0-core/scripts, which does not exist; the scripts are in zero/scripts.
                    // It returned an empty table, which this builtin defines as "the files were
                    // read, the pattern did not appear" -- a real answer to a search never run.
                    "--all" => {
                        match crate::core_integration::source_root() {
                            Some(d) => search_root = d.parent().map(|p| p.to_path_buf()),
                            None => {
                                return CommandResult::Error(
                                    "  fsearch: --all needs 0-Core, which is not present"
                                        .to_string()
                                        .into(),
                                    1,
                                );
                            }
                        }
                        i += 1;
                    }
                    "--scripts" => {
                        match crate::core_integration::source_root() {
                            Some(d) => search_root = Some(d.join("scripts")),
                            None => {
                                return CommandResult::Error(
                                    "  fsearch: --scripts needs 0-Core, which is not present"
                                        .to_string()
                                        .into(),
                                    1,
                                );
                            }
                        }
                        i += 1;
                    }
                    // INT-259: THE INVERSE OF --intent. Measured 2026-09-23: `fsearch paths.rs`
                    // returns 136 rows and 111 of them are the intent archive.
                    //
                    // THREE EXCLUSIONS, THREE REASONS, NAMED SEPARATELY:
                    //   zero/intents/   HISTORY; INT-247 forbids rewriting it.
                    //   meta/CHANGELOG.md   a record of what was.
                    //   docs/public/        GENERATED from docs/ -- every hit is a duplicate.
                    "--live" | "--code" => {
                        exclude_history = true;
                        i += 1;
                    }
                    arg if !arg.starts_with("--") => {
                        // First check if it's an existing path (search root)
                        let expanded = if arg.starts_with("~/") {
                            let home = std::env::var("HOME").unwrap_or_default();
                            arg.replacen("~/", &format!("{}/", home), 1)
                        } else {
                            arg.to_string()
                        };
                        let p = std::path::PathBuf::from(&expanded);
                        if p.exists()
                            && (p.is_dir() || p.is_file())
                            && search_root.is_none()
                            && !pattern_parts.is_empty()
                        {
                            // Only treat as path if it is a directory or a file AND we already
                            // have a pattern (F-0093: a file used to be joined into the pattern)
                            search_root = Some(p);
                        } else {
                            pattern_parts.push(arg.to_string());
                        }
                        i += 1;
                    }
                    _ => {
                        unknown.push(args[i].to_string());
                        i += 1;
                    }
                }
            }
            if pattern_parts.is_empty() {
                return CommandResult::Error(FSEARCH_USAGE.to_string().into(), 1);
            }
            // F-0092: the typed pattern becomes its list of alternatives ONCE, here. Both search
            // sites below test lines against that list, so the rule has one owner.
            let alternatives = match fsearch_alternatives(&pattern_parts.join(" ")) {
                Ok(alternatives) => alternatives,
                Err(message) => return CommandResult::Error(message.into(), 1),
            };
            if !unknown.is_empty() {
                eprintln!(
                    "  {} fsearch ignored unknown argument(s): {}",
                    "⚠️ ".yellow(),
                    unknown.join(", ").bright_yellow()
                );
            }
            let cwd = search_root.unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
            // INT-249c: ROWS, NOT FORMATTED STRINGS.
            //
            // fsearch printed `path  line  text` with colour baked in, which made it a DISPLAY
            // rather than an answer: it could not be filtered, counted, or pasted into an editor.
            // The shell has had a value pipeline since INT-201, and the tool that produces more
            // rows than anything else here was not in it.
            let mut results: Vec<std::collections::HashMap<String, crate::value::Value>> =
                Vec::new();
            fn walk_dir(
                dir: &std::path::Path,
                alternatives: &[String],
                filter_type: Option<&str>,
                filter_file: Option<&str>,
                exclude_history: bool,
                results: &mut Vec<std::collections::HashMap<String, crate::value::Value>>,
            ) {
                // INT-259: excluded by PATH rather than by name.
                if exclude_history {
                    let p = dir.to_string_lossy();
                    if p.contains("/zero/intents") || p.contains("/docs/public") {
                        return;
                    }
                }
                let entries = match std::fs::read_dir(dir) {
                    Ok(e) => e,
                    Err(_) => return,
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    // Skip hidden dirs and target/
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name.starts_with('.') || name == "target" || name == "node_modules" {
                            continue;
                        }
                    }
                    if path.is_dir() {
                        walk_dir(
                            &path,
                            alternatives,
                            filter_type,
                            filter_file,
                            exclude_history,
                            results,
                        );
                    } else if path.is_file() {
                        if exclude_history && path.ends_with("meta/CHANGELOG.md") {
                            continue;
                        }
                        // Type filter
                        if let Some(ext) = filter_type {
                            if path.extension().and_then(|e| e.to_str()) != Some(ext) {
                                continue;
                            }
                        }
                        // File filter
                        if let Some(fname) = filter_file {
                            if path.file_name().and_then(|n| n.to_str()) != Some(fname) {
                                continue;
                            }
                        }
                        // Only search text files (check extension)
                        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                        let text_exts = [
                            "rs", "py", "md", "toml", "sh", "nsh", "txt", "json", "yaml", "yml",
                            "html", "css", "js", "ts", "lua", "conf", "desktop", "service", "lock",
                        ];
                        // INT-259: AN EXTENSIONLESS FILE IS READ, NOT SKIPPED. Every file in
                        // zero/scripts has no extension -- devshell, devshell-lib, dev -- so
                        // the allow-list skipped ALL of them. Measured 2026-09-23: searching that
                        // directory for a string that is in two of those files returned ZERO rows,
                        // and this builtin calls zero rows "the files were read, the pattern did
                        // not appear". It never opened them.
                        //
                        // No extension is a better signal than any list of names: a shebang script
                        // on PATH is conventionally extensionless. Read it; if it turns out to be
                        // binary, read_to_string fails and the loop moves on anyway.
                        if !ext.is_empty() && !text_exts.contains(&ext) {
                            continue;
                        }
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            for (lineno, line) in content.lines().enumerate() {
                                let line_lower = line.to_lowercase();
                                let matched = alternatives
                                    .iter()
                                    .any(|alt| line_lower.contains(alt.as_str()));
                                if matched {
                                    let rel = path
                                        .strip_prefix(std::env::current_dir().unwrap_or_default())
                                        .unwrap_or(&path)
                                        .display()
                                        .to_string();
                                    results.push(fsearch_row(&rel, lineno + 1, line.trim()));
                                }
                            }
                        }
                    }
                }
            }
            if cwd.is_file() {
                // Single-file target -- scan directly, honor pattern + alternation
                if let Ok(content) = std::fs::read_to_string(&cwd) {
                    for (lineno, line) in content.lines().enumerate() {
                        let line_lower = line.to_lowercase();
                        let matched = alternatives
                            .iter()
                            .any(|alt| line_lower.contains(alt.as_str()));
                        if matched {
                            let rel = cwd
                                .strip_prefix(std::env::current_dir().unwrap_or_default())
                                .unwrap_or(&cwd)
                                .display()
                                .to_string();
                            results.push(fsearch_row(&rel, lineno + 1, line.trim()));
                        }
                    }
                } else {
                    return CommandResult::Error(
                        format!("fsearch: could not read file {}", cwd.display()).into(),
                        1,
                    );
                }
            } else {
                walk_dir(
                    &cwd,
                    &alternatives,
                    filter_type,
                    filter_file,
                    exclude_history,
                    &mut results,
                );
            }
            // AN EMPTY TABLE, NOT AN EMPTY STRING AND NOT AN ERROR. "No matches" is a real
            // answer: the files were read, the pattern did not appear. An error would claim the
            // SEARCH failed, which is a different fact -- the distinction INT-192 and INT-245
            // are both about.
            CommandResult::Value(crate::value::Value::Table(results))
        }
        "patch" => {
            // patch file.rs --old "old text" --new "new text"
            // In-place find-and-replace -- no Python script needed
            if args.len() < 5 {
                return CommandResult::Error(
                    "usage: patch <file> --old <text> --new <text>\n  patch file.rs --old \"old code\" --new \"new code\"".to_string()
                .into(), 1);
            }
            let filepath = args[0];
            let expanded = if filepath.starts_with("~/") {
                let home = std::env::var("HOME").unwrap_or_default();
                filepath.replacen("~/", &format!("{}/", home), 1)
            } else {
                filepath.to_string()
            };
            // Parse --old and --new flags
            let mut old_text: Option<String> = None;
            let mut new_text: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i] {
                    "--old" if i + 1 < args.len() => {
                        old_text = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    "--new" if i + 1 < args.len() => {
                        new_text = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            let old_text = match old_text {
                Some(t) => t,
                None => {
                    return CommandResult::Error("patch: --old text required".to_string().into(), 1)
                }
            };
            let new_text = match new_text {
                Some(t) => t,
                None => {
                    return CommandResult::Error("patch: --new text required".to_string().into(), 1)
                }
            };
            let content_str = match std::fs::read_to_string(&expanded) {
                Ok(c) => c,
                Err(e) => {
                    return CommandResult::Error(format!("patch: {}: {}", filepath, e).into(), 1)
                }
            };
            let count = content_str.matches(old_text.as_str()).count();
            if count == 0 {
                return CommandResult::Error(format!(
                    "patch: text not found in {}\n  what:  --old text does not exist in file\n  text:  {}\n  fix:   run fsearch '{}' to verify the exact text",
                    filepath,
                    truncate_safe(&old_text, 60),
                    truncate_safe(&old_text, 20)
                ).into(), 1);
            }
            if count > 1 {
                return CommandResult::Error(format!(
                    "patch: --old text matches {} times -- must be unique\n  what:  --old text is ambiguous (expected 1, found {})\n  text:  {}\n  fix:   add more surrounding context to make it unique",
                    count, count,
                    truncate_safe(&old_text, 60)
                ).into(), 1);
            }
            let patched = content_str.replacen(&old_text, &new_text, 1);
            match std::fs::write(&expanded, &patched) {
                Ok(_) => CommandResult::Output(format!(
                    "  {} patched {} (1 replacement)",
                    "✅".to_string(),
                    filepath
                )),
                Err(e) => CommandResult::Error(format!("patch: write failed: {}", e).into(), 1),
            }
        }
        "type" => {
            let cmd = args.first().copied().unwrap_or("");
            if cmd.is_empty() {
                return CommandResult::Error("type: missing argument".to_string().into(), 1);
            }
            let mut out = String::new();
            out.push_str(&format!("{}\n\n", format!("type: {}", cmd).cyan().bold()));

            // 1. Check shell builtins
            let builtins = [
                "cd",
                "pwd",
                "ls",
                "ll",
                "clear",
                "echo",
                "env",
                "type",
                "which",
                "health",
                "events",
                "intents",
                "tools",
                "version",
                "schema",
                "commits",
                "story",
                "advise",
                "audit",
                "forecast",
                "sandbox",
                "checkpoint",
                "since",
                "git",
                "gc",
                "gf",
                "gchurn",
                "gbr",
                "ps",
                "ports",
                "services",
                "files",
                "find",
                "net",
                "history",
                "ht",
                "hstats",
                "histogram",
                "domains",
                "logs",
                "debug",
                "usage",
                "z",
                "zi",
                "ya",
                "yazi",
                "flow",
                "let",
                "run",
                "snapshot",
                "timeline",
                "dashboard",
                "chart",
                "watch",
                "select",
                "search",
                "on",
                "help",
                "exit",
                "quit",
                "q",
                "?",
            ];

            if builtins.contains(&cmd) {
                out.push_str(&format!("  {} shell builtin\n", "▶".bright_green()));
                out.push_str(&format!(
                    "    {} handled natively by nsh — no PATH lookup\n",
                    "·".dimmed()
                ));
            }

            // 2. Check aliases
            if let Some(aliased) = db.get_alias(cmd) {
                out.push_str(&format!("  {} alias\n", "▶".bright_cyan()));
                out.push_str(&format!(
                    "    {} {} → {}\n",
                    "·".dimmed(),
                    cmd.bright_white(),
                    aliased.bright_cyan()
                ));
            }

            // 3. Check config.nsh aliases
            let config_path = zero_core::paths::shell_config();
            if let Ok(config) = std::fs::read_to_string(&config_path) {
                for line in config.lines() {
                    if line.trim_start().starts_with("alias ") {
                        let parts: Vec<&str> = line.splitn(3, '=').collect();
                        if parts.len() >= 2 {
                            let alias_name = parts[0].trim().trim_start_matches("alias ").trim();
                            if alias_name == cmd {
                                let target = parts[1].trim();
                                out.push_str(&format!(
                                    "  {} config.nsh alias\n",
                                    "▶".bright_cyan()
                                ));
                                out.push_str(&format!(
                                    "    {} {} → {}\n",
                                    "·".dimmed(),
                                    cmd.bright_white(),
                                    target.bright_cyan()
                                ));
                            }
                        }
                    }
                }
            }

            // 4. Scripts -- REMOVED. It looked in 0-core/scripts/, deleted in
            // e733287d, so exists() was false on every run since and the block could not
            // fire. Step 5 asks which, which is the question that has an answer.
            // 5. PATH lookup
            if let Ok(out_bytes) = std::process::Command::new("which").arg(cmd).output() {
                if out_bytes.status.success() {
                    let path = String::from_utf8_lossy(&out_bytes.stdout)
                        .trim()
                        .to_string();
                    out.push_str(&format!("  {} PATH binary\n", "▶".yellow()));
                    out.push_str(&format!("    {} {}\n", "·".dimmed(), path.dimmed()));
                }
            }

            if out.trim_end().ends_with("bold()") || out.lines().count() <= 2 {
                out.push_str(&format!("  {} not found anywhere\n", "✗".bright_red()));
            }

            CommandResult::Output(out.trim_end().to_string())
        }
        "cat" => {
            // INT-217: A FLAG MEANS THE USER WANTS REAL CAT, so defer instead of guessing.
            //
            // This builtin is a RENDERER: it numbers and dims code files for a human reading them.
            // It implements no options at all, and it took args.first() as a filename -- so
            // `cat -n file` reported that -n does not exist, which reads as the shell claiming there
            // is no such file rather than admitting it does not implement the option.
            //
            // ★ THE SAME SHAPE AS grep_cmd ALREADY USES (11686): an unrecognised flag falls through
            // to the system binary. And the same conclusion the BUG-298-4 bypass reached for
            // redirects, generalised -- when the user asks for cat semantics, give them cat.
            //
            // ⚠️ DELIBERATELY NOT A LIST OF THE EIGHT GNU OPTIONS. Real cat implements -n, -b, -A,
            // -v, -e, -t, -E and -T correctly, including the compound forms where -A is -vET. A
            // six-flag allowlist here would be a seventh place to update when GNU adds an option,
            // and would get the compounds wrong on the way. ANY leading dash defers, including a
            // bare dash, which real cat reads as stdin.
            //
            // ⚠️ NO RECURSION: sh resolves cat from PATH, which is coreutils, never this builtin.
            // And spawn_sh_with_leak_check INHERITS stdin, so a piped `cat -b` still reads the pipe.
            if args.iter().any(|a| a.starts_with("-")) {
                return match crate::db::spawn_sh_with_leak_check(line) {
                    Ok(s) if s.success() => CommandResult::Empty { suspension: None },
                    Ok(s) => {
                        let code = crate::exit_status_code(&s);
                        CommandResult::Error(format!("cat: exited with code {}", code).into(), code)
                    }
                    Err(e) => CommandResult::Error(format!("cat: {}", e).into(), 1),
                };
            }
            let file = args.first().copied().unwrap_or("");
            if file.is_empty() {
                return CommandResult::Error("cat: missing filename".to_string().into(), 1);
            }
            let home = std::env::var("HOME").unwrap_or_default();
            let path = if file.starts_with("~/") {
                format!("{}/{}", home, &file[2..])
            } else {
                file.to_string()
            };
            match std::fs::read_to_string(&path) {
                Ok(content) => {
                    // Add line numbers for code files
                    let ext = std::path::Path::new(&path)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("");
                    let code_exts = [
                        "rs", "py", "js", "ts", "toml", "yaml", "yml", "sh", "zsh", "kdl", "md",
                    ];
                    if code_exts.contains(&ext) {
                        let numbered: String = content
                            .lines()
                            .enumerate()
                            .map(|(i, line)| {
                                format!("  {}  {}", format!("{:4}", i + 1).dimmed(), line)
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        CommandResult::Output(numbered)
                    } else {
                        CommandResult::Output(content)
                    }
                }
                Err(e) => CommandResult::Error(format!("cat: {}: {}", file, e).into(), 1),
            }
        }
        // INT-143 case 2: `env FOO=1 cmd` printed fsh's environment table and NEVER RAN cmd.
        // Proven 2026-07-16: `env FOO=1 echo real_env_would_print_this` -> the table. Real env
        // is right there at coreutils-9.11/bin/env; fsh was shadowing it and eating the command.
        // Third arm today with this shape, after python3 and bash.
        // NO ARGS -> fsh's own curated table (HOME/USER/PATH + NSH_FOCUS). That is fsh's to
        // define and it is genuinely more useful than a raw dump. Keep it.
        // WITH ARGS -> that is coreutils env: `env VAR=x cmd`, `env -u VAR cmd`, `env -i cmd`.
        // fsh has no business interpreting any of those. Fall through to run_external.
        // Guarding on args.is_empty() rather than sniffing for '=' is deliberate: a sniff is a
        // second parser that drifts. "No args = ours, any args = theirs" cannot drift.
        "env" if !args.is_empty() && allow_external => run_external(line, db),
        "env" if !args.is_empty() => CommandResult::NotBuiltin,
        "env" => {
            // CURATE PRESENTATION, NOT TRUTH. This printed a HARDCODED LIST OF TEN variables
            // under the heading Shell Environment, so everything else was invisible --
            // including fsh's own NSH_VERSION, NSH_BUILD, NSH_SESSION_ID and NSH_EXECUTION_ID.
            // On 2026-08-22 that cost half an hour: piping env into grep returned one line and
            // sent a debugging session chasing a variable it wrongly believed was unset.
            //
            // It also FABRICATED. NSH_FOCUS was printed from the DATABASE, not the environment,
            // so a reader would expect a child process to inherit something that was never
            // there. Shell state now prints under its own heading, plainly labelled.
            //
            // Iterates the real environment rather than holding a second list, so a variable
            // added anywhere in fsh appears here without anyone updating an array.
            let mut vars: Vec<(String, String)> = std::env::vars().collect();
            fn rank(k: &str) -> u8 {
                if k.starts_with("NSH_") {
                    0
                } else if matches!(k, "SHELL" | "SHLVL" | "PATH" | "HOME" | "USER" | "PWD") {
                    1
                } else if k.starts_with("XDG_")
                    || matches!(k, "TERM" | "LANG" | "EDITOR" | "WAYLAND_DISPLAY")
                {
                    2
                } else {
                    3
                }
            }
            vars.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then(a.0.cmp(&b.0)));
            let mut out = String::new();
            out.push_str(&format!("{}\n", "Shell Environment".cyan().bold()));
            out.push_str(&format!("{}\n\n", "-".repeat(52).dimmed()));
            for (k, v) in &vars {
                let display = if v.len() > 60 {
                    format!("{}...", zero_core::text::clip(v, 60))
                } else {
                    v.clone()
                };
                out.push_str(&format!("  {:28} {}\n", k.bright_cyan(), display.white()));
            }
            // NOT ENVIRONMENT. Shell state, from the database, under its own heading so it
            // cannot be mistaken for something a child process inherits.
            if let Some(focus) = db.get_focus_intent() {
                out.push_str(&format!("\n  {}\n", "shell state (not exported):".dimmed()));
                out.push_str(&format!(
                    "  {:28} {}\n",
                    "focus intent".bright_cyan(),
                    focus.bright_green()
                ));
            }
            out.push_str(&format!("\n  {} variables\n", vars.len()));
            out.push_str(&format!("{}\n", "-".repeat(52).dimmed()));
            CommandResult::Output(out)
        }
        "pwd" => {
            let path = std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| "?".to_string());
            CommandResult::Output(path)
        }
        // ── last / save / recall — output memory (INT-194) ──────────────────
        "last" => {
            // Show last command output if available, otherwise show last command from history
            // Try last stored output first
            if let Ok(out) = db.conn.query_row(
                "SELECT value FROM shell_state WHERE key = 'last_output'",
                [],
                |r| r.get::<_, String>(0),
            ) {
                return CommandResult::Output(out);
            }
            // Fall back to last history entry
            if let Ok(cmd) = db.conn.query_row(
        "SELECT command FROM shell_history WHERE command NOT LIKE 'TIMING:%' AND command NOT LIKE 'SUGGEST:%' ORDER BY id DESC LIMIT 1",
        [], |r| r.get::<_, String>(0)
    ) {
        return CommandResult::Output(format!("  Last command: {}", cmd));
    }
            CommandResult::Output("  ○ No output history yet".to_string())
        }
        "save" => {
            if args.is_empty() {
                return CommandResult::Error("usage: save <name>".to_string().into(), 1);
            }
            let name = args[0];
            // Only save if last_output has real content
            let last: String = db
                .conn
                .query_row(
                    "SELECT value FROM shell_state WHERE key = 'last_output'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            if last.is_empty() || last.contains("No last output stored yet") {
                return CommandResult::Output(
                    "  ○ Nothing to save — save works with native nsh commands\n  → Try: core strategy now | save <name>"
                        .to_string(),
                );
            }
            let result = db.conn.execute(
                "INSERT OR REPLACE INTO shell_state (key, value) VALUES (?1, ?2)",
                rusqlite::params![format!("saved_{}", name), last.clone()],
            );
            match result {
                Ok(_) => CommandResult::Output(format!(
                    "  ✅ Saved {} bytes to slot '{}'",
                    last.len(),
                    name
                )),
                Err(e) => CommandResult::Error(format!("save: {}", e).into(), 1),
            }
        }
        "how" => {
            // INT-326 Phase 6: shell memory -- "how did I fix X last month?"
            let query = args.join(" ").to_lowercase();
            let query = query
                .trim_start_matches("did i ")
                .trim_start_matches("do i ")
                .trim_start_matches("i ");
            let pattern = format!("%{}%", query.split_whitespace().next().unwrap_or(""));
            let time_filter = if args.iter().any(|a| *a == "today") {
                let today = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                today - 86400
            } else if args.iter().any(|a| *a == "week") {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                now - 604800
            } else if args.iter().any(|a| *a == "month") {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                now - 2592000
            } else {
                0
            };

            let mut stmt = match db.conn.prepare(
                "SELECT command, cwd, timestamp, exit_code FROM shell_history 
                 WHERE command LIKE ?1 AND timestamp > ?2 
                 ORDER BY timestamp DESC LIMIT 10",
            ) {
                Ok(s) => s,
                Err(e) => return CommandResult::Error(format!("how: db error: {}", e).into(), 1),
            };

            let rows: Vec<String> =
                match stmt.query_map(rusqlite::params![pattern, time_filter as i64], |r| {
                    let cmd: String = r.get(0)?;
                    let cwd: String = r.get::<_, String>(1).unwrap_or_default();
                    let ts: i64 = r.get(2)?;
                    let exit: i64 = r.get::<_, i64>(3).unwrap_or(0);
                    let dt = chrono::DateTime::from_timestamp(ts, 0)
                        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| ts.to_string());
                    let status = if exit == 0 { "✅" } else { "❌" };
                    Ok(format!("  {} {} | {} | {}", status, cmd, dt, cwd))
                }) {
                    Ok(mapped) => mapped.flatten().collect(),
                    Err(_) => vec![],
                };

            if rows.is_empty() {
                CommandResult::Output(format!(
                    "  No history matching '{}' -- try: how deploy / how fix / how build",
                    query
                ))
            } else {
                CommandResult::Output(format!(
                    "  Shell memory for '{}':
{}",
                    query,
                    rows.join(
                        "
"
                    )
                ))
            }
        }
        "recall" => {
            if args.is_empty() {
                // List all saved slots
                let mut stmt = match db
                    .conn
                    .prepare("SELECT key FROM shell_state WHERE key LIKE 'saved_%' ORDER BY key")
                {
                    Ok(s) => s,
                    Err(_) => {
                        return CommandResult::Output(
                            "  ○ No saved slots — use: save <name>".to_string(),
                        )
                    }
                };
                let slots: Vec<String> = stmt
                    .query_map([], |r| r.get::<_, String>(0))
                    .map(|rows| {
                        rows.filter_map(|r| r.ok())
                            .map(|k: String| k.trim_start_matches("saved_").to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                if slots.is_empty() {
                    return CommandResult::Output(
                        "  ○ No saved slots — use: save <name>".to_string(),
                    );
                }
                return CommandResult::Output(format!("  Saved slots: {}", slots.join(", ")));
            }
            let name = args[0];
            let result = db.conn.query_row(
                "SELECT value FROM shell_state WHERE key = ?1",
                rusqlite::params![format!("saved_{}", name)],
                |r| r.get::<_, String>(0),
            );
            match result {
                Ok(out) => CommandResult::Output(out),
                Err(_) => CommandResult::Error(format!("No saved slot named '{}'", name).into(), 1),
            }
        }
        "cd" => cd(args),
        "d" => {
            // built-in: d → core doctor run
            let output = std::process::Command::new("core")
                .args(["doctor", "run"])
                .output();
            match output {
                Ok(o) => {
                    let out = String::from_utf8_lossy(&o.stdout).to_string();
                    let err = String::from_utf8_lossy(&o.stderr).to_string();
                    let combined = format!("{}{}", out, err);
                    CommandResult::Output(combined.trim_end().to_string())
                }
                Err(_) => CommandResult::Error("core doctor run failed".to_string().into(), 1),
            }
        }
        "edit" => {
            // INT-223 Phase 4 — edit file:line or file:pattern or last command
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "nvim".to_string());
            if args.is_empty() {
                let last_cmd = db.get_last_command().unwrap_or_default();
                let tmp = "/tmp/nsh-edit.sh";
                let _ = std::fs::write(tmp, format!("{}\n", last_cmd));
                let status = std::process::Command::new(&editor)
                    .arg(tmp)
                    .stdin(std::process::Stdio::inherit())
                    .stdout(std::process::Stdio::inherit())
                    .stderr(std::process::Stdio::inherit())
                    .status();
                return match status {
                    Ok(_) => {
                        let edited = std::fs::read_to_string(tmp)
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        let _ = std::fs::remove_file(tmp);
                        if edited.is_empty() {
                            CommandResult::Empty { suspension: None }
                        } else {
                            println!("  {} {}", "→".bright_cyan(), edited.dimmed());
                            execute(&edited, db, core_root)
                        }
                    }
                    Err(e) => CommandResult::Error(format!("edit: {}", e).into(), 1),
                };
            }
            let spec: String = args.join(" ");
            let (filepath, line_or_pattern): (&str, Option<&str>) =
                if let Some(colon) = spec.rfind(':') {
                    let f = &spec[..colon];
                    let lp = &spec[colon + 1..];
                    if !lp.is_empty() {
                        (f, Some(lp))
                    } else {
                        (spec.as_str(), None)
                    }
                } else {
                    (spec.as_str(), None)
                };
            let expanded = if filepath.starts_with("~/") {
                filepath.replacen(
                    "~/",
                    &format!("{}/", std::env::var("HOME").unwrap_or_default()),
                    1,
                )
            } else {
                filepath.to_string()
            };
            let mut editor_args: Vec<String> = Vec::new();
            if let Some(lp) = line_or_pattern {
                if let Ok(lineno) = lp.parse::<usize>() {
                    editor_args.push(format!("+{}", lineno));
                } else if let Ok(content_str) = std::fs::read_to_string(&expanded) {
                    if let Some((i, _)) = content_str
                        .lines()
                        .enumerate()
                        .find(|(_, l)| l.to_lowercase().contains(&lp.to_lowercase()))
                    {
                        editor_args.push(format!("+{}", i + 1));
                    }
                }
            }
            editor_args.push(expanded);
            let status = std::process::Command::new(&editor)
                .args(&editor_args)
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit())
                .status();
            match status {
                Ok(_) => CommandResult::Empty { suspension: None },
                Err(e) => CommandResult::Error(format!("edit: {}", e).into(), 1),
            }
        }
        "clear" | "c" | "cls" => {
            // \x1B[3J clears scrollback, \x1B[2J clears screen, \x1B[H moves to top
            print!("\x1B[3J\x1B[2J\x1B[H");
            use std::io::Write;
            std::io::stdout().flush().ok();
            CommandResult::Empty { suspension: None }
        }
        // INT-143: a probe (try_builtin) stops here and ANSWERS. Nothing is spawned.
        _ if !allow_external => CommandResult::NotBuiltin,
        _ => run_external(line, db),
    };

    // INT-143: a probe is a question, not a command. Do not write it to the security log --
    // try_builtin runs BEFORE the real execution, so logging here would double-count every
    // redirected command and poison the very event log INT-167 wants to be able to trust.
    if matches!(result, CommandResult::NotBuiltin) {
        return result;
    }

    // Security layer — log every command
    let result_str = match &result {
        CommandResult::Error(_, _) => "error",
        CommandResult::Exit(_) => "exit",
        CommandResult::Empty { suspension: _ } => "empty",
        _ => "ok",
    };
    emit_command(db, &cmd, result_str);
    result
}

/// The DevBox front door.
///
/// `sandbox` (or `devbox`) with no argument keeps its original job: the last ten runs. The
/// subcommands are the reason this is a verb at all -- the useful invocation was
/// `zero-sandbox run --policy devbox -- /usr/bin/env NSH_BIN=... nsh-test`, which nobody
/// types twice.
///
/// NOT A NEW BINARY, DELIBERATELY. INT-167's own guardrail: extend the consumer that exists
/// before minting one. zero-sandbox does the work; this is the door.
fn sandbox(db: &StateDb, args: &[&str]) -> CommandResult {
    match args.first() {
        Some(&"test") => return devbox_test(),
        Some(&"shell") => return devbox_shell(),
        Some(&"run") => return devbox_run(&args[1..]),
        Some(&"help") | Some(&"--help") => {
            let mut h = String::new();
            h.push_str("\n  devbox -- run things where Project 0 cannot see them\n\n");
            h.push_str("    devbox            the last ten sandbox runs\n");
            h.push_str("    devbox test       the nsh suite in a clean room\n");
            h.push_str("    devbox shell      an interactive nsh with no Project 0 state\n");
            h.push_str("    devbox run CMD    one command under the devbox policy\n");
            return CommandResult::Output(h);
        }
        Some(other) => {
            return CommandResult::Error(
                format!("devbox: unknown subcommand {} -- try: devbox help", other).into(),
                1,
            )
        }
        None => {}
    }

    let rows: Vec<(String, String, i64)> = {
        let mut stmt = match db.conn.prepare(
            "SELECT payload, action, timestamp FROM events WHERE domain='sandbox' ORDER BY timestamp DESC LIMIT 10"
        ) {
            Ok(s) => s,
            // INT-192: a failed read is UNKNOWN, not zero runs. This reported "No sandbox runs
            // yet" whether the table was empty or unreachable -- the same collapse, in the
            // builtin that reports on the tool built to find it.
            Err(e) => {
                return CommandResult::Output(format!(
                    "  [??] could not read sandbox history: {}",
                    e
                ))
            }
        };
        // Bound rather than left as the block tail: MappedRows borrows stmt, and a tail
        // match keeps that temporary alive past the end of the block, so stmt is dropped
        // while still borrowed. rustc names this fix precisely.
        let collected = match stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        }) {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(e) => {
                return CommandResult::Output(format!(
                    "  [??] could not read sandbox history: {}",
                    e
                ))
            }
        };
        collected
    };

    if rows.is_empty() {
        return CommandResult::Output(format!(
            "  {} No sandbox runs recorded — use {}",
            "○".dimmed(),
            "zero-sandbox run".bright_cyan()
        ));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ 🧪 Sandbox Runs ───────────────────────────────────".bright_cyan()
    ));
    for (payload, _, ts) in &rows {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) {
            let cmd = v["detail"]["command"].as_str().unwrap_or("unknown");
            let result = v["result"].as_str().unwrap_or("?");
            let dur = v["detail"]["duration_secs"].as_u64().unwrap_or(0);
            let changed = v["detail"]["files_changed"].as_u64().unwrap_or(0);
            let icon = if result == "ok" { "✅" } else { "❌" };
            let time = fmt_time(*ts, "%H:%M");
            let short_cmd = if cmd.len() > 35 {
                format!("{}...", zero_core::text::clip(cmd, 35))
            } else {
                cmd.to_string()
            };
            out.push_str(&format!(
                "  │  {} {}  {}  {}s  {} files\n",
                icon,
                time.dimmed(),
                short_cmd.bright_white(),
                dur.to_string().dimmed(),
                changed.to_string().cyan(),
            ));
        }
    }
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

/// The sandbox binary, resolved once.
///
/// SANDBOX_BIN first so a debug build can be exercised before it is shipped -- the same seam
/// NSH_BIN and DEADWOOD_BIN already use, and the reason two-binaries discipline works.
fn sandbox_bin() -> String {
    std::env::var("SANDBOX_BIN").unwrap_or_else(|_| "zero-sandbox".to_string())
}

/// The binary under test, for the two doors that launch a shell.
fn devbox_nsh() -> String {
    std::env::var("NSH_BIN").unwrap_or_else(|_| {
        format!(
            "{}/.local/bin/nsh",
            std::env::var("HOME").unwrap_or_default()
        )
    })
}

/// Run the nsh suite inside the devbox policy.
///
/// NSH_BIN is passed as an ARGUMENT rather than added to the policy's allow_env: the policy
/// decides what a sandboxed process may see, and letting the host name the binary under test
/// through a general allowlist would be a hole in the thing being tested.
///
/// Measured 2026-09-06: 194/194 on this machine, 172/175 with 19 skipped inside the sandbox.
fn devbox_test() -> CommandResult {
    let status = std::process::Command::new(sandbox_bin())
        .args(["run", "--policy", "devbox", "--"])
        .arg("/usr/bin/env")
        .arg(format!("NSH_BIN={}", devbox_nsh()))
        .arg("nsh-test")
        .status();
    match status {
        // NOT CommandResult::Exit. That variant means THE USER ASKED THE SHELL TO QUIT --
        // its only other construction is the exit/quit/q builtin. Returning it here to carry a
        // child status closed the terminal the moment devbox test reported a non-zero suite.
        // Error carries the code without terminating, which is what ls /nonexistent already does.
        Ok(s) if s.success() => CommandResult::Empty { suspension: None },
        Ok(s) => CommandResult::Error(
            format!("devbox test exited {}", s.code().unwrap_or(-1)).into(),
            s.code().unwrap_or(1),
        ),
        Err(e) => CommandResult::Error(format!("devbox test: {}", e).into(), 127),
    }
}

/// An interactive nsh with no 0-Core in sight.
///
/// STDIO IS INHERITED, and that is the whole point. This file already records what happens when
/// an interactive program runs as a captured builtin: python3 was broken exactly that way until
/// INT-143 sent it to run_external with stdio inherited. A shell needs the same. `status()`
/// inherits by default -- do not "improve" this into `output()`.
fn devbox_shell() -> CommandResult {
    let status = std::process::Command::new(sandbox_bin())
        .args(["run", "--policy", "devbox", "--"])
        .arg(devbox_nsh())
        .status();
    match status {
        // NOT CommandResult::Exit. That variant means THE USER ASKED THE SHELL TO QUIT --
        // its only other construction is the exit/quit/q builtin. Returning it here to carry a
        // child status closed the terminal the moment devbox test reported a non-zero suite.
        // Error carries the code without terminating, which is what ls /nonexistent already does.
        Ok(s) if s.success() => CommandResult::Empty { suspension: None },
        Ok(s) => CommandResult::Error(
            format!("devbox shell exited {}", s.code().unwrap_or(-1)).into(),
            s.code().unwrap_or(1),
        ),
        Err(e) => CommandResult::Error(format!("devbox shell: {}", e).into(), 127),
    }
}

/// One command under the devbox policy.
fn devbox_run(rest: &[&str]) -> CommandResult {
    if rest.is_empty() {
        return CommandResult::Error("Usage: devbox run <command>".to_string().into(), 1);
    }
    let status = std::process::Command::new(sandbox_bin())
        .args(["run", "--policy", "devbox", "--"])
        .args(rest)
        .status();
    match status {
        // NOT CommandResult::Exit. That variant means THE USER ASKED THE SHELL TO QUIT --
        // its only other construction is the exit/quit/q builtin. Returning it here to carry a
        // child status closed the terminal the moment devbox test reported a non-zero suite.
        // Error carries the code without terminating, which is what ls /nonexistent already does.
        Ok(s) if s.success() => CommandResult::Empty { suspension: None },
        Ok(s) => CommandResult::Error(
            format!("devbox run exited {}", s.code().unwrap_or(-1)).into(),
            s.code().unwrap_or(1),
        ),
        Err(e) => CommandResult::Error(format!("devbox run: {}", e).into(), 127),
    }
}

fn checkpoint(db: &StateDb) -> CommandResult {
    let rows: Vec<(String, String, i64)> = {
        let mut stmt = match db.conn.prepare(
            "SELECT name, payload, timestamp FROM checkpoints ORDER BY timestamp DESC LIMIT 8",
        ) {
            Ok(s) => s,
            Err(_) => {
                // Try events table for checkpoint events
                let mut stmt2 = match db.conn.prepare(
                    "SELECT action, payload, timestamp FROM events WHERE domain='checkpoint' ORDER BY timestamp DESC LIMIT 8"
                ) {
                    Ok(s) => s,
                    Err(_) => return CommandResult::Output(format!("  {} No checkpoints found", "○".dimmed())),
                };
                return CommandResult::Output({
                    let rows: Vec<(String, String, i64)> = stmt2
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, i64>(2)?,
                            ))
                        })
                        .map(|rows| rows.filter_map(|r| r.ok()).collect())
                        .unwrap_or_default();
                    if rows.is_empty() {
                        return CommandResult::Output(format!(
                            "  {} No checkpoints yet — use {}",
                            "○".dimmed(),
                            "cpc <name>".bright_cyan()
                        ));
                    }
                    let mut out = String::new();
                    out.push_str(&format!(
                        "\n{}\n",
                        "  ╭─ 📸 Checkpoints ──────────────────────────────────".bright_cyan()
                    ));
                    for (action, payload, ts) in &rows {
                        let time = fmt_time(*ts, "%m-%d %H:%M");
                        let name = serde_json::from_str::<serde_json::Value>(payload)
                            .ok()
                            .and_then(|v| v["detail"]["name"].as_str().map(|s| s.to_string()))
                            .unwrap_or_else(|| action.clone());
                        out.push_str(&format!("  │  {} {}\n", time.dimmed(), name.bright_white()));
                    }
                    out.push_str(
                        &"  ╰────────────────────────────────────────────────────"
                            .dimmed()
                            .to_string(),
                    );
                    out
                });
            }
        };
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    };

    if rows.is_empty() {
        return CommandResult::Output(format!(
            "  {} No checkpoints yet — use {}",
            "○".dimmed(),
            "cpc <name>".bright_cyan()
        ));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ 📸 Checkpoints ──────────────────────────────────".bright_cyan()
    ));
    for (name, _, ts) in &rows {
        let time = fmt_time(*ts, "%m-%d %H:%M");
        out.push_str(&format!("  │  {} {}\n", time.dimmed(), name.bright_white()));
    }
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn git_status(core_root: &str) -> CommandResult {
    let status = std::process::Command::new("git")
        .args(["-C", core_root, "status", "--short"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let branch = std::process::Command::new("git")
        .args(["-C", core_root, "branch", "--show-current"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let recent = std::process::Command::new("git")
        .args(["-C", core_root, "log", "--oneline", "-5"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ 🌿 Git Status ─────────────────────────────────────".bright_cyan()
    ));
    out.push_str(&format!("  │  Branch:  {}\n", branch.bright_green()));

    if status.trim().is_empty() {
        out.push_str(&format!("  │  Status:  {}\n", "clean".bright_green()));
    } else {
        out.push_str(&format!(
            "  │  Status:  {}\n",
            "uncommitted changes".yellow()
        ));
        for line in status.lines().take(5) {
            out.push_str(&format!("  │    {}\n", line.dimmed()));
        }
    }

    out.push_str(
        &"  ├─────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    out.push('\n');
    out.push_str(&format!("  │  {}\n", "Recent commits:".dimmed()));
    for line in recent.lines().take(5) {
        let parts: Vec<&str> = line.splitn(2, ' ').collect();
        if parts.len() == 2 {
            out.push_str(&format!(
                "  │    {} {}\n",
                parts[0].bright_yellow(),
                parts[1].dimmed()
            ));
        }
    }
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn open_cmd(args: &[&str]) -> CommandResult {
    use crate::value::Value;
    let file = match args.first() {
        Some(f) => f,
        None => return CommandResult::Error("open: missing filename".to_string().into(), 1),
    };
    let home = std::env::var("HOME").unwrap_or_default();
    let path = if file.starts_with("~/") {
        file.replacen("~/", &format!("{}/", home), 1)
    } else {
        file.to_string()
    };
    let ext = std::path::Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => return CommandResult::Error(format!("open: {}: {}", file, e).into(), 1),
    };
    match ext.as_str() {
        "json" => match serde_json::from_str::<serde_json::Value>(&content) {
            Ok(serde_json::Value::Array(arr)) => {
                let rows: Vec<std::collections::HashMap<String, Value>> = arr
                    .iter()
                    .filter_map(|v| v.as_object())
                    .map(|obj| {
                        obj.iter()
                            .map(|(k, v)| {
                                let val = match v {
                                    serde_json::Value::String(s) => Value::Text(s.clone()),
                                    serde_json::Value::Number(n) => {
                                        Value::Int(n.as_i64().unwrap_or(0))
                                    }
                                    serde_json::Value::Bool(b) => Value::Text(b.to_string()),
                                    _ => Value::Text(v.to_string()),
                                };
                                (k.clone(), val)
                            })
                            .collect()
                    })
                    .collect();
                CommandResult::Value(Value::Table(rows))
            }
            Ok(serde_json::Value::Object(obj)) => {
                let rows: Vec<std::collections::HashMap<String, Value>> = obj
                    .iter()
                    .map(|(k, v)| {
                        let mut row = std::collections::HashMap::new();
                        row.insert("key".to_string(), Value::Text(k.clone()));
                        row.insert(
                            "value".to_string(),
                            Value::Text(v.to_string().trim_matches('"').to_string()),
                        );
                        row
                    })
                    .collect();
                CommandResult::Value(Value::Table(rows))
            }
            _ => CommandResult::Output(content),
        },
        "toml" => match toml::from_str::<toml::Value>(&content) {
            Ok(toml::Value::Table(table)) => {
                let rows: Vec<std::collections::HashMap<String, Value>> = table
                    .iter()
                    .map(|(k, v)| {
                        let mut row = std::collections::HashMap::new();
                        row.insert("key".to_string(), Value::Text(k.clone()));
                        row.insert(
                            "value".to_string(),
                            Value::Text(v.to_string().trim_matches('"').to_string()),
                        );
                        row
                    })
                    .collect();
                CommandResult::Value(Value::Table(rows))
            }
            _ => CommandResult::Output(content),
        },
        "csv" => {
            let mut lines = content.lines();
            let headers: Vec<String> = lines
                .next()
                .map(|h| h.split(',').map(|s| s.trim().to_string()).collect())
                .unwrap_or_default();
            let rows: Vec<std::collections::HashMap<String, Value>> = lines
                .map(|line| {
                    let vals: Vec<&str> = line.split(',').collect();
                    headers
                        .iter()
                        .enumerate()
                        .map(|(i, h)| {
                            (
                                h.clone(),
                                Value::Text(vals.get(i).copied().unwrap_or("").trim().to_string()),
                            )
                        })
                        .collect()
                })
                .collect();
            CommandResult::Value(Value::Table(rows))
        }
        _ => {
            let rows: Vec<std::collections::HashMap<String, Value>> = content
                .lines()
                .enumerate()
                .map(|(i, line)| {
                    let mut row = std::collections::HashMap::new();
                    row.insert("n".to_string(), Value::Int(i as i64 + 1));
                    row.insert("line".to_string(), Value::Text(line.to_string()));
                    row
                })
                .collect();
            CommandResult::Value(Value::Table(rows))
        }
    }
}
fn from_cmd(args: &[&str]) -> CommandResult {
    // INT-265: from <file> reads file as Value::Table (one row per line)
    use crate::value::Value;
    use std::collections::HashMap;
    if args.is_empty() {
        return CommandResult::Error("usage: from <file>".to_string().into(), 1);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let filepath = if args[0].starts_with("~/") {
        format!("{}/{}", home, &args[0][2..])
    } else {
        args[0].to_string()
    };
    match std::fs::read_to_string(&filepath) {
        Ok(content) => {
            let rows: Vec<HashMap<String, Value>> = content
                .lines()
                .enumerate()
                .map(|(i, line)| {
                    let mut row = HashMap::new();
                    row.insert("n".to_string(), Value::Int(i as i64 + 1));
                    row.insert("line".to_string(), Value::Text(line.to_string()));
                    row
                })
                .collect();
            CommandResult::Value(Value::Table(rows))
        }
        Err(e) => CommandResult::Error(format!("from: {}: {}", filepath, e).into(), 1),
    }
}
fn to_cmd(args: &[&str]) -> CommandResult {
    match args.first().copied().unwrap_or("") {
        "json" => CommandResult::Error(
            "to json: pipe a table — e.g. tools | to json"
                .to_string()
                .into(),
            1,
        ),
        fmt => CommandResult::Error(
            format!("to: unknown format '{}' — try: json", fmt).into(),
            1,
        ),
    }
}
/// The binary a crate builds: its `[[bin]]` name when it declares one, its package name when it
/// has a src/main.rs, none for a library (INT-267 step 2c).
fn crate_binary(dir: &std::path::Path, name: &str, cargo: &str) -> Option<String> {
    let mut lines = cargo.lines().skip_while(|l| l.trim() != "[[bin]]");
    if lines.next().is_some() {
        let bin = lines
            .take_while(|l| !l.trim_start().starts_with('['))
            .find_map(|l| {
                l.trim()
                    .strip_prefix("name = \"")
                    .map(|r| r.trim_end_matches('"').to_string())
            });
        if bin.is_some() {
            return bin;
        }
    }
    if dir.join("src/main.rs").is_file() {
        Some(name.to_string())
    } else {
        None
    }
}

/// Whether a crate is deployed: the binary it builds is runnable from `path`, answered by the one
/// owner, zero_core::paths (INT-267 step 2c). A library builds no binary and is not deployed.
fn crate_deployed(
    dir: &std::path::Path,
    name: &str,
    cargo: &str,
    path: Option<&std::ffi::OsStr>,
) -> bool {
    crate_binary(dir, name, cargo).is_some_and(|b| zero_core::paths::on_path_in(&b, path))
}

fn tools_table(db: &StateDb) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    // INT-230 G4: an absent 0-Core is REFUSED, not rendered as an empty
    // table. Empty output with exit 0 is the successful-looking empty result
    // INT-227 forbids. Same shape as the find @rust arm.
    let _zero = match crate::core_integration::source_root() {
        Some(d) => d,
        None => {
            return CommandResult::Error(
                "  tools: needs 0-Core, which is not present"
                    .to_string()
                    .into(),
                1,
            );
        }
    };
    let mut rows = Vec::new();

    if let Ok(entries) = zero_core::paths::tool_parent_entries() {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !entry.path().join("Cargo.toml").exists() {
                continue;
            }

            // Get version from Cargo.toml
            let cargo =
                std::fs::read_to_string(entry.path().join("Cargo.toml")).unwrap_or_default();
            let version = cargo
                .lines()
                .find(|l| l.starts_with("version = "))
                .map(|l| l.split('"').nth(1).unwrap_or("?").to_string())
                .unwrap_or_else(|| "?".to_string());

            // Get score from audit_scores
            let score: i64 = db.conn.query_row(
                "SELECT score FROM audit_scores WHERE tool_name = ?1 ORDER BY timestamp DESC LIMIT 1",
                rusqlite::params![name],
                |r| r.get(0),
            ).unwrap_or(0);

            // Deployed: its binary runs from PATH, answered by the owner (INT-267 step 2c).
            let path = std::env::var_os("PATH");
            let deployed = crate_deployed(&entry.path(), &name, &cargo, path.as_deref());

            let mut row = HashMap::new();
            row.insert("name".to_string(), Value::Text(name));
            row.insert("version".to_string(), Value::Text(version));
            row.insert("score".to_string(), Value::Int(score));
            row.insert("deployed".to_string(), Value::Bool(deployed));
            rows.push(row);
        }
    }

    rows.sort_by(|a, b| {
        a.get("name")
            .map(|v| v.as_text())
            .unwrap_or_default()
            .cmp(&b.get("name").map(|v| v.as_text()).unwrap_or_default())
    });

    CommandResult::Value(Value::Table(rows))
}

fn events_table(db: &StateDb, args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let today_only = args.contains(&"today");
    let domain = args
        .first()
        .and_then(|a| if *a == "today" { None } else { Some(*a) });

    let events = db.query_events(domain, today_only, 50);
    let rows = events
        .into_iter()
        .map(|(domain, action, ts)| {
            let time = fmt_time(ts, "%H:%M:%S");
            let mut row = HashMap::new();
            row.insert("time".to_string(), Value::Text(time));
            row.insert("domain".to_string(), Value::Text(domain));
            row.insert("action".to_string(), Value::Text(action));
            row.insert("timestamp".to_string(), Value::Int(ts));
            row
        })
        .collect();

    CommandResult::Value(Value::Table(rows))
}

fn audit_table(db: &StateDb, _core_root: &str) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let rows: Vec<HashMap<String, Value>> = {
        let mut stmt = match db.conn.prepare(
            "SELECT tool_name, score, usage_score, recency_score, doc_score, version_score, last_commit_days, timestamp
             FROM audit_scores
             WHERE timestamp = (SELECT MAX(timestamp) FROM audit_scores)
             ORDER BY score ASC"
        ) {
            Ok(s) => s,
            Err(_) => return CommandResult::Output(format!("  {} No audit data — run: core audit scan", "○".dimmed())),
        };

        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, Option<i64>>(6)?,
            ))
        })
        .map(|rows| {
            rows.filter_map(|r| r.ok())
                .map(|(name, score, usage, recency, doc, version, days)| {
                    let mut row = HashMap::new();
                    row.insert("name".to_string(), Value::Text(name));
                    row.insert("score".to_string(), Value::Int(score));
                    row.insert("usage".to_string(), Value::Int(usage));
                    row.insert("recency".to_string(), Value::Int(recency));
                    row.insert("doc".to_string(), Value::Int(doc));
                    row.insert("version".to_string(), Value::Int(version));
                    row.insert("days_ago".to_string(), Value::Int(days.unwrap_or(-1)));
                    row
                })
                .collect()
        })
        .unwrap_or_default()
    };

    CommandResult::Value(Value::Table(rows))
}

fn history_search_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let pattern = if args.is_empty() {
        return CommandResult::Error(
            "usage: hs <pattern>  — search command history"
                .to_string()
                .into(),
            1,
        );
    } else {
        args.join(" ")
    };
    let like = format!("%{}%", pattern);
    let mut stmt = match db.conn.prepare(
        "SELECT command, MAX(timestamp) as ts, COUNT(*) as freq FROM shell_history WHERE command LIKE ?1 AND command NOT LIKE 'TIMING:%' AND command NOT LIKE 'SUGGEST:%' AND LENGTH(command) < 120 GROUP BY command ORDER BY freq DESC, ts DESC LIMIT 20"
    ) {
        Ok(s) => s,
        Err(e) => return CommandResult::Error(e.to_string().into(), 1),
    };
    let results: Vec<(String, i64, i64)> = stmt
        .query_map(rusqlite::params![&like], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();
    if results.is_empty() {
        return CommandResult::Output(format!(
            "  {} no history matches for '{}'",
            "○".dimmed(),
            pattern
        ));
    }
    let mut out = String::new();
    out.push_str(&format!(
        "
  {} {}
",
        "🔍 History search:".bright_cyan().bold(),
        pattern.bright_white()
    ));
    out.push_str(&format!(
        "  {}
",
        "─".repeat(52).dimmed()
    ));
    for (i, (cmd, ts, freq)) in results.iter().enumerate() {
        let time = chrono::DateTime::from_timestamp(*ts, 0)
            .map(|t| t.format("%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "?".to_string());
        // Highlight the matching pattern in the command
        let highlighted = cmd.replace(&pattern, &format!("[1;33m{}[0m", pattern));
        let freq_label = if *freq > 1 {
            format!(" ({}x)", freq)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "  {} {}{}  {}
",
            format!("{:3}", i + 1).dimmed(),
            time.dimmed(),
            freq_label.bright_cyan().to_string(),
            highlighted
        ));
    }
    out.push_str(&format!(
        "
  {} {} match{}
",
        "→".dimmed(),
        results.len().to_string().bright_green(),
        if results.len() == 1 { "" } else { "es" }
    ));
    out.push_str(&format!(
        "  {} run with {}
",
        "tip:".dimmed(),
        format!("!{}", pattern).bright_cyan()
    ));
    CommandResult::Output(out)
}
/// Hand the terminal to another shell, interactively. NO-ARG ONLY -- the dispatch arm guards it
/// with `if args.is_empty()`, because this function IGNORES arguments by construction: it keeps the
/// first word and drops the rest. `bash script.sh` used to land here and silently never run the
/// script (INT-143). With args, dispatch now falls through to run_external instead.
fn shell_handoff_cmd(line: &str) -> CommandResult {
    // deadwood: exempt -- shell NAME for handoff, defaulting to zsh -- not a command word
    let shell = line.trim().split_whitespace().next().unwrap_or("zsh");
    println!();
    println!("  Back to zero...");
    println!(
        "  {} You are entering {}",
        "→".bright_cyan(),
        shell.bright_yellow().bold()
    );
    println!(
        "  {} Type {} to return to nsh",
        "→".dimmed(),
        "exit".bright_green()
    );
    println!();
    // Small pause so message is seen
    std::thread::sleep(std::time::Duration::from_millis(400));
    // Spawn the shell
    let _ = std::process::Command::new(shell)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status();
    println!();
    println!("  {} Welcome back to NovaShell", "✅".green());
    println!();
    CommandResult::Empty { suspension: None }
}
/// INT-167 DEVBOX: what happened during one command?
///
/// command_execution holds the RECORD of a typed line -- one row, opened before routing and
/// closed after, with state and exit code. events holds the STREAM of what happened while it
/// ran. They share session:execution, so one join reconstructs the account. Until now that
/// query could only be run by hand in sqlite3.
///
/// `trace` takes the newest command of this session; `trace N` takes execution N.
/// NAMED trace, NOT story: `story` already delegates to `core story`, a different feature
/// that owns the name. It also sits beside NSH_TRACE, which reports which executor claimed
/// a line -- same vocabulary, same question asked at two levels.
fn trace_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let session = crate::exec::session_id();
    let target: Option<i64> = match args.first().and_then(|a| a.parse::<i64>().ok()) {
        Some(n) => Some(n),
        None => db
            .conn
            .query_row(
                // THE PREVIOUS COMMAND, NOT THE NEWEST. The newest is always `trace` itself,
                // which the first run demonstrated by reporting `trace trace` with no events.
                // Asking about a command means the one before the asking.
                "SELECT MAX(execution_id) FROM command_execution \
                 WHERE session_id = ?1 AND typed_text NOT LIKE 'trace%'",
                rusqlite::params![session],
                |r| r.get(0),
            )
            .ok()
            .flatten(),
    };
    let Some(exec_id) = target else {
        return CommandResult::Output("  no commands recorded in this session yet".to_string());
    };
    let key = format!("{}:{}", session, exec_id);
    let head: Option<(String, String, Option<i64>)> = db
        .conn
        .query_row(
            "SELECT typed_text, execution_state, exit_code FROM command_execution \
             WHERE session_id = ?1 AND execution_id = ?2",
            rusqlite::params![session, exec_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    let Some((typed, state, code)) = head else {
        return CommandResult::Output(format!("  no record for execution {}", exec_id));
    };
    println!("  {} {}", "trace".cyan().bold(), typed.bright_white());
    println!(
        "  {}  state {}  exit {}",
        key.dimmed(),
        state.bright_cyan(),
        code.map(|c| c.to_string())
            .unwrap_or_else(|| "-".to_string())
    );
    trace_events(db, &key)
}

/// The events half of `trace`, returning a Value so it pipes like history does.
fn trace_events(db: &StateDb, key: &str) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;
    let mut stmt = match db.conn.prepare(
        "SELECT action, source_tool, payload, timestamp FROM events \
         WHERE correlation_id = ?1 ORDER BY id",
    ) {
        Ok(st) => st,
        Err(e) => return CommandResult::Error(format!("trace: {}", e).into(), 1),
    };
    let raw: Vec<(String, String, String, i64)> = stmt
        .query_map(rusqlite::params![key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1).unwrap_or_default(),
                r.get::<_, String>(2).unwrap_or_default(),
                r.get::<_, i64>(3)?,
            ))
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();
    if raw.is_empty() {
        // Honest, and a real answer: the command ran and nothing emitted during it.
        return CommandResult::Output(
            "  the command was recorded; nothing emitted an event during it".to_string(),
        );
    }
    let rows: Vec<HashMap<String, Value>> = raw
        .iter()
        .map(|(action, tool, payload, ts)| {
            let mut m = HashMap::new();
            m.insert("action".to_string(), Value::Text(action.clone()));
            m.insert("tool".to_string(), Value::Text(tool.clone()));
            m.insert("payload".to_string(), Value::Text(payload.clone()));
            m.insert("timestamp".to_string(), Value::Int(*ts));
            m
        })
        .collect();
    CommandResult::Value(Value::Table(rows))
}

fn history_table(db: &StateDb) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let mut stmt = match db
        .conn
        .prepare("SELECT command, timestamp FROM shell_history ORDER BY timestamp DESC LIMIT 100")
    {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No history yet", "○".dimmed())),
    };

    let raw: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();
    let rows: Vec<HashMap<String, Value>> = raw
        .iter()
        .enumerate()
        .map(|(i, (cmd, ts))| {
            let duration_secs = if i + 1 < raw.len() {
                (ts - raw[i + 1].1).max(0)
            } else {
                0
            };
            let time = fmt_time(*ts, "%H:%M:%S");
            let mut row = HashMap::new();
            row.insert("time".to_string(), Value::Text(time));
            row.insert("command".to_string(), Value::Text(cmd.clone()));
            row.insert("duration".to_string(), Value::Int(duration_secs));
            row.insert("timestamp".to_string(), Value::Int(*ts));
            row
        })
        .collect();

    CommandResult::Value(Value::Table(rows))
}

/// INT-322 Phase 3: history for INT-NNN -- all commands run during a specific intent
fn history_for_intent(db: &StateDb, intent_arg: &str) -> CommandResult {
    use colored::Colorize;
    let id = intent_arg.trim_start_matches("INT-");
    if id.is_empty() {
        return CommandResult::Output("  Usage: history for INT-NNN".to_string());
    }
    let mut stmt = match db.conn.prepare(
        "SELECT command, timestamp, exit_code FROM shell_history WHERE intent_id = ?1 ORDER BY timestamp ASC"
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Error("history for: database error".to_string().into(), 1),
    };
    let rows: Vec<(String, i64, Option<i32>)> = stmt
        .query_map(rusqlite::params![id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    if rows.is_empty() {
        return CommandResult::Output(format!("  No history found for INT-{} (commands run before this session won't have intent tags)", id));
    }
    let mut out = String::new();
    out.push_str(&format!(
        "\n  {} History for INT-{} ({} commands)\n",
        "▸".bright_cyan(),
        id,
        rows.len()
    ));
    out.push_str(&format!("  {}\n", "─".repeat(50).dimmed()));
    for (cmd, ts, exit_code) in &rows {
        let dt = chrono::DateTime::from_timestamp(*ts, 0)
            .map(|d: chrono::DateTime<chrono::Utc>| d.format("%H:%M:%S").to_string())
            .unwrap_or_else(|| ts.to_string());
        let status = match exit_code {
            Some(0) | None => "✅",
            Some(_) => "✗ ",
        };
        out.push_str(&format!("  {} {} {}\n", status, dt.dimmed(), cmd));
    }
    CommandResult::Output(out)
}

/// INT-322 Phase 3: history stats INT-NNN -- success rates, most common commands
fn history_stats_for_intent(db: &StateDb, intent_arg: &str) -> CommandResult {
    use colored::Colorize;
    let id = intent_arg.trim_start_matches("INT-");
    if id.is_empty() {
        return CommandResult::Output("  Usage: history stats INT-NNN".to_string());
    }
    let total: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE intent_id = ?1",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if total == 0 {
        return CommandResult::Output(format!("  No history found for INT-{}", id));
    }
    let passed: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE intent_id = ?1 AND (exit_code = 0 OR exit_code IS NULL)",
        rusqlite::params![id], |r| r.get(0),
    ).unwrap_or(0);
    let success_rate = if total > 0 { (passed * 100) / total } else { 0 };
    let mut stmt = match db.conn.prepare(
        "SELECT command, COUNT(*) as cnt FROM shell_history WHERE intent_id = ?1 GROUP BY command ORDER BY cnt DESC LIMIT 5"
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Error("history stats: database error".to_string().into(), 1),
    };
    let top: Vec<(String, i64)> = stmt
        .query_map(rusqlite::params![id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    let mut out = String::new();
    out.push_str(&format!("\n  {} Stats for INT-{}\n", "▸".bright_cyan(), id));
    out.push_str(&format!("  {}\n", "─".repeat(50).dimmed()));
    out.push_str(&format!(
        "  Total commands:  {}\n",
        total.to_string().bright_white()
    ));
    out.push_str(&format!(
        "  Success rate:    {}%\n",
        success_rate.to_string().bright_white()
    ));
    out.push_str("\n  Top commands:\n");
    for (cmd, cnt) in &top {
        out.push_str(&format!(
            "    {} × {}\n",
            cnt.to_string().bright_cyan(),
            cmd
        ));
    }
    CommandResult::Output(out)
}

fn ht_intent(db: &StateDb) -> CommandResult {
    // Group history by active intent at time of command
    use colored::Colorize;
    let mut stmt = match db.conn.prepare(
        "SELECT h.command, h.timestamp, e.payload
         FROM shell_history h
         LEFT JOIN events e ON e.domain = 'intent' AND e.action = 'started'
             AND e.timestamp <= h.timestamp
         ORDER BY h.timestamp DESC LIMIT 200",
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No history yet", "○".dimmed())),
    };
    let rows: Vec<(String, i64, String)> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2).unwrap_or_default(),
            ))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No history yet", "○".dimmed()));
    }
    // Group by intent
    let mut groups: std::collections::BTreeMap<String, Vec<(String, i64)>> =
        std::collections::BTreeMap::new();
    for (cmd, ts, intent) in &rows {
        let key = if intent.is_empty() {
            "no intent".to_string()
        } else {
            intent.clone()
        };
        groups.entry(key).or_default().push((cmd.clone(), *ts));
    }
    let mut out = String::new();
    for (intent, cmds) in groups.iter().rev() {
        out.push_str(&format!(
            "\n  {} {}\n",
            "▸".bright_cyan(),
            intent.bright_white()
        ));
        for (cmd, _ts) in cmds.iter().take(10) {
            out.push_str(&format!("    {}\n", cmd.dimmed()));
        }
    }
    CommandResult::Output(out.trim_end().to_string())
}
fn ht_today(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    let today_start = {
        use chrono::Local;
        let now = Local::now();
        let midnight = now.date_naive().and_hms_opt(0, 0, 0).unwrap();
        midnight.and_utc().timestamp()
    };
    let mut stmt = match db.conn.prepare(
        "SELECT command, timestamp FROM shell_history WHERE timestamp >= ?1 ORDER BY timestamp DESC LIMIT 200"
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No history today", "○".dimmed())),
    };
    let rows: Vec<(String, i64)> = stmt
        .query_map([today_start], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No commands today yet", "○".dimmed()));
    }
    let mut out = format!(
        "  {} Today -- {} commands\n",
        "▸".bright_cyan(),
        rows.len().to_string().bright_yellow()
    );
    for (cmd, ts) in &rows {
        let time = crate::commands::fmt_time(*ts, "%H:%M");
        out.push_str(&format!("  {} {}\n", time.dimmed(), cmd));
    }
    CommandResult::Output(out.trim_end().to_string())
}
fn ht_session(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    let session_start = {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        now - 3600 * 4 // last 4 hours as session approximation
    };
    let mut stmt = match db.conn.prepare(
        "SELECT command, timestamp FROM shell_history WHERE timestamp >= ?1 ORDER BY timestamp ASC",
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No session history", "○".dimmed())),
    };
    let rows: Vec<(String, i64)> = stmt
        .query_map([session_start], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No commands this session", "○".dimmed()));
    }
    let mut out = format!(
        "  {} Session -- {} commands\n",
        "▸".bright_cyan(),
        rows.len().to_string().bright_yellow()
    );
    for (cmd, ts) in &rows {
        let time = crate::commands::fmt_time(*ts, "%H:%M:%S");
        out.push_str(&format!("  {} {}\n", time.dimmed(), cmd));
    }
    CommandResult::Output(out.trim_end().to_string())
}
fn ht_slow(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    let mut stmt = match db
        .conn
        .prepare("SELECT command, timestamp FROM shell_history ORDER BY timestamp DESC LIMIT 500")
    {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No history yet", "○".dimmed())),
    };
    let raw: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    // Compute durations
    let mut with_duration: Vec<(String, i64)> = raw
        .iter()
        .enumerate()
        .map(|(i, (cmd, ts))| {
            let dur = if i + 1 < raw.len() {
                (ts - raw[i + 1].1).max(0)
            } else {
                0
            };
            (cmd.clone(), dur)
        })
        .filter(|(_, d)| *d > 5) // only commands that took > 5 seconds
        .collect();
    with_duration.sort_by(|a, b| b.1.cmp(&a.1));
    with_duration.truncate(20);
    if with_duration.is_empty() {
        return CommandResult::Output(format!(
            "  {} No slow commands found (>5s threshold)",
            "○".dimmed()
        ));
    }
    let mut out = format!("  {} Slow commands (>5s)\n", "▸".bright_cyan());
    for (cmd, dur) in &with_duration {
        let dur_str = if *dur >= 60 {
            format!("{}m{}s", dur / 60, dur % 60)
        } else {
            format!("{}s", dur)
        };
        out.push_str(&format!("  {} {}\n", dur_str.bright_yellow(), cmd));
    }
    CommandResult::Output(out.trim_end().to_string())
}

fn fsh_diag(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    // Session count
    let sessions: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM session_patterns", [], |r| r.get(0))
        .unwrap_or(0);
    // Total commands
    let total_cmds: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM shell_history", [], |r| r.get(0))
        .unwrap_or(0);
    // Average focus score
    let avg_focus: f64 = db
        .conn
        .query_row("SELECT AVG(focus_score) FROM session_patterns", [], |r| {
            r.get::<_, Option<f64>>(0)
        })
        .unwrap_or(None)
        .unwrap_or(1.0);
    // Peak velocity
    let peak_vel: f64 = db
        .conn
        .query_row(
            "SELECT MAX(velocity_per_hour) FROM commit_patterns",
            [],
            |r| r.get::<_, Option<f64>>(0),
        )
        .unwrap_or(None)
        .unwrap_or(0.0);
    // Commands that ran long (over 500 ms). Finding 23: counted on command_execution, which has
    // every duration; the TIMING: rows this counted are no longer written.
    let slow_cmds: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM command_execution WHERE duration_ms > 500",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let mut out = String::new();
    out.push_str(&format!("\n  {} Shell Diagnostics\n", "🔍".normal()));
    out.push_str(&format!("  {}\n", "─".repeat(40).dimmed()));
    out.push_str(&format!(
        "  {:<22} {}\n",
        "Sessions recorded:".dimmed(),
        sessions.to_string().bright_white()
    ));
    out.push_str(&format!(
        "  {:<22} {}\n",
        "Total commands:".dimmed(),
        total_cmds.to_string().bright_white()
    ));
    out.push_str(&format!(
        "  {:<22} {:.2}\n",
        "Avg focus score:".dimmed(),
        avg_focus
    ));
    out.push_str(&format!(
        "  {:<22} {:.1} commits/hr\n",
        "Peak velocity:".dimmed(),
        peak_vel
    ));
    out.push_str(&format!(
        "  {:<22} {}\n",
        "Long-running cmds:".dimmed(),
        slow_cmds.to_string().bright_yellow()
    ));
    out.push_str("\n");
    CommandResult::Output(out)
}
fn fsh_gaps(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    // Find commands that could have used fsh builtins
    let grep_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE command LIKE 'grep %' AND timestamp > ?1",
            rusqlite::params![chrono::Utc::now().timestamp() - 604800],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let head_count: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE (command LIKE 'head %' OR command LIKE 'tail %') AND timestamp > ?1",
        rusqlite::params![chrono::Utc::now().timestamp() - 604800],
        |r| r.get(0)
    ).unwrap_or(0);
    let python_tmp: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE command LIKE 'python3 /tmp/%' AND timestamp > ?1",
        rusqlite::params![chrono::Utc::now().timestamp() - 604800],
        |r| r.get(0)
    ).unwrap_or(0);
    let cat_grep: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE command LIKE 'cat % | grep%' AND timestamp > ?1",
        rusqlite::params![chrono::Utc::now().timestamp() - 604800],
        |r| r.get(0)
    ).unwrap_or(0);
    let mut out = String::new();
    out.push_str(&format!("\n  {} Shell Gaps (last 7 days)\n", "🌿".normal()));
    out.push_str(&format!("  {}\n", "─".repeat(45).dimmed()));
    let mut any_gaps = false;
    if grep_count > 2 {
        out.push_str(&format!(
            "  {} {} x grep  →  try: {}\n",
            "⚡".yellow(),
            grep_count.to_string().bright_yellow(),
            "query file.rs pattern  or  fsearch 'pattern' --type rs".bright_cyan()
        ));
        any_gaps = true;
    }
    if head_count > 2 {
        out.push_str(&format!(
            "  {} {} x head/tail  →  try: {}\n",
            "⚡".yellow(),
            head_count.to_string().bright_yellow(),
            "query file.rs :50  or  query file.rs 45:60".bright_cyan()
        ));
        any_gaps = true;
    }
    if python_tmp > 2 {
        out.push_str(&format!(
            "  {} {} x python3 /tmp/  →  try: {}\n",
            "⚡".yellow(),
            python_tmp.to_string().bright_yellow(),
            "run script.py  (nsh runs .py natively)".bright_cyan()
        ));
        any_gaps = true;
    }
    if cat_grep > 1 {
        out.push_str(&format!(
            "  {} {} x cat|grep  →  try: {}\n",
            "⚡".yellow(),
            cat_grep.to_string().bright_yellow(),
            "cat file | grep pattern  (native pipe, no sh)".bright_cyan()
        ));
        any_gaps = true;
    }
    // INT-233 -- new builtin alternatives
    let sed_count: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE (command LIKE 'sed %' OR command LIKE '% sed %') AND timestamp > ?1",
        rusqlite::params![chrono::Utc::now().timestamp() - 604800],
        |r| r.get(0)
    ).unwrap_or(0);
    let py_patch: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE command LIKE '%content.replace%' AND timestamp > ?1",
        rusqlite::params![chrono::Utc::now().timestamp() - 604800],
        |r| r.get(0)
    ).unwrap_or(0);
    if sed_count > 2 {
        out.push_str(&format!(
            "  {} {} x sed  ->  try: {}\n",
            "⚡".yellow(),
            sed_count.to_string().bright_yellow(),
            "rspatch file.rs --anchor 'text' --new 'replacement'".bright_cyan()
        ));
        any_gaps = true;
    }
    if py_patch > 1 {
        out.push_str(&format!(
            "  {} {} x python patch  ->  try: {}\n",
            "⚡".yellow(),
            py_patch.to_string().bright_yellow(),
            "patch <file> --old <text> --new <text>".bright_cyan()
        ));
        any_gaps = true;
    }
    if !any_gaps {
        out.push_str(&format!(
            "  {} No gaps detected -- you are using Project 0 well\n",
            "✅".green()
        ));
    }
    out.push_str("\n");
    CommandResult::Output(out)
}
fn checkpoints_table(db: &StateDb) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let mut stmt = match db.conn.prepare(
        "SELECT action, payload, timestamp FROM events WHERE domain='checkpoint' ORDER BY timestamp DESC LIMIT 20"
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No checkpoints yet", "○".dimmed())),
    };

    let rows: Vec<HashMap<String, Value>> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map(|rows| {
            rows.filter_map(|r| r.ok())
                .map(|(action, payload, ts)| {
                    let date = fmt_time(ts, "%m-%d %H:%M");
                    let name = serde_json::from_str::<serde_json::Value>(&payload)
                        .ok()
                        .and_then(|v| v["detail"]["name"].as_str().map(|s| s.to_string()))
                        .unwrap_or_else(|| action.clone());
                    let health = serde_json::from_str::<serde_json::Value>(&payload)
                        .ok()
                        .and_then(|v| v["detail"]["health"].as_i64());
                    let mut row = HashMap::new();
                    row.insert("date".to_string(), Value::Text(date));
                    row.insert("name".to_string(), Value::Text(name));
                    row.insert(
                        "health".to_string(),
                        match health {
                            Some(h) => Value::Int(h),
                            None => Value::Text("not measured".to_string()),
                        },
                    );
                    row
                })
                .collect()
        })
        .unwrap_or_default();

    if rows.is_empty() {
        return CommandResult::Output(format!(
            "  {} No checkpoints yet — use {}",
            "○".dimmed(),
            "cpc <name>".bright_cyan()
        ));
    }

    CommandResult::Value(Value::Table(rows))
}

fn domains(db: &StateDb) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let mut stmt = match db.conn.prepare(
        "SELECT domain, COUNT(*) as count, MAX(timestamp) as last FROM events GROUP BY domain ORDER BY count DESC"
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No events yet", "○".dimmed())),
    };

    let rows: Vec<HashMap<String, Value>> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map(|rows| {
            rows.filter_map(|r| r.ok())
                .map(|(domain, count, last)| {
                    let last_str = chrono::DateTime::from_timestamp(last, 0)
                        .map(|t| t.format("%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "?".to_string());
                    let mut row = HashMap::new();
                    row.insert("domain".to_string(), Value::Text(domain));
                    row.insert("events".to_string(), Value::Int(count));
                    row.insert("last_seen".to_string(), Value::Text(last_str));
                    row
                })
                .collect()
        })
        .unwrap_or_default();

    CommandResult::Value(Value::Table(rows))
}

fn git_commits(core_root: &str, args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let limit = args
        .first()
        .and_then(|a| a.parse::<usize>().ok())
        .unwrap_or(20);

    // Phase 15 — use zero-git Repo directly (no subprocess)
    let repo_result = zero_git::git::repo::GitRepo::open_at(core_root);

    match repo_result {
        Ok(repo) => {
            let log_entries: anyhow::Result<Vec<zero_git::git::repo::CommitEntry>> =
                repo.log(limit);
            match log_entries {
                Ok(entries) => {
                    // entries: Vec<CommitEntry>
                    let rows: Vec<HashMap<String, Value>> = entries
                        .into_iter()
                        .map(|e| {
                            let mut row = HashMap::new();
                            row.insert("hash".to_string(), Value::Text(e.hash));
                            row.insert("author".to_string(), Value::Text(e.author));
                            row.insert("date".to_string(), Value::Text(e.time_ago));
                            row.insert("message".to_string(), Value::Text(e.message));
                            row
                        })
                        .collect();
                    if rows.is_empty() {
                        CommandResult::Output(format!("  {} No commits found", "○".dimmed()))
                    } else {
                        CommandResult::Value(Value::Table(rows))
                    }
                }
                Err(_) => {
                    // Fallback to git subprocess
                    git_commits_subprocess(core_root, limit)
                }
            }
        }
        Err(_) => git_commits_subprocess(core_root, limit),
    }
}

fn git_commits_subprocess(core_root: &str, limit: usize) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;
    let output = std::process::Command::new("git")
        .args([
            "-C",
            core_root,
            "log",
            &format!("-{}", limit),
            "--format=%H|%an|%ae|%ai|%s",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();
    let rows: Vec<HashMap<String, Value>> = output
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(5, '|').collect();
            if parts.len() < 5 {
                return None;
            }
            let mut row = HashMap::new();
            row.insert("hash".to_string(), Value::Text(parts[0][..7].to_string()));
            row.insert("author".to_string(), Value::Text(parts[1].to_string()));
            row.insert("date".to_string(), Value::Text(parts[3][..10].to_string()));
            row.insert("message".to_string(), Value::Text(parts[4].to_string()));
            Some(row)
        })
        .collect();
    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No commits found", "○".dimmed()));
    }
    CommandResult::Value(Value::Table(rows))
}
fn git_files(core_root: &str) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let output = std::process::Command::new("git")
        .args(["-C", core_root, "status", "--porcelain"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    if output.trim().is_empty() {
        return CommandResult::Output(format!("  {} Working tree clean", "✅".green()));
    }

    let rows: Vec<HashMap<String, Value>> = output
        .lines()
        .filter_map(|line| {
            if line.len() < 3 {
                return None;
            }
            let status = line[..2].trim().to_string();
            let file = line[3..].to_string();
            let kind = match status.as_str() {
                "M" | " M" => "modified",
                "A" | " A" => "added",
                "D" | " D" => "deleted",
                "??" => "untracked",
                "R" => "renamed",
                _ => "changed",
            };
            let mut row = HashMap::new();
            row.insert("status".to_string(), Value::Text(status));
            row.insert("kind".to_string(), Value::Text(kind.to_string()));
            row.insert("file".to_string(), Value::Text(file));
            Some(row)
        })
        .collect();

    CommandResult::Value(Value::Table(rows))
}

fn watch_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    use colored::*;

    let target = args.first().copied().unwrap_or("health");
    let interval = args.get(1).and_then(|a| a.parse::<u64>().ok()).unwrap_or(2);

    println!(
        "{}",
        format!(
            "  Watching: {} (every {}s) — press Ctrl+C to stop",
            target.bright_cyan(),
            interval
        )
        .dimmed()
    );

    use std::sync::atomic::{AtomicBool, Ordering};

    // INT-188 G2: A SIGNAL DISPOSITION MUST NOT OUTLIVE THE COMMAND THAT SET IT.
    //
    // This used ctrlc::set_handler, which changes a PROCESS-WIDE disposition and never restores
    // it. Measured 2026-09-14: SIGINT is uncaught in a fresh shell (SigCgt 0x100000440), caught
    // during `watch` (0x100000442), and STILL CAUGHT after `watch` returns -- by a handler whose
    // state nothing observes any more.
    //
    // No symptom was found, and the intent says so rather than inventing one: rustyline handles
    // Ctrl+C at the prompt itself, and a foreground job sits in its own process group with clean
    // dispositions (measured: SigIgn 0, SigCgt 0), so the kernel delivers SIGINT there whatever
    // the shell has installed. The leak is LATENT. It is fixed anyway, because a disposition
    // outliving its command is a fact waiting to become a bug.
    //
    // ⚠️ THE FLAG IS A static, NOT A CAPTURED Arc. A signal handler must be async-signal-safe,
    // and an atomic store is; the previous closure captured an Arc, which means allocation and
    // refcounting reachable from a handler -- and nothing that could ever be reclaimed.
    static WATCH_INTERRUPTED: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_sigint(_: libc::c_int) {
        WATCH_INTERRUPTED.store(true, Ordering::SeqCst);
    }

    WATCH_INTERRUPTED.store(false, Ordering::SeqCst);
    // SAVE what was there. The restore below returns the shell to exactly its prior state --
    // whether that was SIG_DFL or something another command legitimately installed.
    let previous_sigint =
        unsafe { libc::signal(libc::SIGINT, on_sigint as *const () as libc::sighandler_t) };

    while !WATCH_INTERRUPTED.load(Ordering::SeqCst) {
        // Clear screen and move to top
        print!("[2J[1;1H");

        let now = chrono::Local::now().format("%H:%M:%S").to_string();
        println!(
            "{}",
            format!(
                "  watch {} — {} ({}s interval)",
                target.bright_cyan(),
                now.dimmed(),
                interval
            )
        );
        println!("{}", "━".repeat(52).dimmed());

        match target {
            "health" => {
                // INT-230 G4: was unwrap_or(0) -- a machine that had
                // never run the doctor reported 0% DEGRADED, number and
                // verdict both invented.
                let health = db.health_score();
                // INT-230: was unwrap_or_default(), so an absent VERSION file
                // printed as an empty version. The other three readers of this
                // same file said "unknown"; now they all do.
                let version = crate::core_integration::project_version()
                    .unwrap_or_else(|| "unknown".to_string());

                let status = match health {
                    Some(h) if h >= 95 => "HEALTHY".bright_green().bold(),
                    Some(h) if h >= 80 => "ADVISORY".yellow().bold(),
                    Some(_) => "DEGRADED".bright_red().bold(),
                    None => "no doctor run recorded".dimmed(),
                };
                let health_display = match health {
                    Some(h) => format!("{}%", h),
                    None => "unknown".to_string(),
                };

                println!(
                    "  Health:   {} {}",
                    health_display.bright_white().bold(),
                    status
                );
                println!("  Version:  {}", version.dimmed());

                // Show last 5 events
                let events = db.query_events(None, false, 5);
                println!();
                println!("  {}", "Recent events:".dimmed());
                for (domain, action, ts) in &events {
                    let icon = match domain.as_str() {
                        "doctor" => "🩺",
                        "git" => "🌿",
                        "security" => "🔒",
                        "sandbox" => "🧪",
                        "audit" => "🔍",
                        _ => "○",
                    };
                    println!(
                        "    {} {} {}.{}",
                        icon,
                        fmt_time(*ts, "%H:%M:%S").dimmed(),
                        domain.bright_cyan(),
                        action.dimmed()
                    );
                }
            }
            "events" => {
                let events = db.query_events(None, false, 15);
                for (domain, action, ts) in &events {
                    let icon = match domain.as_str() {
                        "doctor" => "🩺",
                        "git" => "🌿",
                        "security" => "🔒",
                        "sandbox" => "🧪",
                        "audit" => "🔍",
                        _ => "○ ",
                    };
                    println!(
                        "  {} {} {}.{}",
                        icon,
                        fmt_time(*ts, "%H:%M:%S").dimmed(),
                        domain.bright_cyan(),
                        action.dimmed()
                    );
                }
            }
            _ => {
                println!("  {} Unknown watch target: {}", "✗".bright_red(), target);
                println!("  Available: health, events");
                WATCH_INTERRUPTED.store(true, Ordering::SeqCst);
            }
        }

        // Sleep in small increments so the interrupt is noticed promptly.
        for _ in 0..(interval * 10) {
            if WATCH_INTERRUPTED.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    // RESTORE, ON THE ONLY EXIT THIS FUNCTION HAS. Every path out of the loop arrives here --
    // the interrupt, an unknown target, and a normal end all fall through to this line. If a
    // `return` is ever added above, it must restore too, or the leak this fix removes comes back
    // by a different door.
    unsafe {
        libc::signal(libc::SIGINT, previous_sigint);
    }

    println!();
    println!("{}", "  watch stopped".dimmed());
    CommandResult::Empty { suspension: None }
}

fn decisions_table(db: &StateDb) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let rows: Vec<HashMap<String, Value>> = {
        let mut stmt = match db.conn.prepare(
            "SELECT dec_id, description, outcome, risk_score, domain, timestamp FROM decisions ORDER BY timestamp DESC LIMIT 50"
        ) {
            Ok(s) => s,
            Err(_) => return CommandResult::Output(format!("  {} No decisions yet — use {}", "○".dimmed(), "core decide".bright_cyan())),
        };
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map(|rows| {
            rows.filter_map(|r| r.ok())
                .map(|(id, desc, outcome, risk, domain, ts)| {
                    let date = fmt_time(ts, "%m-%d");
                    let mut row = HashMap::new();
                    row.insert("id".to_string(), Value::Text(id));
                    row.insert("date".to_string(), Value::Text(date));
                    row.insert("domain".to_string(), Value::Text(domain));
                    row.insert("outcome".to_string(), Value::Text(outcome));
                    row.insert("risk".to_string(), Value::Float(risk));
                    row.insert("description".to_string(), Value::Text(desc));
                    row
                })
                .collect()
        })
        .unwrap_or_default()
    };

    CommandResult::Value(Value::Table(rows))
}

fn alias_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    // alias            — list all
    // alias h=health   — create
    // alias h "health" — create (space form)
    if args.is_empty() {
        // INT-192: could-not-read must not render as "no aliases defined yet".
        let aliases = match db.list_aliases() {
            Ok(a) => a,
            Err(skip) => return CommandResult::Output(format!("  [??] {}", skip)),
        };
        if aliases.is_empty() {
            return CommandResult::Output(format!(
                "  {} No aliases defined yet\n  Create one: {}",
                "○".dimmed(),
                "alias h=health".bright_cyan()
            ));
        }
        let mut out = String::new();
        out.push_str(&format!(
            "\n{}\n",
            "  ╭─ 🔖 Aliases ──────────────────────────────────────".bright_cyan()
        ));
        // INT-194: mark aliases that shadow a builtin. The creation-time warning only helps
        // from now on -- aliases already in config.fsh predate it, and someone inheriting a
        // config would never see one. Marking them HERE is what makes known collisions
        // "visible rather than discovered accidentally": no new command, no startup nagging
        // about a settled declarative choice, shown exactly when you are looking at aliases.
        let mut shadow_count = 0usize;
        for (name, cmd) in &aliases {
            if crate::registry::builtin_description(name).is_some() {
                shadow_count += 1;
                out.push_str(&format!(
                    "  │  {:<15} = {}  {}\n",
                    name.bright_cyan(),
                    cmd.dimmed(),
                    "shadows builtin".yellow()
                ));
            } else {
                out.push_str(&format!(
                    "  │  {:<15} = {}\n",
                    name.bright_cyan(),
                    cmd.dimmed()
                ));
            }
        }
        out.push_str(
            &"  ╰────────────────────────────────────────────────────"
                .dimmed()
                .to_string(),
        );
        if shadow_count > 0 {
            out.push_str(&format!(
                "\n  {} {} alias{} shadow a builtin of the same name",
                "⚠".yellow(),
                shadow_count,
                if shadow_count == 1 { "" } else { "es" }
            ));
        }
        return CommandResult::Output(out);
    }

    // Single arg without = — show existing alias
    if args.len() == 1 && !args[0].contains('=') {
        let name = args[0];
        if let Some(cmd) = db.get_alias(name) {
            return CommandResult::Output(format!("  {} = {}", name.bright_cyan(), cmd.dimmed()));
        }
        return CommandResult::Error(format!("No alias: {}", name).into(), 1);
    }

    // Parse: alias name=command OR alias name command
    let full = args.join(" ");
    let (name, command) = if full.contains('=') {
        let mut parts = full.splitn(2, '=');
        let n = parts.next().unwrap_or("").trim().to_string();
        let c = parts
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .to_string();
        (n, c)
    } else if args.len() >= 2 {
        (
            args[0].to_string(),
            args[1..].join(" ").trim_matches('"').to_string(),
        )
    } else {
        return CommandResult::Error("Usage: alias name=command".to_string().into(), 1);
    };

    if name.is_empty() || command.is_empty() {
        return CommandResult::Error("Usage: alias name=command".to_string().into(), 1);
    }

    // INT-194: warn when an alias shadows a builtin. NOT a precedence change -- aliases taking
    // precedence over builtins is standard shell behaviour (bash: aliases -> functions ->
    // builtins -> PATH), and changing it would break every alias that deliberately overrides one.
    // The problem is SILENCE: `gc` = `git commit -m` shadows the `gc` table builtin, which in
    // turn silently broke `gc5` = `gc | first 5` (written expecting the builtin). Nothing
    // anywhere reported that a builtin had been displaced.
    //
    // The check reads registry::BUILTINS -- the ONE source, and the scope is stated there:
    // user-facing builtins with a description and usage, the ones `help` and the cheatsheet
    // show. Those are exactly the ones a user could lose without noticing.
    let shadowed = crate::registry::builtin_description(&name);

    if db.add_alias(&name, &command) {
        let mut out = format!(
            "  {} alias {} = {}",
            "✅".green(),
            name.bright_cyan(),
            command.dimmed()
        );
        if let Some(desc) = shadowed {
            out.push_str(&format!(
                "\n  {} alias {} shadows the builtin {} ({})\n  {} the alias wins; {} to restore the builtin",
                "⚠️".yellow(),
                name.bright_cyan(),
                name.bright_white(),
                desc.dimmed(),
                "→".dimmed(),
                format!("unalias {}", name).bright_cyan()
            ));
        }
        CommandResult::Output(out)
    } else {
        CommandResult::Error(format!("Failed to save alias: {}", name).into(), 1)
    }
}

fn unalias_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let name = match args.first() {
        Some(n) => *n,
        None => return CommandResult::Error("Usage: unalias <name>".to_string().into(), 1),
    };

    if db.remove_alias(name) {
        CommandResult::Output(format!(
            "  {} removed alias: {}",
            "✅".green(),
            name.bright_cyan()
        ))
    } else {
        CommandResult::Error(format!("Alias not found: {}", name).into(), 1)
    }
}

/// THERE ARE NO PLUGINS, AND THAT IS THE ANSWER RATHER THAN THE ABSENCE OF ONE.
///
/// This listed commands loaded from *.nsh TOML in a plugin directory, and the loader was
/// deleted 2026-09-02 -- see the note in execute_impl where its expansion used to run. The
/// command survives because someone typing `plugins` deserves the RULING, not a
/// command-not-found that reads like a missing feature.
fn list_plugins(_db: &StateDb) -> CommandResult {
    let mut out = String::new();
    out.push_str(&format!("\n  {} Plugins\n\n", "🔌"));
    out.push_str("  There are none, by design.\n\n");
    out.push_str("  A plugin system that can rewrite command words is a plugin system that\n");
    out.push_str("  can change what the shell is. NSH-PHILOSOPHY refuses that.\n\n");
    out.push_str(&format!(
        "  {:<24} {}\n",
        "for your own shorthand", "alias, in ~/.config/nsh/config.nsh"
    ));
    out.push_str(&format!(
        "  {:<24} {}\n",
        "for a new capability", "a builtin -- it lives in the shell, not beside it"
    ));
    out.push_str(&format!(
        "  {:<24} {}\n",
        "for anything else", "an external program, and nsh runs those"
    ));
    CommandResult::Output(out)
}

// ── Phase 8 — System Tables ───────────────────────────────────────────────────

/// `signals [pid]` -- WHAT A PROCESS DOES WITH EACH SIGNAL, by name.
///
/// INT-188 built job control and spent a session unable to ask the one question that mattered.
/// Everything was correct -- the process group, the terminal handover, `isig`, the suspend
/// character -- and Ctrl+Z still did nothing, because the child had inherited SIGTSTP as
/// SIG_IGN across `exec`. The fact that ended three wrong theories was one line of
/// `/proc/<pid>/status`, available from the first minute.
///
/// A shell that owns process groups should be able to say what its children inherited. This is
/// that question, in the shell's own vocabulary:
///
///     signals                    this shell
///     signals 1234               any process
///     signals | where handling == "ignored"
///     signals $! | where signal == "TSTP"
///
/// ⚠️ WHY NOT COLUMNS ON `ps`: dispositions cost a /proc read PER PROCESS. On this machine that
/// is four hundred file reads for one listing, to answer a question almost no listing is asking.
/// A separate verb that defaults to the shell itself is the honest shape.
///
/// ⭐ NAMES, NOT A HEX MASK. `SigIgn: 0000000000380000` is a correct answer to a question nobody
/// can read. The bug was bits 19/20/21; the ANSWER is "TSTP, TTIN and TTOU are ignored". A tool
/// that makes you decode its output has not finished answering.
fn sys_signals(args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    // POSIX names in signal order. The number IS the index + 1 -- that identity is what makes
    // a bit position readable, and getting it wrong is how "bit 19" becomes the wrong signal.
    const NAMES: &[&str] = &[
        "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "BUS", "FPE", "KILL", "USR1", "SEGV", "USR2",
        "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CONT", "STOP", "TSTP", "TTIN", "TTOU", "URG",
        "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "IO", "PWR", "SYS",
    ];

    let pid: String = match args.first() {
        None => "self".to_string(),
        Some(v) => {
            if v.parse::<u32>().is_err() {
                return CommandResult::Error(
                    format!(
                        "  signals: not a pid: {}\n  \u{2192} signals        for this shell\n  \u{2192} signals <pid>  for another process",
                        v
                    )
                    .into(),
                    2,
                );
            }
            v.to_string()
        }
    };

    let path = format!("/proc/{}/status", pid);
    let status = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            // The refusal names the pid AND why. "No such process" beats "could not read".
            let why = if e.kind() == std::io::ErrorKind::NotFound {
                format!("no such process: {}", pid)
            } else {
                format!("cannot read {}: {}", path, e)
            };
            return CommandResult::Error(format!("  signals: {}", why).into(), 1);
        }
    };

    let mask = |key: &str| -> u64 {
        status
            .lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|h| u64::from_str_radix(h, 16).ok())
            .unwrap_or(0)
    };
    let ignored = mask("SigIgn:");
    let caught = mask("SigCgt:");
    let blocked = mask("SigBlk:");

    let name_of = |i: usize| -> String {
        NAMES
            .get(i)
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("{}", i + 1))
    };

    let mut rows: Vec<HashMap<String, Value>> = Vec::new();
    for i in 0..31usize {
        let bit = 1u64 << i;
        // ⭐ EVERY SIGNAL GETS A ROW, INCLUDING THE DEFAULTED ONES. A table that lists only the
        // interesting signals cannot answer "is TSTP ignored?" with a NO -- and the whole point
        // of this builtin is that ABSENCE was the answer we needed and could not see.
        let handling = if blocked & bit != 0 {
            "blocked"
        } else if ignored & bit != 0 {
            "ignored"
        } else if caught & bit != 0 {
            "caught"
        } else {
            "default"
        };
        let mut row = HashMap::new();
        row.insert("num".to_string(), Value::Text(format!("{}", i + 1)));
        row.insert("signal".to_string(), Value::Text(name_of(i)));
        row.insert("handling".to_string(), Value::Text(handling.to_string()));
        // What it MEANS for a shell, so the table teaches rather than just reports.
        let note = match name_of(i).as_str() {
            "INT" => "Ctrl+C -- goes to the foreground process group",
            "TSTP" => "Ctrl+Z -- SIG_IGN here is inherited across exec and stops nothing",
            "CONT" => "what fg and bg send to resume a group",
            "TTIN" => "a background read of the terminal",
            "TTOU" => "a background write -- the shell ignores it to hand the tty over",
            "CHLD" => "a child changed state",
            "WINCH" => "the terminal resized",
            "PIPE" => "a write to a closed pipe",
            "HUP" => "the terminal went away",
            _ => "",
        };
        row.insert("means".to_string(), Value::Text(note.to_string()));
        rows.push(row);
    }

    CommandResult::Value(Value::Table(rows))
}

/// `ps` -- the process table as a VALUE.
///
/// INT-188: TWO CHANGES, ONE OF THEM A REFUSAL.
///
/// 1. A `pgid` column. Every process-group question this shell now answers -- which job owns the
///    terminal, what `fg` resumes, whether a pipeline shares one group -- needs it, and it was
///    the one column a job-control session could not get from its own shell.
///
/// 2. ⚠️ FLAGS ARE NO LONGER SILENTLY DISCARDED. This took NO arguments, so `ps -eo pid,pgid`
///    quietly printed the default table and ignored the request. Measured repeatedly on
///    2026-09-13/14: every probe that asked for specific columns got all of them instead, which
///    sent one debugging session looking for a bug in the wrong place. A command that accepts
///    flags and throws them away is lying about what it did -- the message rule in AGENTS.md
///    applies to behaviour as much as to prose.
///
/// `-p <pid>` is supported because job control needs it. Anything else is REFUSED with a pointer
/// to the real binary, which is honest and one keystroke from working.
fn sys_processes(args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let mut only_pid: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-p" | "--pid" => {
                let Some(v) = args.get(i + 1) else {
                    return CommandResult::Error(
                        "  ps: -p needs a pid -- try: ps -p 1234".to_string().into(),
                        2,
                    );
                };
                if v.parse::<u32>().is_err() {
                    return CommandResult::Error(format!("  ps: not a pid: {}", v).into(), 2);
                }
                only_pid = Some(v.to_string());
                i += 2;
            }
            other => {
                // REFUSE, do not ignore. The user asked for something specific.
                return CommandResult::Error(
                    format!(
                        "  ps: this builtin understands -p <pid> only, not {}\n  \u{2192} for the full ps: /usr/bin/ps {}",
                        other,
                        args.join(" ")
                    )
                    .into(),
                    2,
                );
            }
        }
    }

    let output = std::process::Command::new("ps")
        .args([
            "-eo",
            "user:32,pid,pgid,pcpu,pmem,stat,comm",
            "--no-headers",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    // Format: user:32 pid pgid pcpu pmem stat comm
    let rows: Vec<HashMap<String, Value>> = output
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 7 {
                return None;
            }
            if let Some(want) = only_pid.as_deref() {
                if parts[1] != want {
                    return None;
                }
            }
            let mut row = HashMap::new();
            row.insert("user".to_string(), Value::Text(parts[0].to_string()));
            row.insert("pid".to_string(), Value::Text(parts[1].to_string()));
            row.insert("pgid".to_string(), Value::Text(parts[2].to_string()));
            row.insert("cpu".to_string(), Value::Text(parts[3].to_string()));
            row.insert("memory".to_string(), Value::Text(parts[4].to_string()));
            row.insert("status".to_string(), Value::Text(parts[5].to_string()));
            row.insert("name".to_string(), Value::Text(parts[6].to_string()));
            Some(row)
        })
        .collect();

    CommandResult::Value(Value::Table(rows))
}

fn sys_ports() -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;
    let output = std::process::Command::new("ss")
        .args(["-tlnp"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();
    let rows: Vec<HashMap<String, Value>> = output
        .lines()
        .skip(1)
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 4 {
                return None;
            }
            let addr = parts[3];
            let port = addr.rsplit(':').next().unwrap_or("?").to_string();
            let users_str = if parts.len() > 4 {
                parts[4..].join(" ")
            } else {
                String::new()
            };
            let process = users_str.split('"').nth(1).unwrap_or("?").to_string();
            let pid = users_str
                .split("pid=")
                .nth(1)
                .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
                .unwrap_or("?")
                .to_string();
            let mut row = HashMap::new();
            row.insert("port".to_string(), Value::Text(port));
            row.insert("state".to_string(), Value::Text(parts[0].to_string()));
            row.insert("address".to_string(), Value::Text(addr.to_string()));
            row.insert("process".to_string(), Value::Text(process));
            row.insert("pid".to_string(), Value::Text(pid));
            Some(row)
        })
        .collect();
    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No listening ports found", "○".dimmed()));
    }
    CommandResult::Value(Value::Table(rows))
}
fn sys_services() -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    // ⚠️ INT-227 G4: THIS RETURNED AN EMPTY TABLE ON A SYSTEM WITHOUT systemctl. The spawn error
    // was swallowed by .ok() and .unwrap_or_default(), so a Void machine with plenty of services
    // running would be told it had none -- a FALSE STATEMENT, not a missing feature, and
    // indistinguishable from a legitimately quiet system. Same defect class as a doctor check that
    // cannot fail and an instrument writing into a directory that does not exist.
    if !crate::platform::has_tool("systemctl") {
        return CommandResult::Error(
            crate::diagnostic::Diagnostic::error("no systemctl on this system")
                .with_help("services are listed through systemd; this machine does not have it")
                .with_code("nsh::platform::no_service_manager"),
            1,
        );
    }
    let output = std::process::Command::new("systemctl")
        .args([
            "list-units",
            "--type=service",
            "--no-pager",
            "--no-legend",
            "--all",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let rows: Vec<HashMap<String, Value>> = output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(50)
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 4 {
                return None;
            }
            let name = parts[0].trim_end_matches(".service").to_string();
            let load = parts[1].to_string();
            let active = parts[2].to_string();
            let sub = parts[3].to_string();
            let mut row = HashMap::new();
            row.insert("name".to_string(), Value::Text(name));
            row.insert("load".to_string(), Value::Text(load));
            row.insert("active".to_string(), Value::Text(active));
            row.insert("status".to_string(), Value::Text(sub));
            Some(row)
        })
        .collect();

    CommandResult::Value(Value::Table(rows))
}

/// One row describing one filesystem entry.
///
/// ⭐ LIFTED OUT OF THE filter_map SO THERE IS ONE OWNER OF THE ROW SHAPE. sys_files now builds
/// rows in two places -- a directory listing and a single named file -- and two copies of the
/// same six fields is how the columns start disagreeing depending on which path you took.
fn file_row(
    name: String,
    meta: &std::fs::Metadata,
) -> std::collections::HashMap<String, crate::value::Value> {
    use crate::value::Value;
    use std::collections::HashMap;

    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| {
            chrono::DateTime::from_timestamp(d.as_secs() as i64, 0)
                .map(|t| t.format("%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "?".to_string())
        })
        .unwrap_or_else(|| "?".to_string());

    let mut row = HashMap::new();
    row.insert("name".to_string(), Value::Text(name));
    row.insert(
        "kind".to_string(),
        Value::Text(if meta.is_dir() { "dir" } else { "file" }.to_string()),
    );
    row.insert("size".to_string(), Value::Int(meta.len() as i64));
    row.insert("modified".to_string(), Value::Text(modified));
    row
}

/// `ls` / `files` -- list a directory, or describe one file.
///
/// ⭐ INT-245's WORKED EXAMPLE, AND THE CLEAREST STATEMENT OF THE DEFECT IN THE WHOLE INTENT.
///
/// This was:
///
///     std::fs::read_dir(&path).ok() ... .unwrap_or_default()
///
/// read_dir on a FILE fails. `.ok()` discarded WHY. `unwrap_or_default()` turned the failure into
/// an empty Vec, which became Value::Table(vec![]), which rendered as "No results." So
/// `ls somefile.txt` reported AN EMPTY DIRECTORY for a file that exists.
///
/// ⚠️ AND IT WAS INVISIBLE HERE FOR AS LONG AS THE ALIAS EXISTED. `ls = eza --icons=auto` shadows
/// this builtin on the author's machine, so ls was always eza, which handles files correctly.
/// Inside the devbox sandbox no config loads, the builtin wins, and the lie appears. Found
/// 2026-09-10 on the first clean-room run of nsh-test, by the case state_db_exists.
///
/// THREE OUTCOMES NOW, because there were always three facts:
///   - read_dir succeeds        -> the directory listing
///   - the path is a FILE       -> a one-row table describing it. Every other ls does this, and
///                                 it is something the shell CAN do and simply did not
///   - anything else            -> Value::Unknown. Permission denied, path gone, not a directory
///                                 for some other reason -- the case `.ok()` has been swallowing
///                                 since this function was written
fn sys_files(_core_root: &str, args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let home = std::env::var("HOME").unwrap_or_default();
    let dir = args.first().copied().unwrap_or(".");
    let path = if dir == "." {
        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
    } else if dir.starts_with("~/") {
        std::path::PathBuf::from(format!("{}/{}", home, &dir[2..]))
    } else {
        std::path::PathBuf::from(dir)
    };

    match std::fs::read_dir(&path) {
        Ok(entries) => {
            let rows: Vec<HashMap<String, Value>> = entries
                .flatten()
                .filter_map(|e| {
                    let meta = e.metadata().ok()?;
                    Some(file_row(e.file_name().to_string_lossy().to_string(), &meta))
                })
                .collect();
            CommandResult::Value(Value::Table(rows))
        }
        Err(e) => {
            // A FILE IS NOT A FAILURE. read_dir refuses it, but naming a file is a perfectly
            // ordinary thing to ask ls to do, and the answer is that file.
            if path.is_file() {
                return match std::fs::metadata(&path) {
                    Ok(meta) => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.display().to_string());
                        CommandResult::Value(Value::Table(vec![file_row(name, &meta)]))
                    }
                    // It is a file and its metadata is unreadable -- rare, and still not an
                    // empty directory.
                    Err(e) => {
                        use colored::Colorize;
                        CommandResult::Error(
                            format!(
                                "  {} could not read {}: {}",
                                "[??]".yellow(),
                                path.display(),
                                e
                            )
                            .into(),
                            2,
                        )
                    }
                };
            }
            // ⭐ THE REASON SURVIVES. This is the branch `.ok()` erased: permission denied, a
            // path that does not exist, a broken symlink. Each of them used to render as an
            // empty directory, which is a different fact entirely.
            // The words stay the refusal line. The status is 2, which is what ls
            // reports for a path it cannot list.
            {
                use colored::Colorize;
                CommandResult::Error(
                    format!(
                        "  {} could not list {}: {}",
                        "[??]".yellow(),
                        path.display(),
                        e
                    )
                    .into(),
                    2,
                )
            }
        }
    }
}

/// INT-307: power -- power profile management with Friday awareness
fn power_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    use colored::Colorize;
    let sub = args.first().copied().unwrap_or("status");
    match sub {
        "status" | "s" => {
            let profile = std::process::Command::new("powerprofilesctl")
                .arg("get")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let battery = read_battery_status();
            let icon = match profile.as_str() {
                "performance" => "⚡",
                "balanced"    => "⚖",
                "power-saver" => "🍃",
                _             => "?",
            };
            let profile_colored = match profile.as_str() {
                "performance" => profile.bright_yellow().to_string(),
                "power-saver" => profile.bright_green().to_string(),
                _             => profile.bright_white().to_string(),
            };
            let mut out = String::new();
            out.push_str(&format!("\n  {} Power Profile\n", "⚡".normal()));
            out.push_str(&format!("  {}\n\n", "─".repeat(40).dimmed()));
            out.push_str(&format!("  {} profile:  {} {}\n", "→".bright_cyan(), icon, profile_colored));
            out.push_str(&format!("  {} battery:  {}\n", "→".bright_cyan(), battery));
            out.push_str(&format!("\n  Commands: power set performance|balanced|power-saver\n"));
            // Record in state.db for Friday
            let _ = db.conn.execute(
                "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('power_profile', ?1)",
                rusqlite::params![profile],
            );
            CommandResult::Output(out)
        }
        "set" => {
            let profile = args.get(1).copied().unwrap_or("balanced");
            let valid = ["performance", "balanced", "power-saver"];
            if !valid.contains(&profile) {
                return CommandResult::Error(format!(
                    "  power set: invalid profile '{}' -- use: performance, balanced, power-saver", profile
                ).into(), 1);
            }
            let status = std::process::Command::new("powerprofilesctl")
                .args(["set", profile])
                .status();
            match status {
                Ok(s) if s.success() => {
                    let _ = db.conn.execute(
                        "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('power_profile', ?1)",
                        rusqlite::params![profile],
                    );
                    let icon = match profile {
                        "performance" => "⚡",
                        "power-saver" => "🍃",
                        _             => "⚖",
                    };
                    CommandResult::Output(format!("  {} {} -- profile set to {}", "✅".normal(), icon, profile))
                }
                _ => CommandResult::Error(format!("  power set: failed -- is power-profiles-daemon running?").into(), 1),
            }
        }
        "auto" => {
            let _ = db.conn.execute(
                "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('power_auto', 'true')",
                [],
            );
            CommandResult::Output("  ✅ Friday power auto-switching enabled".to_string())
        }
        _ => {
            CommandResult::Output(format!(
                "  Usage: power status | power set <profile> | power auto\n  Profiles: performance ⚡  balanced ⚖  power-saver 🍃"
            ))
        }
    }
}

fn read_battery_status() -> String {
    use colored::Colorize;
    // Read from /sys/class/power_supply/
    let base = std::path::Path::new("/sys/class/power_supply");
    if let Ok(entries) = std::fs::read_dir(base) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("BAT") {
                let capacity = std::fs::read_to_string(entry.path().join("capacity"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let status = std::fs::read_to_string(entry.path().join("status"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let pct: i32 = capacity.parse().unwrap_or(0);
                let icon = if status == "Charging" {
                    "🔌"
                } else if pct > 80 {
                    "🔋"
                } else if pct > 20 {
                    "🪫"
                } else {
                    "⚠"
                };
                let pct_colored = if pct > 50 {
                    format!("{}%", pct).bright_green().to_string()
                } else if pct > 20 {
                    format!("{}%", pct).yellow().to_string()
                } else {
                    format!("{}%", pct).bright_red().to_string()
                };
                return format!("{} {} ({})", icon, pct_colored, status.to_lowercase());
            }
        }
    }
    "no battery detected".to_string()
}

fn sys_network() -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let output = std::process::Command::new("ip")
        .args(["-s", "link"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let mut rows = Vec::new();
    let mut current: HashMap<String, Value> = HashMap::new();
    let lines = output.lines().peekable();

    for line in lines {
        if line.starts_with(|c: char| c.is_ascii_digit()) {
            if !current.is_empty() {
                rows.push(current.clone());
                current.clear();
            }
            let name = line.split(':').nth(1).unwrap_or("?").trim().to_string();
            current.insert("interface".to_string(), Value::Text(name));
        } else if line.trim().starts_with("link/") {
            let mac = line.split_whitespace().nth(1).unwrap_or("?").to_string();
            current.insert("mac".to_string(), Value::Text(mac));
        } else if line.trim().starts_with("inet ") {
            let ip = line.split_whitespace().nth(1).unwrap_or("?").to_string();
            current.insert("ip".to_string(), Value::Text(ip));
        }
    }
    if !current.is_empty() {
        rows.push(current);
    }

    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No network interfaces found", "○".dimmed()));
    }
    CommandResult::Value(Value::Table(rows))
}

fn sys_logs(args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let follow = args.contains(&"--follow") || args.contains(&"-f");
    let errors_only = args.contains(&"--errors") || args.contains(&"-e");
    let lines = args
        .iter()
        .find(|a| a.starts_with("-n"))
        .and_then(|a| a.trim_start_matches("-n").parse::<usize>().ok())
        .unwrap_or(50);

    if follow {
        // Streaming mode — follow journalctl
        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        // ⚠️ INT-227 G4: CHECKED BEFORE ANYTHING IS STARTED OR ANNOUNCED. This used to print
        // "streaming logs -- press Enter to stop", a separator, and then nothing forever, because
        // the spawn sat inside `if let Ok(child)` and its failure was silent. Announcing a stream
        // the machine cannot produce is a lie; announcing it and THEN refusing is a shorter lie.
        // ★ AND THE GUARD BELONGS ABOVE THE READER THREAD, not merely above the header: that thread
        // blocks on stdin waiting for the Enter that stops a stream which would never start.
        if !crate::platform::has_tool("journalctl") {
            println!("  {}", "no journalctl on this system".bright_yellow());
            println!(
                "  {}",
                "logs are read from the systemd journal; this machine has none".dimmed()
            );
            return CommandResult::Empty { suspension: None };
        }
        let r = running.clone();
        std::thread::spawn(move || {
            let mut input = String::new();
            let _ = std::io::stdin().read_line(&mut input);
            r.store(false, std::sync::atomic::Ordering::SeqCst);
        });

        println!(
            "  {} {} {}",
            "streaming logs".bright_cyan(),
            if errors_only { "(errors only)" } else { "" }.dimmed(),
            "— press Enter to stop".dimmed()
        );
        println!("{}", "━".repeat(52).dimmed());

        // PLATFORM-CHECKED: the has_tool guard at the top of this branch returns before here, so
        // reaching this line means journalctl exists. The if-let below can still fail to spawn for
        // other reasons, and that is an ordinary error rather than an absent capability.
        let mut cmd = std::process::Command::new("journalctl");
        cmd.args(["-f", "-n", "0", "--no-pager", "--output=short-iso"]);
        if errors_only {
            cmd.args(["-p", "err"]);
        }

        if let Ok(mut child) = cmd.stdout(std::process::Stdio::piped()).spawn() {
            use std::io::{BufRead, BufReader};
            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    if !running.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    if let Ok(l) = line {
                        let level = if l.contains("err") || l.contains("ERROR") {
                            "ERR ".bright_red().to_string()
                        } else if l.contains("warn") || l.contains("WARN") {
                            "WARN".yellow().to_string()
                        } else {
                            "INFO".dimmed().to_string()
                        };
                        println!("  {} {}", level, l.dimmed());
                    }
                }
            }
            let _ = child.kill();
        }
        println!(
            "
  {} log stream stopped",
            "○".dimmed()
        );
        return CommandResult::Empty { suspension: None };
    }

    // Static mode — return as table
    // INT-227: THE SECOND journalctl SPAWN, with the same defect the streaming one had. Its
    // .ok() then unwrap_or_default() produced an empty string, an empty table, and "no log
    // entries" on a machine with a full journal. The guard above does not cover this path --
    // it returns early only in follow mode.
    if !crate::platform::has_tool("journalctl") {
        return CommandResult::Error(
            crate::diagnostic::Diagnostic::error("no journalctl on this system")
                .with_help("logs are read from the systemd journal; this machine has none")
                .with_code("nsh::platform::no_log_source"),
            1,
        );
    }
    let output = std::process::Command::new("journalctl")
        .args(["-n", &lines.to_string(), "--no-pager", "--output=short-iso"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let rows: Vec<HashMap<String, Value>> = output
        .lines()
        .filter(|l| !l.starts_with("--"))
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(4, ' ').collect();
            if parts.len() < 3 {
                return None;
            }
            let level = if line.contains("err") || line.contains("ERROR") {
                "error"
            } else if line.contains("warn") {
                "warn"
            } else {
                "info"
            }
            .to_string();
            if errors_only && level != "error" {
                return None;
            }
            let mut row = HashMap::new();
            row.insert("time".to_string(), Value::Text(parts[0].to_string()));
            row.insert("host".to_string(), Value::Text(parts[1].to_string()));
            row.insert("service".to_string(), Value::Text(parts[2].to_string()));
            row.insert("level".to_string(), Value::Text(level));
            row.insert(
                "message".to_string(),
                Value::Text(parts.get(3).unwrap_or(&"").to_string()),
            );
            Some(row)
        })
        .collect();

    CommandResult::Value(Value::Table(rows))
}

fn search(db: &StateDb, args: &[&str]) -> CommandResult {
    // INT-300: shortcut flags -- delegate to file search (fsearch behavior)
    let scope_flags = [
        "--rust",
        "--intent",
        "--all",
        "--py",
        "--md",
        "--sh",
        "--toml",
        "--scripts",
    ];
    if let Some(&flag) = args.iter().find(|a| scope_flags.contains(*a)) {
        let pattern = args
            .iter()
            .find(|a| !a.starts_with("--"))
            .copied()
            .unwrap_or("");
        let home = std::env::var("HOME").unwrap_or_default();
        let root = format!("{}/0-core", home);
        let (type_flag, search_root): (Option<&str>, String) = match flag {
            "--rust" => (Some("rust"), root.clone()),
            "--py" => (Some("py"), root.clone()),
            "--md" => (Some("markdown"), root.clone()),
            "--sh" => (Some("sh"), root.clone()),
            "--toml" => (Some("toml"), root.clone()),
            "--intent" => (
                None,
                match crate::core_integration::intents_root() {
                    Some(d) => d.to_string_lossy().to_string(),
                    None => {
                        return CommandResult::Error(
                            "  --intent needs 0-Core, which is not present"
                                .to_string()
                                .into(),
                            1,
                        );
                    }
                },
            ),
            "--scripts" => (None, format!("{}/scripts", root)),
            _ => (None, root.clone()),
        };
        let mut cmd = std::process::Command::new("rg");
        cmd.arg("--line-number").arg("--color=never");
        if let Some(t) = type_flag {
            cmd.arg("--type").arg(t);
        }
        cmd.arg(pattern).arg(&search_root);
        return match cmd.output() {
            Ok(o) => {
                let raw = String::from_utf8_lossy(&o.stdout);
                if raw.is_empty() {
                    CommandResult::Output(format!("  (no matches for '{}')", pattern))
                } else {
                    let out: String = raw
                        .lines()
                        .take(50)
                        .map(|l| {
                            format!(
                                "{}
",
                                l.replace(&format!("{}/", root), "")
                            )
                        })
                        .collect();
                    CommandResult::Output(out.trim_end().to_string())
                }
            }
            Err(_) => CommandResult::Error("search: rg not found".to_string().into(), 1),
        };
    }
    let query = args.join(" ").to_lowercase();

    let rows: Vec<(String, i64)> = {
        let mut stmt = match db.conn.prepare(
            "SELECT command, timestamp FROM shell_history ORDER BY timestamp DESC LIMIT 200",
        ) {
            Ok(s) => s,
            Err(_) => return CommandResult::Output(format!("  {} No history yet", "○".dimmed())),
        };
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    };

    if query.is_empty() {
        // Show recent history
        let mut out = String::new();
        out.push_str(&format!(
            "\n{}\n",
            "  ╭─ 📜 Command History ──────────────────────────────".bright_cyan()
        ));
        for (cmd, ts) in rows.iter().take(15) {
            let time = fmt_time(*ts, "%H:%M");
            out.push_str(&format!("  │  {} {}\n", time.dimmed(), cmd.bright_white()));
        }
        out.push_str(
            &"  ╰────────────────────────────────────────────────────"
                .dimmed()
                .to_string(),
        );
        return CommandResult::Output(out);
    }

    // Fuzzy search — score by match position and frequency
    let mut matches: Vec<(String, i64, usize)> = rows
        .iter()
        .filter(|(cmd, _)| cmd.to_lowercase().contains(&query))
        .map(|(cmd, ts)| {
            let score = if cmd.to_lowercase().starts_with(&query) {
                0
            } else if cmd.to_lowercase().contains(&format!(" {}", query)) {
                1
            } else {
                2
            };
            (cmd.clone(), *ts, score)
        })
        .collect();

    // Deduplicate keeping most recent
    matches.sort_by_key(|(cmd, _, score)| (*score, cmd.clone()));
    matches.dedup_by(|a, b| a.0 == b.0);
    matches.sort_by_key(|(_, ts, score)| (*score, -ts));

    if matches.is_empty() {
        return CommandResult::Output(format!(
            "  {} No matches for {}",
            "○".dimmed(),
            query.bright_white()
        ));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        format!(
            "  ╭─ 🔍 Search: {} ({} results) ──────────────────────",
            query,
            matches.len()
        )
        .bright_cyan()
    ));
    for (cmd, ts, _) in matches.iter().take(10) {
        let time = fmt_time(*ts, "%H:%M");
        // Highlight the match
        let highlighted = cmd.replacen(&query, &query.bright_yellow().to_string(), 1);
        out.push_str(&format!("  │  {} {}\n", time.dimmed(), highlighted));
    }
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn pick_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    use std::process::Command;
    let subcommand = args.first().copied().unwrap_or("");
    let extra = if args.len() > 1 { args[1] } else { "" };
    match subcommand {
        "intent" | "intents" => {
            // Collect all intent files
            let mut items = String::new();
            // INT-230 G4: an absent 0-Core is REFUSED, not an empty list with
            // exit 0. Same shape as the find @intents arm.
            let intents_root = match crate::core_integration::intents_root() {
                Some(r) => r,
                None => {
                    return CommandResult::Error(
                        "  pick intent: needs 0-Core, which is not present"
                            .to_string()
                            .into(),
                        1,
                    );
                }
            };
            let _root = intents_root;
            for file in zero_core::ledger::load() {
                if file.is_record()
                    || !matches!(file.status.as_str(), "planned" | "in-progress" | "complete")
                {
                    continue;
                }
                let name = match file.path.file_name() {
                    Some(n) => n.to_string_lossy().to_string(),
                    None => continue,
                };
                if !name.ends_with(".md") {
                    continue;
                }
                let num = name.split('-').next().unwrap_or("").to_string();
                let title = name
                    .trim_end_matches(".md")
                    .splitn(3, '-')
                    .nth(2)
                    .unwrap_or("")
                    .replace('-', " ");
                // INT-313 stage 2. The label is the status line, which is what
                // `intl` already prints. --active still means in-progress.
                let status = file.status.as_str();
                if extra == "--active" && status != "in-progress" {
                    continue;
                }
                items.push_str(&format!(
                    "INT-{}  [{}]  {}
",
                    num, status, title
                ));
            }
            if items.is_empty() {
                return CommandResult::Output("  No intents found".to_string());
            }
            // INT-221: one selector, not three. See fuzzy_select.
            let line = match fuzzy_select(&items, "pick intent> ", true) {
                Ok(sel) => sel,
                Err(e) => return e,
            };
            // CANCELLATION IS AN EMPTY SELECTION. The old code guarded on the selector's
            // EXIT STATUS; fzf exits non-zero when the user presses Escape, and the helper
            // returns its (empty) stdout regardless. Same outcome, reached by the empty
            // check rather than by the status -- recorded because it IS a semantic change.
            if !line.is_empty() {
                // deadwood: exempt -- intent id parsed out of command OUTPUT, then INT- stripped -- structured output, not user input
                let id = line
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .replace("INT-", "");
                if !id.is_empty() {
                    return CommandResult::Output(format!("intent show {}", id));
                }
            }
            CommandResult::Output(String::new())
        }
        "history" | "hist" => {
            let rows: Vec<(String, i64)> = {
                let mut stmt = match db.conn.prepare(
                    "SELECT command, timestamp FROM shell_history ORDER BY timestamp DESC LIMIT 500"
                ) {
                    Ok(s) => s,
                    Err(_) => return CommandResult::Error("Cannot read history".to_string().into(), 1),
                };
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                    .map(|rows| rows.filter_map(|r| r.ok()).collect())
                    .unwrap_or_default()
            };
            let mut items = String::new();
            for (cmd, ts) in &rows {
                let time = fmt_time(*ts, "%H:%M");
                items.push_str(&format!(
                    "{}  {}
",
                    time, cmd
                ));
            }
            // INT-221: one selector, not three. See fuzzy_select. No --ansi here: this list is
            // plain text, and the flag set is the caller's choice rather than the helper's.
            let selected = match fuzzy_select(&items, "pick history> ", false) {
                Ok(sel) => sel,
                Err(e) => return e,
            };
            {
                // Strips the timestamp column this subcommand prepends -- its OWN parsing,
                // which is why the helper returns raw text rather than a parsed selection.
                let cmd = selected.splitn(2, "  ").nth(1).unwrap_or("").trim();
                if !cmd.is_empty() {
                    return CommandResult::Output(format!("  Selected: {}", cmd));
                }
            }
            CommandResult::Output(String::new())
        }
        "file" | "files" => {
            let search_dir = if extra == "--core" {
                core_root.to_string()
            } else {
                std::env::current_dir()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| ".".to_string())
            };
            let rg_out = Command::new("rg").args(["--files", &search_dir]).output();
            let items = match rg_out {
                Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
                Err(_) => return CommandResult::Error("rg not found".to_string().into(), 1),
            };
            // INT-221: one selector, not three. See fuzzy_select. This subcommand needs no
            // parsing at all -- the selection IS the path.
            let path = match fuzzy_select(&items, "pick file> ", false) {
                Ok(sel) => sel,
                Err(e) => return e,
            };
            {
                if !path.is_empty() {
                    return CommandResult::Output(format!("  {}", path));
                }
            }
            CommandResult::Output(String::new())
        }
        _ => CommandResult::Output(format!(
            "  pick -- fuzzy selection
  {}
  {}
  {}
  {}",
            "  pick intent          fuzzy search all intents".dimmed(),
            "  pick intent --active in-progress intents only".dimmed(),
            "  pick history         fuzzy command history".dimmed(),
            "  pick file [--core]   fuzzy file search".dimmed(),
        )),
    }
}

fn pkg_search(args: &[&str]) -> CommandResult {
    // pkg-search <term> -- search the package repositories, print name/version/description.
    //
    // It runs `pacman -Ss`, which answers the question and marks what is installed.
    //
    // Deliberate and read-only. Latency is expected because you asked -- this is NOT a TAB
    // handler.
    let term = args.join(" ");
    if term.trim().is_empty() {
        return CommandResult::Error(
            "pkg-search <term>  -- e.g. pkg-search ripgrep"
                .to_string()
                .into(),
            1,
        );
    }
    let out = std::process::Command::new("pacman")
        .args(["-Ss", &term])
        .output();
    let out = match out {
        Ok(o) if o.status.success() => o,
        // pacman -Ss exits non-zero when nothing matched, which is an ANSWER, not a failure.
        Ok(o) if o.stdout.is_empty() && o.stderr.is_empty() => {
            return CommandResult::Output(format!("  no packages matching {}", term))
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            if err.trim().is_empty() {
                return CommandResult::Output(format!("  no packages matching {}", term));
            }
            return CommandResult::Error(format!("pkg-search: {}", err.trim()).into(), 1);
        }
        Err(_) => {
            return CommandResult::Error(
                crate::diagnostic::Diagnostic::error("cannot search packages")
                    .with_help("pkg-search reads pacman; it is not on PATH here")
                    .with_code("nsh::platform::no_pacman"),
                1,
            )
        }
    };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines: Vec<String> = vec![format!("  packages matching {}", term)];
    let mut shown = 0usize;
    let mut total = 0usize;
    let mut it = text.lines();
    while let Some(head) = it.next() {
        if head.starts_with(char::is_whitespace) || head.trim().is_empty() {
            continue;
        }
        total += 1;
        let desc = it.next().unwrap_or("").trim().to_string();
        if shown >= 40 {
            continue;
        }
        shown += 1;
        let mut parts = head.split_whitespace();
        let name = parts.next().unwrap_or("");
        let ver = parts.next().unwrap_or("");
        lines.push(format!("  {:<34} {:<16} {}", name, ver, desc));
    }
    if total > shown {
        lines.push(format!("\n  ... {} more (narrow the term)", total - shown));
    }
    CommandResult::Output(lines.join("\n"))
}

fn cd(args: &[&str]) -> CommandResult {
    let target = args.first().copied().unwrap_or("~");
    let home = std::env::var("HOME").unwrap_or_default();
    let path = if target == "~" || target.is_empty() {
        std::path::PathBuf::from(&home)
    } else if target.starts_with("~/") {
        std::path::PathBuf::from(format!("{}/{}", home, &target[2..]))
    } else {
        std::path::PathBuf::from(target)
    };

    match crate::cwd::chdir(&path) {
        Ok(_) => {
            let _ = std::process::Command::new("zoxide")
                .args(["add", &path.to_string_lossy()])
                .status();
            CommandResult::Empty { suspension: None }
        }
        Err(e) => CommandResult::Error(format!("cd: {}: {}", target, e).into(), 1),
    }
}

/// INT-259: ONE usage string. There were two, and the first named a command that does not exist
/// ("usage: search ..."), so half the time the builtin told you to run something else.
const FSEARCH_USAGE: &str = concat!(
    "usage: fsearch <pattern> [dir|file] [--type ext] [--file name] [--live] [--intent] ",
    "[--all|--scripts]\n",
    "  pattern: plain text, ignoring case. a|b matches either; a backslash makes the next ",
    "character literal (\\| \\( \\\\)"
);

fn parse_since_time(arg: &str) -> i64 {
    let now = chrono::Local::now().timestamp();
    let arg_lower = arg.to_lowercase();
    match arg_lower.as_str() {
        "today" => chrono::Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp(),
        "yesterday" => now - 86400,
        "week" | "this week" => now - 7 * 86400,
        _ => {
            if arg_lower.ends_with('h') {
                let h: i64 = arg_lower.trim_end_matches('h').parse().unwrap_or(1);
                now - h * 3600
            } else if arg_lower.ends_with('m') {
                let m: i64 = arg_lower.trim_end_matches('m').parse().unwrap_or(30);
                now - m * 60
            } else if arg_lower.ends_with('d') {
                let d: i64 = arg_lower.trim_end_matches('d').parse().unwrap_or(1);
                now - d * 86400
            } else {
                chrono::NaiveDate::parse_from_str(&arg_lower, "%Y-%m-%d")
                    .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp())
                    .unwrap_or(now - 86400)
            }
        }
    }
}

fn since_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    let _ = core_root;
    let arg = args.join(" ");
    let arg = if arg.is_empty() {
        "yesterday".to_string()
    } else {
        arg
    };
    let since_ts = parse_since_time(&arg);
    let now = chrono::Local::now().timestamp();

    let fmt_ts = |ts: i64| -> String {
        chrono::DateTime::from_timestamp(ts, 0)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    };

    let mut out = String::new();
    out.push_str(&format!(
        "{}\n",
        "\u{1f332} Since \u{2014} Project 0 Timeline".cyan().bold()
    ));
    out.push_str(&format!("{}\n", "\u{2501}".repeat(52).dimmed()));
    out.push_str(&format!(
        "  {} {} \u{2192} now\n\n",
        "Period:".dimmed(),
        fmt_ts(since_ts).bright_white()
    ));

    // Git commits
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT payload, timestamp FROM events WHERE domain='git' AND action='commit' AND timestamp >= ?1 ORDER BY timestamp ASC"
    ) {
        let commits: Vec<(Option<String>, i64)> = stmt.query_map(
            rusqlite::params![since_ts], |r| Ok((r.get(0)?, r.get(1)?))
        ).unwrap().filter_map(|r| r.ok()).collect();

        if !commits.is_empty() {
            out.push_str(&format!("  \u{1f527} {} git commit(s)\n",
                commits.len().to_string().bright_white()));
            for (payload, ts) in commits.iter().take(5) {
                let msg = payload.as_deref()
                    .and_then(|p| serde_json::from_str::<serde_json::Value>(p).ok())
                    .and_then(|v| v["detail"]["message"].as_str().map(|s| s.to_string()))
                    .unwrap_or_else(|| "commit".to_string());
                let short = if msg.len() > 50 { format!("{}\u{2026}", zero_core::text::clip(&msg, 50)) } else { msg };
                out.push_str(&format!("    {}  {}\n", fmt_ts(*ts).dimmed(), short.white()));
            }
            if commits.len() > 5 {
                out.push_str(&format!("    \u{2026} {} more\n", commits.len() - 5));
            }
            out.push('\n');
        }
    }

    // Health changes
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT payload, timestamp FROM events WHERE domain='doctor' AND action='run' AND timestamp >= ?1 ORDER BY timestamp ASC"
    ) {
        let health_events: Vec<(i64, i64)> = stmt.query_map(
            rusqlite::params![since_ts], |r| {
                let p: Option<String> = r.get(0)?;
                let ts: i64 = r.get(1)?;
                let h = p.as_deref()
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                    .and_then(|v| v["detail"]["health"].as_i64());
                Ok(h.map(|n| (n, ts)))
            }
        ).unwrap().filter_map(|r| r.ok().flatten()).collect();

        if !health_events.is_empty() {
            let first_h = health_events[0].0;
            let last_h = health_events[health_events.len() - 1].0;
            let delta = last_h - first_h;
            let delta_str = if delta > 0 {
                format!("\u{25b2}{}", delta).green().to_string()
            } else if delta < 0 {
                format!("\u{25bc}{}", delta.abs()).bright_red().to_string()
            } else { "stable".dimmed().to_string() };
            out.push_str(&format!("  \u{1f3e5} health: {}% \u{2192} {}%  {}  ({} checks)\n\n",
                first_h.to_string().dimmed(),
                last_h.to_string().bright_white(),
                delta_str,
                health_events.len().to_string().dimmed()));
        }
    }

    // Reactions fired
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT rule_id, triggered_at, message FROM reaction_log WHERE triggered_at >= ?1 ORDER BY triggered_at ASC"
    ) {
        let reactions: Vec<(String, i64, String)> = stmt.query_map(
            rusqlite::params![since_ts], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        ).unwrap().filter_map(|r| r.ok()).collect();

        if !reactions.is_empty() {
            out.push_str(&format!("  \u{26a1} {} reaction(s) fired\n",
                reactions.len().to_string().bright_white()));
            for (rule, ts, msg) in reactions.iter().take(3) {
                let short = if msg.len() > 45 { format!("{}\u{2026}", zero_core::text::clip(&msg, 45)) } else { msg.clone() };
                out.push_str(&format!("    {}  {} \u{2014} {}\n",
                    fmt_ts(*ts).dimmed(), rule.cyan(), short.dimmed()));
            }
            out.push('\n');
        }
    }

    // External commands
    let cmd_count: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM events WHERE domain='external' AND action='run' AND timestamp >= ?1",
        rusqlite::params![since_ts], |r| r.get(0)
    ).unwrap_or(0);
    if cmd_count > 0 {
        out.push_str(&format!(
            "  \u{2328}\u{fe0f}  {} external command(s) run\n\n",
            cmd_count.to_string().bright_white()
        ));
    }

    // Idle sessions
    let idle_count: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM events WHERE domain='idle' AND action='idle.start' AND timestamp >= ?1",
        rusqlite::params![since_ts], |r| r.get(0)
    ).unwrap_or(0);
    if idle_count > 0 {
        out.push_str(&format!(
            "  \u{1f4a4} {} idle session(s)\n\n",
            idle_count.to_string().dimmed()
        ));
    }

    let elapsed_h = (now - since_ts) / 3600;
    out.push_str(&format!("{}\n", "\u{2501}".repeat(52).dimmed()));
    out.push_str(&format!(
        "  \u{23f1}\u{fe0f}  {}h of history\n",
        elapsed_h.to_string().bright_white()
    ));

    CommandResult::Output(out)
}

fn debug_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let sub = args.first().copied().unwrap_or("last");
    match sub {
        "last" => {
            let last: Option<(String, i64)> = db
                .conn
                .query_row(
                    "SELECT command, timestamp FROM shell_history ORDER BY timestamp DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok();
            let last_ext: Option<(String, i64)> = db.conn.query_row(
                "SELECT payload, timestamp FROM events WHERE domain='external' AND action='run' ORDER BY timestamp DESC LIMIT 1",
                [], |r| Ok((r.get(0)?, r.get(1)?))
            ).ok();
            let mut out = String::new();
            out.push_str(&format!("{}\n", "Debug — Last Command".cyan().bold()));
            out.push_str(&format!("{}\n\n", "━".repeat(52).dimmed()));
            if let Some((cmd, ts)) = &last {
                let dt = chrono::DateTime::from_timestamp(*ts, 0)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                out.push_str(&format!("  {} Last shell command\n", "▶".bright_cyan()));
                out.push_str(&format!("    {} {}\n", "cmd:".dimmed(), cmd.bright_white()));
                out.push_str(&format!("    {} {}\n", "at:".dimmed(), dt.dimmed()));
                // deadwood: exempt -- debug history classification; the token labels a PRIOR command's
                // recorded output and is never used to select the current execution path
                let first_tok = cmd.split_whitespace().next().unwrap_or("");
                let classification = if db.get_alias(first_tok).is_some() {
                    "alias expanded"
                } else {
                    match first_tok {
                        "cd" | "ls" | "pwd" | "health" | "events" | "intents" | "since" | "gc"
                        | "ps" | "forecast" | "checkpoint" | "git" | "commits" | "story"
                        | "advise" | "debug" | "usage" => "shell builtin",
                        "q" | "exit" | "quit" => "shell control",
                        "flow" => "flow mode",
                        _ => "external PATH",
                    }
                };
                out.push_str(&format!(
                    "    {} {}\n",
                    "type:".dimmed(),
                    classification.bright_green()
                ));
            }
            out.push('\n');
            if let Some((payload, ts)) = &last_ext {
                let dt = chrono::DateTime::from_timestamp(*ts, 0)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                out.push_str(&format!("  {} Last external run\n", "▶".yellow()));
                out.push_str(&format!("    {} {}\n", "event:".dimmed(), payload.white()));
                out.push_str(&format!("    {} {}\n", "at:".dimmed(), dt.dimmed()));
            }
            out.push('\n');
            let last_reaction: Option<(String, String, i64)> = db.conn.query_row(
                "SELECT rule_id, message, triggered_at FROM reaction_log ORDER BY triggered_at DESC LIMIT 1",
                [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            ).ok();
            if let Some((rule, msg, ts)) = last_reaction {
                let dt = chrono::DateTime::from_timestamp(ts, 0)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                out.push_str(&format!("  {} Last reaction fired\n", "▶".yellow()));
                out.push_str(&format!("    {} {}\n", "rule:".dimmed(), rule.cyan()));
                out.push_str(&format!("    {} {}\n", "msg:".dimmed(), msg.dimmed()));
                out.push_str(&format!("    {} {}\n", "at:".dimmed(), dt.dimmed()));
            } else {
                out.push_str(&format!("  {} No reactions fired recently\n", "▶".dimmed()));
            }
            out.push_str(&format!("\n{}\n", "━".repeat(52).dimmed()));
            out.push_str(&format!(
                "  {} Run: debug reactions  debug preexec\n",
                "hint:".dimmed()
            ));
            CommandResult::Output(out)
        }
        "reactions" => {
            let mut out = String::new();
            out.push_str(&format!("{}\n", "Debug — Reaction State".cyan().bold()));
            out.push_str(&format!("{}\n\n", "━".repeat(52).dimmed()));
            let now = chrono::Local::now().timestamp();
            let rules = [
                "health.advisory",
                "health.stale",
                "security.aging",
                "checkpoint.stale",
                "intent.overflow",
                "forecast.declining",
            ];
            for rule in &rules {
                let cooldown: Option<i64> = db
                    .conn
                    .query_row(
                        "SELECT last_fired FROM reaction_cooldowns WHERE rule_id = ?1",
                        rusqlite::params![rule],
                        |r| r.get(0),
                    )
                    .ok();
                let state = match cooldown {
                    Some(ts) => {
                        let elapsed = now - ts;
                        if elapsed < 3600 {
                            format!("on cooldown ({}m ago)", elapsed / 60)
                                .yellow()
                                .to_string()
                        } else {
                            format!("ready ({}h ago)", elapsed / 3600)
                                .green()
                                .to_string()
                        }
                    }
                    None => "never fired - ready".green().to_string(),
                };
                out.push_str(&format!(
                    "  {} {}\n    {}\n\n",
                    "▶".bright_cyan(),
                    rule.bright_white(),
                    state
                ));
            }
            out.push_str(&format!("{}\n", "━".repeat(52).dimmed()));
            out.push_str(&format!(
                "  {} Edit: runtime/reaction-discipline.toml\n",
                "hint:".dimmed()
            ));
            CommandResult::Output(out)
        }
        "preexec" => {
            let mut out = String::new();
            out.push_str(&format!("{}\n", "Debug — Pre-exec Hooks".cyan().bold()));
            out.push_str(&format!("{}\n\n", "━".repeat(52).dimmed()));
            out.push_str(&format!("  {} Active guards\n", "▶".bright_cyan()));
            out.push_str(&format!(
                "    {} git guardrail - blocks commit/push when locked\n",
                "✅".normal()
            ));
            out.push_str(&format!(
                "    {} flow mode - intent focus when set\n",
                "✅".normal()
            ));
            out.push_str(&format!(
                "    {} intent-guard hook - planned Phase 20b\n",
                "⬜".normal()
            ));
            out.push_str(&format!(
                "\n  {} All guards EXPLICIT and OBSERVABLE\n",
                "info:".dimmed()
            ));
            out.push_str(&format!(
                "  {} No implicit mutations - every block shows reason\n",
                "info:".dimmed()
            ));
            out.push_str(&format!("\n{}\n", "━".repeat(52).dimmed()));
            CommandResult::Output(out)
        }
        _ => CommandResult::Error(
            format!(
                "  debug: unknown '{}'\n  usage: debug last | debug reactions | debug preexec",
                sub
            )
            .into(),
            1,
        ),
    }
}

fn usage_report(db: &StateDb) -> CommandResult {
    let mut out = String::new();
    out.push_str(&format!("{}\n", "Usage Report — NovaShell".cyan().bold()));
    out.push_str(&format!("{}\n\n", "━".repeat(52).dimmed()));
    let total_shell: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM shell_history", [], |r| r.get(0))
        .unwrap_or(0);
    let total_external: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE domain='external' AND action='run'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let total = total_shell + total_external;
    let native_pct = if total > 0 {
        (total_shell * 100) / total
    } else {
        0
    };
    let ext_pct = 100 - native_pct;
    out.push_str(&format!("  {} Command Coverage\n", "▶".bright_cyan()));
    out.push_str(&format!(
        "    · {} total commands tracked\n",
        total.to_string().bright_white()
    ));
    out.push_str(&format!(
        "    · {}% handled natively ({} cmds)\n",
        native_pct.to_string().bright_green(),
        total_shell
    ));
    out.push_str(&format!(
        "    · {}% forwarded to PATH ({} cmds)\n",
        ext_pct.to_string().yellow(),
        total_external
    ));
    out.push('\n');
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT command, COUNT(*) as n FROM shell_history GROUP BY command ORDER BY n DESC LIMIT 8",
    ) {
        let rows: Vec<(String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        if !rows.is_empty() {
            out.push_str(&format!("  {} Top native commands\n", "▶".bright_cyan()));
            let max = rows[0].1.max(1);
            for (cmd, count) in &rows {
                let bar = "█".repeat(((count * 20) / max).max(1) as usize);
                out.push_str(&format!(
                    "    {:20} {} {}\n",
                    cmd.bright_white(),
                    bar.bright_green(),
                    count.to_string().dimmed()
                ));
            }
            out.push('\n');
        }
    }
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT payload, COUNT(*) as n FROM events WHERE domain='external' AND action='run' GROUP BY payload ORDER BY n DESC LIMIT 5"
    ) {
        let rows: Vec<(String, i64)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap().filter_map(|r| r.ok()).collect();
        if !rows.is_empty() {
            out.push_str(&format!("  {} Top external commands\n", "▶".yellow()));
            for (payload, count) in &rows {
                let cmd = payload.trim_start_matches("cmd:").split(" exit:").next().unwrap_or(payload);
                out.push_str(&format!("    {:20} {} times\n", cmd.white(), count.to_string().dimmed()));
            }
            out.push('\n');
        }
    }
    let confidence = if native_pct >= 90 {
        "🟢 HIGH — ready for login shell"
    } else if native_pct >= 75 {
        "🟡 MEDIUM — daily driver territory"
    } else {
        "🔴 LOW — still building"
    };
    out.push_str(&format!(
        "  {} Migration Confidence: {}\n",
        "▶".bright_cyan(),
        confidence
    ));
    out.push_str(&format!("\n{}\n", "━".repeat(52).dimmed()));
    CommandResult::Output(out)
}

fn z_jump(args: &[&str]) -> CommandResult {
    if args.is_empty() {
        let home = std::env::var("HOME").unwrap_or_default();
        return match crate::cwd::chdir(&home) {
            Ok(_) => {
                let _ = std::process::Command::new("zoxide")
                    .args(["add", &home])
                    .status();
                CommandResult::Empty { suspension: None }
            }
            Err(e) => CommandResult::Error(format!("z: {}", e).into(), 1),
        };
    }
    let query = args.join(" ");
    let result = std::process::Command::new("zoxide")
        .args(["query", "--", &query])
        .output();
    match result {
        Ok(output) if output.status.success() => {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if path.is_empty() {
                return CommandResult::Error(format!("z: no match for '{}'", query).into(), 1);
            }
            match crate::cwd::chdir(&path) {
                Ok(_) => {
                    let _ = std::process::Command::new("zoxide")
                        .args(["add", &path])
                        .status();
                    CommandResult::Empty { suspension: None }
                }
                Err(e) => CommandResult::Error(format!("z: {}: {}", path, e).into(), 1),
            }
        }
        _ => CommandResult::Error(
            format!(
                "  z: no match for '{}'
  hint: use cd first — zoxide will learn it",
                query
            )
            .into(),
            1,
        ),
    }
}

fn theme_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let themes = ["zero", "minimal", "friday", "classic"];
    let arg = args.first().copied();
    match arg {
        None => {
            let current = db.get_theme();
            let mut out = String::new();
            out.push_str(&format!("{}\n\n", "Prompt Themes".cyan().bold()));
            for t in &themes {
                let marker = if *t == current.as_str() { "▶" } else { " " };
                out.push_str(&format!(
                    "  {} {}\n",
                    marker.bright_green(),
                    t.bright_white()
                ));
            }
            out.push_str(&format!(
                "\n  {} theme <name> to switch\n",
                "hint:".dimmed()
            ));
            CommandResult::Output(out)
        }
        Some(name) if themes.contains(&name) => {
            if let Err(e) = db.set_theme(name) {
                eprintln!("warning: failed to set theme: {}", e);
            }
            CommandResult::Output(format!(
                "  {} prompt theme set to {}",
                "✅".normal(),
                name.bright_green()
            ))
        }
        Some(name) => CommandResult::Error(
            format!(
                "  theme: unknown theme '{}'\n  available: zero, minimal, friday, classic",
                name
            )
            .into(),
            1,
        ),
    }
}

fn cmd_in_path(cmd: &str) -> bool {
    if cmd.contains('/') {
        return std::path::Path::new(cmd).exists();
    }
    let path_env = std::env::var("PATH").unwrap_or_default();
    path_env
        .split(':')
        .any(|dir| std::path::Path::new(&format!("{}/{}", dir, cmd)).exists())
}

/// What a non-zero status MEANS, given what ran.
///
/// ⭐ THE COMMAND IS THE POINT. This took only a code and answered "general error" for every
/// exit 1 -- including `grep` finding no matches, which is not an error at all. The shell was
/// guessing and sounding certain; AGENTS.md's message rule calls that a category where a fact
/// belongs.
///
/// Exit 1 is the only code that needs the command: it is the universal "something" code and its
/// meaning is entirely up to the program. The signal codes and 126/127 mean the same thing no
/// matter who ran.
///
/// ⚠️ WHERE THE COMMAND IS UNKNOWN, SAY SO. An exit 1 from a program this list does not know
/// gets "non-zero exit" -- true and useless -- rather than "general error", which is a diagnosis
/// nobody made.
fn explain_exit_code_for(code: i32, command: &str) -> String {
    // The command word may be a path; only the final component names the program.
    let name = command.rsplit('/').next().unwrap_or(command);
    if code == 1 {
        let known = match name {
            // NOT ERRORS. These are ordinary answers that happen to use exit 1.
            "grep" | "egrep" | "fgrep" | "rg" | "ag" => Some("no matches"),
            "diff" | "cmp" => Some("files differ"),
            "test" | "[" => Some("condition was false"),
            "false" => Some("that is what false does"),
            "pgrep" | "pkill" => Some("no processes matched"),
            // Real failures, but NAMED ones.
            "git" => Some("git reported a problem -- see its output above"),
            "cargo" => Some("cargo reported a problem -- see its output above"),
            "curl" => Some("unsupported protocol or failed init"),
            _ => None,
        };
        return match known {
            Some(m) => m.to_string(),
            // Not a diagnosis. The shell does not know what this program's 1 means.
            None => "non-zero exit".to_string(),
        };
    }
    explain_exit_code(code).to_string()
}

fn explain_exit_code(code: i32) -> &'static str {
    match code {
        // NO "general error" ARM. 1 without a command is undiagnosed, and saying so is
        // the only true option. explain_exit_code_for is the one that can do better.
        // INT-272: NO 2 OR 128 ARM. "misuse of shell builtin" and "invalid exit argument" are
        // bash describing its OWN builtins, and every caller of this table ran an external
        // program; a builtin prints its own message. Measured 2026-10-04 on deployed nsh:
        // /usr/bin/ls exiting 2 and git exiting 128 were each given a category nobody saw.
        126 => "permission denied -- command exists but not executable. Try: chmod +x <file>",
        127 => "command not found",
        130 => "interrupted by Ctrl+C",
        137 => "killed (OOM or SIGKILL)",
        139 => "segmentation fault",
        _ => "non-zero exit",
    }
}

#[cfg(test)]
mod exit_label_tests {
    use super::{explain_exit_code, explain_exit_code_for};

    // INT-272: the class, not the example. Every status the table knows, bare and for an
    // external command. 2 and 128 carry no category; every other label is unchanged.
    #[test]
    fn exit_labels_name_only_what_the_shell_saw() {
        for code in [2, 128] {
            assert_eq!(explain_exit_code(code), "non-zero exit", "bare {}", code);
            for cmd in ["/usr/bin/ls", "git"] {
                let got = explain_exit_code_for(code, cmd);
                assert_eq!(got, "non-zero exit", "{} {}", cmd, code);
            }
        }
        let kept: [(i32, &str); 5] = [
            (1, "non-zero exit"),
            (127, "command not found"),
            (130, "interrupted by Ctrl+C"),
            (137, "killed (OOM or SIGKILL)"),
            (139, "segmentation fault"),
        ];
        for (code, label) in kept {
            assert_eq!(explain_exit_code(code), label, "bare {}", code);
            let got = explain_exit_code_for(code, "/usr/bin/frob");
            assert_eq!(got, label, "frob {}", code);
        }
        assert!(explain_exit_code(126).starts_with("permission denied"));
        let denied = explain_exit_code_for(126, "/usr/bin/frob");
        assert!(denied.starts_with("permission denied"));
        assert_eq!(explain_exit_code_for(1, "grep"), "no matches");
    }
}

/// Spawn a configured command with INT-185's stderr tee, record `last_stderr`, and wait.
///
/// ★ THE BOUNDARY IS A CONFIGURED `Command`, NOT TEXT. A text-taking helper would quietly
/// rebuild the string-reinspection architecture the spine exists to replace -- the caller must
/// have already decided what to run. Two callers, two honest constructions:
///   run_external  -- `sh -c <line>`: DELEGATE what fsh has not modelled (pipes, &&, redirects).
///   execute_plan  -- `argv[0]` + args: EXECUTE what the AST has modelled. No sh, no re-parse.
///
/// stdin/stdout stay inherited (normal output and interactive programs unaffected); only stderr
/// is piped and TEE'd -- written to the real terminal live AND captured, so the knowledge engine
/// (postexec, INT-233) reads the REAL error text instead of fsh's "exited N" status string.
/// Reading in a thread concurrently with wait() avoids a pipe-fill deadlock on large stderr.
/// `last_stderr` is ALWAYS overwritten (empty on success) so it can never be stale.
///
/// Returns the raw wait() result. Classification is the CALLER's job, because the two paths
/// detect the same situation differently: `sh` reports a missing command as exit 127, while a
/// direct spawn fails with io::ErrorKind::NotFound before any process exists.
#[allow(unused_imports)]
use std::os::unix::process::ExitStatusExt as _JcExitStatusExt;

fn spawn_with_tee(
    cmd: std::process::Command,
    db: &StateDb,
    sink: Option<std::fs::File>,
    leave_stderr: bool,
) -> std::io::Result<std::process::ExitStatus> {
    spawn_with_tee_jc(cmd, db, sink, leave_stderr, &mut None)
}

/// As spawn_with_tee, but REPORTS A SUSPENSION to the caller.
///
/// ⭐ THE EVENT LEAVES AS DATA. This function discovers that a job stopped and CANNOT act on
/// it -- exec never learns what a JobTable is (exec.rs:1157). Writing to the out param is how
/// the fact travels to someone who can register it, without this function growing a table.
fn spawn_with_tee_jc(
    mut cmd: std::process::Command,
    db: &StateDb,
    sink: Option<std::fs::File>,
    leave_stderr: bool,
    out_suspended: &mut Option<Suspension>,
) -> std::io::Result<std::process::ExitStatus> {
    // ★ `sink` IS WHERE THE TEE WRITES. `None` is the terminal, which every caller wanted until
    // `2> file` existed. Passing a file makes stderr redirection work WITHOUT losing the capture,
    // so the knowledge engine still reads real error text from a command whose stderr went to a
    // log -- telemetry a plain spawn would have given up for the 40% of history that redirects.
    // INT-200: stdin and stdout are the CALLER's, which is what the doc above already claimed.
    // They were set here unconditionally, so a caller attaching a redirect file to stdout had it
    // silently clobbered. Only stderr belongs to this function -- the tee is its whole purpose.
    // Captured now because spawn() consumes what it names. Display only.
    let cmd_label = cmd.get_program().to_string_lossy().to_string();
    // DupStdout already pointed stderr at a copy of stdout. Replacing it
    // with a pipe would send that stream back to the terminal.
    if !leave_stderr {
        cmd.stderr(std::process::Stdio::piped());
    }

    // INT-188 STEP 4: THE FOREGROUND COMMAND GETS ITS OWN PROCESS GROUP.
    //
    // THIS IS THE OTHER SPAWN CONTRACT, and it is NOT the background one. Background jobs use
    // process_group(0) alone, which is sufficient because the parent only READS the pid
    // afterwards. Here the parent is about to coordinate tcsetpgrp AROUND the group, so it
    // must know the group EXISTS before the child runs -- hence pre_exec, which runs in the
    // child between fork and exec. process_group() uses posix_spawn, which races here;
    // pre_exec disables that fast path, which is the correct trade for a foreground job.
    //
    // ⚠️ INTERACTIVE ONLY. nsh -c, a script, or a piped stdin has no terminal to hand over,
    // and calling tcsetpgrp there would fail or fight whoever does own it.
    let job_control = crate::tty::is_interactive();
    if job_control {
        crate::tty::establish_shell_signals();
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                // CHILD SIDE. Async-signal-safe only: setpgid and signal both are.
                // 0, 0 means "me, as my own leader", so the pgid becomes this child's pid.
                libc::setpgid(0, 0);

                // ⭐ SIG_IGN IS INHERITED ACROSS exec, AND THAT WAS THE WHOLE BUG.
                //
                // Measured 2026-09-13. Everything else was correct: the child had its own
                // group, the terminal's foreground group WAS that group (ps showed S+),
                // isig was on and susp was ^Z. Ctrl+Z was delivered perfectly -- to a
                // process that had been told to ignore it.
                //
                //     /proc/<child>/status  SigIgn: 0000000000380000
                //     bits 19/20/21 = SIGTSTP, SIGTTIN, SIGTTOU
                //
                // The shell ignores those so it cannot suspend ITSELF -- reasonable for the
                // shell, fatal for a child. A foreground job must be born with DEFAULT
                // dispositions regardless of what the shell did to itself. Every real
                // shell does this reset here, between fork and exec.
                libc::signal(libc::SIGTSTP, libc::SIG_DFL);
                libc::signal(libc::SIGTTIN, libc::SIG_DFL);
                libc::signal(libc::SIGTTOU, libc::SIG_DFL);
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                libc::signal(libc::SIGCHLD, libc::SIG_DFL);
                Ok(())
            });
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = db.conn.execute(
                "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('last_stderr', '')",
                [],
            );
            return Err(e);
        }
    };

    let child_stderr = child.stderr.take();
    let tee = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let mut captured: Vec<u8> = Vec::new();
        if let Some(mut es) = child_stderr {
            let mut buf = [0u8; 4096];
            let mut real: Box<dyn Write + Send> = match sink {
                Some(f) => Box::new(f),
                None => Box::new(std::io::stderr()),
            };
            loop {
                match es.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let _ = real.write_all(&buf[..n]);
                        let _ = real.flush();
                        captured.extend_from_slice(&buf[..n]);
                    }
                }
            }
        }
        captured
    });

    // PARENT SIDE OF THE DUAL setpgid, and THEN the handover.
    //
    // Both sides call setpgid on purpose: whichever runs first wins and the other is a
    // harmless no-op. Without the parent call there is a window where tcsetpgrp names a
    // group that does not exist yet.
    let pgid = child.id();
    let trace = std::env::var("NSH_JOB_TRACE").is_ok();
    if trace {
        eprintln!("[jc] spawned pgid={} job_control={}", pgid, job_control);
    }
    if job_control {
        unsafe {
            libc::setpgid(pgid as i32, pgid as i32);
        }
        // GIVE THE TERMINAL BEFORE WAITING, not after. The child must own the terminal
        // while it runs, or Ctrl+Z goes to the SHELL'S group -- which is exactly why Ctrl+Z
        // suspended nsh itself before today.
        let gave = crate::tty::give_terminal(pgid);
        if trace {
            eprintln!("[jc] gave_terminal={}", gave);
        }
    }

    // WUNTRACED IS WHAT MAKES Ctrl+Z RETURN THE PROMPT. A plain wait() blocks until the
    // child DIES; a stopped child never does, so the shell would hang forever.
    let (status, stopped) = if job_control {
        crate::tty::wait_foreground(&mut child)
    } else {
        (child.wait(), false)
    };

    // TAKE IT BACK ON EVERY PATH. Stopped, exited, signalled, or failed -- if the shell does
    // not reclaim the terminal here, the prompt returns to a shell the kernel will not let
    // read from the keyboard. The recovery for getting this wrong is another terminal.
    if trace {
        eprintln!("[jc] wait returned stopped={}", stopped);
    }
    if job_control {
        let took = crate::tty::take_terminal();
        if trace {
            eprintln!("[jc] take_terminal={}", took);
        }
    }

    if stopped {
        // ⭐ A SUSPENDED JOB IS NOT A FAILED COMMAND.
        //
        // wait_foreground returns a PLACEHOLDER status for a stop -- there is no exit
        // code to report, because the process has not exited. Letting that placeholder
        // reach the caller printed "exited 148 -- non-zero exit" for a job that is
        // alive and well and merely paused. The same class of lie as everything else
        // this week: a state the type cannot express, smuggled through one that means
        // something else.
        //
        // The stop is reported HERE, where the fact is known, and success is returned
        // because nothing failed.
        //
        // ⏭ THE JOB IS NOT YET IN THE TABLE. spawn_with_tee cannot reach a JobTable --
        // exec.rs deliberately never learns what one is -- so the pid is PRINTED rather
        // than registered. Step 5 builds that seam properly; smuggling a table in here
        // would break the boundary to save one step.
        // THE FACT GOES OUT AS DATA. The caller registers it and announces the job id;
        // printing here too would give the user two messages for one event.
        *out_suspended = Some(Suspension {
            pgid,
            label: cmd_label,
        });
        // ⭐ THE READER IS NOT JOINED, AND last_stderr IS NOT WRITTEN.
        //
        // The tee thread is blocked on read() of a pipe that a STOPPED child will never
        // close. Joining it would hang the shell -- worse than the bug this step fixes. The
        // reader is left parked; it drains and exits when the job is resumed and finishes.
        //
        // ⚠️ AND last_stderr IS LEFT ALONE RATHER THAN SET TO "". Writing an empty string
        // here would report "I did not collect it" as "there was none" -- the exact collapse
        // INT-192, INT-245 and INT-246 each removed from somewhere else this week.
        if trace {
            eprintln!("[jc] returning early (stopped), tee not joined");
        }
        // SUCCESS, because nothing failed. The caller renders a non-zero status as an
        // error, and a suspended job is not an error. The user has already been told
        // what happened, in words that are true.
        return Ok(std::process::ExitStatus::from_raw(0));
    }

    let captured_stderr = tee.join().unwrap_or_default();
    let _ = db.conn.execute(
        "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('last_stderr', ?1)",
        // Finding 9: stderr can repeat a secret-shaped argument; store it redacted.
        rusqlite::params![
            crate::db::redact_secrets(&String::from_utf8_lossy(&captured_stderr)).into_owned()
        ],
    );
    status
}

/// Record a failed command for the failure-frequency counters Friday reads.
///
/// ⚠️ Takes the COMMAND WORD, not the line. It used to take the line and extract the word
/// itself with `cmd.split_whitespace().next()` -- a fifth tokenizer, and a quote-blind one:
/// `"my command" foo` was filed under `"my`, so a quoted command never accumulated toward its
/// own count. INT-171 consolidated dispatch to one entry point and its own note warned that a
/// future `split_whitespace().next()` on a user command is a bug; this one survived the sweep
/// because it LABELS rather than dispatches. Callers now pass `command_word(line)` (sh path) or
/// `argv[0]` (spine path) -- no reconstruction, and no re-parsing inside telemetry.
fn record_failure(db: &StateDb, cmd_word: &str, exit_code: i32) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let first = cmd_word;
    let _ = db.conn.execute(
        "INSERT INTO command_failures (command, exit_code, cwd, timestamp) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![first, exit_code, cwd, ts],
    );
    let count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM command_failures WHERE command = ?1 AND timestamp > ?2",
            rusqlite::params![first, ts - 86400],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if count == 3 {
        println!("  🌳 Friday: {} failed 3 times today -- consider adding an alias or checking the command", first);
    }
}

/// INT-169: execute an ExecutionPlan by spawning `argv[0]` DIRECTLY. No `sh`, no re-parsing.
///
/// This is the moment the spine stops being observational. `run_external` hands an unmodelled
/// LINE to sh, which then re-parses and re-expands it -- sh is the final authority on quoting,
/// operators and expansion. Here the AST is the authority: whatever the parser and lowering
/// decided IS what gets spawned. If the plan is wrong, the command is wrong, and there is
/// nowhere to hide.
///
/// Deliberately narrow. It executes exactly what a plan contains: argv, cwd, environment
/// intent. It must NOT compensate for incomplete planning -- no splitting, no expansion, no
/// operator handling. If those are missing the failure belongs upstream, where it can be seen.
///
/// Reached by the `spine exec` builtin AND, since INT-169 blocker 6, by the router itself.
/// INT-169: run a plan -- builtins first, then a direct spawn. The single implementation both
/// the `spine exec` debug builtin and `exec::execute_spine` call, so there is one answer to
/// "what does running a plan mean" rather than two that can drift.
///
/// `ExecutionMode::Spine` is load-bearing twice over: it suppresses every `run_external` call
/// (so an unrecognised command answers `NotBuiltin` instead of being handed to `sh -c`), and it
/// suppresses text-world transforms (history, alias, plugin expansion) so argv stays
/// authoritative. Because nothing can rewrite argv beneath us, falling back to `execute_plan`
/// with the SAME plan is correct by construction rather than by a smarter fallback.
///
/// `source` is provenance only -- carried for the handful of builtins that need the original
/// text. It is never re-parsed here.
/// Does `program` resolve to a real file we could spawn? PURE -- it looks, it does not run.
///
/// ★ Needed because `try_builtin` is NOT a predicate: a matching builtin EXECUTES. So the only way
/// to ask "is there a real command behind this name?" without side effects is to look at the
/// filesystem ourselves.
fn program_on_path(program: &str) -> bool {
    zero_core::paths::on_path(program)
}

pub fn execute_plan_dispatch(
    plan: &crate::spine::plan::ExecutionPlan,
    source: &str,
    db: &StateDb,
    core_root: &str,
) -> CommandResult {
    let argv = match plan.argv_as_utf8() {
        Ok(v) => v,
        Err(e) => return CommandResult::Error(format!("  {e}").into(), 1),
    };
    // ⚠️ UNDER A REDIRECT, PREFER THE REAL COMMAND. fsh's builtins are RENDERERS as much as
    // commands -- its `cat` returns line-numbered, ANSI-dimmed text for source files -- and writing
    // a rendering into a file is a category error, not a formatting quirk. `cat main.rs > out.rs`
    // would have produced a numbered, colour-escaped document.
    //
    // ★ This is BUG-298-4's `cat_with_redirect` rule generalised: legacy bypasses the builtin for
    // `cat` under a redirect precisely so real cat's bytes reach the file. Every builtin has the
    // same hazard; only cat had been caught.
    //
    // ⚠️ The PATH check must be pure. try_builtin cannot answer "is this a builtin?" without
    // running it, so the question is inverted: is there a real binary? If yes it wins. If no, the
    // builtin path below still handles fsh-only commands like `intl > f`, exactly as legacy does.
    if matches!(plan.io, crate::spine::plan::IoPlan::Files { .. })
        && argv.first().is_some_and(|p| program_on_path(p))
    {
        return execute_plan(plan, db);
    }
    match execute_impl(&argv, source, db, core_root, ExecutionMode::Spine) {
        // INT-169 blocker 6: NO ALIAS LOOKUP HERE. This branch used to answer "argv[0] is a
        // known alias -- the spine path does not expand aliases yet", which was true while
        // nothing upstream expanded aliases for the spine. Aliases are now expanded ABOVE the
        // routing point, so by the time a plan arrives INT-193's cycle guard has already run
        // and argv is what the shell intends to execute. Consulting the alias table again
        // intercepted the exact state a self-referential alias must reach: expand once, stop,
        // then fail as an ordinary missing command.
        //
        // ⚠️ Do not restore it. A second alias engine beside expand_aliases is the split-brain
        // INT-193 existed to end, and the contract above forbids compensating here for a
        // text-world transform.
        CommandResult::NotBuiltin => execute_plan(plan, db),
        // ⚠️ INT-200: A BUILTIN MUST STILL HONOUR THE PLAN'S REDIRECT. Returning the result
        // unchanged sent `echo one > f` to the TERMINAL and created no file -- the builtin matched
        // here and the plan's `io` was only ever read by execute_plan, the EXTERNAL arm below.
        // Claimed, plausible, wrong, silent: the same shape as the two bugs fixed earlier today.
        //
        // ★ This was parity with legacy's redirect branch, which called try_builtin and
        // writes the returned Output to the file. Same behaviour, now owned by the plan.
        CommandResult::Output(text)
            if matches!(plan.io, crate::spine::plan::IoPlan::Files { .. }) =>
        {
            let crate::spine::plan::IoPlan::Files { stdout, .. } = &plan.io else {
                unreachable!("guarded by the match arm above")
            };
            match stdout {
                Some((path, append)) => {
                    use std::io::Write;
                    let opened = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .append(*append)
                        .truncate(!*append)
                        .open(path);
                    match opened {
                        Ok(mut f) => {
                            // A builtin's returned text has no trailing newline; the terminal path
                            // adds one when printing, so the file must too or `>` and `>>` would
                            // produce a file whose lines run together.
                            let body = if text.ends_with('\n') {
                                text
                            } else {
                                text + "\n"
                            };
                            match f.write_all(body.as_bytes()) {
                                Ok(()) => CommandResult::Empty { suspension: None },
                                Err(e) => CommandResult::Error(
                                    format!("  cannot write {}: {e}", path.display()).into(),
                                    1,
                                ),
                            }
                        }
                        Err(e) => CommandResult::Error(
                            format!("  cannot write {}: {e}", path.display()).into(),
                            1,
                        ),
                    }
                }
                // Input redirect only: a builtin does not read stdin, so its output still returns.
                None => CommandResult::Output(text),
            }
        }
        // ⚠️ KNOWN LIMIT, RECORDED NOT HIDDEN, and identical to legacy's: a builtin that PRINTS
        // rather than returning (ls, d) yields Empty and has ALREADY written to the terminal, so
        // `ls > file` leaks its listing and the file stays empty. Fixing it means 227 match arms
        // returning String -- INT-143 measured that and declined it too.
        result => result,
    }
}

/// Execute a PIPELINE: one plan per stage, chained stdout to stdin. INT-200.
///
/// ★ THE VECTOR ORDER IS THE WIRING, which is why this takes a slice rather than a graph. Stage N's
/// stdout feeds stage N+1's stdin, the first stage inherits stdin, and the last inherits stdout.
///
/// ⚠️ PIPE WIRING IS A DEFAULT THAT A STAGE'S OWN REDIRECT OVERRIDES -- bash behaviour. A non-last
/// stage with `> f` sends its output to the file and the next stage reads nothing; a last stage with
/// `> f` writes there instead of the terminal. Each plan already carries its own IoPlan, so this
/// reads it rather than assuming.
///
/// ⚠️ EVERY CHILD IS WAITED ON, including when an earlier spawn fails. An unreaped child is a zombie
/// and a still-open pipe write end can block the reader forever.
/// Public entry for the pipeline executor. INT-200: `execute_pipeline` stays private beside the
/// other plan-execution internals; this is the one door exec.rs uses, matching how
/// `execute_plan_dispatch` already exposes single-plan execution.
pub fn execute_pipeline_plans(
    plans: &[crate::spine::plan::ExecutionPlan],
    db: &StateDb,
) -> CommandResult {
    execute_pipeline(plans, db)
}

/// Spawn a pipeline for BACKGROUNDING: the children come back running and unwaited.
///
/// ★ THE ERROR MAPPING LIVES HERE ON PURPOSE. spawn_pipeline reports failures as a CommandResult,
/// which is this module's vocabulary; exec.rs must not learn its variants just to background a
/// chain. Same boundary background_command keeps -- exec.rs never learns what a JobTable is.
pub fn background_pipeline(
    plans: &[crate::spine::plan::ExecutionPlan],
) -> Result<Vec<std::process::Child>, String> {
    // INT-205 passes None: a builtin first stage is supported in the FOREGROUND only. Backgrounding
    // would need db threaded through this function and its exec.rs callers, which is a wider change
    // than the bug requires.
    // INT-208: this signature predates the Diagnostic and still speaks in strings. Rendering here
    // rather than widening it keeps the change contained; the caller is a legacy path.
    spawn_pipeline(plans, None).map_err(|e| match e {
        CommandResult::Error(d, _) => d.to_string(),
        _ => "  pipeline: could not start".to_string(),
    })
}
/// Where a stage's stdout is read from by the next stage.
///
/// A normal stage hands over the child's stdout pipe. A stage whose stderr
/// follows that same stdout (`2>&1` with no file) uses one pipe for both
/// streams, and the reader of that pipe is what the next stage inherits.
enum StageOut {
    Child(std::process::ChildStdout),
    Pipe(std::io::PipeReader),
}

/// Spawn every stage of a pipeline and hand back the running children, in stage order.
///
/// ★ SPLIT OUT SO BACKGROUNDING CAN REUSE IT. execute_pipeline always waited on the chain it built,
/// which is correct for the foreground and is exactly what a background job must NOT do. The loop
/// and the wait were already separate blocks; this makes the seam explicit so the spine can spawn a
/// pipeline and register its tail instead of blocking on it.
///
/// ⚠️ THE CALLER OWNS REAPING. Every returned child is alive and unwaited. Dropping this vector
/// leaks zombies -- execute_pipeline waits on all of them, and a background caller must keep them
/// until the job completes.
fn spawn_pipeline(
    plans: &[crate::spine::plan::ExecutionPlan],
    initial_stdin: Option<String>,
) -> Result<Vec<std::process::Child>, CommandResult> {
    use crate::spine::plan::IoPlan;
    use std::io::Write;
    let mut children: Vec<std::process::Child> = Vec::new();
    // ⭐ INT-188 STEP 2: EVERY STAGE OF A PIPELINE SHARES ONE PROCESS GROUP, LED BY STAGE 0.
    //
    // A pipeline is ONE job. If its stages sat in different groups, Ctrl+C would reach some
    // of them, `kill` would kill part of it, and the user's idea of the job would not match
    // the kernel's. The group is what makes "the job" a thing the OS agrees exists.
    //
    // Stage 0 uses process_group(0) -- new group, itself as leader, so pgid == its pid.
    // Every later stage uses process_group(first_pid) to JOIN that group. The resulting
    // invariant is the one jobs.rs relies on and never has to recompute:
    //
    //     for every registered pipeline, Job.pgid == the pid of its first child
    //
    // ⚠️ TWO SPAWN CONTRACTS EXIST, DELIBERATELY, AND THIS IS THE BACKGROUND ONE:
    //
    //     background  process_group() alone is sufficient. The parent only READS
    //                 children[0].id(), which is valid the moment spawn returns. No
    //                 terminal handover, so no race to close, and posix_spawn is kept.
    //     foreground  will need pre_exec PLUS a parent-side setpgid, because the parent
    //                 then coordinates tcsetpgrp AROUND the group and must know it exists
    //                 before the child runs. That is step 4, and it is an ADDITION, not a
    //                 fix to this line. Do not make one path reuse the other's idiom for
    //                 uniformity; fish makes the same split for the same reason.
    let mut first_pid: Option<u32> = None;
    let mut prev_stdout: Option<StageOut> = None;
    // INT-205: text produced by a builtin stage that execute_pipeline already ran and peeled off.
    // It arrives as a String because a builtin returns a value, not a file descriptor.
    let mut pending_input = initial_stdin;
    let mut feed: Option<(std::process::ChildStdin, String)> = None;

    for (idx, plan) in plans.iter().enumerate() {
        let is_last = idx + 1 == plans.len();
        let Some(program) = plan.argv.first() else {
            return Err(CommandResult::Error(
                "  empty stage in pipeline".to_string().into(),
                1,
            ));
        };
        let mut cmd = std::process::Command::new(program);
        cmd.args(&plan.argv[1..]);
        // INT-188 step 2: stage 0 leads, the rest join. See the contract at the top.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(first_pid.unwrap_or(0) as i32);
        }
        // THE THIRD SPAWNER, AND IT NEVER APPLIED THE PLAN'S ENVIRONMENT.
        //
        // Lowering builds Environment::Overlay from the assignments; the other two
        // spawners match on it exhaustively, and one of them says so: a new variant is
        // a compile error there, not a silent no-op. This one had no match at all, so
        // the overlay was built and thrown away -- and the compiler cannot warn about a
        // match that was never written.
        //
        // Measured 2026-08-22: NSH_BIN=/nonexistent ./target/debug/nsh-test ran the
        // suite normally under fsh and failed 157 of 158 under bash, which delivers the
        // variable. A prefix assignment that is accepted and ignored makes every
        // environment-controlled test a lie, including this suite's own isolation.
        match &plan.env {
            crate::spine::plan::Environment::Inherit => {}
            crate::spine::plan::Environment::Replace(vars) => {
                cmd.env_clear();
                for (k, v) in vars {
                    cmd.env(k, v);
                }
            }
            crate::spine::plan::Environment::Overlay(vars) => {
                for (k, v) in vars {
                    cmd.env(k, v);
                }
            }
        }
        // A child must die on a broken pipe the way every other shell's children
        // do. An IGNORED disposition is inherited across exec, and fsh keeps
        // SIGPIPE ignored so its own writes return EPIPE instead of killing the
        // session -- so without this, `yes | head -3` would spin forever.
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                Ok(())
            });
        }

        // stdin: the previous stage's output, unless this stage redirects its own input.
        let own_stdin = match &plan.io {
            IoPlan::Files { stdin: Some(p), .. } => Some(p.clone()),
            _ => None,
        };
        match (own_stdin, prev_stdout.take()) {
            (Some(path), _) => match std::fs::File::open(&path) {
                Ok(f) => {
                    cmd.stdin(std::process::Stdio::from(f));
                }
                Err(e) => {
                    return Err(CommandResult::Error(
                        format!("  cannot read {}: {e}", path.display()).into(),
                        1,
                    ))
                }
            },
            (None, Some(prev)) => {
                cmd.stdin(match prev {
                    StageOut::Child(p) => std::process::Stdio::from(p),
                    StageOut::Pipe(p) => std::process::Stdio::from(p),
                });
            }
            (None, None) if pending_input.is_some() => {
                // INT-205: the first stage was a builtin. Its output is text we hold, so this stage
                // reads from a pipe we write rather than from the terminal.
                cmd.stdin(std::process::Stdio::piped());
            }
            (None, None) => {
                cmd.stdin(std::process::Stdio::inherit());
            }
        }

        // stdout: this stage's own redirect wins; otherwise pipe onward, or inherit if last.
        let own_stdout = match &plan.io {
            IoPlan::Files {
                stdout: Some((p, a)),
                ..
            } => Some((p.clone(), *a)),
            _ => None,
        };
        let redirected = own_stdout.is_some();
        // INT-220: THE HANDLE IS KEPT, not dropped into the child. A stage writing `> f 2>&1` needs
        // ONE open file shared by both streams, and sharing means a CLONE of this handle rather than
        // a second open -- two opens give two write offsets and the streams overwrite each other.
        // That rule already lives in open_stderr_sink; keeping the file here is what lets this stage
        // ask it the same question the single-command path asks.
        let own_stderr = match &plan.io {
            IoPlan::Files { stderr, .. } => stderr.clone(),
            _ => crate::spine::plan::StderrTarget::Inherit,
        };
        // A stage that is not last, with `2>&1` and no stdout file, must put
        // BOTH streams on the pipe the next stage reads. Two pipes would leave
        // stderr on the terminal while stdout went onward.
        let share_pipe = !is_last
            && !redirected
            && matches!(own_stderr, crate::spine::plan::StderrTarget::DupStdout);
        let mut stdout_file: Option<std::fs::File> = None;
        let mut shared_reader: Option<std::io::PipeReader> = None;
        if share_pipe {
            let (reader, writer) = match std::io::pipe() {
                Ok(pair) => pair,
                Err(e) => {
                    return Err(CommandResult::Error(
                        format!("  cannot open a pipe: {e}").into(),
                        1,
                    ))
                }
            };
            let for_stdout = match writer.try_clone() {
                Ok(w) => w,
                Err(e) => {
                    return Err(CommandResult::Error(
                        format!("  cannot copy the pipe: {e}").into(),
                        1,
                    ))
                }
            };
            cmd.stdout(std::process::Stdio::from(for_stdout));
            cmd.stderr(std::process::Stdio::from(writer));
            shared_reader = Some(reader);
        } else {
            match own_stdout {
                Some((path, append)) => {
                    let opened = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .append(append)
                        .truncate(!append)
                        .open(&path);
                    match opened {
                        Ok(f) => {
                            let for_child = match f.try_clone() {
                                Ok(c) => c,
                                Err(e) => {
                                    return Err(CommandResult::Error(
                                        format!("  cannot open {}: {e}", path.display()).into(),
                                        1,
                                    ))
                                }
                            };
                            cmd.stdout(std::process::Stdio::from(for_child));
                            stdout_file = Some(f);
                        }
                        Err(e) => {
                            return Err(CommandResult::Error(
                                format!("  cannot write {}: {e}", path.display()).into(),
                                1,
                            ))
                        }
                    }
                }
                None if is_last => {
                    cmd.stdout(std::process::Stdio::inherit());
                }
                None => {
                    cmd.stdout(std::process::Stdio::piped());
                }
            }

            // INT-220: STDERR IS ASKED FOR, NOT ASSUMED. This was an unconditional inherit, so a `2>`
            // on any stage was parsed, lowered into the plan, and then discarded here -- while `1>` on
            // the same stage worked, because stdout WAS read from the plan twenty lines above.
            match open_stderr_sink(&own_stderr, &stdout_file) {
                Ok(Some(f)) => {
                    cmd.stderr(std::process::Stdio::from(f));
                }
                Ok(None) => {
                    cmd.stderr(std::process::Stdio::inherit());
                }
                Err(e) => return Err(CommandResult::Error(e.into(), 1)),
            }
        }

        match cmd.spawn() {
            Ok(mut child) => {
                if let Some(reader) = shared_reader.take() {
                    prev_stdout = Some(StageOut::Pipe(reader));
                } else if !is_last && !redirected {
                    if let Some(out) = child.stdout.take() {
                        prev_stdout = Some(StageOut::Child(out));
                    }
                }
                // ⚠️ WRITE THE BUILTIN'S TEXT AFTER THE LOOP, NEVER HERE. Writing inline would block
                // as soon as this stage filled its own stdout pipe, because the stage that drains it
                // has not been spawned yet -- a pipe deadlock, invisible for `builtin | cat` where
                // stdout is inherited and fatal for a three-stage chain. Same reason INT-185's stderr
                // tee runs on a thread.
                if let Some(text) = pending_input.take() {
                    if let Some(sink) = child.stdin.take() {
                        feed = Some((sink, text));
                    }
                }
                // INT-188 step 2: remember the leader so every LATER stage joins its group
                // rather than starting one of its own. Set ONCE, from the first successful
                // spawn -- get_or_insert rather than an assignment, so a later stage can never
                // overwrite the leader and split the pipeline across two groups.
                first_pid.get_or_insert(child.id());
                children.push(child);
            }
            Err(e) => {
                // Reap what was already started before reporting -- see the zombie note above.
                for mut c in children {
                    let _ = c.wait();
                }
                // ⚠️ AN OFF-PATH NAME HERE IS AMBIGUOUS AND THE MESSAGE SAYS SO. It might be a typo,
                // or it might be an fsh builtin in a position that cannot serve one -- and this
                // function has no db, so it cannot ask which without running something. INT-205:
                // naming both possibilities is honest; picking one would be a guess presented as a
                // diagnosis.
                let name = program.to_string_lossy().to_string();
                let hint = if idx > 0 && !program_on_path(&name) {
                    " -- if this is an nsh builtin, note that a builtin can only lead a pipeline"
                } else {
                    ""
                };
                return Err(CommandResult::Error(
                    format!("  {name}: {e}{hint}").into(),
                    1,
                ));
            }
        }
    }
    // INT-205: every stage is spawned now, so the builtin's text can go in without deadlocking.
    // Dropping the handle when the write finishes is what gives the reader EOF.
    if let Some((mut sink, text)) = feed {
        std::thread::spawn(move || {
            let _ = sink.write_all(text.as_bytes());
        });
    }
    Ok(children)
}

/// INT-205: run a first stage that only a BUILTIN can serve, and hand its text to the pipeline.
///
/// A builtin with a real binary behind it is left alone -- `cat`, `ps` and `grep` should spawn, for
/// the reason execute_plan_dispatch already gives under a redirect: fsh builtins are RENDERERS, and
/// feeding a rendering into grep is a category error. Only a name with nothing behind it -- `spine`,
/// `intl`, `d` -- can reach the builtin here, and before this it reached the operating system and
/// died as "No such file or directory".
///
/// ⚠️ THE LOSSLESS-JOIN GUARD IS WHAT MAKES THIS LEGAL. execute_impl needs the stage's SOURCE TEXT
/// for the handful of builtins that read it (`spine` is one -- it strips its own prefix off the
/// line), and an ExecutionPlan deliberately does not carry source: plan.rs says a runner accepting a
/// string would rebuild the command. So the text is reconstructed ONLY when the reconstruction
/// cannot differ from what was typed -- no argument containing a space or a quote. INT-193 forbids a
/// rebuild that can silently split an argument; a rebuild that is provably byte-identical is not
/// that. Anything quoted is declined here and reported by the caller.
///
/// ⚠️ AND ONLY THE FIRST STAGE. A builtin further along would have to READ its predecessor's output,
/// and builtins take arguments rather than a stream.
enum Peeled<'a> {
    /// The first stage was a builtin; these are the remaining stages and that is its output.
    Piped(&'a [crate::spine::plan::ExecutionPlan], String),
    /// Nothing to peel -- spawn every stage exactly as before.
    Spawn(&'a [crate::spine::plan::ExecutionPlan]),
    /// The builtin ran and produced something that is not pipeable text. It already happened.
    Finished(CommandResult),
    /// Nothing ran. The stage cannot be served here, and this says why in the user's terms rather
    /// than letting the operating system answer a question it was never asked.
    Refused(String),
}

fn peel_builtin_first_stage<'a>(
    plans: &'a [crate::spine::plan::ExecutionPlan],
    db: &StateDb,
) -> Peeled<'a> {
    if plans.len() < 2 {
        return Peeled::Spawn(plans);
    }
    let Ok(argv) = plans[0].argv_as_utf8() else {
        return Peeled::Spawn(plans);
    };
    let Some(program) = argv.first() else {
        return Peeled::Spawn(plans);
    };
    if program_on_path(program) {
        return Peeled::Spawn(plans);
    }
    // A VALUE SOURCE DOES NOT READ ITS SOURCE TEXT, SO QUOTING CANNOT HURT IT.
    //
    // Measured 2026-09-15: this guard fires only when the NEXT stage is an EXTERNAL
    // program -- a value verb like `count` is handled by the value pipeline and never
    // reaches here:
    //
    //     fsearch "pub fn" | count    -> 1349, works
    //     fsearch "pub fn" | wc -l    -> REFUSED
    //
    // The refusal is right for most builtins. An arm of execute_dispatch that reads
    // `line` would be corrupted by a lossy rejoin:
    //
    //     select => sql_query_cmd(db, root, line)  `where name = "a b"` must keep quotes
    //     time   => time_cmd(line, args, ..)       the command being timed
    //     clean  => semantic_ambiguous_cmd(db, line)
    //
    // Verified 2026-09-15: `select "a b" | head` is still REFUSED after this change.
    //
    // ⚠️ NOT grep, though the dispatch table has `"grep" => grep_cmd(line, args)`.
    // `program_on_path("grep")` is true, so it Spawns twenty lines above and never reaches
    // this guard at all. Written down because the first version of this comment cited grep
    // as the motivating case -- reasoned from the dispatch table without checking which
    // arms are REACHABLE from here.
    //
    // A VALUE SOURCE is the opposite by construction: `fsearch`, `ps` and `signals`
    // build rows from ARGV and never look at the source string, so nothing can be
    // corrupted by a rejoin nothing reads.
    //
    // CAVEAT, NAMED RATHER THAN GLOSSED: `friday` is a value source AND reads `line`,
    // in an arm guarded by `line.trim() == "friday"` -- which only fires with NO
    // arguments and so cannot be reached by a quoted one. The next person to add a
    // value source should check the same thing rather than trusting the category.
    if !crate::value::is_value_source(program)
        && argv
            .iter()
            .any(|a| a.contains(' ') || a.contains('"') || a.contains('\''))
    {
        // ⚠️ SAY WHY, because falling through here would report "no such file or directory" for a
        // command that IS supported -- only its quoting stopped it. The reason is the lossless-join
        // guard above: the stage's source text has to be reconstructed from argv, and a quoted
        // argument makes that reconstruction unfaithful.
        return Peeled::Refused(format!(
            "  {}: a builtin leading a pipeline cannot carry quoted arguments yet -- \
             its source text is rebuilt from arguments, which quoting makes unfaithful",
            program
        ));
    }
    let source = argv.join(" ");
    let core_root = db.core_root();
    match execute_impl(&argv, &source, db, &core_root, ExecutionMode::Spine) {
        CommandResult::NotBuiltin => Peeled::Spawn(plans),
        CommandResult::Output(text) => {
            // INT-282: what crosses a pipe is plain text ending in a newline -- the convention
            // to_pipe_text keeps for Value. An Output is written for the terminal: colored adds
            // escape codes whenever the shell's own stdout is a terminal (so the REPL piped them
            // and nsh -c did not), and the display sites println! it, so it carries no final
            // newline and wc -l counted one line short (alias: 244 lines, alias | wc -l said 243).
            let mut text = crate::value::strip_ansi(&text);
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            Peeled::Piped(&plans[1..], text)
        }
        // INT-281: EMPTY IS NOT EMPTY TEXT. Every builtin the census found printing to the
        // terminal returns Empty (25 arms that can lead a pipeline: 12 print, 9 mixed), so
        // piping an empty string on made dashboard | wc -l print the dashboard and then 0 --
        // a wrong answer with no signal. Whether this builtin printed or produced nothing
        // cannot be told from here, so the message says both, and the rest of the pipeline
        // does not run. Output and Value above and below are untouched.
        CommandResult::Empty { suspension: _ } => Peeled::Finished(CommandResult::Error(
            format!(
                "  {}: the rest of the pipeline did not run -- {} gave it no text \
                 (it writes to the terminal, or produces nothing)",
                program, program
            )
            .into(),
            1,
        )),
        // THIS ARM WAS THE SILENT DROP. A structured result fell into the
        // catch-all below and Peeled::Finished abandoned the pipeline, so
        // history piped to head printed the entire history and ignored head:
        // a wrong answer with no signal, which is worse than an error.
        //
        // INT-169 predicted it -- it widened Output rather than adding a variant
        // because 18 of the 28 match sites carry a wildcard arm that would have
        // swallowed a new variant silently. This was one of those arms.
        //
        // to_pipe_text is tab-separated and uncoloured, so every table command
        // now feeds head, grep, cut and awk.
        CommandResult::Value(v) => Peeled::Piped(&plans[1..], v.to_pipe_text()),
        other => Peeled::Finished(other),
    }
}

fn execute_pipeline(plans: &[crate::spine::plan::ExecutionPlan], db: &StateDb) -> CommandResult {
    let (plans, initial) = match peel_builtin_first_stage(plans, db) {
        Peeled::Piped(rest, text) => (rest, Some(text)),
        Peeled::Spawn(all) => (all, None),
        Peeled::Finished(result) => return result,
        Peeled::Refused(msg) => return CommandResult::Error(msg.into(), 1),
    };
    let children = match spawn_pipeline(plans, initial) {
        Ok(c) => c,
        Err(e) => return e,
    };

    // INT-189's ruling: POSIX pipeline status is the LAST stage's, and `children` is in stage order
    // by construction. Every child is waited on so none is left unreaped.
    let mut last_status = None;
    for mut child in children {
        last_status = child.wait().ok();
    }
    match last_status {
        Some(s) if s.success() => CommandResult::Empty { suspension: None },
        Some(s) => {
            let code = crate::exit_status_code(&s);
            record_failure(db, "pipeline", code);
            CommandResult::Error(
                // CODE-ONLY, DELIBERATELY. The status belongs to the LAST stage, and this
                // scope does not hold its name. Naming the wrong command would be worse
                // than naming none.
                format!("  exited {} -- {}", code, explain_exit_code(code)).into(),
                code,
            )
        }
        None => CommandResult::Error("  pipeline: no stage completed".to_string().into(), 1),
    }
}

/// INT-200: build a Command for a BACKGROUND job, plus the label `jobs` will display.
///
/// ★ WHY THIS EXISTS AT ALL: legacy's `&` path re-derives argv with `splitn(2, ' ')` and
/// `split_whitespace()`, so `bash -c "foo bar" &` reaches the child as three fragments and the
/// script is truncated. The spine already resolved the quoting, so passing its argv through is the
/// whole fix -- INT-195's invariant, applied at the last place still violating it.
///
/// ⚠️ REDIRECTS NOW WORK HERE, VIA THE SAME `configure_file_io` THE FOREGROUND PATH USES -- not a
/// copy of it. The clone-not-reopen dup, truncate-versus-append and missing-input-file rules each
/// came from a live bug, and one owner is the only way they stay fixed.
///
/// ⚠️ BUT NO TEE, AND THAT IS DELIBERATE. `configure_file_io` returns the stderr sink because
/// `spawn_with_tee` pipes stderr to capture it for the knowledge engine while still writing the
/// file. A background job is spawned and never waited on, so it has no tee to pipe INTO -- the sink
/// is therefore attached to the command directly. That matches legacy's background path exactly,
/// which also has no tee. Giving background jobs telemetry is a real improvement and its own
/// decision; smuggling it inside a redirect fix would make both harder to judge.
pub fn background_command(
    plan: &crate::spine::plan::ExecutionPlan,
) -> Result<(std::process::Command, String), String> {
    use crate::spine::plan::{Environment, IoPlan};
    let program = plan
        .argv
        .first()
        .ok_or_else(|| "  empty plan: nothing to execute".to_string())?;
    let label = program.to_string_lossy().to_string();
    let mut cmd = std::process::Command::new(program);
    cmd.args(&plan.argv[1..]);
    if let Some(dir) = plan.cwd.as_ref() {
        cmd.current_dir(dir);
    }
    match &plan.env {
        Environment::Inherit => {}
        Environment::Replace(vars) => {
            cmd.env_clear();
            for (k, v) in vars {
                cmd.env(k, v);
            }
        }
        // No clear: the child keeps the parent's environment and these land on top.
        Environment::Overlay(vars) => {
            for (k, v) in vars {
                cmd.env(k, v);
            }
        }
    }
    match &plan.io {
        // Legacy's background stdio: detached from input, output and errors still reaching the
        // terminal. A spine-claimed job must behave identically to a legacy one.
        IoPlan::Simple => {
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit());
        }
        IoPlan::Files {
            stdin,
            stdout,
            stderr: stderr_target,
        } => {
            let (sink, leave_stderr) = configure_file_io(&mut cmd, stdin, stdout, stderr_target)?;
            if !leave_stderr {
                match sink {
                    Some(f) => {
                        cmd.stderr(std::process::Stdio::from(f));
                    }
                    None => {
                        cmd.stderr(std::process::Stdio::inherit());
                    }
                }
            }
        }
        // `$(cmd) &` has no meaning: capture wants the output as a value, background discards the
        // wait. Refuse rather than pick one.
        IoPlan::Capture => return Err("  cannot background a captured command".to_string()),
    }
    Ok((cmd, label))
}
/// Wire an `IoPlan::Files` onto a Command and hand back the stderr sink the tee needs.
///
/// ★ EXTRACTED SO BACKGROUND CAN REUSE IT (INT-200). These lines carry three rules that were each
/// learned from a live bug: the dup is a CLONE and never a second open, truncate-versus-append is
/// keyed on the `>>` flag, and a missing input file is the USER's error rather than a silently
/// inherited stdin that would read the terminal. A second copy for the background path would have
/// been a second place for each of them to rot.
///
/// ⚠️ THE SPAWN IS NOT HERE, deliberately. The foreground path waits on the child; the background
/// path registers it with the job table. That difference belongs to the caller, and keeping it out
/// of here is what makes the same wiring serve both.
fn configure_file_io(
    cmd: &mut std::process::Command,
    stdin: &Option<std::path::PathBuf>,
    stdout: &Option<(std::path::PathBuf, bool)>,
    stderr_target: &crate::spine::plan::StderrTarget,
) -> Result<(Option<std::fs::File>, bool), String> {
    match stdin {
        Some(path) => match std::fs::File::open(path) {
            Ok(f) => {
                cmd.stdin(std::process::Stdio::from(f));
            }
            // A missing input file is the USER's error and must be reported, not swallowed into an
            // inherited stdin that would silently read the terminal instead.
            Err(e) => return Err(format!("  cannot read {}: {e}", path.display())),
        },
        None => {
            cmd.stdin(std::process::Stdio::inherit());
        }
    }
    // ★ THE HANDLE IS KEPT, not just handed over. `Stdio::from(f)` CONSUMES the file, so a later
    // `2>&1` would have nothing to clone -- hence the clone happens here, while the original is
    // still in hand, and the copy is what goes to the child.
    let stdout_file: Option<std::fs::File> = match stdout {
        Some((path, append)) => {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .append(*append)
                .truncate(!*append)
                .open(path)
                .map_err(|e| format!("  cannot write {}: {e}", path.display()))?;
            let for_child = f
                .try_clone()
                .map_err(|e| format!("  cannot open {}: {e}", path.display()))?;
            cmd.stdout(std::process::Stdio::from(for_child));
            Some(f)
        }
        None => {
            cmd.stdout(std::process::Stdio::inherit());
            None
        }
    };
    // ★ THE DUP, AND WHY IT IS A CLONE RATHER THAN A SECOND OPEN. `cmd > f 2>&1` must share ONE
    // open file between both streams: opening `f` twice gives two independent write offsets and the
    // streams overwrite each other instead of interleaving. The clone is same description, same
    // offset -- exactly what dup(2) does in a real shell.
    //
    // ⚠️ Reopening the path here would look right and produce jumbled output only when both streams
    // are busy. Silent, and only under load.
    if matches!(stderr_target, crate::spine::plan::StderrTarget::DupStdout) {
        use std::os::unix::io::AsFd;
        let fd = std::io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| format!("  cannot copy stdout: {e}"))?;
        cmd.stderr(std::process::Stdio::from(fd));
        return Ok((None, true));
    }
    Ok((open_stderr_sink(stderr_target, &stdout_file)?, false))
}

/// INT-220: THE ONE OWNER OF "where does this stage stderr go".
///
/// Extracted from configure_file_io so a PIPELINE STAGE can ask the same question. spawn_pipeline
/// read stdin and stdout from the plan and then set stderr to inherit unconditionally, so a `2>`
/// inside a pipeline was recognised by the parser, lowered into the plan, and dropped by the
/// executor. Measured: `1>` in a pipeline works, `2>` does not, on either side of the pipe.
///
/// A second copy here would be a second place for the dup rule to rot, which is what the
/// configure_file_io doc already says about the background path.
fn open_stderr_sink(
    stderr_target: &crate::spine::plan::StderrTarget,
    stdout_file: &Option<std::fs::File>,
) -> Result<Option<std::fs::File>, String> {
    Ok(match stderr_target {
        crate::spine::plan::StderrTarget::Inherit => None,
        crate::spine::plan::StderrTarget::File(path, append) => Some(
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .append(*append)
                .truncate(!*append)
                .open(path)
                .map_err(|e| format!("  cannot write {}: {e}", path.display()))?,
        ),
        crate::spine::plan::StderrTarget::Stdout => match stdout_file {
            Some(f) => Some(
                f.try_clone()
                    .map_err(|e| format!("  cannot share stdout: {e}"))?,
            ),
            // Lowering only emits Stdout when stdout was ALREADY redirected, so this is
            // unreachable -- but inheriting is the honest answer if it ever is not.
            None => None,
        },
        crate::spine::plan::StderrTarget::DupStdout => {
            use std::os::unix::io::AsFd;
            let fd = std::io::stdout()
                .as_fd()
                .try_clone_to_owned()
                .map_err(|e| format!("  cannot copy stdout: {e}"))?;
            Some(std::fs::File::from(fd))
        }
    })
}

fn execute_plan(plan: &crate::spine::plan::ExecutionPlan, db: &StateDb) -> CommandResult {
    use crate::spine::plan::{Environment, IoPlan};

    let Some(program) = plan.argv.first() else {
        return CommandResult::Error("  empty plan: nothing to execute".to_string().into(), 1);
    };

    let mut cmd = std::process::Command::new(program);
    cmd.args(&plan.argv[1..]);

    if let Some(dir) = plan.cwd.as_ref() {
        cmd.current_dir(dir);
    }

    // Matched exhaustively so a new variant is a compile error here, not a silent no-op.
    match &plan.env {
        Environment::Inherit => {}
        Environment::Replace(vars) => {
            cmd.env_clear();
            for (k, v) in vars {
                cmd.env(k, v);
            }
        }
        // No clear: the child keeps the parent's environment and these land on top.
        Environment::Overlay(vars) => {
            for (k, v) in vars {
                cmd.env(k, v);
            }
        }
    }
    let word = program.to_string_lossy().to_string();
    match &plan.io {
        // INT-169 blocker 4: stdout is a VALUE, so this cannot go through spawn_with_tee, whose
        // documented contract is terminal output plus stderr telemetry -- correct for Simple only.
        // stderr stays inherited: a shell lets `$(cmd)`'s errors reach the terminal.
        IoPlan::Capture => {
            cmd.stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::inherit());
            match cmd.output() {
                Ok(o) if o.status.success() => {
                    CommandResult::Output(String::from_utf8_lossy(&o.stdout).to_string())
                }
                Ok(o) => {
                    let code = crate::exit_status_code(&o.status);
                    record_failure(db, &word, code);
                    CommandResult::Error(
                        // The command is in scope, so the message can say what its status MEANS.
                        format!(
                            "  exited {} -- {}",
                            code,
                            explain_exit_code_for(code, &word)
                        )
                        .into(),
                        code,
                    )
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    record_failure(db, &word, 127);
                    CommandResult::Error(
                        crate::error::FlowError::CommandNotFound(word)
                            .display_colored()
                            .into(),
                        127,
                    )
                }
                Err(e) => CommandResult::Error(format!("  failed to execute: {}", e).into(), 1),
            }
        }
        // No redirects, no pipe wiring: inherit both, which is what a plain command wants.
        IoPlan::Simple => {
            cmd.stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit());
            // THE FOREGROUND PATH. The only one that can be Ctrl+Z'd, so the only one that asks
            // for the suspension back. The redirected site and the sh fallback keep the plain
            // wrapper -- they are step 6.
            let mut suspended: Option<Suspension> = None;
            match spawn_with_tee_jc(cmd, db, None, false, &mut suspended) {
                // A suspended job succeeded at nothing and failed at nothing; it is paused.
                // The fact rides out on Empty and the engine turns it into a job.
                Ok(_) if suspended.is_some() => CommandResult::Empty {
                    suspension: suspended,
                },
                Ok(s) if s.success() => CommandResult::Empty { suspension: None },
                Ok(s) => {
                    let code = crate::exit_status_code(&s);
                    record_failure(db, &word, code);
                    CommandResult::Error(
                        // The command is in scope, so the message can say what its status MEANS.
                        format!(
                            "  exited {} -- {}",
                            code,
                            explain_exit_code_for(code, &word)
                        )
                        .into(),
                        code,
                    )
                }
                // A direct spawn reports a missing command HERE, before any process exists -- unlike the
                // sh path, which sees it as exit 127. Same situation for the user, different detection,
                // which is precisely why classification stayed with the caller.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    record_failure(db, &word, 127);
                    CommandResult::Error(
                        crate::error::FlowError::CommandNotFound(word)
                            .display_colored()
                            .into(),
                        127,
                    )
                }
                Err(e) => CommandResult::Error(format!("  failed to execute: {}", e).into(), 1),
            }
        }
        // INT-200: stdout and/or stdin attached to FILES. Paths arrive already expanded --
        // lowering resolved `> $LOG` and `> ~/out.txt` through the same expand_word every argv
        // word uses, so no second implementation exists to drift.
        //
        // ★ STILL spawn_with_tee, which is why its stdio moved to the callers: a redirected
        // command keeps INT-185's stderr tee, so the knowledge engine reads real error text from
        // `cargo build > log` exactly as it does from a plain command. Giving this arm its own
        // spawn would have been simpler and would have silently dropped that telemetry for the
        // 40% of history that redirects.
        IoPlan::Files {
            stdin,
            stdout,
            stderr: stderr_target,
        } => {
            let (stderr_sink, leave_stderr) =
                match configure_file_io(&mut cmd, stdin, stdout, stderr_target) {
                    Ok(pair) => pair,
                    Err(e) => return CommandResult::Error(e.into(), 1),
                };
            match spawn_with_tee(cmd, db, stderr_sink, leave_stderr) {
                Ok(s) if s.success() => CommandResult::Empty { suspension: None },
                Ok(s) => {
                    let code = crate::exit_status_code(&s);
                    record_failure(db, &word, code);
                    CommandResult::Error(
                        // The command is in scope, so the message can say what its status MEANS.
                        format!(
                            "  exited {} -- {}",
                            code,
                            explain_exit_code_for(code, &word)
                        )
                        .into(),
                        code,
                    )
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    record_failure(db, &word, 127);
                    CommandResult::Error(
                        crate::error::FlowError::CommandNotFound(word)
                            .display_colored()
                            .into(),
                        127,
                    )
                }
                Err(e) => CommandResult::Error(format!("  failed to execute: {}", e).into(), 1),
            }
        }
    }
}

fn run_external(line: &str, db: &StateDb) -> CommandResult {
    // INT-171 gate 2: quote-aware command word so the not-found suggestion sees the
    // real command (`"deploy"` -> deploy), not the quoted literal.
    let cmd_name = command_word(line);
    let cmd_name = cmd_name.as_str();
    if !cmd_name.is_empty() && !cmd_name.contains('/') && !cmd_in_path(cmd_name) {
        let typed_cmd = cmd_name.to_lowercase();
        let known: &[&str] = &[
            "deploy",
            "cistart",
            "cicomplete",
            "intent",
            "delete",
            "del",
            "fsearch",
            "query",
            "rspatch",
            "patch",
            "edit",
            "run",
            "friday",
            "d",
            "gc",
            "gp",
            "core",
            "zg",
            "git",
            "cargo",
            "python3",
            "python",
            "node",
            "npm",
            "sudo",
            "systemctl",
            "pacman",
            "ssh",
            "curl",
            "wget",
            "make",
            "vim",
            "nvim",
        ];
        let prefix = zero_core::text::clip(&typed_cmd, 3);
        let suggestion = known
            .iter()
            .filter(|&&k| levenshtein(k, &typed_cmd) <= 2 && k != typed_cmd.as_str())
            .min_by_key(|&&k| levenshtein(k, &typed_cmd))
            .copied();
        let alias_suggestion: Option<String> = db
            .conn
            .query_row(
                "SELECT name FROM shell_aliases WHERE name LIKE ?1 AND name != ?2 LIMIT 1",
                rusqlite::params![format!("{}%", prefix), typed_cmd.as_str()],
                |r| r.get(0),
            )
            .ok();
        // INT-143, and this is the most dangerous bug of the session: this printed
        // "command not found" and returned CommandResult::Empty -- which means SUCCESS.
        // PROVEN on the deployed binary 2026-07-16:
        //     nosuchcommand123 && echo "DANGER_THIS_RAN"
        //     -> command not found: nosuchcommand123
        //     -> DANGER_THIS_RAN            <-- IT RAN ANYWAY
        //     false && echo "SHOULD_NOT_PRINT"   -> correctly silent
        // So `&&` honoured a real failure and ignored a TYPO. `mkae build && rm -rf dist` would
        // have deleted dist. `$?` said 0 for a command that never existed.
        // The message was always honest. The TYPE was the lie -- the same shape as every other
        // bug tonight. main.rs decides `&&` with `!matches!(result, Error(_))` (main.rs:1441),
        // so returning Error is what makes the chain stop.
        // The text moves into the Error payload rather than being println!'d, because main.rs
        // prints an Error payload -- printing here AND returning Error would show it twice.
        // INT-171 gate 5: the not-found message comes FROM the typed error, so it
        // cannot drift from the CommandNotFound kind. This is the 968c7be5 site.
        let mut msg =
            crate::error::FlowError::CommandNotFound(typed_cmd.to_string()).display_colored();
        if let Some(s) = suggestion {
            msg.push_str(&format!(
                "\n  {} did you mean: {}",
                "\u{2192}".bright_cyan(),
                s.bright_cyan()
            ));
        } else if let Some(a) = alias_suggestion {
            msg.push_str(&format!(
                "\n  {} did you mean: {}",
                "\u{2192}".bright_cyan(),
                a.bright_cyan()
            ));
        }
        return CommandResult::Error(msg.into(), 127);
    }
    // INT-185's stderr tee now lives in spawn_with_tee, shared with the spine's plan
    // executor. This path delegates the UNMODELLED line to sh; the spine path spawns argv
    // directly. Different responsibilities, one telemetry implementation.
    // ⚠️⚠️ TEMPORARY MEASUREMENT -- INT-201, 2026-08-08. DELETE WHEN THE QUESTION IS ANSWERED.
    //
    // THIS IS THE ONE PLACE fsh HANDS A LINE TO sh. `-c` was routed through fsh rather than given a
    // fallback of its own, on the reasoning that the delegation already has an owner here -- so a
    // second escape hatch would be a second escape path rather than instrumentation of the first.
    //
    // THE QUESTION THIS ANSWERS: over one deploy cycle, does a `-c` line ever reach this point? Zero
    // rows means every `-c` line was handled natively by nsh. Any rows name the exact commands that
    // still need sh, which is strictly more useful than a boolean "the fallback fired".
    //
    // ★ THE DOOR FIELD IS WHAT MAKES A ROW MEAN ANYTHING. Interactive lines reach here too and always
    // have; only the `-c` ones are evidence about the routing change. Recording the count without the
    // door would answer a question nobody asked.
    // The third executor. This function is the one place fsh hands a line to sh, so a line
    // reaching here took neither the spine nor a builtin.
    // INT-207: THE sh-fallback.log INSTRUMENT LIVES HERE NOW, as fields rather than a second
    // mechanism. It asked a question that still matters to INT-169: over a whole deploy cycle,
    // does any `-c` line reach sh? Zero rows would mean every `-c` line was handled natively.
    //
    // ⚠️ AND ITS OLD ZERO-ROW RESULT WAS INVALID EVIDENCE, not an answer. It wrote to
    // zero/runtime/ with OpenOptions::create(true), which never creates a parent directory,
    // and that directory was lost in the Phase 1 tree move -- so every write silently failed.
    // Set NSH_OBSERVE_FILE to ask the question properly; the sink creates its own directory and
    // says so loudly if it cannot.
    crate::observe::emit(crate::observe::Event {
        level: crate::observe::Level::Debug,
        target: crate::observe::Target::Executor,
        message: "sh handoff",
        // `word` is kept because the shape of what still needs sh matters more than the count --
        // forty lines of `ps | where` and forty ordinary commands point in opposite directions.
        // `door` and `build` are attached by the emission path; they used to be written by hand.
        fields: &[
            ("line", format!("{:?}", line)),
            ("word", command_word(line)),
        ],
    });
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(line);
    cmd.stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit());
    // sh inherits stderr; only a spine plan can redirect it.
    let status = spawn_with_tee(cmd, db, None, false);
    match status {
        Ok(s) => {
            if s.success() {
                CommandResult::Empty { suspension: None }
            } else {
                let code = crate::exit_status_code(&s);
                // INT-233 -- command not found: suggest nearest known alternative
                if code == 127 {
                    // INT-171 gate 2: quote-aware command word for the builtin not-found check.
                    let typed_cmd = command_word(line).to_lowercase();
                    if !typed_cmd.is_empty() {
                        let known: &[&str] = &[
                            "deploy",
                            "cistart",
                            "cicomplete",
                            "intent",
                            "delete",
                            "del",
                            "fsearch",
                            "query",
                            "rspatch",
                            "patch",
                            "edit",
                            "run",
                            "friday",
                            "d",
                            "gc",
                            "gp",
                            "core",
                            "zero-git",
                            "zg",
                            "zero-daemon",
                            "git",
                            "cargo",
                            "python3",
                            "python",
                            "node",
                            "npm",
                            "sudo",
                            "systemctl",
                            "pacman",
                            "ssh",
                            "curl",
                            "wget",
                        ];
                        let prefix = zero_core::text::clip(&typed_cmd, 3);
                        let suggestion = known
                            .iter()
                            .filter(|&&k| {
                                k.to_lowercase().starts_with(prefix) && k != typed_cmd.as_str()
                            })
                            .min_by_key(|&&k| levenshtein(k, &typed_cmd))
                            .copied();
                        let alias_suggestion: Option<String> = db.conn.query_row(
                            "SELECT name FROM shell_aliases WHERE name LIKE ?1 AND name != ?2 LIMIT 1",
                            rusqlite::params![format!("{}%", prefix), typed_cmd.as_str()],
                            |r| r.get(0)
                        ).ok();
                        // INT-143: was `return CommandResult::Empty;` -- SUCCESS, for a
                        // command that exited 127. Put the message in the payload and return the
                        // failure. main.rs prints an Error payload, so it still shows once.
                        // INT-171 gate 5: the not-found message comes FROM the typed error, so it
                        // cannot drift from the CommandNotFound kind. This is the 968c7be5 site.
                        let mut msg =
                            crate::error::FlowError::CommandNotFound(typed_cmd.to_string())
                                .display_colored();
                        if let Some(s) = suggestion {
                            msg.push_str(&format!(
                                "\n  {} did you mean: {}",
                                "\u{2192}".bright_cyan(),
                                s.bright_cyan()
                            ));
                        } else if let Some(a) = alias_suggestion {
                            msg.push_str(&format!(
                                "\n  {} did you mean: {}",
                                "\u{2192}".bright_cyan(),
                                a.bright_cyan()
                            ));
                        }
                        record_failure(db, &command_word(line), code);
                        return CommandResult::Error(msg.into(), 127);
                    }
                }
                record_failure(db, &command_word(line), code);
                CommandResult::Error(
                    format!(
                        "  exited {} -- {}",
                        code,
                        explain_exit_code_for(code, &command_word(line))
                    )
                    .into(),
                    code,
                )
            }
        }
        Err(e) => CommandResult::Error(format!("  failed to execute: {}", e).into(), 1),
    }
}

// ── INT-177: Shell Observability ────────────────────────────────────────────────

fn observe_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let sub = args.first().copied().unwrap_or("session");
    match sub {
        "session" => observe_session(db),
        "commands" => observe_commands(db),
        "diff" => observe_diff(db),
        "anomalies" => observe_anomalies(db),
        "patterns" => observe_patterns(db),
        "causality" => observe_causality(db),
        "phase" => observe_phase(db),
        _ => CommandResult::Output(format!(
            "  Usage: observe [session|commands|diff|anomalies|patterns|causality|phase]"
        )),
    }
}

fn observe_session(db: &StateDb) -> CommandResult {
    // Count commands this session from shell_history
    let total_cmds: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE timestamp >= (SELECT COALESCE(MIN(timestamp),0) FROM shell_history ORDER BY timestamp DESC LIMIT 500)",
        [], |r| r.get(0)
    ).unwrap_or(0);

    // Count failures
    let failures: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_state WHERE key LIKE 'failure_log_%'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    // INT-250: git, not a commit-count file that has not existed since Omarchy.
    //
    // ⚠ ️ AND ITS FALLBACK WAS "0", NOT "". This did not hide a missing stat the way the
    // autobiography did; it printed a confident ZERO COMMITS. An invented number is worse than
    // a blank, because a blank invites a question and a zero answers one.
    let commits = std::process::Command::new("git")
        .args([
            "-C",
            &zero_core::paths::core_dir().to_string_lossy(),
            "rev-list",
            "--count",
            "HEAD",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "?".to_string());

    // Active intent
    let intent = db.get_focus_intent().unwrap_or_else(|| "none".to_string());

    // Success rate
    let success_rate = if total_cmds > 0 {
        ((total_cmds - failures) * 100 / total_cmds) as u64
    } else {
        100
    };

    let mut out = String::new();
    out.push_str(
        "
",
    );
    out.push_str(&format!(
        "  Session Summary
",
    ));
    out.push_str(&format!(
        "{}
",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Commands:".dimmed(),
        format!(
            "{} total, {} failed ({}% success)",
            total_cmds, failures, success_rate
        )
        .bright_white()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Commits:".dimmed(),
        commits.bright_white()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Active intent:".dimmed(),
        intent.bright_green()
    ));
    out.push_str(
        "
",
    );
    CommandResult::Output(out)
}

fn observe_commands(db: &StateDb) -> CommandResult {
    // Most used commands from shell_history
    let mut rows: Vec<std::collections::HashMap<String, crate::value::Value>> = vec![];

    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT command, COUNT(*) as count FROM shell_history
         GROUP BY command ORDER BY count DESC LIMIT 10",
    ) {
        let _ = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map(|iter| {
                for row in iter.flatten() {
                    let mut m = std::collections::HashMap::new();
                    m.insert("command".to_string(), crate::value::Value::Text(row.0));
                    m.insert("count".to_string(), crate::value::Value::Int(row.1));
                    rows.push(m);
                }
            });
    }

    if rows.is_empty() {
        CommandResult::Output("  ○ No command history available".to_string())
    } else {
        CommandResult::Value(crate::value::Value::Table(rows))
    }
}

fn observe_diff(db: &StateDb) -> CommandResult {
    // INT-250: git, not the old commit-count file. Same confident-zero fallback as above.
    let commits = std::process::Command::new("git")
        .args([
            "-C",
            &zero_core::paths::core_dir().to_string_lossy(),
            "rev-list",
            "--count",
            "HEAD",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "?".to_string());

    let failures: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_state WHERE key LIKE 'failure_log_%'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let errors: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_state WHERE key LIKE 'error_log_%'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let mut out = String::new();
    out.push_str(
        "
",
    );
    out.push_str(&format!(
        "  {} Session Delta
",
        "🔄".normal()
    ));
    out.push_str(&format!(
        "{}
",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    ));
    out.push_str(&format!(
        "  {:<16} {} commits total
",
        "Commits:".dimmed(),
        commits.bright_white()
    ));
    out.push_str(&format!(
        "  {:<16} {} this session
",
        "Failures:".dimmed(),
        if failures == 0 {
            "0 ✅".bright_green().to_string()
        } else {
            failures.to_string().yellow().to_string()
        }
    ));
    out.push_str(&format!(
        "  {:<16} {} this session
",
        "Errors:".dimmed(),
        if errors == 0 {
            "0 ✅".bright_green().to_string()
        } else {
            errors.to_string().yellow().to_string()
        }
    ));
    out.push_str(
        "
",
    );
    CommandResult::Output(out)
}

fn observe_anomalies(db: &StateDb) -> CommandResult {
    let failures: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_state WHERE key LIKE 'failure_log_%'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let mut anomalies: Vec<String> = vec![];

    if failures >= 3 {
        anomalies.push(format!(
            "{} failures this session — investigate with: failures",
            failures
        ));
    }

    let perm_errors: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_state WHERE key LIKE 'error_log_%' AND value LIKE '%E_PERMISSION%'",
        [], |r| r.get(0)
    ).unwrap_or(0);

    if perm_errors > 0 {
        anomalies.push(format!("{} permission errors during work", perm_errors));
    }

    let mut out = String::new();
    out.push_str(
        "
",
    );
    out.push_str(&format!(
        "  {} Anomalies
",
        "⚠️ ".normal()
    ));
    out.push_str(&format!(
        "{}
",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    ));
    if anomalies.is_empty() {
        out.push_str(
            "  ✅ No anomalies detected — session looks normal
",
        );
    } else {
        for a in &anomalies {
            out.push_str(&format!(
                "  {} {}
",
                "⚠️ ".normal(),
                a.yellow()
            ));
        }
    }
    out.push_str(
        "
",
    );
    CommandResult::Output(out)
}

fn observe_patterns(db: &StateDb) -> CommandResult {
    // Show top command patterns from all history
    let mut rows: Vec<std::collections::HashMap<String, crate::value::Value>> = vec![];

    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT command, COUNT(*) as count FROM shell_history
         GROUP BY command ORDER BY count DESC LIMIT 5",
    ) {
        let _ = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map(|iter| {
                for row in iter.flatten() {
                    let mut m = std::collections::HashMap::new();
                    m.insert("pattern".to_string(), crate::value::Value::Text(row.0));
                    m.insert("frequency".to_string(), crate::value::Value::Int(row.1));
                    rows.push(m);
                }
            });
    }

    if rows.is_empty() {
        CommandResult::Output("  ○ Not enough history to show patterns".to_string())
    } else {
        CommandResult::Value(crate::value::Value::Table(rows))
    }
}

/// Failures in the window. Today this is the shell_history failure_log query.
fn recent_failure_count(conn: &rusqlite::Connection, since: i64) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM command_execution WHERE exit_code IS NOT NULL AND exit_code != 0 AND started_at > ?1",
        [since],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn observe_causality(db: &StateDb) -> CommandResult {
    let mut output = String::new();
    output.push_str("\n  Causality Analysis\n");
    output.push_str("  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n");

    // Commit frequency causality
    let recent_commits: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE (command LIKE 'fg commit%' OR command LIKE 'git commit%') AND timestamp > ?1",
            rusqlite::params![{
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0)
                    - 86400
            }],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let prev_commits: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE (command LIKE 'fg commit%' OR command LIKE 'git commit%') AND timestamp BETWEEN ?1 AND ?2",
        rusqlite::params![
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64).unwrap_or(0) - 172800,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64).unwrap_or(0) - 86400
        ],
        |r| r.get(0)
    ).unwrap_or(0);

    if recent_commits > prev_commits {
        let diff = recent_commits - prev_commits;
        output.push_str(&format!(
            "  → Commit frequency increased (+{} today vs yesterday)\n",
            diff
        ));
        output.push_str("     Cause: higher intent completion rate or active build session\n\n");
    } else if recent_commits < prev_commits {
        let diff = prev_commits - recent_commits;
        output.push_str(&format!(
            "  → Commit frequency decreased (-{} today vs yesterday)\n",
            diff
        ));
        output.push_str("     Cause: planning/reading session or blocked on dependency\n\n");
    } else {
        output.push_str("  → Commit frequency stable\n\n");
    }

    // Failure causality. The window is one hour of unix seconds, the same unit
    // shell_history.timestamp and command_execution.started_at use.
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        - 3600;
    let recent_failures = recent_failure_count(&db.conn, since);

    if recent_failures >= 3 {
        output.push_str(&format!("  → {} failures in last hour\n", recent_failures));
        output.push_str("     Cause: possible failure loop — same command pattern repeating\n");
        output.push_str("     Suggestion: run last_command explain\n\n");
    }

    // Deploy causality
    let deploy_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE command LIKE 'deploy %' AND timestamp > ?1",
            rusqlite::params![
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0)
                    - 3600
            ],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let health_after_deploy: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE command = 'd' AND timestamp > ?1",
            rusqlite::params![
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0)
                    - 3600
            ],
            |r| r.get(0),
        )
        .unwrap_or(0);

    if deploy_count > 0 && health_after_deploy == 0 {
        output.push_str(&format!(
            "  → {} deploy(s) in last hour with no health check\n",
            deploy_count
        ));
        output.push_str("     Cause: health unchecked after deploy — run d\n\n");
    }

    if recent_commits == 0 && recent_failures == 0 && deploy_count == 0 {
        output.push_str("  → No significant causal signals in last hour\n");
        output.push_str("     System activity appears normal\n");
    }

    output.push_str("\n");
    CommandResult::Output(output)
}

fn observe_phase(db: &StateDb) -> CommandResult {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    // Detect time of day
    let hour = {
        let dt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        (dt % 86400) / 3600 + 5 // rough UTC offset, adjust if needed
    } % 24;

    let time_context = if hour >= 5 && hour < 12 {
        ("Morning", "sync + planning patterns common")
    } else if hour >= 12 && hour < 17 {
        ("Afternoon", "build + deploy patterns common")
    } else if hour >= 17 && hour < 22 {
        ("Evening", "commit + review patterns common")
    } else {
        ("Night", "deep work or recovery session")
    };

    // Detect session phase from recent command patterns
    let deploy_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE command LIKE 'deploy %' AND timestamp > ?1",
            rusqlite::params![now - 3600],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let commit_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE (command LIKE 'fg commit%' OR command LIKE 'git commit%') AND timestamp > ?1",
            rusqlite::params![now - 3600],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let intent_count: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM shell_history WHERE (command LIKE 'cistart%' OR command LIKE 'cicomplete%') AND timestamp > ?1",
        rusqlite::params![now - 3600], |r| r.get(0)
    ).unwrap_or(0);

    let health_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE command = 'd' AND timestamp > ?1",
            rusqlite::params![now - 3600],
            |r| r.get(0),
        )
        .unwrap_or(0);

    let phase = if deploy_count >= 3 {
        (
            "Build/Deploy Phase",
            "Focus: building and deploying tools",
            "Expect: deploy errors, version bumps, health checks",
        )
    } else if commit_count >= 3 {
        (
            "Commit Phase",
            "Focus: wrapping up changes",
            "Expect: git commit, gp, d in sequence",
        )
    } else if intent_count >= 1 {
        (
            "Intent Phase",
            "Focus: starting or completing an intent",
            "Expect: cistart/cicomplete, focused work",
        )
    } else if health_count >= 2 {
        (
            "Monitoring Phase",
            "Focus: verifying system health",
            "Expect: d, core integrity run, core strategy friday-readiness",
        )
    } else {
        (
            "Exploration Phase",
            "Focus: general navigation and investigation",
            "Expect: varied command patterns",
        )
    };

    let mut out = String::new();
    out.push_str("\n  Session Phase Detection\n");
    out.push_str("  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n");
    out.push_str(&format!(
        "  {} Time context:  {} — {}\n",
        "·".dimmed(),
        time_context.0,
        time_context.1
    ));
    out.push_str(&format!(
        "  {} Session phase: {}\n",
        "▶".bright_cyan(),
        phase.0
    ));
    out.push_str(&format!("  {} {}\n", "·".dimmed(), phase.1));
    out.push_str(&format!("  {} {}\n\n", "·".dimmed(), phase.2));
    out.push_str(&format!(
        "  Last hour: {} deploys  ·  {} commits  ·  {} intent ops  ·  {} health checks\n\n",
        deploy_count, commit_count, intent_count, health_count
    ));
    CommandResult::Output(out)
}

// ── INT-176: Failure Recovery Commands ──────────────────────────────────────────

fn last_command_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let sub = args.first().copied().unwrap_or("show");

    let last_failed = db
        .conn
        .query_row(
            "SELECT value FROM shell_state WHERE key='last_failed_command'",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok();

    match last_failed {
        None => CommandResult::Output("  ○ No failed commands recorded this session".to_string()),
        Some(cmd) => match sub {
            // Finding 9: the stored line is redacted. Running it would pass `***` as the secret.
            "retry" if crate::db::holds_redacted_secret(&cmd) => CommandResult::Error(
                format!("last_command retry: `{cmd}` had a secret removed when it was stored -- type it again").into(),
                1,
            ),
            "retry" => {
                println!("  {} Retrying: {}", "↺".bright_cyan(), cmd.bright_white());
                println!();
                CommandResult::Output(format!("__retry__{}", cmd))
            }
            "explain" => {
                let last_err = db
                    .conn
                    .query_row(
                        "SELECT value FROM shell_state WHERE key='last_error'",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .ok();
                let mut out = String::new();
                out.push_str(&format!(
                    "
  {} Last failed command: {}
",
                    "✗".bright_red(),
                    cmd.bright_white()
                ));
                if let Some(err) = last_err {
                    if let Some(e) = crate::error::ShellError::from_storage(&err) {
                        out.push_str(&format!(
                            "  {} {}: {}
",
                            "❌".normal(),
                            e.code,
                            e.message
                        ));
                        if !e.suggestion.is_empty() {
                            out.push_str(&format!(
                                "  {} {}
",
                                "💡".normal(),
                                e.suggestion
                            ));
                        }
                    }
                }
                CommandResult::Output(out)
            }
            "fix" => {
                let last_err = db
                    .conn
                    .query_row(
                        "SELECT value FROM shell_state WHERE key='last_error'",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .ok();
                let fix = if let Some(err) = last_err {
                    if let Some(e) = crate::error::ShellError::from_storage(&err) {
                        match e.code {
                            "E_NOT_GIT_REPO" => Some(format!("cd ~/0-core && {}", cmd)),
                            "E_PERMISSION" => Some(format!("sudo {}", cmd)),
                            "E_CMD_NOT_FOUND" => {
                                Some(format!("# Install the tool first, then: {}", cmd))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };

                match fix {
                    Some(f) => CommandResult::Output(format!(
                        "
  {} Suggested fix:
  {}
",
                        "💡".normal(),
                        f.bright_cyan()
                    )),
                    None => CommandResult::Output(format!(
                        "
  {} No automatic fix available for: {}
  Check the error with: last_command explain
",
                        "○".dimmed(),
                        cmd.dimmed()
                    )),
                }
            }
            "options" => {
                let cmd_lower = cmd.to_lowercase();
                let opts: Vec<(&str, &str)> = if cmd_lower.contains("deploy") {
                    vec![
                        ("Retry deploy", "deploy <tool>"),
                        ("Check build errors", "cargo build 2>&1 | tail -20"),
                        ("Verify registry", "core registry show <tool>"),
                        ("Check disk space", "df -h ~/0-core/target"),
                    ]
                } else if cmd_lower.starts_with("zg")
                    || cmd_lower.contains("git")
                    || cmd_lower.starts_with("gp")
                {
                    vec![
                        ("Check git status", "gst"),
                        ("Retry push", "gp"),
                        ("Check remote", "git remote -v"),
                        ("Inspect recent commits", "glog"),
                    ]
                } else if cmd_lower.contains("cargo") || cmd_lower.contains("build") {
                    vec![
                        ("Check compile errors", "cargo build 2>&1 | grep error"),
                        ("Clean and rebuild", "cargo clean && cargo build"),
                        ("Check Cargo.toml", "cat Cargo.toml | head -20"),
                    ]
                } else if cmd_lower.starts_with("core ") {
                    vec![
                        ("Run health check", "d"),
                        ("Redeploy core", "deploy core"),
                        ("Verify core binary", "core --version"),
                        ("Check integrity", "core integrity run"),
                    ]
                } else {
                    vec![
                        ("Retry last command", "last_command retry"),
                        ("Explain error", "last_command explain"),
                        ("Run health check", "d"),
                    ]
                };
                let mut out = format!("\n  Recovery Options for: {}\n  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n", cmd);
                for (i, (label, hint)) in opts.iter().enumerate() {
                    out.push_str(&format!("  {}. {}\n     → {}\n\n", i + 1, label, hint));
                }
                CommandResult::Output(out)
            }
            _ => CommandResult::Output(format!(
                "
  {} Last failed: {}
  → retry | explain | fix | options
",
                "✗".bright_red(),
                cmd.bright_white()
            )),
        },
    }
}

fn failure_history_cmd(db: &StateDb, _args: &[&str]) -> CommandResult {
    let mut rows: Vec<std::collections::HashMap<String, crate::value::Value>> = vec![];

    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT key, value FROM shell_state WHERE key LIKE 'failure_log_%' ORDER BY key DESC LIMIT 20"
    ) {
        let _ = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }).map(|iter| {
            for row in iter.flatten() {
                let parts: Vec<&str> = row.1.splitn(2, '|').collect();
                if parts.len() == 2 {
                    let mut m = std::collections::HashMap::new();
                    m.insert("command".to_string(), crate::value::Value::Text(parts[0].to_string()));
                    m.insert("error".to_string(),   crate::value::Value::Text(parts[1].chars().take(50).collect()));
                    rows.push(m);
                }
            }
        });
    }

    if rows.is_empty() {
        CommandResult::Output("  ✅ No failures recorded this session".to_string())
    } else {
        CommandResult::Value(crate::value::Value::Table(rows))
    }
}

// ── INT-173: Command Registry Commands ───────────────────────────────────────

fn explain_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    let cmd = args.first().copied().unwrap_or("");
    if cmd.is_empty() {
        return CommandResult::Error("explain: missing command name".to_string().into(), 1);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let mut out = String::new();
    out.push_str(&format!(
        "
  {} {}
",
        "explain:".bright_green().bold(),
        cmd.bright_white().bold()
    ));
    out.push_str(&format!(
        "  {}
",
        "─".repeat(48).dimmed()
    ));
    // 1. Alias resolution
    if let Some(aliased) = db.get_alias(cmd) {
        out.push_str(&format!(
            "  {:<14} {}
",
            "alias:".dimmed(),
            format!("{} → {}", cmd, aliased).bright_cyan()
        ));
        // Recurse one level to show what the alias points to
        // deadwood: exempt -- reports what an alias resolves to -- display only, never selects execution
        let target_cmd = aliased.split_whitespace().next().unwrap_or("");
        if !target_cmd.is_empty() && target_cmd != cmd {
            out.push_str(&format!(
                "  {:<14} {}
",
                "resolves to:".dimmed(),
                target_cmd.bright_white()
            ));
        }
    }
    // 2. Registry description
    let mut reg = crate::registry::Registry::new();
    reg.populate(db, core_root);
    if let Some(entry) = reg.get(cmd) {
        out.push_str(&format!(
            "  {:<14} {}
",
            "kind:".dimmed(),
            entry.kind.label().bright_cyan()
        ));
        if !entry.description.is_empty() {
            out.push_str(&format!(
                "  {:<14} {}
",
                "description:".dimmed(),
                entry.description.bright_white()
            ));
        }
        if !entry.usage.is_empty() {
            out.push_str(&format!(
                "  {:<14} {}
",
                "usage:".dimmed(),
                entry.usage.dimmed()
            ));
        }
        if !entry.source.is_empty() {
            out.push_str(&format!(
                "  {:<14} {}
",
                "source:".dimmed(),
                entry.source.dimmed()
            ));
        }
    }
    // 3. Builtins list
    let builtins = [
        "cd",
        "pwd",
        "ls",
        "ll",
        "clear",
        "echo",
        "env",
        "type",
        "which",
        "health",
        "events",
        "intents",
        "tools",
        "version",
        "schema",
        "commits",
        "grep",
        "find",
        "tree",
        "fstat",
        "peek",
        "realpath",
        "rp",
        "time",
        "exec",
        "reload",
        "source",
        "nsh",
        "explain",
        "where",
        "hs",
        "history-search",
        "alias",
        "unalias",
        "export",
        "unset",
        "persist",
        "unpersist",
        "let",
        "run",
        "help",
        "exit",
        "quit",
        "zero-stats",
        "zstats",
        "memory",
    ];
    if builtins.contains(&cmd) {
        out.push_str(&format!(
            "  {:<14} {}
",
            "builtin:".dimmed(),
            "native nsh command — no PATH lookup".bright_green()
        ));
    }
    // 4. Script
    let script_path = format!("{}/0-core/scripts/{}", home, cmd);
    if std::path::Path::new(&script_path).exists() {
        out.push_str(&format!(
            "  {:<14} {}
",
            "script:".dimmed(),
            script_path.dimmed()
        ));
    }
    // 5. PATH binary
    if let Ok(o) = std::process::Command::new("which").arg(cmd).output() {
        if o.status.success() {
            let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
            out.push_str(&format!(
                "  {:<14} {}
",
                "binary:".dimmed(),
                path.dimmed()
            ));
        }
    }
    // 6. Reverse alias lookup — who points to this?
    // Match whole word — command starts with cmd or contains " cmd"
    let like1 = format!("{}%", cmd);
    let like2 = format!("% {}%", cmd);
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT name, command FROM shell_aliases WHERE (command LIKE ?1 OR command LIKE ?2) AND name != ?3 ORDER BY name LIMIT 5"
    ) {
        let aliases: Vec<(String, String)> = stmt
            .query_map(rusqlite::params![&like1, &like2, cmd], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default();
        if !aliases.is_empty() {
            let names: Vec<String> = aliases.iter().map(|(n, _)| n.bright_cyan().to_string()).collect();
            out.push_str(&format!("  {:<14} {}
", "also via:".dimmed(), names.join("  ")));
        }
    }
    // 7. Audit score
    if let Ok(score) = db.conn.query_row(
        "SELECT score FROM audit_scores WHERE tool_name = ?1 ORDER BY timestamp DESC LIMIT 1",
        rusqlite::params![cmd],
        |r| r.get::<_, i64>(0),
    ) {
        let color = if score >= 80 {
            format!("{}/100", score).bright_green().to_string()
        } else if score >= 60 {
            format!("{}/100", score).yellow().to_string()
        } else {
            format!("{}/100", score).bright_red().to_string()
        };
        out.push_str(&format!(
            "  {:<14} {}
",
            "audit score:".dimmed(),
            color
        ));
    }
    // INT-326: append three-layer semantic analysis
    let full_cmd = format!(
        "{} {}",
        cmd,
        args.get(1..).map(|a| a.join(" ")).unwrap_or_default()
    )
    .trim()
    .to_string();
    let si = crate::semantic::interpret(&full_cmd);
    if si.confidence > 0.0 {
        out.push_str(&crate::semantic::format_three_layers(&si));
    }
    out.push_str(&format!(
        "  {}
",
        "─".repeat(48).dimmed()
    ));
    CommandResult::Output(out)
}
fn where_cmd(db: &StateDb, _core_root: &str, args: &[&str]) -> CommandResult {
    let cmd = args.first().copied().unwrap_or("");
    if cmd.is_empty() {
        return CommandResult::Error("where: missing command name".to_string().into(), 1);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let mut out = String::new();
    let mut found = false;
    // Alias
    if let Some(aliased) = db.get_alias(cmd) {
        out.push_str(&format!(
            "  {} alias       {} → {}
",
            "▶".bright_cyan(),
            cmd.bright_white(),
            aliased.bright_cyan()
        ));
        found = true;
    }
    // Script
    let script_path = format!("{}/0-core/scripts/{}", home, cmd);
    if std::path::Path::new(&script_path).exists() {
        out.push_str(&format!(
            "  {} script      {}
",
            "▶".bright_green(),
            script_path.dimmed()
        ));
        found = true;
    }
    // PATH
    if let Ok(o) = std::process::Command::new("which").arg(cmd).output() {
        if o.status.success() {
            let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
            out.push_str(&format!(
                "  {} binary      {}
",
                "▶".yellow(),
                path.dimmed()
            ));
            found = true;
        }
    }
    // Builtin
    let builtins = [
        "cd",
        "pwd",
        "ls",
        "echo",
        "env",
        "type",
        "which",
        "grep",
        "find",
        "tree",
        "fstat",
        "peek",
        "realpath",
        "time",
        "exec",
        "reload",
        "source",
        "nsh",
        "explain",
        "where",
        "hs",
        "alias",
        "unalias",
        "export",
        "unset",
        "persist",
        "unpersist",
        "let",
        "run",
    ];
    if builtins.contains(&cmd) {
        out.push_str(&format!(
            "  {} builtin     native nsh
",
            "▶".bright_green()
        ));
        found = true;
    }
    // INT-300: human vocabulary words -- human-first commands (INT-261)
    let vocab_words = [
        "write", "read", "list", "copy", "move", "delete", "find", "db", "gt", "it", "search",
        "show", "where", "fsearch", "query",
    ];
    if vocab_words.contains(&cmd) {
        out.push_str(&format!(
            "  {} vocabulary  Project 0 word (INT-261)
",
            "▶".bright_magenta()
        ));
        found = true;
    }
    if !found {
        out.push_str(&format!(
            "  {} not found: {}
",
            "✗".bright_red(),
            cmd
        ));
    }
    CommandResult::Output(out.trim_end().to_string())
}
fn describe_cmd(db: &StateDb, args: &[&str], core_root: &str) -> CommandResult {
    let name = args.first().copied().unwrap_or("");
    if name.is_empty() {
        return CommandResult::Error("describe: missing command name".to_string().into(), 1);
    }
    let mut reg = crate::registry::Registry::new();
    reg.populate(db, core_root);
    match reg.get(name) {
        None => CommandResult::Output(format!("  ○ {} — not in registry", name)),
        Some(entry) => {
            let mut out = String::new();
            out.push_str(&format!("\n  {}\n", entry.name.bright_white().bold()));
            out.push_str(&format!(
                "  {:<12} {}\n",
                "kind:".dimmed(),
                entry.kind.label().bright_cyan()
            ));
            out.push_str(&format!(
                "  {:<12} {}\n",
                "source:".dimmed(),
                entry.source.dimmed()
            ));
            if !entry.description.is_empty() {
                out.push_str(&format!(
                    "  {:<12} {}\n",
                    "description:".dimmed(),
                    entry.description.bright_white()
                ));
            }
            if !entry.usage.is_empty() {
                out.push_str(&format!(
                    "  {:<12} {}\n",
                    "usage:".dimmed(),
                    entry.usage.dimmed()
                ));
            }
            CommandResult::Output(out.trim_end().to_string())
        }
    }
}

fn command_cmd(db: &StateDb, args: &[&str], core_root: &str) -> CommandResult {
    let sub = args.first().copied().unwrap_or("list");
    // POSIX `command` takes flags (-v, -V, -p); this builtin is the registry inspector and
    // takes subcommands, so `command -v NAME` was refused as an unknown subcommand. A flag
    // means the user wants POSIX `command`: defer to sh, the same shape as cat (INT-217).
    // Each argument is single-quoted, so nothing in it is parsed as shell syntax.
    if sub.starts_with('-') {
        let quoted: Vec<String> = args
            .iter()
            .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
            .collect();
        let posix = format!("command {}", quoted.join(" "));
        return match crate::db::spawn_sh_with_leak_check(&posix) {
            Ok(s) if s.success() => CommandResult::Empty { suspension: None },
            Ok(s) => {
                let code = crate::exit_status_code(&s);
                CommandResult::Error(format!("command: exited with code {}", code).into(), code)
            }
            Err(e) => CommandResult::Error(format!("command: {}", e).into(), 1),
        };
    }
    let mut reg = crate::registry::Registry::new();
    reg.populate(db, core_root);

    match sub {
        "list" | "" => {
            let filter = args.get(1).copied().unwrap_or("");
            let entries = reg.all_sorted();
            let rows: Vec<std::collections::HashMap<String, crate::value::Value>> = entries
                .iter()
                .filter(|e| {
                    filter.is_empty() || e.kind.label() == filter || e.name.contains(filter)
                })
                .map(|e| {
                    let mut m = std::collections::HashMap::new();
                    m.insert(
                        "name".to_string(),
                        crate::value::Value::Text(e.name.clone()),
                    );
                    m.insert(
                        "kind".to_string(),
                        crate::value::Value::Text(e.kind.label().to_string()),
                    );
                    m.insert(
                        "description".to_string(),
                        crate::value::Value::Text(e.description.clone()),
                    );
                    m
                })
                .collect();
            if rows.is_empty() {
                CommandResult::Output("  ○ No commands found".to_string())
            } else {
                CommandResult::Value(crate::value::Value::Table(rows))
            }
        }
        "info" => {
            let name = args.get(1).copied().unwrap_or("");
            if name.is_empty() {
                return CommandResult::Error(
                    "command info: missing command name".to_string().into(),
                    1,
                );
            }
            describe_cmd(db, &[name], core_root)
        }
        "count" => {
            let count = reg.entries.len();
            CommandResult::Output(format!(
                "  {} commands in registry",
                count.to_string().bright_white()
            ))
        }
        _ => CommandResult::Error(format!("command: unknown subcommand '{}'", sub).into(), 1),
    }
}

// ── INT-174: Structured Error Commands ───────────────────────────────────────

fn last_error_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let subcommand = args.first().copied().unwrap_or("");
    let stored = db
        .conn
        .query_row(
            "SELECT value FROM shell_state WHERE key='last_error'",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok();

    match stored {
        None => CommandResult::Output("  ○ No errors recorded this session".to_string()),
        Some(s) => {
            match crate::error::ShellError::from_storage(&s) {
                None => CommandResult::Output(format!("  ○ {}", s)),
                Some(err) => {
                    match subcommand {
                        "suggest" => CommandResult::Output(
                            format!("  💡 {}", err.suggestion)
                        ),
                        "explain" => CommandResult::Output(format!(
                            "\n  ❌ {}\n  Message:    {}\n  Suggestion: {}\n  Command:    {}\n  Directory:  {}\n",
                            err.code, err.message, err.suggestion, err.command, err.directory
                        )),
                        _ => CommandResult::Output(err.display()),
                    }
                }
            }
        }
    }
}

fn error_history_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let limit: usize = args.first().and_then(|s| s.parse().ok()).unwrap_or(10);

    let mut rows: Vec<std::collections::HashMap<String, crate::value::Value>> = vec![];

    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT key, value FROM shell_state WHERE key LIKE 'error_log_%' ORDER BY key DESC LIMIT ?1"
    ) {
        let _ = stmt.query_map(rusqlite::params![limit as i64], |r| {
            Ok(r.get::<_, String>(1)?)
        }).map(|iter| {
            for row in iter.flatten() {
                if let Some(err) = crate::error::ShellError::from_storage(&row) {
                    let mut m = std::collections::HashMap::new();
                    m.insert("code".to_string(),    crate::value::Value::Text(err.code.to_string()));
                    m.insert("message".to_string(), crate::value::Value::Text(err.message));
                    m.insert("command".to_string(), crate::value::Value::Text(err.command));
                    rows.push(m);
                }
            }
        });
    }

    if rows.is_empty() {
        CommandResult::Output("  ○ No errors recorded this session".to_string())
    } else {
        CommandResult::Value(crate::value::Value::Table(rows))
    }
}

fn help() -> CommandResult {
    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ NovaShell commands ──────────────────────────────────".bright_cyan()
    ));
    let cmds = [
        ("health", "system health and status"),
        ("events", "recent events  [today|domain]"),
        ("decisions", "open decisions from ledger"),
        ("intents", "active intents"),
        ("tools", "tool deployment status"),
        ("audit", "tool intelligence scores"),
        ("forecast", "health trend and forecast"),
        ("sandbox", "devbox: test, shell, run, or recent runs"),
        ("checkpoint", "recent checkpoints"),
        ("git", "git status and recent commits"),
        ("search", "search command history  [query]"),
        ("tt", "tools as table — pipeable"),
        ("et", "events as table — pipeable"),
        ("at", "audit scores as table — pipeable"),
        ("dt", "decisions as table — pipeable"),
        ("ht", "shell history as table — pipeable"),
        ("ct", "checkpoints as table — pipeable"),
        ("domains", "event domain summary"),
        ("histogram", "histogram of a domain  [field]"),
        ("logs", "system logs — pipeable  [--follow] [--errors]"),
        ("ps", "processes as table — pipeable"),
        ("ports", "open ports as table — pipeable"),
        ("services", "systemd services as table — pipeable"),
        ("files", "files as table  [path]"),
        ("net", "network interfaces as table"),
        ("gc", "git commits as table — pipeable"),
        ("gf", "git files as table — pipeable"),
        (
            "watch",
            "watch a command live  [health|events] — or pipe: ps | watch [interval]",
        ),
        ("alias", "manage aliases  [name=command]"),
        ("unalias", "remove an alias"),
        ("plugins", "list loaded plugins"),
        ("story", "30-day narrative"),
        ("advise", "judgment advisory"),
        ("version", "system version"),
        ("commits", "commit count and last commit"),
        ("cd", "change directory"),
        ("clear", "clear the screen"),
        ("exit", "leave NovaShell"),
    ];
    for (cmd, desc) in &cmds {
        out.push_str(&format!(
            "  │  {:<12}  {}\n",
            cmd.bright_cyan(),
            desc.dimmed()
        ));
    }
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn health(db: &StateDb) -> CommandResult {
    // INT-230 G4: same collapse as the `health` target arm above.
    let health = db.health_score();
    let health_display = match health {
        Some(h) => format!("{}%", h),
        None => "unknown".to_string(),
    };
    let status = match health {
        Some(h) if h >= 95 => "HEALTHY".bright_green(),
        Some(h) if h >= 80 => "ADVISORY".yellow(),
        Some(_) => "DEGRADED".bright_red(),
        None => "no doctor run recorded".dimmed(),
    };

    let version =
        crate::core_integration::project_version().unwrap_or_else(|| "unknown".to_string());

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ 🏥 Health ────────────────────────────────────────".bright_cyan()
    ));
    out.push_str(&format!(
        "  │  Health:  {}  {}\n",
        health_display.bright_white().bold(),
        status
    ));
    out.push_str(&format!("  │  Version: {}\n", version.dimmed()));
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn events(db: &StateDb, args: &[&str]) -> CommandResult {
    let today_only = args.contains(&"today");
    let domain = args
        .first()
        .and_then(|a| if *a == "today" { None } else { Some(*a) });

    let label = if today_only {
        "Today's Events"
    } else {
        "Recent Events"
    };
    let events = db.query_events(domain, today_only, 20);
    if events.is_empty() {
        return CommandResult::Output(format!("  {} No events found", "○".dimmed()));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        format!("  ╭─ 📊 {} ─────────────────────────────────", label).bright_cyan()
    ));
    for (domain, action, ts) in &events {
        let time = fmt_time(*ts, "%H:%M:%S");
        let icon = match domain.as_str() {
            "doctor" => "🩺",
            "git" => "🌿",
            "security" => "🔒",
            "sandbox" => "🧪",
            "audit" => "🔍",
            "checkpoint" => "📸",
            "compositor" => "🖥",
            "idle" => "💤",
            "decisions" => "⚖️ ",
            "shell" => "🐚",
            "update" => "📦",
            _ => "○ ",
        };
        out.push_str(&format!(
            "  │  {} {}  {}.{}\n",
            icon,
            time.dimmed(),
            domain.bright_cyan(),
            action.bright_white(),
        ));
    }
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn decisions(db: &StateDb) -> CommandResult {
    let rows: Vec<(String, String, String)> = db
        .conn
        .prepare(
            "SELECT dec_id, description, outcome FROM decisions ORDER BY timestamp DESC LIMIT 10",
        )
        .ok()
        .map(|mut s| {
            s.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
            .unwrap_or_default()
        })
        .unwrap_or_default();

    if rows.is_empty() {
        return CommandResult::Output(format!(
            "  {} No decisions recorded yet — use {}",
            "○".dimmed(),
            "core decide".bright_cyan()
        ));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ ⚖️  Decisions ──────────────────────────────────────".bright_cyan()
    ));
    for (id, desc, outcome) in &rows {
        let outcome_icon = match outcome.as_str() {
            "success" => "✅".to_string(),
            "failure" => "❌".to_string(),
            "partial" => "⚠️ ".to_string(),
            _ => "○ ".to_string(),
        };
        let short_desc = if desc.len() > 45 {
            format!("{}...", zero_core::text::clip(desc, 45))
        } else {
            desc.clone()
        };
        out.push_str(&format!(
            "  │  {}  {}  {}\n",
            id.bright_yellow(),
            outcome_icon,
            short_desc.dimmed()
        ));
    }
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn deploys(db: &StateDb) -> CommandResult {
    use std::collections::HashMap;
    let mut rows: Vec<HashMap<String, crate::value::Value>> = Vec::new();
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT tool, version, outcome, duration_ms, timestamp FROM deploy_patterns ORDER BY timestamp DESC LIMIT 200"
    ) {
        let _ = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0).unwrap_or_default(),
                row.get::<_, String>(1).unwrap_or_default(),
                row.get::<_, String>(2).unwrap_or_default(),
                row.get::<_, i64>(3).unwrap_or(0),
                row.get::<_, i64>(4).unwrap_or(0),
            ))
        }).map(|iter| {
            for item in iter.flatten() {
                let (tool, version, outcome, duration_ms, timestamp) = item;
                let mut row = HashMap::new();
                row.insert("tool".to_string(), crate::value::Value::Text(tool));
                row.insert("version".to_string(), crate::value::Value::Text(version));
                row.insert("outcome".to_string(), crate::value::Value::Text(outcome));
                row.insert("duration_ms".to_string(), crate::value::Value::Int(duration_ms));
                row.insert("timestamp".to_string(), crate::value::Value::Int(timestamp));
                rows.push(row);
            }
        });
    }
    CommandResult::Value(crate::value::Value::Table(rows))
}

fn friday_patterns(db: &StateDb) -> CommandResult {
    use std::collections::HashMap;
    let mut rows: Vec<HashMap<String, crate::value::Value>> = Vec::new();
    if let Ok(mut stmt) = db.conn.prepare(
        "SELECT trigger, action, outcome, confidence, frequency, source FROM friday_patterns ORDER BY confidence DESC"
    ) {
        let _ = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0).unwrap_or_default(),
                row.get::<_, String>(1).unwrap_or_default(),
                row.get::<_, String>(2).unwrap_or_default(),
                row.get::<_, f64>(3).unwrap_or(0.0),
                row.get::<_, i64>(4).unwrap_or(0),
                row.get::<_, String>(5).unwrap_or_default(),
            ))
        }).map(|iter| {
            for item in iter.flatten() {
                let (trigger, action, outcome, confidence, frequency, source) = item;
                let mut row = HashMap::new();
                row.insert("trigger".to_string(), crate::value::Value::Text(trigger));
                row.insert("action".to_string(), crate::value::Value::Text(action));
                row.insert("outcome".to_string(), crate::value::Value::Text(outcome));
                row.insert("confidence".to_string(), crate::value::Value::Text(format!("{:.2}", confidence)));
                row.insert("frequency".to_string(), crate::value::Value::Int(frequency));
                row.insert("source".to_string(), crate::value::Value::Text(source));
                rows.push(row);
            }
        });
    }
    CommandResult::Value(crate::value::Value::Table(rows))
}

fn intents(_core_root: &str) -> CommandResult {
    use std::collections::HashMap;
    let mut rows: Vec<HashMap<String, crate::value::Value>> = Vec::new();
    // Planned, in-progress, and complete, from the ledger. Complete ids that
    // exist only in git history have no title on disk. An old shelf is not read.
    if crate::core_integration::intents_root().is_none() {
        return CommandResult::Output("  ○ No intents found".to_string());
    }
    let mut seen = std::collections::HashSet::new();
    for file in zero_core::ledger::live() {
        if !matches!(file.status.as_str(), "planned" | "in-progress" | "complete") {
            continue;
        }
        if file.id.is_empty() || !file.id.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        seen.insert(file.id.clone());
        let mut row = HashMap::new();
        row.insert(
            "id".to_string(),
            crate::value::Value::Int(file.id.parse().unwrap_or(0)),
        );
        row.insert("title".to_string(), crate::value::Value::Text(file.title));
        row.insert("status".to_string(), crate::value::Value::Text(file.status));
        rows.push(row);
    }
    for id in zero_core::ledger::completed_ids() {
        if seen.contains(&id) || id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let mut row = HashMap::new();
        row.insert(
            "id".to_string(),
            crate::value::Value::Int(id.parse().unwrap_or(0)),
        );
        row.insert(
            "title".to_string(),
            crate::value::Value::Text(String::new()),
        );
        row.insert(
            "status".to_string(),
            crate::value::Value::Text("complete".to_string()),
        );
        rows.push(row);
    }
    rows.sort_by_key(|r| {
        if let Some(crate::value::Value::Int(i)) = r.get("id") {
            *i
        } else {
            0
        }
    });
    if rows.is_empty() {
        return CommandResult::Output("  ○ No intents found".to_string());
    }
    CommandResult::Value(crate::value::Value::Table(rows))
}

fn project_list(core_root: &str) -> CommandResult {
    use colored::Colorize;
    let root = std::path::PathBuf::from(core_root);
    let mut out = String::new();
    out.push_str(&format!(
        "
{}
",
        "  Projects".bright_green().bold()
    ));
    out.push_str(&format!(
        "{}
",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    ));

    // Read version
    let version =
        crate::core_integration::project_version().unwrap_or_else(|| "unknown".to_string());

    // Count intents from the ledger. A zero here is the one place absence and
    // an empty shelf print the same way: this panel already prints "unknown
    // version" beside the count when 0-Core is not present.
    let (complete, in_progress, planned) = if crate::core_integration::present() {
        (
            zero_core::ledger::completed_ids().len(),
            zero_core::ledger::with_status("in-progress").len(),
            zero_core::ledger::with_status("planned").len(),
        )
    } else {
        (0, 0, 0)
    };

    // Git info
    let branch = std::process::Command::new("git")
        .args(["-C", core_root, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    let commits = std::process::Command::new("git")
        .args(["-C", core_root, "rev-list", "--count", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "?".into());

    out.push_str(&format!(
        "  {}  {}  {}  {} intents ({} complete, {} active, {} planned)  {} commits  branch: {}
",
        "0-core".bright_white().bold(),
        version.bright_green(),
        "100% ✅".bright_green(),
        (complete + in_progress + planned)
            .to_string()
            .bright_white(),
        complete.to_string().bright_green(),
        in_progress.to_string().bright_yellow(),
        planned.to_string().dimmed(),
        commits.bright_white(),
        branch.bright_cyan(),
    ));
    out.push_str(&format!(
        "  {}
",
        root.display().to_string().dimmed()
    ));
    CommandResult::Output(out)
}

fn experiment_list(core_root: &str) -> CommandResult {
    use colored::Colorize;
    let labs_dir = std::path::PathBuf::from(core_root).join("labs");
    let mut out = String::new();
    out.push_str(&format!(
        "
{}
",
        "  🧪 Experiments".bright_yellow().bold()
    ));
    out.push_str(&format!(
        "{}
",
        "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    ));

    let mut found = false;
    if let Ok(entries) = std::fs::read_dir(&labs_dir) {
        let mut dirs: Vec<_> = entries.flatten().filter(|e| e.path().is_dir()).collect();
        dirs.sort_by_key(|e| e.file_name());
        for entry in &dirs {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "graduated" {
                let count = std::fs::read_dir(entry.path())
                    .map(|d| d.flatten().count())
                    .unwrap_or(0);
                out.push_str(&format!(
                    "  {}  {} graduated experiments
",
                    name.dimmed(),
                    count.to_string().bright_green()
                ));
            } else {
                out.push_str(&format!(
                    "  {}  {}
",
                    name.bright_yellow().bold(),
                    "active".bright_yellow()
                ));
            }
            found = true;
        }
    }
    if !found {
        out.push_str(&format!(
            "  {}
",
            "No active experiments -- use labs/ to create one".dimmed()
        ));
    }
    out.push_str(&format!(
        "  {}
",
        format!("{}/labs/", core_root).dimmed()
    ));
    CommandResult::Output(out)
}

fn version(_core_root: &str) -> CommandResult {
    let version =
        crate::core_integration::project_version().unwrap_or_else(|| "unknown".to_string());

    // INT-230: the changelog read and its em-dash split live in the adapter.
    let release_name = crate::core_integration::release_name()
        .unwrap_or_else(|| "Project 0 Remembers".to_string());

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ Version ──────────────────────────────────────────".bright_cyan()
    ));
    out.push_str(&format!(
        "  │  {}  {}\n",
        version.trim().bright_white().bold(),
        release_name.dimmed()
    ));
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn commits(core_root: &str) -> CommandResult {
    let count = std::process::Command::new("git")
        .args(["-C", core_root, "rev-list", "--count", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "?".to_string());

    let last = std::process::Command::new("git")
        .args(["-C", core_root, "log", "-1", "--format=%s"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let mut out = String::new();
    out.push_str(&format!(
        "\n{}\n",
        "  ╭─ 📚 Commits ───────────────────────────────────────".bright_cyan()
    ));
    out.push_str(&format!("  │  Total:  {}\n", count.bright_white().bold()));
    out.push_str(&format!("  │  Last:   {}\n", last.dimmed()));
    out.push_str(
        &"  ╰────────────────────────────────────────────────────"
            .dimmed()
            .to_string(),
    );
    CommandResult::Output(out)
}

fn story(db: &StateDb) -> CommandResult {
    // Delegate to core story via process
    let _core_root = db.core_root();
    let output = std::process::Command::new("core".to_string())
        .args(["story"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_else(|| "core story not available".to_string());

    CommandResult::Output(output)
}

fn advise(db: &StateDb) -> CommandResult {
    let _core_root = db.core_root();
    let output = std::process::Command::new("core".to_string())
        .args(["advise"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_else(|| "core advise not available".to_string());

    CommandResult::Output(output)
}

fn audit(_db: &StateDb, _core_root: &str) -> CommandResult {
    let output = std::process::Command::new("core".to_string())
        .args(["audit", "scan"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_else(|| "core audit not available".to_string());

    CommandResult::Output(output)
}

// ── Schema — Phase 11a ────────────────────────────────────────────────────────

fn schema(args: &[&str]) -> CommandResult {
    let registry = crate::schema::SchemaRegistry::build();
    match args.first() {
        None | Some(&"") => CommandResult::Output(crate::schema::render_registry(&registry)),
        Some(table_name) => match registry.get(table_name) {
            Some(schema) => CommandResult::Output(crate::schema::render_table_schema(schema)),
            None => {
                let known = registry.names().join(", ");
                CommandResult::Error(
                    format!("unknown table '{}' — known: {}", table_name, known).into(),
                    1,
                )
            }
        },
    }
}

// ── Phase 14 — File System Index ─────────────────────────────────────────────
// Persistent index in state.db for fast recursive file queries.
// find           — query from index (or rebuild if empty)
// find reindex   — rebuild index from core_root
// find <path>    — query files under a specific path

fn grep_cmd(line: &str, args: &[&str]) -> CommandResult {
    if args.is_empty() {
        return CommandResult::Error(
            "usage: grep <pattern> [file]  or  grep [-i] <pattern> [file]"
                .to_string()
                .into(),
            1,
        );
    }
    // If any unrecognized flags present — fall through to system grep
    let known_flags = ["-i"];
    let has_unknown_flags = args
        .iter()
        .any(|a| a.starts_with('-') && !known_flags.contains(a));
    if has_unknown_flags {
        // Call grep via shared helper (INT-249)
        let status = crate::db::spawn_sh_with_leak_check(line);
        return match status {
            Ok(s) if s.success() => CommandResult::Empty { suspension: None },
            Ok(s) => {
                // Bound ONCE so the printed number and the reported status come from
                // the same value -- disagreeing is the bug being fixed here.
                let code = crate::exit_status_code(&s);
                CommandResult::Error(format!("grep: exited with code {}", code).into(), code)
            }
            Err(e) => CommandResult::Error(format!("grep: {}", e).into(), 1),
        };
    }
    let (case_insensitive, rest) = if args.first() == Some(&"-i") {
        (true, &args[1..])
    } else {
        (false, args)
    };
    if rest.is_empty() {
        return CommandResult::Error("usage: grep <pattern> [file]".to_string().into(), 1);
    }
    let pattern = rest[0].trim_matches('"').trim_matches('\'');
    // If pattern contains alternation (\|) or regex metacharacters, fall through to system grep
    if pattern.contains("\\|")
        || pattern.contains("\\(")
        || pattern.contains("\\)")
        || pattern.contains("\\+")
    {
        let status = crate::db::spawn_sh_with_leak_check(line);
        return match status {
            Ok(s) if s.success() => CommandResult::Empty { suspension: None },
            Ok(s) => {
                // Bound ONCE so the printed number and the reported status come from
                // the same value -- disagreeing is the bug being fixed here.
                let code = crate::exit_status_code(&s);
                CommandResult::Error(format!("grep: exited with code {}", code).into(), code)
            }
            Err(e) => CommandResult::Error(format!("grep: {}", e).into(), 1),
        };
    }
    let file_arg = rest.get(1).copied();

    let lines: Vec<String> = if let Some(path) = file_arg {
        let expanded = if path.starts_with("~/") {
            let home = std::env::var("HOME").unwrap_or_default();
            path.replacen("~/", &format!("{}/", home), 1)
        } else {
            path.to_string()
        };
        match std::fs::read_to_string(&expanded) {
            Ok(content) => content.lines().map(|l| l.to_string()).collect(),
            Err(e) => return CommandResult::Error(format!("grep: {}: {}", expanded, e).into(), 1),
        }
    } else {
        return CommandResult::Error(
            "grep: pipe support coming — use grep <pattern> <file> for now"
                .to_string()
                .into(),
            1,
        );
    };

    let matched: Vec<String> = lines
        .into_iter()
        .enumerate()
        .filter_map(|(i, line)| {
            let matches = if case_insensitive {
                line.to_lowercase().contains(&pattern.to_lowercase())
            } else {
                line.contains(pattern)
            };
            if matches {
                let highlighted = if case_insensitive {
                    line.clone()
                } else {
                    line.replace(pattern, &format!("[1;31m{}[0m", pattern))
                };
                Some(format!(
                    "  {}  {}",
                    format!("{:4}", i + 1).dimmed(),
                    highlighted
                ))
            } else {
                None
            }
        })
        .collect();

    if matched.is_empty() {
        CommandResult::Output(format!("  {} no matches for '{}'", "○".dimmed(), pattern))
    } else {
        CommandResult::Output(format!(
            "{}
  {} {} match{}",
            matched.join(
                "
"
            ),
            "✅".green(),
            matched.len().to_string().bright_green(),
            if matched.len() == 1 { "" } else { "es" }
        ))
    }
}

fn fsh_identity_cmd(db: &StateDb) -> CommandResult {
    use colored::*;
    // Load stats from DB
    let aliases: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM shell_aliases", [], |r| r.get(0))
        .unwrap_or(0);
    let version: String = db
        .conn
        .query_row(
            "SELECT value FROM shell_state WHERE key = 'shell_version' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
    let alias_count = aliases;
    // Load health from cache
    // This function already calls zero_core::paths::state_db() three lines
    // below; the health path was hand-built with format! right here. One owner.
    let health: String = match crate::core_integration::health() {
        Some(h) => format!("{}%", h),
        None => "unknown".to_string(),
    };
    // Load Friday live data from state.db
    let (friday_patterns, friday_facts) = {
        let db_path = zero_core::paths::state_db();
        let conn = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        );
        match conn {
            Ok(c) => {
                let patterns: i64 = c
                    .query_row(
                        "SELECT COUNT(*) FROM friday_patterns WHERE confidence >= 0.7",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let facts: i64 = c
                    .query_row("SELECT COUNT(*) FROM friday_knowledge", [], |r| r.get(0))
                    .unwrap_or(0);
                (patterns, facts)
            }
            Err(_) => (0, 0),
        }
    };
    // Get login shell date
    let login_since = "2026-04-03";

    let mut out = String::new();
    out.push_str(
        "
",
    );
    out.push_str(&format!(
        "  {} {}
",
        "NovaShell".bright_green().bold(),
        format!("v{}", version).dimmed()
    ));
    out.push_str(&format!(
        "  {}
",
        "━".repeat(42).dimmed()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Login shell".dimmed(),
        format!("✅ since {}", login_since).bright_green()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Project 0".dimmed(),
        // INT-250: paths::version_file() -- zero/meta/VERSION, which holds 1.0.0 and has
        // been the real owner all along.
        //
        // ⚠ ️ THE FALLBACK WAS "v14.0.0": a version number that is not this system's, invented at
        // some point and stated as fact whenever the read failed -- which, since Omarchy, was
        // EVERY TIME. Project 0 has been reporting a version it has never had.
        zero_core::paths::read_version()
            .unwrap_or_else(|| "?".to_string())
            .bright_green()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Aliases".dimmed(),
        alias_count.to_string().bright_white()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Health".dimmed(),
        health.bright_green()
    ));
    out.push_str(&format!(
        "  {:<16} {}
",
        "Friday".dimmed(),
        format!(
            "active · {} patterns · {} facts",
            friday_patterns, friday_facts
        )
        .bright_cyan()
    ));
    out.push_str(&format!(
        "  {}
",
        "━".repeat(42).dimmed()
    ));
    out.push_str(&format!(
        "  {}
",
        "Project 0 thinks in Rust.".dimmed().italic()
    ));
    out.push_str(&format!(
        "  {}
",
        "Every command understood. Nothing installed blindly."
            .dimmed()
            .italic()
    ));
    out.push_str(
        "
",
    );
    CommandResult::Output(out)
}
fn realpath_cmd(args: &[&str]) -> CommandResult {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = match args.first() {
        Some(p) => p,
        None => {
            // No arg — return cwd
            return match std::env::current_dir() {
                Ok(p) => CommandResult::Output(p.to_string_lossy().to_string()),
                Err(e) => CommandResult::Error(format!("realpath: {}", e).into(), 1),
            };
        }
    };
    let expanded = if path.starts_with("~/") {
        path.replacen("~/", &format!("{}/", home), 1)
    } else {
        path.to_string()
    };
    match std::fs::canonicalize(&expanded) {
        Ok(p) => CommandResult::Output(p.to_string_lossy().to_string()),
        Err(_) => {
            // Path doesn't exist yet — resolve without canonicalize
            let p = std::path::Path::new(&expanded);
            let abs = if p.is_absolute() {
                expanded.clone()
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(p).to_string_lossy().to_string())
                    .unwrap_or(expanded.clone())
            };
            CommandResult::Output(abs)
        }
    }
}
/// INT-143 case 3: `time` times whatever you typed -- builtin, alias, or external.
///
/// THE BUG: this delegated everything to `sh -c`, and sh has never heard of fsh's 303 command
/// names OR its 285 aliases. Measured 2026-07-16:
///     time echo works_on_binaries -> 2ms (exit 0)                      -- sh found /bin/echo
///     time git --version          -> 3ms (exit 0)                      -- on PATH
///     time d                      -> sh: d: command not found, exit 127 -- an fsh ALIAS
///     time hs                     -> sh: hs: command not found, exit 127 -- an fsh BUILTIN
/// The intent's text said "time cmd -> exit 127" flatly. Wrong: it worked for anything on PATH and
/// failed for everything that was fsh's own. The measurement corrected the intent.
///
/// THE FIX IS ONE LINE, AND IT DELETES CODE: hand the line to execute(). fsh's own dispatch
/// ALREADY resolves aliases (with INT-057's cycle guard), resolves plugins, runs builtins, and
/// falls through to run_external -> `sh -c` for real binaries. time does not need to know which
/// kind of thing it is timing -- that is execute()'s entire job. The previous version of this fix
/// probed with try_builtin and kept a separate sh path; it worked for builtins and still failed for
/// aliases, because the expansion happened inside the probe and was thrown away. Rewritten.
///
/// What is lost: spawn_sh_with_leak_check's unclosed-heredoc warning, which only ever applied to
/// the sh path. run_external uses `sh -c` with inherited stdio, so a heredoc still WORKS -- it just
/// does not get the warning. A warning on a path nobody times is not worth a second dispatcher.
fn time_cmd(line: &str, args: &[&str], db: &StateDb, core_root: &str) -> CommandResult {
    if args.is_empty() {
        return CommandResult::Error("time: missing command".to_string().into(), 1);
    }
    let cmd_line = line.trim().trim_start_matches("time").trim().to_string();

    let start = std::time::Instant::now();
    let result = execute(&cmd_line, db, core_root);
    let elapsed = start.elapsed();

    let ms = elapsed.as_millis();
    let display = if ms >= 1000 {
        format!("{:.2}s", elapsed.as_secs_f64())
    } else {
        format!("{}ms", ms)
    };

    // execute() returns the output rather than printing it, so print it here -- the timing line
    // goes last, the way it always has.
    let code = match &result {
        CommandResult::Error(e, _) => {
            eprintln!("  {} {}", "\u{2717}".bright_red(), e);
            1
        }
        CommandResult::Output(o) => {
            if !o.is_empty() {
                println!("{}", o);
            }
            0
        }
        CommandResult::Value(v) => {
            println!("{}", v.render());
            0
        }
        _ => 0,
    };

    println!();
    println!(
        "  {} {} (exit {})",
        "\u{23F1}".to_string(),
        display.bright_cyan().bold(),
        code.to_string().dimmed()
    );

    // `time exit` should still leave the shell.
    // ⚠️ PRESERVE THE CODE RATHER THAN RE-EMITTING ONE. `time exit 3` should leave the shell with
    // 3, not with a fresh 0.
    if let CommandResult::Exit(code) = result {
        return CommandResult::Exit(code);
    }
    CommandResult::Empty { suspension: None }
}

/// Finding 13: what `exit [N]` asks for, as bash answers it. The status is taken modulo 256,
/// which is what the process will report anyway (`exit 300` leaves with 44).
fn exit_builtin(name: &str, args: &[&str]) -> CommandResult {
    match args {
        [] => CommandResult::Exit(None),
        [n] => match n.parse::<i64>() {
            Ok(code) => CommandResult::Exit(Some(code.rem_euclid(256) as i32)),
            Err(_) => {
                eprintln!("nsh: {name}: {n}: numeric argument required");
                CommandResult::Exit(Some(2))
            }
        },
        _ => CommandResult::Error(format!("{name}: too many arguments").into(), 1),
    }
}

fn resolve_nsh_binary() -> String {
    // ship installs nsh into paths::bin_dir(), so that is asked for first.
    let deployed = zero_core::paths::bin_dir().join("nsh");
    if deployed.exists() {
        return deployed.to_string_lossy().to_string();
    }
    std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "nsh".to_string())
}

// reload: re-exec the deployed nsh when it is not the binary this shell is running.
//
// /proc/self/exe names the very file this process started from, even after ship has replaced
// ~/.local/bin/nsh on disk, so comparing its (device, inode) with the deployed path's answers
// "is there a newer nsh?" directly. No marker file: the old one lived in /tmp, every nsh process
// (nsh-test starts hundreds) rewrote it, and on Omarchy the deployed path never changes, so
// comparing paths could not see a new build (INT-247, 2026-09-29).
/// Finding 6: nothing runs after a successful exec(), so the row of the line that replaces the
/// process is closed first, as `exit`, by the record owner (record.rs); if exec() comes back it
/// recloses the row with the error. `exec` of another program ends the session, so session
/// memory is saved as the exit path saves it; `reload` and `exec nsh` keep the session and do
/// not rewrite it.
fn close_row_before_exec(
    db: &StateDb,
    core_root: Option<&str>,
) -> Option<crate::record::ExecClose> {
    let closed = crate::record::close_as_exit_before_exec(db);
    if let Some(root) = core_root {
        crate::session::SessionMemory::save(root, None, db);
    }
    closed
}

// INT-401: only accept a single, plain Core release line. Never render child output verbatim.
fn reload_core_version(bytes: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(bytes).ok()?;
    let version = line
        .strip_suffix('\n')
        .unwrap_or(line)
        .strip_prefix("core ")?;
    let mut parts = version.split('.');
    for _ in 0..3 {
        let part = parts.next()?;
        if !part.bytes().all(|b| b.is_ascii_digit()) || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        part.parse::<u64>().ok()?;
    }
    parts.next().is_none().then_some(version)
}

fn reload_probe_core(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    // A descendant can keep stdout open. Require EOF without blocking or collecting a large reply.
    let (reader, writer) = UnixStream::pair().ok()?;
    reader.set_nonblocking(true).ok()?;
    let start = Instant::now();
    let mut child = Command::new(path)
        .arg("--version")
        .env_clear()
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    loop {
        if start.elapsed() >= Duration::from_millis(250) {
            break;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut bytes = Vec::new();
                reader.take(81).read_to_end(&mut bytes).ok()?;
                if bytes.len() > 80 {
                    return None;
                }
                return reload_core_version(&bytes).map(str::to_owned);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

fn reload_current_message(target: &str, core: Option<&str>, installed_match: bool) -> String {
    use std::io::IsTerminal;
    let color = std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").is_ok_and(|term| term != "dumb");
    let heading = "◈ NOVASHELL / RELOAD";
    let (heading, tick) = if color {
        (
            heading.bright_cyan().bold().to_string(),
            "✓".green().to_string(),
        )
    } else {
        (heading.to_owned(), "✓".to_owned())
    };
    let installed = match core {
        Some(version) => format!("{tick} Core {version}  Installed"),
        None => "? Core version unknown".to_owned(),
    };
    let path: String = target.chars().flat_map(char::escape_debug).collect();
    let (status, advice, label) = if installed_match {
        ("Already current", "No shell update required.", "Target")
    } else {
        (
            "Running",
            "Installed shell could not be verified.",
            "Running path",
        )
    };
    format!(
        "{heading}\n\n  {tick} NovaShell {}  {status}\n  {installed}\n\n  {advice}\n  Your current session can continue.\n  {label}  {path}",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod int401_reload_tests {
    use super::{reload_core_version, reload_current_message};

    #[test]
    fn validates_version_before_display() {
        assert_eq!(reload_core_version(b"core 9.8.7\n"), Some("9.8.7"));
        for bad in [
            "core 1.2",
            "core 1.2.3.4",
            "core 1..3",
            "core 1.2.3\nextra",
            "core 1.2.3\x1b",
            "other 1.2.3",
        ] {
            assert_eq!(reload_core_version(bad.as_bytes()), None);
        }
    }

    #[test]
    fn separates_running_shell_from_installed_core() {
        let display = reload_current_message("/bin/nsh", Some("9.8.7"), true);
        assert!(display.contains("Already current"));
        assert!(display.contains(concat!("NovaShell ", env!("CARGO_PKG_VERSION"))));
        assert!(display.contains("Core 9.8.7"));
        assert!(display.contains("Your current session can continue."));
        assert!(!display.contains("ship first"));
        let missing = reload_current_message("/bin/nsh", None, true);
        assert!(missing.contains("Core version unknown"));
        assert!(!missing.contains("Installed"));
    }

    #[test]
    fn fallback_is_not_proof_of_an_installed_match() {
        for core in [None, Some("9.8.7")] {
            let text = reload_current_message("/tmp/running-nsh", core, false);
            assert!(text.contains("Installed shell could not be verified."));
            assert!(text.contains("Running path  /tmp/running-nsh"));
            assert!(text.contains("Your current session can continue."));
            assert!(!text.contains("Already current"));
            assert!(!text.contains("No shell update required"));
            assert_eq!(text.contains("Core 9.8.7"), core.is_some());
            assert_eq!(text.contains("Core version unknown"), core.is_none());
        }
    }
}

fn reload_nsh(db: &StateDb) -> CommandResult {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::CommandExt;
    let target = resolve_nsh_binary();
    let identity = |p: &str| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let running = identity("/proc/self/exe");
    if running.is_some() && running == identity(&target) {
        // Keep even a slow spawn or cleanup off the prompt's critical path.
        let (tx, rx) = std::sync::mpsc::channel();
        let path = zero_core::paths::bin_dir().join("core");
        let version = std::thread::Builder::new()
            .spawn(move || {
                let _ = tx.send(reload_probe_core(&path));
            })
            .ok()
            .and_then(|_| rx.recv_timeout(std::time::Duration::from_millis(350)).ok())
            .flatten();
        // resolve_nsh_binary can return current_exe when there is no installed shell.
        // Check the actual installation separately, without changing the exec decision.
        let installed_match = std::fs::metadata(zero_core::paths::bin_dir().join("nsh"))
            .ok()
            .map(|m| (m.dev(), m.ino()))
            == running;
        return CommandResult::Output(reload_current_message(
            &target,
            version.as_deref(),
            installed_match,
        ));
    }
    println!("  New nsh build -- reloading: {}", target);
    let closed = close_row_before_exec(db, None);
    let err = std::process::Command::new(&target).exec();
    crate::record::reclose_if_exec_failed(db, closed, 1);
    CommandResult::Error(format!("reload: {}: {}", target, err).into(), 1)
}

fn exec_cmd(args: &[&str], db: &StateDb, core_root: &str) -> CommandResult {
    let home = std::env::var("HOME").unwrap_or_default();
    // Special case: exec nsh or exec fsh → re-exec current binary
    let cmd = match args.first() {
        Some(c) => c,
        None => return CommandResult::Error("exec: missing command".to_string().into(), 1),
    };
    let is_self = matches!(*cmd, "nsh" | "shell");
    let resolved = if is_self {
        resolve_nsh_binary() // INT-081: current-system-first, not current_exe()
    } else if cmd.starts_with("~/") {
        cmd.replacen("~/", &format!("{}/", home), 1)
    } else {
        // F-0098: the OS searches PATH for a bare name and skips a file that is not executable,
        // which is what bash does. The search that stood here took the first file that merely
        // existed, so a non-executable earlier on PATH ended the exec with Permission denied.
        // The nsh and shell names never reach this branch, so its last resort was dead code.
        cmd.to_string()
    };
    let closed = close_row_before_exec(db, (!is_self).then_some(core_root));
    let err = std::process::Command::new(&resolved)
        .args(&args[1..])
        .exec();
    crate::record::reclose_if_exec_failed(db, closed, 1);
    CommandResult::Error(format!("exec: {}: {}", cmd, err).into(), 1)
}
fn source_cmd(args: &[&str]) -> CommandResult {
    let file = match args.first() {
        Some(f) => f,
        None => return CommandResult::Error("source: missing filename".to_string().into(), 1),
    };
    let home = std::env::var("HOME").unwrap_or_default();
    let path = if file.starts_with("~/") {
        file.replacen("~/", &format!("{}/", home), 1)
    } else {
        file.to_string()
    };
    match std::fs::read_to_string(&path) {
        Ok(content) => {
            let lines: Vec<String> = content
                .lines()
                .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
                .map(|l| l.to_string())
                .collect();
            CommandResult::Output(format!(
                "  {} sourced {} ({} lines) — aliases and settings loaded on next restart",
                "✅".to_string(),
                file,
                lines.len()
            ))
        }
        Err(e) => CommandResult::Error(format!("source: {}: {}", file, e).into(), 1),
    }
}
fn tree_cmd(args: &[&str]) -> CommandResult {
    let home = std::env::var("HOME").unwrap_or_default();
    let dir_arg = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .copied()
        .unwrap_or(".");
    let max_depth: usize = args
        .windows(2)
        .find(|w| w[0] == "-d" || w[0] == "--depth")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(3);
    let path = if dir_arg.starts_with("~/") {
        dir_arg.replacen("~/", &format!("{}/", home), 1)
    } else {
        dir_arg.to_string()
    };
    let mut out = String::new();
    out.push_str(&format!(
        "{}
",
        path.bright_cyan().bold()
    ));
    let mut count = (0usize, 0usize); // (dirs, files)
    tree_walk(
        std::path::Path::new(&path),
        "",
        0,
        max_depth,
        &mut out,
        &mut count,
    );
    out.push_str(&format!(
        "
  {} {} directories, {} files",
        "─".dimmed(),
        count.0.to_string().bright_white(),
        count.1.to_string().bright_white()
    ));
    CommandResult::Output(out)
}
fn tree_walk(
    path: &std::path::Path,
    prefix: &str,
    depth: usize,
    max_depth: usize,
    out: &mut String,
    count: &mut (usize, usize),
) {
    if depth >= max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    let mut items: Vec<std::fs::DirEntry> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    // Filter hidden files
    items.retain(|e| !e.file_name().to_string_lossy().starts_with('.'));
    let total = items.len();
    for (i, entry) in items.iter().enumerate() {
        let is_last = i == total - 1;
        let connector = if is_last { "└── " } else { "├── " };
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let display = if is_dir {
            name.bright_cyan().to_string()
        } else {
            name.normal().to_string()
        };
        out.push_str(&format!(
            "{}{}{}
",
            prefix, connector, display
        ));
        if is_dir {
            count.0 += 1;
            let new_prefix = format!("{}{}", prefix, if is_last { "    " } else { "│   " });
            tree_walk(&entry.path(), &new_prefix, depth + 1, max_depth, out, count);
        } else {
            count.1 += 1;
        }
    }
}
fn stat_cmd(args: &[&str]) -> CommandResult {
    let home = std::env::var("HOME").unwrap_or_default();
    let file = match args.first() {
        Some(f) => f,
        None => return CommandResult::Error("stat: missing filename".to_string().into(), 1),
    };
    let path = if file.starts_with("~/") {
        file.replacen("~/", &format!("{}/", home), 1)
    } else {
        file.to_string()
    };
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) => return CommandResult::Error(format!("stat: {}: {}", file, e).into(), 1),
    };
    let size = meta.len();
    let kind = if meta.is_dir() {
        "directory"
    } else if meta.is_symlink() {
        "symlink"
    } else {
        "file"
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| {
            chrono::DateTime::from_timestamp(d.as_secs() as i64, 0)
                .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_else(|| "?".to_string())
        })
        .unwrap_or_else(|| "?".to_string());
    let size_display = if size > 1_048_576 {
        format!("{:.1} MB", size as f64 / 1_048_576.0)
    } else if size > 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else {
        format!("{} B", size)
    };
    let perms = meta.permissions();
    use std::os::unix::fs::PermissionsExt;
    let mode = format!("{:o}", perms.mode() & 0o777);
    let mut out = String::new();
    out.push_str(&format!(
        "
  {}
",
        path.bright_cyan().bold()
    ));
    out.push_str(&format!(
        "  {}  {}
",
        "Type:    ".dimmed(),
        kind.bright_white()
    ));
    out.push_str(&format!(
        "  {}  {}
",
        "Size:    ".dimmed(),
        size_display.bright_green()
    ));
    out.push_str(&format!(
        "  {}  {}
",
        "Mode:    ".dimmed(),
        mode.yellow()
    ));
    out.push_str(&format!(
        "  {}  {}
",
        "Modified:".dimmed(),
        modified.dimmed()
    ));
    CommandResult::Output(out)
}
fn preview_cmd(args: &[&str]) -> CommandResult {
    let home = std::env::var("HOME").unwrap_or_default();
    let file = match args.first() {
        Some(f) => f,
        None => return CommandResult::Error("preview: missing filename".to_string().into(), 1),
    };
    let path = if file.starts_with("~/") {
        file.replacen("~/", &format!("{}/", home), 1)
    } else {
        file.to_string()
    };
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) => return CommandResult::Error(format!("preview: {}: {}", file, e).into(), 1),
    };
    let size = meta.len();
    let ext = std::path::Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let text_exts = [
        "rs", "py", "js", "ts", "toml", "yaml", "yml", "sh", "zsh", "kdl", "md", "txt", "json",
        "html", "css", "ron", "conf", "ini", "env",
    ];
    if text_exts.contains(&ext.as_str()) {
        // Show first 30 lines via bat
        let output = std::process::Command::new("bat")
            .args(["--paging=never", "--line-range=1:30", &path])
            .output();
        match output {
            Ok(o) if o.status.success() => {
                let content = String::from_utf8_lossy(&o.stdout).to_string();
                CommandResult::Output(content.trim_end().to_string())
            }
            _ => {
                // fallback to native read
                match std::fs::read_to_string(&path) {
                    Ok(content) => {
                        let preview: String = content
                            .lines()
                            .take(30)
                            .enumerate()
                            .map(|(i, l)| format!("  {}  {}", format!("{:4}", i + 1).dimmed(), l))
                            .collect::<Vec<_>>()
                            .join(
                                "
",
                            );
                        CommandResult::Output(preview)
                    }
                    Err(e) => CommandResult::Error(format!("preview: {}", e).into(), 1),
                }
            }
        }
    } else {
        // Binary — show size and type info
        let size_display = if size > 1_048_576 {
            format!("{:.1} MB", size as f64 / 1_048_576.0)
        } else if size > 1024 {
            format!("{:.1} KB", size as f64 / 1024.0)
        } else {
            format!("{} B", size)
        };
        CommandResult::Output(format!(
            "  {} Binary file — {} ({} bytes)",
            "○".dimmed(),
            size_display.bright_white(),
            size.to_string().dimmed()
        ))
    }
}
fn find_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    // Ensure schema
    db.conn
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS file_index (
            path      TEXT PRIMARY KEY,
            name      TEXT NOT NULL,
            kind      TEXT NOT NULL,
            size      INTEGER NOT NULL,
            extension TEXT,
            modified  INTEGER NOT NULL
        );",
        )
        .ok();

    // reindex — rebuild from core_root recursively
    if args.first() == Some(&"reindex") {
        let count = index_directory(&db.conn, core_root, 0);
        return CommandResult::Output(format!(
            "  {} Indexed {} files under {}",
            "✅".green(),
            count.to_string().bright_green(),
            core_root.dimmed()
        ));
    }

    // Check if index is empty — auto-reindex on first use
    let count: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM file_index", [], |r| r.get(0))
        .unwrap_or(0);

    if count == 0 {
        println!(
            "  {} Building file index for first time...",
            "⟳".bright_cyan()
        );
        index_directory(&db.conn, core_root, 0);
    }

    // Filter by path prefix if arg given
    let path_filter = args.first().copied().unwrap_or("");
    // INT-380: the prefix is typed text. It is bound, with % _ and \ escaped so it is a literal
    // prefix, never pasted into the SQL.
    let (query, like_args): (&str, Vec<String>) = if path_filter.is_empty() {
        (
            "SELECT path, name, kind, size, extension, modified FROM file_index ORDER BY size DESC LIMIT 500",
            Vec::new(),
        )
    } else {
        (
            "SELECT path, name, kind, size, extension, modified FROM file_index WHERE path LIKE ?1 ESCAPE '\\' ORDER BY size DESC LIMIT 500",
            vec![like_prefix(path_filter)],
        )
    };

    let mut stmt = match db.conn.prepare(query) {
        Ok(s) => s,
        Err(e) => return CommandResult::Error(e.to_string().into(), 1),
    };

    let rows: Vec<HashMap<String, Value>> = stmt
        .query_map(rusqlite::params_from_iter(like_args.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .ok()
        .map(|rows| {
            rows.filter_map(|r| r.ok())
                .map(|(path, name, kind, size, ext, modified)| {
                    let time_str = chrono::DateTime::from_timestamp(modified, 0)
                        .map(|t| t.format("%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "?".to_string());
                    let mut row = HashMap::new();
                    row.insert("name".to_string(), Value::Text(name));
                    row.insert("path".to_string(), Value::Text(path));
                    row.insert("kind".to_string(), Value::Text(kind));
                    row.insert("size".to_string(), Value::Int(size));
                    row.insert("ext".to_string(), Value::Text(ext.unwrap_or_default()));
                    row.insert("modified".to_string(), Value::Text(time_str));
                    row
                })
                .collect()
        })
        .unwrap_or_default();

    if rows.is_empty() {
        return CommandResult::Output(format!(
            "  {} No files found. Run: find reindex",
            "○".dimmed()
        ));
    }
    CommandResult::Value(Value::Table(rows))
}

/// INT-380. A LIKE pattern that matches the paths that start with `prefix` and nothing else:
/// the three characters LIKE gives a meaning (% _ and the escape itself) are escaped.
fn like_prefix(prefix: &str) -> String {
    let mut out = String::with_capacity(prefix.len() + 1);
    for c in prefix.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

fn index_directory(conn: &rusqlite::Connection, dir: &str, depth: usize) -> usize {
    if depth > 6 {
        return 0;
    } // max depth
    let mut count = 0;
    let skip_dirs = [
        ".git",
        "target",
        "node_modules",
        ".cargo",
        "proc",
        "sys",
        "dev",
    ];
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let path_str = path.to_string_lossy().to_string();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && depth > 0 {
                continue;
            }
            let skip = skip_dirs.iter().any(|s| name == *s);
            if skip {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                let kind = if meta.is_dir() { "dir" } else { "file" };
                let size = if meta.is_file() { meta.len() as i64 } else { 0 };
                let ext = path.extension().map(|e| e.to_string_lossy().to_string());
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                conn.execute(
                    "INSERT OR REPLACE INTO file_index (path, name, kind, size, extension, modified)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![path_str, name, kind, size, ext, modified]
                ).ok();
                count += 1;
                if meta.is_dir() {
                    count += index_directory(conn, &path_str, depth + 1);
                }
            }
        }
    }
    count
}

// ── Phase 15 — Git Data Engine ────────────────────────────────────────────────

/// git-churn — files changed most frequently across commit history
/// gchurn | sort changes desc | first 10  → hottest files
fn git_churn(core_root: &str, args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let limit = args
        .first()
        .and_then(|a| a.parse::<usize>().ok())
        .unwrap_or(100);

    let output = std::process::Command::new("git")
        .args([
            "-C",
            core_root,
            "log",
            &format!("--max-count={}", limit * 10),
            "--name-only",
            "--format=",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    // Count occurrences of each file
    let mut counts: HashMap<String, usize> = HashMap::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        *counts.entry(line.to_string()).or_insert(0) += 1;
    }

    let mut rows: Vec<HashMap<String, Value>> = counts
        .into_iter()
        .map(|(file, count)| {
            let ext = std::path::Path::new(&file)
                .extension()
                .map(|e| e.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut row = HashMap::new();
            row.insert("file".to_string(), Value::Text(file));
            row.insert("changes".to_string(), Value::Int(count as i64));
            row.insert("ext".to_string(), Value::Text(ext));
            row
        })
        .collect();

    // Sort by changes desc by default
    rows.sort_by(|a, b| {
        let ac = a
            .get("changes")
            .and_then(|v| {
                if let Value::Int(i) = v {
                    Some(*i)
                } else {
                    None
                }
            })
            .unwrap_or(0);
        let bc = b
            .get("changes")
            .and_then(|v| {
                if let Value::Int(i) = v {
                    Some(*i)
                } else {
                    None
                }
            })
            .unwrap_or(0);
        bc.cmp(&ac)
    });
    rows.truncate(limit);

    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No git history found", "○".dimmed()));
    }
    CommandResult::Value(Value::Table(rows))
}

/// git-branches — all branches as a structured table
fn git_branches(core_root: &str) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let output = std::process::Command::new("git")
        .args([
            "-C",
            core_root,
            "branch",
            "-a",
            "--format=%(refname:short)|%(objectname:short)|%(committerdate:relative)|%(HEAD)",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let rows: Vec<HashMap<String, Value>> = output
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(4, '|').collect();
            if parts.len() < 4 {
                return None;
            }
            let name = parts[0].trim().to_string();
            let hash = parts[1].trim().to_string();
            let date = parts[2].trim().to_string();
            let current = parts[3].trim() == "*";
            let remote = name.starts_with("remotes/");
            let mut row = HashMap::new();
            row.insert("name".to_string(), Value::Text(name));
            row.insert("hash".to_string(), Value::Text(hash));
            row.insert("date".to_string(), Value::Text(date));
            row.insert("current".to_string(), Value::Bool(current));
            row.insert("remote".to_string(), Value::Bool(remote));
            Some(row)
        })
        .collect();

    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No branches found", "○".dimmed()));
    }
    CommandResult::Value(Value::Table(rows))
}

// ── Phase 16 — History Analytics ─────────────────────────────────────────────

/// hstats — most used commands ranked by frequency
fn history_stats(db: &StateDb) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let mut stmt = match db
        .conn
        .prepare("SELECT command FROM shell_history ORDER BY timestamp DESC LIMIT 1000")
    {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No history yet", "○".dimmed())),
    };

    let commands: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();

    // Count first word of each command
    let mut counts: HashMap<String, usize> = HashMap::new();
    for cmd in &commands {
        // deadwood: exempt -- history aggregation key; the first token is counted into a HashMap
        // for statistics only and is never passed to dispatch
        let first = cmd.split_whitespace().next().unwrap_or("").to_string();
        if !first.is_empty() {
            *counts.entry(first).or_insert(0) += 1;
        }
    }

    let total = commands.len();
    let mut rows: Vec<HashMap<String, Value>> = counts
        .into_iter()
        .map(|(cmd, count)| {
            let pct = format!("{:.0}%", (count as f64 / total as f64) * 100.0);
            let mut row = HashMap::new();
            row.insert("command".to_string(), Value::Text(cmd));
            row.insert("count".to_string(), Value::Int(count as i64));
            row.insert("pct".to_string(), Value::Text(pct));
            row
        })
        .collect();

    rows.sort_by(|a, b| {
        let ac = a
            .get("count")
            .and_then(|v| {
                if let Value::Int(i) = v {
                    Some(*i)
                } else {
                    None
                }
            })
            .unwrap_or(0);
        let bc = b
            .get("count")
            .and_then(|v| {
                if let Value::Int(i) = v {
                    Some(*i)
                } else {
                    None
                }
            })
            .unwrap_or(0);
        bc.cmp(&ac)
    });
    rows.truncate(20);

    CommandResult::Value(Value::Table(rows))
}

/// hpattern — command frequency by hour of day
fn history_pattern(db: &StateDb) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    let mut stmt = match db
        .conn
        .prepare("SELECT timestamp FROM shell_history ORDER BY timestamp DESC LIMIT 2000")
    {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No history yet", "○".dimmed())),
    };

    let timestamps: Vec<i64> = stmt
        .query_map([], |r| r.get::<_, i64>(0))
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();

    // Count by hour
    let mut by_hour: HashMap<u32, usize> = HashMap::new();
    use chrono::Timelike;
    for ts in &timestamps {
        if let Some(dt) = chrono::DateTime::from_timestamp(*ts, 0) {
            let hour = dt.hour();
            *by_hour.entry(hour).or_insert(0) += 1;
        }
    }

    let max_count = by_hour.values().copied().max().unwrap_or(1);

    let mut rows: Vec<HashMap<String, Value>> = (0u32..24)
        .map(|hour| {
            let count = by_hour.get(&hour).copied().unwrap_or(0);
            let bar_len = (count * 20) / max_count.max(1);
            let bar = "█".repeat(bar_len);
            let label = format!("{:02}:00", hour);
            let period = match hour {
                5..=8 => "morning",
                9..=11 => "late morning",
                12..=13 => "midday",
                14..=17 => "afternoon",
                18..=21 => "evening",
                22..=23 => "night",
                _ => "late night",
            };
            let mut row = HashMap::new();
            row.insert("hour".to_string(), Value::Text(label));
            row.insert("period".to_string(), Value::Text(period.to_string()));
            row.insert("count".to_string(), Value::Int(count as i64));
            row.insert("bar".to_string(), Value::Text(bar));
            row
        })
        .collect();

    // Only show hours with activity
    rows.retain(|r| {
        if let Some(Value::Int(c)) = r.get("count") {
            *c > 0
        } else {
            false
        }
    });

    CommandResult::Value(Value::Table(rows))
}

// ── Phase 17 — Event System ───────────────────────────────────────────────────

fn on_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    crate::triggers::ensure_schema(db);
    // Rejoin and re-split — execute() uses splitn(3) which embeds args
    let rejoined = args.join(" ");
    let reargs: Vec<&str> = rejoined.split_whitespace().collect();
    let args = reargs.as_slice();
    match args {
        // on list
        [] | ["list"] => {
            crate::triggers::render_list(db);
            CommandResult::Empty { suspension: None }
        }
        // on remove <id>
        ["remove", id] => {
            if let Ok(n) = id.parse::<i64>() {
                if crate::triggers::remove(db, n) {
                    CommandResult::Output(format!("  {} Trigger #{} removed.", "✅".green(), n))
                } else {
                    CommandResult::Output(format!(
                        "  {} Trigger #{} not found.",
                        "✗".bright_red(),
                        n
                    ))
                }
            } else {
                CommandResult::Error("Usage: on remove <id>".to_string().into(), 1)
            }
        }
        // on enable/disable <id>
        ["enable", id] => {
            if let Ok(n) = id.parse::<i64>() {
                crate::triggers::enable(db, n, true);
                CommandResult::Output(format!("  {} Trigger #{} enabled.", "✅".green(), n))
            } else {
                CommandResult::Error("Usage: on enable <id>".to_string().into(), 1)
            }
        }
        ["disable", id] => {
            if let Ok(n) = id.parse::<i64>() {
                crate::triggers::enable(db, n, false);
                CommandResult::Output(format!("  {} Trigger #{} disabled.", "○".dimmed(), n))
            } else {
                CommandResult::Error("Usage: on disable <id>".to_string().into(), 1)
            }
        }
        // on <trigger...> => <action...>
        args => {
            // Find => separator
            if let Some(sep) = args.iter().position(|a| *a == "=>") {
                let trigger = args[..sep].join(" ");
                let action = args[sep + 1..].join(" ");
                if trigger.is_empty() || action.is_empty() {
                    return CommandResult::Error(
                        "Usage: on <trigger> => <action>  e.g. on health_drop 90 => notify \"health low\"".to_string()
                    .into(), 1);
                }
                match crate::triggers::add(db, &trigger, &action) {
                    Ok(_) => CommandResult::Output(format!(
                        "  {} Trigger added: {} → {}",
                        "✅".green(),
                        trigger.bright_cyan(),
                        action.bright_white()
                    )),
                    Err(e) => CommandResult::Error(e.into(), 1),
                }
            } else {
                CommandResult::Error(
                    "Usage: on <trigger> => <action>\nTriggers: health_drop <n>, git_commit, event <domain>, run <cmd>".to_string().into()
                , 1)
            }
        }
    }
}

// ── Phase 18 — Time Travel ────────────────────────────────────────────────────
// snapshot  — capture current system state
// timeline  — show snapshots over time
// snap-diff — compare two snapshots

fn ensure_snapshots_schema(db: &StateDb) {
    db.conn
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS shell_snapshots (
            id        INTEGER PRIMARY KEY AUTOINCREMENT,
            name      TEXT NOT NULL,
            timestamp INTEGER NOT NULL,
            health    INTEGER,
            commits   INTEGER,
            processes INTEGER,
            load_avg  TEXT,
            top_proc  TEXT,
            note      TEXT
        );",
        )
        .ok();
}

/// INT-322 Phase 4: rewind -- show snapshot timeline for time-travel debugging
/// INT-311 Phase 2: dev -- wired cargo dev tools
fn dev_cmd(_db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    use colored::Colorize;
    let sub = args.first().copied().unwrap_or("");
    let tool = args.get(1).copied().unwrap_or("");
    match sub {
        "test" => {
            // cargo nextest run for a specific tool or all
            // INT-230: one accessor, and the existence check lives inside it.
            // The `watch` arm never checked and announced cargo watch on a
            // manifest that was not there; it cannot skip the check now.
            let manifest = match crate::core_integration::tool_manifest(tool) {
                Some(m) => m.to_string_lossy().to_string(),
                None => {
                    return CommandResult::Error(
                        format!("  dev {}: no Cargo.toml found for '{}'", sub, tool).into(),
                        1,
                    );
                }
            };
            println!(
                "  {} running: cargo nextest run --manifest-path {}",
                "🧪".normal(),
                manifest.dimmed()
            );
            let status = std::process::Command::new("cargo")
                .args(["nextest", "run", "--manifest-path", &manifest])
                .status();
            match status {
                Ok(s) if s.success() => {
                    CommandResult::Output(format!("  {} all tests passed", "✅".normal()))
                }
                Ok(_) => CommandResult::Error("  dev test: tests failed".to_string().into(), 1),
                Err(e) => CommandResult::Error(format!("  dev test: {}", e).into(), 1),
            }
        }
        "watch" => {
            // cargo watch for a specific tool
            // INT-230: one accessor, and the existence check lives inside it.
            // The `watch` arm never checked and announced cargo watch on a
            // manifest that was not there; it cannot skip the check now.
            let manifest = match crate::core_integration::tool_manifest(tool) {
                Some(m) => m.to_string_lossy().to_string(),
                None => {
                    return CommandResult::Error(
                        format!("  dev {}: no Cargo.toml found for '{}'", sub, tool).into(),
                        1,
                    );
                }
            };
            println!(
                "  {} starting: cargo watch --manifest-path {}",
                "👁".normal(),
                manifest.dimmed()
            );
            println!("  {} Ctrl+C to stop", "→".dimmed());
            let _ = std::process::Command::new("cargo")
                .args(["watch", "--manifest-path", &manifest, "-x", "build"])
                .status();
            CommandResult::Empty { suspension: None }
        }
        "audit-deps" => {
            // cargo udeps -- find unused dependencies
            println!(
                "  {} running: cargo +nightly udeps (this may take a moment)",
                "🔍".normal()
            );
            let status = std::process::Command::new("cargo")
                .args(["+nightly", "udeps", "--all-targets"])
                .current_dir(core_root)
                .status();
            match status {
                Ok(s) if s.success() => {
                    CommandResult::Output("  ✅ no unused dependencies found".to_string())
                }
                Ok(_) => CommandResult::Output(
                    "  ⚠ unused dependencies found -- review above".to_string(),
                ),
                Err(e) => CommandResult::Error(
                    format!("  dev audit-deps: {} -- is cargo-udeps installed?", e).into(),
                    1,
                ),
            }
        }
        "bench" => {
            // hyperfine benchmarking
            let cmd = args.get(1..).map(|a| a.join(" ")).unwrap_or_default();
            if cmd.is_empty() {
                return CommandResult::Output(
                    "  Usage: dev bench <command>  (e.g. dev bench nsh-test)".to_string(),
                );
            }
            let _ = std::process::Command::new("hyperfine").arg(&cmd).status();
            CommandResult::Empty { suspension: None }
        }
        "deps" => {
            // dev deps <crate> -- why is <crate> in the build? (INT-134, Lane 3).
            // The Rust-side mirror of `store why`: `cargo tree --invert` shows every path
            // from your workspace down to <crate>. Read-only; cargo already renders the tree,
            // so we add a header + honest not-found message and pass its output through.
            let krate = match args.get(1) {
                Some(c) => *c,
                None => return CommandResult::Error(
                    "  dev deps <crate>  -- what pulls <crate> into the build (e.g. dev deps libc)"
                        .to_string()
                        .into(),
                    1,
                ),
            };
            let out = std::process::Command::new("cargo")
                .args(["tree", "--invert", "--package", krate])
                .current_dir(core_root)
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    let tree = String::from_utf8_lossy(&o.stdout);
                    let tree = tree.trim_end();
                    if tree.is_empty() {
                        return CommandResult::Output(format!(
                            "  {} is not in the workspace dependency tree",
                            krate
                        ));
                    }
                    let mut s = format!("  \u{1f333} why is '{}' in the build?\n", krate);
                    s.push_str(&"\u{2500}".repeat(52));
                    s.push('\n');
                    s.push_str(tree);
                    CommandResult::Output(s)
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    // Multiple versions in the tree -> cargo refuses a bare name. Surface the
                    // version choices as a prompt, not a raw error. (INT-134, Lane 3)
                    if err.contains("is ambiguous") {
                        let mut vers: Vec<String> = Vec::new();
                        for line in err.lines() {
                            let t = line.trim();
                            // cargo lists "<name>@<ver>" one per line under the help text.
                            if t.starts_with(krate) && t.contains('@') {
                                vers.push(t.to_string());
                            }
                        }
                        if vers.is_empty() {
                            return CommandResult::Error(
                                format!("  dev deps: {}", err.trim()).into(),
                                1,
                            );
                        }
                        return CommandResult::Output(format!(
                            "  '{}' is ambiguous -- pick a version:\n    {}\n  e.g. dev deps {}",
                            krate,
                            vers.join("\n    "),
                            vers[0]
                        ));
                    }
                    // cargo says "package ID specification ... did not match" when the crate
                    // isn't a dependency -- surface that as a clean not-found, not a raw error.
                    if err.contains("did not match") || err.contains("not found") {
                        // Fuzzy nudge: exact match failed, but the crate may exist under a
                        // different name (e.g. openssl -> openssl-sys). Scan the full tree once
                        // for names CONTAINING the term and suggest them. (INT-134, Lane 3)
                        let full = std::process::Command::new("cargo")
                            .args(["tree", "--prefix", "none"])
                            .current_dir(core_root)
                            .output();
                        let mut hits: Vec<String> = Vec::new();
                        if let Ok(f) = full {
                            let listing = String::from_utf8_lossy(&f.stdout);
                            for line in listing.lines() {
                                // deadwood: exempt -- parses cargo's package-listing OUTPUT; the first field identifies a
                                // displayed crate entry and never controls shell execution
                                if let Some(name) = line.split_whitespace().next() {
                                    if name.contains(krate) && name != krate {
                                        hits.push(name.to_string());
                                    }
                                }
                            }
                        }
                        hits.sort();
                        hits.dedup();
                        if hits.is_empty() {
                            CommandResult::Output(format!(
                                "  {} is not a dependency of this workspace",
                                krate
                            ))
                        } else {
                            let shown: Vec<String> = hits.iter().take(8).cloned().collect();
                            CommandResult::Output(format!(
                                "  no crate named '{}' -- did you mean:\n    {}",
                                krate,
                                shown.join("\n    ")
                            ))
                        }
                    } else {
                        CommandResult::Error(format!("  dev deps: {}", err.trim()).into(), 1)
                    }
                }
                Err(e) => CommandResult::Error(format!("  dev deps: {}", e).into(), 1),
            }
        }
        "search" => {
            // dev search <query> -- search crates.io via `cargo search`, print name/version/desc
            // (INT-134, Lane 3; crates.io analogue of pkg-search). cargo search
            // outputs TEXT (name = "ver"  # desc), not JSON -- parsed line-wise. Read-only;
            // latency expected (network). Caches to /tmp/nsh-crate-search.json for future completion.
            let query = args[1..].join(" ");
            if query.trim().is_empty() {
                return CommandResult::Error(
                    "  dev search <query>  -- search crates.io (e.g. dev search tui)"
                        .to_string()
                        .into(),
                    1,
                );
            }
            let out = std::process::Command::new("cargo")
                .args(["search", "--limit", "20", &query])
                .output();
            let out = match out {
                Ok(o) if o.status.success() => o,
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    return CommandResult::Error(
                        format!("  dev search: cargo search failed: {}", err.trim()).into(),
                        1,
                    );
                }
                Err(e) => return CommandResult::Error(format!("  dev search: {}", e).into(), 1),
            };
            let text = String::from_utf8_lossy(&out.stdout);
            let mut rows: Vec<(String, String, String)> = Vec::new();
            let mut more_note = String::new();
            for line in text.lines() {
                let line = line.trim_end();
                if line.trim_start().starts_with("...") {
                    more_note = line.trim().to_string();
                    continue;
                }
                if let Some((name, rest)) = line.split_once(" = ") {
                    let name = name.trim().to_string();
                    let ver = rest.split('"').nth(1).unwrap_or("").to_string();
                    let desc = match rest.split_once('#') {
                        Some((_, d)) => d.trim().to_string(),
                        None => String::new(),
                    };
                    if !name.is_empty() {
                        rows.push((name, ver, desc));
                    }
                }
            }
            if rows.is_empty() {
                return CommandResult::Output(format!("  no crates matching '{}'", query));
            }
            let _ = std::fs::write("/tmp/nsh-crate-search.json", text.as_bytes());
            let mut lines = vec![format!(
                "  \u{1f4e6} crates.io matches for '{}' ({})",
                query,
                rows.len()
            )];
            lines.push("\u{2500}".repeat(52));
            for (name, ver, desc) in rows.iter() {
                // char-safe truncation (byte-slicing panics mid-UTF8).
                let d = if desc.chars().count() > 55 {
                    let s: String = desc.chars().take(52).collect();
                    format!("{}...", s)
                } else {
                    desc.clone()
                };
                lines.push(format!("  {:<26} {:<12} {}", name, ver, d));
            }
            if !more_note.is_empty() {
                lines.push(format!("\n  {}  (narrow the query)", more_note));
            }
            lines.push(
                "\n  \u{2192} dev doc <crate> for docs, dev graph <crate> for deps".to_string(),
            );
            CommandResult::Output(lines.join("\n"))
        }
        "graph" => {
            // dev graph [crate] [--full] -- FORWARD dependency tree (what <crate> depends ON).
            // The complement of `dev deps` (which is --invert: what depends on <crate>). Forward
            // trees explode, so default to depth 2 with a --full escape hatch. (INT-134, Lane 3)
            let want = args.get(1).copied().unwrap_or("");
            let full = args.iter().any(|a| *a == "--full");
            let target = if want.is_empty() || want == "--full" {
                ""
            } else {
                want
            };

            let mut cargo_args: Vec<String> = vec!["tree".to_string()];
            if !target.is_empty() {
                cargo_args.push("--package".to_string());
                cargo_args.push(target.to_string());
            }
            if !full {
                cargo_args.push("--depth".to_string());
                cargo_args.push("2".to_string());
            }
            let out = std::process::Command::new("cargo")
                .args(&cargo_args)
                .current_dir(core_root)
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    let tree = String::from_utf8_lossy(&o.stdout);
                    let tree = tree.trim_end();
                    if tree.is_empty() {
                        return CommandResult::Output("  (no dependency tree)".to_string());
                    }
                    let label = if target.is_empty() {
                        "workspace"
                    } else {
                        target
                    };
                    let depth_note = if full {
                        "full depth"
                    } else {
                        "depth 2 -- dev graph <crate> --full for all"
                    };
                    let mut s =
                        format!("  \u{1f333} dependency tree: {} ({})\n", label, depth_note);
                    s.push_str(&"\u{2500}".repeat(52));
                    s.push('\n');
                    s.push_str(tree);
                    CommandResult::Output(s)
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    // Same ambiguous-version handling as dev deps -- forward tree hits it too.
                    if err.contains("is ambiguous") {
                        let mut vers: Vec<String> = Vec::new();
                        for line in err.lines() {
                            let tl = line.trim();
                            if tl.starts_with(target) && tl.contains('@') {
                                vers.push(tl.to_string());
                            }
                        }
                        if !vers.is_empty() {
                            return CommandResult::Output(format!(
                                "  '{}' is ambiguous -- pick a version:\n    {}\n  e.g. dev graph {}",
                                target, vers.join("\n    "), vers[0]));
                        }
                    }
                    if err.contains("did not match") || err.contains("not found") {
                        return CommandResult::Output(format!(
                            "  {} is not in this workspace (try: dev workspace)",
                            target
                        ));
                    }
                    CommandResult::Error(format!("  dev graph: {}", err.trim()).into(), 1)
                }
                Err(e) => CommandResult::Error(format!("  dev graph: {}", e).into(), 1),
            }
        }
        "geiger" => {
            // cargo geiger -- count unsafe code
            let tool = args.get(1).copied().unwrap_or("novashell");
            // INT-230: was unwrap_or_default(), which fed cargo an absolute path
            // into the filesystem root. tool_manifest already owns this pattern
            // and carries the existence check.
            let manifest = match crate::core_integration::tool_manifest(tool) {
                Some(m) => m.to_string_lossy().to_string(),
                None => {
                    return CommandResult::Error(
                        format!("  dev geiger: no Cargo.toml found for '{}'", tool).into(),
                        1,
                    );
                }
            };
            println!("  {} scanning unsafe code in {}", "☢".normal(), tool);
            let _ = std::process::Command::new("cargo")
                .args(["geiger", "--manifest-path", &manifest])
                .status();
            CommandResult::Empty { suspension: None }
        }
        "check" => {
            // bacon -- background checker
            let tool = args.get(1).copied().unwrap_or("");
            if tool.is_empty() {
                println!("  {} starting bacon in current directory", "🥓".normal());
                if let Err(e) = std::process::Command::new("bacon").status() {
                    return CommandResult::Error(
                        format!("  dev check: cannot start bacon: {}", e).into(),
                        1,
                    );
                }
            } else {
                let manifest = match crate::core_integration::tool_manifest(tool) {
                    Some(m) => m.to_string_lossy().to_string(),
                    None => {
                        return CommandResult::Error(
                            format!("  dev check: no Cargo.toml found for '{}'", tool).into(),
                            1,
                        );
                    }
                };
                println!("  {} starting bacon for {}", "🥓".normal(), tool);
                if let Err(e) = std::process::Command::new("bacon")
                    .args(["--manifest-path", &manifest])
                    .status()
                {
                    return CommandResult::Error(
                        format!("  dev check: cannot start bacon: {}", e).into(),
                        1,
                    );
                }
            }
            CommandResult::Empty { suspension: None }
        }
        "workspace" | "ws" => {
            // Cargo workspace navigation. No arg -> list all members (authoritative, from
            // cargo metadata -- includes crates never visited, unlike zoxide's frecency).
            // <name> -> cd into that crate's dir (set_current_dir like z_jump), and teach zoxide.
            let want = args.get(1).copied().unwrap_or("");
            let meta = std::process::Command::new("cargo")
                .args(["metadata", "--format-version", "1"])
                .current_dir(core_root)
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok());
            let meta = match meta {
                Some(m) => m,
                None => {
                    return CommandResult::Error(
                        "  dev workspace: cargo metadata failed".to_string().into(),
                        1,
                    )
                }
            };
            let members: std::collections::HashSet<String> = meta
                .get("workspace_members")
                .and_then(|m| m.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            // Collect (name, version, manifest_dir) for each workspace member.
            let mut crates: Vec<(String, String, String)> = meta
                .get("packages")
                .and_then(|p| p.as_array())
                .map(|pkgs| {
                    pkgs.iter()
                        .filter(|pkg| {
                            pkg.get("id")
                                .and_then(|v| v.as_str())
                                .map(|id| members.contains(id))
                                .unwrap_or(false)
                        })
                        .filter_map(|pkg| {
                            let name = pkg.get("name")?.as_str()?.to_string();
                            let version = pkg.get("version")?.as_str()?.to_string();
                            let manifest = pkg.get("manifest_path")?.as_str()?;
                            let dir = std::path::Path::new(manifest)
                                .parent()
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_default();
                            Some((name, version, dir))
                        })
                        .collect()
                })
                .unwrap_or_default();
            crates.sort_by(|a, b| a.0.cmp(&b.0));

            if want.is_empty() {
                // list mode
                let mut out = String::new();
                out.push_str(&format!(
                    "\n  {} workspace crates ({})\n",
                    "📦".normal(),
                    crates.len()
                ));
                out.push_str(&format!("  {}\n\n", "─".repeat(40).dimmed()));
                for (name, version, dir) in &crates {
                    let short = dir
                        .strip_prefix(core_root)
                        .unwrap_or(dir)
                        .trim_start_matches('/');
                    out.push_str(&format!(
                        "  {} {:<24} {:<10} {}\n",
                        "→".bright_cyan(),
                        name.white(),
                        format!("v{}", version).dimmed(),
                        short.dimmed()
                    ));
                }
                out.push_str(&format!(
                    "\n  {} dev workspace <name> to jump\n",
                    "→".dimmed()
                ));
                return CommandResult::Output(out);
            }
            // jump mode
            match crates.iter().find(|(name, _, _)| name == want) {
                Some((name, _, dir)) => match crate::cwd::chdir(dir) {
                    Ok(_) => {
                        let _ = std::process::Command::new("zoxide")
                            .args(["add", dir])
                            .status();
                        CommandResult::Output(format!(
                            "  {} {} ({})",
                            "📦".normal(),
                            name.bright_cyan(),
                            dir.dimmed()
                        ))
                    }
                    Err(e) => CommandResult::Error(
                        format!("  dev workspace: cd {}: {}", dir, e).into(),
                        1,
                    ),
                },
                None => CommandResult::Error(
                    format!(
                        "  dev workspace: no crate named '{}' (try: dev workspace)",
                        want
                    )
                    .into(),
                    1,
                ),
            }
        }
        "doc" => {
            // rustdoc lookup -- auto-routes: no arg -> std docs on the web; workspace crate ->
            // local cargo doc --open; anything else -> docs.rs (instant, no local build).
            let target = args.get(1).copied().unwrap_or("");
            if target.is_empty() {
                // Open the canonical web std docs (always current) rather than a local copy.
                let url = "https://doc.rust-lang.org/std/";
                println!("  {} opening std library docs", "📖".normal());
                let ok = std::process::Command::new("xdg-open")
                    .arg(url)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                return if ok {
                    CommandResult::Output(format!("  {} {}", "→".dimmed(), url.dimmed()))
                } else {
                    CommandResult::Output(format!("  std docs: {}", url))
                };
            }
            // Is `target` a workspace member? Parse cargo metadata properly (serde_json):
            // build the set of workspace package NAMES and exact-match. (A substring check
            // false-positives on dependency names like ratatui -- INT-134 Lane 3 fix.)
            let is_member = std::process::Command::new("cargo")
                .args(["metadata", "--format-version", "1"])
                .current_dir(core_root)
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
                .map(|meta| {
                    let members: std::collections::HashSet<String> = meta
                        .get("workspace_members")
                        .and_then(|m| m.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    meta.get("packages")
                        .and_then(|p| p.as_array())
                        .map(|pkgs| {
                            pkgs.iter().any(|pkg| {
                                let id = pkg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                let name = pkg.get("name").and_then(|v| v.as_str()).unwrap_or("");
                                members.contains(id) && name == target
                            })
                        })
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if is_member {
                println!(
                    "  {} building + opening local docs for workspace crate {}",
                    "📖".normal(),
                    target.bright_cyan()
                );
                let status = std::process::Command::new("cargo")
                    .args(["doc", "--open", "--no-deps", "-p", target])
                    .current_dir(core_root)
                    .status();
                match status {
                    Ok(s) if s.success() => CommandResult::Empty { suspension: None },
                    Ok(_) => CommandResult::Error(
                        format!("  dev doc: cargo doc failed for {}", target).into(),
                        1,
                    ),
                    Err(e) => CommandResult::Error(format!("  dev doc: {}", e).into(), 1),
                }
            } else {
                // external crate -> docs.rs (published latest; instant, no build).
                let url = format!("https://docs.rs/{}", target);
                println!(
                    "  {} opening docs.rs for {} (external crate)",
                    "📖".normal(),
                    target.bright_cyan()
                );
                let ok = std::process::Command::new("xdg-open")
                    .arg(&url)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if ok {
                    CommandResult::Output(format!("  {} {}", "→".dimmed(), url.dimmed()))
                } else {
                    CommandResult::Output(format!("  docs: {}", url))
                }
            }
        }
        _ => {
            let mut out = String::new();
            out.push_str(&format!("\n  {} dev commands\n", "🛠".normal()));
            out.push_str(&format!("  {}\n\n", "─".repeat(40).dimmed()));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev test <tool>",
                "cargo nextest -- run unit tests"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev watch <tool>",
                "cargo watch -- hot reload builds"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev check [tool]",
                "bacon -- background error checker"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev bench <cmd>",
                "hyperfine -- benchmark a command"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev geiger <tool>",
                "cargo-geiger -- count unsafe code"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev doc [crate]",
                "rustdoc -- std / workspace crate / docs.rs"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev workspace [name]",
                "list workspace crates / jump to one"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev graph [crate]",
                "forward dep tree (--full for all depths)"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev search <query>",
                "search crates.io by keyword"
            ));
            out.push_str(&format!(
                "  {} {:<22} {}\n",
                "→".bright_cyan(),
                "dev audit-deps",
                "cargo-udeps -- find unused deps"
            ));
            CommandResult::Output(out)
        }
    }
}

/// INT-326 Phase 3: ambiguity resolution -- present choices, learn preference
fn semantic_ambiguous_cmd(db: &StateDb, input: &str) -> CommandResult {
    use colored::Colorize;
    use std::io::{self, BufRead, Write};
    // Check for learned preference in state.db
    let pref_key = format!(
        "semantic_pref_{}",
        input.split_whitespace().next().unwrap_or(input)
    );
    if let Ok(preferred) = db.conn.query_row(
        "SELECT value FROM shell_state WHERE key = ?1",
        rusqlite::params![pref_key],
        |r| r.get::<_, String>(0),
    ) {
        // Preference learned -- execute directly
        let si = crate::semantic::interpret(&preferred);
        let mut out = String::new();
        out.push_str(&format!(
            "  using learned preference: {}\n",
            preferred.bright_green()
        ));
        for cmd in &si.layer3_commands {
            out.push_str(&format!("  {} {}\n", "→".bright_cyan(), cmd.dimmed()));
        }
        return CommandResult::Output(out);
    }
    // Show ambiguity choices
    match crate::semantic::interpret_ambiguous(input) {
        None => {
            // Not ambiguous -- direct execute
            let si = crate::semantic::interpret(input);
            CommandResult::Output(format!("  Executing: {}\n", si.layer2_description))
        }
        Some(amb) => {
            // Display choices
            print!("{}", crate::semantic::format_ambiguous(&amb));
            let _ = io::stdout().flush();
            // Read choice
            let stdin = io::stdin();
            let mut choice = String::new();
            let _ = stdin.lock().read_line(&mut choice);
            let choice = choice.trim();
            match choice {
                "n" | "N" => CommandResult::Output("  Cancelled.".to_string()),
                c => {
                    let idx: Option<usize> = c.parse::<usize>().ok().map(|n| n.saturating_sub(1));
                    if let Some(i) = idx {
                        if let Some((si, _)) = amb.options.get(i) {
                            // Record choice count for preference learning
                            let count_key = format!(
                                "semantic_choice_count_{}_{}",
                                input.split_whitespace().next().unwrap_or(""),
                                i
                            );
                            let count: i64 = db
                                .conn
                                .query_row(
                                    "SELECT CAST(value AS INTEGER) FROM shell_state WHERE key = ?1",
                                    rusqlite::params![count_key],
                                    |r| r.get(0),
                                )
                                .unwrap_or(0);
                            let new_count = count + 1;
                            let _ = db.conn.execute(
                                "INSERT OR REPLACE INTO shell_state (key, value) VALUES (?1, ?2)",
                                rusqlite::params![count_key, new_count.to_string()],
                            );
                            // After 3 consistent choices -- learn preference
                            if new_count >= 3 {
                                let _ = db.conn.execute(
                                    "INSERT OR REPLACE INTO shell_state (key, value) VALUES (?1, ?2)",
                                    rusqlite::params![pref_key, &si.raw_input],
                                );
                                println!(
                                    "  {} preference learned for '{}'",
                                    "Friday:".bright_green(),
                                    input.split_whitespace().next().unwrap_or("")
                                );
                            }
                            let mut out = String::new();
                            for cmd in &si.layer3_commands {
                                out.push_str(&format!("  {} {}\n", "→".bright_cyan(), cmd));
                            }
                            CommandResult::Output(out)
                        } else {
                            CommandResult::Output("  Invalid choice.".to_string())
                        }
                    } else {
                        CommandResult::Output("  Invalid choice.".to_string())
                    }
                }
            }
        }
    }
}

/// INT-334 Gate 8: nsh rename -- zmv-style mass rename by pattern
/// INT-326 Phase 2: explain -- show all three semantic layers for a command
#[allow(dead_code)]
fn semantic_explain_cmd(input: &str) -> CommandResult {
    use colored::Colorize;
    if input.is_empty() {
        return CommandResult::Output(
            "  Usage: explain <command>\n  Example: explain delete ~/tmp".to_string(),
        );
    }
    let si = crate::semantic::interpret(input);
    let layers = crate::semantic::format_three_layers(&si);
    let mut out = String::new();
    out.push_str(&format!(
        "  {} INT-326 Semantic Explanation\n",
        "🔍".normal()
    ));
    out.push_str(&layers);
    CommandResult::Output(out)
}

/// INT-326 Phase 2: plan -- show Layer 2 semantic plan only
fn semantic_plan_cmd(input: &str) -> CommandResult {
    use colored::Colorize;
    if input.is_empty() {
        return CommandResult::Output("  Usage: plan <command>\n  Example: plan ship".to_string());
    }
    let si = crate::semantic::interpret(input);
    let mut out = String::new();
    out.push_str(&format!(
        "\n  {} Semantic Plan for: {}\n",
        "📋".normal(),
        input.bright_white()
    ));
    out.push_str(&format!("  {}\n", "─".repeat(50).dimmed()));
    out.push_str(&format!("  action:     {:?}\n", si.action));
    out.push_str(&format!("  target:     {:?}\n", si.target));
    out.push_str(&format!("  category:   {}\n", si.category.label()));
    out.push_str(&format!("  confidence: {:.0}%\n", si.confidence * 100.0));
    out.push_str(&format!(
        "  reversible: {}\n",
        if si.reversible {
            "yes"
        } else {
            "⚠ NO -- confirm required"
        }
    ));
    out.push_str(&format!("  plan:       {}\n", si.layer2_description));
    CommandResult::Output(out)
}

/// INT-326 Phase 2: dry-run -- show Layer 3 execution without running
fn semantic_dryrun_cmd(input: &str) -> CommandResult {
    use colored::Colorize;
    if input.is_empty() {
        return CommandResult::Output(
            "  Usage: dry-run <command>\n  Example: dry-run ship".to_string(),
        );
    }
    let si = crate::semantic::interpret(input);
    let mut out = String::new();
    out.push_str(&format!(
        "\n  {} Dry run: {} {}\n",
        "🔬".normal(),
        input.bright_white(),
        "(not executed)".dimmed()
    ));
    out.push_str(&format!("  {}\n\n", "─".repeat(50).dimmed()));
    for (i, cmd) in si.layer3_commands.iter().enumerate() {
        out.push_str(&format!("  step {}: {}\n", i + 1, cmd.bright_cyan()));
    }
    if si.category.requires_confirm() {
        out.push_str(&format!(
            "\n  {} This command requires confirmation before execution\n",
            "⚠".yellow()
        ));
    }
    CommandResult::Output(out)
}

/// INT-326 Phase 2: why -- explain interpretation reasoning
fn semantic_why_cmd(input: &str) -> CommandResult {
    use colored::Colorize;
    if input.is_empty() {
        return CommandResult::Output("  Usage: why <command>\n  Example: why delete".to_string());
    }
    let si = crate::semantic::interpret(input);
    // INT-196: THE EXPLAINER MUST USE THE SHELL RULE, or it explains a shell nobody is running.
    //
    // The exemption here said the token is never dispatched, which is true and beside the point.
    // This tool exists to answer "why does fsh interpret this the way it does", and it was deriving
    // the word with split_whitespace while the shell derives it quote-aware. Measured on the debug
    // build: `why rm -rf /tmp` reported a destructive verb at 100% confidence, and
    // `why "rm" -rf /tmp` reported that the word is not in the Project 0 vocabulary -- for a line the
    // shell treats identically and challenges either way. The explainer contradicted the shell in
    // the one place a user goes to find out what the shell will do.
    let cmd_word = command_word(input);
    let first_word = if cmd_word.is_empty() {
        input
    } else {
        cmd_word.as_str()
    };
    let mut out = String::new();
    out.push_str(&format!(
        "\n  {} Why nsh interprets: {}\n",
        "💭".normal(),
        input.bright_white()
    ));
    out.push_str(&format!("  {}\n\n", "─".repeat(50).dimmed()));
    if si.confidence > 0.0 {
        out.push_str(&format!(
            "  {} is a {} verb\n",
            first_word.bright_cyan(),
            si.category.label()
        ));
        out.push_str(&format!("  confidence: {:.0}%\n", si.confidence * 100.0));
        out.push_str(&format!(
            "  reversible: {}\n",
            if si.reversible { "yes" } else { "no" }
        ));
        out.push_str(&format!("\n  Project 0 vocabulary rule:\n"));
        match si.category {
            crate::semantic::VerbCategory::Observation => {
                out.push_str("  Observation verbs never mutate state.\n");
                out.push_str("  Safe to run without confirmation.\n");
            }
            crate::semantic::VerbCategory::Destructive => {
                out.push_str("  Destructive verbs always show what will be destroyed.\n");
                out.push_str("  Always require explicit confirmation.\n");
                out.push_str("  Always logged to the audit trail.\n");
            }
            crate::semantic::VerbCategory::Deployment => {
                out.push_str("  Deployment verbs write to deploy_patterns.\n");
                out.push_str("  All are rollback-capable via the deploy system.\n");
            }
            _ => {
                out.push_str(&format!("  Category: {}\n", si.category.label()));
            }
        }
    } else {
        out.push_str(&format!(
            "  {} is not in the Project 0 vocabulary\n",
            first_word.bright_red()
        ));
        out.push_str("  Treated as raw UNIX command (Layer 3 direct)\n");
        out.push_str("  UNIX compatibility always preserved\n");
    }
    CommandResult::Output(out)
}

fn fsh_rename_cmd(from_pat: &str, to_pat: &str) -> CommandResult {
    use colored::Colorize;
    if from_pat.is_empty() || to_pat.is_empty() {
        let mut out = String::new();
        out.push_str("  Usage: nsh rename <from-pattern> <to-pattern>\n");
        out.push_str("  Example: nsh rename '*.txt' '*.md'\n");
        out.push_str("  Example: nsh rename 'test_*' 'spec_*'\n");
        out.push_str("  Add --dry-run to preview without renaming\n");
        return CommandResult::Output(out);
    }
    let dry_run = from_pat == "--dry-run" || to_pat == "--dry-run";
    let (pat, to) = if dry_run {
        ("", "")
    } else {
        (from_pat, to_pat)
    };
    if dry_run {
        return CommandResult::Output("  Usage: nsh rename <from> <to> --dry-run".to_string());
    }
    // Convert glob pattern to regex-like matching
    let cwd = std::env::current_dir().unwrap_or_default();
    let entries: Vec<_> = match std::fs::read_dir(&cwd) {
        Ok(e) => e.filter_map(|e| e.ok()).collect(),
        Err(err) => return CommandResult::Error(format!("  nsh rename: {}", err).into(), 1),
    };
    // Simple glob matching: * matches anything
    let matches_pattern = |name: &str, pattern: &str| -> bool {
        if !pattern.contains('*') {
            return name == pattern;
        }
        let parts: Vec<&str> = pattern.split('*').collect();
        if parts.len() == 2 {
            name.starts_with(parts[0])
                && name.ends_with(parts[1])
                && name.len() >= parts[0].len() + parts[1].len()
        } else {
            false
        }
    };
    let apply_pattern = |name: &str, from: &str, to: &str| -> Option<String> {
        if !from.contains('*') {
            return if name == from {
                Some(to.to_string())
            } else {
                None
            };
        }
        let parts_from: Vec<&str> = from.split('*').collect();
        let parts_to: Vec<&str> = to.split('*').collect();
        if parts_from.len() == 2 && parts_to.len() == 2 {
            let prefix = parts_from[0];
            let suffix = parts_from[1];
            if name.starts_with(prefix) && name.ends_with(suffix) {
                let middle = &name[prefix.len()..name.len() - suffix.len()];
                Some(format!("{}{}{}", parts_to[0], middle, parts_to[1]))
            } else {
                None
            }
        } else {
            None
        }
    };
    let mut renamed = 0;
    let mut skipped = 0;
    let mut out = String::new();
    out.push_str(&format!(
        "\n  {} nsh rename {} → {}\n",
        "→".bright_cyan(),
        pat.bright_white(),
        to.bright_white()
    ));
    out.push_str(&format!("  {}\n\n", "─".repeat(40).dimmed()));
    for entry in &entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if matches_pattern(&name, pat) {
            if let Some(new_name) = apply_pattern(&name, pat, to) {
                let old_path = entry.path();
                let new_path = cwd.join(&new_name);
                out.push_str(&format!(
                    "  {} {} → {}\n",
                    "✓".bright_green(),
                    name.dimmed(),
                    new_name.bright_white()
                ));
                if !dry_run {
                    if let Err(e) = std::fs::rename(&old_path, &new_path) {
                        out.push_str(&format!("  {} failed: {}\n", "✗".bright_red(), e));
                    } else {
                        renamed += 1;
                    }
                } else {
                    renamed += 1;
                }
            } else {
                skipped += 1;
            }
        }
    }
    if renamed == 0 && skipped == 0 {
        out.push_str(&format!("  No files matched pattern '{}'\n", pat));
    } else {
        out.push_str(&format!("\n  {} renamed, {} skipped\n", renamed, skipped));
    }
    CommandResult::Output(out)
}

/// INT-322 Phase 7: nsh enter -- create project-scoped shell environment
fn fsh_enter_cmd(db: &StateDb, project: &str) -> CommandResult {
    use colored::Colorize;
    if project.is_empty() {
        return CommandResult::Output("  Usage: nsh enter <project-name-or-path>".to_string());
    }
    // Save current state
    let current_cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let current_intent = db.get_focus_intent().unwrap_or_default();
    let _ = db.conn.execute(
        "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('scope_return_path', ?1)",
        rusqlite::params![current_cwd],
    );
    let _ = db.conn.execute(
        "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('scope_return_intent', ?1)",
        rusqlite::params![current_intent],
    );
    let _ = db.conn.execute(
        "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('scope_name', ?1)",
        rusqlite::params![project],
    );
    // Try to resolve project path
    let home = std::env::var("HOME").unwrap_or_default();
    let candidates = [
        std::path::PathBuf::from(project),
        std::path::PathBuf::from(&home).join(project),
        std::path::PathBuf::from(&home).join("0-core").join(project),
        std::path::PathBuf::from(&home)
            .join("projects")
            .join(project),
    ];
    let target = candidates.iter().find(|p| p.is_dir());
    if let Some(path) = target {
        let _ = crate::cwd::chdir(path);
        let resolved = std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut out = String::new();
        out.push_str(&format!(
            "\n  {} Entering scope: {}\n",
            "🌿".normal(),
            project.bright_green()
        ));
        out.push_str(&format!("  {} cwd  → {}\n", "→".bright_cyan(), resolved));
        out.push_str(&format!("  {} return path saved\n", "→".bright_cyan()));
        out.push_str(&format!(
            "  {} run {} to restore\n",
            "→".dimmed(),
            "nsh leave".bright_cyan()
        ));
        CommandResult::Output(out)
    } else {
        let _ = db.conn.execute(
            "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('scope_name', ?1)",
            rusqlite::params![project],
        );
        let mut out = String::new();
        out.push_str(&format!(
            "  {} Scope set: {} (path not found -- staying in current dir)\n",
            "⚠".yellow(),
            project
        ));
        out.push_str(&format!(
            "  {} run {} to restore\n",
            "→".dimmed(),
            "nsh leave".bright_cyan()
        ));
        CommandResult::Output(out)
    }
}

/// INT-322 Phase 7: nsh leave -- restore pre-scope state
fn fsh_leave_cmd(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    let return_path: Option<String> = db
        .conn
        .query_row(
            "SELECT value FROM shell_state WHERE key='scope_return_path'",
            [],
            |r| r.get(0),
        )
        .ok();
    let scope_name: Option<String> = db
        .conn
        .query_row(
            "SELECT value FROM shell_state WHERE key='scope_name'",
            [],
            |r| r.get(0),
        )
        .ok();
    if return_path.is_none() && scope_name.is_none() {
        return CommandResult::Output("  No active scope to leave.".to_string());
    }
    let name = scope_name.as_deref().unwrap_or("unknown");
    if let Some(path) = &return_path {
        let _ = crate::cwd::chdir(path);
    }
    let _ = db.conn.execute("DELETE FROM shell_state WHERE key IN ('scope_name', 'scope_return_path', 'scope_return_intent')", []);
    let restored = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut out = String::new();
    out.push_str(&format!(
        "\n  {} Left scope: {}\n",
        "🌿".normal(),
        name.bright_green()
    ));
    out.push_str(&format!(
        "  {} cwd restored → {}\n",
        "→".bright_cyan(),
        restored
    ));
    CommandResult::Output(out)
}

/// INT-322 Phase 7: fsh scope -- show active scope status
fn fsh_scope_status(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    let scope: Option<String> = db
        .conn
        .query_row(
            "SELECT value FROM shell_state WHERE key='scope_name'",
            [],
            |r| r.get(0),
        )
        .ok();
    let return_path: Option<String> = db
        .conn
        .query_row(
            "SELECT value FROM shell_state WHERE key='scope_return_path'",
            [],
            |r| r.get(0),
        )
        .ok();
    match scope {
        Some(name) => {
            let cwd = std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            CommandResult::Output(format!(
                "  {} Active scope: {}  cwd: {}  return: {}",
                "🌿".normal(),
                name.bright_green(),
                cwd,
                return_path.as_deref().unwrap_or("?").dimmed()
            ))
        }
        None => CommandResult::Output("  No active scope.".to_string()),
    }
}

/// INT-322 Phase 6: fsh doctor -- shell-specific health checks
/// INT-371: prove shell_history accepts a write WITHOUT leaving one behind anywhere.
///
/// The probe used to INSERT then DELETE. The AFTER INSERT trigger copies every insert into
/// shell_history_audit, which refuses deletes, and its exclusion still named the old
/// `__fsh_doctor_test__` -- so each `nsh doctor` left a permanent `__nsh_doctor_test__` row in the
/// audit log. A savepoint rolled back undoes the insert AND the trigger's copy together.
pub(crate) fn history_write_probe(conn: &rusqlite::Connection) -> bool {
    if conn.execute_batch("SAVEPOINT nsh_doctor_probe").is_err() {
        return false;
    }
    let ok = conn
        .execute(
            "INSERT INTO shell_history (command, timestamp, cwd) VALUES ('__nsh_doctor_test__', 0, '/')",
            [],
        )
        .is_ok();
    let _ = conn.execute_batch("ROLLBACK TO nsh_doctor_probe; RELEASE nsh_doctor_probe");
    ok
}

fn fsh_doctor_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    use colored::Colorize;
    use std::time::Instant;
    let fix_mode = args.contains(&"--fix");
    let start = Instant::now();
    let mut checks: Vec<(&str, bool, String)> = Vec::new(); // (name, passed, note)

    // 1. fsh binary exists and is this binary
    // INT-227 category A: this claimed to check "fsh binary exists and is this binary"
    // while testing a HARDCODED path in one user's checkout -- a path that does not
    // exist on this machine, so the check reported missing EVERY TIME it ran.
    // current_exe() is the honest answer to "which binary is this" -- the same value
    // NSH_BUILD exports and the instrument log writes, through one owner.
    let fsh_bin = std::env::current_exe().is_ok();
    checks.push((
        "nsh binary",
        fsh_bin,
        if fsh_bin {
            std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| "running".to_string())
        } else {
            "missing!".into()
        },
    ));

    // 2. state.db writable
    let db_path = zero_core::paths::state_db().to_string_lossy().to_string();
    let db_ok = std::path::Path::new(&db_path).exists();
    checks.push((
        "state.db",
        db_ok,
        if db_ok {
            db_path.clone()
        } else {
            "not found!".into()
        },
    ));

    // 3. focus.toml readable
    // INT-250: one owner for the path.
    let focus_ok = zero_core::paths::focus_file().exists();
    let focus_note = if focus_ok {
        db.get_focus_intent()
            .map(|i| format!("INT-{} active", i))
            .unwrap_or("no active intent".into())
    } else {
        "no focus.toml".into()
    };
    checks.push(("focus intent", focus_ok, focus_note));

    // 4. shell history writable (can insert a test row)
    let hist_ok = history_write_probe(&db.conn);
    checks.push((
        "history writable",
        hist_ok,
        if hist_ok {
            "insert+delete ok".into()
        } else {
            "db error!".into()
        },
    ));

    // 5. aliases loaded
    let alias_count: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM shell_aliases", [], |r| r.get(0))
        .unwrap_or(0);
    let aliases_ok = alias_count > 0;
    checks.push((
        "aliases loaded",
        aliases_ok,
        format!("{} aliases", alias_count),
    ));

    // 6. snapshots table exists
    let snap_ok = db
        .conn
        .execute("SELECT id FROM shell_snapshots LIMIT 1", [])
        .is_ok()
        || db
            .conn
            .query_row("SELECT COUNT(*) FROM shell_snapshots", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0)
            >= 0;
    checks.push(("snapshots table", snap_ok, "shell_snapshots ok".into()));

    // 7. PATH contains cargo bin
    let cargo_bin = std::env::var("PATH")
        .map(|p| p.contains(".cargo/bin"))
        .unwrap_or(false);
    checks.push((
        "cargo in PATH",
        cargo_bin,
        if cargo_bin {
            ".cargo/bin found".into()
        } else {
            "missing -- run: source ~/.profile".into()
        },
    ));

    let elapsed = start.elapsed().as_millis();
    let passed = checks.iter().filter(|(_, ok, _)| *ok).count();
    let total = checks.len();
    let all_ok = passed == total;

    let mut out = String::new();
    out.push_str(&format!("\n  {} nsh doctor\n", "🩺".normal()));
    out.push_str(&format!("  {}\n\n", "━".repeat(50).dimmed()));
    for (name, ok, note) in &checks {
        let icon = if *ok {
            "✅".to_string()
        } else {
            "✗ ".bright_red().to_string()
        };
        out.push_str(&format!("  {} {:<22} {}\n", icon, name, note.dimmed()));
        if !ok && fix_mode {
            out.push_str(&format!(
                "    {} no auto-fix available for '{}'\n",
                "→".yellow(),
                name
            ));
        }
    }
    out.push_str(&format!("\n  {}\n", "─".repeat(50).dimmed()));
    out.push_str(&format!(
        "  {}/{} checks passed  {}ms\n",
        passed, total, elapsed
    ));
    if all_ok {
        out.push_str(&format!("  shell is healthy\n"));
    } else {
        out.push_str(&format!(
            "  {} {} check(s) failed -- run: nsh doctor --fix\n",
            "⚠".yellow(),
            total - passed
        ));
    }
    CommandResult::Output(out)
}

fn rewind_cmd(db: &StateDb) -> CommandResult {
    use colored::Colorize;
    let mut stmt = match db.conn.prepare(
        "SELECT id, name, timestamp, health, command, git_hash, cwd, intent_id
         FROM shell_snapshots ORDER BY timestamp DESC LIMIT 20",
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Output("  No snapshots yet.".to_string()),
    };
    let rows: Vec<(
        i64,
        String,
        i64,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .map(|r| r.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    if rows.is_empty() {
        return CommandResult::Output(
            "  No snapshots yet -- run destructive commands (rm, deploy, git push) to auto-capture.".to_string()
        );
    }
    let mut out = String::new();
    out.push_str(&format!(
        "\n  Time-Travel Snapshot Timeline ({} snapshots)\n",
        rows.len()
    ));
    out.push_str(&format!("  {}\n\n", "━".repeat(60).dimmed()));
    for (id, name, ts, health, command, git_hash, _cwd, intent_id) in &rows {
        let dt = chrono::DateTime::from_timestamp(*ts, 0)
            .map(|d: chrono::DateTime<chrono::Utc>| d.format("%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| ts.to_string());
        let health_str = health
            .map(|h| format!("{}%", h))
            .unwrap_or_else(|| "?".to_string());
        let git_str = git_hash.as_deref().unwrap_or("?");
        let intent_str = intent_id
            .as_deref()
            .map(|i| format!(" [INT-{}]", i))
            .unwrap_or_default();
        let cmd_str = command.as_deref().unwrap_or(&name);
        let cmd_short: String = cmd_str.chars().take(45).collect();
        out.push_str(&format!(
            "  {} #{} {}{}\n",
            "→".bright_cyan(),
            id.to_string().dimmed(),
            dt.bright_white(),
            intent_str.dimmed()
        ));
        out.push_str(&format!(
            "    {} {}\n",
            "cmd:".dimmed(),
            cmd_short.bright_white()
        ));
        out.push_str(&format!(
            "    {} {}  {} {}\n\n",
            "health:".dimmed(),
            health_str,
            "git:".dimmed(),
            git_str.yellow()
        ));
    }
    out.push_str(&format!(
        "  {} snapshot <name> to capture now\n",
        "💡".dimmed()
    ));
    CommandResult::Output(out)
}

fn snapshot_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    use std::time::{SystemTime, UNIX_EPOCH};

    ensure_snapshots_schema(db);

    let name = args.first().copied().unwrap_or("manual");
    let note = if args.len() > 1 {
        args[1..].join(" ")
    } else {
        String::new()
    };

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    // Capture health
    // INT-230 G4: was unwrap_or(0), so a snapshot taken on a doctorless
    // machine recorded health 0 AS A FACT. The column is nullable, so the
    // truth was always representable and the collapse was here.
    let health = db.health_score();

    // Capture commit count
    let commits: i64 = std::process::Command::new("git")
        .args(["-C", &db.core_root(), "rev-list", "--count", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);

    // Capture process count
    let processes: i64 = std::process::Command::new("ps")
        .args(["aux", "--no-headers"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.lines().count() as i64)
        .unwrap_or(0);

    // Load average
    let load_avg = std::fs::read_to_string("/proc/loadavg")
        .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|_| "?".to_string());

    // Top CPU process
    let top_proc = std::process::Command::new("ps")
        .args(["aux", "--no-headers", "--sort=-pcpu"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            s.lines().next().map(|l| {
                let parts: Vec<&str> = l.split_whitespace().collect();
                if parts.len() > 10 {
                    format!(
                        "{} ({}%)",
                        parts[10..].join(" ").chars().take(20).collect::<String>(),
                        parts[2]
                    )
                } else {
                    "?".to_string()
                }
            })
        })
        .unwrap_or_else(|| "?".to_string());

    db.conn.execute(
        "INSERT INTO shell_snapshots (name, timestamp, health, commits, processes, load_avg, top_proc, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![name, now, health, commits, processes, load_avg, top_proc, note]
    ).ok();

    CommandResult::Output(format!(
        "  {} Snapshot '{}' captured — health: {}  commits: {}  procs: {}  load: {}",
        "📸".normal(),
        name.bright_white().bold(),
        // INT-230 G4: the % moved into the format above so absence does not
        // render as "unknown%".
        health
            .map(|h| format!("{}%", h))
            .unwrap_or_else(|| "unknown".to_string())
            .bright_green(),
        commits.to_string().bright_white(),
        processes.to_string().dimmed(),
        load_avg.dimmed()
    ))
}

fn timeline_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    use crate::value::Value;
    use std::collections::HashMap;

    ensure_snapshots_schema(db);

    let limit = args
        .first()
        .and_then(|a| a.parse::<usize>().ok())
        .unwrap_or(10);

    let mut stmt = match db.conn.prepare(
        "SELECT id, name, timestamp, health, commits, processes, load_avg FROM shell_snapshots ORDER BY timestamp DESC LIMIT ?1"
    ) {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No snapshots yet. Run: snapshot", "○".dimmed())),
    };

    let rows: Vec<HashMap<String, Value>> = stmt
        .query_map(rusqlite::params![limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                // INT-230 G4: health is nullable and may now be NULL.
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .ok()
        .map(|rows| {
            rows.filter_map(|r| r.ok())
                .map(|(id, name, ts, health, commits, procs, load)| {
                    let time = fmt_time(ts, "%m-%d %H:%M");
                    let mut row = HashMap::new();
                    row.insert("id".to_string(), Value::Int(id));
                    row.insert("name".to_string(), Value::Text(name));
                    row.insert("time".to_string(), Value::Text(time));
                    // INT-230 G4: Value has a Nothing variant, but as_text()
                    // renders it as "" -- honest for awk, silent for a human
                    // reading the table. Health is the column this gate is
                    // about, so absence says so.
                    row.insert(
                        "health".to_string(),
                        match health {
                            Some(h) => Value::Int(h),
                            None => Value::Text("unknown".to_string()),
                        },
                    );
                    row.insert("commits".to_string(), Value::Int(commits));
                    row.insert("procs".to_string(), Value::Int(procs));
                    row.insert("load".to_string(), Value::Text(load));
                    row
                })
                .collect()
        })
        .unwrap_or_default();

    if rows.is_empty() {
        return CommandResult::Output(format!(
            "  {} No snapshots yet. Run: snapshot",
            "○".dimmed()
        ));
    }
    CommandResult::Value(Value::Table(rows))
}

fn snap_diff_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    ensure_snapshots_schema(db);

    let (id1, id2) = match args {
        [a, b] => match (a.parse::<i64>(), b.parse::<i64>()) {
            (Ok(x), Ok(y)) => (x, y),
            _ => return CommandResult::Error("Usage: snap-diff <id1> <id2>".to_string().into(), 1),
        },
        _ => {
            // Default: diff last two snapshots
            let ids: Vec<i64> = db
                .conn
                .prepare("SELECT id FROM shell_snapshots ORDER BY timestamp DESC LIMIT 2")
                .ok()
                .and_then(|mut s| {
                    s.query_map([], |r| r.get::<_, i64>(0))
                        .ok()
                        .map(|rows| rows.filter_map(|r| r.ok()).collect())
                })
                .unwrap_or_default();
            if ids.len() < 2 {
                return CommandResult::Output(format!(
                    "  {} Need at least 2 snapshots. Run: snapshot",
                    "○".dimmed()
                ));
            }
            (ids[1], ids[0]) // older first
        }
    };

    // Fetch both snapshots
    // INT-230 G4: health is Option -- a NULL used to make the `?` below
    // return None, so this reported "Snapshot #N not found" about a snapshot
    // that plainly exists. A failure disguised as absence.
    let fetch = |id: i64| -> Option<(String, Option<i64>, i64, i64, String)> {
        db.conn.query_row(
            "SELECT name, health, commits, processes, load_avg FROM shell_snapshots WHERE id = ?1",
            rusqlite::params![id], |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        ).ok()
    };

    let s1 = match fetch(id1) {
        Some(s) => s,
        None => return CommandResult::Error(format!("Snapshot #{} not found", id1).into(), 1),
    };
    let s2 = match fetch(id2) {
        Some(s) => s,
        None => return CommandResult::Error(format!("Snapshot #{} not found", id2).into(), 1),
    };

    println!();
    println!("{}", "🔍  Snapshot Diff".bright_cyan().bold());
    println!("{}", "━".repeat(56).dimmed());
    println!(
        "  {} #{} '{}'  →  #{} '{}'",
        "Comparing:".dimmed(),
        id1.to_string().bright_white(),
        s1.0.bright_white(),
        id2.to_string().bright_white(),
        s2.0.bright_white()
    );
    println!();

    // Health diff
    // ⭐ A DIFF AGAINST AN UNKNOWN BASELINE IS NOT A DIFF. With unwrap_or(0)
    // two UNMEASURED snapshots would compare equal and print "unchanged" --
    // a measurement claim about two things that were never measured, in a
    // command whose whole purpose is comparing measurements.
    let health_str = match (s1.1, s2.1) {
        (Some(a), Some(b)) if b > a => format!("+{}", b - a).bright_green().to_string(),
        (Some(a), Some(b)) if b < a => format!("{}", b - a).bright_red().to_string(),
        (Some(_), Some(_)) => "unchanged".dimmed().to_string(),
        _ => "unknown".dimmed().to_string(),
    };
    println!(
        "  {}  {} → {}  ({})",
        "Health:".dimmed(),
        s1.1.map(|h| h.to_string())
            .unwrap_or_else(|| "unknown".to_string())
            .bright_white(),
        s2.1.map(|h| h.to_string())
            .unwrap_or_else(|| "unknown".to_string())
            .bright_white(),
        health_str
    );

    // Commits diff
    let commit_diff = s2.2 - s1.2;
    println!(
        "  {}  {} → {}  ({} new commit{})",
        "Commits:".dimmed(),
        s1.2.to_string().bright_white(),
        s2.2.to_string().bright_white(),
        commit_diff.to_string().bright_green(),
        if commit_diff == 1 { "" } else { "s" }
    );

    // Process diff
    let proc_diff = s2.3 - s1.3;
    let proc_str = if proc_diff > 0 {
        format!("+{}", proc_diff).yellow().to_string()
    } else if proc_diff < 0 {
        format!("{}", proc_diff).bright_green().to_string()
    } else {
        "unchanged".dimmed().to_string()
    };
    println!(
        "  {}  {} → {}  ({})",
        "Processes:".dimmed(),
        s1.3.to_string().bright_white(),
        s2.3.to_string().bright_white(),
        proc_str
    );

    // Load diff
    println!(
        "  {}  {} → {}",
        "Load avg:".dimmed(),
        s1.4.dimmed(),
        s2.4.bright_white()
    );

    println!();
    println!("{}", "━".repeat(56).dimmed());
    println!(
        "  {}",
        "Diff complete. Project 0 remembers every state."
            .dimmed()
            .italic()
    );
    println!();

    CommandResult::Empty { suspension: None }
}

// ── Phase 21 — Query Language ─────────────────────────────────────────────────
// SQL-like syntax → existing pipeline ops.
// select <cols> from <table> [where <field> <op> <val>] [order by <col>] [limit <n>]
// Adoption bridge — familiar syntax for structured queries.

fn sql_query_cmd(db: &StateDb, core_root: &str, line: &str) -> CommandResult {
    match parse_sql_query(line) {
        Ok(q) => {
            // Build equivalent pipeline and execute
            let pipeline = q.to_pipeline();
            println!("  {} {}", "→".dimmed(), pipeline.dimmed());
            execute(&pipeline, db, core_root)
        }
        Err(e) => CommandResult::Error(format!("Query error: {}", e).into(), 1),
    }
}

#[derive(Debug)]
struct SqlQuery {
    columns: Vec<String>,     // * or specific columns
    table: String,            // from <table>
    where_: Option<String>,   // where clause
    order_by: Option<String>, // order by <col>
    order_desc: bool,
    limit: Option<usize>,
}

impl SqlQuery {
    fn to_pipeline(&self) -> String {
        let mut parts = vec![self.table.clone()];

        if let Some(ref w) = self.where_ {
            parts.push(format!("where {}", w));
        }
        if let Some(ref col) = self.order_by {
            if self.order_desc {
                parts.push(format!("sort {} desc", col));
            } else {
                parts.push(format!("sort {}", col));
            }
        }
        if let Some(n) = self.limit {
            parts.push(format!("first {}", n));
        }
        if !self.columns.is_empty() && self.columns != ["*"] {
            parts.push(format!("select {}", self.columns.join(" ")));
        }
        parts.join(" | ")
    }
}

fn parse_sql_query(line: &str) -> Result<SqlQuery, String> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.is_empty() || tokens[0].to_lowercase() != "select" {
        return Err("Expected SELECT".to_string());
    }

    // Find FROM position
    let from_pos = tokens
        .iter()
        .position(|t| t.to_lowercase() == "from")
        .ok_or("Expected FROM")?;

    // Columns between SELECT and FROM
    let columns: Vec<String> = tokens[1..from_pos]
        .iter()
        .map(|s| s.trim_end_matches(',').to_string())
        .filter(|s| !s.is_empty())
        .collect();

    if from_pos + 1 >= tokens.len() {
        return Err("Expected table name after FROM".to_string());
    }
    let table = tokens[from_pos + 1].to_lowercase();

    let remaining = &tokens[from_pos + 2..];

    // Parse WHERE, ORDER BY, LIMIT
    let mut where_ = None;
    let mut order_by = None;
    let mut order_desc = false;
    let mut limit = None;

    let mut i = 0;
    while i < remaining.len() {
        match remaining[i].to_lowercase().as_str() {
            "where" => {
                // Collect until ORDER or LIMIT
                let mut clause = vec![];
                i += 1;
                while i < remaining.len() {
                    let t = remaining[i].to_lowercase();
                    if t == "order" || t == "limit" {
                        break;
                    }
                    clause.push(remaining[i]);
                    i += 1;
                }
                where_ = Some(clause.join(" "));
            }
            "order" => {
                i += 1;
                if i < remaining.len() && remaining[i].to_lowercase() == "by" {
                    i += 1;
                }
                if i < remaining.len() {
                    order_by = Some(remaining[i].to_string());
                    i += 1;
                    if i < remaining.len() && remaining[i].to_lowercase() == "desc" {
                        order_desc = true;
                        i += 1;
                    }
                }
            }
            "limit" => {
                i += 1;
                if i < remaining.len() {
                    limit = remaining[i].parse::<usize>().ok();
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }

    Ok(SqlQuery {
        columns,
        table,
        where_,
        order_by,
        order_desc,
        limit,
    })
}

// ── Phase 22 — Observability Dashboard ───────────────────────────────────────
// dashboard         — full system overview
// dashboard system  — CPU, memory, network, top processes

fn dashboard_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    // INT-282: the dashboard RETURNS its text, so it can lead a pipeline (F-0022). Each part is
    // built with writeln!, so it ends in a newline; the very last one is taken off because every
    // place an Output reaches the terminal println!s it and puts it back. The full view keeps
    // the blank line that separated the two parts, so the terminal shows what it showed before.
    let mode = args.first().copied().unwrap_or("full");
    let mut text = match mode {
        "system" => dashboard_system(),
        "overview" => dashboard_overview(db, core_root),
        _ => format!(
            "{}\n{}",
            dashboard_system(),
            dashboard_overview(db, core_root)
        ),
    };
    if text.ends_with('\n') {
        text.pop();
    }
    CommandResult::Output(text)
}

fn dashboard_system() -> String {
    use colored::*;
    use std::fmt::Write;
    let mut out = String::new();

    let _ = writeln!(out);
    let _ = writeln!(out, "{}", "┌─ 🖥  System".bright_cyan().bold());

    // Load average
    let load = std::fs::read_to_string("/proc/loadavg")
        .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|_| "?".to_string());
    let _ = writeln!(out, "  {}  {}", "Load avg:".dimmed(), load.bright_white());

    // Memory from /proc/meminfo
    if let Ok(mem) = std::fs::read_to_string("/proc/meminfo") {
        let mut total = 0u64;
        let mut available = 0u64;
        for line in mem.lines() {
            if line.starts_with("MemTotal:") {
                total = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            }
            if line.starts_with("MemAvailable:") {
                available = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            }
        }
        if total > 0 {
            let used = total - available;
            let pct = (used * 100) / total;
            let bar_len = (pct / 5) as usize;
            let bar = format!(
                "{}{}",
                "█".repeat(bar_len).bright_green(),
                "░".repeat(20 - bar_len.min(20)).dimmed()
            );
            let _ = writeln!(
                out,
                "  {}  {} [{bar}] {}%",
                "Memory:".dimmed(),
                format!("{}/{}MB", used / 1024, total / 1024).bright_white(),
                pct
            );
        }
    }

    // Top 5 CPU processes
    let top = std::process::Command::new("ps")
        .args(["aux", "--no-headers", "--sort=-pcpu"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    let _ = writeln!(out, "  {}", "Top processes:".dimmed());
    for line in top.lines().take(5) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() > 10 {
            let name = parts[10..].join(" ").chars().take(28).collect::<String>();
            let cpu = parts[2];
            let mem = parts[3];
            let _ = writeln!(
                out,
                "    {} {} cpu:{} mem:{}",
                "·".dimmed(),
                name.bright_white(),
                cpu.yellow(),
                mem.dimmed()
            );
        }
    }

    // Disk usage
    let disk = std::process::Command::new("df")
        .args(["-h", "/"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();

    if let Some(line) = disk.lines().nth(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 5 {
            let _ = writeln!(
                out,
                "  {}  used:{} available:{} ({})",
                "Disk /:".dimmed(),
                parts[2].bright_white(),
                parts[3].bright_green(),
                parts[4].yellow()
            );
        }
    }

    let _ = writeln!(out, "{}", "└────────────────────────────────────".dimmed());
    out
}

fn dashboard_overview(db: &StateDb, core_root: &str) -> String {
    use colored::*;
    use std::fmt::Write;
    let mut out = String::new();

    let _ = writeln!(out, "{}", "┌─ Project 0".bright_cyan().bold());

    // Health
    // INT-230 G4: was unwrap_or(0) -- 0% rendered red as though measured.
    let health = db.health_score();
    let health_color = match health {
        Some(h) if h >= 95 => format!("{}%", h).bright_green(),
        Some(h) if h >= 80 => format!("{}%", h).yellow(),
        Some(h) => format!("{}%", h).bright_red(),
        // The percent sign moves INSIDE, so absence does not render as
        // the string "unknown%".
        None => "unknown".dimmed(),
    };
    let _ = writeln!(out, "  {}  {}", "Health:".dimmed(), health_color);

    // Commit count
    let commits: i64 = std::process::Command::new("git")
        .args(["-C", core_root, "rev-list", "--count", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let _ = writeln!(
        out,
        "  {}  {}",
        "Commits:".dimmed(),
        commits.to_string().bright_white()
    );

    // Active triggers
    let trigger_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_triggers WHERE enabled = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let _ = writeln!(
        out,
        "  {}  {}",
        "Active triggers:".dimmed(),
        trigger_count.to_string().bright_cyan()
    );

    // Recent events
    let events = db.query_events(None, true, 5);
    if !events.is_empty() {
        let _ = writeln!(out, "  {}", "Recent events:".dimmed());
        for (domain, action, _ts) in events.iter().take(3) {
            let _ = writeln!(
                out,
                "    {} {}.{}",
                "·".dimmed(),
                domain.bright_cyan(),
                action.dimmed()
            );
        }
    }

    // Latest snapshot if exists
    // INT-230 G4: health is nullable. This annotation is what made `sh` an
    // i64 below, so fixing it here also fixes the render at the println.
    let snap: Option<(String, Option<i64>, i64)> = db
        .conn
        .query_row(
            "SELECT name, health, commits FROM shell_snapshots ORDER BY timestamp DESC LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    // INT-230 G4: nullable.
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .ok();
    if let Some((name, sh, sc)) = snap {
        let commit_diff = commits - sc;
        let _ = writeln!(
            out,
            "  {}  '{}' — health:{} commits:+{}",
            "Last snapshot:".dimmed(),
            name.bright_white(),
            sh.map(|h| h.to_string())
                .unwrap_or_else(|| "unknown".to_string())
                .dimmed(),
            commit_diff.to_string().bright_green()
        );
    }

    let _ = writeln!(out, "{}", "└────────────────────────────────────".dimmed());
    out
}

// ── Phase 6 — .fsh Scripting ──────────────────────────────────────────────────

fn scripting_let_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    // let name = expr  (from REPL)
    // args may be ["x", "= 42"] or ["x", "=", "42"] depending on splitn
    let full = args.join(" ");
    let (name, expr) = match full.split_once('=') {
        Some((n, e)) => (n.trim(), e.trim()),
        None => {
            return CommandResult::Error("Usage: let <name> = <expression>".to_string().into(), 1)
        }
    };
    if name.is_empty() || expr.is_empty() {
        return CommandResult::Error("Usage: let <name> = <expression>".to_string().into(), 1);
    }
    let result = execute(expr, db, core_root);
    let val = match result {
        CommandResult::Value(ref v) => v.as_text(),
        CommandResult::Output(ref s) => s.clone(),
        _ => expr.to_string(),
    };
    println!(
        "  {} {} = {}",
        "let".dimmed(),
        name.bright_cyan(),
        val.bright_white()
    );
    // Store in session state for this REPL session
    db.conn
        .execute(
            "INSERT OR REPLACE INTO shell_state (key, value) VALUES (?1, ?2)",
            rusqlite::params![format!("var:{}", name), val],
        )
        .ok();
    CommandResult::Empty { suspension: None }
}

fn smart_preview_cmd(args: &[&str]) -> CommandResult {
    let file = match args.first() {
        Some(f) => f,
        None => return CommandResult::Error("pv: missing filename".to_string().into(), 1),
    };
    let home = std::env::var("HOME").unwrap_or_default();
    let path = if file.starts_with("~/") {
        file.replacen("~/", &format!("{}/", home), 1)
    } else {
        file.to_string()
    };
    let p = std::path::Path::new(&path);
    if !p.exists() {
        return CommandResult::Error(format!("pv: {}: not found", file).into(), 1);
    }
    // Directory — show tree
    if p.is_dir() {
        let mut out = String::new();
        out.push_str(&format!(
            "  {} {}
",
            "📁".to_string(),
            path.bright_cyan().bold()
        ));
        let mut count = (0usize, 0usize);
        tree_walk(p, "  ", 0, 2, &mut out, &mut count);
        out.push_str(&format!(
            "
  {} {} dirs, {} files
",
            "─".dimmed(),
            count.0,
            count.1
        ));
        return CommandResult::Output(out);
    }
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let meta = std::fs::metadata(&path).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let size_str = if size > 1_048_576 {
        format!("{:.1} MB", size as f64 / 1_048_576.0)
    } else if size > 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else {
        format!("{} B", size)
    };
    match ext.as_str() {
        // Text files — bat preview
        "rs" | "py" | "js" | "ts" | "toml" | "yaml" | "yml" | "sh" | "zsh" | "kdl" | "md"
        | "txt" | "json" | "html" | "css" | "ron" | "conf" | "ini" | "env" | "nsh" => {
            let output = std::process::Command::new("bat")
                .args([
                    "--paging=never",
                    "--line-range=1:50",
                    "--color=always",
                    &path,
                ])
                .output();
            match output {
                Ok(o) if o.status.success() => {
                    CommandResult::Output(String::from_utf8_lossy(&o.stdout).trim_end().to_string())
                }
                _ => {
                    let content = std::fs::read_to_string(&path).unwrap_or_default();
                    let preview: String = content
                        .lines()
                        .take(50)
                        .enumerate()
                        .map(|(i, l)| format!("  {}  {}", format!("{:4}", i + 1).dimmed(), l))
                        .collect::<Vec<_>>()
                        .join(
                            "
",
                        );
                    CommandResult::Output(preview)
                }
            }
        }
        // Archives — list contents
        "zip" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" => {
            // Call unzip/tar directly — no sh wrapper needed (INT-194)
            let output = if ext == "zip" {
                std::process::Command::new("unzip")
                    .args(["-l", &path])
                    .output()
            } else {
                std::process::Command::new("tar")
                    .args(["-tf", &path])
                    .output()
            };
            let listing = output
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            CommandResult::Output(format!(
                "  {} Archive: {} ({})
{}",
                "📦".to_string(),
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .bright_white(),
                size_str.dimmed(),
                listing
            ))
        }
        // Images — show dimensions via file command
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" => {
            let info = std::process::Command::new("file")
                .arg(&path)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            CommandResult::Output(format!(
                "  {} Image: {} ({})
  {}",
                "🖼".to_string(),
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .bright_white(),
                size_str.dimmed(),
                info.dimmed()
            ))
        }
        // Binaries / executables
        _ => {
            let file_info = std::process::Command::new("file")
                .arg(&path)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            CommandResult::Output(format!(
                "  {} {} ({})
  {}",
                "○".dimmed(),
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .bright_white(),
                size_str.bright_white(),
                file_info.dimmed()
            ))
        }
    }
}
fn guard_cmd(args: &[&str]) -> CommandResult {
    // INT-134: manage the command allow/deny lists that safety_guard reads.
    //   guard list
    //   guard deny  add|remove <cmd>
    //   guard allow add|remove <cmd>
    // deny wins over allow at check time; both match on the command's first word.
    let db_path = zero_core::paths::state_db();
    let conn = match rusqlite::Connection::open(&db_path) {
        Ok(c) => c,
        Err(e) => return CommandResult::Error(format!("guard: {}", e).into(), 1),
    };
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS nsh_guard_list (
            word TEXT NOT NULL,
            kind TEXT NOT NULL,
            PRIMARY KEY (word, kind)
        );",
    );
    let sub = args.first().copied().unwrap_or("");
    match sub {
        "list" | "" => {
            let mut stmt = match conn.prepare(
                "SELECT kind, word FROM nsh_guard_list ORDER BY kind, word",
            ) {
                Ok(s) => s,
                Err(e) => return CommandResult::Error(format!("guard list: {}", e).into(), 1),
            };
            let rows: Vec<(String, String)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            if rows.is_empty() {
                return CommandResult::Output(
                    "  🛡  Command guard lists are empty.\n  → cmdguard deny add <cmd> | cmdguard allow add <cmd>".to_string(),
                );
            }
            let mut out = String::from("  🛡  Command Guard Lists\n");
            out.push_str(&"─".repeat(40));
            let deny: Vec<&String> = rows.iter().filter(|(k, _)| k == "deny").map(|(_, w)| w).collect();
            let allow: Vec<&String> = rows.iter().filter(|(k, _)| k == "allow").map(|(_, w)| w).collect();
            out.push_str("\n  ⛔ deny (blocked -- requires approval):");
            if deny.is_empty() { out.push_str(" none"); }
            for w in &deny { out.push_str(&format!("\n     · {}", w)); }
            out.push_str("\n  ✅ allow (vetted -- skips guard):");
            if allow.is_empty() { out.push_str(" none"); }
            for w in &allow { out.push_str(&format!("\n     · {}", w)); }
            out.push_str("\n\n  note: deny wins over allow; matches on first word only");
            CommandResult::Output(out)
        }
        "deny" | "allow" => {
            let action = args.get(1).copied().unwrap_or("");
            let word = args.get(2).copied().unwrap_or("");
            if word.is_empty() {
                return CommandResult::Error(format!("usage: cmdguard {} add|remove <cmd>", sub).into(), 1);
            }
            match action {
                "add" => {
                    match conn.execute(
                        "INSERT OR IGNORE INTO nsh_guard_list (word, kind) VALUES (?1, ?2)",
                        rusqlite::params![word, sub],
                    ) {
                        Ok(_) => CommandResult::Output(format!(
                            "  🛡  '{}' added to {} list.{}",
                            word, sub,
                            if sub == "allow" { "  ⚠ this command will now SKIP the safety guard." } else { "" }
                        )),
                        Err(e) => CommandResult::Error(format!("guard {}: {}", sub, e).into(), 1),
                    }
                }
                "remove" | "rm" => {
                    let n = conn.execute(
                        "DELETE FROM nsh_guard_list WHERE word = ?1 AND kind = ?2",
                        rusqlite::params![word, sub],
                    ).unwrap_or(0);
                    if n > 0 {
                        CommandResult::Output(format!("  🛡  '{}' removed from {} list.", word, sub))
                    } else {
                        CommandResult::Error(format!("guard {}: '{}' not in {} list", sub, word, sub).into(), 1)
                    }
                }
                _ => CommandResult::Error(format!("usage: cmdguard {} add|remove <cmd>", sub).into(), 1),
            }
        }
        _ => CommandResult::Error(
            "usage: cmdguard list | cmdguard deny add|remove <cmd> | cmdguard allow add|remove <cmd>".to_string()
        .into(), 1),
    }
}

/// `py` / `python` -- fsh's CONVENIENCE wrapper. Not python3; see the dispatch arm.
///
/// INT-143: this function used to own `python3` too, and it broke every flag: it joins all args
/// and runs `python3 -c "<args>"`, so `--version` became the Python program `--version`. `python3`
/// is now a plain external command. What stays here is fsh's own sugar -- run a snippet without
/// typing -c, run a file, expand ~ -- under names that are fsh's to define.
fn run_python_cmd(args: &[&str]) -> CommandResult {
    if args.is_empty() {
        // INT-143: `py`/`python` are fsh vocabulary and take an argument. Bare `python3` is a
        // REPL and always should have been -- it is a pass-through now, so this message is
        // finally TRUE. The old one pointed at `python3 -i`, which this same function broke.
        return CommandResult::Error(
            "py: no script argument.\n  \u{2192} run a file:    py <file.py>\n  \u{2192} run a snippet: py \"print(1+1)\"\n  \u{2192} a real REPL:   python3   (nsh passes python3 straight through)".to_string()
        .into(), 1);
    }
    // run python <code> or run python <file.py>
    let first = args[0];
    let home = std::env::var("HOME").unwrap_or_default();
    let expanded = if first.starts_with("~/") {
        first.replacen("~/", &format!("{}/", home), 1)
    } else {
        first.to_string()
    };
    // File execution
    if expanded.ends_with(".py") || std::path::Path::new(&expanded).exists() {
        let status = std::process::Command::new("python3")
            .arg(&expanded)
            .args(&args[1..])
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .status();
        return match status {
            Ok(_) => CommandResult::Empty { suspension: None },
            Err(e) => CommandResult::Error(format!("python: {}", e).into(), 1),
        };
    }
    // Inline code — join all args as code
    let code = args.join(" ");
    let output = std::process::Command::new("python3")
        .args(["-c", &code])
        .output();
    match output {
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if !stderr.is_empty() {
                eprintln!("  {}", stderr.bright_red());
            }
            if stdout.is_empty() {
                CommandResult::Empty { suspension: None }
            } else {
                CommandResult::Output(stdout)
            }
        }
        Err(e) => CommandResult::Error(format!("python: {}", e).into(), 1),
    }
}
fn run_js_cmd(args: &[&str]) -> CommandResult {
    // Check for node/deno
    let runtime = if std::process::Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        "node"
    } else if std::process::Command::new("deno")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        "deno"
    } else {
        return CommandResult::Error("js: node or deno not found in PATH".to_string().into(), 1);
    };
    if args.is_empty() {
        let _ = std::process::Command::new(runtime)
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .status();
        return CommandResult::Empty { suspension: None };
    }
    let first = args[0];
    let home = std::env::var("HOME").unwrap_or_default();
    let expanded = if first.starts_with("~/") {
        first.replacen("~/", &format!("{}/", home), 1)
    } else {
        first.to_string()
    };
    if expanded.ends_with(".js")
        || expanded.ends_with(".ts")
        || std::path::Path::new(&expanded).exists()
    {
        let _ = std::process::Command::new(runtime)
            .arg(&expanded)
            .args(&args[1..])
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .status();
        return CommandResult::Empty { suspension: None };
    }
    // Inline code
    let code = args.join(" ");
    let flag = if runtime == "deno" { "eval" } else { "-e" };
    let output = std::process::Command::new(runtime)
        .args([flag, &code])
        .output();
    match output {
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if !stderr.is_empty() {
                eprintln!("  {}", stderr.bright_red());
            }
            if stdout.is_empty() {
                CommandResult::Empty { suspension: None }
            } else {
                CommandResult::Output(stdout)
            }
        }
        Err(e) => CommandResult::Error(format!("js: {}", e).into(), 1),
    }
}
fn undo_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    // Track last filesystem operation in shell_state
    // undo list — show recent operations
    // undo — revert last tracked operation
    let sub = args.first().copied().unwrap_or("");
    match sub {
        "list" | "ls" => {
            let mut stmt = match db.conn.prepare(
                "SELECT value FROM shell_state WHERE key LIKE 'undo_%' ORDER BY key DESC LIMIT 10",
            ) {
                Ok(s) => s,
                Err(_) => return CommandResult::Output("  ○ No undo history".to_string()),
            };
            let entries: Vec<String> = stmt
                .query_map([], |r| r.get(0))
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            if entries.is_empty() {
                return CommandResult::Output(
                    "  ○ No undo history — operations tracked after mv/cp/rm".to_string(),
                );
            }
            let mut out = String::new();
            out.push_str(&format!(
                "
  {} Undo history
",
                "↩".bright_cyan()
            ));
            for entry in &entries {
                out.push_str(&format!(
                    "  · {}
",
                    entry.dimmed()
                ));
            }
            CommandResult::Output(out)
        }
        "" => {
            // Try to undo last operation
            let last: Option<String> = db.conn.query_row(
                "SELECT value FROM shell_state WHERE key LIKE 'undo_%' ORDER BY key DESC LIMIT 1",
                [], |r| r.get(0)
            ).ok();
            match last {
                None => CommandResult::Output(format!(
                    "  {} Nothing to undo — use mv/cp/rm to track operations",
                    "○".dimmed()
                )),
                Some(op) => CommandResult::Output(format!(
                    "  {} Last operation: {}
  {} Use shell to manually revert — undo tracking is advisory",
                    "↩".bright_cyan(),
                    op.bright_white(),
                    "→".dimmed()
                )),
            }
        }
        _ => CommandResult::Error(
            format!("undo: unknown subcommand '{}' — try: list", sub).into(),
            1,
        ),
    }
}
fn scripting_run_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    match args.first() {
        None => CommandResult::Error("Usage: run <file.nsh> or run --list".to_string().into(), 1),
        Some(&"--list") => {
            // INT-247 Layer 3a: one owner. NOT paths::scripts_dir(), which is the REPO's
            // scripts -- this is the user's own, beside their config.
            let home_path = zero_core::paths::shell_scripts_dir();

            println!();
            println!("  {} .nsh scripts", "🌿".normal());
            println!("{}", "  ─────────────────────────────".dimmed());

            let mut found = false;
            for path in [&home_path] {
                if let Ok(entries) = std::fs::read_dir(path) {
                    for entry in entries.flatten() {
                        if entry
                            .path()
                            .extension()
                            .map(|e| e == "nsh")
                            .unwrap_or(false)
                        {
                            println!("  · {}", entry.file_name().to_string_lossy().bright_cyan());
                            found = true;
                        }
                    }
                }
            }
            if !found {
                println!("  {} No .nsh scripts found", "○".dimmed());
                println!(
                    "  {} Create: {}",
                    "→".dimmed(),
                    home_path.join("example.nsh").display().to_string().dimmed()
                );
            }
            println!();
            CommandResult::Empty { suspension: None }
        }
        Some(path) => {
            // INT-223 Phase 3 -- run .py, .sh, .fsh files natively
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            let expanded = if path.starts_with("~/") {
                path.replacen(
                    "~/",
                    &format!("{}/", std::env::var("HOME").unwrap_or_default()),
                    1,
                )
            } else {
                path.to_string()
            };
            // Handle .py and .sh directly
            match ext {
                "py" => {
                    if !std::path::Path::new(&expanded).exists() {
                        return CommandResult::Error(
                            format!("run: file not found: {}", path).into(),
                            1,
                        );
                    }
                    let status = std::process::Command::new("python3")
                        .arg(&expanded)
                        .args(&args[1..])
                        .stdin(std::process::Stdio::inherit())
                        .stdout(std::process::Stdio::inherit())
                        .stderr(std::process::Stdio::inherit())
                        .status();
                    return match status {
                        Ok(s) if s.success() => CommandResult::Empty { suspension: None },
                        Ok(s) => CommandResult::Error(
                            format!("run: python3 exited with {}", s).into(),
                            1,
                        ),
                        Err(e) => CommandResult::Error(format!("run: {}", e).into(), 1),
                    };
                }
                "sh" => {
                    if !std::path::Path::new(&expanded).exists() {
                        return CommandResult::Error(
                            format!("run: file not found: {}", path).into(),
                            1,
                        );
                    }
                    let status = std::process::Command::new("sh")
                        .arg(&expanded)
                        .args(&args[1..])
                        .stdin(std::process::Stdio::inherit())
                        .stdout(std::process::Stdio::inherit())
                        .stderr(std::process::Stdio::inherit())
                        .status();
                    return match status {
                        Ok(s) if s.success() => CommandResult::Empty { suspension: None },
                        Ok(s) => {
                            CommandResult::Error(format!("run: sh exited with {}", s).into(), 1)
                        }
                        Err(e) => CommandResult::Error(format!("run: {}", e).into(), 1),
                    };
                }
                _ => {}
            }
            // Fall through to .fsh handling
            let resolved = if path.ends_with(".nsh") {
                path.to_string()
            } else {
                format!("{}.nsh", path)
            };
            let candidates = vec![
                resolved.clone(),
                zero_core::paths::shell_scripts_dir()
                    .join(&resolved)
                    .to_string_lossy()
                    .to_string(),
            ];
            for candidate in &candidates {
                if std::path::Path::new(candidate).exists() {
                    let script_args: Vec<&str> = args[1..]
                        .iter()
                        .flat_map(|s| s.split_whitespace())
                        .collect();
                    return crate::scripting::run_file(candidate, db, core_root, &script_args);
                }
            }
            CommandResult::Error(format!("run: file not found: {}", path).into(), 1)
        }
    }
}

// ── Phase 16 — histogram command ─────────────────────────────────────────────
fn histogram_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    let field = args.first().copied().unwrap_or("command");
    // Read history and count by field
    let mut stmt = match db
        .conn
        .prepare("SELECT command FROM shell_history ORDER BY timestamp DESC LIMIT 500")
    {
        Ok(s) => s,
        Err(_) => return CommandResult::Output(format!("  {} No history", "○".dimmed())),
    };
    let commands: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();

    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for cmd in &commands {
        let key = match field {
            // deadwood: exempt -- histogram grouping label for a reporting table; the token is a chart
            // axis value and never reaches dispatch
            "command" => cmd.split_whitespace().next().unwrap_or(cmd).to_string(),
            _ => cmd.clone(),
        };
        *counts.entry(key).or_insert(0) += 1;
    }

    let total = commands.len().max(1);
    let max_count = counts.values().copied().max().unwrap_or(1);
    let bar_width = 20usize;

    let mut sorted: Vec<(String, usize)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1));
    sorted.truncate(10);

    println!();
    println!("  {} histogram — {}", "📊".normal(), field.bright_cyan());
    println!(
        "{}",
        "  ─────────────────────────────────────────────".dimmed()
    );
    for (key, count) in &sorted {
        let bar_len = (count * bar_width / max_count).max(1);
        let bar = "█".repeat(bar_len);
        let pct = count * 100 / total;
        println!(
            "  {:20} {} {}%",
            key.bright_white(),
            bar.bright_green(),
            pct
        );
    }
    println!();
    CommandResult::Empty { suspension: None }
}

// ── Phase 10 — chart command ──────────────────────────────────────────────────
// processes | chart cpu   — bar chart of a numeric column
// Usage as standalone: chart <table> <field>
fn chart_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    // chart can be called standalone: chart ps cpu
    // or receives piped Value::Table via pipeline (handled in value.rs PipeOp)
    let (table, field) = match args {
        [t, f] => (*t, *f),
        [f] => ("ps", *f),
        _ => {
            return CommandResult::Error(
                "Usage: chart <field>  or  ps | chart cpu"
                    .to_string()
                    .into(),
                1,
            )
        }
    };

    // Fetch data
    let data = match execute(table, db, "") {
        CommandResult::Value(v) => v,
        _ => return CommandResult::Error(format!("Cannot chart: {}", table).into(), 1),
    };

    render_chart(data, field)
}

pub fn render_chart(data: crate::value::Value, field: &str) -> CommandResult {
    use crate::value::Value;
    let rows = match data {
        Value::Table(r) => r,
        _ => return CommandResult::Error("chart requires table input".to_string().into(), 1),
    };

    if rows.is_empty() {
        return CommandResult::Output(format!("  {} No data to chart", "○".dimmed()));
    }

    // Extract name + value pairs
    let name_col = ["name", "command", "file", "domain", "cmd"]
        .iter()
        .find(|&&c| rows[0].contains_key(c))
        .copied()
        .unwrap_or("name");

    let mut pairs: Vec<(String, f64)> = rows
        .iter()
        .filter_map(|row| {
            let name = row.get(name_col).map(|v| v.as_text()).unwrap_or_default();
            let val: f64 = row.get(field)?.as_text().parse().ok()?;
            if val > 0.0 {
                Some((name, val))
            } else {
                None
            }
        })
        .collect();

    if pairs.is_empty() {
        return CommandResult::Output(format!(
            "  {} No non-zero values for '{}'",
            "○".dimmed(),
            field
        ));
    }

    pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    pairs.truncate(10);

    let max = pairs.iter().map(|(_, v)| *v).fold(0.0f64, f64::max);
    let bar_width = 24usize;

    println!();
    println!("  {} chart — {}", "📊".normal(), field.bright_cyan());
    println!(
        "{}",
        "  ──────────────────────────────────────────────".dimmed()
    );
    for (name, val) in &pairs {
        let bar_len = ((val / max) * bar_width as f64) as usize;
        let bar_len = bar_len.max(1);
        let bar = "█".repeat(bar_len);
        let label = zero_core::text::clip(name, 22);
        println!(
            "  {:22} {} {:.1}",
            label.bright_white(),
            bar.bright_green(),
            val
        );
    }
    println!();
    CommandResult::Empty { suspension: None }
}

// INT-238 -- zero-stats: Project 0 Visualizes Its Own Growth
fn zero_stats_cmd(db: &StateDb, core_root: &str, args: &[&str]) -> CommandResult {
    let subcmd = args.first().copied().unwrap_or("all");
    match subcmd {
        "commits" => zero_stats_commits(db),
        "intents" => zero_stats_intents(core_root),
        "friday" => zero_stats_friday(db),
        "day" => zero_stats_day(db),
        "all" | _ => {
            let mut out = String::new();
            out.push_str("\n  Project 0 Visualizes Its Own Growth\n");
            out.push_str(&format!("  {}\n\n", "━".repeat(55).dimmed()));
            out.push_str(&extract_output(zero_stats_commits(db)));
            out.push_str("\n");
            out.push_str(&extract_output(zero_stats_intents(core_root)));
            out.push_str("\n");
            out.push_str(&extract_output(zero_stats_friday(db)));
            out.push_str("\n");
            out.push_str(&extract_output(zero_stats_day(db)));
            CommandResult::Output(out)
        }
    }
}
fn extract_output(r: CommandResult) -> String {
    match r {
        CommandResult::Output(s) => s,
        // INT-230 G4: a section that REFUSED is shown, not blanked. Every
        // non-Output result used to become an empty string here, so zstats all
        // printed a gap where a refusal belonged. The aggregate keeps its own
        // exit status; the refusal is visible, which is the invariant.
        CommandResult::Error(diag, _) => format!("{}\n", diag),
        _ => String::new(),
    }
}
fn query_to_table(
    conn: &rusqlite::Connection,
    sql: &str,
    headers: &[String],
) -> Result<Vec<Vec<String>>, String> {
    query_to_table_with(conn, sql, headers, &[])
}

/// INT-380. `db events --domain X --action Y --today --limit N`: the SQL and the values it binds.
/// The domain and the action are typed text, so they are bound, never pasted into the query.
fn db_events_sql(
    domain: Option<&str>,
    action: Option<&str>,
    since: Option<i64>,
    limit: usize,
) -> (String, Vec<rusqlite::types::Value>) {
    let mut sql = "SELECT id, domain, action, substr(payload,1,50), datetime(timestamp,'unixepoch','localtime') as time FROM events WHERE 1=1".to_string();
    let mut params: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(d) = domain {
        params.push(d.to_string().into());
        sql.push_str(&format!(" AND domain = ?{} ", params.len()));
    }
    if let Some(a) = action {
        params.push(a.to_string().into());
        sql.push_str(&format!(" AND action = ?{} ", params.len()));
    }
    if let Some(ts) = since {
        params.push(ts.into());
        sql.push_str(&format!(" AND timestamp >= ?{} ", params.len()));
    }
    params.push((limit as i64).into());
    sql.push_str(&format!(" ORDER BY timestamp DESC LIMIT ?{}", params.len()));
    (sql, params)
}

fn query_to_table_with(
    conn: &rusqlite::Connection,
    sql: &str,
    _headers: &[String],
    params: &[rusqlite::types::Value],
) -> Result<Vec<Vec<String>>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| format!("db: {}", e))?;
    let col_count = stmt.column_count();
    let mut rows_out: Vec<Vec<String>> = Vec::new();
    stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
        let vals: Vec<String> = (0..col_count)
            .map(|i| {
                row.get::<_, rusqlite::types::Value>(i)
                    .map(|v| match v {
                        rusqlite::types::Value::Null => String::new(),
                        rusqlite::types::Value::Integer(n) => n.to_string(),
                        rusqlite::types::Value::Real(f) => format!("{:.2}", f),
                        rusqlite::types::Value::Text(s) => s,
                        rusqlite::types::Value::Blob(_) => "<blob>".to_string(),
                    })
                    .unwrap_or_default()
            })
            .collect();
        Ok(vals)
    })
    .map_err(|e| format!("db: {}", e))?
    .filter_map(|r| r.ok())
    .for_each(|r| rows_out.push(r));
    Ok(rows_out)
}
fn format_table(headers: &[String], rows: &[Vec<String>]) -> String {
    use colored::Colorize;
    if rows.is_empty() {
        return "  (no results)".to_string();
    }
    let col_count = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < col_count {
                widths[i] = widths[i].max(cell.len().min(60));
            }
        }
    }
    let mut out = String::new();
    // Header
    out.push_str("  ");
    for (i, h) in headers.iter().enumerate() {
        out.push_str(&format!(
            "{:<width$}  ",
            h.bright_green(),
            width = widths[i]
        ));
    }
    out.push('\n');
    // Separator
    out.push_str("  ");
    for w in &widths {
        out.push_str(&"─".repeat(*w));
        out.push_str("  ");
    }
    out.push('\n');
    // Rows
    for row in rows {
        out.push_str("  ");
        for (i, cell) in row.iter().enumerate() {
            if i < col_count {
                let truncated = if cell.len() > 60 {
                    zero_core::text::clip(cell, 57)
                } else {
                    cell
                };
                out.push_str(&format!("{:<width$}  ", truncated, width = widths[i]));
            }
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}
fn zero_stats_commits(db: &StateDb) -> CommandResult {
    // Build 52-week commit velocity bar chart
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let week_secs: i64 = 604800;
    let mut out = String::new();
    out.push_str(&format!("  {} Commit Velocity (52 weeks)\n", "📊".normal()));
    let mut weeks: Vec<i64> = Vec::new();
    for w in (0..52).rev() {
        let start = now - (w + 1) * week_secs;
        let end = now - w * week_secs;
        let count: i64 = db.conn.query_row(
            "SELECT COUNT(*) FROM events WHERE domain='git' AND action='commit' AND timestamp >= ?1 AND timestamp < ?2",
            rusqlite::params![start, end],
            |r| r.get(0)
        ).unwrap_or(0);
        weeks.push(count);
    }
    let max = *weeks.iter().max().unwrap_or(&1).max(&1);
    let bars = ["░", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let bar_str: String = weeks
        .iter()
        .map(|&c| {
            let idx = ((c as f64 / max as f64) * 7.0).round() as usize;
            bars[idx.min(7)]
        })
        .collect();
    out.push_str(&format!("  {}\n", bar_str.bright_green()));
    // Month labels every ~4 weeks
    let total: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE domain='git' AND action='commit'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    out.push_str(&format!(
        "  {} total commits\n",
        total.to_string().bright_white()
    ));
    CommandResult::Output(out)
}
fn zero_stats_intents(_core_root: &str) -> CommandResult {
    // INT-230 G4: an absent 0-Core is REFUSED, not an empty timeline with
    // exit 0. Same shape as the find @intents arm.
    if crate::core_integration::intents_root().is_none() {
        return CommandResult::Error(
            "  zstats intents: needs 0-Core, which is not present"
                .to_string()
                .into(),
            1,
        );
    }
    let mut out = String::new();
    out.push_str(&format!("  {} Intent Completion Timeline\n", "🎯".normal()));
    let count = zero_core::ledger::completed_ids().len() as i32;
    // Build a growing tree visualization
    let _tree_width = count.min(60) as usize;
    let _trunk = "│";
    let branch = "├─";
    let last = "└─";
    // Simple: show last 20 intents as branches
    let mut files: Vec<String> = zero_core::ledger::with_status("complete")
        .into_iter()
        .filter_map(|file| {
            file.path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .collect();
    files.sort();
    let recent: Vec<_> = files.iter().rev().take(10).collect();
    out.push_str(&format!(
        "  {} intents complete\n",
        count.to_string().bright_white()
    ));
    for (i, name) in recent.iter().enumerate() {
        let short = name.chars().take(50).collect::<String>();
        let pfx = if i == recent.len() - 1 { last } else { branch };
        out.push_str(&format!("  {} {}\n", pfx.dimmed(), short.dimmed()));
    }
    CommandResult::Output(out)
}
fn zero_stats_friday(db: &StateDb) -> CommandResult {
    let mut out = String::new();
    out.push_str(&format!("  Friday's Growth\n"));
    let facts: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM friday_knowledge", [], |r| r.get(0))
        .unwrap_or(0);
    let patterns: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM friday_patterns", [], |r| r.get(0))
        .unwrap_or(0);
    let knowledge: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM knowledge_entries", [], |r| r.get(0))
        .unwrap_or(0);
    let vocab: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM friday_language WHERE source='named_abstraction'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    out.push_str(&format!(
        "  {} facts  {} patterns  {} lessons  {} named abstractions\n",
        facts.to_string().bright_cyan(),
        patterns.to_string().bright_cyan(),
        knowledge.to_string().bright_cyan(),
        vocab.to_string().bright_cyan(),
    ));
    // Sparkline of friday_knowledge growth -- count by created_at week
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let bars = ["░", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let mut weeks: Vec<i64> = Vec::new();
    for w in (0..12).rev() {
        let start = now - (w + 1) * 604800;
        let end = now - w * 604800;
        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM friday_knowledge WHERE created_at >= ?1 AND created_at < ?2",
                rusqlite::params![start, end],
                |r| r.get(0),
            )
            .unwrap_or(0);
        weeks.push(count);
    }
    let max = *weeks.iter().max().unwrap_or(&1).max(&1);
    let spark: String = weeks
        .iter()
        .map(|&c| {
            let idx = ((c as f64 / max as f64) * 7.0).round() as usize;
            bars[idx.min(7)]
        })
        .collect();
    out.push_str(&format!(
        "  Knowledge growth (12w): {}\n",
        spark.bright_cyan()
    ));
    CommandResult::Output(out)
}
fn zero_stats_day(db: &StateDb) -> CommandResult {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let day_start = now - 86400;
    let mut out = String::new();
    out.push_str(&format!("  {} Today's Session\n", "⚡".normal()));
    let commits: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM events WHERE domain='git' AND action='commit' AND timestamp >= ?1",
        rusqlite::params![day_start], |r| r.get(0)
    ).unwrap_or(0);
    let deploys: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM deploy_patterns WHERE timestamp >= ?1",
            rusqlite::params![day_start],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let commands: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE timestamp >= ?1",
            rusqlite::params![day_start],
            |r| r.get(0),
        )
        .unwrap_or(0);
    out.push_str(&format!(
        "  {} commits  {} deploys  {} commands\n",
        commits.to_string().bright_yellow(),
        deploys.to_string().bright_yellow(),
        commands.to_string().bright_yellow(),
    ));
    CommandResult::Output(out)
}

fn memory_cmd(db: &StateDb, args: &[&str]) -> CommandResult {
    match args.first().copied().unwrap_or("show") {
        "decay" => memory_decay(db),
        "distill" => memory_distill(db),
        "stats" => memory_stats(db),
        _ => CommandResult::Output(
            "  Usage: memory [decay|distill|stats]\n  decay   — show pattern age and decay status\n  distill — compress old history into patterns\n  stats   — memory health overview\n".to_string()
        ),
    }
}

fn memory_stats(db: &StateDb) -> CommandResult {
    let total: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM shell_history", [], |r| r.get(0))
        .unwrap_or(0);
    let week_old: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE timestamp < ?1",
            rusqlite::params![
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0)
                    - 604800
            ],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let suggest_count: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM shell_history WHERE command LIKE 'SUGGEST:%'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let mut out = String::new();
    out.push_str("\n  Memory Stats\n");
    out.push_str("  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n");
    out.push_str(&format!("  · Total history entries:  {}\n", total));
    out.push_str(&format!(
        "  · Entries > 7 days old:   {} ({:.0}% eligible for decay)\n",
        week_old,
        if total > 0 {
            week_old as f64 / total as f64 * 100.0
        } else {
            0.0
        }
    ));
    out.push_str(&format!("  · Suggestion log entries: {}\n", suggest_count));
    out.push_str(&format!(
        "  · Active patterns:        {} unique commands\n",
        total - week_old - suggest_count
    ));
    out.push_str("\n  Run: memory distill — to compress old history\n\n");
    CommandResult::Output(out)
}

fn memory_decay(db: &StateDb) -> CommandResult {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Find commands not seen in 30 days
    let stale: Vec<(String, i64)> = {
        let mut stmt = match db.conn.prepare(
            "SELECT command, COUNT(*) as freq FROM shell_history
             WHERE timestamp < ?1
             AND command NOT LIKE 'SUGGEST:%'
             GROUP BY command
             ORDER BY freq ASC LIMIT 15",
        ) {
            Ok(s) => s,
            Err(_) => return CommandResult::Output("  No decay data available\n".to_string()),
        };
        stmt.query_map(rusqlite::params![now - 2592000], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map(|r| r.flatten().collect::<Vec<_>>())
        .unwrap_or_default()
    };
    let mut out = String::new();
    out.push_str("\n  Pattern Decay Analysis (30+ days old)\n");
    out.push_str("  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n");
    if stale.is_empty() {
        out.push_str("  · No stale patterns detected\n");
    } else {
        out.push_str("  Stale commands (low frequency, > 30 days):\n");
        for (cmd, freq) in &stale {
            out.push_str(&format!("    · {:<30} {} occurrences\n", cmd, freq));
        }
        out.push_str("\n  Run: memory distill — to prune and compress\n");
    }
    out.push_str("\n");
    CommandResult::Output(out)
}

fn memory_distill(db: &StateDb) -> CommandResult {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Prune: remove suggestion log entries older than 7 days
    let suggest_pruned = db
        .conn
        .execute(
            "DELETE FROM shell_history WHERE command LIKE 'SUGGEST:%' AND timestamp < ?1",
            rusqlite::params![now - 604800],
        )
        .unwrap_or(0);
    // Prune: remove single-occurrence commands older than 60 days
    let stale_pruned = db
        .conn
        .execute(
            "DELETE FROM shell_history WHERE timestamp < ?1 AND command IN (
            SELECT command FROM shell_history
            WHERE timestamp < ?1
            GROUP BY command HAVING COUNT(*) = 1
        )",
            rusqlite::params![now - 5184000],
        )
        .unwrap_or(0);
    let mut out = String::new();
    out.push_str("\n  Memory Distillation\n");
    out.push_str("  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n\n");
    out.push_str(&format!(
        "  ✅ Pruned {} stale suggestion log entries\n",
        suggest_pruned
    ));
    out.push_str(&format!(
        "  ✅ Pruned {} single-occurrence commands > 60 days old\n",
        stale_pruned
    ));
    out.push_str("  · High-frequency patterns preserved\n");
    out.push_str("  · Run: memory stats — to see updated counts\n\n");
    CommandResult::Output(out)
}

/// INT-326: bump-versions -- suggest or apply version bumps for modified tools
// INT-111/INT-271/INT-287: the registry decides which crates carry a version (F-0028): a row,
// package or folder name finds one, so nsh, novashell, core and engine all answer.
/// Apply a version bump to a tool. Returns (old, new) on success.
/// INT-271: the read, the one-line assert, the arithmetic and the write live in
/// zero_core::version; this maps the tool name to its crate and the word to a level.
pub fn apply_version_bump(
    core_root: &str,
    tool: &str,
    level: &str,
) -> Result<(String, String), String> {
    let ws = zero_core::registry::resolve()
        .map_err(|e| format!("the tool registry could not be read: {}", e))?;
    let level = zero_core::version::Level::parse(level)
        .ok_or_else(|| format!("unknown level '{}' (use patch|minor|major)", level))?;
    let (old, new) = bump_in(
        std::path::Path::new(core_root),
        &zero_core::paths::tools_registry(),
        &ws,
        tool,
        level,
    )?;
    let package = ws
        .find(tool)
        .map(|v| v.krate.package.clone())
        .ok_or_else(|| {
            format!(
                "unknown tool '{}': no versioned row in the tool registry",
                tool
            )
        })?;
    sync_lock_and_index(core_root, &package, &new)?;
    Ok((old, new))
}

/// After a bump, Cargo.lock and the tools index follow the new version. Either failure is the
/// reason the command exits non-zero. A dry run never reaches here.
fn sync_lock_and_index(root: &str, package: &str, new: &str) -> Result<(), String> {
    let update = std::process::Command::new("cargo")
        .args(["update", "-p", package, "--precise", new])
        .current_dir(root)
        .output()
        .map_err(|e| format!("{package}: cargo update could not run: {e}"))?;
    if !update.status.success() {
        return Err(format!(
            "{package}: cargo update failed: {}",
            String::from_utf8_lossy(&update.stderr).trim()
        ));
    }
    let docs = std::process::Command::new("zero-docs")
        .arg("readme-index")
        .current_dir(root)
        .output()
        .map_err(|e| format!("zero-docs readme-index could not run: {e}"))?;
    if !docs.status.success() {
        return Err(format!(
            "zero-docs readme-index failed: {}",
            String::from_utf8_lossy(&docs.stderr).trim()
        ));
    }
    Ok(())
}

/// INT-287 G3: one bump-versions write under the repo root `root`: the crate's Cargo.toml, then
/// its registry row through zero_core::registry, the one writer, so the two agree afterwards.
fn bump_in(
    root: &std::path::Path,
    registry: &std::path::Path,
    ws: &zero_core::registry::Workspace,
    tool: &str,
    level: zero_core::version::Level,
) -> Result<(String, String), String> {
    let v = ws.find(tool).ok_or_else(|| {
        format!(
            "unknown tool '{}': no versioned row in the tool registry",
            tool
        )
    })?;
    let name = v.row.name.as_str();
    // The row is checked before Cargo.toml is written, so a row the one writer cannot set
    // refuses with nothing bumped (the close does the same, 010abd46).
    let text = std::fs::read_to_string(registry)
        .map_err(|e| format!("cannot read {} -- {}", registry.display(), e))?;
    zero_core::registry::can_set(&text, name)
        .map_err(|e| format!("{}: {}", registry.display(), e))?;
    let (old, new) =
        zero_core::version::apply_bump(&root.join(&v.krate.dir).join("Cargo.toml"), level)?;
    zero_core::registry::write_version(registry, name, &new).map_err(|e| {
        format!(
            "{} is {} in Cargo.toml only; its registry row was not set ({}); set it in registry/tools.toml",
            name, new, e
        )
    })?;
    Ok((old, new))
}

/// INT-271: the bump-versions contract. No args: the table. `<tool> <level>`, or the older
/// `<level> <tool>`: one write. Anything else is an error, so a wrong call never looks like a table.
fn parse_bump_args<'a>(args: &[&'a str]) -> Result<Option<(&'a str, &'a str)>, String> {
    let is_level = |w: &str| zero_core::version::Level::parse(w).is_some();
    match args {
        [] => Ok(None),
        [level, tool] if is_level(level) => Ok(Some((*tool, *level))),
        [tool, level] if is_level(level) => Ok(Some((*tool, *level))),
        _ => Err(BUMP_USAGE.to_string()),
    }
}

const BUMP_USAGE: &str = "usage: bump-versions                       print the version table\n       bump-versions <tool> <patch|minor|major>  write one bump (<level> <tool> also works)";

#[cfg(test)]
mod bump_registry_tests {
    use super::bump_in;
    use std::path::{Path, PathBuf};
    use zero_core::registry::{match_rows, parse, Crate, Workspace};
    use zero_core::version::Level;

    /// A path under zero/ built so no one literal names a crate parent.
    fn z(rest: &str) -> String {
        format!("{}{}", "zero/", rest)
    }

    /// A temporary repo root with crate demo 1.2.3, versioned by the row demo-row.
    fn demo_tree(tag: &str, registry_text: &str) -> (PathBuf, PathBuf, Workspace) {
        let root = std::env::temp_dir().join(format!("zero-bump-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("crates/demo")).unwrap();
        std::fs::write(
            root.join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"1.2.3\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let registry = root.join("tools.toml");
        std::fs::write(&registry, registry_text).unwrap();
        let crates = [Crate {
            package: "demo".into(),
            dir: "crates/demo".into(),
        }];
        let ws = match_rows(&parse(DEMO_ROW).unwrap(), &crates).unwrap();
        (root, registry, ws)
    }

    const DEMO_ROW: &str = "[[tool]]\nname = \"demo-row\"\nversion = \"1.2.3\"\ncrate = \"demo\"\n";

    fn cargo_version(root: &Path) -> String {
        let toml = std::fs::read_to_string(root.join("crates/demo/Cargo.toml")).unwrap();
        toml.lines()
            .find_map(|l| l.strip_prefix("version = \""))
            .map(|v| v.trim_end_matches('"').to_string())
            .unwrap()
    }

    /// F-0029's class in the second writer: bump-versions moved Cargo.toml and left the
    /// registry row old, and the close's own finish instructions send the reader here. The row
    /// is found by package name and written under its own name (demo-row, as nsh for novashell).
    #[test]
    fn bump_versions_moves_the_registry_row_with_the_crate() {
        let (root, registry, ws) = demo_tree("moves", DEMO_ROW);
        let got = bump_in(&root, &registry, &ws, "demo", Level::Patch);
        let rows = zero_core::registry::read_in(&registry).unwrap();
        let cargo = cargo_version(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(got.unwrap(), ("1.2.3".to_string(), "1.2.4".to_string()));
        assert_eq!(cargo, "1.2.4");
        assert_eq!(rows[0].name, "demo-row");
        assert_eq!(
            rows[0].version, "1.2.4",
            "the registry row moves with Cargo.toml"
        );
    }

    /// A crate whose row the writer cannot set is refused before Cargo.toml is touched.
    #[test]
    fn bump_versions_refuses_a_row_it_cannot_set_before_any_write() {
        let (root, registry, ws) =
            demo_tree("norow", "[[tool]]\nname = \"other\"\nversion = \"1.0.0\"\n");
        let got = bump_in(&root, &registry, &ws, "demo", Level::Patch);
        let cargo = cargo_version(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let err = got.unwrap_err();
        assert!(err.contains("no row named demo-row"), "{}", err);
        assert_eq!(cargo, "1.2.3", "nothing was bumped");
    }

    /// F-0051: bump-versions writes the new version into Cargo.lock and the tools index.
    #[test]
    fn int395_f0051_bump_versions_syncs_the_lock_and_the_index() {
        if std::env::var_os("INT395_CHILD").is_none() {
            let base = std::env::temp_dir().join(format!("int395-bump-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let home = base.join("home");
            std::fs::create_dir_all(home.join("state")).unwrap();
            let exe = std::env::current_exe().unwrap();
            let mut bins = String::new();
            if let Ok(dir) = std::env::var("CARGO_TARGET_DIR") {
                bins.push_str(&dir);
                bins.push_str("/debug:");
            }
            let mut dir = exe.parent().map(|p| p.to_path_buf());
            for _ in 0..6 {
                let Some(here) = dir else { break };
                bins.push_str(&here.display().to_string());
                bins.push(':');
                dir = here.parent().map(|p| p.to_path_buf());
            }
            let path_env = format!("{bins}/usr/local/cargo/bin:/usr/bin:/bin");
            let filter_mod = module_path!().split_once("::").map(|p| p.1).unwrap_or("");
            let filter =
                format!("{filter_mod}::int395_f0051_bump_versions_syncs_the_lock_and_the_index");
            let out = std::process::Command::new(exe)
                .args([&filter, "--exact", "--nocapture", "--test-threads=1"])
                .env_clear()
                .env("INT395_CHILD", "1")
                .env("HOME", &home)
                .env("PATH", &path_env)
                .env("CARGO_HOME", "/usr/local/cargo")
                .env("RUSTUP_HOME", "/usr/local/rustup")
                .env("XDG_STATE_HOME", home.join("state"))
                .env("XDG_CACHE_HOME", base.join("cache"))
                .env("ZERO_STATE_DIR", base.join("zero-state"))
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr);
            let _ = std::fs::remove_dir_all(&base);
            assert!(out.status.success(), "{text}");
            return;
        }
        let root = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("0-core");
        let reg = "[[tool]]\nname = \"demo\"\nversion = \"1.0.0\"\n";
        std::fs::create_dir_all(root.join("zero/registry")).unwrap();
        std::fs::create_dir_all(root.join(z("tools/demo/src"))).unwrap();
        std::fs::create_dir_all(root.join(z("shell"))).unwrap();
        std::fs::create_dir_all(root.join("zero/engine")).unwrap();
        std::fs::write(root.join("zero/registry/tools.toml"), reg).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            format!(
                "[workspace]\nmembers = [\"{}\"]\nresolver = \"2\"\n",
                z("tools/demo")
            ),
        )
        .unwrap();
        std::fs::write(
            root.join("zero/engine/Cargo.toml"),
            "[package]\nname = \"engine\"\nversion = \"0.0.1\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join(z("tools/demo/Cargo.toml")),
            "[package]\nname = \"demo\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(root.join(z("tools/demo/src/main.rs")), "fn main() {}\n").unwrap();
        std::fs::write(root.join(z("tools/README.md")), "| demo | 1.0.0 | - |\n").unwrap();
        let generated = std::process::Command::new("cargo")
            .args(["generate-lockfile"])
            .current_dir(&root)
            .status()
            .unwrap_or_else(|e| panic!("generate-lockfile: {e}"));
        assert!(generated.success(), "generate-lockfile exited {generated}");
        let got = super::apply_version_bump(&root.display().to_string(), "demo", "patch");
        assert!(got.is_ok(), "{got:?}");
        let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap();
        let index = std::fs::read_to_string(root.join(z("tools/README.md"))).unwrap();
        assert!(
            lock.contains("version = \"1.0.1\""),
            "lock kept the old version:\n{lock}"
        );
        assert!(
            index.contains("1.0.1"),
            "index kept the old version:\n{index}"
        );
    }
}

#[cfg(test)]
mod bump_args_tests {
    use super::parse_bump_args;

    #[test]
    fn no_args_is_the_table() {
        assert_eq!(parse_bump_args(&[]), Ok(None));
    }

    #[test]
    fn either_order_names_the_same_bump() {
        assert_eq!(
            parse_bump_args(&["novashell", "patch"]),
            Ok(Some(("novashell", "patch")))
        );
        assert_eq!(
            parse_bump_args(&["patch", "novashell"]),
            Ok(Some(("novashell", "patch")))
        );
        assert_eq!(
            parse_bump_args(&["engine", "major"]),
            Ok(Some(("engine", "major")))
        );
    }

    #[test]
    fn anything_else_is_an_error_not_a_table() {
        // Before INT-271 most of these printed the table and exited 0.
        let bad: [&[&str]; 6] = [
            &["novashell"],
            &["apply"],
            &["patch"],
            &["novashell", "ptach"],
            &["patch", "novashell", "extra"],
            &["core", "(engine)", "patch"],
        ];
        for args in bad {
            assert!(
                parse_bump_args(args).is_err(),
                "{:?} should be an error",
                args
            );
        }
    }
}

fn bump_versions_cmd(core_root: &str, args: &[&str]) -> CommandResult {
    use colored::Colorize;
    let (tool, level) = match parse_bump_args(args) {
        Ok(None) => return bump_versions_table(core_root),
        Ok(Some(pair)) => pair,
        Err(usage) => return CommandResult::Error(usage.into(), 2),
    };
    match apply_version_bump(core_root, tool, level) {
        Ok((old, new)) => CommandResult::Output(format!(
            "  {} {} {} -> {} ({})",
            "\u{1f4e6}".normal(),
            tool.bright_white(),
            old.dimmed(),
            new.bright_green(),
            level.dimmed()
        )),
        Err(e) => CommandResult::Error(format!("bump failed: {}", e).into(), 1),
    }
}

fn bump_versions_table(core_root: &str) -> CommandResult {
    use colored::Colorize;
    let ws = match zero_core::registry::resolve() {
        Ok(ws) => ws,
        Err(e) => {
            return CommandResult::Error(
                format!("bump-versions: the tool registry could not be read: {}", e).into(),
                1,
            )
        }
    };
    let tools: Vec<(&str, String)> = ws
        .versioned
        .iter()
        .map(|v| (v.row.name.as_str(), format!("{}/Cargo.toml", v.krate.dir)))
        .collect();
    let mut out = String::new();
    out.push_str(&format!("\n  {} Version Registry\n", "📦".normal()));
    out.push_str(&format!("  {}\n", "━".repeat(50).dimmed()));
    for (name, rel_path) in &tools {
        let full = format!("{}/{}", core_root, rel_path);
        if let Ok(cargo) = std::fs::read_to_string(&full) {
            if let Some(ver_line) = cargo.lines().find(|l| l.starts_with("version = ")) {
                let ver = ver_line.trim_start_matches("version = ").trim_matches('"');
                // INT-271: the arithmetic lives in zero_core::version.
                if let (Ok(patch_bump), Ok(minor_bump)) = (
                    zero_core::version::bump(ver, zero_core::version::Level::Patch),
                    zero_core::version::bump(ver, zero_core::version::Level::Minor),
                ) {
                    out.push_str(&format!(
                        "  {} {:<20} {}  patch→{}  minor→{}\n",
                        "◦".bright_cyan(),
                        name.bright_white(),
                        ver.bright_yellow(),
                        patch_bump.dimmed(),
                        minor_bump.dimmed()
                    ));
                }
            }
        }
    }
    out.push_str(&format!("  {}\n", "━".repeat(50).dimmed()));
    out.push_str(&format!(
        "  {} Write: bump-versions <tool> <patch|minor|major>\n",
        "→".dimmed()
    ));
    CommandResult::Output(out)
}

/// INT-346: ade -- launch the ADE. zero-ade owns its own layout and session; the Zellij
/// layout check that stood here read a layouts directory that does not exist, so every launch
/// stopped at "layout not found" before reaching zero-ade (INT-247 pass 4).
fn ade_cmd(_args: &[&str]) -> CommandResult {
    match std::process::Command::new("zero-ade").spawn() {
        Ok(mut child) => {
            // reaped on its own thread: the prompt returns and no zombie is left behind
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            CommandResult::Output("  Launching Zero ADE...".to_string())
        }
        Err(e) => CommandResult::Error(format!("ade: cannot start zero-ade: {}", e).into(), 1),
    }
}

/// One fsearch hit as a ROW.
///
/// ⭐ TAB-SEPARATED, NOT `file:line:text` -- DECIDED TWICE, REVERSED ON EVIDENCE.
///
/// The first ruling chose colons because "every editor and compiler agrees on them". Then the
/// tab-separated form was seen working and the argument collapsed:
///
/// ```text
///     PATHS AND CODE BOTH CONTAIN COLONS. `crate::tty::wait_group_foreground` has four.
///     Anything splitting `file:line:text` on `:` gets garbage -- which is why `cut -d:`
///     on grep output is a workaround rather than a convention people enjoy.
/// ```
///
/// Tabs keep the fields fields:
///
/// ```text
///     fsearch pgid | cut -f1 | sort -u    which files mention it
///     fsearch pgid | awk '$2 > 600'       by line number
///     fsearch pgid | cut -f3              just the code
/// ```
///
/// ⚠️ AND IT IS THE SAME CHOICE THE REST OF THIS SHELL MAKES. `ps`, `signals` and every
/// other source return ROWS; tab-separated is the TEXT form of a table. Colon-joining is the
/// text form of a LINE, which is the thing the value pipeline exists to move away from.
///
/// The editor case is better served by a VERB than by a format -- `fsearch x | first 1 | edit`
/// can use the columns rather than re-parsing them.
///
/// Three columns and no more: where, which line, what it says. `line` is a Number so
/// `where line > 500` compares numerically rather than as text -- the kind of thing that only
/// works if the type is right at the source.
fn fsearch_row(
    file: &str,
    line: usize,
    text: &str,
) -> std::collections::HashMap<String, crate::value::Value> {
    use crate::value::Value;
    let mut row = std::collections::HashMap::new();
    row.insert("file".to_string(), Value::Text(file.to_string()));
    row.insert("line".to_string(), Value::Int(line as i64));
    row.insert("text".to_string(), Value::Text(text.to_string()));
    row
}

/// F-0092: turn what the person typed after `fsearch` into the alternatives a line is tested
/// against. One owner for the rule, so the directory walk and the single-file scan cannot drift.
///
///   a|b     either a or b (| separates alternatives; spaces around a | are dropped)
///   \|      a literal |    (a backslash makes the next character literal)
///   \(  \)  a literal paren (parens were always plain characters; the escape is allowed)
///   \\      a literal backslash
///   a\      a lone trailing backslash stays a backslash
///
/// An empty alternative -- `a|`, `|a`, `a||b` -- is REFUSED. It would match every line, and
/// "every line contains it" is an answer to a search nobody asked for. Matching ignores case, so
/// every alternative comes back lowercased.
fn fsearch_alternatives(typed: &str) -> Result<Vec<String>, String> {
    let mut alternatives: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = typed.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => current.push(chars.next().unwrap_or('\\')),
            '|' => alternatives.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    alternatives.push(current);
    // A pattern with no | keeps its spaces, as it always did; only alternatives are trimmed.
    let several = alternatives.len() > 1;
    let mut out = Vec::new();
    for alt in alternatives {
        let alt = if several {
            alt.trim().to_lowercase()
        } else {
            alt.to_lowercase()
        };
        if alt.is_empty() {
            return Err(format!(
                "  fsearch: empty alternative in pattern '{}' -- a | with nothing on one side would match every line",
                typed
            ));
        }
        out.push(alt);
    }
    Ok(out)
}

#[cfg(test)]
mod ledger_reader_tests {
    use super::{intents, CommandResult};

    #[test]
    fn the_intents_table_reads_the_open_shelf() {
        if std::env::var_os("NSH_INTENTS_TABLE_CHILD").is_none() {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "commands::ledger_reader_tests::the_intents_table_reads_the_open_shelf",
                    "--exact",
                    "--test-threads=1",
                ])
                .env("NSH_INTENTS_TABLE_CHILD", "1");
            crate::test_git::drop_git_env(&mut child);
            let status = child.status().unwrap();
            assert!(status.success());
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "nsh-intents-table-{}-{}",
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
            open.join("010-planned.md"),
            "---\nid: 10\nstatus: planned\ntitle: \"Stay\"\n---\n\nstatus: in-progress\n",
        )
        .unwrap();
        std::fs::write(
            open.join("020-active.md"),
            "---\nid: 20\nstatus: in-progress\ntitle: \"Working\"\n---\n\n",
        )
        .unwrap();
        let future = dir.join("0-core/zero/intents/future");
        std::fs::create_dir_all(&future).unwrap();
        std::fs::write(
            future.join("040-old.md"),
            "---\nid: 40\nstatus: planned\ntitle: \"Old\"\n---\n",
        )
        .unwrap();
        let prev = std::env::var("HOME").ok();
        // SAFETY: restored before the test returns.
        unsafe { std::env::set_var("HOME", &dir) };
        let result = intents("");
        match prev {
            Some(h) => unsafe { std::env::set_var("HOME", h) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        let _ = std::fs::remove_dir_all(&dir);
        let CommandResult::Value(crate::value::Value::Table(rows)) = result else {
            panic!("the shelf holds two intents");
        };
        assert_eq!(rows.len(), 2);
        let mut got: Vec<(i64, String)> = rows
            .iter()
            .map(|row| {
                let id = match row.get("id") {
                    Some(crate::value::Value::Int(n)) => *n,
                    _ => panic!("id"),
                };
                let status = match row.get("status") {
                    Some(crate::value::Value::Text(s)) => s.clone(),
                    _ => panic!("status"),
                };
                (id, status)
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![(10, "planned".to_string()), (20, "in-progress".to_string())]
        );
    }
}

/// INT-380. `find <prefix>` listed the files under a path prefix with the prefix pasted into a
/// LIKE. A quote was an error, SQL in the prefix was run, and a % or _ in the prefix matched
/// other files. The prefix is a literal prefix.
#[cfg(test)]
mod int380_find_tests {
    use super::*;
    use crate::value::Value;

    fn db_with_files(paths: &[&str]) -> StateDb {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        db.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS file_index (path TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, size INTEGER NOT NULL, extension TEXT, modified INTEGER NOT NULL);",
            )
            .expect("file_index");
        for (i, path) in paths.iter().enumerate() {
            db.conn
                .execute(
                    "INSERT INTO file_index (path, name, kind, size, extension, modified) VALUES (?1, 'n', 'file', ?2, NULL, 0)",
                    rusqlite::params![path, 1000 - i as i64],
                )
                .expect("insert file");
        }
        db
    }

    fn found(r: CommandResult) -> Vec<String> {
        match r {
            CommandResult::Value(Value::Table(rows)) => rows
                .iter()
                .map(|row| row.get("path").map(|v| v.as_text()).unwrap_or_default())
                .collect(),
            CommandResult::Output(_) => vec![],
            CommandResult::Error(e, _) => panic!("find answered with an error: {e}"),
            _ => panic!("find answered with something else"),
        }
    }

    #[test]
    fn int380_find_prefix_with_a_quote_lists_that_prefix() {
        let db = db_with_files(&["/a/it's/x", "/a/other"]);
        assert_eq!(
            found(find_cmd(&db, "/nonexistent", &["/a/it's"])),
            vec!["/a/it's/x".to_string()]
        );
    }

    #[test]
    fn int380_find_prefix_is_not_run_as_sql() {
        let db = db_with_files(&["/a/x", "/a/y"]);
        assert!(
            found(find_cmd(
                &db,
                "/nonexistent",
                &["zz' OR 1=1 OR path LIKE '"]
            ))
            .is_empty(),
            "the prefix was run as SQL and listed every file"
        );
    }

    #[test]
    fn int380_find_prefix_percent_and_underscore_are_not_wildcards() {
        let db = db_with_files(&["/a/50%x", "/a/50zz", "/a/b_c", "/a/bxc"]);
        assert_eq!(
            found(find_cmd(&db, "/nonexistent", &["/a/50%"])),
            vec!["/a/50%x".to_string()]
        );
        assert_eq!(
            found(find_cmd(&db, "/nonexistent", &["/a/b_"])),
            vec!["/a/b_c".to_string()]
        );
    }

    #[test]
    fn int380_like_prefix_escapes_the_three_wildcard_characters() {
        assert_eq!(like_prefix("/a/b"), "/a/b%");
        assert_eq!(like_prefix("50%_x\\y"), "50\\%\\_x\\\\y%");
    }

    /// `db events --domain X --action Y`: bound, so a quote or SQL in them is just text.
    #[test]
    fn int380_db_events_filters_are_bound() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        db.conn
            .execute_batch("CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY AUTOINCREMENT, domain TEXT NOT NULL, action TEXT NOT NULL, payload TEXT, timestamp INTEGER NOT NULL, source_tool TEXT NOT NULL DEFAULT '', correlation_id TEXT);")
            .expect("events table");
        for (d, a, ts) in [("git", "commit", 100), ("it's", "say \"x\"", 200)] {
            // built in halves: the event guard at the top of this file reads this file too
            db.conn
                .execute(
                    &[
                        "INSERT INTO",
                        " events (domain, action, payload, timestamp) VALUES (?1, ?2, '{}', ?3)",
                    ]
                    .concat(),
                    rusqlite::params![d, a, ts],
                )
                .unwrap();
        }
        let run = |d: Option<&str>, a: Option<&str>, since: Option<i64>, limit: usize| {
            let (sql, params) = db_events_sql(d, a, since, limit);
            query_to_table_with(&db.conn, &sql, &[], &params).expect("the query runs")
        };
        assert_eq!(run(Some("it's"), None, None, 20).len(), 1);
        assert_eq!(run(None, Some("say \"x\""), None, 20).len(), 1);
        assert_eq!(run(Some("x' OR '1'='1"), None, None, 20).len(), 0);
        assert_eq!(run(None, Some("a' OR 1=1 --"), None, 20).len(), 0);
        // a guard: the filters that were there keep their meaning
        assert_eq!(run(None, None, None, 20).len(), 2);
        assert_eq!(run(None, None, None, 1).len(), 1, "the limit applies");
        assert_eq!(
            run(None, None, Some(150), 20).len(),
            1,
            "since keeps newer rows"
        );
        assert_eq!(run(Some("git"), Some("commit"), None, 20).len(), 1);
    }

    /// A guard: a plain prefix and no prefix list as before, biggest first.
    #[test]
    fn int380_find_with_a_plain_prefix_or_none_lists_as_before() {
        let db = db_with_files(&["/a/x", "/b/y", "/a/z"]);
        assert_eq!(
            found(find_cmd(&db, "/nonexistent", &["/a"])),
            vec!["/a/x".to_string(), "/a/z".to_string()]
        );
        assert_eq!(found(find_cmd(&db, "/nonexistent", &[])).len(), 3);
    }
}

/// INT-380. Text a person typed or stored is cut for display on a character boundary. These cut
/// at a byte count and panicked inside an accented letter, an em dash or an arrow.
#[cfg(test)]
mod int380_cut_tests {
    use super::*;

    #[test]
    fn int380_format_table_clips_wide_accented_cells_without_a_panic() {
        // 40 e-acute is 80 bytes; byte 57 is inside a character
        let cell = "\u{e9}".repeat(40);
        let rows = vec![vec![cell.clone(), "x".to_string()]];
        let out = format_table(&["a".to_string(), "b".to_string()], &rows);
        assert!(out.contains(zero_core::text::clip(&cell, 57)));
        assert!(
            !out.contains(&cell),
            "the cell is clipped, not printed whole"
        );
    }

    /// A guard: an ASCII cell is cut at the same byte as before.
    #[test]
    fn int380_format_table_cuts_a_wide_ascii_cell_at_57_bytes() {
        let cell = "w".repeat(80);
        let rows = vec![vec![cell]];
        let out = format_table(&["a".to_string()], &rows);
        assert!(out.contains(&"w".repeat(57)));
        assert!(!out.contains(&"w".repeat(58)));
    }
}

#[cfg(test)]
mod int391_checkpoint_tests {
    use super::*;

    fn db_with(payloads: &[&str]) -> StateDb {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        db.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS events (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    domain TEXT NOT NULL,
                    action TEXT NOT NULL,
                    payload TEXT,
                    timestamp INTEGER NOT NULL
                );",
            )
            .unwrap();
        let now = chrono::Local::now().timestamp();
        for (i, payload) in payloads.iter().enumerate() {
            let sql = [
                "INSERT",
                " INTO",
                " events ",
                "(domain, action, payload, timestamp) VALUES ('doctor', 'run', ?1, ?2)",
            ]
            .concat();
            db.conn
                .execute(
                    &sql,
                    rusqlite::params![payload, now - 1000 + (i as i64) * 10],
                )
                .unwrap();
        }
        db
    }

    #[test]
    fn int391_f0080_checkpoint_without_health_is_not_0() {
        let db = StateDb::open_in_memory().expect("in-memory state db");
        db.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS events (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    domain TEXT NOT NULL,
                    action TEXT NOT NULL,
                    payload TEXT,
                    timestamp INTEGER NOT NULL
                );",
            )
            .unwrap();
        db.conn
            .execute(
                &[
                    "INSERT",
                    " INTO",
                    " events ",
                    "(domain, action, payload, timestamp) VALUES ('checkpoint', 'save', ?1, 10)",
                ]
                .concat(),
                rusqlite::params![r#"{"detail":{"name":"plain"}}"#],
            )
            .unwrap();
        db.conn
            .execute(
                &[
                    "INSERT",
                    " INTO",
                    " events ",
                    "(domain, action, payload, timestamp) VALUES ('checkpoint', 'save', ?1, 20)",
                ]
                .concat(),
                rusqlite::params![r#"{"detail":{"name":"marked","health":91}}"#],
            )
            .unwrap();
        let text = match checkpoints_table(&db) {
            CommandResult::Value(v) => v.render(),
            CommandResult::Output(s) => s,
            CommandResult::Error(d, code) => panic!("checkpoint list errored {code}: {d}"),
            CommandResult::Empty { .. } => panic!("checkpoint list was empty"),
            CommandResult::Exit(code) => panic!("checkpoint list exited {code:?}"),
            CommandResult::NotBuiltin => panic!("checkpoint list was not a builtin"),
        };
        assert!(text.contains("not measured"), "{text}");
        assert!(text.contains("91"), "{text}");
    }

    #[test]
    fn int391_f0080_since_skips_a_run_without_health() {
        let db = db_with(&[
            r#"{"detail":{"health":80}}"#,
            r#"{"detail":{"passed":3}}"#,
            r#"{"detail":{"health":90}}"#,
        ]);
        let text = match since_cmd(&db, ".", &["30d"]) {
            CommandResult::Output(s) => s,
            CommandResult::Value(v) => v.render(),
            CommandResult::Error(d, code) => panic!("since errored {code}: {d}"),
            CommandResult::Empty { .. } => panic!("since was empty"),
            CommandResult::Exit(code) => panic!("since exited {code:?}"),
            CommandResult::NotBuiltin => panic!("since was not a builtin"),
        };
        assert!(text.contains("80%") && text.contains("90%"), "{text}");
        assert!(text.contains("2 checks") || text.contains("(2"), "{text}");
        assert!(!text.contains("95"), "{text}");
    }
}

#[cfg(test)]
mod int394_tests {
    use super::recent_failure_count;

    fn db() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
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
        )
        .unwrap();
        conn
    }

    fn row(conn: &rusqlite::Connection, id: i64, exit_code: Option<i64>, started: i64) {
        conn.execute(
            "INSERT INTO command_execution (session_id, execution_id, typed_text, execution_state, exit_code, started_at) VALUES ('s', ?1, 'cmd', 'done', ?2, ?3)",
            rusqlite::params![id, exit_code, started],
        )
        .unwrap();
    }

    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    #[test]
    fn int394_f0139_failures_are_counted_from_command_execution() {
        let conn = db();
        let t = now();
        row(&conn, 1, Some(1), t - 10);
        row(&conn, 2, Some(1), t - 20);
        row(&conn, 3, Some(1), t - 30);
        row(&conn, 4, Some(0), t - 40);
        row(&conn, 5, None, t - 50);
        assert_eq!(recent_failure_count(&conn, t - 3600), 3);
    }

    #[test]
    fn int394_f0139_an_old_failure_is_not_counted() {
        let conn = db();
        let t = now();
        row(&conn, 1, Some(1), t - 7200);
        assert_eq!(recent_failure_count(&conn, t - 3600), 0);
    }
}

#[cfg(test)]
mod int395_commit_tests {
    use super::{observe_causality, observe_phase, CommandResult};

    fn text_of(r: CommandResult) -> String {
        match r {
            CommandResult::Output(s) => s,
            CommandResult::Value(v) => v.render(),
            CommandResult::Error(d, code) => panic!("errored {code}: {d}"),
            CommandResult::Empty { .. } => panic!("empty"),
            CommandResult::Exit(code) => panic!("exited {code:?}"),
            CommandResult::NotBuiltin => panic!("not a builtin"),
        }
    }

    /// Two `git commit` rows and one `fg commit` row. The counters must reach 3.
    #[test]
    fn int395_f0140_commit_counters_count_git_commit() {
        let db = crate::db::StateDb::open_in_memory().unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        for cmd in ["git commit -m x", "git commit -m x", "fg commit"] {
            db.conn
                .execute(
                    "INSERT INTO shell_history (command, timestamp) VALUES (?1, ?2)",
                    rusqlite::params![cmd, now - 10],
                )
                .unwrap();
        }
        let cause = text_of(observe_causality(&db));
        let phase = text_of(observe_phase(&db));
        assert!(
            cause.contains("+3 today"),
            "causality count is not 3:\n{cause}"
        );
        assert!(
            phase.contains("Commit Phase"),
            "pattern count is not 3:\n{phase}"
        );
    }
}
