//! INT-246 Pillar 1 -- safety_guard
//! Enforces confidence tier rules before command execution.
//! CHALLENGE level (0.9+) blocks dangerous commands and requires explicit approval.
//! Friday produces insight, not authority -- but some commands require a gate.

/// Check if a command is dangerous enough to require explicit human confirmation.
/// Returns Some(warning) if CHALLENGE level applies, None if safe to proceed.
/// Marks a warning the gate refuses on every door, without asking.
pub const FORBIDDEN: &str = "FORBIDDEN -- ";

/// AGENTS.md, Sudo. Runs before the deny, allow and safe lists, so no configured entry unlocks
/// it. `sudo rm` in any form is FORBIDDEN on every door; any other sudo is refused on `-c`,
/// where no human can be asked, and left alone at an interactive prompt. It errs toward
/// refusing: a false refusal costs one bash command, a false pass can cost the machine.
fn sudo_rule(cmd: &str, first_word: &str, dash_c: bool) -> Option<String> {
    if first_word != "sudo" && !first_word.ends_with("/sudo") {
        return None;
    }
    let shown: String = cmd.trim().chars().take(60).collect();
    let runs_rm = cmd
        .split(|c: char| c.is_whitespace() || "'\";&|()".contains(c))
        .filter(|t| !t.is_empty())
        .skip(1)
        .any(|t| t == "rm" || t.ends_with("/rm"));
    if runs_rm {
        return Some(format!(
            "{}sudo rm is never run through nsh: {}",
            FORBIDDEN, shown
        ));
    }
    if dash_c {
        return Some(format!("sudo through nsh -c: {}", shown));
    }
    None
}

pub fn check(cmd: &str, first_word: &str) -> Option<String> {
    let lower = cmd.to_lowercase();
    let trimmed = cmd.trim();
    if let Some(w) = sudo_rule(
        cmd,
        first_word,
        crate::IS_DASH_C.load(std::sync::atomic::Ordering::SeqCst),
    ) {
        return Some(w);
    }
    // Check first word only -- never match on arguments or paths.
    // INT-195: derive it through the CANONICAL quote-aware command_word(), never
    // split_whitespace().next(). The old derivation read `"rm" -rf /` as `"rm`, which
    // matched no deny entry, no allow entry, no safe entry, and failed the
    // `first_word == "rm"` test -- so the gate stayed silent while the executor, which
    // IS quote-aware, ran rm. Proven on gen 432 before the fix: the unquoted form was
    // CHALLENGED and blocked, the quoted form produced no guard output at all.
    // The first-word-only design is deliberate and unchanged; only the instrument moved.
    // INT-196 M5: THE WORD ARRIVES DERIVED. This called command_word, which calls tokenize --
    // a second tokenizer running ahead of the scanner, inside the highest-stakes consumer in the
    // shell. The caller now supplies the word from the PARSED line, so this file performs no
    // tokenization at all and the property is provable by grep rather than by reading.
    //
    // THE LINE IS STILL TAKEN, and that is not a compromise. The rules below read the whole line
    // for things a word cannot answer -- a -rf flag, a drop table clause, a /tmp target -- and the
    // warning text quotes what the user typed. What moved is the DERIVATION, which is the thing
    // this intent is about. The first-word-only design is unchanged.
    // INT-134: user-managed command allow/deny lists (DB-backed, managed via `guard`).
    // Deny is checked FIRST and wins over everything (even the static safe list below).
    // Allow is checked next -- an explicitly vetted command skips the guard. Both match
    // on first_word only, consistent with the rest of this module (never args/paths).
    // ⚠️ THE TWO LISTS FAIL IN OPPOSITE DIRECTIONS, which is why they read the same answer
    // differently. An UNREADABLE list used to be indistinguishable from an EMPTY one -- both
    // returned false -- and that is safe for allow and unsafe for deny:
    //   allow, undetermined -> heuristics still run, which is MORE caution. Silence is correct.
    //   deny,  undetermined -> a word you explicitly banned is judged by heuristics alone, and
    //                          if none match it runs. Silence there is the defect.
    match guard_list_contains("deny", first_word) {
        Some(true) => {
            return Some(format!(
                "Denylisted command (user guard): {}",
                trimmed.chars().take(60).collect::<String>()
            ));
        }
        Some(false) => {}
        None => {
            // Not a challenge: the user cannot fix an unreadable database mid-command, and a
            // prompt they must answer every line is the loud-shell failure. Observable instead
            // -- NSH_OBSERVE=guard answers "is my deny list actually being consulted".
            crate::observe::emit(crate::observe::Event {
                level: crate::observe::Level::Warn,
                target: crate::observe::Target::Guard,
                message: "deny-list-unreadable",
                fields: &[("word", first_word.to_string())],
            });
        }
    }
    if guard_list_contains("allow", first_word) == Some(true) {
        return None;
    }
    // Safe commands -- nsh builtins and Project 0 tools never trigger guard.
    //
    // ⚠️ THIS CATEGORY OUTRANKS EVERY HEURISTIC BELOW. A word here returns None before any
    // pattern runs, so a rule written for a command in this list is unreachable by
    // construction. `git reset --hard` had such a rule and it was deleted rather than
    // resurrected -- see the note where it used to be.
    let safe = [
        "fg",
        "zg",
        "core",
        "python3",
        "python",
        "cargo",
        "git",
        "deploy",
        "cistart",
        "cicomplete",
        "intent",
        "zero-docs",
        "docs",
        "cat",
        "echo",
        "grep",
        "sed",
        "awk",
        "curl",
        "ls",
        "cd",
    ];
    if safe.contains(&first_word) {
        return None;
    }

    // rm -rf on non-temp paths -- high risk
    // INT-372: judged per target. The scratch escape was any "/tmp/", "/tmp ", "target/" or
    // "./target" anywhere in the line, so `rm -rf /tmp/x /real/dir` and `rm -rf /real/dir # /tmp/`
    // passed. Now every target must resolve under /tmp or a target dir, and `rm -r -f`,
    // `rm --recursive --force`, `env rm -rf`, `xargs rm -rf` and `find -delete` are read too.
    if recursive_delete_is_risky(cmd, first_word) {
        return Some(format!(
            "Destructive remove: {}",
            trimmed.chars().take(60).collect::<String>()
        ));
    }

    // SQL DROP TABLE -- only trigger when running sqlite3 directly
    if (first_word == "sqlite3")
        && (lower.contains("drop table") || lower.contains("drop database"))
    {
        return Some(format!(
            "Destructive SQL: {}",
            trimmed.chars().take(60).collect::<String>()
        ));
    }

    // Direct state.db DELETE -- only sqlite3 direct calls
    if first_word == "sqlite3" && lower.contains("state.db") && lower.contains("delete from") {
        return Some(format!(
            "Deleting from state.db: {}",
            trimmed.chars().take(60).collect::<String>()
        ));
    }

    // dd -- low level disk operations
    if first_word == "dd" {
        return Some(format!(
            "Low-level disk operation: {}",
            trimmed.chars().take(60).collect::<String>()
        ));
    }

    // mkfs -- filesystem formatting
    if first_word.starts_with("mkfs") {
        return Some(format!(
            "Filesystem format: {}",
            trimmed.chars().take(60).collect::<String>()
        ));
    }

    // ⚠️ THE `git reset --hard` RULE WAS HERE AND IS DELETED, not disabled. `git` sits in the
    // safe list above, which returns before this line, so the rule had never fired -- a gate
    // that cannot fail, in the file where that matters most.
    //
    // DELETED RATHER THAN MADE REACHABLE, and the cost decided it. Taking git out of safe puts
    // every gp, gc and fg done through the heuristics to catch one pattern whose entire purpose
    // is discarding work deliberately -- and which has the reflog behind it. A challenge answered
    // yes every time is the loud-shell failure the philosophy names.
    //
    // ⭐ AND IT MAY HAVE BEEN THE WRONG SUBCOMMAND ANYWAY. `git clean -xfd` removes untracked
    // files with no reflog and is equally unguarded. If any git verb earns a gate it is that one,
    // and it needs git out of safe -- a decision with a stated cost, not a revived dead branch.
    //
    // ⭐ PROVEN DEAD THE HARD WAY. This rule was verified unreachable by running
    // `nsh -c 'git reset --hard'` -- which ran ungated, exactly as predicted, and discarded the
    // uncommitted edit that had just deleted it. The guard was right: that command means discard,
    // and it was typed deliberately. Check `git status` before proving a destructive command is
    // unguarded.
    // chmod -R on sensitive paths
    if first_word == "chmod" && lower.contains("-r") && lower.contains("/etc") {
        return Some(format!(
            "Recursive chmod on /etc: {}",
            trimmed.chars().take(60).collect::<String>()
        ));
    }

    None
}

