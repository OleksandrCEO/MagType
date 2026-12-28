//! vocabulary.txt: words the models should prefer, separated by commas or lines. Lines starting with # are comments.

use crate::config::{insert, is_entry, replace};

pub const FILE: &str = "vocabulary.txt";

/// Every term once, in the order of the file: the first ones matter most to Whisper.
pub fn terms(text: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for term in text.lines().filter(|line| is_entry(line)).flat_map(split) {
        if !terms.iter().any(|known| known == term) {
            terms.push(term.to_string());
        }
    }
    terms
}

/// Adds the terms typed at once, "one" or "one, two", on a line of their own. None if there is nothing new.
pub fn add(text: &str, typed: &str) -> Option<String> {
    let known = terms(text);
    let typed = typed.replace(['\r', '\n'], ",");
    // A line that begins with # would be a comment
    let mut new: Vec<&str> = split(&typed).map(|term| term.trim_start_matches('#').trim_start()).collect();
    new.retain(|term| !term.is_empty() && !known.iter().any(|known| known == term));
    (!new.is_empty()).then(|| insert(text, &new.join(", ")))
}

/// Removes the term everywhere; a line left empty goes too.
pub fn remove(text: &str, term: &str) -> String {
    let mut result = text.to_string();
    for line in text.lines().filter(|line| is_entry(line) && split(line).any(|known| known == term)) {
        let kept: Vec<&str> = line.split(',').filter(|part| part.trim() != term).collect();
        let kept = kept.join(",");
        let kept = Some(kept.trim_start()).filter(|kept| split(kept).next().is_some());
        result = replace(&result, line, kept).unwrap_or(result);
    }
    result
}

fn split(line: &str) -> impl Iterator<Item = &str> {
    line.split(',').map(str::trim).filter(|term| !term.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# Names\nMAGWER, MagWer\n\nLinux, KDE , Linux\n# end";

    #[test]
    fn terms_come_once_and_without_comments() {
        assert_eq!(terms(FILE), ["MAGWER", "MagWer", "Linux", "KDE"]);
        assert!(terms("").is_empty());
    }

    #[test]
    fn adding_keeps_the_file() {
        assert_eq!(add(FILE, " Nix , KDE,Rust").unwrap(), FILE.replace("MAGWER,", "Nix, Rust\nMAGWER,"));
        assert_eq!(add(FILE, "KDE, , "), None);
        assert_eq!(add("", "#one\ntwo").unwrap(), "one, two\n");
    }

    #[test]
    fn removing_keeps_the_rest() {
        assert_eq!(remove(FILE, "Linux"), "# Names\nMAGWER, MagWer\n\nKDE \n# end");
        assert_eq!(remove(FILE, "MAGWER"), "# Names\nMagWer\n\nLinux, KDE , Linux\n# end");
        assert_eq!(remove("one\r\ntwo\r\n", "one"), "two\r\n");
        assert_eq!(remove(FILE, "Names"), FILE);
    }
}
