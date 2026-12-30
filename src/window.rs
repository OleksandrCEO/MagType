//! The settings window (ui/window.slint): shows the files in ~/.config/magtype and the models, and changes them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};

use slint::{ComponentHandle, Model as _, SharedString, VecModel};

use crate::config::{self, Config, DETECT, LANGUAGES};
use crate::desktop::{self, open_file, open_path};
use crate::models::{self, MODELS, Model, Progress, TINYASR};
use crate::replacements::{self, Rule};
use crate::vocabulary;

slint::include_modules!();

const CHANGED_ELSEWHERE: &str = "Файл змінили в іншій програмі, показано його новий вміст.";

type Download = (Arc<Progress>, JoinHandle<Result<(), String>>);

pub struct Settings {
    folder: PathBuf,
    pub config: Config,
    /// The model being loaded into memory. The one in `config` keeps working meanwhile
    pub loading: Option<String>,
    /// Whether the model in `config` is in memory
    pub loaded: bool,
    /// Loads a model, on the GPU or not; the settings change once that has worked
    load: Box<dyn Fn(String, bool)>,
    downloads: HashMap<&'static str, Download>,
    /// The line of replacements.txt behind each row of the window; None: not written yet
    rule_lines: Vec<Option<String>>,
    disk_models: Rc<VecModel<ModelRow>>,
    remote_models: Rc<VecModel<ModelRow>>,
    words: Rc<VecModel<SharedString>>,
    /// A word and what is typed over it, not saved yet
    typed: Option<(SharedString, SharedString)>,
    rules: Rc<VecModel<RuleRow>>,
    tray: Option<slint::Weak<Tray>>,
    tray_languages: Rc<VecModel<TrayChoice>>,
    tray_models: Rc<VecModel<TrayChoice>>,
}

