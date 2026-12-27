//! Rank up to five plausible spans per spelling, then keep disjoint edits.
use super::{
    digit, lowercase, picker,
    sounds::{self, fold, lower, parts, Form, CMU, NUMS, TENS},
    titled, tokens, upper, Edit, Fixed, Pick,
};
use rapidfuzz::distance::levenshtein::normalized_similarity;
use std::{ops::Range, sync::LazyLock};
use stroopy_core::vocabulary::{is_common, COMMON, RARE};
use unicode_casefold::UnicodeCaseFold;

struct Span<'a> {
    range: Range<usize>,
    raw: &'a str,
    length: usize,
    text: String,
    sound: String,
    weak: String,
    normal: bool,
    cue: bool,
    marked: bool,
    first: String,
    last: String,
}

fn visual(w: &str) -> String {
    lower(w).chars().filter(|c| c.is_alphanumeric()).collect()
}

fn prefix(s: &str, n: usize) -> &str {
    &s[..s.char_indices().nth(n).map_or(s.len(), |x| x.0)]
}
fn suffix(s: &str, n: usize) -> &str {
    &s[s.char_indices().rev().nth(n - 1).map_or(0, |x| x.0)..]
}

fn contextual(before: &str, after: &str) -> bool {
    let punctuation = ['.', ',', ';', '!', '?', '\n'];
    let left = suffix(before, 65)
        .rsplit(punctuation)
        .next()
        .unwrap()
        .to_lowercase();
    let right = prefix(after, 40)
        .split(punctuation)
        .next()
        .unwrap()
        .to_lowercase();
    let mut prev = left.split_whitespace().rev().filter(|w| {
        !matches!(
            *w,
            "a" | "an"
                | "the"
                | "to"
                | "my"
                | "new"
                | "old"
                | "that"
                | "this"
                | "named"
                | "called"
                | "in"
                | "on"
        )
    });
    let last = prev.next().unwrap_or("");
    let next = right.split_whitespace().next().unwrap_or("");
    let clue = re!(
        r"(?i)\b(?:call(?:ed|ing)?|class|method|function|identifier|rename|renamed|import|variable|command|file|folder|table|type|parameter|field|module|package|install|repo|library|open|edit|line|branch|debug|run|build|merge|commit|patch|compile|plugin|binary|script|repository|test|update|endpoint|api|return|schema|column|setting|property|tool|flag|code|dependency|service|syntax|extension|log|config|attach|sheet|database|route|header|parser|component|path|version|project|app)\b"
    );
    clue.is_match(last)
        || matches!(
            next,
            "method"
                | "function"
                | "command"
                | "class"
                | "file"
                | "folder"
                | "table"
                | "flag"
                | "parameter"
                | "variable"
                | "package"
                | "module"
                | "project"
                | "app"
                | "component"
                | "library"
                | "setting"
                | "extension"
                | "service"
        )
        || matches!(last, "and" | "then" | "or") && prev.take(4).any(|w| clue.is_match(w))
}

fn spans(text: &str) -> Vec<Span<'_>> {
    let ms: Vec<_> = tokens(text)
        .map(|r| {
            let w = &text[r.clone()];
            (r, w.to_lowercase(), sounds::heard(w))
        })
        .collect();
    let mut out = Vec::new();
    for (i, (start, first, _)) in ms.iter().enumerate() {
        let mut normal = true;
        let mut flat = String::new();
        let mut sound = String::new();
        for (j, (end, last, key)) in ms.iter().enumerate().skip(i).take(8) {
            if j > i && !re!(r"^[ \t-]+$").is_match(&text[ms[j - 1].0.end..end.start]) {
                break;
            }
            sound.push_str(&key.sound);
            flat.push_str(&key.text);
            normal &= COMMON.contains(last.as_str());
            let range = start.start..end.end;
            let raw = &text[range.clone()];
            if sound.is_empty() {
                continue;
            }
            out.push(Span {
                cue: contextual(&text[..range.start], &text[range.end..]),
                range,
                raw,
                length: j - i + 1,
                text: flat.clone(),
                sound: sound.clone(),
                weak: fold(&sound),
                normal,
                marked: re!(r"(?i)[_.\d]|\b(?:dot|dash|hyphen|underscore)\b").is_match(raw),
                first: first.clone(),
                last: last.clone(),
            });
        }
    }
    out
}

