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
    /// The project each folder belongs to, remembered for when the folder is gone.
    pub folders: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct History {
    pub agents: BTreeMap<String, Agent>,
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
        let mut agent = Agent { months: month(100, 50.0), ..Agent::default() };
        agent.merge(month(99, 49.0));
        assert_eq!(agent.months["2026-10"].total.cost, 50.0);
        agent.merge(BTreeMap::new());
        assert_eq!(agent.months["2026-10"].total.cost, 50.0);
    }

    #[test]
    fn a_complete_month_is_replaced_so_new_usage_and_corrected_prices_arrive() {
        let mut agent = Agent { months: month(100, 50.0), ..Agent::default() };
        agent.merge(month(100, 60.0));
        assert_eq!(agent.months["2026-10"].total.cost, 60.0);
        agent.merge(month(101, 61.0));
        assert_eq!(agent.months["2026-10"].total.cost, 61.0);
    }

    #[test]
    fn saving_keeps_the_version_before_it() {
        let path = crate::extract::tests::folder("saving").join("deep/history.json");
        let history = |cost| History {
            agents: BTreeMap::from([("claude-code".to_string(), Agent { months: month(1, cost), ..Agent::default() })]),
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
