//! Your notes, one file each, in a folder only you can open. Only what you type
//! or dictate into the notes window ends up here.

use crate::title;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use stroopy_core::config::data_dir;
use tokio::sync::mpsc::UnboundedSender;

/// Fast typing is written this often, not once a letter.
const GATHER: Duration = Duration::from_millis(150);
/// How long to wait before trying a full disk again.
const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Note {
    text: String,
    /// When it was started, in seconds since 1970.
    made: u64,
    /// Only if you wrote one. Otherwise it comes from the text.
    title: Option<String>,
}

/// A note as the window gets it.
#[derive(Debug, PartialEq, Serialize)]
pub struct Shown {
    id: u64,
    title: String,
    when: String,
    /// Left out after the start, as the window has the latest.
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

pub struct Notes {
    notes: BTreeMap<u64, Note>,
    /// Until the window closes, so you can undo it.
    deleted: BTreeMap<u64, Note>,
    saves: Sender<Save>,
    saver: JoinHandle<()>,
    /// Two windows would overwrite each other.
    _lock: File,
}

/// A note's file contents, or None to delete it.
type Save = (u64, Option<Vec<u8>>);

impl Notes {
    /// None if another window has them open. `saved` hears when saving stops
    /// working, and when it works again.
    pub fn open(saved: UnboundedSender<bool>) -> Result<Option<Self>> {
        Self::open_in(data_dir().join("notes"), saved)
    }

    fn open_in(dir: PathBuf, saved: UnboundedSender<bool>) -> Result<Option<Self>> {
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        fs::set_permissions(&dir, Permissions::from_mode(0o700))?;
        let lock = File::open(&dir)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let mut notes = BTreeMap::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let Some(id) = name.strip_suffix(".json").and_then(|id| id.parse().ok()) else {
                continue;
            };
            // Stop here if one can't be read, before anything can replace it.
            let note: Note = serde_json::from_slice(&fs::read(&path)?)
                .with_context(|| format!("can't read {}", path.display()))?;
            notes.insert(id, note);
        }
        let (saves, jobs) = mpsc::channel();
        Ok(Some(Self {
            notes,
            deleted: BTreeMap::new(),
            saves,
            saver: thread::spawn(move || save_all(&dir, &jobs, &saved)),
            _lock: lock,
        }))
    }

    /// Newest first.
    pub fn all(&self) -> Vec<Shown> {
        self.notes
            .iter()
            .rev()
            .map(|(id, note)| Shown {
                text: Some(note.text.clone()),
                ..show(*id, note)
            })
            .collect()
    }

    pub fn shown(&self, id: u64) -> Option<Shown> {
        Some(show(id, self.notes.get(&id)?))
    }

    pub fn write(&mut self, id: u64, text: String) {
        // The last words of a dictation can land just after you delete it.
        if let Some(note) = self.deleted.get_mut(&id) {
            note.text = text;
            return;
        }
        let note = self.notes.entry(id).or_insert_with(|| Note {
            made: now(),
            ..Note::default()
        });
        note.text = text;
        self.save(id);
    }

    /// Your own title. An empty one makes it automatic again.
    pub fn name(&mut self, id: u64, title: String) {
        if let Some(note) = self.notes.get_mut(&id) {
            note.title = Some(title).filter(|title| !title.is_empty());
            self.save(id);
        }
    }

    pub fn delete(&mut self, id: u64) {
        if let Some(note) = self.notes.remove(&id) {
            self.deleted.insert(id, note);
            let _ = self.saves.send((id, None));
        }
    }

    pub fn restore(&mut self, id: u64) {
        if let Some(note) = self.deleted.remove(&id) {
            self.notes.insert(id, note);
            self.save(id);
        }
    }

    fn save(&self, id: u64) {
        let json = serde_json::to_vec(&self.notes[&id]).expect("notes are plain data");
        // The saver only leaves once this is dropped.
        let _ = self.saves.send((id, Some(json)));
    }

    /// Waits until everything is on disk, however long that takes.
    pub fn close(self) {
        drop(self.saves);
        let _ = self.saver.join();
    }
}

fn save_all(dir: &Path, jobs: &Receiver<Save>, saved: &UnboundedSender<bool>) {
    let mut waiting = BTreeMap::new();
    let mut failing = false;
    let mut open = true;
    while open || !waiting.is_empty() {
        if waiting.is_empty() {
            match jobs.recv() {
                Ok((id, note)) => waiting.insert(id, note),
                Err(_) => return,
            };
        }
        let until = Instant::now() + if failing { RETRY } else { GATHER };
        while open {
            match jobs.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok((id, note)) => {
                    waiting.insert(id, note);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => open = false,
            }
        }
        waiting.retain(|id, note| {
            let done = put(dir, *id, note.as_deref());
            if let Err(error) = &done {
                eprintln!("could not save a note: {error}");
            }
            done.is_err()
        });
        if failing == waiting.is_empty() {
            failing = !failing;
            let _ = saved.send(!failing);
        }
        if failing && !open {
            thread::sleep(RETRY);
        }
    }
}

