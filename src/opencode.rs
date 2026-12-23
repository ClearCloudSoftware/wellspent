//! Reads OpenCode's sessions from its database.

use crate::extract::{Call, Found, Response};
use jiff::Timestamp;
use serde::Deserialize;
use std::{error::Error, path::Path, process::Command};

const QUERY: &str = "
with recursive
  -- Subagents have sessions of their own, so every session is traced back to the one that started it.
  tree(id, root) as (
    select id, id from session where parent_id is null or parent_id not in (select id from session)
    union
    select session.id, root from session join tree on parent_id = tree.id
  ),
  -- A forked session starts with copies of the original's messages, with new ids but the same times. The lowest
  -- id is the original.
  reply as (
    select min(message.id) as id, root, time_created, data
    from message join tree on tree.id = session_id
    where json_extract(data, '$.role') = 'assistant'
    group by time_created, json_extract(data, '$.time.completed'), json_extract(data, '$.modelID')
  )
select json_object(
  'sessions', (
    select json_group_array(json_object(
      'id', session.id, 'time', session.time_created, 'folder', directory, 'repository', worktree))
    from session left join project on project.id = project_id
    where session.id in (select root from tree)),
  'replies', (
    select json_group_array(json_object(
      'id', id, 'session', root, 'time', time_created, 'model', json_extract(data, '$.modelID'),
      'tokens', json_extract(data, '$.tokens'), 'cost', json_extract(data, '$.cost')))
    from reply),
  'moments', (
    select json_group_array(json_array(root, time_created, time_updated))
    from (select session_id, time_created, time_updated from message
          union all
          select session_id, time_created, time_updated from part)
    join tree on tree.id = session_id)
)";

#[derive(Deserialize)]
struct Data {
    sessions: Vec<Session>,
    replies: Vec<Reply>,
    /// When every message, and every part of one, was created and last changed.
    moments: Vec<(String, i64, i64)>,
}

#[derive(Deserialize)]
struct Session {
    id: String,
    time: i64,
    folder: String,
    repository: Option<String>,
}

#[derive(Deserialize)]
struct Reply {
    id: String,
    session: String,
    time: i64,
    model: Option<String>,
    tokens: Option<Tokens>,
    cost: Option<f64>,
}

#[derive(Deserialize)]
struct Tokens {
    input: u64,
    output: u64,
    reasoning: u64,
    cache: Cache,
}

#[derive(Deserialize)]
struct Cache {
    read: u64,
    write: u64,
}

