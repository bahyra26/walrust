//! Takes photos with the camera of this PC. It is on only as long as a [`Camera`] exists,
//! and nothing is written anywhere before a photo is asked for.
use crate::model::Picture;
use image::{RgbImage, imageops};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Capture::Frames::{
    MediaFrameReader, MediaFrameReaderStartStatus, MediaFrameSource, MediaFrameSourceKind,
};
use windows::Media::Capture::{
    MediaCapture, MediaCaptureInitializationSettings, MediaCaptureMemoryPreference,
    MediaCaptureSharingMode, StreamingCaptureMode,
};
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Storage::Streams::{Buffer, DataReader};
use windows::core::{Error, Result};

/// Width of what is shown until a photo is taken.
const SHOWN: u32 = 480;
const PAUSE: Duration = Duration::from_millis(70);
/// The same in a call, which sends 15 pictures per second.
const CALL_PAUSE: Duration = Duration::from_millis(30);
/// Held while the camera is on: only one of us can have it, and it needs a moment to turn off.
static TURN: Mutex<()> = Mutex::new(());
/// Cameras need a moment to start.
const PATIENCE: Duration = Duration::from_secs(8);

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
    /// `show` gets one picture after the other, or `None` if there is no camera or Windows
    /// does not let apps use it.
    /// `webcam` is the chosen one, as in the settings.
    pub fn open(webcam: i32, show: impl Fn(Option<Picture>) + Send + 'static) -> Self {
        Self::start(webcam, PAUSE, show)
    }

    /// The same, with small pictures that follow each other quickly.
    pub fn for_call(webcam: i32, show: impl Fn(Option<Picture>) + Send + 'static) -> Self {
        Self::start(webcam, CALL_PAUSE, show)
    }

    fn start(
        webcam: i32,
        pause: Duration,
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
                let ended = watch(&own, webcam, pause, &show);
                drop(turn);
                if ended.is_err() && !own.stop.load(Ordering::Relaxed) {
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

fn watch(
    shared: &Shared,
    webcam: i32,
    pause: Duration,
    show: &impl Fn(Option<Picture>),
) -> Result<()> {
    let settings = MediaCaptureInitializationSettings::new()?;
    // One that is not plugged in now gives way to the one Windows uses.
    if let Some(id) = crate::devices::webcam(webcam) {
        settings.SetVideoDeviceId(&id)?;
    }
    // Without the microphone.
    settings.SetStreamingCaptureMode(StreamingCaptureMode::Video)?;
    settings.SetSharingMode(MediaCaptureSharingMode::ExclusiveControl)?;
    settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu)?;
    let capture = MediaCapture::new()?;
    let ended = capture
        .InitializeWithSettingsAsync(&settings)
        .and_then(|started| started.join())
        .and_then(|()| read(&capture, shared, pause, show));
    capture.Close()?;
    ended
}

fn read(
    capture: &MediaCapture,
    shared: &Shared,
    pause: Duration,
    show: &impl Fn(Option<Picture>),
) -> Result<()> {
    // Some cameras also have one that sees warmth, for signing in.
    let source = capture.FrameSources()?.into_iter().find_map(|pair| {
        let source = pair.Value().ok()?;
        let kind = source.Info().ok()?.SourceKind().ok()?;
        (kind == MediaFrameSourceKind::Color).then_some(source)
    });
    let source = source.ok_or_else(Error::empty)?;
    if pause == CALL_PAUSE {
        // Only slower if the camera refuses.
        let _ = choose_small(&source);
    }
    let format = MediaEncodingSubtypes::Bgra8()?;
    let reader = capture
        .CreateFrameReaderWithSubtypeAsync(&source, &format)?
        .join()?;
    let ended = match reader.StartAsync()?.join()? {
        MediaFrameReaderStartStatus::Success => pictures(&reader, shared, pause, show),
        _ => Err(Error::empty()),
    };
    let _ = reader.StopAsync().and_then(|stopped| stopped.join());
    let _ = reader.Close();
    ended
}

/// Has the camera make pictures that are just large and quick enough for a call.
fn choose_small(source: &MediaFrameSource) -> Result<()> {
    let known = source.SupportedFormats()?.into_iter().filter_map(|format| {
        let size = format.VideoFormat().ok()?;
        let (width, height) = (size.Width().ok()?, size.Height().ok()?);
        let rate = format.FrameRate().ok()?;
        let enough = rate.Numerator().ok()? >= 15 * rate.Denominator().ok()?.max(1);
        (width >= 640 && enough).then_some((width * height, format))
    });
    let smallest = known
        .min_by_key(|(area, _)| *area)
        .ok_or_else(Error::empty)?;
    source.SetFormatAsync(&smallest.1)?.join()
}

fn pictures(
    reader: &MediaFrameReader,
    shared: &Shared,
    pause: Duration,
    show: &impl Fn(Option<Picture>),
) -> Result<()> {
    let mut seen = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) {
        // An error here only means that there is no new one.
        let bitmap = reader
            .TryAcquireLatestFrame()
            .and_then(|f| f.VideoMediaFrame()?.SoftwareBitmap());
        if let Ok(image) = bitmap.and_then(|b| to_image(&b)) {
            seen = Instant::now();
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
        } else if seen.elapsed() > PATIENCE {
            return Err(Error::empty());
        }
        std::thread::sleep(pause);
    }
    Ok(())
}

