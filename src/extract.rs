//! Reads Claude Code's transcripts and turns them into monthly totals.

use crate::{
    history::{Month, Totals},
    prices,
};
use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use serde::Deserialize;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet, hash_map::Entry},
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

/// Longer pauses than this don't count as active time.
const PAUSE: SignedDuration = SignedDuration::from_mins(15);

/// The name under which sessions started in temporary folders are grouped.
pub const TEMPORARY: &str = "Temporary folders";
const TEMPORARY_FOLDERS: [&str; 4] = ["/tmp/", "/private/tmp/", "/var/folders/", "/private/var/folders/"];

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

    fn tokens(&self) -> u64 {
        let (write_5m, write_1h) = self.cache_writes();
        self.input_tokens + self.output_tokens + write_5m + write_1h
    }
}

struct Response {
    session: String,
    time: Timestamp,
    /// The response itself, then the advisor calls made for it.
    calls: Vec<(String, Usage)>,
}

impl Response {
    /// Orders records of the same response, which is written repeatedly while it streams in and again when a
    /// session is copied. The most complete one wins, then the earliest.
    fn rank(&self) -> (usize, u64, Reverse<(Timestamp, &str)>) {
        (self.calls.len(), self.calls[0].1.output_tokens, Reverse((self.time, &self.session)))
    }
}

#[derive(Default)]
pub struct Extraction {
    pub months: BTreeMap<String, Month>,
    pub folders: BTreeMap<String, String>,
    /// Complete lines that could not be understood, a sign that the transcript format changed.
    pub unreadable: u64,
}

