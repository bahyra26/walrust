//! Shows a screen or one window to the others in a call. Taken with functions that every
//! Windows since 7 has. Nothing is taken before something was chosen, and none of it is kept.
use crate::model::{Picture, Target};
use image::RgbImage;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW, HALFTONE,
    HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx,
    SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, EnumWindows, GW_OWNER, GWL_EXSTYLE,
    GetCursorInfo, GetIconInfo, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, HICON, ICONINFO, IsHungAppWindow, IsIconic, IsWindow,
    IsWindowVisible, PW_RENDERFULLCONTENT, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
    WDA_MONITOR, WDA_NONE, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, Error, Result};

/// Longest side of what is sent: enough to read by, and still quick to code.
pub const SIDE: u32 = 1280;
/// Between two pictures. What is on a screen seldom moves, and the call repeats the last one.
const PAUSE: Duration = Duration::from_millis(125);
/// Longest side of the picture that we see of it ourselves, and of those to choose from.
const SMALL: u32 = 320;
/// More windows than this are not offered.
const MOST: usize = 24;

/// Something that can be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub target: Target,
    /// Of a window; screens have a number.
    pub name: String,
    pub picture: Option<Picture>,
}

/// Whether this PC can show its screen at all.
pub const fn possible() -> bool {
    true
}

/// Everything that can be shown now: screens first, then windows as they lie on each other.
pub fn sources() -> Vec<Source> {
    let mut paper = None;
    let mut look = |target| {
        let picture = picture(target, SMALL, &mut paper).ok()?;
        Some(to_picture(&picture))
    };
    let screens = screens().into_iter().enumerate().map(|(i, screen)| {
        let target = Target::Screen(screen.0 as isize);
        (target, (i + 1).to_string())
    });
    let windows = windows().into_iter().filter(|w| can_be_shown(*w));
    let windows = windows.map(|w| (Target::Window(w.0 as isize), title(w)));
    let all: Vec<_> = screens.chain(windows.take(MOST)).collect();
    let all = all.into_iter().map(|(target, name)| Source {
        picture: look(target),
        target,
        name,
    });
    all.collect()
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<RgbImage>>,
}

/// Pictures of a screen or window for as long as this lives.
pub struct Capture(Arc<Shared>);

/// One at a time: whoever ends shows our windows again, and that must not meet the next one.
static TURN: Mutex<()> = Mutex::new(());

impl Capture {
    /// `show` gets a small copy of each picture, and `None` once there is nothing to show
    /// any more, as when the window was closed.
    pub fn start(target: Target, show: impl Fn(Option<Picture>) + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let own = shared.clone();
        let started = std::thread::Builder::new()
            .name("screen".into())
            .spawn(move || {
                let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
                watch(&own, target, &show);
                hide_our_windows(false);
                drop(turn);
                if !own.stop.load(Ordering::Relaxed) {
                    show(None);
                }
            });
        // Without a thread nothing is ever shown; it can still be ended.
        drop(started);
        Self(shared)
    }

