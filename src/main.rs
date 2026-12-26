#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::PathBuf, thread, time::Duration};
use walrust::backend::{Backend, demo::DemoBackend, wa::WaBackend};
use walrust::{single, ui_bridge};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `--demo` uses made-up chats and no network.
    let demo = std::env::args().any(|a| a == "--demo");
    let hidden = std::env::args().any(|a| a == walrust::autostart::HIDDEN);
    if !demo && single::show_running() {
        return Ok(());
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
    let backend = app.run(hidden)?;
    for _ in 0..120 {
        if backend.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
