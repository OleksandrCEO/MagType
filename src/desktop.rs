//! What the desktop does for the settings window: opens files in their usual programs, starts MagType after the login.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, thread};

use crate::config;

/// The system's command that opens a file or a folder in its usual program
const OPENER: &str = if cfg!(windows) {
    "explorer"
} else if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

/// Opens the file; makes an empty one if there is none.
pub fn open_file(path: &Path) -> Result<(), String> {
    if !path.exists() {
        config::write(path, "")?;
    }
    open_path(path)
}

pub fn open_path(path: &Path) -> Result<(), String> {
    let mut child = Command::new(OPENER)
        .arg(path)
        .env_remove("LD_LIBRARY_PATH") // the libraries of the devShell, wrong for the programs of the system
        .spawn()
        .map_err(|e| format!("не вдалося запустити {OPENER}: {e}"))?;
    thread::spawn(move || child.wait()); // or it stays in the process table until this program ends
    Ok(())
}

fn autostart_file() -> Result<PathBuf, String> {
    Ok(config::home()?.join(".config/autostart/magtype.desktop"))
}

pub fn autostarts() -> bool {
    autostart_file().is_ok_and(|file| file.exists())
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let file = autostart_file()?;
    if !on {
        return fs::remove_file(&file).map_err(|e| format!("не вдалося видалити {}: {e}", file.display()));
    }
    // By name where possible: the full path changes with every Nix update
    let in_path =
        env::var_os("PATH").is_some_and(|path| env::split_paths(&path).any(|dir| dir.join("magtype").is_file()));
    let program = if in_path { "magtype".to_string() } else { format!("\"{}\"", program()?.display()) };
    config::write(&file, &format!("[Desktop Entry]\nType=Application\nName=MagType\nExec={program}\nTerminal=false\n"))
}

/// The path this program was started by. Not `current_exe`: in the Nix package that is the program without its wrapper,
/// which adds ydotool and the others to PATH.
fn program() -> Result<PathBuf, String> {
    let started_by = env::args_os().next().ok_or("невідомо, де лежить програма")?;
    std::path::absolute(started_by).map_err(|e| e.to_string())
}
