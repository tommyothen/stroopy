//! Turns a likelihood every 40 ms into start and end times, the way "S2-Bonk"
//! was tuned.

const FRAME: f32 = 0.04;
/// A sound starts at this likelihood and lasts until it falls below `OFF`.
const ON: f32 = 0.68;
const OFF: f32 = 0.48;
/// In frames.
const LONGEST_GAP: usize = 12;
const SHORTEST: usize = 5;

/// In seconds.
pub fn spans(likely: &[f32]) -> Vec<(f32, f32)> {
    let likely = smooth(likely);
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < likely.len() {
        if likely[i] < ON {
            i += 1;
            continue;
        }
        let quiet_before = likely[..i].iter().rposition(|v| *v < OFF);
        let start = quiet_before.map_or(0, |at| at + 1);
        let lasts = likely[i..].iter().position(|v| *v < OFF);
        i = lasts.map_or(likely.len(), |n| i + n);
        match spans.last_mut() {
            Some((_, end)) if start - *end <= LONGEST_GAP => *end = i,
            _ => spans.push((start, i)),
        }
    }
    spans.retain(|(start, end)| end - start >= SHORTEST);
    spans
        .into_iter()
        .map(|(start, end)| (start as f32 * FRAME, end as f32 * FRAME))
        .collect()
}

/// The middle of each value and its neighbours, so one odd frame doesn't count.
fn smooth(likely: &[f32]) -> Vec<f32> {
    let last = likely.len().saturating_sub(1);
    (0..likely.len())
        .map(|i| {
            let mut near = [
                likely[i.saturating_sub(1)],
                likely[i],
                likely[(i + 1).min(last)],
            ];
            near.sort_by(f32::total_cmp);
            near[1]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_close_sounds_and_drops_blips() {
        let mut likely = vec![0.0; 100];
        likely[10] = 1.0; // one frame
        likely[20..23].fill(0.9); // too short
        likely[40..50].fill(0.9);
        likely[36..40].fill(0.5); // quieter start
        likely[55..60].fill(0.9); // 0.2 s later, so the same sound
        assert_eq!(spans(&likely), [(36.0 * FRAME, 60.0 * FRAME)]);
        assert!(spans(&[]).is_empty());
        assert_eq!(spans(&[0.9; 10]), [(0.0, 10.0 * FRAME)]);
    }
}
