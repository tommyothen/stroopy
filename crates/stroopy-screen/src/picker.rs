use super::{digit, lowercase, titled, tokens, upper, Pick, Picks};
use anyhow::{anyhow, ensure, Result};
use rten::{Model, Value};
use std::{collections::HashMap, path::Path, sync::LazyLock};
use stroopy_core::vocabulary::{COMMON, RARE};
use tokenizers::Tokenizer;
use unicode_normalization::UnicodeNormalization;

pub struct Picker {
    model: Model,
    tokenizer: Tokenizer,
}

impl Picker {
    pub fn load(dir: &Path) -> Result<Self> {
        let model = Model::load_file(dir.join("model.onnx"))?;
        ensure!(!model.output_ids().is_empty(), "No picker output");
        let mut tokenizer =
            Tokenizer::from_file(dir.join("tokenizer.json")).map_err(anyhow::Error::from_boxed)?;
        tokenizer
            .with_truncation(None)
            .map_err(anyhow::Error::from_boxed)?
            .with_padding(None);
        Ok(Self { model, tokenizer })
    }

    fn scores(&self, ids: &[u32], shapes: &[i32]) -> Result<Vec<f32>> {
        let n = ids.len() + 2;
        let input = |name: &str, data: Vec<i32>| -> Result<_> {
            Ok((
                self.model.node_id(name)?,
                Value::from_shape([1, n], data)?.into(),
            ))
        };
        let inputs = vec![
            input(
                "ids",
                std::iter::once(101)
                    .chain(ids.iter().map(|&x| x as i32))
                    .chain([102])
                    .collect(),
            )?,
            input(
                "shape_ids",
                std::iter::once(0)
                    .chain(shapes.iter().copied())
                    .chain([0])
                    .collect(),
            )?,
            input("mask", vec![1; n])?,
        ];
        let [output] = self
            .model
            .run_n(inputs, [self.model.output_ids()[0]], None)?;
        let (shape, scores) = output.into_shape_vec::<f32, 3>()?;
        ensure!(shape == [1, n, 2], "Unexpected picker output shape");
        Ok(scores)
    }

    pub fn pick(&self, text: &str) -> Result<Picks> {
        let enc = self
            .tokenizer
            .encode(text, false)
            .map_err(|_| anyhow!("Could not tokenise window"))?;
        let ids = enc.get_ids();
        let offsets = enc.get_offsets();
        let mut shapes = vec![0; ids.len()];
        let mut starts = vec![None; ids.len()];
        let mut j = 0;
        for range in tokens(text) {
            while j < ids.len() && offsets[j].1 <= range.start {
                j += 1
            }
            if j == ids.len() || offsets[j].0 >= range.end {
                continue;
            }
            let w = &text[range.clone()];
            let layout = context(&text[..range.start], &text[range.end..]);
            let code = shape(w) + 12 * layout + 72 * i32::from(!w.is_ascii());
            let end = range.end;
            starts[j] = Some((range, layout == 1));
            while j < ids.len() && offsets[j].0 < end {
                shapes[j] = code;
                j += 1
            }
        }

        let mut indices = HashMap::new();
        let mut words = Picks::new();
        let mut left = 0;
        while left < ids.len() {
            // Reserve two pieces for CLS and SEP. Keep split words together.
            let mut right = (left + 254).min(ids.len());
            if right < ids.len() && shapes[right] != 0 && starts[right].is_none() {
                right = (left + 1..right)
                    .rev()
                    .find(|&k| starts[k].is_some())
                    .unwrap_or(right);
            }
            if starts[left..right].iter().any(Option::is_some) {
                let scores = self.scores(&ids[left..right], &shapes[left..right])?;
                for (i, start) in starts[left..right].iter().enumerate() {
                    let Some((range, alone)) = start else {
                        continue;
                    };
                    let word = &text[range.clone()];
                    let index = *indices.entry(word).or_insert_with(|| {
                        words.push(Pick {
                            word: word.into(),
                            utility: -100.,
                            privacy: -100.,
                            alone: false,
                            ranges: vec![],
                        });
                        words.len() - 1
                    });
                    let pick = &mut words[index];
                    pick.ranges.push(range.clone());
                    pick.alone |= alone;
                    pick.utility = pick.utility.max(scores[2 * i + 2]);
                    pick.privacy = pick.privacy.max(scores[2 * i + 3]);
                }
            }
            left = right;
        }
        choose(text, words)
    }
}

