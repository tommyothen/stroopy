//! Cuts long recordings into parts the speech model can take.

use crate::audio::SAMPLE_RATE;

/// Cohere Transcribe refuses anything over 35 seconds.
const LONGEST: usize = 30 * SAMPLE_RATE;
/// How far back to look for a pause to cut at.
const SEARCH: usize = 12 * SAMPLE_RATE;
const PAUSE: usize = SAMPLE_RATE * 3 / 10;

/// Cuts at the quietest moment, so words stay whole.
pub fn split(samples: &[f32]) -> Vec<&[f32]> {
    let mut parts = Vec::new();
    let mut rest = samples;
    while rest.len() > LONGEST {
        let (part, tail) = rest.split_at(pause(rest, LONGEST - SEARCH, LONGEST));
        parts.push(part);
        rest = tail;
    }
    parts.push(rest);
    parts
}

/// The middle of the quietest moment between two points.
pub fn pause(samples: &[f32], from: usize, to: usize) -> usize {
    let quietest = (from..to - PAUSE)
        .step_by(PAUSE / 6)
        .min_by(|&a, &b| energy(&samples[a..a + PAUSE]).total_cmp(&energy(&samples[b..b + PAUSE])));
    quietest.unwrap_or(from) + PAUSE / 2
}

fn energy(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_at_pauses_and_loses_nothing() {
        let mut samples = vec![0.2; 70 * SAMPLE_RATE];
        for second in [25, 47] {
            samples[second * SAMPLE_RATE..(second + 1) * SAMPLE_RATE].fill(0.0);
        }
        let parts = split(&samples);
        assert_eq!(parts.concat(), samples);
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|part| part.len() <= LONGEST));
        let cut = parts[0].len() / SAMPLE_RATE;
        assert_eq!(cut, 25);
        assert_eq!((parts[0].len() + parts[1].len()) / SAMPLE_RATE, 47);
    }
}