struct Candidate<'a> {
    span: &'a Span<'a>,
    form: &'a Form,
    q: f64,
    phone: f64,
    graphic: f64,
    weak: f64,
}

fn sim(a: &str, b: &str) -> f64 {
    normalized_similarity(a.chars(), b.chars())
}

fn shortlist<'a>(forms: &'a [Form], spans: &'a [Span<'a>]) -> Vec<Candidate<'a>> {
    let mut options = Vec::new();
    for s in spans {
        let mut best: Option<Candidate> = None;
        for f in forms {
            let a = f.sound.chars().count();
            let b = s.sound.chars().count();
            if 2 * a < b || 2 * b < a {
                continue;
            }
            let phone = sim(&f.sound, &s.sound);
            let graphic = sim(&f.text, &s.text);
            let weak = sim(&f.weak, &s.weak);
            let q = 0.36 * phone + 0.22 * graphic + 0.16 * weak + 0.26 * phone.max(graphic);
            if q >= 0.36 && best.as_ref().is_none_or(|prev| q > prev.q) {
                best = Some(Candidate {
                    span: s,
                    form: f,
                    q,
                    phone,
                    graphic,
                    weak,
                })
            }
        }
        options.extend(best);
    }
    // Equal scores favour the first pronunciation, then the later, longer span.
    options.sort_by(|a, b| {
        b.q.total_cmp(&a.q)
            .then(b.span.range.start.cmp(&a.span.range.start))
            .then(b.span.range.end.cmp(&a.span.range.end))
    });
    options.truncate(5);
    options
}

