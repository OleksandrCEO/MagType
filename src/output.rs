//! Puts text into the active window: through the clipboard and a simulated Ctrl+V.

use std::env;
use std::io::Write;
use std::process::{Command, Stdio};

/// The commands that copy their input and that press Ctrl+V.
fn commands() -> (&'static [&'static str], &'static [&'static str]) {
    if env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty()) {
        // 29 = left Ctrl, 47 = V. Without a type wl-copy guesses one, and text like {} becomes JSON nobody can paste
        (&["wl-copy", "--type", "text/plain"], &["ydotool", "key", "29:1", "47:1", "47:0", "29:0"])
    } else {
        (&["xclip", "-selection", "clipboard"], &["xdotool", "key", "ctrl+v"])
    }
}

/// If the keys cannot be pressed, the text is still in the clipboard.
pub fn paste(text: &str) -> Result<(), String> {
    let (copy, press) = commands();
    run(copy, text)?;
    run(press, "").map_err(|e| format!("{e}. Текст лежить у буфері обміну."))
}

fn run(command: &[&str], input: &str) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("не вдалося запустити {}: {e}", command[0]);
    let mut child = Command::new(command[0])
        .args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes()).map_err(failed)?;
    }
    let status = child.wait().map_err(failed)?;
    if status.success() { Ok(()) } else { Err(format!("{}: {status}", command[0])) }
}
