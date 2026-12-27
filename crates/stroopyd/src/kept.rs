//! Keeps each recording on disk from when you stop talking until its text has
//! landed, so a crash or a failed paste can't lose what you said.
//!
//! A recording still being worked on ends in `.pending`. Any of those at startup
//! were cut off by a crash or restart. Ones you've been told about end in `.wav`.

use crate::speech;
use anyhow::{Context, Result};
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use stroopy_core::config::data_dir;

const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Dropping it leaves the file as it is.
pub struct Kept(PathBuf);

impl Kept {
    pub fn save(samples: &[f32]) -> Result<Self> {
        Self::save_in(&folder("unfinished")?, samples)
    }

    fn save_in(dir: &Path, samples: &[f32]) -> Result<Self> {
        let wav = speech::to_wav(samples)?;
        let (mut file, path) = unique(|at| {
            let path = dir.join(format!("{at}.pending"));
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            Ok((file, path))
        })?;
        if let Err(error) = file.write_all(&wav) {
            let _ = fs::remove_file(&path);
            return Err(error).context("could not save the recording");
        }
        Ok(Self(path))
    }

    /// The text has landed, so the recording isn't needed.
    pub fn landed(self) {
        if let Err(error) = fs::remove_file(&self.0) {
            tracing::warn!("could not delete a finished recording: {error}");
        }
    }

    /// Something went wrong and you've been told, so it waits for `stroopy recover`.
    pub fn leave(self) {
        leave(&self.0);
    }
}

fn leave(path: &Path) {
    if let Err(error) = fs::rename(path, path.with_extension("wav")) {
        tracing::warn!("could not set a recording aside: {error}");
    }
}

/// Sets aside recordings that a crash or restart cut off, and counts them.
pub fn cut_off() -> Result<usize> {
    let cut_off = files(&folder("unfinished")?, "pending")?;
    cut_off.iter().for_each(|path| leave(path));
    Ok(cut_off.len())
}

/// Recordings whose text never landed, newest first.
pub fn leftovers() -> Result<Vec<PathBuf>> {
    files(&folder("unfinished")?, "wav")
}

fn files(dir: &Path, extension: &str) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|found| found == extension) {
            files.push(path);
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    Ok(files)
}

/// A folder in Stroopy's data that only you can open. Clears out anything in it
/// that is over a week old.
pub fn folder(name: &str) -> Result<PathBuf> {
    let dir = data_dir().join(name);
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    fs::set_permissions(&dir, Permissions::from_mode(0o700))?;
    for old in fs::read_dir(&dir)? {
        let old = old?;
        let about = old.metadata()?;
        if about.modified()?.elapsed().is_ok_and(|age| age > KEEP) {
            if about.is_dir() {
                fs::remove_dir_all(old.path())?;
            } else {
                fs::remove_file(old.path())?;
            }
        }
    }
    Ok(dir)
}

/// Makes something named after the time, never on top of something else.
pub fn unique<T>(make: impl Fn(u128) -> std::io::Result<T>) -> Result<T> {
    let mut at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    loop {
        match make(at) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => at += 1,
            made => return Ok(made?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recordings_are_private_and_never_share_a_file() {
        let dir = std::env::temp_dir().join(format!("stroopy-kept-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let kept: Vec<_> = (0..20)
            .map(|n| Kept::save_in(&dir, &vec![0.0; 160 + n]).unwrap())
            .collect();
        let mode = fs::metadata(&kept[0].0).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(files(&dir, "pending").unwrap().len(), 20);
        for (n, kept) in kept.into_iter().enumerate() {
            if n == 7 {
                kept.leave();
            } else {
                kept.landed();
            }
        }
        let left = files(&dir, "wav").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(speech::from_wav(&left[0]).unwrap().len(), 167);
        fs::remove_dir_all(&dir).unwrap();
    }
}
