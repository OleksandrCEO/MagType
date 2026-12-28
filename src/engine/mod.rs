//! Speech engines behind one trait.

mod tinyasr;
mod whisper;

use std::path::{Path, PathBuf};

use crate::models::{self, TINYASR};
use crate::{config, replacements, vocabulary};

pub trait Engine: Send {
    /// `chunks`: 16 kHz mono in [-1, 1], as they are recorded. An engine may work on them as they come (TinyASR) or wait
    /// for the whole recording (Whisper). `lang`: an ISO code, None to detect it; `vocabulary`: terms to prefer.
    fn transcribe(
        &mut self,
        chunks: &mut dyn Iterator<Item = Vec<f32>>,
        lang: Option<&str>,
        vocabulary: &[String],
    ) -> Result<String, String>;
}

/// `model`: an id from the catalog (models.rs) or a path to any GGUF file. `gpu`: false keeps Whisper on the CPU.
pub fn load(model: &str, gpu: bool) -> Result<Box<dyn Engine>, String> {
    if model == TINYASR {
        return Ok(Box::new(tinyasr::TinyAsr::load()?));
    }
    let path = match models::find(model) {
        Some(known) => known.path().ok_or_else(|| format!("{} is not downloaded", known.name))?,
        None => PathBuf::from(model),
    };
    let no_timestamps = models::by_path(&path).is_some_and(|file| file.no_timestamps);
    Ok(Box::new(whisper::Whisper::load(&path, gpu, no_timestamps)?))
}

/// The text of the sound as the user wants it: with the vocabulary and the replacements in `folder`.
pub fn recognize(
    engine: &mut dyn Engine,
    chunks: &mut dyn Iterator<Item = Vec<f32>>,
    lang: Option<&str>,
    folder: &Path,
) -> Result<String, String> {
    let vocabulary = vocabulary::terms(&config::read(&folder.join(vocabulary::FILE))?);
    let text = engine.transcribe(chunks, lang, &vocabulary)?;
    Ok(replacements::apply(&text, &folder.join(replacements::FILE)))
}
