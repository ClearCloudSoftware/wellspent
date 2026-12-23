//! Reads Claude Code's transcripts.

use crate::{
    extract::{Call, Found, Response},
    prices,
};
use jiff::Timestamp;
use serde::Deserialize;
use std::{
    error::Error,
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

/// The start of any transcript line, enough to tell whether the rest matters.
#[derive(Deserialize)]
struct Kind<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    session_id: String,
    timestamp: Option<Timestamp>,
    cwd: Option<String>,
    is_sidechain: Option<bool>,
    request_id: Option<String>,
    message: Option<Message>,
    worktree_session: Option<Worktree>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Worktree {
    worktree_path: String,
    original_cwd: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_creation: Option<CacheCreation>,
    pub speed: Option<String>,
    pub inference_geo: Option<String>,
    iterations: Option<Vec<Iteration>>,
}

#[derive(Deserialize)]
struct CacheCreation {
    ephemeral_1h_input_tokens: u64,
}

/// One step of a response. Advisor calls appear only here, not in the response's own token counts.
#[derive(Deserialize)]
struct Iteration {
    #[serde(rename = "type")]
    kind: String,
    model: Option<String>,
    #[serde(flatten)]
    usage: Usage,
}

impl Usage {
    /// Tokens written to the five-minute and the one-hour cache.
    pub fn cache_writes(&self) -> (u64, u64) {
        let hour = self.cache_creation.as_ref().map_or(0, |c| c.ephemeral_1h_input_tokens);
        (self.cache_creation_input_tokens.saturating_sub(hour), hour)
    }

    /// Everything but cache reads.
    fn tokens(&self) -> u64 {
        let (write_5m, write_1h) = self.cache_writes();
        self.input_tokens + self.output_tokens + write_5m + write_1h
    }
}

/// Reads all transcripts, or returns `None` if there are none because Claude Code was never used.
pub fn read(home: &Path) -> Result<Option<Found>, Box<dyn Error>> {
    let folder = home.join(".claude/projects");
    if !folder.exists() {
        return Ok(None);
    }
    let mut files = Vec::new();
    transcripts(&folder, &mut files)?;
    let next = AtomicUsize::new(0);
    let mut found = Found::default();
    thread::scope(|scope| {
        let read = || {
            let mut part = Found::default();
            while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                if read_transcript(file, &mut part).is_err() {
                    part.unreadable += 1;
                }
            }
            part
        };
        let threads = thread::available_parallelism().map_or(1, |n| n.get());
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(read)).collect();
        for worker in workers {
            found.absorb(worker.join().expect("a transcript reader crashed"));
        }
    });
    Ok(Some(found))
}

fn transcripts(folder: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            transcripts(&path, files)?;
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            files.push(path);
        }
    }
    Ok(())
}

fn read_transcript(path: &Path, found: &mut Found) -> io::Result<()> {
    let mut file = BufReader::with_capacity(1 << 20, File::open(path)?);
    let mut line = Vec::new();
    while file.read_until(b'\n', &mut line)? > 0 {
        // A last line without a line break is still being written, and will be complete on the next run.
        if read_record(&line, found).is_err() && line.ends_with(b"\n") {
            found.unreadable += 1;
        }
        line.clear();
    }
    Ok(())
}

fn read_record(line: &[u8], found: &mut Found) -> serde_json::Result<()> {
    let Kind { kind: Some("user" | "assistant" | "worktree-state") } = serde_json::from_slice(line)? else {
        return Ok(());
    };
    let record: Record = serde_json::from_slice(line)?;
    if let Some(worktree) = record.worktree_session {
        found.origins.insert(worktree.worktree_path, worktree.original_cwd);
    }
    let Some(time) = record.timestamp else { return Ok(()) };
    let session = record.session_id;
    found.moments.entry(session.clone()).or_default().push(time);
    if let Some(folder) = record.cwd {
        found.start(session.clone(), (record.is_sidechain == Some(true), time, folder));
    }
    if let Some(Message { id: Some(id), model: Some(model), usage: Some(mut usage) }) = record.message
        && model != "<synthetic>"
    {
        let advisors = usage.iterations.take().unwrap_or_default().into_iter();
        let advisors = advisors.filter(|i| i.kind == "advisor_message");
        let mut calls = vec![call(model, &usage)];
        calls.extend(advisors.map(|i| call(i.model.unwrap_or_default(), &i.usage)));
        found.response((id, record.request_id), Response { session, time, calls });
    }
    Ok(())
}