/// Makes the window, not shown yet, and connects it and the tray to the settings in the folder.
pub fn open(
    folder: &Path,
    tray: Option<&Tray>,
    load: impl Fn(String, bool) + 'static,
) -> Result<(SettingsWindow, Rc<RefCell<Settings>>), slint::PlatformError> {
    let window = SettingsWindow::new()?;
    let (config, error) = match Config::load(&folder.join("config.toml")) {
        Ok(config) => (config, String::new()),
        Err(e) => (Config::default(), e),
    };
    let mut settings = Settings {
        folder: folder.to_path_buf(),
        config,
        loading: None,
        loaded: false,
        load: Box::new(load),
        downloads: HashMap::new(),
        rule_lines: Vec::new(),
        disk_models: Rc::default(),
        remote_models: Rc::default(),
        words: Rc::default(),
        typed: None,
        rules: Rc::default(),
        tray: tray.map(Tray::as_weak),
        tray_languages: Rc::default(),
        tray_models: Rc::default(),
    };
    if let Some(tray) = tray {
        tray.set_languages(settings.tray_languages.clone().into());
        tray.set_models(settings.tray_models.clone().into());
        let weak = window.as_weak();
        tray.on_set_language(move |language| weak.unwrap().invoke_set_language(language));
        let weak = window.as_weak();
        tray.on_use_model(move |model| weak.unwrap().invoke_use_model(model));
    }
    window.set_disk_models(settings.disk_models.clone().into());
    window.set_remote_models(settings.remote_models.clone().into());
    window.set_words(settings.words.clone().into());
    window.set_rules(settings.rules.clone().into());
    window.set_models_dir(shown(models::download_folder()));
    window.set_words_path(shown(&settings.words_file()));
    window.set_rules_path(shown(&settings.rules_file()));
    window.set_autostart(desktop::autostarts());
    let languages = LANGUAGES.map(|(id, name)| Choice { id: id.into(), label: name.into() });
    window.set_languages(Rc::new(VecModel::from(languages.to_vec())).into());
    window.global::<Theme>().set_mode(settings.config.theme.as_str().into());
    settings.show_config(&window);
    window.set_error(settings.reload().err().unwrap_or(error).into());

    let settings = Rc::new(RefCell::new(settings));
    macro_rules! on {
        ($callback:ident, |$settings:pat_param, $window:pat_param| $action:expr) => {{
            let run = handler(&window, &settings, move |$settings, $window, ()| $action);
            window.$callback(move || run(()));
        }};
        ($callback:ident, |$settings:pat_param, $window:pat_param, $arg:ident: $type:ty| $action:expr) => {
            window.$callback(handler(&window, &settings, move |$settings, $window, $arg: $type| $action))
        };
    }
    on!(on_use_model, |settings, _, id: SharedString| settings.switch(id.into(), settings.config.gpu));
    on!(on_get_model, |settings, window, id: SharedString| settings.get_model(window, &id));
    on!(on_pause_model, |settings, window, id: SharedString| settings.pause_model(window, &id));
    on!(on_drop_model, |settings, window, id: SharedString| settings.drop_model(window, &id));
    on!(on_open_models_dir, |_, _| open_path(models::download_folder()));
    on!(on_set_language, |settings, window, language: SharedString| settings
        .change(window, |c| c.language = language.into()));
    on!(on_set_gpu, |settings, window, gpu: bool| {
        if settings.config.model == TINYASR {
            return settings.change(window, |config| config.gpu = gpu); // it never uses the card
        }
        settings.switch(settings.config.model.clone(), gpu)
    });
    on!(on_set_theme, |settings, window, theme: SharedString| settings
        .change(window, |config| config.theme = theme.into()));
    on!(on_set_autostart, |_, window, on: bool| {
        desktop::set_autostart(on)?;
        window.set_autostart(on);
        Ok(())
    });
    on!(on_drop_word, |settings, _, word: SharedString| {
        settings.typed.take_if(|(old, _)| *old == word);
        settings.edit_words(|text| vocabulary::change(text, &word, ""))
    });
    on!(on_open_words, |settings, _| open_file(&settings.words_file()));
    on!(on_add_rule, |settings, _| {
        settings.rules.insert(0, RuleRow::default());
        settings.rule_lines.insert(0, None);
        Ok(())
    });
    on!(on_rule_edited, |settings, _, index: i32| settings.save_rule(index as usize));
    on!(on_drop_rule, |settings, _, index: i32| settings.drop_rule(index as usize));
    on!(on_open_rules, |settings, _| open_file(&settings.rules_file()));
    on!(on_reload, |settings, window| {
        settings.show_models(window);
        settings.reload()
    });

    let shared = settings.clone();
    window.on_word_edited(move |word, typed| shared.borrow_mut().typed = Some((word, typed)));
    let (weak, shared) = (window.as_weak(), settings.clone());
    window.on_add_words(move |typed| {
        let result = shared.borrow_mut().edit_words(|text| vocabulary::add(text, &typed));
        let done = result.is_ok();
        weak.unwrap().set_error(result.err().unwrap_or_default().into());
        done
    });
    // Not through `handler`: a tick without news must not hide an error
    let weak = window.as_weak();
    let shared = settings.clone();
    window.on_check_downloads(move || {
        let window = weak.unwrap();
        if let Err(e) = shared.borrow_mut().check_downloads(&window) {
            window.set_error(e.into());
        }
    });
    Ok((window, settings))
}

/// Runs the action when the window calls, and shows what went wrong.
fn handler<Arg: 'static>(
    window: &SettingsWindow,
    settings: &Rc<RefCell<Settings>>,
    action: impl Fn(&mut Settings, &SettingsWindow, Arg) -> Result<(), String> + 'static,
) -> impl Fn(Arg) + 'static {
    let (window, settings) = (window.as_weak(), settings.clone());
    move |arg| {
        let window = window.unwrap();
        let mut settings = settings.borrow_mut();
        let result = action(&mut settings, &window, arg);
        settings.show_tray(&window); // a click in its menu has flipped a mark
        window.set_error(result.err().unwrap_or_default().into());
    }
}

impl Settings {
    fn words_file(&self) -> PathBuf {
        self.folder.join(vocabulary::FILE)
    }

    fn rules_file(&self) -> PathBuf {
        self.folder.join(replacements::FILE)
    }

    /// Asks for another model. The one in use stays until the new one is in memory.
    fn switch(&mut self, model: String, gpu: bool) -> Result<(), String> {
        if self.loading.is_some() {
            return Err("Зачекайте, поки ввімкнеться попередня модель.".into());
        }
        if !self.loaded || (&model, gpu) != (&self.config.model, self.config.gpu) {
            (self.load)(model, gpu);
        }
        Ok(())
    }

