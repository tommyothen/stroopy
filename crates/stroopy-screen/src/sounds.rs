//! Compare a spoken span with several ways of reading a screen spelling aloud.
use super::upper;
use std::{collections::HashMap, sync::LazyLock};
use stroopy_core::vocabulary::COMMON;
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::{char::canonical_combining_class, UnicodeNormalization};

pub fn lower(w: &str) -> String {
    let mut text = String::new();
    for c in w.case_fold() {
        match c {
            'ø' => text.push('o'),
            'ł' => text.push('l'),
            'æ' => text.push_str("ae"),
            'œ' => text.push_str("oe"),
            'ð' | 'đ' => text.push('d'),
            'þ' => text.push_str("th"),
            'ı' => text.push('i'),
            _ => text.push(c),
        }
    }
    text.nfkd()
        .filter(|&c| canonical_combining_class(c) == 0)
        .collect()
}

static ALIASES: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    include_str!("../words/spoken.txt")
        .lines()
        .filter_map(|l| l.trim().split_once('|'))
        .collect()
});

// Each stress-free ARPAbet phone occupies one character.
pub static CMU: LazyLock<HashMap<&str, String>> = LazyLock::new(|| {
    let arpa = "AA AE AH AO AW AY B CH D DH EH ER EY F G HH IH IY JH K L M N NG OW OY P R S SH T TH UH UW V W Y Z ZH";
    let codes: HashMap<_, _> = arpa
        .split_whitespace()
        .zip("aAuoWiBCDEeRYFGhIyJKLMNnOUPrSHTtqvVwXzZ".chars())
        .collect();
    include_str!("../words/cmudict.dict")
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('#').next()?.split_whitespace();
            let word = parts.next()?;
            if word.contains('(') {
                return None;
            }
            Some((
                word,
                parts
                    .map(|p| codes[p.trim_end_matches(['0', '1', '2'])])
                    .collect(),
            ))
        })
        .collect()
});

pub fn fold(phones: &str) -> String {
    let mut out = String::new();
    for c in phones.chars() {
        let key = match c {
            'a' | 'A' | 'u' | 'o' | 'W' | 'i' | 'e' | 'R' | 'Y' | 'I' | 'y' | 'O' | 'U' | 'q'
            | 'v' => '0',
            'P' | 'B' => 'p',
            'K' | 'G' => 'k',
            'S' | 'z' | 'H' | 'Z' => 's',
            'D' | 'T' | 'E' | 't' => 't',
            'V' | 'F' => 'f',
            'N' | 'n' => 'n',
            'J' | 'C' => 'j',
            _ => c,
        };
        if key != '0' || !out.ends_with('0') {
            out.push(key)
        }
    }
    out
}

