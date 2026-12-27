//! Picks useful spellings from one window for one utterance.
//! Drop the picks and edits with the dictation. Both can contain private text.

use std::{ops::Range, sync::LazyLock};

macro_rules! re {
    ($pattern:literal) => {{
        static RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern).unwrap());
        &*RE
    }};
}

mod align;
mod picker;
mod sounds;

pub use align::fix;
pub use picker::Picker;

/// Distinct spellings in reading order. Scores are raw model logits.
pub type Picks = Vec<Pick>;

pub struct Pick {
    pub word: String,
    pub utility: f32,
    pub privacy: f32,
    pub alone: bool,
    /// UTF-8 byte ranges in the original window text.
    pub ranges: Vec<Range<usize>>,
}

pub struct Fixed {
    pub text: String,
    pub used: Vec<Edit>,
}

pub struct Edit {
    pub word: String,
    /// UTF-8 byte range in the corrected sentence.
    pub range: Range<usize>,
    /// Index into the picks passed to fix.
    pub pick: usize,
}

// Python's word characters are letters, numbers and underscore. In particular,
// a combining mark is not part of a word.
fn tokens(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    static TOKEN: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
        fancy_regex::Regex::new(r"(?<![\pL\pN_])\.?[\pL\pN]+(?:[._'-][\pL\pN]+)*").unwrap()
    });
    TOKEN.find_iter(text).map(|m| m.unwrap().range())
}

fn title(w: &str) -> String {
    let mut out = String::new();
    let mut prev = false;
    for c in w.chars() {
        if prev {
            out.extend(c.to_lowercase())
        } else {
            out.extend(c.to_uppercase())
        }
        prev = c.is_lowercase() || c.is_uppercase();
    }
    out
}

fn upper(w: &str) -> bool {
    w.chars().any(char::is_uppercase) && !w.chars().any(char::is_lowercase)
}
fn lowercase(w: &str) -> bool {
    w.chars().any(char::is_lowercase) && !w.chars().any(char::is_uppercase)
}
fn titled(w: &str) -> bool {
    w.chars().any(char::is_uppercase) && w == title(w)
}
// Python isdigit also includes non-decimal digits such as superscripts.
fn digit(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && re!(
        r"[\d²³¹፩-፱᧚⁰⁴-⁹₀-₉①-⑨⑴-⑼⒈-⒐⓪⓵-⓽⓿❶-❾➀-➈➊-➒\x{10a40}-\x{10a43}\x{10e60}-\x{10e68}\x{11052}-\x{1105a}\x{1f100}-\x{1f10a}]"
    ).is_match(c.encode_utf8(&mut [0;4])))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn pick(word: &str) -> Pick {
        Pick {
            word: word.into(),
            utility: 2.0,
            privacy: -6.0,
            alone: false,
            ranges: Vec::new(),
        }
    }

    #[test]
    fn edits_point_into_the_new_utf8_text() {
        let picks = [pick("budget.csv"), pick("Siobhán")];
        let fixed = fix("Café. Call siobhan. Open budget dot C S V.", &picks);
        assert_eq!(fixed.text, "Café. Call Siobhán. Open budget.csv.");
        assert_eq!(fixed.used.len(), 2);
        for (edit, index) in fixed.used.iter().zip([1, 0]) {
            assert_eq!(edit.pick, index);
            assert_eq!(&fixed.text[edit.range.clone()], picks[index].word);
        }
    }

    #[test]
    fn capitals_need_a_reason_even_with_a_technical_cue() {
        for (raw, word, want) in [
            ("table", "Table", "table"),
            ("table", "TABLE", "table"),
            ("on-call", "On-Call", "on-call"),
            ("kicad", "KiCad", "KiCad"),
            ("siobhan", "Siobhan", "Siobhan"),
            ("alice", "Alice", "Alice"),
        ] {
            let fixed = fix(&format!("Open {raw}."), &[pick(word)]);
            assert_eq!(fixed.text, format!("Open {want}."));
        }
    }

    #[test]
    fn private_words_are_never_inserted() {
        assert!(fix("Open sk dash project.", &[pick("sk-project")])
            .used
            .is_empty());
        assert!(fix("My password is kicad.", &[pick("KiCad")])
            .used
            .is_empty());
    }

    #[test]
    #[ignore = "set STROOPY_SCREEN_MODEL to the local model directory"]
    fn model_keeps_repeated_spellings_in_reading_order() -> anyhow::Result<()> {
        let dir = std::env::var_os("STROOPY_SCREEN_MODEL").unwrap();
        let picker = Picker::load(std::path::Path::new(&dir))?;
        let text = "Café Siobhán Wale\nCall Siobhán today.";
        let picks = picker.pick(text)?;
        assert_eq!(
            picks.iter().map(|p| p.word.as_str()).collect::<Vec<_>>(),
            ["Siobhán", "Wale"]
        );
        assert_eq!(picks[0].ranges, [6..14, 25..33]);
        assert!(picker.pick("Project KiCad\nPassword: KiCad")?.is_empty());
        Ok(())
    }
}
