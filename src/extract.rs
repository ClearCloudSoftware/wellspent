//! Turns what was found in the sessions of an agent into monthly totals.

use crate::history::{Month, Totals};
use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet, hash_map::Entry},
    fs,
    path::Path,
};

/// Longer pauses than this don't count as active time.
const PAUSE: SignedDuration = SignedDuration::from_mins(15);

/// The name under which sessions started in temporary folders are grouped.
pub const TEMPORARY: &str = "Temporary folders";
const TEMPORARY_FOLDERS: [&str; 4] = ["/tmp/", "/private/tmp/", "/var/folders/", "/private/var/folders/"];

pub struct Response {
    pub session: String,
    pub time: Timestamp,
    /// The response itself, then any calls to other models made for it.
    pub calls: Vec<Call>,
}

pub struct Call {
    pub model: String,
    /// Input, output and cache writes.
    pub tokens: u64,
    pub cache_reads: u64,
    /// In dollars, or `None` if the price is unknown.
    pub cost: Option<f64>,
}

impl Response {
    /// Orders records of the same response, which Claude Code writes repeatedly while it streams in and again
    /// when a session is copied. The most complete one wins, then the earliest.
    fn rank(&self) -> (usize, u64, Reverse<(Timestamp, &str)>) {
        (self.calls.len(), self.calls[0].tokens, Reverse((self.time, &self.session)))
    }
}

/// Everything of interest in the sessions of an agent, before it is summed up.
#[derive(Default)]
pub struct Found {
    responses: HashMap<(String, Option<String>), Response>,
    /// When each session showed any activity.
    pub moments: HashMap<String, Vec<Timestamp>>,
    /// The folder each session started in: its first record, preferring its own over those of its subagents.
    starts: HashMap<String, (bool, Timestamp, String)>,
    /// Folders that belong to another one, such as a worktree to its repository, as recorded by the agent.
    pub origins: HashMap<String, String>,
    /// Records that could not be understood, a sign that the agent changed its format.
    pub unreadable: u64,
}

impl Found {
    pub fn start(&mut self, session: String, start: (bool, Timestamp, String)) {
        let first = self.starts.entry(session).or_insert_with(|| start.clone());
        if start < *first {
            *first = start;
        }
    }

    pub fn response(&mut self, key: (String, Option<String>), response: Response) {
        match self.responses.entry(key) {
            Entry::Vacant(entry) => _ = entry.insert(response),
            Entry::Occupied(mut entry) if response.rank() > entry.get().rank() => _ = entry.insert(response),
            Entry::Occupied(_) => {}
        }
    }

    pub fn absorb(&mut self, other: Found) {
        other.responses.into_iter().for_each(|(key, response)| self.response(key, response));
        other.starts.into_iter().for_each(|(session, start)| self.start(session, start));
        other.moments.into_iter().for_each(|(session, m)| self.moments.entry(session).or_default().extend(m));
        self.origins.extend(other.origins);
        self.unreadable += other.unreadable;
    }

    /// Notes which project each folder belongs to: its git repository, or the folder itself outside git.
    /// Folders that are gone keep the project noted on an earlier run. Temporary folders are left out.
    pub fn find_projects(&self, folders: &mut BTreeMap<String, String>) {
        for (_, _, folder) in self.starts.values() {
            let temporary = TEMPORARY_FOLDERS.iter().any(|t| folder.starts_with(t));
            if temporary || folders.contains_key(folder) && !Path::new(folder).exists() {
                continue;
            }
            let origin = self.origins.get(folder).unwrap_or(folder);
            let existing = Path::new(origin).ancestors().find(|f| f.is_dir());
            let project = existing.and_then(repository).unwrap_or_else(|| origin.clone());
            folders.insert(folder.clone(), project);
        }
    }

    /// Adds everything up per month. `folders` holds the project of each folder that isn't temporary.
    pub fn summarize(&self, folders: &BTreeMap<String, String>, zone: &TimeZone) -> BTreeMap<String, Month> {
        let project = |session: &str| match self.starts.get(session) {
            Some((_, _, folder)) => folders.get(folder).map_or(TEMPORARY, String::as_str).to_string(),
            None => "Unknown folder".to_string(),
        };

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
            for Call { model, tokens, cache_reads, cost } in calls {
                gain.tokens += tokens;
                gain.cache_reads += cache_reads;
                match cost {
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
        months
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
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    /// An empty folder for one test. Not in the system's temporary folder, which has its own rule.
    pub fn folder(name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-data").join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }
}