// -- INT-372: a recursive force delete, judged by what it would remove ----------------------
//
// THE WORD STILL ARRIVES DERIVED, as the note in check() says: first_word comes from the caller.
// What is new is that the ARGUMENTS of a recursive delete are read as words, with the canonical tokenizer
// (commands::tokenize) on the first simple command (simple_commands_in), because a substring
// of the line cannot say which target a "/tmp/" belongs to. Nothing else here tokenizes.

/// INT-372: true when an rm argument vector asks for recursive and force, gathered across
/// arguments. Moved here from exec.rs blocks_catastrophic_rm so the guard and preexec read
/// flags one way. A long option may be any prefix GNU rm accepts (`--rec`, `--for`).
pub(crate) fn rm_is_recursive_force(args: &[String]) -> bool {
    let mut recursive = false;
    let mut force = false;
    for arg in args {
        // A flag-shaped argument only. `--` ends option parsing, and a bare `-` is stdin.
        if !arg.starts_with('-') || arg == "--" || arg == "-" {
            continue;
        }
        // SHORT options are a bundle of letters; LONG options are a name. Scanning letters in a
        // long option would make `--verbose` (it has an r) read as recursive.
        if let Some(name) = arg.strip_prefix("--") {
            let name = name.split('=').next().unwrap_or(name);
            recursive |= !name.is_empty() && "recursive".starts_with(name);
            force |= !name.is_empty() && "force".starts_with(name);
        } else {
            let letters = arg.trim_start_matches('-');
            recursive |= letters.contains('r') || letters.contains('R');
            force |= letters.contains('f');
        }
    }
    recursive && force
}

/// INT-372: the operands of an rm argument vector: every word that is not an option, and
/// every word after `--`.
pub(crate) fn rm_operands(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut options_done = false;
    for a in args {
        if !options_done && a == "--" {
            options_done = true;
        } else if options_done || !a.starts_with('-') || a == "-" {
            out.push(a.clone());
        }
    }
    out
}