// A single unsafe occurrence vetoes the spelling everywhere.
fn choose(text: &str, mut words: Picks) -> Result<Picks> {
    let blocked = mask(text)?;
    words.retain(|p| {
        p.privacy < -1.0
            && !invalid(&p.word)
            && p.utility + if rule(&p.word) { 3.0 } else { 0.0 } >= -1.0
            && p.ranges.iter().all(|r| {
                !blocked[r.clone()].contains(&true)
                    && !re!(r"^[!@#$%^*~+][A-Za-z0-9]").is_match(&text[r.end..])
            })
    });
    Ok(words)
}

fn context(before: &str, after: &str) -> i32 {
    let before = before.rsplit('\n').next().unwrap();
    let end = after.split('\n').next().unwrap().trim().is_empty();
    if before.trim().is_empty() {
        if end {
            1
        } else {
            2
        }
    } else if before.trim_end().ends_with(['=', ':']) {
        3
    } else if before.ends_with("  ") || before.ends_with('\t') {
        4
    } else if end {
        5
    } else {
        0
    }
}

fn shape(w: &str) -> i32 {
    if !w.chars().any(char::is_alphabetic) {
        1
    } else if re!(r"^[0-9a-fA-F]{7,}$").is_match(w) {
        2
    } else if w.chars().any(digit) {
        3
    } else if w.contains('.') {
        4
    } else if w.contains('_') {
        5
    } else if w.contains('-') {
        6
    } else if w.contains('\'') {
        7
    } else if upper(w) {
        8
    } else if titled(w) {
        9
    } else if lowercase(w) {
        10
    } else {
        11
    }
}

pub(super) fn invalid(w: &str) -> bool {
    let n = w.chars().count();
    !(2..=42).contains(&n)
        || w.chars().filter(|c| c.is_alphabetic()).count() < 2
        || re!(r"(?i)^(?:[a-f0-9]{7,}|[a-z\d_-]{31,})$").is_match(w)
        || w.chars().filter(|&c| digit(c)).count() >= 5
        || n > 10 && w.chars().filter(|c| c.is_uppercase()).count() > 5
        || w.is_ascii() && n > 7 && !re!("(?i)[aeiouy]").is_match(w)
}

// Called only after invalid() has excluded opaque words and long numbers.
fn rule(w: &str) -> bool {
    let n = w.chars().count();
    let digits = w.chars().filter(|&c| digit(c)).count();
    let caps = w.chars().filter(|c| c.is_uppercase()).count();
    if digits >= 2 && caps >= 3
        || n >= 16 && caps >= 5 && !w.contains(['.', '_']) && (digits > 0 || caps * 5 > n * 2)
    {
        return false;
    }
    let low = w.to_lowercase();
    let compound = w.contains('-') && low.split('-').all(|p| COMMON.contains(p));
    w.contains(['_', '.'])
        || re!("[a-z][A-Z]|[A-Z]{2}[a-z]").is_match(w)
        || !COMMON.contains(low.as_str())
            && (w.chars().filter(|c| c.is_alphabetic()).count() >= 3
                && !COMMON.contains(w)
                && !compound
                && !w.contains('\'')
                || titled(w) && (COMMON.contains(w) || RARE.contains(w)))
}

