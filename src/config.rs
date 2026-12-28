//! What the user sets: ~/.config/magtype with config.toml (the window writes it), vocabulary.txt and replacements.txt
//! (people edit these too, so the window changes single lines and keeps the rest as it is).

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{env, fs};

use serde::{Deserialize, Serialize};

use crate::models;

/// `Config::language` when the model should tell the language itself
pub const DETECT: &str = "auto";
pub const DEFAULT_LANGUAGE: &str = "uk";
/// The values of `Config::language` and their names in the window and the tray
pub const LANGUAGES: [(&str, &str); 4] =
    [(DETECT, "Авто"), (DEFAULT_LANGUAGE, "Українська"), ("ru", "Російська"), ("en", "Англійська")];
const THEMES: [&str; 3] = ["system", "light", "dark"];

/// Of the files of the user, as text editors on Windows begin them
const BOM: char = '\u{feff}';

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// An id from the catalog, see models.rs
    pub model: String,
    pub language: String,
    pub gpu: bool,
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { model: models::TINYASR.into(), language: DEFAULT_LANGUAGE.into(), gpu: true, theme: THEMES[0].into() }
    }
}

impl Config {
    /// The saved settings; values this version does not know become the defaults. A file that is not TOML is copied
    /// aside, because the next change in the window writes a new one.
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut config: Self = toml::from_str(&read(path)?).map_err(|e| {
            let copy = path.with_extension("toml.bad");
            let kept =
                if fs::copy(path, &copy).is_ok() { format!(" Копія: {}.", copy.display()) } else { String::new() };
            format!("Помилка в {}, діють стандартні налаштування.{kept} {}", path.display(), e.message())
        })?;
        let default = Self::default();
        if models::find(&config.model).is_none() {
            config.model = default.model;
        }
        if !LANGUAGES.iter().any(|(id, _)| *id == config.language) {
            config.language = default.language;
        }
        if !THEMES.contains(&config.theme.as_str()) {
            config.theme = default.theme;
        }
        config.fit_language();
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        write(path, &toml::to_string(self).map_err(|e| e.to_string())?)
    }

    /// TinyASR has to be told the language.
    pub fn fit_language(&mut self) {
        if self.model == models::TINYASR && self.language == DETECT {
            self.language = DEFAULT_LANGUAGE.into();
        }
    }
}

pub fn dir() -> Result<PathBuf, String> {
    Ok(home()?.join(".config/magtype"))
}

pub fn home() -> Result<PathBuf, String> {
    env::home_dir().filter(|home| home.is_absolute()).ok_or_else(|| "no home directory".to_string())
}

/// The file as text, without the byte order mark. No file: empty.
pub fn read(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.strip_prefix(BOM).map(str::to_string).unwrap_or(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("не вдалося прочитати {}: {e}", path.display())),
    }
}

/// Replaces the file in one step, so that a crash leaves either the old text or the new one. A symlink stays a symlink.
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    let replace = || {
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
        let new = path.with_extension("new");
        fs::write(&new, text)?;
        if let Ok(old) = fs::metadata(&path) {
            fs::set_permissions(&new, old.permissions())?;
        }
        fs::rename(&new, &path)
    };
    replace().map_err(|e: std::io::Error| format!("не вдалося записати {}: {e}", path.display()))
}

/// Whether the line says something: not empty, not a comment.
pub fn is_entry(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && !line.starts_with('#')
}

/// Puts the line before the first entry, after the comments that open the file.
pub fn insert(text: &str, line: &str) -> String {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut before = 0;
    for old in text.split_inclusive('\n') {
        if is_entry(old) {
            return format!("{}{line}{end}{}", &text[..before], &text[before..]);
        }
        before += old.len();
    }
    let gap = if text.is_empty() || text.ends_with('\n') { "" } else { end };
    format!("{text}{gap}{line}{end}")
}

/// Changes the first line that reads exactly `old`; None removes it. No such line: None.
pub fn replace(text: &str, old: &str, new: Option<&str>) -> Option<String> {
    let mut before = 0;
    for line in text.split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        let (start, end) = (before, before + line.len());
        if content == old {
            let new = new.map(|new| format!("{new}{}", &line[content.len()..])).unwrap_or_default();
            return Some(format!("{}{new}{}", &text[..start], &text[end..]));
        }
        before = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_lines_go_after_the_opening_comments() {
        assert_eq!(insert("# About\n\nold\n# more\nlast", "new"), "# About\n\nnew\nold\n# more\nlast");
        assert_eq!(insert("# About", "new"), "# About\nnew\n");
        assert_eq!(insert("", "new"), "new\n");
        assert_eq!(insert("old\r\n", "new"), "new\r\nold\r\n");
    }

    #[test]
    fn only_the_line_changes() {
        let text = "# About\r\none\r\ntwo\r\n\r\n# end";
        assert_eq!(replace(text, "one", Some("1")).unwrap(), "# About\r\n1\r\ntwo\r\n\r\n# end");
        assert_eq!(replace(text, "two", None).unwrap(), "# About\r\none\r\n\r\n# end");
        assert_eq!(replace(text, "three", None), None);
    }

    #[test]
    fn unknown_settings_become_defaults() {
        let dir = env::temp_dir().join(format!("magtype-config-{}", std::process::id()));
        let path = dir.join("config.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());

        let config = Config { model: "turbo".into(), language: DETECT.into(), gpu: false, theme: "dark".into() };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);

        write(&path, "model = 'gone'\nlanguage = 'auto'\ntheme = 'pink'\nold = 1").unwrap();
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        write(&path, "model = ").unwrap();
        assert!(Config::load(&path).is_err());
        assert_eq!(fs::read_to_string(dir.join("config.toml.bad")).unwrap(), "model = ");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_stays_linked() {
        let dir = env::temp_dir().join(format!("magtype-link-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, link) = (dir.join("file.txt"), dir.join("link.txt"));
        fs::write(&file, "\u{feff}old").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(read(&link).unwrap(), "old");
        write(&link, "new").unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        fs::remove_dir_all(&dir).unwrap();
    }
}
