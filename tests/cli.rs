//! Runs the real program in a throwaway home folder.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const REPLY: &str = r#"{"type":"assistant","sessionId":"s1","requestId":"r1","timestamp":"2026-11-03T10:00:00Z","cwd":"/nowhere/app","isSidechain":false,"message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":1,"output_tokens":1000000}}}"#;

fn home(name: &str) -> PathBuf {
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(home.join(".claude/projects/p")).unwrap();
    fs::write(home.join(".claude/projects/p/s1.jsonl"), format!("{REPLY}\n")).unwrap();
    home
}

fn update(home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agent-stats")).arg("update").env("HOME", home).output().unwrap()
}

#[test]
fn history_outlives_the_transcripts() {
    let home = home("outlives");
    let history = home.join("Library/Application Support/agent-stats/history.json");
    assert!(update(&home).status.success());
    let before = fs::read_to_string(&history).unwrap();
    assert!(before.contains("/nowhere/app") && before.contains("\"cost\": 20.0"), "{before}");

    fs::remove_file(home.join(".claude/projects/p/s1.jsonl")).unwrap();
    assert!(update(&home).status.success());
    let months = |text: &str| {
        serde_json::from_str::<serde_json::Value>(text).unwrap()["agents"]["claude-code"]["months"].clone()
    };
    assert_eq!(months(&fs::read_to_string(&history).unwrap()), months(&before));

    let page = fs::read_to_string(home.join("Library/Caches/agent-stats/report.html")).unwrap();
    assert!(page.contains("/nowhere/app"));
}

#[test]
fn a_damaged_history_is_reported_and_left_alone() {
    let home = home("damaged");
    let history = home.join("Library/Application Support/agent-stats/history.json");
    fs::create_dir_all(history.parent().unwrap()).unwrap();
    fs::write(&history, "not json").unwrap();
    let output = update(&home);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("history.json"));
    assert_eq!(fs::read_to_string(&history).unwrap(), "not json");
}
