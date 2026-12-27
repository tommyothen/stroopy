//! A note goes by its first few words until you name it.

const MOST: usize = 6;

/// How people start talking, rather than what they have to say.
const OPENERS: [&str; 14] = [
    "ah", "and", "er", "erm", "hey", "hmm", "like", "oh", "okay", "ok", "right", "so", "uh", "um",
];

/// Words that need another one after them.
const HANGING: [&str; 33] = [
    "a", "about", "an", "and", "are", "as", "at", "because", "before", "but", "by", "for", "from",
    "if", "in", "into", "is", "it's", "my", "of", "on", "or", "our", "so", "that", "the", "then",
    "to", "was", "we", "when", "with", "your",
];

/// Empty if the note is so short that a title would only repeat it.
pub fn from_text(text: &str) -> String {
    if text.split_whitespace().count() <= MOST {
        return String::new();
    }
    let mut words = text
        .split('\n')
        .flat_map(|line| {
            let mut words = line.split_whitespace().peekable();
            std::iter::from_fn(move || Some((words.next()?, words.peek().is_none())))
        })
        .skip_while(|(word, _)| OPENERS.contains(&&plain(word)[..]))
        .peekable();
    if words.peek().is_none() {
        return String::new();
    }
    let mut title: Vec<&str> = Vec::new();
    for (word, ends_line) in words {
        title.push(word);
        let ends = ends_line || word.ends_with(['.', '!', '?', ',', ';', ':', '\u{2026}']);
        // One word says too little, so it takes the next few as well.
        if ends && title.len() > 1 {
            break;
        }
        if title.len() == MOST {
            // Cut mid-sentence, so stop before "and" if enough comes first.
            if let Some(joint) = title.iter().rposition(|word| plain(word) == "and") {
                if joint > 2 {
                    title.truncate(joint);
                }
            }
            while title.len() > 2 && HANGING.contains(&&plain(title[title.len() - 1])[..]) {
                title.pop();
            }
            break;
        }
    }
    let title = title.join(" ");
    let title = title.trim_end_matches(['.', ',', ';', ':', '\u{2026}']);
    let mut letters = title.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn plain(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_stop_somewhere_sensible() {
        for (text, title) in [
            ("Call the dentist.", ""),
            ("Um, so, okay, right, um, uh, er.", ""),
            (
                "Get the early train and walk round the headland.",
                "Get the early train",
            ),
            (
                "Please open captureview.swift and then tell me what is left.",
                "Please open captureview.swift",
            ),
            (
                "Fish and chips for tea on Friday, my treat.",
                "Fish and chips for tea",
            ),
            (
                "Oat milk, pears, kitchen roll, a lemon and bread.",
                "Oat milk",
            ),
            (
                "Um, so, the garden corner is all clay. Dig some compost in.",
                "The garden corner is all clay",
            ),
            (
                "Couldn't sleep. Kept going over what I said to Mark.",
                "Couldn't sleep",
            ),
            (
                "Eggs\nWashing up liquid\nBin bags\nBatteries",
                "Eggs Washing up liquid",
            ),
            (
                "I should ring Sam about the van before it is sold",
                "I should ring Sam",
            ),
            (
                "Is it the blue one? Ask before buying it.",
                "Is it the blue one?",
            ),
            (
                "\u{e9}t\u{e9} prochain, on prend le train de nuit",
                "\u{c9}t\u{e9} prochain",
            ),
        ] {
            assert_eq!(from_text(text), title, "{text}");
        }
    }
}