/// Reads every transcript under `root`. `known` holds projects of folders seen on earlier runs.
pub fn extract(root: &Path, known: &BTreeMap<String, String>, zone: &TimeZone) -> io::Result<Extraction> {
    let mut files = Vec::new();
    transcripts(root, &mut files)?;
    let next = AtomicUsize::new(0);
    let mut found = Found::default();
    thread::scope(|scope| {
        let read = || {
            let mut part = Found::default();
            while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                if part.read(file).is_err() {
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
    Ok(found.summarize(known, zone))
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

/// Everything of interest in the transcripts, before it is summed up.
#[derive(Default)]
struct Found {
    responses: HashMap<(String, Option<String>), Response>,
    /// When each session showed any activity.
    moments: HashMap<String, Vec<Timestamp>>,
    /// The folder each session started in: its first record, preferring its own over those of its subagents.
    starts: HashMap<String, (bool, Timestamp, String)>,
    /// Worktree folders and the folder each was created from.
    worktrees: HashMap<String, String>,
    unreadable: u64,
}

impl Found {
    fn read(&mut self, path: &Path) -> io::Result<()> {
        let mut file = BufReader::with_capacity(1 << 20, File::open(path)?);
        let mut line = Vec::new();
        while file.read_until(b'\n', &mut line)? > 0 {
            // A last line without a line break is still being written, and will be complete on the next run.
            if self.record(&line).is_err() && line.ends_with(b"\n") {
                self.unreadable += 1;
            }
            line.clear();
        }
        Ok(())
    }

    fn record(&mut self, line: &[u8]) -> serde_json::Result<()> {
        let Kind { kind: Some("user" | "assistant" | "worktree-state") } = serde_json::from_slice(line)? else {
            return Ok(());
        };
        let record: Record = serde_json::from_slice(line)?;
        if let Some(worktree) = record.worktree_session {
            self.worktrees.insert(worktree.worktree_path, worktree.original_cwd);
        }
        let Some(time) = record.timestamp else { return Ok(()) };
        let session = record.session_id;
        self.moments.entry(session.clone()).or_default().push(time);
        if let Some(folder) = record.cwd {
            self.start(session.clone(), (record.is_sidechain == Some(true), time, folder));
        }
        if let Some(Message { id: Some(id), model: Some(model), usage: Some(mut usage) }) = record.message
            && model != "<synthetic>"
        {
            let advisors = usage.iterations.take().unwrap_or_default().into_iter();
            let advisors = advisors.filter(|i| i.kind == "advisor_message");
            let mut calls = vec![(model, usage)];
            calls.extend(advisors.map(|i| (i.model.unwrap_or_default(), i.usage)));
            self.response((id, record.request_id), Response { session, time, calls });
        }
        Ok(())
    }

    fn start(&mut self, session: String, start: (bool, Timestamp, String)) {
        let first = self.starts.entry(session).or_insert_with(|| start.clone());
        if start < *first {
            *first = start;
        }
    }

    fn response(&mut self, key: (String, Option<String>), response: Response) {
        match self.responses.entry(key) {
            Entry::Vacant(entry) => _ = entry.insert(response),
            Entry::Occupied(mut entry) if response.rank() > entry.get().rank() => _ = entry.insert(response),
            Entry::Occupied(_) => {}
        }
    }

    fn absorb(&mut self, other: Found) {
        other.responses.into_iter().for_each(|(key, response)| self.response(key, response));
        other.starts.into_iter().for_each(|(session, start)| self.start(session, start));
        other.moments.into_iter().for_each(|(session, m)| self.moments.entry(session).or_default().extend(m));
        self.worktrees.extend(other.worktrees);
        self.unreadable += other.unreadable;
    }

    fn summarize(self, known: &BTreeMap<String, String>, zone: &TimeZone) -> Extraction {
        let mut folders = BTreeMap::new();
        let mut projects = HashMap::new();
        for (session, (_, _, folder)) in &self.starts {
            let project = folders.entry(folder.clone()).or_insert_with(|| self.project(folder, known));
            projects.insert(session.as_str(), project.clone());
        }
        let project = |session: &str| projects.get(session).cloned().unwrap_or_else(|| "Unknown folder".to_string());

        let mut months: BTreeMap<String, Month> = BTreeMap::new();
        let mut counted = HashSet::new();
        for Response { session, time, calls } in self.responses.values() {
            let day = zone.to_datetime(*time).date().to_string();
            let name = day[..7].to_string();
            let month = months.entry(name.clone()).or_default();
            if month.first_day.is_empty() || day < month.first_day {
                month.first_day = day;
            }
            let sessions = counted.insert((name, session)).into();
            let mut gain = Totals { responses: 1, sessions, ..Totals::default() };
            for (model, usage) in calls {
                gain.tokens += usage.tokens();
                gain.cache_reads += usage.cache_read_input_tokens;
                match prices::cost(model, usage) {
                    Some(cost) => gain.cost += cost,
                    None => *month.unpriced.entry(model.clone()).or_default() += 1,
                }
            }
            month.total.add(&gain);
            month.projects.entry(project(session)).or_default().add(&gain);
        }

        let mut all = Vec::new();
        let mut by_project: HashMap<String, Vec<Timestamp>> = HashMap::new();
        for (session, moments) in &self.moments {
            all.extend(moments);
            by_project.entry(project(session)).or_default().extend(moments);
        }
        for (name, hours) in active_hours(all, zone) {
            if let Some(month) = months.get_mut(&name) {
                month.total.active_hours = hours;
            }
        }
        for (project, moments) in by_project {
            for (name, hours) in active_hours(moments, zone) {
                if let Some(totals) = months.get_mut(&name).and_then(|m| m.projects.get_mut(&project)) {
                    totals.active_hours = hours;
                }
            }
        }
        for month in months.values_mut() {
            month.total.round();
            month.projects.values_mut().for_each(Totals::round);
        }
        Extraction { months, folders, unreadable: self.unreadable }
    }

    /// The git repository a folder belongs to, or the folder itself outside git.
    fn project(&self, folder: &str, known: &BTreeMap<String, String>) -> String {
        if TEMPORARY_FOLDERS.iter().any(|t| folder.starts_with(t)) {
            return TEMPORARY.to_string();
        }
        if let Some(project) = known.get(folder)
            && !Path::new(folder).exists()
        {
            return project.clone();
        }
        let folder = self.worktrees.get(folder).map_or(folder, String::as_str);
        let existing = Path::new(folder).ancestors().find(|f| f.is_dir());
        existing.and_then(repository).unwrap_or_else(|| folder.to_string())
    }
}

/// The root of the git repository around a folder. For a worktree that is the repository it was made from.
fn repository(folder: &Path) -> Option<String> {
    let root = folder.ancestors().find(|f| f.join(".git").exists())?;
    // In a worktree, .git is a file that says "gitdir: /path/to/repository/.git/worktrees/name".
    let link = fs::read_to_string(root.join(".git")).unwrap_or_default();
    let main = link.trim().strip_prefix("gitdir: ").and_then(|l| l.split_once("/worktrees/"));
    Some(main.map_or(root.display().to_string(), |(git, _)| git.strip_suffix("/.git").unwrap_or(git).to_string()))
}

/// Hours between moments of activity, leaving out long pauses, for each month they fall in.
fn active_hours(mut moments: Vec<Timestamp>, zone: &TimeZone) -> HashMap<String, f64> {
    moments.sort_unstable();
    let mut hours = HashMap::new();
    for pair in moments.windows(2) {
        let pause = pair[1].duration_since(pair[0]);
        if pause <= PAUSE {
            let month = zone.to_datetime(pair[0]).date().to_string()[..7].to_string();
            *hours.entry(month).or_default() += pause.as_secs_f64() / 3600.0;
        }
    }
    hours
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf};

    /// An empty folder for one test. Not in the system's temporary folder, which has its own rule.
    pub fn folder(name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-data").join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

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
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, records.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();
    }

    fn run(root: &Path) -> Extraction {
        extract(root, &BTreeMap::new(), &TimeZone::get("Europe/Istanbul").unwrap()).unwrap()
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
        let month = &run(&root).months["2026-11"];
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
        let total = &run(&root).months["2026-11"].total;
        assert_eq!((total.responses, total.tokens), (1, 1_100_031));
        assert_eq!(total.cost, 12.0); // $8 of input and $4 of output on Fable 5.2, plus a fraction of a cent.
    }

    #[test]
    fn a_session_with_only_error_placeholders_does_not_count() {
        let root = folder("placeholder");
        let mut record = reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/app", 0);
        record["message"]["model"] = json!("<synthetic>");
        write(&root, "p/s1.jsonl", &[record]);
        assert!(run(&root).months.is_empty());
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
        let month = &run(&root).months["2026-11"];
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
        let months = run(&root).months;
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
        let month = &run(&root).months["2026-11"];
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
            write(&root, &format!("transcripts/p/{session}.jsonl"), &[record]);
        }
        let month = &run(&root.join("transcripts")).months["2026-11"];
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
        let found = run(&root);
        assert_eq!(found.months["2026-11"].projects.keys().collect::<Vec<_>>(), ["/nowhere/app"]);
        assert_eq!(found.unreadable, 0);
    }

    #[test]
    fn sessions_in_temporary_folders_share_one_project() {
        let root = folder("temporary");
        write(&root, "p/s1.jsonl", &[reply("s1", "m1", "2026-11-03T10:00:00Z", "/private/tmp/try/proj", 1)]);
        write(&root, "p/s2.jsonl", &[reply("s2", "m2", "2026-11-03T10:00:00Z", "/private/var/folders/zy/T/x/proj", 1)]);
        let month = &run(&root).months["2026-11"];
        assert_eq!(month.projects.keys().collect::<Vec<_>>(), [TEMPORARY]);
        assert_eq!(month.projects[TEMPORARY].sessions, 2);
    }

    #[test]
    fn remembers_the_project_of_a_folder_that_is_gone() {
        let root = folder("remembers");
        write(&root, "p/s1.jsonl", &[reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/repo/sub", 1)]);
        let known = BTreeMap::from([("/nowhere/repo/sub".to_string(), "/nowhere/repo".to_string())]);
        let found = extract(&root, &known, &TimeZone::UTC).unwrap();
        assert_eq!(found.months["2026-11"].projects.keys().collect::<Vec<_>>(), ["/nowhere/repo"]);
        assert_eq!(found.folders, known);
    }

    #[test]
    fn reports_unreadable_lines_but_not_one_still_being_written() {
        let root = folder("unreadable");
        let mut broken = reply("s1", "m2", "2026-11-03T10:01:00Z", "/nowhere/app", 1);
        broken["message"]["usage"]["output_tokens"] = json!("many");
        write(&root, "p/s1.jsonl", &[reply("s1", "m1", "2026-11-03T10:00:00Z", "/nowhere/app", 1), broken]);
        let path = root.join("p/s1.jsonl");
        let unfinished = fs::read_to_string(&path).unwrap() + "{\"type\":\"assistant\",\"sessi";
        fs::write(&path, unfinished).unwrap();
        let found = run(&root);
        assert_eq!((found.months["2026-11"].total.responses, found.unreadable), (1, 1));
    }
}
