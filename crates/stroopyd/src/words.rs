//! Your words, kept up to date with the config file, your chats and your other
//! computers.

use std::{
    sync::{Arc, Mutex, RwLock},
    thread::{self, Thread},
    time::{Duration, Instant},
};
use stroopy_core::{
    config::VocabularyConfig,
    learn,
    shared::Shared,
    vocabulary::{Learned, Vocabulary},
};

const HOUR: Duration = Duration::from_secs(3600);

pub struct Words {
    cfg: Mutex<VocabularyConfig>,
    vocabulary: RwLock<Vocabulary>,
}

impl Words {
    /// Also returns the thread that keeps them up to date.
    pub fn start(cfg: VocabularyConfig) -> (Arc<Self>, Thread) {
        let words = Arc::new(Self {
            vocabulary: RwLock::new(vocabulary(&cfg, learned())),
            cfg: Mutex::new(cfg),
        });
        let updater = thread::spawn({
            let words = Arc::clone(&words);
            move || words.keep_up_to_date()
        });
        (words, updater.thread().clone())
    }

    /// Without your real ones, or anything to change them.
    #[cfg(test)]
    pub fn only(vocabulary: Vocabulary) -> Arc<Self> {
        Arc::new(Self {
            cfg: Mutex::default(),
            vocabulary: RwLock::new(vocabulary),
        })
    }

    pub fn fix(&self, text: &str) -> String {
        self.vocabulary.read().unwrap().fix(text)
    }

    /// Unpark the thread afterwards, in case learning or syncing was just turned on.
    pub fn set(&self, cfg: VocabularyConfig) {
        let mut current = self.cfg.lock().unwrap();
        *self.vocabulary.write().unwrap() = vocabulary(&cfg, learned());
        *current = cfg;
    }

    /// Learns once a day, and asks your other computers once an hour as they may
    /// have been asleep.
    fn keep_up_to_date(&self) {
        // On Linux this only affects the calling thread.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
        loop {
            let cfg = self.cfg.lock().unwrap().clone();
            let fresh = (cfg.learn && !learned_today()).then(learn_now);
            if sync(&cfg.sync_with) || fresh.is_some() {
                // Straight from memory, in case they couldn't be saved.
                self.apply(fresh.unwrap_or_else(learned));
            }
            thread::park_timeout(HOUR);
        }
    }

    fn apply(&self, learned: Learned) {
        let cfg = self.cfg.lock().unwrap();
        *self.vocabulary.write().unwrap() = vocabulary(&cfg, learned);
    }
}

fn learn_now() -> Learned {
    let started = Instant::now();
    let learned = learn::learn(&learn::chat_dirs());
    let (count, secs) = (learned.words.len(), started.elapsed().as_secs());
    tracing::info!("learned {count} words from your chats in {secs}s");
    if let Err(error) = learn::save(&learned) {
        tracing::warn!("could not save the learned words: {error:#}");
    }
    learned
}

/// Whether there was anything new.
fn sync(computers: &[String]) -> bool {
    let before = Shared::load().unwrap_or_default();
    let mut shared = before.clone();
    shared.update(computers);
    if shared == before {
        return false;
    }
    let saved = shared.save();
    if let Err(error) = &saved {
        tracing::warn!("could not save the words from your other computers: {error:#}");
    }
    saved.is_ok()
}

fn learned() -> Learned {
    Learned::load().unwrap_or_else(|error| {
        tracing::warn!("learned words unreadable, ignoring them: {error:#}");
        Learned::default()
    })
}

fn vocabulary(cfg: &VocabularyConfig, learned: Learned) -> Vocabulary {
    let shared = Shared::load().unwrap_or_else(|error| {
        tracing::warn!("words from other computers unreadable, ignoring them: {error:#}");
        Shared::default()
    });
    Vocabulary::new(cfg, learned, &shared)
}

fn learned_today() -> bool {
    std::fs::metadata(Learned::path())
        .and_then(|file| file.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < 24 * HOUR))
}
