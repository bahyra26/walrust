//! Takes photos with the camera of this PC, through ffmpeg and Video4Linux. It is on only
//! as long as a [`Camera`] exists, and nothing is written anywhere before a photo is asked
//! for.
use crate::model::Picture;
use image::{RgbImage, imageops};
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Width of what is shown until a photo is taken.
const SHOWN: u32 = 480;
/// Pictures per second.
const PACE: u32 = 14;
/// The same in a call, which sends 15.
const CALL_PACE: u32 = 30;
/// Cameras need a moment to start.
const PATIENCE: Duration = Duration::from_secs(8);
/// Held while the camera is on: only one of us can have it, and it needs a moment to turn off.
static TURN: Mutex<()> = Mutex::new(());

#[path = "screen.rs"]
mod screen;

/// In place of a webcam: what is on the screen.
pub const SCREEN: i32 = i32::MIN;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<RgbImage>>,
}

/// Off again once dropped.
pub struct Camera(Arc<Shared>);

impl Camera {
    /// `show` gets one picture after the other, or `None` if there is no camera or this
    /// user may not use it.
    /// `webcam` is the chosen one, as in the settings.
    pub fn open(webcam: i32, show: impl Fn(Option<Picture>) + Send + 'static) -> Self {
        Self::start(webcam, PACE, "1280x720", show)
    }

    /// The same, with small pictures that follow each other quickly.
    pub fn for_call(webcam: i32, show: impl Fn(Option<Picture>) + Send + 'static) -> Self {
        Self::start(webcam, CALL_PACE, "640x480", show)
    }

    fn start(
        webcam: i32,
        pace: u32,
        size: &'static str,
        show: impl Fn(Option<Picture>) + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let own = shared.clone();
        let started = std::thread::Builder::new()
            .name("camera".into())
            .spawn(move || {
                if webcam == SCREEN {
                    if !screen::watch(&own, &show) && !own.stop.load(Ordering::Relaxed) {
                        show(None);
                    }
                    return;
                }
                let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
                if own.stop.load(Ordering::Relaxed) {
                    return;
                }
                // Some cameras come with devices that give no pictures, so each is tried.
                // One that was turned off meanwhile does not try the next device.
                // The chosen one comes first; the others if it gives nothing.
                let chosen = crate::devices::webcam(webcam);
                let mut found = devices();
                found.sort_by_key(|d| Some(d) != chosen.as_ref());
                let worked = found.iter().any(|d| {
                    !own.stop.load(Ordering::Relaxed) && watch(&own, d, pace, size, &show)
                });
                drop(turn);
                if !worked && !own.stop.load(Ordering::Relaxed) {
                    show(None);
                }
            });
        // Without a thread nothing is ever shown; the page can still be closed.
        drop(started);
        Self(shared)
    }

    /// What the camera sees now, in full size.
    pub fn take(&self) -> Option<RgbImage> {
        let latest = self.0.latest.lock();
        latest.unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

fn devices() -> Vec<PathBuf> {
    let numbered = (0..10).map(|i| PathBuf::from(format!("/dev/video{i}")));
    numbered.filter(|d| d.exists()).collect()
}

/// Shows what this device sees until asked to stop. Returns whether it gave any picture.
fn watch(
    shared: &Shared,
    device: &PathBuf,
    pace: u32,
    size: &str,
    show: &impl Fn(Option<Picture>),
) -> bool {
    let mut command = crate::tool::ffmpeg();
    command.args(["-f", "video4linux2", "-video_size", size, "-i"]);
    command.arg(device);
    command.args(["-vf", &format!("fps={pace}")]);
    command.args(["-f", "image2pipe", "-vcodec", "ppm", "-flush_packets", "1"]);
    command.arg("pipe:1");
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let Some(out) = child.stdout.take() else {
        crate::tool::end(child);
        return false;
    };
    // Read elsewhere, so that a camera that hangs can still be turned off.
    let (send, pictures) = sync_channel(1);
    let reading = std::thread::Builder::new()
        .name("camera pictures".into())
        .spawn(move || {
            let mut out = BufReader::new(out);
            while let Some(image) = crate::tool::ppm(&mut out) {
                // One that nobody waits for is dropped.
                if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = send.try_send(image) {
                    break;
                }
            }
        });
    drop(reading);
    let (mut seen, mut worked) = (Instant::now(), false);
    while !shared.stop.load(Ordering::Relaxed) {
        match pictures.recv_timeout(Duration::from_millis(100)) {
            Ok(image) => {
                (seen, worked) = (Instant::now(), true);
                let height = SHOWN * image.height() / image.width().max(1);
                let small = imageops::thumbnail(&image, SHOWN, height.max(1));
                let latest = shared.latest.lock();
                *latest.unwrap_or_else(PoisonError::into_inner) = Some(image);
                show(Some(Picture {
                    row: 0,
                    width: small.width(),
                    height: small.height(),
                    rgb: small.into_raw(),
                    preview: false,
                    full: false,
                }));
            }
            Err(RecvTimeoutError::Timeout) if seen.elapsed() <= PATIENCE => {}
            Err(_) => {
                worked = false;
                break;
            }
        }
    }
    crate::tool::end(child);
    worked
}
