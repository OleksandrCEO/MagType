//! Fixes words that speech models keep mishearing: replacements.txt, one rule per line,
//!
//!     what to write: what the model writes instead, another variant
//!
//! Variants match whole words in any letter case. Empty lines and lines starting with # are skipped.

use std::collections::HashMap;
use std::path::Path;

use regex::{Captures, RegexBuilder};

use crate::config::{self, is_entry};

/// Applies the rules in the file. A missing or unreadable file leaves the text as it is.
pub fn apply(text: &str, path: &Path) -> String {
    match config::read(path) {
        Ok(source) => replace(text, &parse(&source)),
        Err(e) => {
            eprintln!("[!] {e}");
            text.to_string()
        }
    }
}

/// A line of the file, right or wrong, as the window shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    pub to: String,
    pub from: String,
}

impl Rule {
    pub fn parse(line: &str) -> Self {
        let (to, from) = line.split_once(':').unwrap_or((line, ""));
        Self { to: to.trim().into(), from: from.trim().into() }
    }

    /// The line for the file; None if the file cannot say it.
    pub fn line(&self) -> Option<String> {
        let line = format!("{}: {}", self.to.trim(), self.from.trim()).replace(['\r', '\n'], " ");
        let line = line.trim_end();
        (is_entry(line) && Self::parse(line).to == self.to.trim()).then(|| line.to_string())
    }

    pub fn is_empty(&self) -> bool {
        self.to.trim().is_empty() && self.from.trim().is_empty()
    }
}

/// The lines of the file that hold rules.
pub fn lines(source: &str) -> Vec<String> {
    source.lines().filter(|line| is_entry(line)).map(String::from).collect()
}

/// Maps every variant (lower case, single spaces) to its replacement.
fn parse(source: &str) -> HashMap<String, String> {
    let mut replacements = HashMap::new();
    for (number, line) in source.lines().enumerate() {
        if !is_entry(line) {
            continue;
        }
        let Rule { to, from } = Rule::parse(line);
        let keys: Vec<String> = from.split(',').map(normalize).filter(|key| !key.is_empty()).collect();
        if keys.is_empty() || to.is_empty() {
            let number = number + 1;
            eprintln!("[!] replacements.txt, line {number} skipped, expected 'text: variant, variant': {line}");
            continue;
        }
        replacements.extend(keys.into_iter().map(|key| (key, to.clone())));
    }
    replacements
}

fn replace(text: &str, replacements: &HashMap<String, String>) -> String {
    if replacements.is_empty() {
        return text.to_string();
    }
    // Longest first, so that "клод код" wins over "клод". One pass: a replacement is never replaced again.
    let mut keys: Vec<&String> = replacements.keys().collect();
    keys.sort_by_key(|key| std::cmp::Reverse(key.chars().count()));
    let variants: Vec<String> = keys.iter().map(|key| regex::escape(key).replace(' ', r"\s+")).collect();
    // The half boundaries only look outwards, so a variant may itself end in a symbol ("сі++")
    let pattern = format!(r"\b{{start-half}}(?:{})\b{{end-half}}", variants.join("|"));
    match RegexBuilder::new(&pattern).case_insensitive(true).build() {
        Ok(regex) => regex
            .replace_all(text, |found: &Captures| {
                replacements.get(&normalize(&found[0])).cloned().unwrap_or_else(|| found[0].to_string())
            })
            .into_owned(),
        Err(e) => {
            eprintln!("[!] Could not apply replacements.txt: {e}");
            text.to_string()
        }
    }
}

fn normalize(variant: &str) -> String {
    variant.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The same cases as tests/test_replacements.py.
#[cfg(test)]
mod tests {
    use super::*;

    fn check(rules: &str, text: &str, expected: &str) {
        assert_eq!(replace(text, &parse(rules)), expected);
    }

    #[test]
    fn whole_words_in_any_case() {
        let rules = "# comment\n\nClaude Code: клуткод, клод  код\n";
        check(rules, "Клуткод, клод\nКод. Клуткодер!", "Claude Code, Claude Code. Клуткодер!");
    }

    #[test]
    fn longest_variant_wins_and_results_stay() {
        check("Claude: клод\nClaude Code: клод код\nwrong: claude", "клод код і клод", "Claude Code і Claude");
    }

    #[test]
    fn special_characters_are_literal() {
        check(r"\1 $0 C++: сі++, a.b", "сі++ a.b axb", r"\1 $0 C++ \1 $0 C++ axb");
    }

    #[test]
    fn bad_lines_are_skipped() {
        check("no colon\n: empty\nx:\ncat: кіт", "x кіт", "x cat");
    }

    #[test]
    fn rules_become_lines_and_back() {
        let rule = |to: &str, from: &str| Rule { to: to.into(), from: from.into() };
        assert_eq!(lines("# c\n\n b : a, c\r\nx"), [" b : a, c", "x"]);
        assert_eq!(Rule::parse(" b : a, c:d "), rule("b", "a, c:d"));
        assert_eq!(rule(" b", "a,\nc ").line().unwrap(), "b: a, c");
        assert_eq!(rule("b", "").line().unwrap(), "b:");
        assert_eq!(rule("", "a").line().unwrap(), ": a");
        assert_eq!(rule("a:b", "c").line(), None);
        assert_eq!(rule("#b", "c").line(), None);
    }

    #[test]
    fn bad_files_never_lose_the_text() {
        let path = std::env::temp_dir().join(format!("magtype-replacements-{}.txt", std::process::id()));
        std::fs::write(&path, b"\xff\xfe\x00").unwrap();
        assert_eq!(apply("текст", &path), "текст");
        std::fs::write(&path, "\u{feff}cat: кіт").unwrap();
        assert_eq!(apply("кіт", &path), "cat");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(apply("текст", &path), "текст");
    }
}