static FILTERS: LazyLock<[fancy_regex::Regex; 5]> = LazyLock::new(|| {
    [
        r#"(?ix)
        (?<![\pL\pN_])
        (?:pass[\x20\t_-]?(?:w[o0]rd|phrase|code)|p[αa]ssword|pwd|pin|otp|secret|
           (?:access[\x20_-]?)?token|api[\x20_-]?key|authorization|bearer|
           (?:login|recovery|verification|security|sort|sign[\x20-]?in)[\x20_-]?code|
           account[\x20_-]?(?:no|number)|iban|card\x20number|unlock\x20with)
        (?![\pL\pN_])
        (?:["']?[\x20\t]*(?::|=|is(?![\pL\pN_]))[\x20\t]*|[\x20\t]+|\r?\n[\x20\t]*)[^\n]*"#,
        r"(?i)[\pL\pN_.+-]+[ \t]*@[ \t]*[\pL\pN_-]+(?:[ \t]*\.[ \t]*[\pL\pN_-]+)*",
        r"(?i)(?<![\pL\pN_])\+?[0-9OI][\dOI \t().-]{4,}[0-9OI](?![\pL\pN_])",
        r"(?i)(?<![\pL\pN_])(?:ghp_|gho_|sk[_-]|fake_|AKIA|eyJ)[\pL\pN_.-]+",
        r"(?i)(?<![\pL\pN_])(?:[a-f0-9]{8,}|GB\d{2}(?:[ \t]*[A-Z0-9]){18}|[a-z0-9_-]{24,}={0,2})\b",
    ]
    .map(|p| fancy_regex::Regex::new(p).unwrap())
});

fn sensitive(line: &str) -> bool {
    let labels = re!(r"(?ix)\b(?:
        (?:temporary|one[\x20-]?time|access|wifi|wi-fi|wireless|recovery|backup|confirmation|
           door|entry|invitation|invite|two[\x20-]?factor|auth|authentication|pairing|device|
           bank|payment|activation|reset|unlock|vault|security|pass|private|client)
        [\s_-]?(?:key|word|code|secret|pin|number|details|phrase|password|answer|link)s?
        |p[a@4]ss[\s_-]?(?:w[o0]r[dcl]|phrase|code)|passw[o0]rt|contraseña|senha|wachtwoord|
        mot\x20de\x20passe|hasło|пароль|密码|sensitive|confidential|private|credentials?|
        secret|passwords?|one[\x20-]time|2fa|mfa|otp|totp|pin|cvv|iban|ssn|billing|telephone|
        mobile|postcode|post\x20code|passport|birth|dob|national\x20insurance|medical\x20record|
        keep\x20safe|do\x20not\x20share|don't\x20share|log\x20in\x20with|sign\x20in\x20with)\b");
    labels.is_match(&line.nfkc().collect::<String>())
        || re!(r"[@\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff]").is_match(line)
}

pub(super) fn filtered(word: &str) -> bool {
    FILTERS.iter().any(|pat| pat.is_match(word).unwrap_or(true))
}

fn mask(text: &str) -> Result<Vec<bool>> {
    let mut blocked = vec![false; text.len()];
    for pat in FILTERS.iter() {
        for m in pat.find_iter(text) {
            blocked[m?.range()].fill(true)
        }
    }
    let mut previous = false;
    // Keep CRLF together, as in Python splitlines(keepends=True).
    let lines = re!(
        r"[^\n\r\x0b\x0c\x1c-\x1e\x85\u2028\u2029]*(?:\r\n|[\n\r\x0b\x0c\x1c-\x1e\x85\u2028\u2029]|\z)"
    );
    for m in lines.find_iter(text) {
        let line = m.as_str();
        let danger = sensitive(line);
        if danger || previous {
            blocked[m.range()].fill(true);
        }
        previous = danger
            && (line.split_whitespace().count() <= 4 || line.trim_end().ends_with([':', '=']));
    }
    Ok(blocked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_occurrence_vetoes_the_whole_pick() {
        for text in [
            "KiCad\nＰａｓｓｗｏｒｄ:\r\nKiCad",
            "KiCad\nKiCad@example.org",
            "KiCad!1",
        ] {
            let mut pick = crate::tests::pick("KiCad");
            pick.ranges = text
                .match_indices("KiCad")
                .map(|(i, w)| i..i + w.len())
                .collect();
            assert!(choose(text, vec![pick]).unwrap().is_empty());
        }
    }
}
