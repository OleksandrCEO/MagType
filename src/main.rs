//! MagType: local dictation. So far only `magtype transcribe`, stage 1 of docs/RUST_PORT.md.

mod engine;
mod replacements;

use std::env;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

const USAGE: &str = "usage: magtype transcribe FILE [--model tinyasr|MODEL.gguf] [--lang CODE] [--no-timestamps]
TinyASR is the default model and needs --lang uk, ru or en; Whisper detects the language without it.
--no-timestamps: for Whisper models trained without timestamps and prompts; skips the vocabulary";
const SAMPLE_RATE: &str = "16000";
/// Samples per piece, about what a microphone delivers at once
const CHUNK: usize = 512;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["transcribe", file, ref options @ ..] => transcribe(Path::new(file), options),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// The text a dictation of this sound would paste.
fn transcribe(file: &Path, options: &[&str]) -> Result<String, String> {
    let (mut model, mut lang, mut no_timestamps) = (engine::TINYASR, None, false);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match *option {
            "--model" => model = options.next().ok_or(USAGE)?,
            "--lang" => lang = Some(*options.next().ok_or(USAGE)?),
            "--no-timestamps" => no_timestamps = true,
            _ => return Err(USAGE.to_string()),
        }
    }
    let config = config_dir()?;
    let vocabulary = load_vocabulary(&config.join("vocabulary.txt"))?;
    let sound = read_sound(file)?;
    let mut engine = engine::load(model, no_timestamps)?;
    let start = Instant::now();
    let text = engine.transcribe(&mut sound.chunks(CHUNK).map(<[f32]>::to_vec), lang, &vocabulary)?;
    eprintln!("[time] {:.1} s", start.elapsed().as_secs_f32());
    Ok(replacements::apply(&text, &config.join("replacements.txt")))
}

fn config_dir() -> Result<PathBuf, String> {
    let home = env::home_dir().filter(|home| home.is_absolute()).ok_or("no home directory")?;
    Ok(home.join(".config/magtype"))
}

/// The terms, separated by commas or lines. No file: no terms.
fn load_vocabulary(path: &Path) -> Result<Vec<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(terms) => Ok(terms.split([',', '\n']).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Any file ffmpeg can decode, as 16 kHz mono samples in [-1, 1].
fn read_sound(file: &Path) -> Result<Vec<f32>, String> {
    let mut input = OsString::from("file:"); // never a URL or an option, whatever the name looks like
    input.push(file);
    let output = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(input)
        .args(["-vn", "-ac", "1", "-ar", SAMPLE_RATE, "-f", "f32le", "-"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cannot run ffmpeg: {e}"))?;
    if !output.status.success() {
        return Err(format!("ffmpeg could not read {}", file.display()));
    }
    Ok(output.stdout.as_chunks().0.iter().map(|&sample| f32::from_le_bytes(sample)).collect())
}
