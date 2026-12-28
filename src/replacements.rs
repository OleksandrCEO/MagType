//! Fixes words that speech models keep mishearing: replacements.txt, one rule per line,
//!
//!     what to write: what the model writes instead, another variant
//!
//! Variants match whole words in any letter case. Empty lines and lines starting with # are skipped.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::Path;

use regex::{Captures, RegexBuilder};

/// Applies the rules in the file. A missing or unreadable file leaves the text as it is.
pub fn apply(text: &str, path: &Path) -> String {
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(e) => {
            if e.kind() != ErrorKind::NotFound {
                eprintln!("[!] Could not read {}: {e}", path.display());
            }
            return text.to_string();
        }
    };
    replace(text, &parse(source.trim_start_matches('\u{feff}'))) // Windows editors put a BOM first
}

/// Maps every variant (lower case, single spaces) to its replacement.
fn parse(source: &str) -> HashMap<String, String> {
    let mut replacements = HashMap::new();
    for (number, line) in source.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (replacement, variants) = line.split_once(':').unwrap_or((line, ""));
        let replacement = replacement.trim();
        let keys: Vec<String> = variants.split(',').map(normalize).filter(|key| !key.is_empty()).collect();
        if keys.is_empty() || replacement.is_empty() {
            let number = number + 1;
            eprintln!("[!] replacements.txt, line {number} skipped, expected 'text: variant, variant': {line}");
            continue;
        }
        replacements.extend(keys.into_iter().map(|key| (key, replacement.to_string())));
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
