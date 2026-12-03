//! zero-core v1.0.0 - Shared Foundation Library
//!
//! Provides common functionality for all Project 0 tools:
//! - Glyph caching (70%+ CPU reduction)
//! - Canvas drawing primitives
//! - Theme system (consistent styling)
//! - Wayland helpers (layer-shell configs)
//! - Error handling

#[cfg(feature = "ui")]
pub mod canvas;
pub mod check;
pub mod error;
#[cfg(feature = "db")]
pub mod events;
pub mod fingerprint;
#[cfg(feature = "ui")]
pub mod glyph;
pub mod ledger;
pub mod paths;
pub mod refuse;
#[cfg(feature = "registry")]
pub mod registry;
#[cfg(feature = "db")]
pub mod state_db;
pub mod text;
pub mod theme;
pub mod version;
#[cfg(feature = "ui")]
pub mod wayland;

#[cfg(feature = "ui")]
pub use canvas::Canvas;
pub use error::{Result, ZeroError};
#[cfg(feature = "ui")]
pub use glyph::GlyphCache;
pub use theme::Theme;
#[cfg(feature = "ui")]
pub use wayland::{Anchor, Layer, LayerSurfaceConfig};

#[cfg(all(test, feature = "ui"))]
mod tests {
    use super::*;

    #[test]
    fn test_glyph_cache_basic() {
        // INT-106: load the font at runtime and skip gracefully if absent (e.g. a
        // build sandbox with no system fonts). Previously include_bytes! with an
        // absolute path hard-failed the test build. GlyphCache::new takes font bytes,
        // so production is unaffected -- only this test referenced a system path.
        let font_path = "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf";
        let font_data = match std::fs::read(font_path) {
            Ok(d) => d,
            Err(_) => return, // font not available in this environment -- skip
        };
        let mut cache = GlyphCache::new(&font_data).unwrap();

        let glyph1 = cache.rasterize('A', 16.0);
        assert!(!glyph1.bitmap.is_empty());

        let glyph2 = cache.rasterize('A', 16.0);
        assert!(!glyph2.bitmap.is_empty());

        let (hits, misses, hit_rate) = cache.stats();
        assert_eq!(hits, 1);
        assert_eq!(misses, 1);
        assert_eq!(hit_rate, 50.0);
    }
}

/// Restore the default SIGPIPE disposition, so a tool piped into head or less
/// exits quietly instead of panicking.
///
/// WHY THIS IS NEEDED: the Rust runtime sets SIGPIPE to SIG_IGN at startup, so a
/// write to a closed pipe returns EPIPE rather than terminating the process.
/// println! unwraps that error and panics. The result is that EVERY CLI in this
/// workspace dies with "failed printing to stdout: Broken pipe (os error 32)"
/// when the reader goes away first -- normal Unix behaviour that head relies on.
/// Measured 2026-08-27 on zero-deadwood and ship; the tools that appeared to
/// survive only printed fewer lines than head had asked for.
///
/// UNSAFE AND PROCESS-WIDE, which is why it lives in ONE place rather than being
/// pasted into each main. Call it as the first statement of main, before any
/// output.
/// Do two files hold different bytes? Length first, then contents.
///
/// ⚠️ THE ANSWER TO "IS THE INSTALLED BINARY WHAT THE SOURCE BUILDS", and it lived privately
/// in ship, where only ship could ask it. On 2026-09-01 a stale binary produced a confident
/// wrong answer FIVE separate times in one session -- nsh-test testing a shell the machine was
/// no longer running, the shell exporting variable names the source had renamed, and the
/// harness itself. Each looked like a regression and none was.
///
/// VERSIONS CANNOT ANSWER IT. nsh-test already compared the deployed shell's version against
/// the workspace's and warned on a mismatch, with sound reasoning -- and it stayed silent
/// through all five, because the version does not change on every edit. A mid-version rebuild
/// is invisible to a version check and obvious to a byte comparison.
///
/// Missing on either side counts as different: nothing installed cannot match anything built.
pub fn differs(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => {
            if x.len() != y.len() {
                return true;
            }
            match (std::fs::read(a), std::fs::read(b)) {
                (Ok(da), Ok(db)) => da != db,
                _ => true,
            }
        }
        _ => true,
    }
}

