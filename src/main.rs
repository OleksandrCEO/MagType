//! MagType: local dictation. Speak, and the text appears in the active window.

mod app;
mod audio;
mod config;
mod engine;
mod ipc;
mod models;
mod output;
mod replacements;
mod vocabulary;
mod window;

use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

const USAGE: &str = "usage: magtype             start: the icon in the tray
       magtype --toggle    start or stop a dictation; give this command a hotkey
       magtype settings    open the settings window
       magtype transcribe FILE [--model tinyasr|turbo-uk|turbo|large|parakeet|FILE.gguf] [--lang CODE]
TinyASR is the default model and needs --lang uk, ru or en; the others detect the language without it";
/// Samples per piece, about what a microphone delivers at once
const CHUNK: usize = 512;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        [] => ipc::claim().and_then(|daemon| app::run(daemon, false)).map(quit),
        ["--toggle"] => ipc::send(ipc::TOGGLE),
        ["settings"] if ipc::send(ipc::SETTINGS).is_ok() => Ok(()),
        ["settings"] => ipc::claim().and_then(|daemon| app::run(daemon, true)).map(quit),
        ["transcribe", file, ref options @ ..] => transcribe(Path::new(file), options).map(|text| println!("{text}")),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Ends the program at once. The Vulkan backend sometimes crashes while the process cleans up after itself, and every
/// file is written by now.
fn quit((): ()) {
    unsafe extern "C" {
        fn _exit(code: i32) -> !;
    }
    // SAFETY: the C function takes any code and does not return.
    unsafe { _exit(0) }
}

/// The text a dictation of this sound would paste.
fn transcribe(file: &Path, options: &[&str]) -> Result<String, String> {
    let (mut model, mut lang) = (models::TINYASR, None);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match *option {
            "--model" => model = options.next().ok_or(USAGE)?,
            "--lang" => lang = Some(*options.next().ok_or(USAGE)?),
            _ => return Err(USAGE.to_string()),
        }
    }
    let config = config::dir()?;
    let vocabulary = vocabulary::terms(&config::read(&config.join("vocabulary.txt"))?);
    let sound = read_sound(file)?;
    let mut engine = engine::load(model, true)?;
    let start = Instant::now();
    let text = engine.transcribe(&mut sound.chunks(CHUNK).map(<[f32]>::to_vec), lang, &vocabulary)?;
    eprintln!("[time] {:.1} s", start.elapsed().as_secs_f32());
    Ok(replacements::apply(&text, &config.join("replacements.txt")))
}

/// Any file ffmpeg can decode, as 16 kHz mono samples in [-1, 1].
fn read_sound(file: &Path) -> Result<Vec<f32>, String> {
    let mut input = OsString::from("file:"); // never a URL or an option, whatever the name looks like
    input.push(file);
    let output = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(input)
        .args(["-vn", "-ac", "1", "-ar", &audio::SAMPLE_RATE.to_string(), "-f", "f32le", "-"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cannot run ffmpeg: {e}"))?;
    if !output.status.success() {
        return Err(format!("ffmpeg could not read {}", file.display()));
    }
    Ok(output.stdout.as_chunks().0.iter().map(|&sample| f32::from_le_bytes(sample)).collect())
}
