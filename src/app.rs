//! The daemon: the tray icon, the hotkey, and a dictation from the first word to the pasted text.
//!
//! The main thread belongs to the interface and owns `App`. Loading a model and recognizing speech run in threads of
//! their own and come back through `later`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use slint::ComponentHandle;

use crate::audio::{self, SAMPLE_RATE, Sound};
use crate::config::{self, DETECT, LANGUAGES};
use crate::engine::{self, Engine};
use crate::ipc::{self, Daemon};
use crate::window::{self, Settings, SettingsWindow, Tray, TrayState};
use crate::{output, replacements, vocabulary};

/// A dictation keeps the engine it began with, whatever gets loaded meanwhile
type SharedEngine = Arc<Mutex<Box<dyn Engine>>>;

struct App {
    window: SettingsWindow,
    tray: Tray,
    settings: Rc<RefCell<Settings>>,
    folder: PathBuf,
    engine: Option<SharedEngine>,
    /// Records as long as it is here
    recording: Option<cpal::Stream>,
    /// Dictations whose text is not pasted yet, the one being recorded included
    dictations: usize,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs the action in the main thread, after what runs there now.
fn later(action: impl FnOnce(&mut App) + Send + 'static) {
    // Fails only when the program is ending
    let _ = slint::invoke_from_event_loop(|| APP.with_borrow_mut(|app| app.as_mut().map(action).unwrap_or_default()));
}

/// Runs until the user quits from the tray.
pub fn run(daemon: Daemon, show_window: bool) -> Result<(), String> {
    let failed = |e: slint::PlatformError| e.to_string();
    let folder = config::dir()?;
    let tray = Tray::new().map_err(failed)?;
    let (window, settings) =
        window::open(&folder, Some(&tray), |model, gpu| later(move |app| app.load(model, gpu))).map_err(failed)?;
    slint::set_xdg_app_id("magtype").map_err(failed)?; // the name of the .desktop file, which has the icon

    tray.on_settings(|| later(|app| app.show_window()));
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });
    let app = App { window, tray, settings, folder, engine: None, recording: None, dictations: 0 };
    APP.set(Some(app));
    later(move |app| {
        let config = app.settings.borrow().config.clone();
        app.load(config.model, config.gpu);
        if show_window {
            app.show_window();
        }
    });
    daemon.listen(|command| match command {
        ipc::TOGGLE => later(App::toggle),
        ipc::SETTINGS => later(|app| app.show_window()),
        other => eprintln!("[!] Socket: unknown command {other:?}"),
    });
    slint::run_event_loop_until_quit().map_err(failed)
}

impl App {
    fn show_window(&mut self) {
        self.window.window().set_minimized(false);
        if let Err(e) = self.window.show() {
            eprintln!("[!] {e}");
        }
    }

    fn show_state(&self) {
        let loading = self.settings.borrow().loading.is_some();
        self.tray.set_state(match () {
            () if self.recording.is_some() => TrayState::Listening,
            () if loading || self.dictations > 0 => TrayState::Transcribing,
            () => TrayState::Idle,
        });
    }

    fn show_error(&self, error: &str) {
        eprintln!("[!] {error}");
        self.window.set_error(error.into());
        self.tray.set_error(error.into());
    }

    /// Loads the model in the background. The current one keeps working until then, or if loading fails.
    fn load(&mut self, model: String, gpu: bool) {
        self.settings.borrow_mut().set_loading(&self.window, Some(model.clone()));
        self.show_state();
        thread::spawn(move || {
            let start = Instant::now();
            let engine = engine::load(&model, gpu).and_then(warm_up);
            eprintln!("[time] {model}: loaded in {:.1} s", start.elapsed().as_secs_f32());
            later(move |app| app.loaded(model, gpu, engine));
        });
    }

    fn loaded(&mut self, model: String, gpu: bool, engine: Result<Box<dyn Engine>, String>) {
        let result = engine.and_then(|engine| {
            self.engine = Some(Arc::new(Mutex::new(engine)));
            let mut settings = self.settings.borrow_mut();
            settings.loaded = true;
            settings.change(&self.window, |config| (config.model, config.gpu) = (model, gpu))
        });
        self.settings.borrow_mut().set_loading(&self.window, None);
        self.show_state();
        if let Err(e) = result {
            self.show_error(&e);
        }
    }

    /// The hotkey: starts a recording or ends it.
    fn toggle(&mut self) {
        if self.recording.take().is_none()
            && let Err(e) = self.start()
        {
            self.show_error(&e);
        }
        self.show_state();
    }

    fn start(&mut self) -> Result<(), String> {
        let engine = self.engine.clone().ok_or("Модель ще не завантажено.")?;
        let (stream, sound) = audio::record()?;
        self.recording = Some(stream);
        self.dictations += 1;
        self.tray.set_error("".into());
        let language = self.settings.borrow().config.language.clone();
        let folder = self.folder.clone();
        thread::spawn(move || {
            let result = dictate(&engine, sound, &language, &folder);
            later(move |app| {
                app.dictations -= 1;
                app.show_state();
                if let Err(e) = result {
                    app.show_error(&e);
                }
            });
        });
        Ok(())
    }
}

/// Runs from the start of a recording until its text is pasted.
fn dictate(engine: &SharedEngine, mut sound: Sound, language: &str, folder: &Path) -> Result<(), String> {
    let vocabulary = vocabulary::terms(&config::read(&folder.join("vocabulary.txt"))?);
    let language = Some(language).filter(|language| *language != DETECT);
    // A dictation begun while the last one is still being recognized waits here; its sound waits in the channel
    let mut engine = engine.lock().unwrap_or_else(PoisonError::into_inner);
    let text = engine.transcribe(&mut sound, language, &vocabulary)?;
    drop(engine);
    if text.is_empty() {
        return Ok(());
    }
    output::paste(&(replacements::apply(&text, &folder.join("replacements.txt")) + " "))
}

/// The first run after a driver update compiles shaders for more than 10 s: not when somebody waits for the text.
fn warm_up(mut engine: Box<dyn Engine>) -> Result<Box<dyn Engine>, String> {
    let noise = (0..SAMPLE_RATE).map(|i| (i * i % 101) as f32 / 1e4).collect();
    engine.transcribe(&mut std::iter::once(noise), Some(LANGUAGES[0]), &[])?;
    Ok(engine)
}