fn phone(w: &str) -> String {
    if let Some(p) = CMU.get(w) {
        return p.clone();
    }
    let mut chars = w.chars().peekable();
    let mut simple = String::new();
    while let Some(c) = chars.next() {
        if c.is_ascii_lowercase() && !"aeiou".contains(c) && chars.peek() == Some(&c) {
            chars.next();
        }
        simple.push(
            if c == 'c' && matches!(chars.peek(), Some('e' | 'y' | 'i')) {
                's'
            } else {
                c
            },
        );
    }
    if simple.chars().count() > 3 && simple.ends_with('e') {
        simple.pop();
    }
    // Longer graphemes take precedence over single letters.
    const GRAPHEMES: &[(&str, &str)] = &[
        ("tion", "HuN"),
        ("ough", "o"),
        ("igh", "i"),
        ("tch", "C"),
        ("ph", "F"),
        ("ee", "y"),
        ("ea", "y"),
        ("oo", "v"),
        ("ou", "W"),
        ("ow", "O"),
        ("oy", "U"),
        ("oi", "U"),
        ("ai", "Y"),
        ("ay", "Y"),
        ("au", "o"),
        ("aw", "o"),
        ("ch", "C"),
        ("sh", "H"),
        ("th", "t"),
        ("ck", "K"),
        ("qu", "Kw"),
        ("ng", "n"),
        ("er", "R"),
        ("ir", "R"),
        ("ur", "R"),
        ("ar", "ar"),
        ("or", "or"),
        ("ie", "y"),
    ];
    let mut rest = simple.as_str();
    let mut out = String::new();
    while let Some(c) = rest.chars().next() {
        if let Some(&(key, sound)) = GRAPHEMES.iter().find(|(key, _)| rest.starts_with(key)) {
            out.push_str(sound);
            rest = &rest[key.len()..];
        } else {
            if c.is_ascii_lowercase() {
                const SINGLE: [&str; 26] = [
                    "A", "B", "K", "D", "e", "F", "G", "h", "I", "J", "K", "L", "M", "N", "a", "P",
                    "K", "r", "S", "T", "u", "V", "w", "KS", "y", "z",
                ];
                out.push_str(SINGLE[(c as u8 - b'a') as usize]);
            } else {
                out.push(c);
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

pub const NUMS: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
pub const TENS: [&str; 10] = [
    "zero", "ten", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
// Pronunciations when spelling out an acronym, A to Z.
const LETTERS: [&str; 26] = [
    "Y", "By", "Sy", "Dy", "y", "eF", "Jy", "YC", "i", "JY", "KY", "eL", "eM", "eN", "O", "Py",
    "KXv", "ar", "eS", "Ty", "Xv", "Vy", "DuBuLXv", "eKS", "wi", "zy",
];
fn extension(w: &str) -> Option<&str> {
    Some(match w {
        "js" => "j_s",
        "ts" => "t_s",
        "rs" => "r_s",
        "md" => "m_d",
        "txt" => "text",
        "json" => "jason",
        "csv" => "c_s_v",
        "toml" => "tom_el",
        "yaml" => "yam_el",
        "yml" => "yam_el",
        "css" => "c_s_s",
        "html" => "h_t_m_l",
        "exe" => "e_x_e",
        "sql" => "s_q_l",
        "wav" => "wave",
        "jpg" => "jay_peg",
        "jpeg" => "jay_peg",
        "gif" => "gif",
        "py" => "pie",
        "docx" => "doc_x",
        "png" => "ping",
        "cpp" => "c_plus_plus",
        "pdf" => "p_d_f",
        "mp3" => "m_p_three",
        "xlsx" => "x_l_s_x",
        "xml" => "x_m_l",
        "tsx" => "t_s_x",
        "svg" => "s_v_g",
        "jsx" => "j_s_x",
        "sh" => "s_h",
        "zip" => "zip",
        "go" => "go",
        "rb" => "r_b",
        "mp4" => "m_p_four",
        _ => return None,
    })
}

fn count(t: &str, separate: bool) -> Vec<String> {
    if !separate && t.len() == 2 && !t.starts_with('0') {
        let n: usize = t.parse().unwrap();
        if n < 20 {
            return vec![NUMS[n].into()];
        }
        let mut words = vec![TENS[n / 10].into()];
        if !n.is_multiple_of(10) {
            words.push(NUMS[n % 10].into())
        }
        return words;
    }
    t.bytes()
        .map(|b| NUMS[(b - b'0') as usize].into())
        .collect()
}

/// Split camel case before folding. A joined word may also have two dictionary readings.
pub fn parts(w: &str, joined: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut split = String::new();
    let mut prev = ' ';
    let mut chars = w.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_uppercase()
            && (prev.is_ascii_lowercase()
                || prev.is_ascii_uppercase() && chars.peek().is_some_and(char::is_ascii_lowercase))
        {
            split.push(' ')
        }
        split.push(c);
        prev = c;
    }
    for m in re!(r"[\pL\pN&&[^\d]]+|\d+|[._-]").find_iter(&split) {
        let t = m.as_str();
        let x = lower(t);
        let n = x.chars().count();
        if joined && n >= 6 && !CMU.contains_key(x.as_str()) && x.chars().all(char::is_alphabetic) {
            let cuts =
                x.char_indices()
                    .enumerate()
                    .skip(2)
                    .take(n - 3)
                    .filter_map(|(i, (pos, _))| {
                        let (a, b) = x.split_at(pos);
                        (CMU.contains_key(a) && CMU.contains_key(b)).then(|| {
                            (
                                u8::from(COMMON.contains(a)) + u8::from(COMMON.contains(b)),
                                i.min(n - i),
                                a,
                                b,
                            )
                        })
                    });
            if let Some((_, _, a, b)) = cuts.max() {
                out.extend([a.to_owned(), b.to_owned()]);
                continue;
            }
        }
        out.push(t.into());
    }
    out
}

#[derive(PartialEq)]
pub struct Form {
    pub text: String,
    pub sound: String,
    pub weak: String,
    pub units: Vec<usize>,
}

fn form(words: Vec<String>) -> Form {
    let mut sound = String::new();
    let mut units = Vec::new();
    for w in &words {
        let p = if w.len() == 1 && w.as_bytes()[0].is_ascii_lowercase() {
            LETTERS[(w.as_bytes()[0] - b'a') as usize].into()
        } else {
            phone(w)
        };
        units.push(p.chars().count());
        sound.push_str(&p);
    }
    Form {
        text: words.concat(),
        weak: fold(&sound),
        sound,
        units,
    }
}

fn symbol(t: &str) -> Option<&'static str> {
    Some(match t {
        "_" => "underscore",
        "." => "dot",
        "-" => "dash",
        _ => return None,
    })
}

pub fn heard(w: &str) -> Form {
    let mut words = Vec::new();
    for p in parts(w, false) {
        let x = lower(&p);
        if let Some(s) = symbol(&p) {
            words.push(s.into())
        } else if p.bytes().all(|b| b.is_ascii_digit()) {
            words.extend(count(&p, false))
        } else if upper(&p) && p.chars().count() < 6 && !CMU.contains_key(x.as_str()) {
            words.extend(x.chars().map(String::from))
        } else {
            words.push(x)
        }
    }
    form(words)
}

pub fn forms(w: &str, parts: &[String]) -> Vec<Form> {
    let mut choices = Vec::new();
    if let Some(alias) = ALIASES.get(w) {
        choices.push(lower(alias).split_whitespace().map(String::from).collect())
    }
    for mode in 0..4 {
        let mut words = Vec::new();
        for (i, t) in parts.iter().enumerate() {
            let x = lower(t);
            let n = t.chars().count();
            if let Some(s) = symbol(t) {
                if mode == 2 && t != "." {
                    continue;
                }
                words.push(if t == "-" && mode == 1 { "hyphen" } else { s }.into());
            } else if t.bytes().all(|b| b.is_ascii_digit()) {
                words.extend(count(t, mode == 1))
            } else if i > 0 && parts[i - 1] == "." && n <= 5 {
                if let Some(ext) = extension(&x).filter(|_| mode == 0) {
                    words.extend(ext.split('_').map(String::from))
                } else if matches!(mode, 1 | 2) {
                    words.extend(x.chars().map(String::from))
                } else {
                    words.push(x)
                }
            } else if upper(t) && n <= 6 && mode != 3
                || mode == 1 && n <= 4 && !CMU.contains_key(x.as_str())
            {
                words.extend(x.chars().map(String::from))
            } else {
                words.push(x)
            }
        }
        choices.push(words);
    }
    if w.chars().all(char::is_alphabetic) && parts.len() > 1 {
        choices.push(vec![lower(w)])
    }
    if w.contains('0') {
        for i in 0..2 {
            choices.push(
                choices[i]
                    .iter()
                    .map(|x| if x == "zero" { "oh".into() } else { x.clone() })
                    .collect(),
            )
        }
    }
    let mut out = Vec::new();
    for words in choices {
        if !words.is_empty() {
            let f = form(words);
            if !out.contains(&f) {
                out.push(f)
            }
        }
    }
    out
}
