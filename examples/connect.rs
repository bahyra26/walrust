//! Checks that the real backend reaches WhatsApp, up to the pairing code, in an empty
//! folder: `cargo run --example connect -- <folder>`. Prints only what kind of update came.
use std::{path::PathBuf, sync::mpsc, time::Duration, time::Instant};
use walrust::backend::{Backend, wa::WaBackend};
use walrust::model::{Command, UiUpdate};

fn main() {
    let folder = PathBuf::from(std::env::args().nth(1).expect("usage: connect <folder>"));
    let (commands, receiver) = tokio::sync::mpsc::unbounded_channel();
    let (out, updates) = mpsc::channel();
    let start = Instant::now();
    let backend = std::thread::spawn(move || {
        let send = move |u| drop(out.send(u));
        Box::new(WaBackend::new(folder)).run(receiver, std::sync::Arc::new(send));
    });
    commands.send(Command::LoadChats).expect("backend runs");
    let mut codes = 0;
    while let Ok(update) = updates.recv_timeout(Duration::from_secs(30)) {
        let what = match update {
            UiUpdate::Connection(c) => format!("connection: {c:?}"),
            UiUpdate::PairingQr(code) => format!("pairing code, {} characters", code.len()),
            UiUpdate::Error(e) => format!("error: {e}"),
            UiUpdate::Chats(c) => format!("{} chats", c.len()),
            _ => "other update".into(),
        };
        println!("{:>5} ms  {what}", start.elapsed().as_millis());
        if what.starts_with("pairing") {
            codes += 1;
            match codes {
                1 => commands.send(Command::NewQr).expect("backend runs"),
                _ => break,
            }
        }
    }
    let stop = Instant::now();
    drop(commands);
    backend.join().expect("backend ends cleanly");
    println!("closed in {} ms", stop.elapsed().as_millis());
    assert_eq!(
        codes, 2,
        "expected a pairing code, and a new one on request"
    );
}