    pub fn set_loading(&mut self, window: &SettingsWindow, model: Option<String>) {
        self.loading = model;
        self.show_config(window);
    }

    /// Changes the settings; they hold until the program ends even if they cannot be saved.
    pub fn change(&mut self, window: &SettingsWindow, change: impl FnOnce(&mut Config)) -> Result<(), String> {
        change(&mut self.config);
        self.config.fit_language();
        self.show_config(window);
        self.config.save(&self.folder.join("config.toml"))
    }

    fn show_config(&self, window: &SettingsWindow) {
        window.set_language(self.config.language.as_str().into());
        window.set_detects_language(self.config.model != TINYASR);
        window.set_gpu(self.config.gpu);
        self.show_models(window);
    }

    fn show_models(&self, window: &SettingsWindow) {
        let rows: Vec<ModelRow> = MODELS.iter().filter_map(|model| self.model_row(model)).collect();
        let (disk, remote) = rows
            .into_iter()
            .partition(|row| matches!(row.state, ModelState::Active | ModelState::Starting | ModelState::Ready));
        sync(&self.disk_models, disk);
        sync(&self.remote_models, remote);
        window.set_downloading(!self.downloads.is_empty());

        let model = models::find(&self.config.model);
        let starting = self.loading.as_deref().and_then(models::find);
        window.set_status(self.status().into());
        window.set_status_model(starting.or(model).map_or("", |model| model.name).into());
        window.set_words_ignored(model.is_some_and(Model::no_timestamps));
        self.show_tray(window);
    }

