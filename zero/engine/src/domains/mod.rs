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
