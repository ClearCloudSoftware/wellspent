//! Monthly usage statistics for coding agents.

mod app;
mod claude_code;
mod extract;
mod history;
mod opencode;
mod prices;

use extract::Found;
use history::History;
use jiff::{ZonedDateTime, tz::TimeZone};
use serde_json::{Value, json};
use std::{
    env,
    error::Error,
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Reader = fn(&Path) -> Result<Option<Found>>;

const USAGE: &str = "\
agent-stats              open the app
agent-stats install-app  put the app in your Applications folder
agent-stats update       update the history without opening the app
agent-stats daily on     update every day in the background
agent-stats daily off    stop updating in the background";

/// The statistics from the last update, below the home folder. The app shows them until it has newer ones.
const REPORT: &str = "Library/Caches/agent-stats/report.json";

/// What each agent is called in the history and in the report, and what reads its sessions.
const AGENTS: [(&str, &str, Reader); 2] =
    [("claude-code", "Claude Code", claude_code::read), ("opencode", "OpenCode", opencode::read)];

/// The name of the background job.
const JOB: &str = "agent-stats.daily";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] if app::is_running() => app::open(),
        [] => run("open", &["-b", app::ID])
            .map_err(|_| "the app did not open. If it is not installed yet, run: agent-stats install-app".into()),
        ["install-app"] => app::install(Path::new("/Applications")),
        ["install-app", folder] => app::install(Path::new(folder)),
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

/// What the last update found, if there was one.
fn last_update() -> Option<Value> {
    serde_json::from_slice(&fs::read(home().ok()?.join(REPORT)).ok()?).ok()
}

/// Brings the history up to date. Returns the statistics for the app.
fn update() -> Result<Value> {
    let home = home()?;
    let zone = TimeZone::system();
    let folder = home.join("Library/Application Support/agent-stats");
    fs::create_dir_all(&folder)?;
    // The app and the daily update can run at the same time. This lock ends with the function.
    let lock = File::open(&folder)?;
    lock.lock()?;
    let file = folder.join("history.json");
    let mut history = History::load(&file)?;

    let mut all = Found::default();
    let mut problems = Vec::new();
    for (key, name, read) in AGENTS {
        match read(&home) {
            Ok(Some(found)) => {
                if found.unreadable > 0 {
                    problems.push(format!(
                        "Some records of {name} could not be read ({}), so usage may be missing. \
                         {name} may have changed its format.",
                        found.unreadable
                    ));
                }
                found.find_projects(&mut history.folders);
                let months = found.summarize(&history.folders, &zone);
                history.agents.entry(key.to_string()).or_default().merge(months);
                all.absorb(found);
            }
            Ok(None) => {}
            Err(error) => {
                problems.push(format!("{name} could not be read, so its numbers are not up to date: {error}"));
            }
        }
    }
    history.merge_hours(all.summarize(&history.folders, &zone));
    problems.iter().for_each(|problem| eprintln!("agent-stats: {problem}"));

    let mut views = Vec::new();
    for (key, name, _) in AGENTS {
        if let Some(agent) = history.agents.get(key).filter(|agent| !agent.months.is_empty()) {
            views.push(json!({"name": name, "months": agent.months}));
        }
    }
    match views.len() {
        0 => return Err("no sessions of Claude Code or OpenCode were found on this Mac".into()),
        1 => {}
        _ => views.insert(0, json!({"name": "All agents", "months": history.together()})),
    }
    history.save(&file)?;
    let claude = home.join(".claude");
    let now = ZonedDateTime::now();
    let data = json!({
        "views": views,
        "home": home,
        "month": now.strftime("%Y-%m").to_string(),
        "updated": now.strftime("%b %-d, %H:%M").to_string(),
        "keepDays": claude.join("projects").exists().then(|| transcript_days(&claude)),
        "problems": problems,
    });
    let report = home.join(REPORT);
    fs::create_dir_all(report.parent().ok_or("the report needs a folder")?)?;
    fs::write(report, data.to_string())?;
    Ok(data)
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
