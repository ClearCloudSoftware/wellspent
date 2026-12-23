//! Monthly usage statistics for coding agents.

mod extract;
mod history;
mod prices;

use history::History;
use jiff::{ZonedDateTime, tz::TimeZone};
use serde_json::{Value, json};
use std::{
    env,
    error::Error,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str = "\
agent-stats            update the history and open the report
agent-stats update     update the history and the report without opening it
agent-stats daily on   update every day in the background
agent-stats daily off  stop updating in the background";

/// The name of the background job.
const JOB: &str = "agent-stats.daily";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => update().and_then(|report| run("open", &[&report.to_string_lossy()])),
        ["update"] => update().map(drop),
        ["daily", "on"] => daily(true),
        ["daily", "off"] => daily(false),
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(format!("unknown command\n\n{USAGE}").into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("agent-stats: {error}");
            ExitCode::FAILURE
        }
    }
}

fn home() -> Result<PathBuf> {
    Ok(env::home_dir().ok_or("cannot find your home folder")?)
}

/// Brings the history up to date and writes a fresh report. Returns the report's path.
fn update() -> Result<PathBuf> {
    let home = home()?;
    let claude = home.join(".claude");
    let file = home.join("Library/Application Support/agent-stats/history.json");
    let mut history = History::load(&file)?;

    let agent = history.agents.entry("claude-code".to_string()).or_default();
    let transcripts = claude.join("projects");
    let found = extract::extract(&transcripts, &agent.folders, &TimeZone::system())
        .map_err(|error| format!("cannot read {}: {error}", transcripts.display()))?;
    agent.merge(found.months);
    agent.folders = found.folders;
    let data = json!({
        "months": agent.months,
        "home": home,
        "updated": ZonedDateTime::now().strftime("%Y-%m-%d %H:%M").to_string(),
        "keepDays": transcript_days(&claude),
        "unreadable": found.unreadable,
    });
    history.save(&file)?;
    if found.unreadable > 0 {
        eprintln!("agent-stats: unreadable transcript lines: {}", found.unreadable);
    }

    let report = home.join("Library/Caches/agent-stats/report.html");
    fs::create_dir_all(home.join("Library/Caches/agent-stats"))?;
    // Escaping "<" keeps a folder name from ending the script it is embedded in.
    let data = data.to_string().replace('<', "\\u003c");
    fs::write(&report, include_str!("report.html").replace("\"DATA\"", &data))?;
    Ok(report)
}

/// How many days Claude Code keeps transcripts. It keeps them for 30 unless told otherwise.
fn transcript_days(claude: &Path) -> u64 {
    let settings = fs::read_to_string(claude.join("settings.json")).unwrap_or_default();
    let settings: Value = serde_json::from_str(&settings).unwrap_or_default();
    settings["cleanupPeriodDays"].as_u64().unwrap_or(30)
}

/// Turns the daily background update on or off, using the scheduler built into macOS.
fn daily(on: bool) -> Result<()> {
    let home = home()?;
    let job = home.join(format!("Library/LaunchAgents/{JOB}.plist"));
    let user = format!("gui/{}", fs::metadata(&home)?.uid());
    // Always remove the job first, so that turning it on again picks up a program that has moved.
    Command::new("launchctl").args(["bootout", &format!("{user}/{JOB}")]).stderr(Stdio::null()).status()?;
    if !on {
        if job.exists() {
            fs::remove_file(&job)?;
        }
        println!("The daily update is off.");
        return Ok(());
    }
    let xml = |path: PathBuf| path.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;");
    let (program, log) = (xml(env::current_exe()?), xml(home.join("Library/Logs/agent-stats.log")));
    fs::create_dir_all(home.join("Library/LaunchAgents"))?;
    fs::write(
        &job,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{JOB}</string>
  <key>ProgramArguments</key><array><string>{program}</string><string>update</string></array>
  <key>StartCalendarInterval</key><dict><key>Hour</key><integer>12</integer><key>Minute</key><integer>0</integer></dict>
  <key>ProcessType</key><string>Background</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#
        ),
    )?;
    run("launchctl", &["bootstrap", &user, &job.to_string_lossy()])?;
    println!("agent-stats now updates every day at noon, or when your Mac next wakes up after that.");
    Ok(())
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program).args(args).status()?;
    if status.success() { Ok(()) } else { Err(format!("{program} {} failed", args.join(" ")).into()) }
}
