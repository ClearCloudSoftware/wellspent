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
    Command::new(env!("CARGO_BIN_EXE_wellspent")).arg("update").env("HOME", home).output().unwrap()
}

/// The statistics the app shows, as the last update left them.
fn report(home: &Path) -> String {
    fs::read_to_string(home.join("Library/Caches/wellspent/report.json")).unwrap()
}

#[test]
fn history_outlives_the_transcripts() {
    let home = home("outlives");
    let history = home.join("Library/Application Support/wellspent/history.json");
    assert!(update(&home).status.success());
    let before = fs::read_to_string(&history).unwrap();
    assert!(before.contains("/nowhere/app") && before.contains("\"cost\": 20.0"), "{before}");

    fs::remove_file(home.join(".claude/projects/p/s1.jsonl")).unwrap();
    assert!(update(&home).status.success());
    let months = |text: &str| {
        serde_json::from_str::<serde_json::Value>(text).unwrap()["agents"]["claude-code"]["months"].clone()
    };
    assert_eq!(months(&fs::read_to_string(&history).unwrap()), months(&before));

    assert!(report(&home).contains("/nowhere/app"));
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
    let history = || fs::read_to_string(home.join("Library/Application Support/wellspent/history.json")).unwrap();
    let output = update(&home);
    assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
    let before = history();
    assert!(before.contains("claude-code") && before.contains("\"cost\": 0.5"), "{before}");
    assert!(report(&home).contains("All agents") && report(&home).contains("\"cost\":20.5"));

    fs::write(database, "not a database, but long enough to look like a file that might be one").unwrap();
    let output = update(&home);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("OpenCode could not be read"));
    assert!(report(&home).contains("OpenCode could not be read"));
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
    let history = home.join("Library/Application Support/wellspent/history.json");
    fs::create_dir_all(history.parent().unwrap()).unwrap();
    fs::write(&history, "not json").unwrap();
    let output = update(&home);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("history.json"));
    assert_eq!(fs::read_to_string(&history).unwrap(), "not json");
}

/// Shows the last update in the app's page, but without a window, and then runs a script. Returns the page.
fn shown(home: &Path, script: &str) -> String {
    let page = include_str!("../src/report.html").split_once("<script>").unwrap().1.split_once("</script>").unwrap().0;
    let window = "const parts = {}, document = {
        getElementById: (id) => parts[id] ??= { querySelector: () => ({}), querySelectorAll: () => [] },
        addEventListener() {} };";
    let script = format!(
        "{window}\n{page}\nshow({});\n{script};\nObject.values(parts).map((p) => p.innerHTML).join('')",
        report(home)
    );
    let output = Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", &script]).output().unwrap();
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

    let page = shown(&home, "");
    assert!(page.contains("<strong>$241</strong>") && page.contains("March 2025, $220"), "{page}");
    assert!(
        page.contains("4 other projects") && !page.contains(">0</div>"),
        "a month without usage has no number: {page}"
    );
    assert!(page.contains("&#60;u&#62;1") && !page.contains("<u>"), "{page}");

    let page = shown(&home, "Object.assign(state, { view: '2', month: '2026-11', measure: 'tokens' }); draw()");
    assert!(page.contains("<b>7</b> tokens") && page.contains("March 2025, 0"), "{page}");
}

#[test]
fn new_numbers_keep_what_was_chosen() {
    let home = home("chosen");
    assert!(update(&home).status.success());
    let next = "show({ ...data, month: '2031-02', updated: 'later' })";
    assert!(shown(&home, next).contains("February <span>so far"), "the current month moves along");
    let page = shown(&home, &format!("state.month = '2026-11'; {next}"));
    assert!(page.contains("November <span>2026"), "{page}");
    let page = shown(&home, "tell('it <b>failed')");
    assert!(page.contains("It &#60;b&#62;failed") && page.contains("<strong>$20</strong>"), "{page}");
}

#[test]
fn updates_at_the_same_time_do_not_disturb_each_other() {
    let home = home("together");
    for _ in 0..5 {
        let _ = fs::remove_file(home.join("Library/Application Support/wellspent/history.json"));
        let mut program = Command::new(env!("CARGO_BIN_EXE_wellspent"));
        program.arg("update").env("HOME", &home);
        let running: Vec<_> = (0..8).map(|_| program.spawn().unwrap()).collect();
        let results: Vec<_> = running.into_iter().map(|mut each| each.wait().unwrap().success()).collect();
        assert_eq!(results, [true; 8]);
    }
}

#[test]
fn the_app_can_be_installed_again_but_never_replaces_another_one() {
    let folder = home("install");
    let app = folder.join("Wellspent.app");
    let install_in =
        |folder: &Path| Command::new(env!("CARGO_BIN_EXE_wellspent")).arg("install-app").arg(folder).output().unwrap();
    let install = || install_in(&folder);
    let works = |program: &Path, args: &[&str]| Command::new(program).args(args).output().unwrap().status.success();
    let (info, app_path) = (app.join("Contents/Info.plist"), app.to_str().unwrap());
    for _ in 0..2 {
        let output = install();
        assert!(output.status.success(), "{output:?}");
        assert!(works(Path::new("/usr/bin/plutil"), &["-lint", info.to_str().unwrap()]));
        assert!(works(Path::new("/usr/bin/codesign"), &["--verify", "--strict", app_path]));
        assert!(works(&app.join("Contents/MacOS/wellspent"), &["help"]));
        assert!(fs::read(app.join("Contents/Resources/AppIcon.icns")).unwrap().starts_with(b"icns"));
        let text = |name: &str| fs::read_to_string(app.join("Contents/Resources").join(name)).unwrap();
        assert!(text("LICENSE").contains("Apache License") && text("NOTICE").contains("Lucide"));
    }
    fs::write(&info, "another app").unwrap();
    assert!(!install().status.success());
    assert_eq!(fs::read_to_string(&info).unwrap(), "another app");
    let output = install_in(&info);
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot write to"), "{output:?}");
    fs::remove_dir_all(&folder).unwrap(); // macOS would list it as a second Wellspent.
}
