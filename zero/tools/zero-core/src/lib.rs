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

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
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
    fn production_lines(text: &str) -> Vec<(usize, &str)> {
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
