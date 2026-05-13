//! Lightweight local vocabulary memory.
//!
//! This is intentionally simple: successful insertions teach Murmur useful
//! words and identifiers, which are fed back into the next transcription prompt.

use crate::mode::AppContext;
use murmur_core::config::KnowledgeConfig;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct VocabularyMemory {
    cfg: KnowledgeConfig,
    entries: HashMap<String, TermEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VocabularyFile {
    version: u32,
    entries: Vec<TermEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TermEntry {
    term: String,
    count: u32,
    app_counts: BTreeMap<String, u32>,
    last_seen_secs: u64,
}

impl VocabularyMemory {
    pub fn load(cfg: &KnowledgeConfig) -> Self {
        let mut memory = Self {
            cfg: cfg.clone(),
            entries: HashMap::new(),
        };
        if !cfg.enabled {
            tracing::info!("Knowledge vocabulary disabled");
            return memory;
        }

        match std::fs::read_to_string(&cfg.vocabulary_path) {
            Ok(raw) => match serde_json::from_str::<VocabularyFile>(&raw) {
                Ok(file) => {
                    memory.entries = file
                        .entries
                        .into_iter()
                        .map(|entry| (normalize_key(&entry.term), entry))
                        .collect();
                    tracing::info!(
                        "Knowledge vocabulary loaded: {} terms from {}",
                        memory.entries.len(),
                        cfg.vocabulary_path.display()
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        "Knowledge vocabulary unreadable at {}: {}",
                        cfg.vocabulary_path.display(),
                        e
                    );
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(
                    "Knowledge vocabulary starting empty at {}",
                    cfg.vocabulary_path.display()
                );
            }
            Err(e) => {
                tracing::warn!(
                    "Knowledge vocabulary unavailable at {}: {}",
                    cfg.vocabulary_path.display(),
                    e
                );
            }
        }

        memory
    }

    pub fn reload(&mut self, cfg: &KnowledgeConfig) {
        *self = Self::load(cfg);
    }

    pub fn prompt_terms(&self, app: &AppContext, visible_terms: Option<&str>) -> Option<String> {
        if !self.cfg.enabled || self.entries.is_empty() || self.cfg.max_prompt_terms == 0 {
            return None;
        }

        let visible = visible_terms.unwrap_or_default().to_ascii_lowercase();
        let app_key = app_key(app);
        let mut scored = self
            .entries
            .values()
            .filter(|entry| entry.count >= self.cfg.min_count)
            .map(|entry| {
                let app_count = entry.app_counts.get(&app_key).copied().unwrap_or(0);
                let visible_bonus =
                    if !visible.is_empty() && visible.contains(&entry.term.to_ascii_lowercase()) {
                        8
                    } else {
                        0
                    };
                let score = entry.count as u64
                    + (app_count as u64 * 4)
                    + visible_bonus
                    + recency_bonus(entry.last_seen_secs);
                (score, entry.term.as_str())
            })
            .collect::<Vec<_>>();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let terms = scored
            .into_iter()
            .take(self.cfg.max_prompt_terms)
            .map(|(_, term)| term)
            .collect::<Vec<_>>();

        if terms.is_empty() {
            None
        } else {
            Some(terms.join(", "))
        }
    }

    pub fn learn_success(&mut self, app: &AppContext, text: &str) {
        if !self.cfg.enabled {
            return;
        }

        let terms = extract_terms(text);
        if terms.is_empty() {
            return;
        }

        let now = unix_secs();
        let app_key = app_key(app);
        for term in terms {
            let key = normalize_key(&term);
            let entry = self.entries.entry(key).or_insert_with(|| TermEntry {
                term: term.clone(),
                count: 0,
                app_counts: BTreeMap::new(),
                last_seen_secs: now,
            });
            entry.term = prefer_term_form(&entry.term, &term);
            entry.count = entry.count.saturating_add(1);
            *entry.app_counts.entry(app_key.clone()).or_insert(0) += 1;
            entry.last_seen_secs = now;
        }

        self.prune();
        if let Err(e) = self.save() {
            tracing::warn!(
                "Failed to save knowledge vocabulary to {}: {}",
                self.cfg.vocabulary_path.display(),
                e
            );
        }
    }

    fn prune(&mut self) {
        if self.entries.len() <= self.cfg.max_entries {
            return;
        }

        let mut ranked = self
            .entries
            .iter()
            .map(|(key, entry)| {
                (
                    key.clone(),
                    entry.count as u64 + recency_bonus(entry.last_seen_secs),
                )
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let keep = ranked
            .into_iter()
            .take(self.cfg.max_entries)
            .map(|(key, _)| key)
            .collect::<HashSet<_>>();
        self.entries.retain(|key, _| keep.contains(key));
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(parent) = self.cfg.vocabulary_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut entries = self.entries.values().cloned().collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.last_seen_secs.cmp(&a.last_seen_secs))
                .then_with(|| a.term.cmp(&b.term))
        });
        let file = VocabularyFile {
            version: 1,
            entries,
        };
        let json = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        std::fs::write(&self.cfg.vocabulary_path, json)
    }
}

fn extract_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = HashSet::new();
    let mut word_terms = Vec::new();

    for raw in split_candidate_terms(text) {
        let term = clean_term(raw);
        if is_useful_term(&term) && seen.insert(normalize_key(&term)) {
            word_terms.push(term.clone());
            terms.push(term);
        }
    }

    for pair in word_terms.windows(2) {
        if pair.iter().all(|term| looks_like_name_token(term)) {
            let phrase = format!("{} {}", pair[0], pair[1]);
            if seen.insert(normalize_key(&phrase)) {
                terms.push(phrase);
            }
        }
    }

    terms
}

fn split_candidate_terms(text: &str) -> Vec<&str> {
    text.split(|ch: char| {
        !(ch.is_alphanumeric()
            || matches!(ch, '_' | '-' | '.' | '/' | '\\' | ':' | '#' | '@' | '+'))
    })
    .collect()
}

fn clean_term(term: &str) -> String {
    term.trim_matches(|ch: char| {
        !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/' | ':' | '#'))
    })
    .trim_matches('.')
    .to_string()
}

fn is_useful_term(term: &str) -> bool {
    if term.len() < 4 || term.len() > 80 {
        return false;
    }
    let lower = term.to_ascii_lowercase();
    if STOPWORDS.contains(&lower.as_str()) {
        return false;
    }

    term.contains('_')
        || term.contains('-')
        || term.contains('.')
        || term.contains('/')
        || term.contains("::")
        || term.chars().any(|ch| ch.is_ascii_digit())
        || is_mixed_case(term)
        || looks_like_name_token(term)
        || term.len() >= 7
}

fn looks_like_name_token(term: &str) -> bool {
    let mut chars = term.chars();
    chars.next().is_some_and(|ch| ch.is_uppercase())
        && chars.any(|ch| ch.is_lowercase())
        && !term.contains('.')
}

fn is_mixed_case(term: &str) -> bool {
    term.chars().any(|ch| ch.is_lowercase()) && term.chars().any(|ch| ch.is_uppercase())
}

fn prefer_term_form(existing: &str, new: &str) -> String {
    if existing == existing.to_ascii_lowercase() && new != new.to_ascii_lowercase() {
        new.to_string()
    } else {
        existing.to_string()
    }
}

fn normalize_key(term: &str) -> String {
    term.trim().to_ascii_lowercase()
}

fn app_key(app: &AppContext) -> String {
    if app.class.trim().is_empty() {
        "global".to_string()
    } else {
        app.class.trim().to_ascii_lowercase()
    }
}

fn recency_bonus(last_seen_secs: u64) -> u64 {
    let age = unix_secs().saturating_sub(last_seen_secs);
    match age {
        0..=86_400 => 5,
        86_401..=604_800 => 3,
        604_801..=2_592_000 => 1,
        _ => 0,
    }
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

const STOPWORDS: &[&str] = &[
    "about",
    "actually",
    "after",
    "again",
    "also",
    "because",
    "before",
    "being",
    "could",
    "everything",
    "first",
    "from",
    "have",
    "here",
    "just",
    "like",
    "little",
    "maybe",
    "more",
    "much",
    "need",
    "really",
    "right",
    "second",
    "should",
    "something",
    "that",
    "their",
    "there",
    "these",
    "thing",
    "think",
    "this",
    "those",
    "through",
    "want",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "with",
    "would",
];

#[cfg(test)]
mod tests {
    use super::*;
    use murmur_core::config::KnowledgeConfig;

    #[test]
    fn extracts_names_identifiers_and_phrases() {
        let terms = extract_terms("My name is Jordan Vale. class WorkerEvent extends Event.");
        assert!(terms.contains(&"Jordan".to_string()));
        assert!(terms.contains(&"Vale".to_string()));
        assert!(terms.contains(&"Jordan Vale".to_string()));
        assert!(terms.contains(&"WorkerEvent".to_string()));
    }

    #[test]
    fn learns_and_prioritizes_app_terms() {
        let path =
            std::env::temp_dir().join(format!("murmur-vocabulary-test-{}.json", unix_secs()));
        let mut memory = VocabularyMemory {
            cfg: KnowledgeConfig {
                vocabulary_path: path,
                max_prompt_terms: 8,
                min_count: 1,
                ..KnowledgeConfig::default()
            },
            entries: HashMap::new(),
        };
        let app = AppContext {
            mode: crate::mode::Mode::Default,
            class: "obsidian".into(),
            title: "Brain".into(),
        };

        memory.learn_success(&app, "Jordan Vale uses WorkerEvent in Northbridge.");
        let prompt = memory.prompt_terms(&app, None).unwrap();
        assert!(prompt.contains("Vale") || prompt.contains("Jordan Vale"));
        assert!(prompt.contains("WorkerEvent"));
    }
}
