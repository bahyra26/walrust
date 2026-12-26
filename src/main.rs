#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::PathBuf, thread, time::Duration};
use walrust::backend::{Backend, demo::DemoBackend, wa::WaBackend};
use walrust::{media, single, ui_bridge, update};

/// Started by the version before, which is just closing.
const UPDATED: &str = "--updated";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `--demo` uses made-up chats and no network.
    let demo = std::env::args().any(|a| a == "--demo");
    let hidden = std::env::args().any(|a| a == walrust::autostart::HIDDEN);
    let updated = std::env::args().any(|a| a == UPDATED);
    if !demo && !updated && single::show_running() {
        return Ok(());
    }
    if !demo {
        update::tidy();
        // Left behind if the last run did not end by itself.
        media::forget_pasted();
    }
    let backend: Box<dyn Backend> = if demo {
        Box::new(DemoBackend::new(700)?)
    } else {
        let data = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
        Box::new(WaBackend::new(PathBuf::from(data).join("Walrust")))
    };
    let app = ui_bridge::start(backend, true)?;
    if !demo {
        single::listen(app.shower());
    }
    let restart = app.restart();
    let backend = app.run(hidden)?;
    for _ in 0..120 {
        if backend.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if restart.get() {
        // An update is in the place of this program by now.
        std::process::Command::new(std::env::current_exe()?)
            .arg(UPDATED)
            .spawn()?;
    }
    Ok(())
}
