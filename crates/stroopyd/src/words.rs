//! Your words, kept up to date with the config file and your chats.

use std::{
    sync::{Arc, Mutex, RwLock},
    thread::{self, Thread},
    time::{Duration, Instant},
};
use stroopy_core::{
    config::VocabularyConfig,
    learn,
    vocabulary::{Learned, Vocabulary},
};

const HOUR: Duration = Duration::from_secs(3600);

pub struct Words {
    cfg: Mutex<VocabularyConfig>,
    vocabulary: RwLock<Vocabulary>,
}

impl Words {
    /// Also returns the thread that learns new words every day.
    pub fn start(cfg: VocabularyConfig) -> (Arc<Self>, Thread) {
        let words = Arc::new(Self {
            vocabulary: RwLock::new(Vocabulary::new(&cfg, learned())),
            cfg: Mutex::new(cfg),
        });
        let learner = thread::spawn({
            let words = Arc::clone(&words);
            move || words.learn_daily()
        });
        (words, learner.thread().clone())
    }

    pub fn fix(&self, text: &str) -> String {
        self.vocabulary.read().unwrap().fix(text)
    }

    /// Unpark the learner afterwards, in case learning was just turned on.
    pub fn set(&self, cfg: VocabularyConfig) {
        *self.vocabulary.write().unwrap() = Vocabulary::new(&cfg, learned());
        *self.cfg.lock().unwrap() = cfg;
    }

    fn learn_daily(&self) {
        // On Linux this only affects the calling thread.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
        loop {
            if !self.cfg.lock().unwrap().learn || learned_today() {
                thread::park_timeout(HOUR);
                continue;
            }
            let started = Instant::now();
            let learned = learn::learn(&learn::chat_dirs());
            let (count, secs) = (learned.words.len(), started.elapsed().as_secs());
            tracing::info!("learned {count} words from your chats in {secs}s");
            let saved = learn::save(&learned);
            let cfg = self.cfg.lock().unwrap().clone();
            *self.vocabulary.write().unwrap() = Vocabulary::new(&cfg, learned);
            if let Err(error) = saved {
                tracing::warn!("could not save the learned words: {error:#}");
                thread::sleep(HOUR);
            }
        }
    }
}

fn learned() -> Learned {
    Learned::load().unwrap_or_else(|error| {
        tracing::warn!("learned words unreadable, ignoring them: {error:#}");
        Learned::default()
    })
}

fn learned_today() -> bool {
    std::fs::metadata(Learned::path())
        .and_then(|file| file.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < 24 * HOUR))
}
