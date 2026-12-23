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

/// Adds an OpenCode database with one reply, a minute after the one in Claude Code.
fn add_opencode(home: &Path) -> PathBuf {
    let database = home.join(".local/share/opencode/opencode.db");
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    let sql = r#"create table project (id, worktree);
        create table session (id, project_id, parent_id, directory, time_created);
        create table message (id, session_id, time_created, time_updated, data);
        create table part (id, message_id, session_id, time_created, time_updated, data);
        insert into session values ('s2', 'global', null, '/nowhere/app', 1793700060000);
        insert into message values ('m2', 's2', 1793700060000, 1793700060000,
            '{"role":"assistant","modelID":"glm","cost":0.5,"tokens":{"input":7,"output":0,"reasoning":0,"cache":{"write":0,"read":0}}}');"#;
    assert!(Command::new("/usr/bin/sqlite3").arg(&database).arg(sql).status().unwrap().success());
    database
}

#[test]
fn a_problem_with_one_agent_does_not_stop_the_others() {
    let home = home("problem");
    let database = add_opencode(&home);
    let history = || fs::read_to_string(home.join("Library/Application Support/agent-stats/history.json")).unwrap();
    let page = || fs::read_to_string(home.join("Library/Caches/agent-stats/report.html")).unwrap();
    let output = update(&home);
    assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
    let before = history();
    assert!(before.contains("claude-code") && before.contains("\"cost\": 0.5"), "{before}");
    assert!(page().contains("All agents") && page().contains("\"cost\":20.5"));

    fs::write(database, "not a database, but long enough to look like a file that might be one").unwrap();
    let output = update(&home);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("OpenCode could not be read"));
    assert!(page().contains("OpenCode could not be read"));
    assert_eq!(history(), before);
}

#[test]
fn works_with_opencode_alone_and_says_when_there_is_nothing() {
    let home = home("alone");
    fs::remove_dir_all(home.join(".claude")).unwrap();
    let output = update(&home);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no sessions"));
    add_opencode(&home);
    assert!(update(&home).status.success());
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

/// Runs the report's own script without a browser. Returns the page it builds after the given choices.
fn shown(home: &Path, choices: &str) -> String {
    let report = fs::read_to_string(home.join("Library/Caches/agent-stats/report.html")).unwrap();
    let script = report.split_once("<script>").unwrap().1.split_once("</script>").unwrap().0;
    let browser = "const parts = {}, document = {
        getElementById: (id) => parts[id] ??= { querySelector: () => ({}) }, addEventListener() {} };";
    let ask = format!("Object.assign(state, {choices}); draw(); Object.values(parts).map((p) => p.innerHTML).join('')");
    let output = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", &format!("{browser}\n{script}\n{ask}")])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn the_report_adds_up_and_reaches_old_months() {
    let home = home("report");
    for i in 0..11 {
        let old = REPLY.replace("\"s1\"", &format!("\"s1{i}\"")).replace("\"r1\"", &format!("\"r1{i}\""));
        let old = old.replace("\"m1\"", &format!("\"m1{i}\"")).replace("/nowhere/app", &format!("/nowhere/<u>{i}"));
        fs::write(home.join(format!(".claude/projects/p/old{i}.jsonl")), old.replace("2026-11", "2025-03")).unwrap();
    }
    add_opencode(&home);
    assert!(update(&home).status.success());

    let page = shown(&home, "{}");
    assert!(page.contains("<strong>$241</strong>") && page.contains("March 2025, $220"), "{page}");
    assert!(
        page.contains("4 other projects") && !page.contains(">0</div>"),
        "a month without usage has no number: {page}"
    );
    assert!(page.contains("&#60;u&#62;1") && !page.contains("<u>"), "{page}");

    let page = shown(&home, "{ view: '2', month: '2026-11', measure: 'tokens' }");
    assert!(page.contains("<b>7</b> tokens") && page.contains("March 2025, 0"), "{page}");
}
