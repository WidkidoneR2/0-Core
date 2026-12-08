pub mod alignment;
pub mod anomaly;
pub mod audit;
pub mod bootstrap;
pub mod capabilities;
pub mod checkpoint;
pub mod daemon;
pub mod decisions;
pub mod delegate;
pub mod deploy;
pub mod deps;
pub mod docs;
pub mod doctor;
pub mod engines;
pub mod events;
pub mod evolution;
pub mod fetch;
pub mod fingerprint;
pub mod friday;
pub mod friday_arch;
pub mod git;
pub mod goals;
pub mod intent;
pub mod journal;
pub mod knowledge;
pub mod lock;
pub mod narrative;
pub mod notify;
pub mod plugins;
pub mod profile;
pub mod release;
pub mod sandbox;
pub mod security;
pub mod self_transform;
pub mod simulate;
pub mod snapshot;
pub mod status;
pub mod synthesis;
pub mod weight_engine;
pub mod workspace;
pub mod zone;

pub mod planning;

pub mod tradeoffs;

pub mod prioritize;

pub mod autobiography;

pub mod predict;
pub mod reaction;

pub mod autonomy;
pub mod db;
pub mod genealogy;
pub mod integrity;
pub mod partner;
pub mod registry;
pub mod strategy;
pub mod stress;

/// INT-378. The longest prefix of `s` that is at most `max` bytes and ends on a character
/// boundary. Text typed or stored by a person is cut for display with this, never with
/// `&s[..n]`, which panics when byte n is inside a character. For ASCII it is the same cut.
pub fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// INT-368: Core never depends on Friday. Outside Friday's own two domains, only the
/// composition root (app/dispatcher.rs) may name them; every other file reaches Friday
/// through nothing. A source scan, so a new call from a Core domain fails here first.
#[cfg(test)]
mod int368_layering_tests {
    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn int368_only_the_composition_root_names_friday() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let allowed = [
            src.join("domains/friday"),
            src.join("domains/friday_arch"),
            src.join("app/dispatcher.rs"),
        ];
        // Built in two halves so this file does not match itself.
        let needle = concat!("domains::", "friday");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let mut found: Vec<String> = Vec::new();
        for file in files {
            if allowed.iter().any(|a| file.starts_with(a)) {
                continue;
            }
            let text = std::fs::read_to_string(&file).expect("read source");
            for (n, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if line.contains(needle) {
                    let rel = file.strip_prefix(&src).unwrap_or(&file);
                    found.push(format!("{}:{}", rel.display(), n + 1));
                }
            }
        }
        assert_eq!(
            found,
            Vec::<String>::new(),
            "Core files that call into Friday; route them through app/dispatcher.rs"
        );
    }
}

/// INT-375: Core reports say only what Core measured. `core status` and `core version`
/// must not read Friday, and Friday's part runs only inside `optional_friday`. These are
/// source scans, like the INT-368 test above: they read the files and never run Core or
/// open a state.db. The first five fail until the status and version fixes land; the
/// last one is a ratchet that is green now and can only get stricter.
#[cfg(test)]
mod int375_report_independence_tests {
    use std::path::{Path, PathBuf};