/// Die on a broken pipe the way every Unix tool has since pipes existed.
///
/// Call it as the FIRST statement of `main`, before any output.
///
/// The Rust runtime sets SIGPIPE to SIG_IGN at startup, so a write to a closed pipe returns EPIPE
/// instead of killing the process -- and `println!` unwraps that and panics. `tool | head -3`
/// then prints a panic where output should be.
///
/// ⭐ MEASURED 2026-09-23, three identical programs printing 100,000 lines into `head -2`:
///
/// ```text
///     nothing                       exit 101   thread 'main' panicked at io/stdio.rs
///     signal(SIGPIPE, SIG_DFL)      exit 141   silent
///     signal + a panic hook         exit 141   silent -- THE HOOK NEVER FIRES
///     seq 1 100000 (the reference)  exit 141
/// ```
///
/// ⚠️ SO THE ONE LINE IS ENOUGH, AND A PANIC HOOK BESIDE IT IS DEAD CODE. The process is killed by
/// the signal before stdio ever reports EPIPE, so a hook that converts "Broken pipe" panics into
/// `exit(0)` never runs. Two tools in this workspace carry such a hook (INT-249b in `core`, whose
/// comment claims SIG_DFL alone is insufficient -- measured false on this Rust version). The claim
/// was tested rather than inherited; if a future Rust changes the ordering, re-run the three
/// programs above before adding one back.
///
/// ⭐ AND 141 IS THE POINT, NOT A SIDE EFFECT. `seq` and `yes` exit 141 when `head` closes the
/// pipe, because they die by SIGPIPE. A tool that exits 0 instead is claiming it finished when it
/// was cut off. `nsh-test` is the deliberate exception -- INT-219 -- and exits 2 with its own hook,
/// because a truncated test run must not read as a complete one.
///
/// ⚠️ NOT FOR THE SHELL. `novashell` must IGNORE SIGPIPE so its own writes return EPIPE and can be
/// handled, while children get SIG_DFL restored in `spawn_pipeline`'s `pre_exec`. Calling this in
/// nsh would reintroduce INT-299's defect: a process-wide reset that turned a visible panic into a
/// silent fatal signal. Both halves of that arrangement are load-bearing -- without the per-child
/// restore, `yes | head -3` spins forever.
pub fn restore_sigpipe() {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// INT-370: one writer of the events table in the workspace. Outside Core, every INSERT into
/// events goes through src/events.rs here; inside Core, through domains/events/bus.rs (INT-369).
/// A source scan of every crate under zero/, so a new hand-rolled insert fails here first.
#[cfg(test)]
mod int370_one_writer_tests {
    use std::path::{Path, PathBuf};

    /// The two files allowed to insert into events, relative to zero/.
    const ALLOWED: [&str; 2] = [
        "tools/zero-core/src/events.rs",
        "engine/src/domains/events/bus.rs",
    ];

    pub(crate) fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    rust_files(&path, out);
                }
            } else if name.ends_with(".rs") {
                out.push(path);
            }
        }
    }

    /// (line number, line) of every line that is production code: not a comment and not inside
    /// a #[cfg(test)] item. Such an item ends at its header when the header ends in ';', or else
    /// at the first line that is its own indentation followed by '}' (rustfmt's closing brace),
    /// so a brace inside a string cannot end it early.
    pub(crate) fn production_lines(text: &str) -> Vec<(usize, &str)> {
        let lines: Vec<&str> = text.lines().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            let t = line.trim_start();
            if t.starts_with("#[cfg(test)]") {
                let close = format!("{}}}", &line[..line.len() - t.len()]);
                let mut j = i;
                while j < lines.len() {
                    let e = lines[j].trim_end();
                    if e.ends_with('{') || e.ends_with(';') {
                        break;
                    }
                    j += 1;
                }
                if j < lines.len() && lines[j].trim_end().ends_with('{') {
                    j += 1;
                    while j < lines.len() && lines[j].trim_end() != close {
                        j += 1;
                    }
                }
                i = j + 1;
                continue;
            }
            if !t.starts_with("//") {
                out.push((i + 1, line));
            }
            i += 1;
        }
        out
    }

    /// zero/-relative file:line of every production line that inserts into events (not
    /// events_v2 or any other events_ table), outside the two allowed files.
    fn inserts_outside_the_writers() -> Vec<String> {
        let zero = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let zero = zero.canonicalize().expect("zero/ dir");
        let into = ["into", " events"].concat();
        let mut files = Vec::new();
        rust_files(&zero, &mut files);
        files.sort();
        let mut found = Vec::new();
        for file in files {
            let rel = file.strip_prefix(&zero).unwrap_or(&file).to_path_buf();
            if ALLOWED.iter().any(|a| rel == Path::new(a)) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            for (n, line) in production_lines(&text) {
                let lower = line.to_lowercase();
                let hit = lower.contains("insert") && lower.contains(&into);
                let other = lower.contains(&format!("{into}_"));
                if hit && !other {
                    found.push(format!("{}:{}", rel.display(), n));
                }
            }
        }
        found
    }

    #[test]
    fn int370_only_zero_core_and_the_core_bus_insert_into_events() {
        assert_eq!(
            inserts_outside_the_writers(),
            Vec::<String>::new(),
            "lines outside zero_core::events and Core's bus that write the events table by hand; \
             call zero_core::events (or, in Core, domains::events::emit or record)"
        );
    }

    #[test]
    fn int370_test_items_and_comments_are_not_production_lines() {
        let text = "fn a() {}\n// x\n#[cfg(test)]\nmod t {\n    fn b() { \"}\" }\n}\nfn c() {}\n\
                    #[cfg(test)]\nmod u;\nfn d() {}\n";
        let kept: Vec<usize> = production_lines(text).iter().map(|(n, _)| *n).collect();
        assert_eq!(kept, vec![1, 7, 10]);
    }
}

