//! How much work and memory a full call takes: 31 people send, some of them are looked at.
//! `cargo run --release --example crowd -- [looked at] [seconds] [window]`
use image::{Rgb, RgbImage};
use std::time::{Duration, Instant};
use walrust::backend::demo::DemoBackend;
use walrust::faces::{Faces, screen};
use walrust::h264::{Encoder, PACE, RATE};
use walrust::model::{Call, Caller, Presence, Stage, UiUpdate};
use whatsapp_rust::Jid;
use whatsapp_rust::async_channel::Sender;
use whatsapp_rust::voip::VideoFrame;

const SIZE: (u32, u32) = (640, 480);

/// Two seconds of something that moves, coded as a phone does.
fn film() -> Vec<Vec<u8>> {
    let mut encoder = Encoder::new(SIZE, RATE).expect("H.264");
    let one = |i: u32| {
        let picture = RgbImage::from_fn(SIZE.0, SIZE.1, |x, y| {
            let (left, down) = (x.abs_diff(100 + i * 12), y.abs_diff(240));
            match left * left + down * down < 9000 {
                true => Rgb([230, 180, 150]),
                false => Rgb([(x / 4) as u8, (y / 3) as u8, 90]),
            }
        });
        let picture = pixels::nv12_of_rgb(&picture, SIZE);
        let units = encoder.encode(&picture, i == 0).expect("coded");
        units.concat()
    };
    (0..PACE * 2).map(one).filter(|u| !u.is_empty()).collect()
}

/// Everybody sends for so long; returns how many pictures came, and how many parts were lost.
fn send(film: &[Vec<u8>], sink: &Sender<VideoFrame>, faces: &Faces, seconds: u32) -> (usize, u32) {
    let people: Vec<Jid> = (0..31).map(|i| id(i).parse().unwrap()).collect();
    let began = Instant::now();
    let (mut shown, mut late) = (0, 0);
    for n in 0..seconds * PACE {
        let at = n as usize % film.len();
        for person in &people {
            let frame = VideoFrame::builder().data(film[at].clone()).orientation(0);
            let frame = frame.keyframe(at == 0).timestamp(n * 6000).generation(0);
            if sink.try_send(frame.sender(person.clone()).build()).is_err() {
                late += 1;
            }
        }
        shown += faces.crowd.take().len();
        let next = began + Duration::from_secs(1) * (n + 1) / PACE;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    (shown, late)
}

fn id(i: usize) -> String {
    format!("{i}@lid")
}

/// The same in the window, which looks at those on its page.
fn in_window(film: Vec<Vec<u8>>, seconds: u32) {
    let app = walrust::ui_bridge::start(Box::new(DemoBackend::new(700).unwrap()), false).unwrap();
    let tell = app.tell_for_test();
    let person = |i| Caller {
        id: id(i),
        person: id(i),
        name: format!("Orang {i}"),
        presence: Presence::Here,
        sees: true,
        volume: 100,
        ..Caller::default()
    };
    let call = Call {
        chat: "demo-0".into(),
        name: "Keluarga".into(),
        stage: Stage::Active,
        group: true,
        video: true,
        people: (0..31).map(person).collect(),
        ..Call::default()
    };
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        let faces = Faces::default();
        tell(UiUpdate::Faces(faces.clone()));
        tell(UiUpdate::Call(Some(call)));
        let tell = std::sync::Arc::new(tell);
        let seen = tell.clone();
        let sink = screen(&faces, move || seen(UiUpdate::Seen), || {});
        // The window takes the pictures itself.
        let (_, late) = send(&film, &sink, &Faces::default(), seconds);
        println!("{late} parts too late");
        drop(sink);
        tell(UiUpdate::Call(None));
        println!("over");
        std::thread::sleep(Duration::from_secs(8));
        std::process::exit(0);
    });
    app.run(false).unwrap();
}

fn main() {
    let number = |at, usual| {
        std::env::args()
            .nth(at)
            .map_or(usual, |s| s.parse().unwrap())
    };
    let (looked, seconds): (usize, u32) = (number(1, 9) as usize, number(2, 20));
    // Not here: the window needs this thread as it was.
    let film = std::thread::spawn(film).join().unwrap();
    if std::env::args().nth(3).is_some() {
        return in_window(film, seconds);
    }
    let bytes: usize = film.iter().map(Vec::len).sum();
    println!(
        "{looked} looked at, {} kB for two seconds each",
        bytes / 1000
    );
    let who: Vec<String> = (0..looked).map(id).collect();
    let faces = Faces::default();
    faces.crowd.look_at(&who);
    let sink = screen(&faces, || {}, || {});
    let (shown, late) = send(&film, &sink, &faces, seconds);
    let each = shown as f32 / (looked.max(1) as f32 * seconds as f32);
    println!("{each:.1} pictures a second for each, {late} parts too late");
    // Nobody is looked at any more, so everything is given back.
    faces.crowd.look_at(&[]);
    let frame = VideoFrame::builder().data(film[1].clone()).orientation(0);
    let frame = frame.keyframe(false).timestamp(0).generation(0);
    let _ = sink.send_blocking(frame.sender(id(0).parse().unwrap()).build());
    println!("over");
    std::thread::sleep(Duration::from_secs(4));
}