// RapidFuzz strips equal ends before tracing an optimal edit path. Deletions
// take priority, then insertions where the previous row drops at this column.
fn components(form: &Form, s: &Span) -> (f64, f64) {
    let mut errors = vec![false; form.sound.chars().count()];
    let start = form
        .sound
        .chars()
        .zip(s.sound.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let a: Vec<_> = form.sound.chars().skip(start).collect();
    let b: Vec<_> = s.sound.chars().skip(start).collect();
    let end = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (mut i, mut j) = (a.len() - end, b.len() - end);
    let cols = i + 1;
    let mut d = vec![0; cols * (j + 1)];
    for (x, cell) in d[..cols].iter_mut().enumerate() {
        *cell = x;
    }
    for y in 1..=j {
        let row = y * cols;
        d[row] = y;
        for x in 1..=i {
            let k = row + x;
            d[k] = (d[k - 1].min(d[k - cols]) + 1)
                .min(d[k - cols - 1] + usize::from(a[x - 1] != b[y - 1]));
        }
    }
    while i > 0 {
        let k = j * cols + i;
        if j == 0 || d[k] > d[k - 1] {
            i -= 1;
            errors[start + i] = true
        } else {
            j -= 1;
            if j > 0 && d[k - cols] < d[k - cols - 1] {
                continue;
            }
            i -= 1;
            errors[start + i] = a[i] != b[j];
        }
    }
    let (mut pos, mut min, mut sum, mut count) = (0, 1f64, 0., 0usize);
    for &len in &form.units {
        if len > 1 {
            let cover =
                1. - errors[pos..pos + len].iter().filter(|&&e| e).count() as f64 / len as f64;
            min = min.min(cover);
            sum += cover;
            count += 1;
        }
        pos += len;
    }
    (min, sum / count.max(1) as f64)
}

fn stop(w: &str) -> bool {
    "a an the in on at and of for to next by or from that with this our your all please if
     i you me we it is as was can has have my their would will be just what are so then no
     yes his her about after now again yesterday today tomorrow when"
        .split_whitespace()
        .any(|x| x == w)
}

fn action(w: &str) -> bool {
    "set get send receive read write save load update reset create delete new remove add
     open close lock unlock start stop run install uninstall enable disable show hide
     connect disconnect import export upload download move copy push pull encrypt decrypt
     build unbuild mount unmount allow deny merge split start end play pause activate
     deactivate reopen redo undo"
        .split_whitespace()
        .any(|x| x == w)
}

fn digits_of(raw: &str) -> String {
    let mut out = String::new();
    let mut tokens = re!("[0-9]+|[a-z]+")
        .find_iter(raw)
        .map(|m| m.as_str())
        .peekable();
    while let Some(t) = tokens.next() {
        if t.as_bytes()[0].is_ascii_digit() {
            out.push_str(t)
        } else if let Some(i) = NUMS.iter().position(|&n| n == t) {
            out.push_str(&i.to_string())
        } else if let Some(i) = TENS.iter().position(|&n| n == t) {
            let unit = tokens.peek().is_some_and(|n| NUMS[..10].contains(n));
            out.push_str(&(if unit { i } else { i * 10 }).to_string());
        }
    }
    out
}

fn letters(parts: &[String]) -> Vec<String> {
    parts
        .iter()
        .filter(|t| t.chars().all(char::is_alphabetic))
        .map(|t| lower(t))
        .collect()
}

fn covered(w: &str, keys: &[String], c: &Candidate, text: &str) -> bool {
    let s = c.span;
    let said = letters(&parts(s.raw, false));
    if let (Some(key), Some(first)) = (keys.first(), said.first()) {
        if key != first
            && (said.len() > 1
                && matches!(
                    first.as_str(),
                    "call"
                        | "run"
                        | "type"
                        | "open"
                        | "rename"
                        | "check"
                        | "delete"
                        | "please"
                        | "use"
                        | "try"
                        | "install"
                        | "update"
                        | "add"
                        | "set"
                        | "get"
                )
                || action(key) && action(first))
        {
            return false;
        }
    }
    let after = &text[s.range.end..];
    if text[..s.range.start].ends_with('@') || after.starts_with('@') {
        return false;
    }
    if let Some(m) = re!(r"^[ \t-]+([a-z]+|\d+)").captures(&lower(prefix(after, 24))) {
        let x = &m[1];
        if x.chars().all(digit)
            || NUMS.contains(&x)
            || TENS.contains(&x)
            || matches!(x, "dot" | "point" | "dash" | "hyphen" | "underscore")
        {
            return false;
        }
    }
    let raw = lower(s.raw);
    if re!(r"\b(?:not|never|no|cannot|don't|can't|won't|isn't|didn't|wasn't|doesn't)\b")
        .is_match(&raw)
    {
        return false;
    }
    let has = |x: &str| keys.iter().any(|key| key == x);
    if raw
        .split_whitespace()
        .any(|x| matches!(x, "and" | "then" | "but" | "or") && !has(x))
    {
        return false;
    }
    let target: String = w.chars().filter(char::is_ascii_digit).collect();
    if target.is_empty() {
        if raw.chars().any(|c| c.is_ascii_digit()) {
            return false;
        }
    } else if target != digits_of(&raw) && target != digits_of(&raw.replace("oh", "zero")) {
        return false;
    }
    if !w.contains('_') && re!(r"_|\bunder[ -]?score\b").is_match(&raw)
        || !w.contains('-') && !has("dash") && re!(r"\b(?:dash|hyphen|minus)\b").is_match(&raw)
        || !w.contains('.') && !has("dot") && re!(r"\b(?:dot|period)\b|\.").is_match(&raw)
    {
        return false;
    }
    if w.contains('_')
        && re!("_|under[ -]?score|under[ -]?scor|under[ -]?school")
            .find_iter(&raw)
            .count()
            < w.matches('_').count()
        || w.contains('-')
            && re!("-|hyphen|dash|minus").find_iter(&raw).count() < w.matches('-').count()
    {
        return false;
    }
    let dots = w.matches('.').count();
    if dots>0&&re!(r"\.|\b(?:dot|dott|period)\b").find_iter(&raw).count()<dots
    &&(!re!(r"(?i)\.(?:wav|jpg|mp[34]|docx|pdf|png|aif|csv|md|js|ts|rs|json|xml|yaml|log|svg|m4a|zip|txt)$").is_match(w)
    ||re!(r"\.|\b(?:dot|dark|dock|dart|period)\b").find_iter(&raw).count()<dots){return false}
    if w.contains('\'') && !raw.contains('\'') && !raw.contains("apostrophe") {
        return false;
    }
    // Don't swallow a neighbouring function word.
    s.length == 1
        || !(stop(&s.first) && !c.form.text.starts_with(&s.first)
            || stop(&s.last) && !c.form.text.ends_with(&s.last))
}

/// CMUdict can't help here, as it has names in lower case too.
fn everyday(word: &str) -> bool {
    is_common(word) || RARE.contains(word)
}

fn capitals_only(raw: &str, word: &str) -> bool {
    lowercase(raw)
        && (titled(word)
            || upper(word)
            || capital(word) && !word.chars().skip(1).any(char::is_uppercase))
        && raw.case_fold().eq(word.case_fold())
        && (everyday(raw) || raw.contains('-') && raw.split('-').all(everyday))
}

fn ordinary(s: &Span, ps: &[String], exact: bool) -> bool {
    if s.cue || s.marked {
        return false;
    }
    exact
        && (s.normal
            || CMU.contains_key(s.raw.to_lowercase().as_str())
                && ps.iter().all(|t| COMMON.contains(lower(t).as_str())))
        || s.normal && (lowercase(s.raw) || s.length == 1 && stop(&s.first))
}

fn flag(b: bool) -> f64 {
    f64::from(b)
}
fn capital(w: &str) -> bool {
    w.starts_with(char::is_uppercase)
}

// Feature order is part of the trained scorer's format.
fn vector(w: &str, c: &Candidate, coverage: (f64, f64), similarity: f64) -> [f64; 38] {
    let Candidate {
        span: s,
        form: f,
        q,
        phone,
        graphic,
        weak,
    } = *c;
    let (a, b) = (&f.sound, &s.sound);
    let (x, y) = (&f.text, &s.text);
    let (m, n) = (a.chars().count(), b.chars().count());
    [
        q,
        phone,
        graphic,
        weak,
        graphic.max(phone),
        phone.min(graphic),
        coverage.0,
        coverage.1,
        flag(phone == 1.),
        flag(graphic == 1.),
        flag(weak == 1.),
        flag(prefix(a, 1) == prefix(b, 1)),
        flag(suffix(a, 1) == suffix(b, 1)),
        flag(prefix(a, 2) == prefix(b, 2)),
        flag(suffix(a, 2) == suffix(b, 2)),
        flag(prefix(x, 1) == prefix(y, 1)),
        flag(suffix(x, 1) == suffix(y, 1)),
        flag(x.starts_with(y) || x.ends_with(y)),
        flag(y.starts_with(x) || y.ends_with(x)),
        m.min(22) as f64 / 12.,
        n.min(22) as f64 / 12.,
        m.min(n) as f64 / m.max(n).max(1) as f64,
        f.units.len().min(6) as f64 / 4.,
        s.length as f64 / 4.,
        flag(s.length == 1),
        flag(stop(&s.first)),
        flag(stop(&s.last)),
        flag(s.normal),
        flag(s.marked),
        flag(capital(s.raw)),
        flag(titled(s.raw)),
        flag(s.raw.chars().skip(1).any(char::is_uppercase)),
        flag(lowercase(w)),
        flag(titled(w)),
        flag(upper(w)),
        flag(w.contains(['_', '-', '.'])),
        flag(w.chars().any(digit)),
        similarity,
    ]
}

fn score(features: [f64; 38]) -> f64 {
    type Layer = (Vec<Vec<f32>>, Vec<f32>);
    static LAYERS: LazyLock<Vec<Layer>> =
        LazyLock::new(|| serde_json::from_str(include_str!("../words/scorer.json")).unwrap());
    let mut x = features.map(|v| v as f32).to_vec();
    for (i, (weights, bias)) in LAYERS.iter().enumerate() {
        let mut y = vec![0f32; bias.len()];
        for (v, row) in x.iter().zip(weights) {
            for (out, w) in y.iter_mut().zip(row) {
                *out += v * w
            }
        }
        for (out, b) in y.iter_mut().zip(bias) {
            *out += b;
            if i + 1 < LAYERS.len() {
                *out = out.max(0.)
            }
        }
        x = y;
    }
    x[0] as f64
}

fn evidence(pick: &Pick, c: &Candidate, z: f64, exact: bool) -> f64 {
    let w = &pick.word;
    let s = c.span;
    let q = c.q;
    let mut x = z + 4. * (q - 0.75) + 0.65 * flag(s.cue) + 0.7 * flag(s.marked) + 1.1 * flag(exact);
    if w.chars().count() <= 4 && !exact {
        x -= 2.
    }
    if q < 0.58 {
        x -= 2.
    }
    if q >= 0.7 && capital(s.raw) && capital(w) && !s.normal {
        x += 1.
    }
    if q >= 0.75 && s.marked {
        x += 0.6
    }
    if s.normal && !s.marked && !s.cue {
        x -= 1.8
    }
    x -= (pick.privacy as f64 + 4.).max(0.) * 1.5
        + (1. - pick.utility as f64).max(0.) * 0.45
        + flag(pick.alone) * 1.1;
    if pick.alone && !s.cue && !s.marked {
        x -= 5.
    }
    x
}

struct Proposal {
    range: Range<usize>,
    pick: usize,
    value: f64,
    q: f64,
}

fn select(text: &str, picks: &[Pick]) -> Vec<Proposal> {
    let sensitive = re!(
        r"(?i)\b(?:password|passcode|passphrase|secret|verification code|recovery key|private key)\b"
    );
    if picks.is_empty() || sensitive.is_match(text) {
        return vec![];
    }
    let spans = spans(text);
    let mut options = Vec::new();
    for (pick, p) in picks.iter().enumerate() {
        let w = &p.word;
        if picker::invalid(w) || picker::filtered(w) || tokens(w).next() != Some(0..w.len()) {
            continue;
        }
        let key = visual(w);
        if key.chars().count() < 2 {
            continue;
        }
        let ps = parts(w, true);
        let keys = letters(&ps);
        for c in shortlist(&sounds::forms(w, &ps), &spans) {
            let s = c.span;
            if c.q < 0.43
                || w.chars().count() < 4 && c.q < 0.75
                || tokens(s.raw).any(|r| &s.raw[r] == w)
            {
                continue;
            }
            let raw = visual(s.raw);
            let exact = key == raw;
            if capitals_only(s.raw, w) || ordinary(s, &ps, exact) || !covered(w, &keys, &c, text) {
                continue;
            }
            let coverage = components(c.form, s);
            if ps.len() > 1 && (coverage.0 < 0.23 || coverage.1 < 0.51) {
                continue;
            }
            let z = score(vector(w, &c, coverage, sim(&key, &raw)));
            let value = evidence(p, &c, z, exact);
            if value >= -2. {
                options.push(Proposal {
                    range: s.range.clone(),
                    pick,
                    value,
                    q: c.q,
                })
            }
        }
    }
    options.sort_by(|a, b| b.value.total_cmp(&a.value).then(b.q.total_cmp(&a.q)));
    let mut result: Vec<Proposal> = Vec::new();
    for opt in options {
        if !result
            .iter()
            .any(|x| opt.range.start < x.range.end && opt.range.end > x.range.start)
        {
            result.push(opt)
        }
    }
    result.sort_by_key(|d| d.range.start);
    result
}

/// Apply only screen spellings. Inserted words are never reconsidered.
pub fn fix(heard: &str, picks: &[Pick]) -> Fixed {
    let mut text = String::with_capacity(heard.len());
    let mut used = Vec::new();
    let mut pos = 0;
    for d in select(heard, picks) {
        text.push_str(&heard[pos..d.range.start]);
        let start = text.len();
        let word = picks[d.pick].word.clone();
        text.push_str(&word);
        used.push(Edit {
            word,
            range: start..text.len(),
            pick: d.pick,
        });
        pos = d.range.end;
    }
    text.push_str(&heard[pos..]);
    Fixed { text, used }
}
