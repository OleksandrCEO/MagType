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
    let new = unknown(typed, &terms(text));
    (!new.is_empty()).then(|| insert(text, &new))
}

/// Puts what is typed, "one" or "one, two", in place of the term. Nothing typed, or only terms that are there already,
/// removes it; a line left empty goes too. None if the term is not there.
pub fn change(text: &str, term: &str, typed: &str) -> Option<String> {
    let mut known = terms(text);
    known.remove(known.iter().position(|known| known == term)?);
    let mut new = unknown(typed, &known);
    let mut result = text.to_string();
    for line in text.lines().filter(|line| is_entry(line) && split(line).any(|known| known == term)) {
        let mut parts: Vec<String> = Vec::new();
        for part in line.split(',') {
            if part.trim() != term {
                parts.push(part.to_string());
            } else if !new.is_empty() {
                parts.push(part.replacen(term, &std::mem::take(&mut new), 1)); // the term stands there once
            }
        }
        let kept = parts.join(",");
        let kept = Some(kept.trim_start()).filter(|kept| split(kept).next().is_some());
        result = replace(&result, line, kept).unwrap_or(result);
    }
    Some(result)
}

/// The typed terms that are not known yet, as they go into a line.
fn unknown(typed: &str, known: &[String]) -> String {
    let typed = typed.replace(['\r', '\n'], ",");
    // A line that begins with # would be a comment
    let mut new: Vec<&str> = split(&typed).map(|term| term.trim_start_matches('#').trim_start()).collect();
    new.retain(|term| !term.is_empty() && !known.iter().any(|known| known == term));
    new.join(", ")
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
        assert_eq!(change(FILE, "Linux", "").unwrap(), "# Names\nMAGWER, MagWer\n\nKDE \n# end");
        assert_eq!(change(FILE, "MAGWER", "").unwrap(), "# Names\nMagWer\n\nLinux, KDE , Linux\n# end");
        assert_eq!(change("one\r\ntwo\r\n", "one", "").unwrap(), "two\r\n");
        assert_eq!(change(FILE, "Names", ""), None);
    }

    #[test]
    fn changing_keeps_the_place() {
        assert_eq!(change(FILE, "KDE", "KDE").unwrap(), FILE);
        assert_eq!(change(FILE, "KDE", " Plasma, Плазма,").unwrap(), FILE.replace("KDE", "Plasma, Плазма"));
        assert_eq!(change(FILE, "KDE", "KDE, Linux, КДЕ").unwrap(), FILE.replace("KDE", "KDE, КДЕ"));
        assert_eq!(change(FILE, "Linux", "NixOS").unwrap(), "# Names\nMAGWER, MagWer\n\nNixOS, KDE \n# end");
        assert_eq!(change(FILE, "KDE", "MagWer"), change(FILE, "KDE", ""));
    }
}