fn to_image(bitmap: &SoftwareBitmap) -> Result<RgbImage> {
    let bitmap = SoftwareBitmap::Convert(bitmap, BitmapPixelFormat::Bgra8)?;
    let (width, height) = (bitmap.PixelWidth()? as u32, bitmap.PixelHeight()? as u32);
    let buffer = Buffer::Create(width * height * 4)?;
    bitmap.CopyToBuffer(&buffer)?;
    let mut bytes = vec![0; buffer.Length()? as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
    let pixels = bytes.as_chunks::<4>().0.iter();
    let rgb = pixels.flat_map(|p| [p[2], p[1], p[0]]).collect();
    RgbImage::from_raw(width, height, rgb).ok_or_else(Error::empty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Graphics::Imaging::BitmapAlphaMode;

    #[test]
    #[cfg_attr(feature = "pretend-old", ignore = "needs Windows 10")]
    fn colours_keep_their_order() {
        let empty = SoftwareBitmap::CreateWithAlpha(
            BitmapPixelFormat::Bgra8,
            3,
            2,
            BitmapAlphaMode::Premultiplied,
        )
        .unwrap();
        let writer = windows::Storage::Streams::DataWriter::new().unwrap();
        writer.WriteBytes(&[1, 2, 3, 255].repeat(6)).unwrap();
        empty
            .CopyFromBuffer(&writer.DetachBuffer().unwrap())
            .unwrap();
        let image = to_image(&empty).unwrap();
        assert_eq!(image.dimensions(), (3, 2));
        assert!(image.pixels().all(|p| p.0 == [3, 2, 1]));
    }

    /// Turns the camera on for a moment, so it runs only when asked for.
    #[test]
    #[ignore = "needs a camera"]
    fn the_camera_shows_something_and_lets_go() {
        for _ in 0..2 {
            let (out, shown) = std::sync::mpsc::channel();
            let camera = Camera::open(0, move |p| {
                let _ = out.send(p.map(|p| (p.width, p.height)));
            });
            let first = shown.recv_timeout(Duration::from_secs(15)).unwrap();
            assert_eq!(first.expect("a camera").0, SHOWN);
            assert!(camera.take().unwrap().width() >= SHOWN);
            drop(camera);
            // The sender goes with the thread.
            while shown.recv_timeout(Duration::from_secs(5)).is_ok() {}
        }
    }
}