    /// The newest picture, if it was not taken yet.
    pub fn take(&self) -> Option<RgbImage> {
        let latest = self.0.latest.lock();
        latest.unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

fn watch(shared: &Shared, target: Target, show: &impl Fn(Option<Picture>)) {
    let mut paper = None;
    let mut before = Vec::new();
    let mut next = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        next = (next + PAUSE).max(Instant::now());
        if let Target::Window(window) = target {
            // SAFETY: only asks about it; it may be gone.
            let (there, small) = unsafe {
                let window = HWND(window as *mut c_void);
                (IsWindow(Some(window)).as_bool(), IsIconic(window).as_bool())
            };
            if !there {
                return;
            }
            // A minimized window has no picture. The last one stays.
            if small {
                continue;
            }
        } else {
            // Every time, as one of them may have opened just now.
            hide_our_windows(true);
        }
        let Ok(picture) = picture(target, SIDE, &mut paper) else {
            // A screen that was unplugged, but also one that is locked right now.
            if matches!(target, Target::Screen(id) if !screens().iter().any(|s| s.0 as isize == id))
            {
                return;
            }
            continue;
        };
        if *picture.as_raw() == before {
            continue;
        }
        before.clone_from(picture.as_raw());
        show(Some(small(&picture)));
        *shared.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(picture);
    }
}

fn small(picture: &RgbImage) -> Picture {
    let size = pixels::fitting(picture.dimensions(), (SMALL, SMALL));
    let part = pixels::middle(picture.dimensions(), size);
    let rgb = pixels::draw_rgb(picture, picture.dimensions(), part, size);
    Picture {
        row: 0,
        width: size.0,
        height: size.1,
        rgb,
        preview: false,
        full: true,
    }
}

fn to_picture(picture: &RgbImage) -> Picture {
    Picture {
        row: 0,
        width: picture.width(),
        height: picture.height(),
        rgb: picture.as_raw().clone(),
        preview: false,
        full: true,
    }
}

/// Keeps our own windows, with all the chats in them, out of the pictures; or shows them again.
/// Before Windows 10 2004 they are black there.
fn hide_our_windows(hide: bool) {
    // SAFETY: plain calls about windows of our own.
    unsafe {
        let own = GetCurrentProcessId();
        for window in windows() {
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            if process != own {
                continue;
            }
            if !hide {
                let _ = SetWindowDisplayAffinity(window, WDA_NONE);
            } else if SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE).is_err() {
                let _ = SetWindowDisplayAffinity(window, WDA_MONITOR);
            }
        }
    }
}

fn windows() -> Vec<HWND> {
    unsafe extern "system" fn found(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the one below, which lives through the call.
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
        TRUE
    }
    let mut list: Vec<HWND> = vec![];
    // SAFETY: `found` is called only until this returns.
    let _ = unsafe { EnumWindows(Some(found), LPARAM(&raw mut list as isize)) };
    list
}

fn screens() -> Vec<HMONITOR> {
    unsafe extern "system" fn found(screen: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: as in `windows`.
        unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(screen) };
        TRUE
    }
    let mut list: Vec<HMONITOR> = vec![];
    // SAFETY: as in `windows`.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(found), LPARAM(&raw mut list as isize)) };
    list
}

fn title(window: HWND) -> String {
    let mut text = [0; 128];
    // SAFETY: the buffer has the length that it says.
    let length = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

/// What somebody would call a window: seen, with a name, and not a part of another one.
fn can_be_shown(window: HWND) -> bool {
    // SAFETY: only asks about the window; every answer is written to a variable of its size.
    unsafe {
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        let owned = GetWindow(window, GW_OWNER).is_ok_and(|w| !w.is_invalid());
        let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && !IsHungAppWindow(window).as_bool()
            && process != GetCurrentProcessId()
            && cloaked == 0
            && !owned
            && !tool
            && size(edges(window)) > (80, 40)
            && !matches!(title(window).as_str(), "" | "Program Manager")
    }
}

fn size(r: RECT) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

/// Where a window is, with the invisible border around it.
fn edges(window: HWND) -> RECT {
    let mut area = RECT::default();
    // SAFETY: writes to the variable; without a window it stays empty.
    let _ = unsafe { GetWindowRect(window, &mut area) };
    area
}

/// Something to draw on, whose pixels we can read: blue, green, red and one that is not used.
struct Paper {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    bits: *const u8,
    size: (i32, i32),
}

impl Paper {
    fn new(size: (i32, i32)) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                // From top to bottom.
                biHeight: -size.1,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: on success the bitmap has `size` pixels at `bits` for as long as it lives,
        // and everything made here is given back in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            let mut bits = std::ptr::null_mut();
            let made = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0);
            let bitmap = made.inspect_err(|_| _ = DeleteDC(dc))?;
            let before = SelectObject(dc, bitmap.into());
            SetStretchBltMode(dc, HALFTONE);
            let _ = SetBrushOrgEx(dc, 0, 0, None);
            Ok(Self {
                dc,
                bitmap,
                before,
                bits: bits.cast(),
                size,
            })
        }
    }

    fn picture(&self) -> RgbImage {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let mut rgb = vec![0; width * height * 3];
        // SAFETY: after `GdiFlush` nothing draws there, and it is as large as `new` asked for.
        let bits = unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, width * height * 4)
        };
        pixels::rgb_of_bgra(bits, &mut rgb);
        RgbImage::from_raw(width as u32, height as u32, rgb).unwrap_or_default()
    }
}

