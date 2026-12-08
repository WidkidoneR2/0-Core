//! INT-391. Status must not turn a missing events table into zero.

use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn scratch() -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "int391-insightd-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn db_file(home: &std::path::Path, sql: &str) -> PathBuf {
    let path = home.join("ledger.db");
    let out = Command::new("python3")
        .arg("-c")
        .arg("import sqlite3,sys; sqlite3.connect(sys.argv[1]).executescript(sys.argv[2])")
        .arg(&path)
        .arg(sql)
        .output()
        .expect("python sqlite");
    assert!(out.status.success(), "{:?}", out);
    path
}

fn run(home: &std::path::Path, db: &std::path::Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_zero-insightd"))
        .arg("status")
        .env("HOME", home)
        .env("ZERO_STATE_DIR", home.join("state"))
        .env("ZERO_STATE_DB", db)
        .output()
        .expect("spawn zero-insightd")
}

fn body(o: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn int391_f0168_status_without_tables_is_not_0() {
    let home = scratch();
    let db = db_file(
        &home,
        "CREATE TABLE shell_history (id INTEGER PRIMARY KEY, command TEXT);",
    );
    let o = run(&home, &db);
    let _ = std::fs::remove_dir_all(&home);
    let text = body(&o);
    assert_eq!(o.status.code(), Some(1), "{text}");
    assert!(text.contains("not available"), "{text}");
    assert!(!text.contains("events observed:     0"), "{text}");
}

#[test]
fn int391_f0168_status_with_tables_still_counts() {
    let home = scratch();
    let db = db_file(
        &home,
        "CREATE TABLE shell_history (id INTEGER PRIMARY KEY, command TEXT);
         CREATE TABLE zero_events (id INTEGER PRIMARY KEY);
         CREATE TABLE insights (id INTEGER PRIMARY KEY, shown INTEGER);
         INSERT INTO zero_events (id) VALUES (1);
         INSERT INTO zero_events (id) VALUES (2);",
    );
    let o = run(&home, &db);
    let _ = std::fs::remove_dir_all(&home);
    let text = body(&o);
    assert_eq!(o.status.code(), Some(0), "{text}");
    assert!(text.contains('2'), "{text}");
}
