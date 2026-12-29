//! Checks that the real backend reaches WhatsApp, up to the pairing code, in an empty
//! folder: `cargo run --example connect -- <folder> [seconds]`. Prints only what kind of
//! update came. With `seconds` it asks for nothing and only watches the code for so long:
//! WhatsApp renews the first one after 60 seconds, and each of the others after 20.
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
    let watch = std::env::args().nth(2).map(|s| s.parse().expect("seconds"));
    let watch = watch.map(Duration::from_secs);
    commands.send(Command::LoadChats).expect("backend runs");
    let mut codes = 0;
    let mut came: Vec<Duration> = vec![];
    while let Ok(update) = updates.recv_timeout(Duration::from_secs(70)) {
        let what = match update {
            UiUpdate::Connection(c) => format!("connection: {c:?}"),
            UiUpdate::PairingQr(code) => format!("pairing code, {} characters", code.len()),
            UiUpdate::Error(e) => format!("error: {e}"),
            UiUpdate::Chats(c) => format!("{} chats", c.len()),
            _ => "other update".into(),
        };
        println!("{:>5} ms  {what}", start.elapsed().as_millis());
        if watch.is_some_and(|end| start.elapsed() > end) {
            break;
        }
        if what.starts_with("pairing") {
            codes += 1;
            came.push(start.elapsed());
            if watch.is_some() {
                continue;
            }
            match codes {
                1 => commands.send(Command::NewQr).expect("backend runs"),
                _ => break,
            }
        }
    }
    let stop = Instant::now();
    if watch.is_some() {
        for (i, two) in came.windows(2).enumerate() {
            let (kept, meant) = (two[1] - two[0], if i == 0 { 60. } else { 20. });
            let kept = kept.as_secs_f32();
            assert!(
                (kept - meant).abs() < 3.,
                "code {i} was shown {kept} seconds"
            );
        }
        println!("{codes} codes, each as long as it was meant to be");
        return;
    }
    drop(commands);
    backend.join().expect("backend ends cleanly");
    println!("closed in {} ms", stop.elapsed().as_millis());
    assert_eq!(
        codes, 2,
        "expected a pairing code, and a new one on request"
    );
}
