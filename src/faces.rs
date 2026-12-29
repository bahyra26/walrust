//! The two pictures of a video call: our camera on its way out, and the other side on its way
//! to the screen. Neither is ever written to a file.
use crate::camera::Camera;
use crate::film::Latest;
use crate::h264::{Decoder, Encoder, PACE};
use crate::model::Picture;
use image::RgbImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use whatsapp_rust::async_channel::{Receiver, Sender, TrySendError, bounded};
use whatsapp_rust::voip::VideoFrame;

/// Longest side of what is sent.
const SIDE: u32 = 640;
/// Coded pictures that wait to be sent; more would only make them late.
const WAITING: usize = 4;
/// The same for those that came in.
const ARRIVING: usize = 60;

/// What the window shows of a call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Faces {
    pub mine: Latest,
    pub theirs: Latest,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// The other side needs a whole picture to go on.
    whole: AtomicBool,
}

type Slot = Arc<Mutex<Option<Camera>>>;

fn held(slot: &Slot) -> MutexGuard<'_, Option<Camera>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Our camera, coded for the call. It turns off once this is dropped.
pub struct Eye {
    shared: Arc<Shared>,
    /// Changes when another one is chosen, while what is sent goes on.
    camera: Slot,
    turn_on: Box<dyn Fn(i32) -> Camera + Send + Sync>,
}

impl Drop for Eye {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        *held(&self.camera) = None;
    }
}

impl Eye {
    /// `tell` is called when `mine` has a new picture, and `failed` if there is no camera or
    /// Windows cannot code its pictures.
    pub fn open(
        webcam: i32,
        mine: Latest,
        tell: impl Fn() + Send + Sync + Clone + 'static,
        failed: impl Fn() + Send + Sync + Clone + 'static,
    ) -> (Self, Receiver<Vec<u8>>) {
        let without = failed.clone();
        let turn_on = move |webcam| {
            let (mine, tell, without) = (mine.clone(), tell.clone(), without.clone());
            Camera::for_call(webcam, move |seen| match seen {
                Some(mut picture) => {
                    if webcam != crate::camera::SCREEN {
                        mirror(&mut picture);
                    }
                    if mine.put(picture) {
                        tell();
                    }
                }
                None => without(),
            })
        };
        let camera: Slot = Arc::new(Mutex::new(Some(turn_on(webcam))));
        let own = camera.clone();
        let see = move || held(&own).as_ref().and_then(Camera::take);
        let (shared, coded) = Self::watch(see, failed);
        let eye = Self {
            shared,
            camera,
            turn_on: Box::new(turn_on),
        };
        (eye, coded)
    }

    /// Another camera from now on.
    pub fn see_with(&self, webcam: i32) {
        let mut camera = held(&self.camera);
        // Off first: it could be the same one.
        *camera = None;
        *camera = Some((self.turn_on)(webcam));
    }

    /// Separate from the camera, so that it can be tested without one.
    fn watch(
        see: impl Fn() -> Option<RgbImage> + Send + 'static,
        failed: impl Fn() + Send + 'static,
    ) -> (Arc<Shared>, Receiver<Vec<u8>>) {
        let shared = Arc::new(Shared::default());
        let (out, coded) = bounded(WAITING);
        let own = shared.clone();
        let started = std::thread::Builder::new()
            .name("eye".into())
            .spawn(move || {
                if send(&own, &see, &out).is_err() && !own.stop.load(Ordering::Relaxed) {
                    failed();
                }
            });
        // Without a thread the other side sees nothing; the call goes on.
        drop(started);
        (shared, coded)
    }

    pub fn whole_picture(&self) {
        self.shared.whole.store(true, Ordering::Relaxed);
    }
}

fn send(
    shared: &Shared,
    see: &impl Fn() -> Option<RgbImage>,
    out: &Sender<Vec<u8>>,
) -> crate::h264::Result<()> {
    let each = Duration::from_secs(1) / PACE;
    let mut next = Instant::now();
    let mut coder: Option<((u32, u32), Encoder)> = None;
    let mut latest = vec![];
    while !shared.stop.load(Ordering::Relaxed) {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        // The call counts pictures as time, so one that is late is not made up for.
        next = (next + each).max(Instant::now());
        if let Some(image) = see() {
            // The size stays what it was: a camera does not change it.
            let size = match &coder {
                Some((size, _)) => *size,
                None => {
                    let size = coded_size(image.dimensions());
                    coder = Some((size, Encoder::new(size)?));
                    size
                }
            };
            latest = pixels::nv12_of_rgb(&smaller(&image, size), size);
        }
        // A camera that is slower than the call shows its last picture again.
        let Some((_, encoder)) = &mut coder else {
            continue;
        };
        let whole = shared.whole.swap(false, Ordering::Relaxed);
        for unit in encoder.encode(&latest, whole)? {
            match out.try_send(unit) {
                Ok(()) => {}
                // Those after it build on this one.
                Err(TrySendError::Full(_)) => shared.whole.store(true, Ordering::Relaxed),
                Err(TrySendError::Closed(_)) => return Ok(()),
            }
        }
    }
    Ok(())
}

