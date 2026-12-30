//! What one person added to the shared agent, kept in that person's folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Datelike, NaiveTime, TimeDelta, Utc, Weekday};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub instructions: Vec<String>,
    pub mcp_servers: Vec<Server>,
    pub schedules: Vec<Schedule>,
    /// Names of folders under `plugins/`.
    pub plugins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Days {
    EveryDay,
    Weekdays,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub name: String,
    /// What the agent is asked to do each time.
    pub task: String,
    /// Local time, such as `08:00`.
    pub time: String,
    pub days: Days,
    pub timezone: Tz,
}

impl Schedule {
    pub fn local_time(&self) -> Result<NaiveTime, String> {
        NaiveTime::parse_from_str(&self.time, "%H:%M")
            .map_err(|_| format!("{:?} is not a time such as 08:00", self.time))
    }

    /// Whether it falls due after `from` and no later than `to`.
    pub fn due(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> bool {
        let Ok(time) = self.local_time() else {
            return false;
        };
        let last = to.with_timezone(&self.timezone).date_naive();
        // One day back covers a check that spans midnight. Older runs, missed
        // while the program was off, are not made up for.
        [last - TimeDelta::days(1), last]
            .into_iter()
            .filter(|day| {
                self.days == Days::EveryDay || !matches!(day.weekday(), Weekday::Sat | Weekday::Sun)
            })
            .filter_map(|day| {
                day.and_time(time)
                    .and_local_timezone(self.timezone)
                    .earliest()
            })
            .any(|at| from < at && at <= to)
    }
}

/// One person's folder: `setup.json`, `notes/` and `files/`, with their skills
/// in `files/.agents/skills/`.
pub struct Person {
    pub name: String,
    folder: PathBuf,
    setup: Mutex<Setup>,
}

impl Person {
    pub fn open(people: &Path, name: &str) -> io::Result<Self> {
        let folder = name.trim().to_lowercase();
        if folder.is_empty() || !folder.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a person's name is letters and digits only",
            ));
        }
        let folder = people.join(folder);
        fs::create_dir_all(folder.join("notes"))?;
        fs::create_dir_all(folder.join("files"))?;
        let setup = match fs::read(folder.join("setup.json")) {
            Ok(saved) => serde_json::from_slice(&saved)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Setup::default(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            name: name.trim().to_owned(),
            folder,
            setup: Mutex::new(setup),
        })
    }

    pub fn notes(&self) -> PathBuf {
        self.folder.join("notes")
    }

    pub fn files(&self) -> PathBuf {
        self.folder.join("files")
    }

    /// Save a skill where the agent looks for them.
    pub fn save_skill(&self, name: &str, skill: &str) -> io::Result<()> {
        let folder = self.skills().join(name);
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("SKILL.md"), skill)
    }

    pub fn remove_skill(&self, name: &str) -> io::Result<()> {
        fs::remove_dir_all(self.skills().join(name))
    }

    pub fn skill_names(&self) -> Vec<String> {
        folder_names(&self.skills())
    }

    fn skills(&self) -> PathBuf {
        self.files().join(".agents/skills")
    }

    pub fn setup(&self) -> Setup {
        self.lock().clone()
    }

    /// Change the setup and save it. Nothing changes when either step fails.
    pub fn change<T>(
        &self,
        change: impl FnOnce(&mut Setup) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut setup = self.lock();
        let mut next = setup.clone();
        let result = change(&mut next)?;
        self.save(&next)
            .map_err(|error| format!("could not save the setup: {error}"))?;
        *setup = next;
        Ok(result)
    }

    fn save(&self, setup: &Setup) -> io::Result<()> {
        let unfinished = self.folder.join("setup.json.new");
        fs::write(&unfinished, serde_json::to_vec_pretty(setup)?)?;
        fs::rename(unfinished, self.folder.join("setup.json"))
    }

    fn lock(&self) -> MutexGuard<'_, Setup> {
        self.setup.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) fn folder_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}