fn call(model: String, usage: &Usage) -> Call {
    let cost = prices::cost(&model, usage);
    Call { model, tokens: usage.tokens(), cache_reads: usage.cache_read_input_tokens, cost }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        extract::{TEMPORARY, tests::folder},
        history::Month,
    };
    use jiff::tz::TimeZone;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    /// An assistant record in the shape Claude Code writes: 1 input, 10 cache write and 1000 cache read tokens.
    fn reply(session: &str, id: &str, time: &str, cwd: &str, output: u64) -> Value {
        json!({
            "type": "assistant", "sessionId": session, "requestId": format!("req_{id}"), "timestamp": time,
            "cwd": cwd, "isSidechain": false, "version": "2.1.355", "gitBranch": "main",
            "message": {
                "id": id, "type": "message", "role": "assistant", "model": "claude-opus-5-5",
                "content": [{"type": "text", "text": "Hi"}],
                "usage": {
                    "input_tokens": 1, "output_tokens": output,
                    "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 10,
                    "cache_creation": {"ephemeral_5m_input_tokens": 10, "ephemeral_1h_input_tokens": 0},
                    "service_tier": "standard", "inference_geo": "global", "speed": "standard", "iterations": null
                }
            }
        })
    }

    fn write(root: &Path, file: &str, records: &[Value]) {
        let path = root.join(".claude/projects").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, records.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();
    }

    fn run(root: &Path) -> BTreeMap<String, Month> {
        let found = read(root).unwrap().unwrap();
        let mut folders = BTreeMap::new();
        found.find_projects(&mut folders);
        found.summarize(&folders, &TimeZone::get("Europe/Istanbul").unwrap())
    }

    #[test]
    fn counts_a_response_once_however_often_it_is_recorded() {
        let root = folder("repeats");
        let time = "2026-11-03T10:00:00.000Z";
        write(
            &root,
            "p/s1.jsonl",
            &[reply("s1", "m1", time, "/nowhere/app", 5), reply("s1", "m1", time, "/nowhere/app", 20)],
        );
        write(&root, "p/s2.jsonl", &[reply("s2", "m1", time, "/nowhere/app", 20)]);
        let month = &run(&root)["2026-11"];
        assert_eq!((month.total.responses, month.total.sessions), (1, 1));
        assert_eq!((month.total.tokens, month.total.cache_reads), (31, 1000));
        assert_eq!(month.projects["/nowhere/app"], month.total);
    }

    #[test]
    fn counts_advisor_calls_recorded_inside_a_response() {
        let root = folder("advisor");
        let mut record = reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/app", 20);
        record["message"]["usage"]["iterations"] = json!([
            {"type": "message", "input_tokens": 1, "output_tokens": 20, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 10},
            {"type": "advisor_message", "model": "claude-fable-5-2", "input_tokens": 1_000_000, "output_tokens": 100_000,
             "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
        ]);
        write(&root, "p/s1.jsonl", &[record]);
        let total = &run(&root)["2026-11"].total;
        assert_eq!((total.responses, total.tokens), (1, 1_100_031));
        assert_eq!(total.cost, 12.0); // $8 of input and $4 of output on Fable 5.2, plus a fraction of a cent.
    }

    #[test]
    fn a_session_with_only_error_placeholders_does_not_count() {
        let root = folder("placeholder");
        let mut record = reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/app", 0);
        record["message"]["model"] = json!("<synthetic>");
        write(&root, "p/s1.jsonl", &[record]);
        assert!(run(&root).is_empty());
    }

    #[test]
    fn active_time_counts_parallel_sessions_once_and_skips_pauses_over_15_minutes() {
        let root = folder("active");
        let at = |session: &str, cwd: &str, minutes: &[&str]| -> Vec<Value> {
            let ids = minutes.iter().map(|m| (m, format!("{session}-{m}")));
            ids.map(|(m, id)| reply(session, &id, &format!("2026-11-03T10:{m}:00Z"), cwd, 1)).collect()
        };
        // 20 minutes, a 16-minute pause, 4 minutes, then a pause of exactly 15 minutes, which still counts.
        write(&root, "p/s1.jsonl", &at("s1", "/nowhere/a", &["00", "10", "20", "36", "40", "55"]));
        write(&root, "p/s2.jsonl", &at("s2", "/nowhere/b", &["05", "15"]));
        let month = &run(&root)["2026-11"];
        assert_eq!(month.total.active_hours, 0.65);
        assert_eq!(month.projects["/nowhere/a"].active_hours, 0.65);
        assert_eq!(month.projects["/nowhere/b"].active_hours, 0.17);
    }

    #[test]
    fn months_follow_local_time_and_a_session_counts_in_each_of_them() {
        let root = folder("months");
        write(
            &root,
            "p/s1.jsonl",
            &[
                reply("s1", "m1", "2026-10-31T20:30:00Z", "/nowhere/app", 1), // 23:30 in Istanbul
                reply("s1", "m2", "2026-10-31T21:30:00Z", "/nowhere/app", 1), // 00:30 the next day
            ],
        );
        let months = run(&root);
        assert_eq!((months["2026-10"].total.sessions, months["2026-11"].total.sessions), (1, 1));
        assert_eq!(months["2026-11"].first_day, "2026-11-01");
    }

    #[test]
    fn subagents_belong_to_the_session_that_started_them() {
        let root = folder("subagents");
        let mut helper = reply("s1", "m1", "2026-11-03T09:00:00Z", "/nowhere/elsewhere", 1);
        helper["isSidechain"] = json!(true);
        helper["agentId"] = json!("a1");
        write(&root, "p/s1/subagents/agent-a1.jsonl", &[helper]);
        write(&root, "p/s1.jsonl", &[reply("s1", "m2", "2026-11-03T10:00:00Z", "/nowhere/app", 1)]);
        let month = &run(&root)["2026-11"];
        assert_eq!(month.projects.keys().collect::<Vec<_>>(), ["/nowhere/app"]);
        assert_eq!((month.total.sessions, month.total.responses), (1, 2));
    }

    #[test]
    fn subfolders_and_worktrees_merge_into_their_repository() {
        let root = folder("repository");
        let (repo, worktree) = (root.join("repo"), root.join("worktree"));
        fs::create_dir_all(repo.join(".git/worktrees/worktree")).unwrap();
        fs::create_dir_all(repo.join("src/deep")).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(worktree.join(".git"), format!("gitdir: {}/.git/worktrees/worktree\n", repo.display())).unwrap();
        for (i, start) in [&repo, &repo.join("src/deep"), &worktree, &repo.join("deleted/since")].iter().enumerate() {
            let session = format!("s{i}");
            let record = reply(&session, &format!("m{i}"), "2026-11-03T10:00:00Z", start.to_str().unwrap(), 1);
            write(&root, &format!("p/{session}.jsonl"), &[record]);
        }
        let month = &run(&root)["2026-11"];
        assert_eq!(month.projects.keys().collect::<Vec<_>>(), [repo.to_str().unwrap()]);
        assert_eq!(month.total.sessions, 4);
    }

    #[test]
    fn a_deleted_worktree_still_leads_to_its_project() {
        let root = folder("deleted-worktree");
        write(
            &root,
            "p/s1.jsonl",
            &[
                reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/worktree", 1),
                json!({"type": "worktree-state", "sessionId": "s1", "worktreeSession": {
                    "worktreePath": "/nowhere/worktree", "originalCwd": "/nowhere/app", "worktreeName": "worktree"
                }}),
                json!({"type": "worktree-state", "sessionId": "s1", "worktreeSession": null}),
            ],
        );
        assert_eq!(run(&root)["2026-11"].projects.keys().collect::<Vec<_>>(), ["/nowhere/app"]);
        assert_eq!(read(&root).unwrap().unwrap().unreadable, 0);
    }

    #[test]
    fn sessions_in_temporary_folders_share_one_project() {
        let root = folder("temporary");
        write(&root, "p/s1.jsonl", &[reply("s1", "m1", "2026-11-03T10:00:00Z", "/private/tmp/try/proj", 1)]);
        write(&root, "p/s2.jsonl", &[reply("s2", "m2", "2026-11-03T10:00:00Z", "/private/var/folders/zy/T/x/proj", 1)]);
        let month = &run(&root)["2026-11"];
        assert_eq!(month.projects.keys().collect::<Vec<_>>(), [TEMPORARY]);
        assert_eq!(month.projects[TEMPORARY].sessions, 2);
    }

    #[test]
    fn remembers_the_project_of_a_folder_that_is_gone() {
        let root = folder("remembers");
        write(&root, "p/s1.jsonl", &[reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/repo/sub", 1)]);
        let known = BTreeMap::from([("/nowhere/repo/sub".to_string(), "/nowhere/repo".to_string())]);
        let mut folders = known.clone();
        read(&root).unwrap().unwrap().find_projects(&mut folders);
        assert_eq!(folders, known);
    }

    #[test]
    fn reports_unreadable_lines_but_not_one_still_being_written() {
        let root = folder("unreadable");
        let mut broken = reply("s1", "m2", "2026-11-03T10:01:00Z", "/nowhere/app", 1);
        broken["message"]["usage"]["output_tokens"] = json!("many");
        write(&root, "p/s1.jsonl", &[reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/app", 1), broken]);
        let path = root.join(".claude/projects/p/s1.jsonl");
        let unfinished = fs::read_to_string(&path).unwrap() + "{\"type\":\"assistant\",\"sessi";
        fs::write(&path, unfinished).unwrap();
        assert_eq!(run(&root)["2026-11"].total.responses, 1);
        assert_eq!(read(&root).unwrap().unwrap().unreadable, 1);
    }
}
