//! `stroopy-bonk <mmproj> <model> <head>` finds sounds people make with their
//! mouths. stroopyd runs it, so a crash in here can't stop dictation.
//!
//! It prints `[]` when ready. Then it reads a sample count (u32) and that many
//! f32 samples at 16 kHz, prints the sounds as `[[start, end], ...]` in seconds,
//! and waits for more until stdin closes.

mod head;
mod spans;

use anyhow::{bail, Context, Result};
use head::{Head, WIDTH};
use std::{
    ffi::{c_char, c_long, CString},
    io::{ErrorKind, Read, Write},
    path::Path,
    ptr::{self, NonNull},
};

const RATE: usize = 16_000;
/// "S2-Bonk" was tuned on windows this long, with this much overlap.
const WINDOW: usize = 20 * RATE;
const OVERLAP: usize = 5 * RATE;
/// Samples per likelihood, 40 ms.
const FRAME: usize = RATE / 25;

#[repr(C)]
struct Encoder {
    _private: [u8; 0],
}

extern "C" {
    fn encoder_open(mmproj: *const c_char, model: *const c_char) -> *mut Encoder;
    fn encoder_run(
        encoder: *mut Encoder,
        samples: *const f32,
        count: usize,
        out: *mut *const f32,
    ) -> c_long;
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mmproj, model, head] = &args[..] else {
        bail!("usage: stroopy-bonk <mmproj> <model> <head>")
    };
    let head = Head::load(Path::new(head))?;
    let (mmproj, model) = (CString::new(&mmproj[..])?, CString::new(&model[..])?);
    let encoder = unsafe { encoder_open(mmproj.as_ptr(), model.as_ptr()) };
    let encoder = NonNull::new(encoder).context("could not load the encoder")?;
    let mut input = std::io::stdin().lock();
    println!("[]");
    loop {
        let mut count = [0; 4];
        match input.read_exact(&mut count) {
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(()),
            result => result?,
        }
        let mut bytes = vec![0; u32::from_le_bytes(count) as usize * 4];
        input.read_exact(&mut bytes)?;
        let samples: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let likely = listen(encoder, &head, &samples)?;
        println!("{}", serde_json::to_string(&spans::spans(&likely))?);
        std::io::stdout().flush()?;
    }
}

/// How likely each 40 ms is to be a sound.
fn listen(encoder: NonNull<Encoder>, head: &Head, samples: &[f32]) -> Result<Vec<f32>> {
    let mut likely: Vec<f32> = Vec::new();
    let mut start = 0;
    while start < samples.len() {
        let end = (start + WINDOW).min(samples.len());
        let mut states = ptr::null();
        let count = unsafe {
            let part = &samples[start..end];
            encoder_run(encoder.as_ptr(), part.as_ptr(), part.len(), &mut states)
        };
        let count = usize::try_from(count).context("the encoder failed")?;
        if count > 0 {
            let states = unsafe { std::slice::from_raw_parts(states, count / WIDTH * WIDTH) };
            let new = head.run(states);
            // Windows know least about their edges, so change over mid-overlap.
            let from = if start == 0 { 0 } else { OVERLAP / 2 / FRAME };
            likely.truncate(start / FRAME + from);
            likely.extend(new.iter().skip(from));
        }
        if end == samples.len() {
            break;
        }
        start += WINDOW - OVERLAP;
    }
    Ok(likely)
}