/// The same shape with both sides even.
fn coded_size(camera: (u32, u32)) -> (u32, u32) {
    let (width, height) = match camera.0.max(camera.1) > SIDE {
        true => pixels::fitting(camera, (SIDE, SIDE)),
        false => camera,
    };
    ((width & !1).max(2), (height & !1).max(2))
}

fn smaller(image: &RgbImage, size: (u32, u32)) -> Vec<u8> {
    if image.dimensions() == size {
        return image.as_raw().clone();
    }
    let part = pixels::middle(image.dimensions(), size);
    pixels::draw_rgb(image, image.dimensions(), part, size)
}

/// People know themselves from the mirror. Only what they see of themselves is turned.
fn mirror(picture: &mut Picture) {
    let across = picture.width.max(1) as usize * 3;
    for line in picture.rgb.chunks_exact_mut(across) {
        line.as_chunks_mut::<3>().0.reverse();
    }
}

/// Where the call puts what it gets from the other side. `tell` is called when `theirs` has a
/// new picture, and `lost` when one is needed that does not build on others.
pub fn screen(
    theirs: Latest,
    tell: impl Fn() + Send + 'static,
    lost: impl Fn() + Send + 'static,
) -> Sender<VideoFrame> {
    let (coded, arriving) = bounded(ARRIVING);
    let started = std::thread::Builder::new()
        .name("face".into())
        .spawn(move || show(&arriving, &theirs, &tell, &lost));
    // Without a thread there is no picture, but still the sound.
    drop(started);
    coded
}

fn show(arriving: &Receiver<VideoFrame>, theirs: &Latest, tell: &impl Fn(), lost: &impl Fn()) {
    let mut decoder = None;
    while let Ok(frame) = arriving.recv_blocking() {
        if decoder.is_none() {
            if !frame.keyframe {
                lost();
                continue;
            }
            decoder = Decoder::new().ok();
        }
        let Some(known) = &mut decoder else { return };
        // Clockwise; the call counts the other way.
        let turns = (4 - frame.orientation % 4) % 4;
        // Late ones are only needed for those after them.
        match known.decode(&frame.data, turns, arriving.is_empty()) {
            Ok(Some(((width, height), rgb))) => {
                let new = theirs.put(Picture {
                    row: 0,
                    width,
                    height,
                    rgb,
                    preview: false,
                    full: true,
                });
                if new {
                    tell();
                }
            }
            Ok(None) => {}
            Err(_) => {
                decoder = None;
                lost();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_camera_sees_arrives_on_the_other_side() {
        assert_eq!(coded_size((1280, 720)), (640, 360));
        assert_eq!(coded_size((321, 241)), (320, 240));
        assert_eq!(coded_size((1, 9000)), (2, 640));
        if Encoder::new((64, 64)).is_err() {
            return eprintln!("no H.264 here");
        }
        let (eye, coded) = Eye::watch(
            || Some(RgbImage::from_pixel(320, 240, image::Rgb([200, 40, 60]))),
            || panic!("it works"),
        );
        let theirs = Latest::default();
        let (told, tells) = std::sync::mpsc::channel();
        let (asked, asks) = std::sync::mpsc::channel();
        let sink = screen(
            theirs.clone(),
            move || told.send(()).unwrap_or_default(),
            move || asked.send(()).unwrap_or_default(),
        );
        let frame = |data, keyframe| {
            let frame = VideoFrame::builder().data(data).orientation(3);
            frame.keyframe(keyframe).timestamp(0).generation(0).build()
        };
        let first = coded.recv_blocking().unwrap();
        // In the middle of a video there is nothing to begin with.
        sink.send_blocking(frame(first.clone(), false)).unwrap();
        asks.recv_timeout(Duration::from_secs(5)).unwrap();
        sink.send_blocking(frame(first, true)).unwrap();
        tells.recv_timeout(Duration::from_secs(5)).unwrap();
        let seen = theirs.take().unwrap();
        assert_eq!((seen.width, seen.height), (240, 320));
        assert!(seen.rgb[0].abs_diff(200) < 8 && seen.rgb[1].abs_diff(40) < 8);
        // One is asked for in the middle, and comes.
        while coded.try_recv().is_ok() {}
        eye.whole.store(true, Ordering::Relaxed);
        let whole = |unit: &Vec<u8>| {
            unit.windows(4)
                .any(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 5)
        };
        assert!((0..15).any(|_| whole(&coded.recv_blocking().unwrap())));
        // Nothing more once it is to stop.
        eye.stop.store(true, Ordering::Relaxed);
        while coded.recv_blocking().is_ok() {}
    }

    #[test]
    fn a_mirror_turns_left_and_right() {
        let mut picture = Picture {
            row: 0,
            width: 2,
            height: 1,
            rgb: vec![1, 2, 3, 4, 5, 6],
            preview: false,
            full: true,
        };
        mirror(&mut picture);
        assert_eq!(picture.rgb, [4, 5, 6, 1, 2, 3]);
    }
}
