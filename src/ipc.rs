//! One daemon per user, and how `magtype --toggle` reaches it. The Python version uses the same socket and the same
//! word, so a hotkey works with either.

use std::fs::{self, File, TryLockError};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;
use std::{env, thread};

use crate::config;

pub const TOGGLE: &str = "TOGGLE";
pub const SETTINGS: &str = "SETTINGS";

const TIMEOUT: Duration = Duration::from_secs(1);

pub struct Daemon {
    listener: UnixListener,
    /// Held until the process ends, however it ends
    lock: File,
}

/// A folder only this user can enter.
fn folder() -> Result<PathBuf, String> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|folder| folder.is_absolute());
    runtime.map_or_else(|| Ok(config::home()?.join(".cache/magtype/run")), |folder| Ok(folder.join("magtype")))
}

/// Makes this process the daemon. Fails if there is one already.
pub fn claim() -> Result<Daemon, String> {
    claim_in(folder()?)
}

fn claim_in(folder: PathBuf) -> Result<Daemon, String> {
    let failed = |e: std::io::Error| format!("cannot use {}: {e}", folder.display());
    fs::create_dir_all(&folder).map_err(failed)?;
    let lock = File::create(folder.join("daemon.lock")).map_err(failed)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err("MagType is already running".into()),
        Err(TryLockError::Error(e)) => return Err(failed(e)),
    }
    let socket = folder.join("daemon.sock");
    if UnixStream::connect(&socket).is_ok() {
        return Err("another MagType, the Python version, is running".into()); // it does not know the lock
    }
    let _ = fs::remove_file(&socket); // left by a daemon that is gone
    Ok(Daemon { listener: UnixListener::bind(&socket).map_err(failed)?, lock })
}

impl Daemon {
    /// Calls `on_command` with every word that comes, in a thread of its own.
    pub fn listen(self, on_command: impl Fn(&str) + Send + 'static) {
        thread::spawn(move || {
            let _lock = self.lock;
            for client in self.listener.incoming() {
                let mut command = String::new();
                let read = client.and_then(|client| {
                    client.set_read_timeout(Some(TIMEOUT))?;
                    client.take(16).read_to_string(&mut command)
                });
                match read {
                    Ok(_) => on_command(&command),
                    Err(e) => eprintln!("[!] Socket: {e}"),
                }
            }
        });
    }
}

/// Sends the word to the daemon. No daemon: an error.
pub fn send(command: &str) -> Result<(), String> {
    let socket = folder()?.join("daemon.sock");
    UnixStream::connect(&socket)
        .and_then(|mut daemon| daemon.write_all(command.as_bytes()))
        .map_err(|e| format!("MagType is not running ({}: {e})", socket.display()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn there_is_one_daemon_and_it_hears() {
        let folder = env::temp_dir().join(format!("magtype-ipc-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("daemon.sock");
        drop(UnixListener::bind(&socket).unwrap()); // a stale socket does not matter

        let daemon = claim_in(folder.clone()).unwrap();
        assert!(claim_in(folder.clone()).is_err());

        let (sender, heard) = channel();
        daemon.listen(move |command| sender.send(command.to_string()).unwrap());
        UnixStream::connect(&socket).unwrap().write_all(TOGGLE.as_bytes()).unwrap();
        assert_eq!(heard.recv_timeout(TIMEOUT).unwrap(), TOGGLE);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_python_daemon_counts_too() {
        let folder = env::temp_dir().join(format!("magtype-python-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let _python = UnixListener::bind(folder.join("daemon.sock")).unwrap();
        assert!(claim_in(folder.clone()).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