    fn status(&self) -> &'static str {
        match () {
            () if self.loading.is_some() => "Вмикається…",
            () if self.loaded => "Готова до диктування",
            () => "Модель не ввімкнено",
        }
    }

    fn show_tray(&self, window: &SettingsWindow) {
        let Some(tray) = self.tray.as_ref().and_then(slint::Weak::upgrade) else { return };
        tray.set_status(slint::format!("{}: {}", window.get_status_model(), self.status()));
        let languages = LANGUAGES.map(|(id, name)| TrayChoice {
            id: id.into(),
            name: name.into(),
            checked: id == self.config.language,
            enabled: id != DETECT || window.get_detects_language(),
        });
        sync(&self.tray_languages, languages.into());
        let models = self.disk_models.iter().map(|model| TrayChoice {
            id: model.id,
            name: model.name,
            checked: model.state == ModelState::Active,
            enabled: self.loading.is_none(),
        });
        sync(&self.tray_models, models.collect());
    }

    /// None: the model is neither here nor on the Hub.
    fn model_row(&self, model: &Model) -> Option<ModelRow> {
        let on_hub = model.file.as_ref().is_some_and(|file| file.hub.is_some());
        let running = self.downloads.get(model.id);
        let part = model.part().map(|(_, bytes)| bytes);
        let state = match () {
            () if model.ready() && self.loading.as_deref() == Some(model.id) => ModelState::Starting,
            () if model.ready() && self.loaded && model.id == self.config.model => ModelState::Active,
            () if model.ready() => ModelState::Ready,
            () if !on_hub => return None,
            () if running.is_some() => ModelState::Loading,
            () if part.is_some() => ModelState::Stopped,
            () => ModelState::Available,
        };
        let received = running.map_or(part, |(progress, _)| Some(progress.received.load(Ordering::Relaxed)));
        let received = received.unwrap_or(0);
        let stopped = if state == ModelState::Stopped { "Зупинено: " } else { "" };
        Some(ModelRow {
            id: model.id.into(),
            name: model.name.into(),
            about: model.about.into(),
            size: size(model.bytes).into(),
            state,
            part: received as f32 / model.bytes as f32,
            progress: format!("{stopped}{} з {}", size(received), size(model.bytes)).into(),
            // A file without a link could not be downloaded again
            removable: on_hub && matches!(state, ModelState::Ready | ModelState::Loading | ModelState::Stopped),
        })
    }

    fn get_model(&mut self, window: &SettingsWindow, id: &str) -> Result<(), String> {
        let model = models::find(id).ok_or("невідома модель")?;
        if !self.downloads.contains_key(model.id) {
            let progress = Arc::new(Progress::default());
            progress.received.store(model.part().map_or(0, |(_, bytes)| bytes), Ordering::Relaxed);
            let shared = progress.clone();
            self.downloads.insert(model.id, (progress, thread::spawn(move || model.download(&shared))));
        }
        self.show_models(window);
        Ok(())
    }

    fn pause_model(&mut self, window: &SettingsWindow, id: &str) -> Result<(), String> {
        if let Some((progress, _)) = self.downloads.remove(id) {
            progress.cancelled.store(true, Ordering::Relaxed); // the thread ends by itself, writing nothing more
        }
        self.show_models(window);
        Ok(())
    }

    fn drop_model(&mut self, window: &SettingsWindow, id: &str) -> Result<(), String> {
        self.pause_model(window, id)?;
        let result = models::find(id).map_or(Ok(()), Model::delete);
        self.show_models(window);
        result
    }

    /// Shows how far the downloads are and puts the finished ones away.
    fn check_downloads(&mut self, window: &SettingsWindow) -> Result<(), String> {
        let mut result = Ok(());
        for (id, (_, thread)) in self.downloads.extract_if(|_, (_, thread)| thread.is_finished()) {
            let name = models::find(id).map_or(id, |model| model.name);
            let outcome = thread.join().unwrap_or_else(|_| Err("завантаження впало".into()));
            result = result.and(outcome.map_err(|e| format!("{name}: {e}")));
        }
        self.show_models(window);
        result
    }

    /// Saves the word being typed and shows the text files again if they are not what the window knows.
    fn reload(&mut self) -> Result<(), String> {
        let saved = self.save_word();
        let words = vocabulary::terms(&config::read(&self.words_file())?);
        sync(&self.words, words.into_iter().map(SharedString::from).collect());

        let lines = replacements::lines(&config::read(&self.rules_file())?);
        if !self.rule_lines.iter().flatten().eq(&lines) {
            let row = |line: &String| {
                let Rule { to, from } = Rule::parse(line);
                RuleRow { to: to.into(), from: from.into(), invalid: false }
            };
            self.rules.set_vec(lines.iter().map(row).collect::<Vec<_>>());
            self.rule_lines = lines.into_iter().map(Some).collect();
        }
        saved
    }

    fn save_word(&mut self) -> Result<(), String> {
        let Some((word, typed)) = self.typed.take() else { return Ok(()) };
        let path = self.words_file();
        let text = config::read(&path)?;
        let changed = vocabulary::change(&text, &word, &typed).ok_or(CHANGED_ELSEWHERE)?;
        if changed == text { Ok(()) } else { config::write(&path, &changed) }
    }

    /// `edit` returns the new text of vocabulary.txt, None to leave it.
    fn edit_words(&mut self, edit: impl FnOnce(&str) -> Option<String>) -> Result<(), String> {
        self.save_word()?;
        let path = self.words_file();
        if let Some(text) = edit(&config::read(&path)?) {
            config::write(&path, &text)?;
        }
        self.reload()
    }

    /// Writes the row to its line. A rule is saved while it is typed: there is no button to forget.
    fn save_rule(&mut self, index: usize) -> Result<(), String> {
        let Some(mut row) = self.rules.row_data(index) else { return Ok(()) };
        let rule = Rule { to: row.to.to_string(), from: row.from.to_string() };
        let line = rule.line();
        let invalid = line.is_none() && !rule.is_empty();
        if row.invalid != invalid {
            row.invalid = invalid;
            self.rules.set_row_data(index, row);
        }
        if invalid {
            return Err("«Писати» не може містити двокрапку чи починатися з #, тому заміну не збережено.".into());
        }
        self.write_rule(index, line.filter(|_| !rule.is_empty()))
    }

    fn drop_rule(&mut self, index: usize) -> Result<(), String> {
        if index < self.rule_lines.len() {
            self.write_rule(index, None)?;
            self.rule_lines.remove(index);
            self.rules.remove(index);
        }
        Ok(())
    }

    /// Changes, adds or (None) removes the line of a row.
    fn write_rule(&mut self, index: usize, new: Option<String>) -> Result<(), String> {
        let path = self.rules_file();
        let text = config::read(&path)?;
        let changed = match (&self.rule_lines[index], &new) {
            (None, None) => return Ok(()),
            (None, Some(new)) => config::insert(&text, new),
            (Some(old), new) => match config::replace(&text, old, new.as_deref()) {
                Some(changed) => changed,
                None => {
                    self.reload()?;
                    return Err(CHANGED_ELSEWHERE.into());
                }
            },
        };
        config::write(&path, &changed)?;
        self.rule_lines[index] = new;
        Ok(())
    }
}

