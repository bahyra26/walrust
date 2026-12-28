//! Starting Walrust again brings the running one to the front.
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

/// The runtime folder belongs to this user alone.
fn socket() -> Option<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| crate::tool::base("XDG_CACHE_HOME", ".cache"))?;
    // The tests leave a running Walrust alone.
    let test = if cfg!(test) { "-test" } else { "" };
    Some(folder.join(format!("walrust{test}.sock")))
}

/// Returns whether Walrust was already running, and has been asked to show itself.
pub fn show_running() -> bool {
    let running = socket().and_then(|s| UnixStream::connect(s).ok());
    running.is_some_and(|mut s| s.write_all(b"show").is_ok())
}

/// Calls `show` whenever Walrust is started again.
pub fn listen(show: impl Fn() + Send + 'static) {
    let Some(path) = socket() else { return };
    // Somebody listens already: leave their socket where it is.
    if UnixStream::connect(&path).is_ok() {
        return;
    }
    // What is left of a run that did not end by itself.
    let _ = std::fs::remove_file(&path);
    let Ok(server) = UnixListener::bind(&path) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("single".into())
        .stack_size(256 << 10)
        .spawn(move || {
            for mut client in server.incoming().flatten() {
                let mut word = [0; 4];
                if client.read_exact(&mut word).is_ok() && &word == b"show" {
                    show();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn a_second_start_reaches_the_first_every_time() {
        let (tx, rx) = mpsc::channel();
        listen(move || tx.send(()).unwrap());
        for _ in 0..3 {
            assert!(show_running());
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
    }
}
