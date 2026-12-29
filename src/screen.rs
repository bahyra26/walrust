//! What is on the screen, for showing it in a video call: the main screen, through GDI.
use super::Shared;
use crate::model::Picture;
use image::RgbImage;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Duration;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACKNESS, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HALFTONE, PatBlt, ReleaseDC, SRCCOPY,
    SelectObject, SetStretchBltMode, StretchBlt,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

/// The shape a camera has too, so that nothing is cut off when one takes the other's place.
const SIZE: (i32, i32) = (640, 480);
const PAUSE: Duration = Duration::from_millis(66);

/// Shows the screen until asked to stop. Returns whether it gave any picture.
pub(super) fn watch(shared: &Shared, show: &impl Fn(Option<Picture>)) -> bool {
    while !shared.stop.load(Ordering::Relaxed) {
        let Some(image) = grab() else {
            return false;
        };
        let picture = Picture {
            row: 0,
            width: image.width(),
            height: image.height(),
            rgb: image.as_raw().clone(),
            preview: false,
            full: false,
        };
        let latest = shared.latest.lock();
        *latest.unwrap_or_else(PoisonError::into_inner) = Some(image);
        show(Some(picture));
        std::thread::sleep(PAUSE);
    }
    true
}

/// One picture of the screen, with black bars where its shape differs.
fn grab() -> Option<RgbImage> {
    let (width, height) = SIZE;
    let mut bytes = vec![0u8; (width * height * 4) as usize];
    // SAFETY: what is created here is released below, and `bytes` holds as many pixels as
    // are asked for.
    let lines = unsafe {
        let (across, down) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        if across <= 0 || down <= 0 {
            return None;
        }
        let (w, h) = if across * height > down * width {
            (width, down * width / across)
        } else {
            (across * height / down, height)
        };
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let before = SelectObject(memory, bitmap.into());
        let _ = PatBlt(memory, 0, 0, width, height, BLACKNESS);
        SetStretchBltMode(memory, HALFTONE);
        let _ = StretchBlt(
            memory,
            (width - w) / 2,
            (height - h) / 2,
            w,
            h,
            Some(screen),
            0,
            0,
            across,
            down,
            SRCCOPY,
        );
        SelectObject(memory, before);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the top line comes first.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(bytes.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        lines
    };
    let pixels = bytes.as_chunks::<4>().0.iter();
    let rgb = pixels.flat_map(|p| [p[2], p[1], p[0]]).collect();
    (lines == height).then(|| RgbImage::from_raw(width as u32, height as u32, rgb))?
}