/// The old file stays whole until the new one is safely on disk.
fn put(dir: &Path, id: u64, note: Option<&[u8]>) -> std::io::Result<()> {
    let path = dir.join(format!("{id}.json"));
    if let Some(note) = note {
        let temporary = dir.join(format!("{id}.tmp"));
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(note)?;
        file.sync_all()?;
        fs::rename(temporary, path)?;
    } else if let Err(error) = fs::remove_file(path) {
        if error.kind() != ErrorKind::NotFound {
            return Err(error);
        }
    }
    File::open(dir)?.sync_all()
}

fn show(id: u64, note: &Note) -> Shown {
    Shown {
        id,
        title: note
            .title
            .clone()
            .unwrap_or_else(|| title::from_text(&note.text)),
        when: when(note.made, now()),
        text: None,
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

/// `16:42`, `Yesterday`, `12 Dec` or `12 Dec 2025`.
fn when(made: u64, now: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (then, today) = (local(made), local(now));
    // Noon to noon, so clocks changing can't skip a day.
    let noon = now as i64 - i64::from(today.tm_hour) * 3600 + 12 * 3600;
    let yesterday = local((noon - 24 * 3600) as u64);
    let same = |a: &libc::tm, b: &libc::tm| (a.tm_year, a.tm_yday) == (b.tm_year, b.tm_yday);
    if same(&then, &today) {
        return format!("{:02}:{:02}", then.tm_hour, then.tm_min);
    }
    if same(&then, &yesterday) {
        return "Yesterday".into();
    }
    let day = format!("{} {}", then.tm_mday, MONTHS[then.tm_mon as usize % 12]);
    if then.tm_year == today.tm_year {
        return day;
    }
    format!("{day} {}", then.tm_year + 1900)
}

fn local(secs: u64) -> libc::tm {
    let secs = secs as libc::time_t;
    // Both pointers are to our own values, which outlive the call.
    unsafe {
        let mut tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stroopy-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn open(dir: &Path) -> Notes {
        let (saved, _) = unbounded_channel();
        Notes::open_in(dir.into(), saved).unwrap().unwrap()
    }

    #[test]
    fn everything_is_there_after_closing() {
        let dir = folder("notes");
        let mut notes = open(&dir);
        let (saved, _) = unbounded_channel();
        assert!(Notes::open_in(dir.clone(), saved).unwrap().is_none());
        for n in 1..=200 {
            notes.write(1, format!("one {n}"));
        }
        notes.write(2, "two".into());
        notes.write(3, "three".into());
        notes.delete(2);
        notes.write(2, "too late".into());
        notes.delete(3);
        notes.restore(3);
        notes.close();

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("1.json"))), (0o700, 0o600));
        // What a crash halfway through a save leaves behind.
        fs::write(dir.join("1.tmp"), "{\"text\":\"on").unwrap();
        let texts = open(&dir).all().into_iter().map(|note| note.text.unwrap());
        assert_eq!(texts.collect::<Vec<_>>(), ["three", "one 200"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_save_is_tried_again() {
        let dir = folder("full");
        let (saved, mut heard) = unbounded_channel();
        let mut notes = Notes::open_in(dir.clone(), saved).unwrap().unwrap();
        notes.write(1, "old".into());
        // A folder in the way fails like a full disk does.
        while !dir.join("1.json").exists() {
            thread::sleep(Duration::from_millis(5));
        }
        fs::create_dir(dir.join("1.tmp")).unwrap();
        notes.write(1, "new".into());
        assert_eq!(heard.blocking_recv(), Some(false));
        assert!(fs::read_to_string(dir.join("1.json"))
            .unwrap()
            .contains("old"));
        fs::remove_dir(dir.join("1.tmp")).unwrap();
        notes.close();
        assert_eq!(heard.blocking_recv(), Some(true));
        assert!(fs::read_to_string(dir.join("1.json"))
            .unwrap()
            .contains("new"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn your_own_title_stays() {
        let dir = folder("titles");
        let mut notes = open(&dir);
        let title = |notes: &Notes| notes.shown(1).unwrap().title;
        notes.write(1, "Ring the garage. They shut at five on Thursday".into());
        assert_eq!(title(&notes), "Ring the garage");
        notes.name(1, "Car".into());
        notes.write(1, "Something else entirely, with quite a few words".into());
        assert_eq!(title(&notes), "Car");
        notes.name(1, String::new());
        assert_eq!(title(&notes), "Something else entirely");
        notes.close();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn times_get_shorter_the_newer_they_are() {
        let now = now();
        let day = 24 * 3600;
        assert_eq!(when(now, now).len(), 5);
        assert_eq!(when(now - day, now), "Yesterday");
        assert_eq!(when(now - 400 * day, now).split(' ').count(), 3);
    }
}