/// INT-380. Text that a person typed or stored is cut for display with zero_core::text, never
/// with a byte slice: `&s[..57]` panics when byte 57 is inside a character, and a shell, a chat
/// or a browser that panics on an accented letter is closed by it. A source scan of every crate
/// under zero/, like INT-370 above. It finds the slices that cut at a byte count ([..N], [0..N],
/// [..x.len().min(N)], [x.len() - N..]). The few that remain are cuts of ASCII the program made
/// itself (a commit hash, a git date, a status code) and are named in SAFE with the reason; a
/// new cut that is not named fails here first.
#[cfg(test)]
mod int380_cut_tests {
    use crate::int370_one_writer_tests::{production_lines, rust_files};
    use std::path::Path;

    /// (file, a piece of the line, why the cut cannot split a character). A hit that is in this
    /// list is not reported.
    const SAFE: [(&str, &str, &str); 20] = [
        (
            "engine/src/domains/bootstrap/mod.rs",
            "missing[..missing.len().min(3)]",
            "a list, not a string",
        ),
        (
            "engine/src/domains/decisions/mod.rs",
            "&ctx_hash[..6]",
            "a hash made by Core",
        ),
        (
            "engine/src/domains/decisions/mod.rs",
            "&context_hash[..6]",
            "a hash made by Core",
        ),
        (
            "engine/src/domains/decisions/mod.rs",
            "fingerprint[..6]",
            "a hash made by Core",
        ),
        (
            "engine/src/domains/friday/doc_steward.rs",
            "&hash[..hash.len().min(8)]",
            "a git hash",
        ),
        (
            "engine/src/domains/friday/reasoning.rs",
            "time[..8].split",
            "the time of a git date, length checked",
        ),
        (
            "engine/src/domains/friday/reasoning.rs",
            "rest[..2].parse",
            "the zone of a git date, length checked",
        ),
        (
            "engine/src/domains/intent/bug.rs",
            "num(&day[0..4])",
            "day_number checks is_ascii first",
        ),
        (
            "engine/src/domains/simulate/mod.rs",
            "fingerprint[..6]",
            "a hash made by Core",
        ),
        (
            "shell/novashell/src/commands/mod.rs",
            "parts[0][..7]",
            "a git hash",
        ),
        (
            "shell/novashell/src/commands/mod.rs",
            "parts[3][..10]",
            "a git date, always 25 characters",
        ),
        (
            "shell/novashell/src/commands/mod.rs",
            "line[..2].trim()",
            "the two status letters of git status",
        ),
        (
            "shell/novashell/src/git_tui.rs",
            "l[..2].trim()",
            "the two status letters of git status",
        ),
        (
            "tools/zero-core/src/ledger.rs",
            "digits(&bytes[..4])",
            "bytes, not a string cut",
        ),
        (
            "tools/zero-git/src/commands/rollback.rs",
            "parts[2][..10]",
            "a git date",
        ),
        (
            "tools/zero-git/src/commands/rollback.rs",
            "&hash[..7]",
            "a git hash",
        ),
        (
            "tools/zero-git/src/commands/sync.rs",
            "&line[0..2]",
            "the two status letters of git status",
        ),
        (
            "tools/zero-git/src/git/repo.rs",
            "commit.id().to_string()[..7]",
            "a git hash",
        ),
        (
            "tools/zero-git/src/git/repo.rs",
            "hash_full[..7]",
            "a git hash",
        ),
        (
            "tools/zero-git/src/git/repo.rs",
            "oid.to_string()[..7]",
            "a git hash",
        ),
    ];