impl Drop for Paper {
    fn drop(&mut self) {
        // SAFETY: these are ours, and nothing uses them any more.
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The papers from the last picture, if they have the right size: the whole window, and what
/// is made of it.
type Papers = Option<(Option<Paper>, Paper)>;

/// How it looks now, with sides of at most `side`.
fn picture(target: Target, side: u32, papers: &mut Papers) -> Result<RgbImage> {
    let whole = match target {
        Target::Screen(screen) => {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` says how large it is.
            unsafe { GetMonitorInfoW(HMONITOR(screen as *mut c_void), &mut info).ok()? };
            info.rcMonitor
        }
        Target::Window(window) => edges(HWND(window as *mut c_void)),
    };
    let (width, height) = size(whole);
    if width < 2 || height < 2 {
        return Err(Error::empty());
    }
    let even = |v: u32| (v & !1).max(2) as i32;
    let shape = (width as u32, height as u32);
    let to = match shape.0.max(shape.1) > side {
        true => pixels::fitting(shape, (side, side)),
        false => shape,
    };
    let to = (even(to.0), even(to.1));
    let is_window = matches!(target, Target::Window(_));
    let fits = papers.as_ref().is_some_and(|(all, small)| {
        small.size == to && all.as_ref().map(|p| p.size) == is_window.then_some((width, height))
    });
    if !fits {
        // The old ones go first, so that there are never two.
        *papers = None;
        let all = is_window.then(|| Paper::new((width, height))).transpose()?;
        *papers = Some((all, Paper::new(to)?));
    }
    let Some((all, small)) = papers else {
        return Err(Error::empty());
    };
    match (target, all) {
        (Target::Window(window), Some(all)) => {
            draw_window(HWND(window as *mut c_void), whole, all, small)?;
        }
        _ => draw_screen(whole, small)?,
    }
    Ok(small.picture())
}

fn draw_screen(area: RECT, to: &Paper) -> Result<()> {
    let (width, height) = size(area);
    // SAFETY: the screen is given back in any case.
    unsafe {
        let screen = GetDC(None);
        let (w, h) = to.size;
        let drawn = StretchBlt(
            to.dc,
            0,
            0,
            w,
            h,
            Some(screen),
            area.left,
            area.top,
            width,
            height,
            SRCCOPY,
        );
        ReleaseDC(None, screen);
        drawn.ok()?;
    }
    draw_pointer(area, to);
    Ok(())
}

/// The mouse is not part of a screen, but whoever looks on wants to see where it points.
fn draw_pointer(area: RECT, to: &Paper) {
    let scale = to.size.0 as f32 / size(area).0.max(1) as f32;
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: both structures are filled by Windows, and the two bitmaps are given back.
    unsafe {
        if GetCursorInfo(&mut info).is_err() || info.flags != CURSOR_SHOWING {
            return;
        }
        let at = info.ptScreenPos;
        if at.x < area.left || at.x >= area.right || at.y < area.top || at.y >= area.bottom {
            return;
        }
        let icon = HICON(info.hCursor.0);
        let mut about = ICONINFO::default();
        if GetIconInfo(icon, &mut about).is_err() {
            return;
        }
        for bitmap in [about.hbmMask, about.hbmColor] {
            if !bitmap.is_invalid() {
                let _ = DeleteObject(bitmap.into());
            }
        }
        // Not smaller than half, or nobody finds it.
        let side = (32. * scale.max(0.5)) as i32;
        let spot = |v: u32| (v as f32 * side as f32 / 32.) as i32;
        let place = |v: i32, from: i32, spot: i32| ((v - from) as f32 * scale) as i32 - spot;
        let x = place(at.x, area.left, spot(about.xHotspot));
        let y = place(at.y, area.top, spot(about.yHotspot));
        let _ = DrawIconEx(to.dc, x, y, icon, side, side, 0, None, DI_NORMAL);
    }
}

/// Asks the window to draw itself, so that what lies above it is not shown.
fn draw_window(window: HWND, area: RECT, all: &Paper, to: &Paper) -> Result<()> {
    // SAFETY: every structure has the size that is stated, and both papers live through this.
    unsafe {
        if IsHungAppWindow(window).as_bool() {
            return Err(Error::empty());
        }
        let full = PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT);
        if !PrintWindow(window, all.dc, full).as_bool() {
            // Windows 7 and 8 do not know the other way.
            PrintWindow(window, all.dc, PRINT_WINDOW_FLAGS(0)).ok()?;
        }
        // Without the invisible border that windows have for resizing.
        let mut seen = area;
        let found = DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut seen).cast(),
            size_of::<RECT>() as u32,
        );
        let inside = found.is_ok()
            && seen.left >= area.left
            && seen.top >= area.top
            && seen.right <= area.right
            && seen.bottom <= area.bottom
            && size(seen) > (2, 2);
        let seen = if inside { seen } else { area };
        let ((w, h), (width, height)) = (to.size, size(seen));
        let (x, y) = (seen.left - area.left, seen.top - area.top);
        let from = Some(all.dc);
        StretchBlt(to.dc, 0, 0, w, h, from, x, y, width, height, SRCCOPY).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_has_a_picture_and_stops_when_it_is_told_to() {
        let Some(screen) = screens().first().map(|s| Target::Screen(s.0 as isize)) else {
            return eprintln!("no screen here");
        };
        // A PC that builds may have none that can be looked at.
        let Ok(picture) = picture(screen, SIDE, &mut None) else {
            return eprintln!("the screen cannot be seen");
        };
        let (width, height) = picture.dimensions();
        assert!(width <= SIDE && height <= SIDE && width % 2 == 0 && height % 2 == 0);
        let (told, tells) = std::sync::mpsc::channel();
        let capture = Capture::start(screen, move |p| drop(told.send(p)));
        let small = tells.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert!(small.width <= SMALL && small.height <= SMALL);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(capture.take().unwrap().dimensions(), (width, height));
        drop(capture);
        // Nothing more, and no word about an end that was wanted.
        while let Ok(p) = tells.recv_timeout(Duration::from_secs(5)) {
            assert!(p.is_some());
        }
    }

    #[test]
    fn a_window_that_is_gone_ends_it() {
        let (told, tells) = std::sync::mpsc::channel();
        let _capture = Capture::start(Target::Window(0x7fff_0001), move |p| drop(told.send(p)));
        let end = tells.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(end.is_none());
    }

    #[test]
    fn our_own_windows_are_not_offered() {
        // SAFETY: a plain call.
        let own = unsafe { GetCurrentProcessId() };
        for window in windows().into_iter().filter(|w| can_be_shown(*w)) {
            let mut process = 0;
            // SAFETY: writes to the variable.
            unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
            assert_ne!(process, own);
        }
    }

    /// `cargo test --release screen_speed -- --ignored --nocapture`
    #[test]
    #[ignore = "measures this PC"]
    fn screen_speed() {
        let Some(screen) = screens().first().map(|s| Target::Screen(s.0 as isize)) else {
            return;
        };
        let mut papers = None;
        let start = Instant::now();
        for _ in 0..40 {
            picture(screen, SIDE, &mut papers).unwrap();
        }
        println!("{:?} for each picture", start.elapsed() / 40);
    }
}
