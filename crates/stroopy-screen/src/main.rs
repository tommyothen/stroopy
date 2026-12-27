//! `stroopy-screen <model folder> <window> <window width>`: reads one window once,
//! then fits what it saw to each line on stdin. Both ways it's JSON strings.
//!
//! Everything it read is gone when it exits, which stroopyd makes sure is when
//! the dictation ends. Never log or save any of it.

use anyhow::{ensure, Context, Result};
use std::{
    io::{BufRead, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
};
use stroopy_screen::{fix, Picker, Picks};

/// Tesseract misreads more of what it's less sure of than this, out of 100.
const SURE: f32 = 60.0;

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut arg = || {
        args.next()
            .context("usage: stroopy-screen MODEL WINDOW WIDTH")
    };
    let model = PathBuf::from(arg()?);
    let window = arg()?;
    let width: usize = arg()?.to_string_lossy().parse()?;

    let picker = thread::spawn(move || Picker::load(&model));
    let page = read(&Picture::of(&window)?.enlarged_for(width))?;
    let picker = picker.join().expect("loading never panics")?;
    let mut picks: Picks = picker.pick(&page.text)?;
    drop(picker);
    // Unsure words still helped it judge the ones around them.
    picks.retain(|pick| {
        let mut unsure = page.unsure.iter();
        !unsure.any(|word| pick.ranges.iter().any(|at| word.contains(&at.start)))
    });
    drop(page);

    let mut out = std::io::stdout().lock();
    let mut first = true;
    for line in std::io::stdin().lock().lines() {
        let heard: String = serde_json::from_str(&line?)?;
        let fixed = fix(&heard, &picks);
        if std::mem::take(&mut first) {
            let mut index = 0;
            picks.retain(|_| {
                index += 1;
                fixed.used.iter().any(|edit| edit.pick == index - 1)
            });
        }
        serde_json::to_writer(&mut out, &fixed.text)?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}

/// Shades of grey, row by row.
struct Picture {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Picture {
    /// Just the one window, without anything on top of it. Hyprland leaves out
    /// windows that have `no_screen_share`.
    fn of(window: &std::ffi::OsStr) -> Result<Self> {
        let output = Command::new("grim")
            .arg("-T")
            .arg(window)
            .args(["-t", "ppm", "-"])
            .stderr(Stdio::null())
            .output()
            .context("grim")?;
        ensure!(output.status.success(), "grim couldn't see the window");
        Self::from_ppm(&output.stdout).context("not a picture")
    }

    fn from_ppm(ppm: &[u8]) -> Option<Self> {
        let mut parts = ppm.splitn(4, |byte| byte.is_ascii_whitespace());
        let kind = parts.next()?;
        let mut number = || std::str::from_utf8(parts.next()?).ok()?.parse().ok();
        let (width, height): (usize, usize) = (number()?, number()?);
        let rgb = parts.next()?.strip_prefix(b"255\n")?;
        if kind != b"P6" || rgb.len() != width * height * 3 {
            return None;
        }
        let grey = |p: &[u8]| (p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8;
        Some(Self {
            width,
            height,
            pixels: rgb.chunks_exact(3).map(|p| grey(p) as u8).collect(),
        })
    }

    /// Twice the size, unless the display already draws text that big.
    /// Tesseract gets far more words right that way.
    fn enlarged_for(self, window_width: usize) -> Self {
        if self.width * 4 >= window_width * 7 {
            return self;
        }
        let (width, height) = (self.width * 2, self.height * 2);
        // Even blending both ways. Sharp and soft columns side by side are misread.
        let far = |at: usize, size: usize| match at % 2 {
            0 => (at / 2).saturating_sub(1),
            _ => (at / 2 + 1).min(size - 1),
        };
        let at = |x: usize, y: usize| self.pixels[y * self.width + x] as u32;
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            let (b, d) = (y / 2, far(y, self.height));
            for x in 0..width {
                let (a, c) = (x / 2, far(x, self.width));
                let sum = 9 * at(a, b) + 3 * (at(c, b) + at(a, d)) + at(c, d);
                pixels.push((sum / 16) as u8);
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }
}

struct Page {
    /// Laid out roughly as it was in the window.
    text: String,
    /// Where the words it might have misread are.
    unsure: Vec<std::ops::Range<usize>>,
}

fn read(picture: &Picture) -> Result<Page> {
    let mut tesseract = Command::new("tesseract")
        .args(["-", "-", "-l", "eng", "--psm", "3", "tsv"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("tesseract")?;
    let mut input = tesseract.stdin.take().context("no stdin")?;
    write!(input, "P5\n{} {}\n255\n", picture.width, picture.height)?;
    input.write_all(&picture.pixels)?;
    drop(input);
    let output = tesseract.wait_with_output()?;
    ensure!(output.status.success(), "tesseract couldn't read it");
    Ok(lay_out(&String::from_utf8_lossy(&output.stdout)))
}

/// Puts Tesseract's table of words back into lines.
fn lay_out(table: &str) -> Page {
    let mut page = Page {
        text: String::new(),
        unsure: Vec::new(),
    };
    // Block, paragraph and line.
    let mut line = ["", "", ""];
    let mut end = 0;
    for row in table.lines().skip(1) {
        let cells: Vec<&str> = row.split('\t').collect();
        let [_, _, block, paragraph, number, _, left, _, width, height, sure, word] = cells[..]
        else {
            continue;
        };
        if word.trim().is_empty() {
            continue;
        }
        let number_in = |cell: &str| cell.parse::<i32>().unwrap_or_default();
        let (left, height) = (number_in(left), number_in(height));
        let here = [block, paragraph, number];
        if page.text.is_empty() {
        } else if here[0] != line[0] {
            page.text.push_str("\n\n");
        } else if here != line {
            page.text.push('\n');
        } else if left - end > height {
            // Columns and buttons sit apart, and aren't one sentence.
            page.text.push_str("   ");
        } else {
            page.text.push(' ');
        }
        let start = page.text.len();
        page.text.push_str(word);
        if sure.parse::<f32>().unwrap_or_default() < SURE {
            page.unsure.push(start..page.text.len());
        }
        line = here;
        end = left + number_in(width);
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_go_back_into_lines() {
        let row = |line: &str, left: &str, sure: &str, word: &str| {
            format!("5\t1\t{line}\t1\t{left}\t0\t40\t20\t{sure}\t{word}\n")
        };
        let table = ["head\n".to_owned()]
            .into_iter()
            .chain([
                row("1\t1\t1", "0", "96", "Open"),
                row("1\t1\t1", "50", "31.5", "Driftk1t"),
                row("1\t1\t1", "300", "90", "Save"),
                row("1\t1\t2", "0", "90", "Caf\u{e9}"),
                row("2\t1\t1", "0", "90", "Done"),
            ])
            .collect::<String>();
        let page = lay_out(&table);
        assert_eq!(page.text, "Open Driftk1t   Save\nCaf\u{e9}\n\nDone");
        assert_eq!(page.unsure.len(), 1);
        assert_eq!(&page.text[page.unsure[0].clone()], "Driftk1t");
    }

    #[test]
    fn small_text_is_doubled_and_big_text_is_left() {
        let picture = || Picture::from_ppm(b"P6\n2 1\n255\n\0\0\0\xff\xff\xff").unwrap();
        assert_eq!(
            picture().enlarged_for(2).pixels,
            [0, 63, 191, 255].repeat(2)
        );
        assert_eq!(picture().enlarged_for(1).pixels, [0, 255]);
        assert!(Picture::from_ppm(b"P6\n9 9\n255\n\0").is_none());
    }
}