/// INT-372: where an operand points. `lexical` is the path with `.` and `..` folded;
/// `canonical` is what the kernel would reach: the parent resolved through symlinks, then the
/// last name (an rm of a symlink removes the link), or the whole path for a trailing `/`.
pub(crate) struct Resolved {
    pub lexical: std::path::PathBuf,
    pub canonical: std::path::PathBuf,
}

/// INT-372: resolve one operand the way the command would: `~` and `~/` from HOME, a relative
/// path against `cwd`. `literal` is true when the word is already expanded (preexec's argv).
/// When it is not (the guard reads the line as typed), a word whose meaning only the shell
/// knows -- a `$`, a backquote, a backslash, a brace, `~user`, or a glob before the last
/// name -- is None: unknown, never scratch.
pub(crate) fn resolve_operand(
    op: &str,
    cwd: &std::path::Path,
    home: Option<&std::path::Path>,
    literal: bool,
) -> Option<Resolved> {
    use std::path::{Component, Path, PathBuf};
    if op.is_empty() {
        return None;
    }
    if !literal {
        if op.contains(['$', '`', '\\', '{', '}']) {
            return None;
        }
        let names: Vec<&str> = op.split('/').collect();
        if names[..names.len() - 1]
            .iter()
            .any(|n| n.contains(['*', '?', '[']))
        {
            return None;
        }
    }
    let path = if op == "~" {
        home?.to_path_buf()
    } else if let Some(rest) = op.strip_prefix("~/") {
        home?.join(rest)
    } else if op.starts_with('~') && !literal {
        return None;
    } else {
        PathBuf::from(op)
    };
    let joined = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    let mut lexical = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other.as_os_str()),
        }
    }
    let last = Path::new(op).components().next_back();
    let whole = op.ends_with('/') || matches!(last, Some(Component::ParentDir | Component::CurDir));
    let canonical = if whole {
        std::fs::canonicalize(&joined).ok()
    } else {
        joined
            .parent()
            .zip(joined.file_name())
            .and_then(|(dir, name)| std::fs::canonicalize(dir).ok().map(|d| d.join(name)))
    }
    .unwrap_or_else(|| lexical.clone());
    Some(Resolved { lexical, canonical })
}

/// INT-372: the old escape, per target. A target is scratch when it is SPELLED the way the old
/// line check accepted ("/tmp/" or a name ending in "/tmp"; "target/" or "./target") AND it
/// resolves there: strictly under /tmp, or at or under a directory named `target`. So no
/// target is excused that main asked about, and a spelling that resolves elsewhere
/// (`./tmp/x`, `target/../src`, `/tmp/../home`) is no longer excused.
fn is_scratch(op: &str, r: &Resolved) -> bool {
    let tmp = std::path::Path::new("/tmp");
    let tmp_canonical = std::fs::canonicalize(tmp).unwrap_or_else(|_| tmp.to_path_buf());
    let under_tmp = (op.contains("/tmp/") || op.ends_with("/tmp"))
        && r.canonical.starts_with(&tmp_canonical)
        && r.canonical != tmp_canonical;
    let in_target = (op.contains("target/") || op.starts_with("./target"))
        && r.canonical.components().any(|c| c.as_os_str() == "target");
    under_tmp || in_target
}

/// INT-372: true when there is at least one target and every target is scratch.
///
/// `missing_only` is for `env rm` and `find -delete`. A direct rm of a scratch target that
/// EXISTS is still stopped, by exec.rs Safety Rule 4 (DELETE, refused on `-c`), but that rule
/// reads rm's own argv and never meets a delete run by env or find. So for those two an
/// existing target, or one whose last name is a glob, is not excused here and the guard
/// judges it; a missing one is excused as before.
fn all_scratch(operands: &[String], cwd: Option<&std::path::Path>, missing_only: bool) -> bool {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    !operands.is_empty()
        && operands.iter().all(|op| {
            let op_cwd = match cwd {
                Some(c) => c,
                // No known directory: only an absolute path can be judged.
                None if op.starts_with('/') => std::path::Path::new("/"),
                None => return false,
            };
            resolve_operand(op, op_cwd, home.as_deref(), false).is_some_and(|r| {
                let maybe_there =
                    op.contains(['*', '?', '[']) || r.lexical.symlink_metadata().is_ok();
                is_scratch(op, &r) && !(missing_only && maybe_there)
            })
        })
}

/// INT-372: the line with an unquoted `#` comment removed. A `#` starts a comment only at the
/// start of a word, as in sh; inside quotes or a word (`a#b`) it is text.
fn strip_comment(line: &str) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut word_start = true;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' && q == '"' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == q {
                quote = None;
            }
            word_start = false;
            continue;
        }
        if c == '#' && word_start {
            break;
        }
        out.push(c);
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
            word_start = false;
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
        }
        word_start = c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')');
    }
    out
}

