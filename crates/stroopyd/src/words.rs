//! Your words, kept up to date with the config file, your chats and your other
//! computers.

use anyhow::Result;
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
            vocabulary: RwLock::new(vocabulary(&cfg)),
            cfg: Mutex::new(cfg),
        });
        let updater = thread::spawn({
            let words = Arc::clone(&words);
            move || words.keep_up_to_date()
        });
        (words, updater.thread().clone())
    }

    pub fn fix(&self, text: &str) -> String {
        self.vocabulary.read().unwrap().fix(text)
    }

    /// Unpark the thread afterwards, in case learning or syncing was just turned on.
    pub fn set(&self, cfg: VocabularyConfig) {
        let mut current = self.cfg.lock().unwrap();
        *self.vocabulary.write().unwrap() = vocabulary(&cfg);
        *current = cfg;
    }

    /// Learns once a day, and asks your other computers once an hour as they may
    /// have been asleep.
    fn keep_up_to_date(&self) {
        // On Linux this only affects the calling thread.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
        loop {
            let cfg = self.cfg.lock().unwrap().clone();
            if cfg.learn && !learned_today() {
                self.apply(learn_now());
            }
            self.apply(sync(&cfg.sync_with));
            thread::park_timeout(HOUR);
        }
    }

    /// Uses whatever was just saved.
    fn apply(&self, saved: Result<()>) {
        if let Err(error) = saved {
            tracing::warn!("could not save new words: {error:#}");
            return;
        }
        let cfg = self.cfg.lock().unwrap();
        *self.vocabulary.write().unwrap() = vocabulary(&cfg);
    }
}

fn learn_now() -> Result<()> {
    let started = Instant::now();
    let learned = learn::learn(&learn::chat_dirs());
    let (count, secs) = (learned.words.len(), started.elapsed().as_secs());
    tracing::info!("learned {count} words from your chats in {secs}s");
    learn::save(&learned)
}

fn sync(computers: &[String]) -> Result<()> {
    let before = Shared::load().unwrap_or_default();
    let mut shared = before.clone();
    shared.update(computers);
    if shared == before {
        return Ok(());
    }
    tracing::info!("copied new words from your other computers");
    shared.save()
}

fn vocabulary(cfg: &VocabularyConfig) -> Vocabulary {
    let learned = Learned::load().unwrap_or_else(|error| {
        tracing::warn!("learned words unreadable, ignoring them: {error:#}");
        Learned::default()
    });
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
