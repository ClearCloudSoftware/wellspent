//! The permanent monthly totals, and the file they live in.

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    error::Error,
    fs::{self, File},
    io::{ErrorKind, Write},
    path::Path,
};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Totals {
    pub responses: u64,
    pub tokens: u64,
    pub cache_reads: u64,
    pub cost: f64,
    pub sessions: u64,
    pub active_hours: f64,
}

impl Totals {
    pub fn add(&mut self, other: &Totals) {
        self.responses += other.responses;
        self.tokens += other.tokens;
        self.cache_reads += other.cache_reads;
        self.cost += other.cost;
        self.sessions += other.sessions;
        self.active_hours += other.active_hours;
    }

    /// Cuts cost and hours to two decimals, to keep the history readable.
    pub fn round(&mut self) {
        self.cost = (self.cost * 100.0).round() / 100.0;
        self.active_hours = (self.active_hours * 100.0).round() / 100.0;
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Month {
    /// Date of the first response, so an incomplete first month can say where it starts.
    pub first_day: String,
    pub total: Totals,
    pub projects: BTreeMap<String, Totals>,
    /// Calls per model that has no known price. Their cost is missing from the totals.
    pub unpriced: BTreeMap<String, u64>,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Agent {
    pub months: BTreeMap<String, Month>,
}

/// The active hours of all agents together in one month.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Hours {
    pub total: f64,
    pub projects: BTreeMap<String, f64>,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct History {
    pub agents: BTreeMap<String, Agent>,
    /// Unlike the other totals, these can't be added up from the agents, because agents can run at the same time.
    #[serde(default)]
    pub active_hours: BTreeMap<String, Hours>,
    /// The project each folder belongs to, remembered for when the folder is gone.
    #[serde(default)]
    pub folders: BTreeMap<String, String>,
}

impl Agent {
    /// Takes over newly extracted months, except those that have lost transcripts since.
    ///
    /// ponytail: a whole month is kept or replaced, judged by its number of responses. Deleting some of the
    /// current month's transcripts by hand therefore pauses it until it has caught up, and a 30-day transcript
    /// limit can cost a day in a 31-day month. Keep day totals for recent months if either starts to matter.
    pub fn merge(&mut self, months: BTreeMap<String, Month>) {
        for (name, month) in months {
            let kept = self.months.entry(name).or_default();
            if month.total.responses >= kept.total.responses {
                *kept = month;
            }
        }
    }
}

impl History {
    /// Takes over the active hours of all agents together, except for months that have lost transcripts since.
    pub fn merge_hours(&mut self, months: BTreeMap<String, Month>) {
        for (name, Month { total, projects, .. }) in months {
            let kept = self.active_hours.entry(name).or_default();
            if total.active_hours >= kept.total {
                let projects = projects.into_iter().map(|(path, totals)| (path, totals.active_hours)).collect();
                *kept = Hours { total: total.active_hours, projects };
            }
        }
    }

    /// The months of all agents together.
    pub fn together(&self) -> BTreeMap<String, Month> {
        let mut months: BTreeMap<String, Month> = BTreeMap::new();
        for (name, month) in self.agents.values().flat_map(|agent| &agent.months) {
            let sum = months.entry(name.clone()).or_default();
            if sum.first_day.is_empty() || month.first_day < sum.first_day {
                sum.first_day = month.first_day.clone();
            }
            sum.total.add(&month.total);
            for (path, totals) in &month.projects {
                sum.projects.entry(path.clone()).or_default().add(totals);
            }
            for (model, calls) in &month.unpriced {
                *sum.unpriced.entry(model.clone()).or_default() += calls;
            }
        }
        for (name, hours) in &self.active_hours {
            let Some(month) = months.get_mut(name) else { continue };
            month.total.active_hours = hours.total;
            for (path, hours) in &hours.projects {
                if let Some(totals) = month.projects.get_mut(path) {
                    totals.active_hours = *hours;
                }
            }
        }
        months
    }

    /// Reads the history. A missing file is a fresh start, but an unreadable one is an error, so that it is
    /// never silently replaced by an empty history.
    pub fn load(path: &Path) -> Result<History, Box<dyn Error>> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(serde_json::from_str(&text).map_err(|error| {
                let previous = path.with_extension("previous.json");
                format!("{} is damaged: {error}. The version before it is {}", path.display(), previous.display())
            })?),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(History::default()),
            Err(error) => Err(format!("cannot read {}: {error}", path.display()).into()),
        }
    }

    /// Writes the history in one step and keeps the version before it as `history.previous.json`.
    pub fn save(&self, path: &Path) -> Result<(), Box<dyn Error>> {
        let text = serde_json::to_string_pretty(self)?;
        if fs::read_to_string(path).is_ok_and(|current| current == text) {
            return Ok(());
        }
        fs::create_dir_all(path.parent().ok_or("the history needs a folder")?)?;
        let new = path.with_extension("new.json");
        let mut file = File::create(&new)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        if path.exists() {
            fs::copy(path, path.with_extension("previous.json"))?;
        }
        Ok(fs::rename(new, path)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn month(responses: u64, cost: f64) -> BTreeMap<String, Month> {
        let total = Totals { responses, cost, ..Totals::default() };
        BTreeMap::from([("2026-10".to_string(), Month { total, ..Month::default() })])
    }

    #[test]
    fn a_month_that_lost_transcripts_stays_as_it_was() {
        let mut agent = Agent { months: month(100, 50.0) };
        agent.merge(month(99, 49.0));
        assert_eq!(agent.months["2026-10"].total.cost, 50.0);
        agent.merge(BTreeMap::new());
        assert_eq!(agent.months["2026-10"].total.cost, 50.0);
    }

    #[test]
    fn a_complete_month_is_replaced_so_new_usage_and_corrected_prices_arrive() {
        let mut agent = Agent { months: month(100, 50.0) };
        agent.merge(month(100, 60.0));
        assert_eq!(agent.months["2026-10"].total.cost, 60.0);
        agent.merge(month(101, 61.0));
        assert_eq!(agent.months["2026-10"].total.cost, 61.0);
    }

    fn used(first_day: &str, tokens: u64, hours: f64, project: &str) -> BTreeMap<String, Month> {
        let total = Totals { responses: 1, tokens, cache_reads: 5, cost: 1.5, sessions: 2, active_hours: hours };
        let projects = BTreeMap::from([(project.to_string(), total.clone()), ("/shared".to_string(), total.clone())]);
        let unpriced = BTreeMap::from([("qwen".to_string(), 3)]);
        BTreeMap::from([("2026-10".to_string(), Month { first_day: first_day.to_string(), total, projects, unpriced })])
    }

    #[test]
    fn all_agents_together_add_up_except_for_their_active_hours() {
        let agents = [("a", used("2026-10-09", 10, 4.0, "/a")), ("b", used("2026-10-02", 30, 3.0, "/b"))];
        let agents = agents.map(|(name, months)| (name.to_string(), Agent { months }));
        let mut history = History { agents: agents.into(), ..History::default() };
        let mut hours = used("", 0, 5.0, "/a");
        hours
            .get_mut("2026-10")
            .unwrap()
            .projects
            .insert("/b".to_string(), Totals { active_hours: 3.0, ..Totals::default() });
        history.merge_hours(hours);

        let month = &history.together()["2026-10"];
        assert_eq!(month.first_day, "2026-10-02");
        assert_eq!(
            month.total,
            Totals { responses: 2, tokens: 40, cache_reads: 10, cost: 3.0, sessions: 4, active_hours: 5.0 }
        );
        assert_eq!((month.projects["/shared"].tokens, month.projects["/shared"].active_hours), (40, 5.0));
        assert_eq!((month.projects["/b"].tokens, month.projects["/b"].active_hours), (30, 3.0));
        assert_eq!(month.unpriced["qwen"], 6);
    }

    #[test]
    fn hours_of_all_agents_stay_as_they_were_once_transcripts_are_gone() {
        let mut history = History::default();
        history.merge_hours(used("", 0, 5.0, "/a"));
        history.merge_hours(used("", 0, 2.0, "/a"));
        assert_eq!(history.active_hours["2026-10"].total, 5.0);
        history.merge_hours(used("", 0, 6.0, "/b"));
        assert_eq!(history.active_hours["2026-10"].total, 6.0);
        assert_eq!(history.active_hours["2026-10"].projects["/b"], 6.0);
    }

    #[test]
    fn reads_a_history_written_before_there_were_several_agents() {
        let path = crate::extract::tests::folder("older").join("history.json");
        let older = r#"{"agents": {"claude-code": {"months": {}, "folders": {"/a/b": "/a"}}}}"#;
        fs::write(&path, older).unwrap();
        assert!(History::load(&path).unwrap().agents.contains_key("claude-code"));
    }

    #[test]
    fn saving_keeps_the_version_before_it() {
        let path = crate::extract::tests::folder("saving").join("deep/history.json");
        let history = |cost| History {
            agents: BTreeMap::from([("claude-code".to_string(), Agent { months: month(1, cost) })]),
            ..History::default()
        };
        history(1.0).save(&path).unwrap();
        history(2.0).save(&path).unwrap();
        history(2.0).save(&path).unwrap(); // Nothing changed, so the older version must survive this.
        assert_eq!(History::load(&path).unwrap(), history(2.0));
        assert_eq!(History::load(&path.with_extension("previous.json")).unwrap(), history(1.0));
    }

    #[test]
    fn a_missing_history_starts_empty_but_a_damaged_one_is_an_error() {
        let path = crate::extract::tests::folder("damaged").join("history.json");
        assert_eq!(History::load(&path).unwrap(), History::default());
        fs::write(&path, "{\"agents\": {\"claude-c").unwrap();
        assert!(History::load(&path).is_err());
    }
}