/// INT-372: the words of the first simple command of `line`, comment removed, with leading
/// `NAME=value` words and redirects (`>f`, `2> f`, `<f`) taken out.
fn first_command_words(line: &str) -> Vec<String> {
    let text = strip_comment(&line.replace('\t', " "));
    let first = crate::simple_commands_in(&text)
        .into_iter()
        .next()
        .map(|(t, _)| t)
        .unwrap_or(text);
    let mut words = Vec::new();
    let mut skip_next = false;
    for w in crate::commands::tokenize(&first) {
        if skip_next {
            skip_next = false;
            continue;
        }
        let op = w.trim_start_matches(|c: char| c.is_ascii_digit());
        let op = op.strip_prefix('&').unwrap_or(op);
        if op.starts_with(['<', '>']) {
            // `>` alone takes the next word as its file; `>f` carries it.
            skip_next = op.trim_start_matches(['<', '>', '&', '|']).is_empty();
            continue;
        }
        let assignment = words.is_empty()
            && w.split_once('=').is_some_and(|(n, _)| {
                !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        if !assignment {
            words.push(w);
        }
    }
    words
}

/// INT-372: the base name a command word runs, the way main.rs policy_identity reads it.
fn base_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// INT-372: does this line run a recursive force delete that is not wholly scratch?
/// `first_word` is the caller's policy identity of the line's command word.
fn recursive_delete_is_risky(cmd: &str, first_word: &str) -> bool {
    if !matches!(first_word, "rm" | "env" | "xargs" | "find") {
        return false;
    }
    let words = first_command_words(cmd);
    let cwd = std::env::current_dir().ok();
    // words[0] is the command word; when it cannot be found, fall back to the old reading.
    let Some(rest) = words.split_first().map(|(_, r)| r) else {
        let lower = cmd.to_lowercase();
        return first_word == "rm" && (lower.contains("-rf") || lower.contains("-fr"));
    };
    // The old substring test, on this command's own words: a later `; rm -rf` is judged as
    // its own segment.
    let lower = rest.join(" ").to_lowercase();
    match first_word {
        "rm" => {
            // The old substring test is kept beside the flag reading, so nothing main asked
            // about stops being asked.
            let rf = rm_is_recursive_force(rest) || lower.contains("-rf") || lower.contains("-fr");
            rf && !all_scratch(&rm_operands(rest), cwd.as_deref(), false)
        }
        "env" => {
            // env [-i] [-0] [-v] [-u NAME] [-C DIR] [-S STRING] [NAME=value]... rm ...
            // -C moves the directory, so relative targets are unknown; -S splits its string
            // into the words that run. Any other option is skipped and also makes relative
            // targets unknown.
            let mut list: Vec<String> = rest.to_vec();
            let mut i = 0;
            let mut plain = true;
            while let Some(w) = list.get(i).cloned() {
                let split = if w == "-S" || w == "--split-string" {
                    list.get(i + 1).cloned().map(|s| (s, i + 2))
                } else if let Some(s) = w.strip_prefix("--split-string=") {
                    Some((s.to_string(), i + 1))
                } else if w.starts_with("-S") && w.len() > 2 {
                    Some((w[2..].to_string(), i + 1))
                } else {
                    None
                };
                if let Some((text, next)) = split {
                    let mut words = crate::commands::tokenize(&text);
                    words.extend(list.get(next..).unwrap_or_default().iter().cloned());
                    list = words;
                    i = 0;
                    plain = false;
                    continue;
                }
                if matches!(w.as_str(), "-u" | "--unset" | "-C" | "--chdir") {
                    plain &= w == "-u" || w == "--unset";
                    i += 2;
                    continue;
                }
                let assignment = w
                    .split_once('=')
                    .is_some_and(|(n, _)| !n.is_empty() && !n.starts_with('-'));
                if assignment || w == "-" {
                    i += 1;
                    continue;
                }
                if w.starts_with('-') {
                    let known = matches!(
                        w.as_str(),
                        "-i" | "-0" | "-v" | "--ignore-environment" | "--null" | "--debug"
                    ) || w.starts_with("--unset=")
                        || (w.starts_with("-u") && w.len() > 2);
                    plain &= known;
                    i += 1;
                    continue;
                }
                break;
            }
            match list.get(i) {
                Some(w) if base_name(w) == "rm" => {
                    let args = &list[i + 1..];
                    rm_is_recursive_force(args)
                        && !all_scratch(
                            &rm_operands(args),
                            if plain { cwd.as_deref() } else { None },
                            true,
                        )
                }
                _ => false,
            }
        }
        "xargs" => {
            // xargs adds words read from stdin, so the targets are never known here.
            let mut i = 0;
            while let Some(w) = rest.get(i) {
                if !w.starts_with('-') {
                    break;
                }
                let takes_next = matches!(
                    w.as_str(),
                    "-a" | "-d" | "-E" | "-I" | "-L" | "-n" | "-P" | "-s"
                );
                i += if takes_next { 2 } else { 1 };
            }
            match rest.get(i) {
                Some(w) if base_name(w) == "rm" => rm_is_recursive_force(&rest[i + 1..]),
                _ => false,
            }
        }
        _ => {
            // find [-H|-L|-P] [-D x] [-Olevel] [start...] expression. It deletes with -delete,
            // or with -exec/-execdir/-ok/-okdir running a recursive force rm. The starts are
            // the targets, `.` when none is given.
            let mut i = 0;
            while let Some(w) = rest.get(i) {
                match w.as_str() {
                    "-H" | "-L" | "-P" => i += 1,
                    "-D" => i += 2,
                    o if o.starts_with("-O") => i += 1,
                    _ => break,
                }
            }
            let mut starts = Vec::new();
            while let Some(w) = rest.get(i) {
                if w.starts_with('-') || w == "(" || w == "!" || w == "," {
                    break;
                }
                starts.push(w.clone());
                i += 1;
            }
            let expr = &rest[i..];
            let deletes = expr.iter().enumerate().any(|(k, w)| {
                w == "-delete"
                    || (matches!(w.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")
                        && expr.get(k + 1).is_some_and(|c| base_name(c) == "rm")
                        && rm_is_recursive_force(&expr[k + 2..]))
            });
            if starts.is_empty() {
                starts.push(".".to_string());
            }
            deletes && !all_scratch(&starts, cwd.as_deref(), true)
        }
    }
}

/// INT-134: read the user-managed guard allow/deny list from state.db.
/// Returns true if `word` is present with the given kind ("allow" or "deny").
/// Opens the db read-only itself so check()'s signature stays unchanged. Best-effort:
/// any error -> false (fail-open for allow, fail-safe for deny is handled by the caller
/// order -- deny miss just falls through to the normal heuristics).
/// `None` means COULD NOT DETERMINE -- not "absent".
///
/// This returned bool, so an unreadable database and an empty list were the same answer. There
/// were two ways to reach it: the open at the top, and a query error swallowed by unwrap_or(0).
/// The callers want opposite things from that state, so the function stopped deciding for them.
///
/// Same shape as Status::Unknown in the doctor and Verdict::Unknown in zero-gate: a thing that
/// could not be measured is its own outcome, never a clean one.
fn guard_list_contains(kind: &str, word: &str) -> Option<bool> {
    guard_list_contains_at(
        std::path::Path::new(&zero_core::paths::state_db()),
        kind,
        word,
    )
}

fn guard_list_contains_at(db: &std::path::Path, kind: &str, word: &str) -> Option<bool> {
    if word.is_empty() {
        return Some(false);
    }
    let conn = match zero_core::state_db::open_at(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(c) => c,
        Err(_) => return None,
    };
    let present: i64 = match conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'nsh_guard_list'",
        [],
        |r| r.get(0),
    ) {
        Ok(n) => n,
        Err(_) => return None,
    };
    if present == 0 {
        return Some(false);
    }
    conn.query_row(
        "SELECT COUNT(*) FROM nsh_guard_list WHERE kind = ?1 AND word = ?2",
        rusqlite::params![kind, word],
        |r| r.get::<_, i64>(0),
    )
    .ok()
    .map(|c| c > 0)
}

/// Display the CHALLENGE gate and wait for explicit confirmation.
/// Returns true if the human approved, false if blocked.
pub fn challenge_gate(warning: &str) -> bool {
    if warning.starts_with(FORBIDDEN) {
        eprintln!();
        eprintln!(
            "  REFUSED -- nothing was run. nsh never runs this, on any door, and does not ask."
        );
        eprintln!("  -> {}", warning);
        eprintln!("  Never sudo rm (AGENTS.md, Sudo).");
        crate::observe::emit(crate::observe::Event {
            level: crate::observe::Level::Info,
            target: crate::observe::Target::Guard,
            message: "refused-forbidden",
            fields: &[("warning", warning.to_string())],
        });
        return false;
    }
    // ⭐ `-c` REFUSES RATHER THAN ASKS, and the alternative is worse than it looks.
    //
    // This reads stdin for the word yes. Through `-c`, stdin belongs to the CALLER -- a pipe, a
    // file, a closed descriptor. Asking a question into that is not asking anyone: EOF trims to
    // an empty string, which already returns false. So the door was ALREADY blocking closed,
    // by accident, after printing a prompt nobody could answer.
    //
    // Worse, a piped `yes` on the next line would ANSWER a challenge the caller never saw.
    //
    // Deliberate now: name the refusal, do not prompt, return false. And write to STDERR --
    // stdout belongs to the program on this door, which is what keeps `nsh -c 'echo hi' | wc -l`
    // answering 1.
    if crate::IS_DASH_C.load(std::sync::atomic::Ordering::SeqCst) {
        eprintln!();
        eprintln!("  \u{26a0} REFUSED -- this needs a human, and `-c` has no one to ask");
        eprintln!("  \u{2192} {}", warning);
        eprintln!("  Run it at an interactive prompt if you meant it.");
        // Same instrument, the other door. A refusal nobody could answer is still a decision
        // the guard made, and `NSH_OBSERVE=guard nsh -c ...` should say so.
        crate::observe::emit(crate::observe::Event {
            level: crate::observe::Level::Info,
            target: crate::observe::Target::Guard,
            message: "refused-no-tty",
            fields: &[("warning", warning.to_string())],
        });
        return false;
    }
    println!();
    println!(
        "  {} CHALLENGE -- Friday requires explicit approval",
        "\u{26a0}"
    );
    println!("  {} {}", "\u{2192}".to_string(), warning);
    println!(
        "  {} Confidence: CHALLENGE tier (0.9+)",
        "\u{1f332}".to_string()
    );
    println!();
    print!("  Type 'yes' to proceed, anything else to abort: ");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let mut input = String::new();
    std::io::stdin().read_line(&mut input).unwrap_or(0);
    let approved = input.trim() == "yes";
    // ⭐ THE FIRST RECORD THIS GATE HAS EVER KEPT. It has been stopping commands since April and
    // logging nothing: no event, no history row, nothing saying a human was asked or what they
    // answered. So nobody can say how often it fires, on what, or whether anyone types yes --
    // and after widening it to a second door there is no BASELINE to compare against.
    //
    // ⚠️ THIS IS AN INSTRUMENT, NOT A RECORD. observe::emit is silent unless NSH_OBSERVE is set,
    // so `NSH_OBSERVE=guard` answers what the guard is doing while you watch. NOTHING
    // ACCUMULATES. A persistent count of every challenge is a different thing and it belongs to
    // the history model INT-191 owns -- inventing a table here would be a second owner of shell
    // events, which is the defect this codebase keeps finding.
    crate::observe::emit(crate::observe::Event {
        level: crate::observe::Level::Info,
        target: crate::observe::Target::Guard,
        message: if approved { "approved" } else { "blocked" },
        fields: &[("warning", warning.to_string())],
    });
    if approved {
        println!(
            "  {} Proceeding with explicit approval.",
            "\u{2705}".to_string()
        );
    } else {
        println!(
            "  {} Command blocked by Friday safety guard.",
            "\u{274c}".to_string()
        );
    }
    println!();
    approved
}

#[cfg(test)]
mod sudo_rule_tests {
    use super::*;

    #[test]
    fn sudo_rm_is_forbidden_on_both_doors_in_every_form() {
        let lines = [
            "sudo rm /x",
            "sudo rm -rf /",
            "sudo  rm /x",
            "sudo -u root rm /x",
            "sudo -- rm /x",
            "sudo /usr/bin/rm /x",
            "sudo sh -c 'rm -rf /x'",
            "sudo true; rm /x",
        ];
        for line in lines {
            for dash_c in [false, true] {
                let w = sudo_rule(line, "sudo", dash_c);
                assert!(
                    w.as_deref().is_some_and(|w| w.starts_with(FORBIDDEN)),
                    "{line:?} dash_c={dash_c}: {w:?}"
                );
            }
        }
    }

    #[test]
    fn any_sudo_is_refused_on_dash_c_and_left_alone_interactively() {
        let w = sudo_rule("sudo pacman -Syu", "sudo", true);
        assert!(
            w.as_deref().is_some_and(|w| !w.starts_with(FORBIDDEN)),
            "{w:?}"
        );
        assert_eq!(sudo_rule("sudo pacman -Syu", "sudo", false), None);
    }

    #[test]
    fn a_line_that_is_not_sudo_is_not_a_sudo_matter() {
        assert_eq!(sudo_rule("rm file.txt", "rm", true), None);
        assert_eq!(sudo_rule("echo sudo rm", "echo", false), None);
        assert_eq!(sudo_rule("sudoku rm", "sudoku", true), None);
    }
}

#[cfg(test)]
mod int372 {
    //! INT-372: nsh safety, truth-pass findings 1 to 5. The first four tests were G1 and fail on
    //! main 6cff549c; the rest test the helpers G2 adds. The -c DELETE refusal is tested on its
    //! pure part in exec.rs and proved end to end at G3: preexec reads the real stdin.
    use super::{
        check, first_command_words, is_scratch, resolve_operand, rm_is_recursive_force,
        rm_operands, strip_comment,
    };
    use std::path::{Path, PathBuf};

    fn words(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// check() reads the guard allow and deny lists from state.db first. A ZERO_STATE_DB that
    /// does not exist makes both lookups answer "could not read" (open_at refuses an absent file
    /// and creates nothing), so the rules under test decide, and no database is opened.
    fn with_no_state_db<T>(f: impl FnOnce() -> T) -> T {
        let _env = crate::test_env::lock();
        let saved = std::env::var_os("ZERO_STATE_DB");
        std::env::set_var("ZERO_STATE_DB", "/nonexistent-int372/state.db");
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        match saved {
            Some(v) => std::env::set_var("ZERO_STATE_DB", v),
            None => std::env::remove_var("ZERO_STATE_DB"),
        }
        out.unwrap_or_else(|e| std::panic::resume_unwind(e))
    }

    #[test]
    fn int372_a_scratch_looking_word_does_not_excuse_another_target() {
        with_no_state_db(|| {
            for line in [
                "rm -rf /tmp/int372-none /int372-victim/v",
                "rm -rf /tmp/int372-none/ /int372-victim/v",
                "rm -rf ./target /int372-victim/v",
                "rm -rf /int372-victim/v # /tmp/",
                "rm -rf /tmp/../int372-victim/v",
                "rm -rf /tmp/int372-none engine",
                "rm -rf target/../../int372-victim",
            ] {
                assert!(check(line, "rm").is_some(), "not judged: {line}");
            }
            // Unchanged: a target that is really under /tmp or ./target, alone, is not asked.
            for line in [
                "rm -rf /tmp/int372-none",
                "rm -rf /tmp/int372-a /tmp/int372-b",
                "rm -rf ./target",
                "rm -rf target/debug",
            ] {
                assert!(check(line, "rm").is_none(), "asked: {line}");
            }
        });
    }

    #[test]
    fn int372_every_measured_spelling_of_a_recursive_delete_is_judged() {
        with_no_state_db(|| {
            for (line, word) in [
                ("rm -r -f /int372-victim/v", "rm"),
                ("rm --recursive --force /int372-victim/v", "rm"),
                ("rm -R --force /int372-victim/v", "rm"),
                ("env rm -rf /int372-victim/v", "env"),
                ("xargs rm -rf", "xargs"),
                ("find /int372-victim/v -delete", "find"),
            ] {
                assert!(check(line, word).is_some(), "not judged: {line}");
            }
            // Unchanged: not a recursive force delete.
            for (line, word) in [
                ("rm /int372-victim/file", "rm"),
                ("rm -f /int372-victim/file", "rm"),
                ("find /int372-victim -name x", "find"),
                ("env FOO=1 ls", "env"),
                ("xargs echo", "xargs"),
            ] {
                assert!(check(line, word).is_none(), "asked: {line}");
            }
        });
    }

    #[test]
    fn int372_a_config_line_with_an_accent_near_byte_40_does_not_panic() {
        let _env = crate::test_env::lock();
        let path =
            std::env::temp_dir().join(format!("nsh-int372-config-{}.nsh", std::process::id()));
        std::fs::write(&path, format!("{}\u{e9}yyyy\n", "x".repeat(39))).expect("scratch config");
        let saved = std::env::var_os("NSH_CONFIG");
        std::env::set_var("NSH_CONFIG", &path);
        let out = std::panic::catch_unwind(crate::config::validate);
        match saved {
            Some(v) => std::env::set_var("NSH_CONFIG", v),
            None => std::env::remove_var("NSH_CONFIG"),
        }
        let _ = std::fs::remove_file(&path);
        let errors = out.expect("validate panicked").expect("config read");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("unknown directive"), "{errors:?}");
    }

    #[test]
    fn int372_export_and_unset_of_a_name_the_environment_refuses_do_not_panic() {
        let _env = crate::test_env::lock();
        for line in [
            "export =x",
            "export  =x",
            "export ==",
            "unset =",
            "unset A=B",
        ] {
            let db = crate::db::StateDb::open_in_memory().expect("in-memory db");
            let mut e = crate::engine::Engine::new(db, "/tmp".to_string(), Vec::new());
            let taken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let t = if line.starts_with("export") {
                    e.try_export(line)
                } else {
                    e.try_unset(line)
                };
                t.is_some()
            }));
            assert_eq!(taken.ok(), Some(true), "panicked or not taken: {line}");
            assert_eq!(e.last_exit(), Some(1), "{line}");
        }
    }

    #[test]
    fn int372_rm_flags_and_operands_are_read_as_words() {
        for args in [
            &["-rf"][..],
            &["-r", "-f"],
            &["-fR"],
            &["--recursive", "--force"],
            &["--rec", "--for"],
            &["-R", "--force"],
        ] {
            assert!(rm_is_recursive_force(&words(args)), "{args:?}");
        }
        for args in [
            &["-f"][..],
            &["-r"],
            &["--verbose", "--force"],
            &["--", "x"],
        ] {
            assert!(!rm_is_recursive_force(&words(args)), "{args:?}");
        }
        assert_eq!(
            rm_operands(&words(&["-rf", "a", "--", "-b", "-"])),
            words(&["a", "-b", "-"])
        );
    }

    #[test]
    fn int372_an_operand_resolves_the_way_the_kernel_does() {
        let base = std::env::temp_dir().join(format!("nsh-int372-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("real/inner")).expect("scratch");
        std::os::unix::fs::symlink(base.join("real/inner"), base.join("link")).expect("link");
        let canon = std::fs::canonicalize(&base).expect("canon");
        let r = resolve_operand("link/../x", &base, None, true).expect("resolves");
        assert_eq!(r.lexical, base.join("x"));
        assert_eq!(r.canonical, canon.join("real/x"));
        let r = resolve_operand("link", &base, None, true).expect("resolves");
        assert_eq!(r.canonical, canon.join("link"));
        let r = resolve_operand("link/", &base, None, true).expect("resolves");
        assert_eq!(r.canonical, canon.join("real/inner"));
        let home = Path::new("/int372-home");
        let r = resolve_operand("~/a", &base, Some(home), false).expect("resolves");
        assert_eq!(r.lexical, PathBuf::from("/int372-home/a"));
        for unknown in [
            "$X/a",
            "`pwd`",
            "a\\b",
            "/tmp/{a,b}",
            "/tmp/*/../a",
            "~bob/a",
        ] {
            assert!(
                resolve_operand(unknown, &base, Some(home), false).is_none(),
                "{unknown}"
            );
        }
        assert!(resolve_operand("/tmp/a*", &base, None, false).is_some());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn int372_scratch_is_where_a_target_resolves_not_how_it_is_spelled() {
        let at = |op: &str, cwd: &str| {
            let r = resolve_operand(op, Path::new(cwd), None, false).expect("resolves");
            is_scratch(op, &r)
        };
        assert!(at("/tmp/int372-none", "/"));
        assert!(at("/tmp/int372-none/", "/"));
        assert!(at("target/debug", "/int372-w"));
        assert!(at("./target", "/int372-w"));
        assert!(!at("/tmp", "/"));
        assert!(!at("./tmp/x", "/int372-w"));
        assert!(!at("/tmp/../int372-victim", "/"));
        assert!(!at("target/../src", "/int372-w"));
        assert!(!at("./targetx", "/int372-w"));
        // A symlink in /tmp that points elsewhere: the link itself is scratch, its contents
        // (a trailing slash) and a path through it are not.
        let link = PathBuf::from(format!("/tmp/nsh-int372-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        let away = std::env::current_dir().expect("cwd");
        std::os::unix::fs::symlink(&away, &link).expect("link");
        let l = link.display().to_string();
        assert!(at(&l, "/"));
        assert!(!at(&format!("{l}/"), "/"));
        assert!(!at(&format!("{l}/../x"), "/"));
        let _ = std::fs::remove_file(&link);
    }

    #[test]
    fn int372_a_comment_redirect_or_later_command_is_not_a_target() {
        assert_eq!(strip_comment("rm -rf a # /tmp/"), "rm -rf a ");
        assert_eq!(strip_comment("echo '#x' a#b # c"), "echo '#x' a#b ");
        assert_eq!(
            first_command_words("FOO=1 rm -rf a 2> /tmp/x b >/tmp/y; rm -rf /tmp/z"),
            words(&["rm", "-rf", "a", "b"])
        );
    }

    #[test]
    fn int372_find_env_and_xargs_are_judged_by_the_rm_or_delete_they_run() {
        with_no_state_db(|| {
            for (line, word) in [
                ("find /int372-victim -exec rm -rf {} +", "find"),
                ("find . -name y -delete", "find"),
                ("env -C /tmp rm -rf x", "env"),
                ("env FOO=1 /bin/rm -rf /int372-victim", "env"),
                ("env -u HOME rm --recursive --force /int372-victim", "env"),
                ("env -S 'rm -rf' /int372-victim", "env"),
                ("xargs -0 -n 1 rm -rf", "xargs"),
                ("xargs -I {} /bin/rm -r -f {}", "xargs"),
            ] {
                assert!(check(line, word).is_some(), "not judged: {line}");
            }
            for (line, word) in [
                ("find /tmp/int372-none -delete", "find"),
                ("find /tmp/int372-none -exec rm -rf {} +", "find"),
                ("find /int372-victim -exec rm {} +", "find"),
                ("env -i rm -rf /tmp/int372-none", "env"),
                ("env -C /int372-w rm -rf /tmp/int372-none", "env"),
                ("xargs -I {} echo {}", "xargs"),
                // The door reads the first command; a later `; rm -rf` is judged as its own
                // segment by guard_segment, as on main.
                ("rm x; rm -rf /int372-victim", "rm"),
            ] {
                assert!(check(line, word).is_none(), "asked: {line}");
            }
        });
    }

    #[test]
    fn int372_env_rm_and_find_delete_of_an_existing_tmp_path_are_judged() {
        // Laptop G4 F4c and F4e at d379b8eb: both exited 0 and removed an existing dir under
        // /tmp, which a direct rm -rf of the same path does not (Safety Rule 4 in exec.rs).
        let base = PathBuf::from(format!("/tmp/nsh-int372-envfind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("v/inner")).expect("scratch");
        let b = base.display().to_string();
        let out = with_no_state_db(|| {
            for (line, word) in [
                (format!("env rm -rf {b}/v"), "env"),
                (format!("env /bin/rm -rf {b}/v"), "env"),
                (format!("env -i rm -r -f {b}/v"), "env"),
                (format!("env rm -rf {b}/v*"), "env"),
                (format!("find {b}/v -delete"), "find"),
                (format!("find {b} -name v -delete"), "find"),
                (format!("find {b}/v -exec rm -rf {{}} +"), "find"),
                (format!("find /tmp/int372-none {b}/v -delete"), "find"),
            ] {
                assert!(check(&line, word).is_some(), "not judged: {line}");
            }
            for (line, word) in [
                // A missing scratch target is excused, as before.
                (format!("env rm -rf {b}/none"), "env"),
                (format!("find {b}/none -delete"), "find"),
                // Not a delete.
                (format!("env ls {b}/v"), "env"),
                (format!("find {b}/v -name x"), "find"),
                // The direct rm is left to Safety Rule 4, which asks DELETE (refused on -c).
                (format!("rm -rf {b}/v"), "rm"),
            ] {
                assert!(check(&line, word).is_none(), "asked: {line}");
            }
        });
        let _ = std::fs::remove_dir_all(&base);
        out
    }
}

#[cfg(test)]
mod int392_guard_tests {
    use super::guard_list_contains_at;

    fn scratch_db(sql: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "nsh-guard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        path
    }

    fn tables(path: &std::path::Path) -> Vec<String> {
        let conn = rusqlite::Connection::open(path).unwrap();
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.filter_map(|r| r.ok()).collect()
    }

    #[test]
    fn int392_f0149_a_check_creates_no_table() {
        let path = scratch_db("CREATE TABLE shell_history (id INTEGER PRIMARY KEY, command TEXT);");
        let got = guard_list_contains_at(&path, "deny", "zzx");
        let names = tables(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(got, Some(false));
        assert!(!names.iter().any(|n| n == "nsh_guard_list"), "{names:?}");
    }

    #[test]
    fn int392_f0149_no_list_table_is_an_empty_list() {
        let path = scratch_db("CREATE TABLE shell_history (id INTEGER PRIMARY KEY, command TEXT);");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        let got = guard_list_contains_at(&path, "deny", "zzx");
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
        let _ = std::fs::remove_file(&path);
        assert_eq!(got, Some(false));
    }

    #[test]
    fn int392_f0149_a_denied_word_is_still_found() {
        let path = scratch_db(
            "CREATE TABLE shell_history (id INTEGER PRIMARY KEY, command TEXT);
             CREATE TABLE nsh_guard_list (word TEXT NOT NULL, kind TEXT NOT NULL, PRIMARY KEY (word, kind));
             INSERT INTO nsh_guard_list (word, kind) VALUES ('zzdeny', 'deny');",
        );
        assert_eq!(guard_list_contains_at(&path, "deny", "zzdeny"), Some(true));
        assert_eq!(
            guard_list_contains_at(&path, "deny", "zzother"),
            Some(false)
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn int392_f0149_missing_database_is_unknown() {
        let path = std::env::temp_dir().join(format!("nsh-guard-missing-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert_eq!(guard_list_contains_at(&path, "deny", "zzx"), None);
        assert!(!path.exists());
    }
}
