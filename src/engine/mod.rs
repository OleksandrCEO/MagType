//! Speech engines behind one trait.

mod tinyasr;
mod whisper;

use std::path::Path;

pub trait Engine {
    /// `chunks`: 16 kHz mono in [-1, 1], as they are recorded. An engine may work on them as they come (TinyASR) or wait
    /// for the whole recording (Whisper). `lang`: an ISO code, None to detect it; `vocabulary`: terms to prefer.
    fn transcribe(
        &mut self,
        chunks: &mut dyn Iterator<Item = Vec<f32>>,
        lang: Option<&str>,
        vocabulary: &[String],
    ) -> Result<String, String>;
}

/// Model name that selects TinyASR; anything else is a path to a GGUF file.
pub const TINYASR: &str = "tinyasr";

/// `no_timestamps`: for fine-tunes trained without timestamps and prompts (turbo-uk), which lose text and loop otherwise.
/// They get no vocabulary either.
pub fn load(model: &str, no_timestamps: bool) -> Result<Box<dyn Engine>, String> {
    if model == TINYASR {
        return Ok(Box::new(tinyasr::TinyAsr::load()?));
    }
    Ok(Box::new(whisper::Whisper::load(Path::new(model), no_timestamps)?))
}
