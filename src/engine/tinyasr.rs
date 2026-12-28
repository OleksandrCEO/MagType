//! TinyASR speech recognition (https://github.com/dkaraush/tinyasr) through its C API. Runs on the CPU.
//!
//! MAGTYPE_TINYASR_DIR points to a directory with libtinyasr, en-ru-uk.tzf and silero_vad.onnx.

use std::env;
use std::ffi::{CStr, CString, c_char, c_int};
use std::path::PathBuf;
use std::ptr::null;
use std::thread::available_parallelism;

use serde_json::Value;

use super::Engine;

const ERR_SIZE: usize = 512;
/// Upstream measured no gain from more
const MAX_THREADS: usize = 4;
/// Fewer passes over unfinished text, which nobody sees here anyway
const LOW_CPU: c_int = 1;

#[repr(C)]
struct Models([u8; 0]);
#[repr(C)]
struct RawSession([u8; 0]);

unsafe extern "C" {
    fn tinyasr_load_file(asr: *const c_char, vad: *const c_char, err: *mut c_char, err_len: usize) -> *mut Models;
    fn tinyasr_free(models: *mut Models);
    fn tinyasr_set_threads(models: *mut Models, threads: u32);
    fn tinyasr_session_new(
        models: *const Models,
        lang: *const c_char,
        clock: Option<extern "C" fn() -> f64>,
        beam: u32,
        low_cpu: c_int,
        err: *mut c_char,
        err_len: usize,
    ) -> *mut RawSession;
    fn tinyasr_session_set_context(
        session: *mut RawSession,
        title: *const c_char,
        description: *const c_char,
        caption: *const c_char,
        score: f32,
    );
    fn tinyasr_session_push(session: *mut RawSession, pcm: *const f32, len: usize) -> *const c_char;
    fn tinyasr_session_finish(session: *mut RawSession) -> *const c_char;
    fn tinyasr_session_free(session: *mut RawSession);
}

/// The model and the voice detector
const FILES: [&str; 2] = ["en-ru-uk.tzf", "silero_vad.onnx"];

fn dir() -> Result<PathBuf, String> {
    let dir = env::var_os("MAGTYPE_TINYASR_DIR").ok_or("MAGTYPE_TINYASR_DIR is not set, see TinyASR in README.md")?;
    Ok(PathBuf::from(dir))
}

/// Whether the files of the model are there.
pub fn available() -> bool {
    dir().is_ok_and(|dir| FILES.iter().all(|name| dir.join(name).is_file()))
}

/// The en-ru-uk model, loaded once.
pub struct TinyAsr(*mut Models);

// SAFETY: the library ties nothing to a thread, and only the owner of this struct uses the models.
unsafe impl Send for TinyAsr {}

impl TinyAsr {
    pub fn load() -> Result<Self, String> {
        let dir = dir()?;
        let path = |name: &str| c_string(dir.join(name).to_str().ok_or("MAGTYPE_TINYASR_DIR is not valid UTF-8")?);
        let (model, vad) = (path(FILES[0])?, path(FILES[1])?);
        // SAFETY: both paths are NUL-terminated and outlive the call; err has err_len bytes.
        let models = checked(|err, err_len| unsafe { tinyasr_load_file(model.as_ptr(), vad.as_ptr(), err, err_len) })?;
        let threads = available_parallelism().map_or(1, |n| n.get()).min(MAX_THREADS);
        // SAFETY: the models are loaded and no session uses them yet.
        unsafe { tinyasr_set_threads(models, threads as u32) };
        Ok(Self(models))
    }
}

impl Engine for TinyAsr {
    fn transcribe(
        &mut self,
        chunks: &mut dyn Iterator<Item = Vec<f32>>,
        lang: Option<&str>,
        vocabulary: &[String],
    ) -> Result<String, String> {
        let lang = lang.ok_or("TinyASR does not detect the language, give it one: uk, ru or en")?;
        let mut session = Session::new(self, lang, &vocabulary.join(", "))?;
        let mut text = String::new();
        for chunk in chunks {
            text += &session.push(&chunk)?;
        }
        text += &session.finish()?;
        Ok(text.trim().to_string())
    }
}