/// Reads all sessions, or returns `None` if there are none because OpenCode was never used.
pub fn read(home: &Path) -> Result<Option<Found>, Box<dyn Error>> {
    let database = home.join(".local/share/opencode/opencode.db");
    if !database.exists() {
        return Ok(None);
    }
    // macOS comes with this program, so SQLite doesn't have to be built into this one. The empty settings file
    // keeps the user's own settings from changing the output.
    let output = Command::new("/usr/bin/sqlite3")
        .args(["-init", "/dev/null", "-readonly", "-cmd", ".timeout 5000"])
        .arg(database)
        .arg(QUERY)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    let data: Data = serde_json::from_slice(&output.stdout)?;

    let time = Timestamp::from_millisecond;
    let mut found = Found::default();
    for Session { id, time: started, folder, repository } in data.sessions {
        // OpenCode uses "/" for everything outside git.
        if let Some(repository) = repository.filter(|r| r != "/") {
            found.origins.insert(folder.clone(), repository);
        }
        found.start(id, (false, time(started)?, folder));
    }
    for (session, created, changed) in data.moments {
        found.moments.entry(session).or_default().extend([time(created)?, time(changed)?]);
    }
    for Reply { id, session, time: created, model, tokens, cost } in data.replies {
        let (Some(model), Some(used)) = (model, tokens) else {
            found.unreadable += 1;
            continue;
        };
        let (tokens, cache_reads) = (used.input + used.output + used.reasoning + used.cache.write, used.cache.read);
        if tokens + cache_reads == 0 {
            continue; // Stopped or failed before the model replied.
        }
        // ponytail: OpenCode records the price on the day of use. It is $0 for local and free models, which is
        // right, but also for a subscription login. Look those up in a price list if someone uses OpenCode that way.
        let calls = vec![Call { model, tokens, cache_reads, cost }];
        found.response((id, None), Response { session, time: time(created)?, calls });
    }
    Ok(Some(found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{extract::tests::folder, history::Month};
    use jiff::tz::TimeZone;
    use std::{collections::BTreeMap, fs, process::Command};

    /// 3 November 2026, 13:00 in Istanbul.
    const NOON: i64 = 1_793_700_000_000;
    const MINUTE: i64 = 60_000;

    /// The parts of OpenCode's own tables that matter here, in the journal mode it uses.
    const TABLES: &str = "pragma journal_mode = wal;
        create table project (id text primary key, worktree text not null, time_created integer, time_updated integer);
        create table session (id text primary key, project_id text not null, parent_id text, directory text not null,
            time_created integer not null, time_updated integer, model text, cost real default 0 not null);
        create table message (id text primary key, session_id text not null, time_created integer not null,
            time_updated integer not null, data text not null);
        create table part (id text primary key, message_id text not null, session_id text not null,
            time_created integer not null, time_updated integer not null, data text not null);
        insert into project (id, worktree) values ('global', '/'), ('app', '/nowhere/app');";

    fn session(id: &str, project: &str, parent: &str, folder: &str, time: i64) -> String {
        let parent = if parent.is_empty() { "null".to_string() } else { format!("'{parent}'") };
        let columns = "id, project_id, parent_id, directory, time_created";
        format!("insert into session ({columns}) values ('{id}', '{project}', {parent}, '{folder}', {time});")
    }

    /// A reply with 100 input, 20 output, 3 reasoning, 4 cache write and 1000 cache read tokens, for $0.25.
    fn reply(id: &str, session: &str, time: i64, completed: i64) -> String {
        let data = format!(
            r#"{{"role":"assistant","time":{{"created":{time},"completed":{completed}}},"modelID":"z-ai/glm-5.3","providerID":"openrouter","path":{{"cwd":"/nowhere/app","root":"/"}},"cost":0.25,"tokens":{{"total":1127,"input":100,"output":20,"reasoning":3,"cache":{{"write":4,"read":1000}}}},"finish":"stop"}}"#
        );
        message(id, session, time, &data)
    }

    fn message(id: &str, session: &str, time: i64, data: &str) -> String {
        format!("insert into message values ('{id}', '{session}', {time}, {time}, '{data}');")
    }

    fn database(name: &str, statements: &[String]) -> std::path::PathBuf {
        let home = folder(name);
        fs::create_dir_all(home.join(".local/share/opencode")).unwrap();
        let sql = format!("{TABLES}{}", statements.concat());
        let path = home.join(".local/share/opencode/opencode.db");
        assert!(Command::new("/usr/bin/sqlite3").arg(path).arg(sql).output().unwrap().status.success());
        home
    }

    fn run(home: &Path) -> BTreeMap<String, Month> {
        let found = read(home).unwrap().unwrap();
        let mut folders = BTreeMap::new();
        found.find_projects(&mut folders);
        found.summarize(&folders, &TimeZone::get("Europe/Istanbul").unwrap())
    }

    #[test]
    fn counts_the_tokens_and_the_cost_opencode_recorded() {
        let home = database(
            "oc-counts",
            &[session("s1", "global", "", "/nowhere/notes", NOON), reply("m1", "s1", NOON, NOON)],
        );
        let month = &run(&home)["2026-11"];
        assert_eq!((month.total.responses, month.total.sessions), (1, 1));
        assert_eq!((month.total.tokens, month.total.cache_reads, month.total.cost), (127, 1000, 0.25));
        assert_eq!(month.projects["/nowhere/notes"], month.total);
        assert!(month.unpriced.is_empty());
    }

    #[test]
    fn subagents_belong_to_the_session_that_started_them() {
        let home = database(
            "oc-subagents",
            &[
                session("s1", "global", "", "/nowhere/notes", NOON),
                session("s2", "global", "s1", "/nowhere/elsewhere", NOON),
                session("s3", "global", "s2", "/nowhere/elsewhere", NOON),
                reply("m1", "s1", NOON, NOON),
                // Two that start in the same millisecond are still two.
                reply("m2", "s2", NOON + MINUTE, NOON + 2 * MINUTE),
                reply("m3", "s3", NOON + MINUTE, NOON + 3 * MINUTE),
            ],
        );
        let month = &run(&home)["2026-11"];
        assert_eq!((month.total.sessions, month.total.responses), (1, 3));
        assert_eq!(month.projects.keys().collect::<Vec<_>>(), ["/nowhere/notes"]);
    }

    #[test]
    fn a_forked_session_does_not_count_the_replies_it_copied() {
        // The fork has an id that sorts before the original's, as in OpenCode, where newer sessions come first.
        let home = database(
            "oc-fork",
            &[
                session("s2", "global", "", "/nowhere/original", NOON),
                session("s1", "global", "", "/nowhere/fork", NOON + MINUTE),
                reply("m1", "s2", NOON, NOON),
                reply("m2", "s1", NOON, NOON), // The copy: a new id, but still the time of the original.
                reply("m3", "s1", NOON + 2 * MINUTE, NOON + 2 * MINUTE),
            ],
        );
        let month = &run(&home)["2026-11"];
        assert_eq!((month.total.responses, month.total.sessions), (2, 2));
        assert_eq!(month.projects["/nowhere/original"].responses, 1);
        assert_eq!(month.projects["/nowhere/fork"].responses, 1);
    }

    #[test]
    fn a_session_the_model_never_replied_in_does_not_count() {
        let empty = r#"{"role":"assistant","modelID":"glm","cost":0,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"write":0,"read":0}},"error":{"name":"MessageAbortedError"}}"#;
        let home = database(
            "oc-aborted",
            &[
                session("s1", "global", "", "/nowhere/notes", NOON),
                message("m1", "s1", NOON, r#"{"role":"user"}"#),
                message("m2", "s1", NOON, empty),
            ],
        );
        assert!(run(&home).is_empty());
    }

    #[test]
    fn work_inside_a_long_reply_counts_as_active_time() {
        let part = |id: &str, from: i64, to: i64| {
            format!(
                "insert into part values ('{id}', 'm1', 's1', {}, {}, '{{}}');",
                NOON + from * MINUTE,
                NOON + to * MINUTE
            )
        };
        let home = database(
            "oc-active",
            &[
                session("s1", "global", "", "/nowhere/notes", NOON),
                reply("m1", "s1", NOON, NOON),
                part("p1", 1, 10),
                part("p2", 22, 30),
            ],
        );
        assert_eq!(run(&home)["2026-11"].total.active_hours, 0.5);
    }

    #[test]
    fn a_deleted_worktree_still_leads_to_its_project() {
        let home = database(
            "oc-worktree",
            &[session("s1", "app", "", "/nowhere/worktrees/fox", NOON), reply("m1", "s1", NOON, NOON)],
        );
        assert_eq!(run(&home)["2026-11"].projects.keys().collect::<Vec<_>>(), ["/nowhere/app"]);
    }

    #[test]
    fn a_changed_format_is_noticed() {
        let renamed = r#"{"role":"assistant","model":"glm","usage":{"input":5}}"#;
        let home = database(
            "oc-format",
            &[session("s1", "global", "", "/nowhere/notes", NOON), message("m1", "s1", NOON, renamed)],
        );
        assert_eq!(read(&home).unwrap().unwrap().unreadable, 1);

        let path = home.join(".local/share/opencode/opencode.db");
        let rename = "alter table message rename to messages";
        assert!(Command::new("/usr/bin/sqlite3").arg(path).arg(rename).output().unwrap().status.success());
        assert!(read(&home).err().unwrap().to_string().contains("message"));
    }

    #[test]
    fn is_fine_without_opencode() {
        assert!(read(&folder("oc-none")).unwrap().is_none());
    }
}