/// Changes only the rows that differ, so that the others keep the focus and the pointer.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        return model.set_vec(rows);
    }
    for (index, row) in rows.into_iter().enumerate() {
        if model.row_data(index).as_ref() != Some(&row) {
            model.set_row_data(index, row);
        }
    }
}

fn size(bytes: u64) -> String {
    let mb = (bytes as f64 / 1e6).round();
    if mb < 1000.0 { format!("{mb} МБ") } else { format!("{:.2} ГБ", mb / 1000.0).replace('.', ",") }
}

/// The path with ~ for the home directory.
fn shown(path: &Path) -> SharedString {
    let home = config::home().ok();
    let short = home.and_then(|home| Some(format!("~/{}", path.strip_prefix(home).ok()?.display())));
    short.unwrap_or_else(|| path.display().to_string()).into()
}

#[cfg(test)]
mod tests {
    use std::{env, fs};

    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Clipboard, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};

    use super::*;

    #[derive(Default)]
    struct Headless(RefCell<String>);

    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
        fn set_clipboard_text(&self, text: &str, _: Clipboard) {
            self.0.replace(text.into());
        }
        fn clipboard_text(&self, _: Clipboard) -> Option<String> {
            Some(self.0.borrow().clone())
        }
    }

    fn rules(window: &SettingsWindow) -> Vec<(String, String)> {
        window.get_rules().iter().map(|rule| (rule.to.into(), rule.from.into())).collect()
    }

    /// One test: Slint takes one platform per process, and only on one thread.
    #[test]
    fn the_window_changes_the_files() {
        slint::platform::set_platform(Box::new(Headless::default())).unwrap();
        let folder = env::temp_dir().join(format!("magtype-window-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (words, replacements) = (folder.join("vocabulary.txt"), folder.join("replacements.txt"));
        fs::write(&words, "# names\nKDE, Nix\n").unwrap();
        fs::write(&replacements, "# rules\nClaude: клод\n\n# more\nYouTube:ютуб\n").unwrap();
        let loads = Rc::new(RefCell::new(Vec::new()));
        let asked = loads.clone();
        let (window, settings) = open(&folder, None, move |model, gpu| asked.borrow_mut().push((model, gpu))).unwrap();
        let config = || Config::load(&folder.join("config.toml")).unwrap();

        assert!(window.invoke_add_words("Rust".into()));
        window.invoke_drop_word("KDE".into());
        assert_eq!(fs::read_to_string(&words).unwrap(), "# names\nRust\nNix\n");
        assert_eq!(window.get_words().iter().collect::<Vec<_>>(), ["Rust", "Nix"]);

        // A new rule gets its line once something is typed; what is not touched stays as it is
        let edit = |index: usize, to: &str, from: &str| {
            window.get_rules().set_row_data(index, RuleRow { to: to.into(), from: from.into(), invalid: false });
            window.invoke_rule_edited(index as i32);
        };
        window.invoke_add_rule();
        window.invoke_reload();
        edit(0, "Gem", "");
        edit(0, "Gemini", "джеміні");
        edit(1, "Claude", "клод, клоод");
        assert_eq!(
            fs::read_to_string(&replacements).unwrap(),
            "# rules\nGemini: джеміні\nClaude: клод, клоод\n\n# more\nYouTube:ютуб\n"
        );
        edit(0, "Gem:ini", "джеміні");
        assert!(window.get_rules().row_data(0).unwrap().invalid && !window.get_error().is_empty());
        window.invoke_drop_rule(0);
        assert!(window.get_error().is_empty());
        assert_eq!(rules(&window).len(), 2);

        // Changed by another program: the window shows that and overwrites nothing
        fs::write(&replacements, "Rust: раст\n").unwrap();
        edit(0, "Claude", "клауд");
        assert_eq!(rules(&window), [("Rust".to_string(), "раст".to_string())]);
        assert_eq!(fs::read_to_string(&replacements).unwrap(), "Rust: раст\n");

        // The keys of the clipboard work in the Ukrainian layout too, where C, V, X, A give с, м, ч, ф
        let press = |key: SharedString| window.window().dispatch_event(WindowEvent::KeyPressed { text: key });
        let release = |key: SharedString| window.window().dispatch_event(WindowEvent::KeyReleased { text: key });
        let control = |key: &str| {
            press(Key::Control.into());
            press(key.into());
            release(key.into());
            release(Key::Control.into());
        };
        window.set_section(Section::Replacements);
        window.show().unwrap();
        window.window().set_size(slint::PhysicalSize::new(940, 780));
        window.invoke_add_rule();
        window.window().dispatch_event(WindowEvent::PointerMoved { position: Default::default() });
        press("Q".into()); // the new rule has the focus
        assert_eq!(rules(&window)[0].0, "Q");
        for (all, copy, cut, paste) in [("a", "c", "x", "v"), ("ф", "с", "ч", "м"), ("Ф", "С", "Ч", "М")] {
            control(all);
            control(copy);
            control(paste);
            control(paste);
            assert_eq!(rules(&window)[0].0, "QQ", "{paste}");
            control(all);
            control(cut);
            assert_eq!(rules(&window)[0].0, "", "{cut}");
            press("Q".into());
        }
        assert_eq!(fs::read_to_string(&replacements).unwrap(), "Q:\nRust: раст\n");
        window.invoke_drop_rule(0);

        // A word is copied and changed in place, also in the Ukrainian layout; commas make several of it
        window.set_section(Section::Words);
        let settle = || slint::platform::update_timers_and_animations(); // runs the `changed` callbacks
        let click = |x: f32, y: f32| {
            let (position, button) = (slint::LogicalPosition::new(x, y), PointerEventButton::Left);
            window.window().dispatch_event(WindowEvent::PointerMoved { position });
            window.window().dispatch_event(WindowEvent::PointerPressed { position, button });
            window.window().dispatch_event(WindowEvent::PointerReleased { position, button });
            settle();
        };
        let words_shown = || window.get_words().iter().map(String::from).collect::<Vec<_>>();
        settle();
        click(250.0, 176.0); // the first word
        control("ф");
        control("с");
        press(Key::End.into());
        press(",".into());
        control("м");
        press("у".into());
        assert_eq!(words_shown(), ["Rust", "Nix"]);
        press(Key::Return.into());
        settle();
        assert_eq!(words_shown(), ["Rust", "Rustу", "Nix"]);
        assert_eq!(fs::read_to_string(&words).unwrap(), "# names\nRust, Rustу\nNix\n");
        // Another page or button saves it too, the cross of the same word does not
        click(250.0, 176.0);
        press("X".into());
        window.set_section(Section::General);
        settle();
        assert!(words_shown()[0].contains('X'));
        window.invoke_word_edited("Nix".into(), "NixOS".into());
        window.invoke_drop_word("Nix".into());
        assert_eq!(words_shown().len(), 2);

        // Another model: asked for once, in the settings only when it is loaded
        settings.borrow_mut().loaded = true;
        window.invoke_use_model(TINYASR.into());
        window.invoke_use_model("turbo".into());
        settings.borrow_mut().set_loading(&window, Some("turbo".into()));
        window.invoke_use_model("large".into());
        assert!(!window.get_error().is_empty());
        assert_eq!(*loads.borrow(), [("turbo".to_string(), true)]);
        assert_eq!(config().model, TINYASR);
        settings.borrow_mut().set_loading(&window, None);
        settings.borrow_mut().change(&window, |config| config.model = "turbo".into()).unwrap();
        window.invoke_set_language(DETECT.into());
        assert_eq!((config().model.as_str(), config().language.as_str()), ("turbo", DETECT));
        settings.borrow_mut().change(&window, |config| config.model = TINYASR.into()).unwrap();
        assert_eq!(config().language, "uk");
        assert!(!window.get_detects_language());
        window.invoke_set_gpu(false);
        assert!(!config().gpu);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn sizes_read_as_in_the_design() {
        assert_eq!([size(40_461_808), size(886_381_728), size(1_668_741_440)], ["40 МБ", "886 МБ", "1,67 ГБ"]);
    }
}