    fn squeeze(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }

    /// Whether the line holds a slice that cuts at a byte count.
    pub(crate) fn cuts(line: &str) -> bool {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        let mut from = 0;
        while let Some(open) = line[from..].find('[') {
            let open = from + open;
            let Some(len) = line[open + 1..].find(']') else {
                break;
            };
            let inner = squeeze(&line[open + 1..open + 1 + len]);
            if let Some((a, z)) = inner.split_once("..") {
                let min_n = z
                    .strip_suffix(')')
                    .and_then(|s| s.rsplit_once(".min("))
                    .map(|(_, n)| digits(n))
                    .unwrap_or(false);
                let last_n = a
                    .rsplit_once(".len()-")
                    .map(|(_, n)| digits(n))
                    .unwrap_or(false);
                // a length kept in a variable: prefix_len, desc_len, max_title
                let named = !z.is_empty()
                    && z.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    && (z.contains("_len") || z.starts_with("max_"));
                if ((a.is_empty() || a == "0") && (digits(z) || min_n || named))
                    || (last_n && z.is_empty())
                {
                    return true;
                }
            }
            from = open + 1;
        }
        false
    }

    /// zero/-relative file:line: text of every cut in the production lines of `files` (all the
    /// files of the tree when `files` is empty, minus `except`) that SAFE does not name.
    fn hits(files: &[&str], except: &[&str]) -> Vec<String> {
        let zero = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let zero = zero.canonicalize().expect("zero/ dir");
        let mut all = Vec::new();
        rust_files(&zero, &mut all);
        all.sort();
        let mut found = Vec::new();
        for file in all {
            let rel = file
                .strip_prefix(&zero)
                .unwrap_or(&file)
                .to_string_lossy()
                .to_string();
            if rel.contains("/tests/") || rel.ends_with("proptests.rs") {
                continue;
            }
            if !files.is_empty() && !files.contains(&rel.as_str()) {
                continue;
            }
            if files.is_empty() && except.contains(&rel.as_str()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            for (n, line) in production_lines(&text) {
                if cuts(line)
                    && !SAFE
                        .iter()
                        .any(|(f, piece, _)| *f == rel && line.contains(piece))
                {
                    found.push(format!("{}:{}: {}", rel, n, line.trim()));
                }
            }
        }
        found
    }

    const GROUPED: [&str; 10] = [
        "shell/novashell/src/commands/mod.rs",
        "shell/novashell/src/health_tui.rs",
        "shell/novashell/src/intent_tui.rs",
        "shell/novashell/src/cheatsheet_tui.rs",
        "tools/friday-chat/src/main.rs",
        "tools/db-browse/src/main.rs",
        "tools/zero-daemon/src/daemon.rs",
        "tools/zero-ade/src/main.rs",
        "tools/zero-sandbox/src/main.rs",
        "engine/src/domains/intent/mod.rs",
    ];

    fn none(files: &[&str]) {
        let found = hits(files, &[]);
        assert!(
            found.is_empty(),
            "text is cut at a byte count, which panics inside a character; use zero_core::text:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn int380_cuts_novashell_commands_use_the_text_helper() {
        none(&[GROUPED[0]]);
    }

    #[test]
    fn int380_cuts_novashell_screens_use_the_text_helper() {
        none(&[GROUPED[1], GROUPED[2], GROUPED[3]]);
    }

    #[test]
    fn int380_cuts_friday_chat_uses_the_text_helper() {
        none(&[GROUPED[4]]);
    }

    #[test]
    fn int380_cuts_db_browse_uses_the_text_helper() {
        none(&[GROUPED[5]]);
    }

    #[test]
    fn int380_cuts_daemon_ade_and_sandbox_use_the_text_helper() {
        none(&[GROUPED[6], GROUPED[7], GROUPED[8]]);
    }

    #[test]
    fn int380_cuts_core_intent_dates_do_not_slice_by_bytes() {
        none(&[GROUPED[9]]);
    }

    /// Everything else under zero/ was read for this intent: the cuts left are in SAFE with the
    /// reason, and a new one is not. This passes on main and must keep passing.
    #[test]
    fn int380_every_other_cut_in_the_tree_was_reviewed() {
        let found = hits(&[], &GROUPED);
        assert!(
            found.is_empty(),
            "a cut at a byte count that nobody reviewed; use zero_core::text or name it in SAFE \
             with the reason it cannot split a character:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn int380_the_scanner_sees_the_shapes_it_must() {
        for yes in [
            "format!(\"{}...\", &val[..57])",
            "let s = &name[..22];",
            "&q[..q.len().min(40)]",
            "&dir[dir.len()-37..]",
            "&dir[dir.len() - 37..]",
            "x[0..2]",
            "&typed[..prefix_len]",
            "&title[..max_title]",
        ] {
            assert!(cuts(yes), "missed: {yes}");
        }
        for no in [
            "&s[..end]",
            "&args[1..]",
            "&rest[i + 1..]",
            "&b[..b.len() - 3]",
            "let a = [0u8; 4];",
            "&x[start..end]",
            "&buf[..n]",
            "&spec[..colon]",
        ] {
            assert!(!cuts(no), "wrongly flagged: {no}");
        }
    }
}

/// INT-380. SQL is not made by pasting typed or configured text between quotes. Source scans of
/// the files that did, like the cut scans above; the needles are built in halves so this file
/// does not match itself. Each line holds all the pieces.
#[cfg(test)]
mod int380_sql_scan_tests {
    use std::path::Path;

    fn found(rel: &str, pieces: &[&str]) -> Vec<String> {
        let zero = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = std::fs::read_to_string(zero.join(rel)).expect("read source");
        let mut out = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if pieces.iter().all(|p| line.contains(p)) {
                out.push(format!("{}:{}: {}", rel, n + 1, line.trim()));
            }
        }
        out
    }

    fn none(rel: &str, pieces: &[&str]) {
        let hits = found(rel, pieces);
        assert!(hits.is_empty(), "SQL is built from text: {hits:?}");
    }

    /// novashell db.rs, query_events: the typed domain.
    #[test]
    fn int380_sql_events_listing_binds_the_domain() {
        none("shell/novashell/src/db.rs", &[concat!("domain", "='{}'")]);
    }

    /// novashell triggers.rs: the domain of an event trigger, from the config.
    #[test]
    fn int380_sql_event_trigger_binds_the_domain() {
        none(
            "shell/novashell/src/triggers.rs",
            &[concat!("domain", "='{}'")],
        );
    }

    /// novashell commands/mod.rs: `db events --domain X --action Y`, and `find <prefix>`.
    #[test]
    fn int380_sql_db_events_and_find_bind_what_was_typed() {
        let rel = "shell/novashell/src/commands/mod.rs";
        none(rel, &[concat!("AND domain", "='{}'")]);
        none(rel, &[concat!("AND action", "='{}'")]);
        none(rel, &[concat!("path LIKE ", "'{}%'")]);
    }

    /// db-browse: a table name is quoted as an identifier, so a quote in it cannot end the name.
    #[test]
    fn int380_sql_db_browse_quotes_the_table_name() {
        let rel = "tools/db-browse/src/main.rs";
        none(rel, &["SELECT", "\", name"]);
    }
}