impl Drop for TinyAsr {
    fn drop(&mut self) {
        // SAFETY: loaded in `load`, freed only here; sessions borrow self, so none is left.
        unsafe { tinyasr_free(self.0) };
    }
}

struct Session<'a> {
    raw: *mut RawSession,
    _models: &'a TinyAsr,
}

impl<'a> Session<'a> {
    fn new(models: &'a TinyAsr, lang: &str, vocabulary: &str) -> Result<Self, String> {
        let (lang, vocabulary) = (c_string(lang)?, c_string(vocabulary)?);
        // Zeros here and below: the library's default beam width and context score
        // SAFETY: the models live as long as the session; lang is NUL-terminated; err has err_len bytes.
        let raw = checked(|err, err_len| unsafe {
            tinyasr_session_new(models.0, lang.as_ptr(), None, 0, LOW_CPU, err, err_len)
        })?;
        // SAFETY: the session is live, the vocabulary is NUL-terminated and copied by the call.
        unsafe { tinyasr_session_set_context(raw, null(), vocabulary.as_ptr(), null(), 0.0) };
        Ok(Self { raw, _models: models })
    }

    fn push(&mut self, pcm: &[f32]) -> Result<String, String> {
        // SAFETY: the session is live and pcm has len samples; the result is read before the next call on the session.
        unsafe { committed(tinyasr_session_push(self.raw, pcm.as_ptr(), pcm.len())) }
    }

    fn finish(&mut self) -> Result<String, String> {
        // SAFETY: as in `push`.
        unsafe { committed(tinyasr_session_finish(self.raw)) }
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // SAFETY: created in `new`, freed only here, before the models it borrows.
        unsafe { tinyasr_session_free(self.raw) };
    }
}

fn c_string(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| format!("TinyASR: a NUL character in {text:?}"))
}

/// The handle `create` returns, or the reason it wrote into the buffer.
fn checked<T>(create: impl FnOnce(*mut c_char, usize) -> *mut T) -> Result<*mut T, String> {
    let mut err = [0u8; ERR_SIZE];
    let handle = create(err.as_mut_ptr().cast(), ERR_SIZE);
    if !handle.is_null() {
        return Ok(handle);
    }
    let reason = CStr::from_bytes_until_nul(&err).unwrap_or_default().to_string_lossy();
    Err(format!("TinyASR: {reason}"))
}

/// Final words of a push; the other events describe text that may still change.
///
/// # Safety
/// `events` is null or a NUL-terminated string that stays valid during the call.
unsafe fn committed(events: *const c_char) -> Result<String, String> {
    if events.is_null() {
        return Err("TinyASR: no result".to_string());
    }
    // SAFETY: the caller's promise.
    committed_text(unsafe { CStr::from_ptr(events) }.to_bytes())
}

fn committed_text(events: &[u8]) -> Result<String, String> {
    let bad = || format!("TinyASR: unexpected result {}", String::from_utf8_lossy(events));
    let parsed: Value = serde_json::from_slice(events).map_err(|_| bad())?;
    let mut text = String::new();
    for event in parsed.as_array().ok_or_else(bad)?.iter().filter(|event| event["type"] == "commit") {
        for word in event["words"].as_array().ok_or_else(bad)? {
            if word["join"] != true {
                text.push(' '); // "join": written without a space before it
            }
            text += word["text"].as_str().ok_or_else(bad)?;
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_committed_words_count() {
        let events = r#"[{"type":"partial","open":[{"text":"no"}],"tail":[]},{"type":"commit","words":[
            {"text":"Добрий","start":0.1,"end":0.2},{"text":"день","start":0.2,"end":0.3},{"text":"!","join":true}]}]"#;
        assert_eq!(committed_text(events.as_bytes()).unwrap(), " Добрий день!");
        assert_eq!(committed_text(b"[]").unwrap(), "");
        assert!(committed_text(b"oops").is_err());
        assert!(committed_text(br#"[{"type":"commit"}]"#).is_err());
    }
}
