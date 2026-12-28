//! Whisper and Parakeet through transcribe.cpp: a GGUF model on the GPU (Vulkan, Metal), or on the CPU when there is none.

use std::path::Path;

use transcribe_cpp::{Backend, Error, Model, ModelOptions, RunOptions, Session, TimestampKind};

use super::Engine;

pub struct Whisper {
    session: Session,
    no_timestamps: bool,
}

impl Whisper {
    /// `no_timestamps`: see models.rs
    pub fn load(path: &Path, gpu: bool, no_timestamps: bool) -> Result<Self, String> {
        transcribe_cpp::disable_logging(); // failures come back as errors, the rest is ggml's chatter
        let failed = |e: Error| format!("cannot load {}: {e}", path.display());
        let backend = if gpu { Backend::Auto } else { Backend::CpuAccel };
        let model = Model::load_with(path, &ModelOptions { backend, ..Default::default() }).map_err(failed)?;
        let device = model.device().map_err(failed)?;
        eprintln!("[whisper] {} on {} ({})", path.display(), model.backend(), device.description);
        Ok(Self { session: model.session().map_err(failed)?, no_timestamps })
    }
}

impl Engine for Whisper {
    fn transcribe(
        &mut self,
        chunks: &mut dyn Iterator<Item = Vec<f32>>,
        lang: Option<&str>,
        vocabulary: &[String],
    ) -> Result<String, String> {
        let recording: Vec<f32> = chunks.flatten().collect();
        if recording.is_empty() {
            return Ok(String::new());
        }
        let options = RunOptions {
            language: lang.map(str::to_string),
            timestamps: if self.no_timestamps { TimestampKind::None } else { TimestampKind::Segment },
            vocabulary: if self.no_timestamps { Vec::new() } else { vocabulary.to_vec() },
            ..Default::default()
        };
        match self.session.run(&recording, &options) {
            Ok(transcript) => Ok(transcript.text.trim().to_string()),
            // Cut short because it began repeating itself or ran out of room: what came before that is still good
            Err(e) => match e.partial() {
                Some(partial) => {
                    eprintln!("[!] Whisper: {e}");
                    Ok(partial.text.trim().to_string())
                }
                None => Err(format!("Whisper: {e}")),
            },
        }
    }
}