    fn src() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
    }

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    fn read(rel: &str) -> String {
        std::fs::read_to_string(src().join(rel)).expect("read source")
    }

    /// Lines of `text` that are not comments, as (1-based line number, line).
    fn code_lines(text: &str) -> Vec<(usize, &str)> {
        text.lines()
            .enumerate()
            .filter(|(_, l)| !l.trim_start().starts_with("//"))
            .map(|(n, l)| (n + 1, l))
            .collect()
    }

    /// The part of a file before its first test module, so a unit test that names the
    /// words this scan forbids is not counted as report code.
    fn before_tests(text: &str) -> &str {
        let marker = concat!("#[cfg(", "test)]");
        match text.find(marker) {
            Some(at) => &text[..at],
            None => text,
        }
    }

    /// The match arm that starts at the line beginning with `head`, up to the next arm at
    /// the same indent, as (first line number, text).
    fn match_arm(text: &str, head: &str) -> (usize, String) {
        let lines: Vec<&str> = text.lines().collect();
        let start = lines
            .iter()
            .position(|l| l.trim_start().starts_with(head))
            .unwrap_or_else(|| panic!("arm {head} not found in dispatcher.rs"));
        let indent = lines[start].len() - lines[start].trim_start().len();
        let mut end = start + 1;
        while end < lines.len() {
            let l = lines[end];
            let here = l.len() - l.trim_start().len();
            if here == indent && l.trim_start().starts_with("Command::") {
                break;
            }
            end += 1;
        }
        (start + 1, lines[start..end].join("\n"))
    }

    /// `arm` with every `optional_friday( ... )` call blanked out (newlines kept, so line
    /// numbers stay true) and comment lines blanked, leaving only what runs outside it.
    fn outside_optional_friday(arm: &str) -> String {
        let step = concat!("optional_", "friday(");
        let mut masked: Vec<u8> = arm
            .lines()
            .map(|l| {
                if l.trim_start().starts_with("//") {
                    " ".repeat(l.len())
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes();
        while let Some(at) = String::from_utf8_lossy(&masked).find(step) {
            let mut depth = 0usize;
            let mut in_str = false;
            let mut i = at + step.len() - 1;
            let mut end = None;
            while i < masked.len() {
                let c = masked[i];
                if in_str {
                    if c == b'\\' {
                        i += 1;
                    } else if c == b'"' {
                        in_str = false;
                    }
                } else if c == b'"' {
                    in_str = true;
                } else if c == b'(' {
                    depth += 1;
                } else if c == b')' {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                i += 1;
            }
            let end = end.expect("optional step call is not closed");
            for b in &mut masked[at..=end] {
                if *b != b'\n' {
                    *b = b' ';
                }
            }
        }
        String::from_utf8(masked).expect("valid utf-8 source")
    }

    /// Lines of `text` (first line is `first`) whose lowercase form holds any needle.
    fn hits(text: &str, first: usize, needles: &[&str]) -> Vec<String> {
        text.lines()
            .enumerate()
            .filter(|(_, l)| {
                let low = l.to_lowercase();
                needles.iter().any(|n| low.contains(n))
            })
            .map(|(n, l)| format!("{}: {}", first + n, l.trim()))
            .collect()
    }

    #[test]
    fn int375_status_rs_names_no_friday_and_no_observations() {
        let text = read("domains/status.rs");
        let code = before_tests(&text);
        let found: Vec<String> = code_lines(code)
            .into_iter()
            .filter(|(_, l)| {
                let low = l.to_lowercase();
                low.contains(concat!("fri", "day")) || low.contains("observation")
            })
            .map(|(n, l)| format!("{n}: {}", l.trim()))
            .collect();
        assert!(
            found.is_empty(),
            "domains/status.rs names Friday or observations; core status must not read Friday:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn int375_status_rs_has_no_constant_100_percent() {
        let text = read("domains/status.rs");
        let code = before_tests(&text);
        let found: Vec<String> = code_lines(code)
            .into_iter()
            .filter(|(_, l)| l.contains(concat!("100", "%")))
            .map(|(n, l)| format!("{n}: {}", l.trim()))
            .collect();
        assert!(
            found.is_empty(),
            "domains/status.rs holds a constant 100% that nothing measured:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn int375_status_arm_names_friday_only_inside_optional_friday() {
        let text = read("app/dispatcher.rs");
        let (first, arm) = match_arm(&text, "Command::Status =>");
        let outside = outside_optional_friday(&arm);
        let found = hits(&outside, first, &[concat!("fri", "day")]);
        assert!(
            found.is_empty(),
            "dispatcher.rs Command::Status names Friday outside optional_friday:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn int375_version_arm_names_friday_only_inside_optional_friday() {
        let text = read("app/dispatcher.rs");
        let (first, arm) = match_arm(&text, "Command::Version =>");
        let outside = outside_optional_friday(&arm);
        let found = hits(&outside, first, &[concat!("fri", "day")]);
        assert!(
            found.is_empty(),
            "dispatcher.rs Command::Version names Friday outside optional_friday:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn int375_version_text_carries_no_invented_intelligence_number() {
        let needle = concat!("intelli", "gence");
        let parser = read("cli/parser.rs");
        let mut found: Vec<String> = code_lines(&parser)
            .into_iter()
            .filter(|(_, l)| l.to_lowercase().contains(needle))
            .map(|(n, l)| format!("cli/parser.rs {n}: {}", l.trim()))
            .collect();
        let text = read("app/dispatcher.rs");
        let (first, arm) = match_arm(&text, "Command::Version =>");
        let outside = outside_optional_friday(&arm);
        found.extend(
            hits(&outside, first, &[needle])
                .into_iter()
                .map(|h| format!("app/dispatcher.rs {h}")),
        );
        assert!(
            found.is_empty(),
            "core version and core --version print an intelligence number nothing measured:\n{}",
            found.join("\n")
        );
    }

    /// Ratchet, green on main. Outside Friday's own domains and the composition root, only
    /// the known readers below may name a `friday_` table or key. This list may only shrink:
    /// a listed reader that no longer names one fails here until it is removed from the list.
    /// status.rs and the dispatcher have their own scans above.
    #[test]
    fn int375_friday_names_stay_inside_friday_and_the_known_readers() {
        let known = [
            "domains/partner",
            "domains/autonomy",
            "domains/strategy",
            "domains/synthesis",
            "domains/genealogy",
            "domains/daemon",
        ];
        let exempt = [
            "domains/friday",
            "domains/friday_arch",
            "app/dispatcher.rs",
            "domains/status.rs",
            "domains/mod.rs",
        ];
        let root = src();
        let needle = concat!("fri", "day_");
        let mut files = Vec::new();
        rust_files(&root, &mut files);
        files.sort();
        let mut unlisted: Vec<String> = Vec::new();
        let mut named: Vec<PathBuf> = Vec::new();
        for file in files {
            let rel = file.strip_prefix(&root).expect("under src").to_path_buf();
            if exempt.iter().any(|e| rel.starts_with(e)) {
                continue;
            }
            let text = std::fs::read_to_string(&file).expect("read source");
            let lines: Vec<usize> = code_lines(&text)
                .into_iter()
                .filter(|(_, l)| l.contains(needle))
                .map(|(n, _)| n)
                .collect();
            if lines.is_empty() {
                continue;
            }
            named.push(rel.clone());
            if !known.iter().any(|k| rel.starts_with(k)) {
                unlisted.push(format!("{}:{}", rel.display(), lines[0]));
            }
        }
        let stale: Vec<&str> = known
            .iter()
            .copied()
            .filter(|k| !named.iter().any(|r| r.starts_with(k)))
            .collect();
        assert!(
            unlisted.is_empty(),
            "files outside Friday name a friday_ table or key; read it through Friday, do not add to the list: {unlisted:?}"
        );
        assert!(
            stale.is_empty(),
            "known readers that no longer name a friday_ table or key; remove them from the list: {stale:?}"
        );
    }
}

/// INT-376: the doctor says only what it measured. Source scans, like the INT-368 and INT-375
/// tests above: they read files and never run Core or open a state.db. The first three fail
/// until the exit-code and Intelligence fixes land; the last is a ratchet that is green now
/// and can only get stricter.
#[cfg(test)]
mod int376_doctor_truth_tests {
    use std::path::{Path, PathBuf};

    fn src() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
    }

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    fn read(rel: &str) -> String {
        std::fs::read_to_string(src().join(rel)).expect("read source")
    }

    /// Lines of `text` that are not comments, as (1-based line number, line).
    fn code_lines(text: &str) -> Vec<(usize, &str)> {
        text.lines()
            .enumerate()
            .filter(|(_, l)| !l.trim_start().starts_with("//"))
            .map(|(n, l)| (n + 1, l))
            .collect()
    }

    /// The part of a file before its first test module, so a unit test that names the words
    /// a scan forbids is not counted as production code.
    fn before_tests(text: &str) -> &str {
        let marker = concat!("#[cfg(", "test)]");
        match text.find(marker) {
            Some(at) => &text[..at],
            None => text,
        }
    }

    /// Non-comment production lines of `rel` that hold any needle (case-insensitive).
    fn found_in(rel: &str, needles: &[&str]) -> Vec<String> {
        let text = read(rel);
        code_lines(before_tests(&text))
            .into_iter()
            .filter(|(_, l)| {
                let low = l.to_lowercase();
                needles.iter().any(|n| low.contains(&n.to_lowercase()))
            })
            .map(|(n, l)| format!("{rel}:{n}: {}", l.trim()))
            .collect()
    }

    /// The `DoctorCommand::Run` arm of dispatcher.rs, up to the next `DoctorCommand::` arm at
    /// the same indent, as (first line number, text).
    fn doctor_run_arm(text: &str) -> (usize, String) {
        let lines: Vec<&str> = text.lines().collect();
        let start = lines
            .iter()
            .position(|l| l.trim_start().starts_with("DoctorCommand::Run"))
            .expect("DoctorCommand::Run arm not found in dispatcher.rs");
        let indent = lines[start].len() - lines[start].trim_start().len();
        let mut end = start + 1;
        while end < lines.len() {
            let l = lines[end];
            let here = l.len() - l.trim_start().len();
            if here == indent && l.trim_start().starts_with("DoctorCommand::") {
                break;
            }
            end += 1;
        }
        (start + 1, lines[start..end].join("\n"))
    }

    /// What follows the closing parenthesis of the first `optional_friday(` call in `arm`.
    fn after_optional_friday(arm: &str) -> Option<String> {
        let step = concat!("optional_", "friday(");
        let at = arm.find(step)?;
        let bytes = arm.as_bytes();
        let mut depth = 0usize;
        let mut i = at + step.len() - 1;
        while i < bytes.len() {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(arm[i + 1..].to_string());
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    #[test]
    fn int376_the_doctor_has_no_dead_preflight_flag() {
        let mut found = Vec::new();
        for rel in [
            "domains/doctor/mod.rs",
            "app/dispatcher.rs",
            "cli/parser.rs",
            "cli/commands.rs",
            "cli/mod.rs",
        ] {
            found.extend(found_in(rel, &["preflight"]));
        }
        assert!(
            found.is_empty(),
            "core doctor run still carries a --preflight flag that nothing reads:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn int376_doctor_run_decides_its_exit_after_optional_friday() {
        let text = read("app/dispatcher.rs");
        let (first, arm) = doctor_run_arm(&text);
        let code: String = arm
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let after = after_optional_friday(&code);
        let decided = after
            .as_deref()
            .is_some_and(|a| a.contains("exit_code(") && a.contains("CoreError::Reported("));
        assert!(
            decided,
            "dispatcher.rs DoctorCommand::Run (line {first}) does not decide an exit from the checks after the optional_friday step (exit_code(..) then CoreError::Reported(..)); a failed check exits 0:\n{code}"
        );
    }

    #[test]
    fn int376_doctor_prints_no_stored_intelligence_line() {
        let found = found_in(
            "domains/doctor/mod.rs",
            &[
                "intelligence_version",
                "intelligence_name",
                "\"v18\"",
                "Synthesis Engine",
                "Intelligence:",
            ],
        );
        assert!(
            found.is_empty(),
            "domains/doctor/mod.rs prints a stored or invented intelligence line:\n{}",
            found.join("\n")
        );
    }

    /// Ratchet, green now: outside domains/friday, no production line names the stored
    /// intelligence keys or prints an "Intelligence:" line. doctor/mod.rs is owned by the scan
    /// above and this file holds these strings in its tests.
    #[test]
    fn int376_intelligence_lines_stay_inside_friday() {
        let mut files = Vec::new();
        rust_files(&src(), &mut files);
        let mut found = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(src())
                .expect("under src")
                .to_string_lossy()
                .replace('\\', "/");
            if rel.starts_with("domains/friday/")
                || rel == "domains/doctor/mod.rs"
                || rel == "domains/mod.rs"
            {
                continue;
            }
            found.extend(found_in(
                &rel,
                &["intelligence_version", "intelligence_name", "Intelligence:"],
            ));
        }
        assert!(
            found.is_empty(),
            "an intelligence line or its stored keys appear outside domains/friday:\n{}",
            found.join("\n")
        );
    }
}

/// INT-378. Shared by the tests of this intent: an AppContext on an in-memory database whose
/// capability log stays in the temp directory (granting(), not unprivileged()), and the events
/// table as production has it.
#[cfg(test)]
pub(crate) mod int378_support {
    use crate::app::context::AppContext;
    use crate::capabilities::{Capability, CapabilityContext};
    use rusqlite::Connection;

    pub fn scratch_ctx(db: Connection) -> AppContext {
        let root = std::env::temp_dir().join(format!("core-int378-ctx-{}", std::process::id()));
        AppContext {
            runtime: crate::runtime::Runtime {
                root: root.clone(),
                logs: root.join("logs"),
                cache: root.join("cache"),
                snapshots: root.join("snapshots"),
                locks: root.join("locks"),
                db,
            },
            capabilities: CapabilityContext::granting(&[
                Capability::FilesystemReadConfig,
                Capability::FilesystemReadHome,
                Capability::FilesystemWriteRuntime,
                Capability::FilesystemWriteHome,
                Capability::SpawnProcess,
            ]),
            home: root.display().to_string(),
            core_root: root.display().to_string(),
            source_root: root.join("zero").display().to_string(),
        }
    }

    pub fn events_table(db: &Connection) {
        db.execute_batch(
            "CREATE TABLE events (
                id INTEGER PRIMARY KEY AUTOINCREMENT, domain TEXT NOT NULL, action TEXT NOT NULL,
                payload TEXT, timestamp INTEGER NOT NULL,
                source_tool TEXT NOT NULL DEFAULT '', correlation_id TEXT
            );",
        )
        .unwrap();
    }
}

/// INT-378. Source scans, like the INT-368 to INT-376 tests above: they read files and never
/// run Core or open a state.db. Each needle is the exact text of a line that must not come back.
/// The needles are built in halves so this file does not match itself.
#[cfg(test)]
mod int378_scan_tests {
    fn found(files_needles: &[(&str, &str)]) -> Vec<String> {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/domains");
        let mut out = Vec::new();
        for (rel, needle) in files_needles {
            let text = std::fs::read_to_string(src.join(rel)).expect("read source");
            for (n, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if line.contains(needle) {
                    out.push(format!("{}:{}: {}", rel, n + 1, needle));
                }
            }
        }
        out
    }

    /// Finding 40, part 1: the sites that were reproduced as panics.
    #[test]
    fn int378_cut1_no_byte_slice_of_text_in_the_reproduced_sites() {
        let hits = found(&[
            ("anomaly/mod.rs", concat!("&msg[..msg.len().", "min(50)]")),
            ("decisions/mod.rs", concat!("&desc[", "..40]")),
            ("decisions/mod.rs", concat!("&desc[", "..45]")),
            ("snapshot/mod.rs", concat!("&desc[", "..50]")),
        ]);
        assert!(hits.is_empty(), "text is cut at a byte count: {hits:?}");
    }

    /// Finding 40, part 2: the sites found by reading.
    #[test]
    fn int378_cut2_no_byte_slice_of_text_in_the_other_core_sites() {
        let hits = found(&[
            ("narrative/mod.rs", concat!("l[", "..10]")),
            ("narrative/mod.rs", concat!("&desc[", "..55]")),
            ("audit/mod.rs", concat!("&gate[", "..57]")),
            ("journal/mod.rs", concat!("&first[", "..80]")),
            ("genealogy/mod.rs", concat!("&msg[", "..60]")),
            ("genealogy/mod.rs", concat!("&msg[", "..55]")),
            (
                "friday/attention.rs",
                concat!("&event_detail[..event_detail.len().", "min(20)]"),
            ),
            (
                "friday/attention.rs",
                concat!("detail[..detail.len().", "min(40)]"),
            ),
            ("friday/mod.rs", concat!("&slug[..slug.len().", "min(60)]")),
            ("intent/mod.rs", concat!("&slug[..slug.len().", "min(40)]")),
            ("knowledge/mod.rs", concat!("&sig[..sig.len().", "min(50)]")),
            (
                "knowledge/mod.rs",
                concat!("&error[..error.len().", "min(30)]"),
            ),
        ]);
        assert!(hits.is_empty(), "text is cut at a byte count: {hits:?}");
    }

    /// Finding 38: a domain typed on the command line is bound as a parameter, never pasted
    /// into the SQL text.
    #[test]
    fn int378_sql_no_typed_text_pasted_into_the_query() {
        let hits = found(&[
            ("events/mod.rs", concat!("AND domain = '", "{}'")),
            ("knowledge/mod.rs", concat!("WHERE domain = '", "{}'")),
        ]);
        assert!(hits.is_empty(), "typed text is pasted into SQL: {hits:?}");
    }
}

/// INT-378. The cut helper itself.
#[cfg(test)]
mod int378_clip_tests {
    use super::clip;

    #[test]
    fn int378_cut1_clip_leaves_ascii_cut_at_the_byte_count() {
        assert_eq!(clip("abcdef", 3), "abc");
        assert_eq!(clip("abcdef", 6), "abcdef");
        assert_eq!(clip("abcdef", 99), "abcdef");
        assert_eq!(clip("abcdef", 0), "");
        assert_eq!(clip("", 5), "");
    }

    #[test]
    fn int378_cut1_clip_backs_up_to_a_character_boundary() {
        // e with acute accent is 2 bytes, the snowman 3, the grinning face 4.
        let two = "a\u{e9}b";
        assert_eq!(clip(two, 1), "a");
        assert_eq!(clip(two, 2), "a");
        assert_eq!(clip(two, 3), "a\u{e9}");
        let three = "\u{2603}x";
        assert_eq!(clip(three, 1), "");
        assert_eq!(clip(three, 2), "");
        assert_eq!(clip(three, 3), "\u{2603}");
        let four = "ab\u{1f600}";
        assert_eq!(clip(four, 3), "ab");
        assert_eq!(clip(four, 5), "ab");
        assert_eq!(clip(four, 6), four);
    }

    #[test]
    fn int378_cut1_clip_never_panics_at_any_count() {
        let text = "a\u{e9}\u{2603}\u{1f600}z";
        for max in 0..=text.len() + 2 {
            let cut = clip(text, max);
            assert!(
                cut.len() <= max && text.starts_with(cut),
                "max {max}: {cut:?}"
            );
        }
    }
}

/// INT-379. Shared by the tests of this intent. A child test is the way to check a command that
/// prints: the test binary runs itself again with nothing in its environment but a scratch HOME,
/// cache and state directory, the child calls the command, and the parent reads what it printed.
#[cfg(test)]
pub(crate) mod int379_support {
    pub const CHILD: &str = "CORE_INT379_CHILD";

    pub fn in_child() -> bool {
        std::env::var_os(CHILD).is_some()
    }

    /// The text without terminal colour codes.
    pub fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\u{1b}' && chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    /// What the doctor leaves behind: the health it measured, or nothing when it never ran.
    pub fn set_health(h: Option<u32>) {
        zero_core::paths::write_health(&zero_core::paths::health_status_file(), h).unwrap();
    }

    /// Runs `name` again in a child process and returns everything it printed, without colour.
    /// `module` is `module_path!()` of the caller. The child sets CHILD, so the test body runs
    /// there. The parent asserts that the child passed and that it ran one test.
    pub fn run_child(module: &str, name: &str) -> String {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let mut builder = std::fs::DirBuilder::new();
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
        let mut base = std::path::PathBuf::new();
        let mut made = false;
        for _ in 0..100 {
            let n = N.fetch_add(1, Ordering::Relaxed);
            base = std::env::temp_dir().join(format!(
                "core-int379-{}-{}-{}",
                std::process::id(),
                nanos,
                n
            ));
            match builder.create(&base) {
                Ok(()) => {
                    made = true;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("child dir: {e}"),
            }
        }
        if !made {
            panic!("child dir");
        }
        for name in ["home", "cache", "state", "zero-state"] {
            builder.create(base.join(name)).expect("child part");
        }
        let path = module.split_once("::").map(|p| p.1).unwrap_or("");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("{path}::{name}"),
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", base.join("home"))
            .env("XDG_CACHE_HOME", base.join("cache"))
            .env("XDG_STATE_HOME", base.join("state"))
            .env("ZERO_STATE_DIR", base.join("zero-state"))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
        let text = strip_ansi(
            &(String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr)),
        );
        assert!(out.status.success(), "child {}: {text}", out.status);
        assert!(
            text.contains("1 passed"),
            "the child test did not run: {text}"
        );
        text
    }

    /// Where `needle` first appears in `text`, or a failure naming what is missing.
    pub fn at(text: &str, needle: &str) -> usize {
        text.find(needle)
            .unwrap_or_else(|| panic!("`{needle}` is not in:\n{text}"))
    }
}

/// INT-379. Source scans, like the INT-378 ones above: they read files and never run Core. Each
/// needle is the exact text of a line that must not come back, built in halves so that this file
/// does not match itself.
#[cfg(test)]
mod int379_scan_tests {
    fn found(files_needles: &[(&str, &str)]) -> Vec<String> {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        for (rel, needle) in files_needles {
            let text = std::fs::read_to_string(src.join(rel)).expect("read source");
            for (n, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if line.contains(needle) {
                    out.push(format!("{}:{}: {}", rel, n + 1, needle));
                }
            }
        }
        out
    }

    /// The four readers of the dead health.txt. Nothing writes that file: every one of them
    /// answered 95 on every machine. The doctor writes health-status, read by read_health().
    fn dead_file_readers(rel: &str) -> Vec<String> {
        found(&[(rel, concat!("health_", "cache()"))])
    }

    #[test]
    fn int379_health_prioritize_does_not_read_the_dead_file() {
        let hits = dead_file_readers("domains/prioritize/mod.rs");
        assert!(hits.is_empty(), "the dead health file is read: {hits:?}");
    }

    #[test]
    fn int379_health_goals_does_not_read_the_dead_file() {
        let hits = dead_file_readers("domains/goals/mod.rs");
        assert!(hits.is_empty(), "the dead health file is read: {hits:?}");
    }

    #[test]
    fn int379_health_reaction_does_not_read_the_dead_file() {
        let hits = dead_file_readers("domains/reaction/mod.rs");
        assert!(hits.is_empty(), "the dead health file is read: {hits:?}");
    }

    #[test]
    fn int379_health_tradeoffs_does_not_read_the_dead_file() {
        let hits = dead_file_readers("domains/tradeoffs/mod.rs");
        assert!(hits.is_empty(), "the dead health file is read: {hits:?}");
    }

    /// Findings 37 and 56. A JSON text is made from the text by serde_json, never by pasting the
    /// text between quotes.
    #[test]
    fn int379_json_intent_events_are_not_pasted() {
        let hits = found(&[("domains/intent/mod.rs", concat!("{{\\", "\"id"))]);
        assert!(hits.is_empty(), "text is pasted into JSON: {hits:?}");
    }

    #[test]
    fn int379_json_friday_decision_event_is_not_pasted() {
        let hits = found(&[(
            "domains/friday/decisions.rs",
            concat!("\"what\":", "\"{}\""),
        )]);
        assert!(hits.is_empty(), "text is pasted into JSON: {hits:?}");
    }

    #[test]
    fn int379_json_decision_created_event_is_not_pasted() {
        let hits = found(&[(
            "domains/decisions/mod.rs",
            concat!("\"description\":", "\"{}\""),
        )]);
        assert!(hits.is_empty(), "text is pasted into JSON: {hits:?}");
    }

    #[test]
    fn int379_json_event_writer_is_not_pasted() {
        let hits = found(&[
            ("domains/events/bus.rs", concat!("\"actor\":", "\"{}\"")),
            ("domains/events/bus.rs", concat!("\"result\":", "\"{}\"")),
        ]);
        assert!(hits.is_empty(), "text is pasted into JSON: {hits:?}");
    }

    /// Finding 41. The events listings sort newest first and break a tie of one second by the
    /// row id. Without the tie-break the order depended on whether the timestamp index existed.
    #[test]
    fn int379_events_listings_break_a_tie_by_row_id() {
        let hits = found(&[(
            "domains/events/mod.rs",
            concat!("ORDER BY timestamp DESC", " LIMIT"),
        )]);
        assert!(
            hits.is_empty(),
            "a newest-first query has no tie-break: {hits:?}"
        );
    }

    /// Finding 41. One JSONL line builder, in runtime. The event bus used a byte-identical copy.
    #[test]
    fn int379_jsonl_one_line_builder() {
        let hits = found(&[
            (
                "domains/events/bus.rs",
                concat!("line.push_str(\",\\\"", "domain"),
            ),
            ("runtime/mod.rs", concat!("line.push_str(\",\\\"", "domain")),
        ]);
        assert!(hits.is_empty(), "a JSONL line is built by hand: {hits:?}");
    }

    /// Finding 41. `emit` has live callers and write_event_log has six; neither is dead code.
    #[test]
    fn int379_no_stale_dead_code_allowance_on_live_writers() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let bus = std::fs::read_to_string(src.join("domains/events/bus.rs")).unwrap();
        assert!(
            !bus.contains(concat!("#[allow(dead_", "code)]")),
            "bus.rs still allows dead code"
        );
        let rt = std::fs::read_to_string(src.join("runtime/mod.rs")).unwrap();
        assert!(
            !rt.contains(concat!("#[allow(dead_", "code)]\n/// Write a single")),
            "write_event_log still allows dead code"
        );
    }
}

/// INT-380. Source scans for the event payloads that still paste text between quotes. The needles
/// are built in halves so this file does not match itself.
#[cfg(test)]
mod int380_scan_tests {
    fn found(rel: &str, needle: &str) -> Vec<String> {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let text = std::fs::read_to_string(src.join(rel)).expect("read source");
        let mut out = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if line.contains(needle) {
                out.push(format!("{}:{}: {}", rel, n + 1, needle));
            }
        }
        out
    }

    fn none(rel: &str, needle: &str) {
        let hits = found(rel, needle);
        assert!(hits.is_empty(), "text is pasted into JSON: {hits:?}");
    }

    /// doctor/mod.rs 338. The message of a failed check is text a probe wrote, often with quotes.
    #[test]
    fn int380_json_doctor_failed_check_event_is_not_pasted() {
        none("domains/doctor/mod.rs", concat!("\"check_", "id\":\"{}\""));
    }

    /// git/mod.rs 102. A branch name may hold a quote.
    #[test]
    fn int380_json_git_status_event_is_not_pasted() {
        none("domains/git/mod.rs", concat!("\"bran", "ch\":\"{}\""));
    }

    /// synthesis/mod.rs 136. The brief is text Friday wrote; a quote was swapped for another
    /// character, and a backslash or a line break still broke the JSON.
    #[test]
    fn int380_json_synthesis_event_is_not_pasted() {
        none("domains/synthesis/mod.rs", concat!("\"bri", "ef\":\"{}\""));
    }

    /// deploy/mod.rs 153. The tool, version and outcome are typed on the command line.
    #[test]
    fn int380_json_deploy_event_is_not_pasted() {
        none("domains/deploy/mod.rs", concat!("\"to", "ol\":\"{}\""));
    }

    /// security/mod.rs 1147. The patch name is typed.
    #[test]
    fn int380_json_security_simulate_event_is_not_pasted() {
        none("domains/security/mod.rs", concat!("\"pat", "ch\":\"{}\""));
    }

    /// narrative/mod.rs 214. --since is typed.
    #[test]
    fn int380_json_narrative_event_is_not_pasted() {
        none("domains/narrative/mod.rs", concat!("\"sin", "ce\":\"{}\""));
    }

    /// snapshot/mod.rs. The tool, decision and policy lists and the template of render_json.
    #[test]
    fn int380_json_snapshot_render_does_not_paste_text() {
        let rel = "domains/snapshot/mod.rs";
        for needle in [
            concat!("\"na", "me\":\"{}\""),
            concat!("\"descrip", "tion\":\"{}\""),
            concat!("r#\"", "\"{}\"\"#"),
            concat!("\"git_", "remote\": \"{}\""),
            concat!("\"vers", "ion\": \"{}\""),
            concat!("\"da", "te\": \"{}\""),
            concat!("desc.", "replace('\"'"),
        ] {
            none(rel, needle);
        }
    }
}
