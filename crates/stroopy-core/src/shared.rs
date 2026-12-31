//! Words from your other computers, copied over SSH.

use crate::config::{data_dir, write_private};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    process::Command,
};

/// Its learned words and its config, read as one TOML file. That works because
/// the learned words come first and share no names with the config.
const READ: &str = "cat .local/share/stroopy/vocabulary.toml .config/stroopy/config.toml";

/// What each of your other computers knew last time it answered. It's kept apart
/// from your own words, so removing a word where you added it removes it here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shared(pub(crate) BTreeMap<String, Theirs>);

/// Skips anything it doesn't know, as the other computer may run another version.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Theirs {
    /// Learned from the chats over there.
    pub words: Vec<String>,
    pub leave_alone: Vec<String>,
    pub vocabulary: TheirConfig,
}

/// Its `[vocabulary]`, without what only matters over there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TheirConfig {
    pub words: Vec<String>,
    pub ignore: Vec<String>,
    pub replace: HashMap<String, String>,
}

impl Shared {
    fn path() -> PathBuf {
        data_dir().join("shared-vocabulary.toml")
    }

    pub fn load() -> Result<Self> {
        match std::fs::read_to_string(Self::path()) {
            Ok(raw) => Ok(toml::from_str(&raw)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self) -> Result<()> {
        write_private(&Self::path(), self)
    }

    /// Asks each computer for its words. One that's off keeps its last answer,
    /// and one you've taken off the list is forgotten.
    pub fn update(&mut self, computers: &[String]) {
        self.0.retain(|computer, _| computers.contains(computer));
        for computer in computers {
            match fetch(computer) {
                Ok(theirs) => {
                    self.0.insert(computer.clone(), theirs);
                }
                Err(error) => tracing::info!("no new words from {computer}: {error:#}"),
            }
        }
    }
}

fn fetch(computer: &str) -> Result<Theirs> {
    let answer = Command::new("ssh")
        .args(["-n", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
        .args(["-o", "ServerAliveInterval=10", "--", computer, READ])
        .output()
        .context("could not run ssh")?;
    // cat also fails when only one of the files is there, which is fine.
    ensure!(
        !answer.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&answer.stderr).trim()
    );
    parse(&String::from_utf8(answer.stdout)?)
}

fn parse(raw: &str) -> Result<Theirs> {
    toml::from_str(raw).context("could not read its words")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::vocabulary::Learned;

    /// Goes through the real file formats, as they arrive from the other end.
    pub(crate) fn shared(computer: &str, learned: &Learned, config: &str) -> Shared {
        let raw = toml::to_string_pretty(learned).unwrap() + config;
        Shared(BTreeMap::from([(
            computer.to_owned(),
            parse(&raw).unwrap(),
        )]))
    }

    #[test]
    fn survives_being_saved() {
        let learned = Learned {
            words: vec!["Hestia".into()],
            leave_alone: vec!["kwen".into()],
        };
        let config = "window = \"/x\"\n[vocabulary]\nfrom_the_future = 1\nignore = [\"MAC\"]\n\
                      [vocabulary.replace]\n\"Cashy Tommy\" = \"CachyTommy\"\n[sounds]\nspot = true\n";
        let shared = shared("user@host.lan", &learned, config);
        let theirs = &shared.0["user@host.lan"];
        assert_eq!(theirs.words, ["Hestia"]);
        assert_eq!(theirs.vocabulary.ignore, ["MAC"]);
        let saved = toml::to_string_pretty(&shared).unwrap();
        assert_eq!(toml::from_str::<Shared>(&saved).unwrap(), shared);
    }
}
