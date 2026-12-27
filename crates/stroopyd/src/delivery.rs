//! Puts finished text where you were talking, even if you've moved on since.

use crate::{
    focus::{self, Events, Window},
    kept,
    paste::{copy, is_terminal, select_back, Paster},
    sounds::{Heard, Piece, Sound},
    speech, terminal,
    textbox::TextBox,
};
use anyhow::{bail, Result};
use std::{
    fs::{DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    time::Duration,
};
use tokio::sync::Notify;

/// You can be in the right window without having clicked the text box yet.
const TRY_AGAIN: Duration = Duration::from_secs(1);

/// Set off by `stroopy paste`.
static PASTE_HERE: Notify = Notify::const_new();

/// Puts waiting text where you are now instead.
pub fn paste_here() {
    PASTE_HERE.notify_waiters();
}

/// Where the words belong: the first text box you were in while talking, or the
/// window you started in if there was none.
pub struct Target {
    window: Option<Window>,
    /// Which text box, if the app offered one.
    visit: Option<u64>,
}

impl Target {
    pub async fn here(textbox: Option<&TextBox>) -> Self {
        Self {
            window: focus::focused().await,
            visit: textbox.and_then(TextBox::visit),
        }
    }

    /// Call it when you stop talking. `started_in` is where you were at the start.
    pub async fn of(started_in: Option<Window>, textbox: Option<&TextBox>) -> Self {
        let now = Self::here(textbox).await;
        let home = textbox.and_then(TextBox::home);
        if home.is_some() && home == now.visit {
            return now;
        }
        Self {
            window: started_in.or(now.window),
            visit: home,
        }
    }

    fn is(&self, other: &Self) -> bool {
        self.visit == other.visit
            && self.window.as_ref().map(|window| &window.address)
                == other.window.as_ref().map(|window| &window.address)
    }
}

/// Ignores counts and symbols, such as the 3 in "(3) Inbox".
fn same_title(a: &str, b: &str) -> bool {
    let letters = |title: &str| -> String { title.chars().filter(|c| c.is_alphabetic()).collect() };
    letters(a) == letters(b)
}

pub struct Delivery {
    pub target: Target,
    pub textbox: Option<TextBox>,
    pub heard: Heard,
    /// Has a stand-in where each sound goes.
    pub cleaned: String,
    /// Has a tag where each sound goes.
    pub text: String,
}

/// Text for somewhere you've moved away from.
pub struct Waiting {
    delivery: Delivery,
    /// Words the app may have kept when you left.
    left: String,
}

impl Delivery {
    /// Writes the text, unless you've moved. Then it needs to `wait`.
    pub async fn run(self) -> Result<Option<Waiting>> {
        let here = Target::here(self.textbox.as_ref()).await;
        let open = self.textbox.is_some();
        if !focus::is_known() {
            return self.write(here, open).await.map(|()| None);
        }
        let nowhere = self.target.window.is_none() && self.target.visit.is_none();
        if self.target.is(&here) && !nowhere {
            return self.write(here, open).await.map(|()| None);
        }
        let left = match &self.textbox {
            Some(textbox) => textbox.leave().await,
            None => String::new(),
        };
        if self.target.window.is_none() {
            return self.give_back("you weren't in a window").await;
        }
        tracing::info!("you moved, so the text waits for you to come back");
        terminal::quietly("You moved, so the text is waiting for you to come back");
        let delivery = self;
        Ok(Some(Waiting { delivery, left }))
    }

    /// Fails, with the text on your clipboard.
    async fn give_back<T>(&self, why: &str) -> Result<T> {
        copy(&self.text).await?;
        bail!("{why}. The text is on your clipboard")
    }

    /// Opens the text box again. None if it isn't there, and false if there
    /// never was one.
    async fn reopen(&self) -> Option<bool> {
        let (Some(textbox), Some(_)) = (&self.textbox, self.target.visit) else {
            return Some(false);
        };
        textbox.reopen();
        if textbox.offered().await {
            return Some(true);
        }
        textbox.close();
        None
    }

    async fn write_here(&self, open: bool) -> Result<()> {
        let here = Target::here(self.textbox.as_ref()).await;
        self.write(here, open).await
    }

    /// `open` says whether the text box is open for this delivery.
    async fn write(&self, here: Target, mut open: bool) -> Result<()> {
        let written = self.write_pieces(&here, &mut open).await;
        if let (true, Some(textbox)) = (open, &self.textbox) {
            textbox.close();
        }
        written
    }

    async fn write_pieces(&self, here: &Target, open: &mut bool) -> Result<()> {
        let class = here.window.as_ref().map(|window| &window.class[..]);
        let pieces = if class.is_some_and(|class| self.heard.attaches_in(class)) {
            self.heard
                .pieces(&self.cleaned)
                .or_else(|| self.heard.pieces(self.heard.text()))
        } else {
            None
        };
        let pieces = pieces.unwrap_or_else(|| vec![Piece::Text(&self.text)]);

        // Reads your clipboard before anything replaces it, and only if needed.
        let mut paster = None;
        let mut after_sound = None;
        for (i, piece) in pieces.iter().enumerate() {
            // A sound takes a moment to paste, long enough to move.
            if i > 0 && !here.is(&Target::here(self.textbox.as_ref()).await) {
                return self.give_back("you moved while it was pasting").await;
            }
            let last = i + 1 == pieces.len();
            match piece {
                Piece::Text(text) => {
                    let text = &tagged(after_sound.take(), text)[..];
                    let typed = match &self.textbox {
                        Some(textbox) if *open => {
                            *open = !last;
                            textbox.write(text, last).await
                        }
                        _ => false,
                    };
                    if !typed && !text.is_empty() {
                        let paster = paster_for(&mut paster, here).await;
                        paster.text(text).await?;
                    }
                }
                Piece::Sound(sound) => {
                    let path = save_clip(sound)?;
                    paster_for(&mut paster, here).await.file(&path).await?;
                    after_sound = Some(sound);
                }
            }
        }
        if let Some(paster) = paster {
            paster.restore().await;
        }
        Ok(())
    }
}

impl Waiting {
    /// Writes the text once you're back where you were talking.
    pub async fn wait(mut self) -> Result<()> {
        let Some(window) = &self.delivery.target.window else {
            return self
                .delivery
                .give_back("there's no window to go back to")
                .await;
        };
        // Terminals drop the unfinished words, and their titles change a lot.
        let terminal = is_terminal(&window.class);
        if terminal {
            self.left.clear();
        }
        let any_title = terminal || self.delivery.target.visit.is_none();
        let mut events = Events::listen().await?;
        loop {
            let now = focus::focused().await;
            let back = now.filter(|now| now.address == window.address);
            if let Some(now) = &back {
                if any_title || same_title(&now.title, &window.title) {
                    if let Some(open) = self.delivery.reopen().await {
                        // Many apps keep the unfinished words when you leave.
                        if !self.left.is_empty() {
                            select_back(&self.left).await;
                        }
                        return self.delivery.write_here(open).await;
                    }
                }
            }
            tokio::select! {
                open = events.moved(window) => if !open? {
                    return self.delivery.give_back("the window you were talking to has closed").await;
                },
                () = tokio::time::sleep(TRY_AGAIN), if back.is_some() => {}
                () = PASTE_HERE.notified() => {
                    let open = self.delivery.reopen().await.unwrap_or(false);
                    return self.delivery.write_here(open).await;
                }
            }
        }
    }
}

async fn paster_for<'a>(slot: &'a mut Option<Paster>, here: &Target) -> &'a Paster {
    if slot.is_none() {
        *slot = Some(Paster::new(here.window.as_ref()).await);
    }
    slot.as_ref().expect("just made")
}

/// Writes the tag after an attached sound, for models that can't listen to it.
/// The app leaves a space after the attachment.
fn tagged(sound: Option<&Sound>, text: &str) -> String {
    let tag = sound.map(Sound::tag).unwrap_or_default();
    format!("{tag}{text}")
}

/// Saves a sound where an app can read it.
fn save_clip(sound: &Sound) -> Result<PathBuf> {
    let clips = kept::folder("clips")?;
    let dir = kept::unique(|at| {
        let dir = clips.join(at.to_string());
        DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(dir)
    })?;
    let path = dir.join(format!("{}.wav", sound.name));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(&speech::to_wav(&sound.samples)?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attached_sound_is_written_out_too() {
        let sound = Sound::new("kablow");
        assert_eq!(
            tagged(Some(&sound), ", then stops."),
            "[kablow], then stops."
        );
        assert_eq!(tagged(Some(&sound), ""), "[kablow]");
        assert_eq!(tagged(None, "It goes "), "It goes ");
    }

    #[test]
    fn titles_match_whatever_the_count() {
        assert!(same_title("(3) Inbox", "Inbox"));
        assert!(!same_title("Project / One", "Project / Two"));
    }
}
