//! Showing the own screen in a call. Under Wayland the desktop itself asks which screen or
//! window it shall be and hands it over through PipeWire, which GStreamer reads, so there is
//! only one thing to choose here; under X11 ffmpeg reads the whole screen.
use crate::lang::t;
use crate::model::{Picture, Target};
use image::{RgbImage, imageops};
use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, OwnedValue, Value};

/// Longest side of what is sent.
pub const SIDE: u32 = 1280;
/// What is read of the screen: wide, with black bars where its shape differs.
const SIZE: (u32, u32) = (SIDE, 720);
/// Width of what we see of it ourselves.
const SHOWN: u32 = 480;
const PORTAL: &str = "org.freedesktop.portal.Desktop";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub target: Target,
    pub name: String,
    pub picture: Option<Picture>,
}

fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// Whether this PC has what it takes.
pub fn possible() -> bool {
    match wayland() {
        true => std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("gst-launch-1.0").is_file())),
        false => std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()),
    }
}

pub fn sources() -> Vec<Source> {
    let name = match wayland() {
        true => t("Pilih layar atau jendela"),
        false => t("Seluruh layar"),
    };
    let only = Source {
        target: Target::Screen(0),
        name: name.into(),
        picture: None,
    };
    possible().then_some(only).into_iter().collect()
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<RgbImage>>,
}

/// The screen being read. It ends once this is dropped.
pub struct Capture(Arc<Shared>);

impl Capture {
    /// `show` gets one picture after the other, or `None` if nothing is to be had: refused,
    /// ended with the button of the desktop, or a program is missing.
    pub fn start(_: Target, show: impl Fn(Option<Picture>) + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let own = shared.clone();
        let started = std::thread::Builder::new()
            .name("screen".into())
            .spawn(move || {
                if !watch(&own, &show) && !own.stop.load(Ordering::Relaxed) {
                    show(None);
                }
            });
        // Without a thread nothing is ever shown; the call goes on.
        drop(started);
        Self(shared)
    }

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

/// Shows the screen until asked to stop. Returns whether it gave any picture.
fn watch(shared: &Shared, show: &impl Fn(Option<Picture>)) -> bool {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if !wayland {
        return read(x11(), shared, show);
    }
    // The desktop stops sharing once the connection is gone, so it is kept until the end.
    match portal() {
        Ok((connection, screen, node)) => {
            let worked = read(pipewire(screen, node), shared, show);
            drop(connection);
            worked
        }
        Err(_) => false,
    }
}

fn x11() -> Command {
    let mut command = crate::tool::ffmpeg();
    command.args(["-f", "x11grab", "-framerate", "15", "-i"]);
    command.arg(std::env::var_os("DISPLAY").unwrap_or_else(|| ":0".into()));
    let (width, height) = SIZE;
    command.args([
        "-vf",
        &format!(
            "scale={width}:{height}:force_original_aspect_ratio=decrease,\
             pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
        ),
    ]);
    command.args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"]);
    command
}

fn pipewire(screen: std::os::fd::OwnedFd, node: u32) -> Command {
    let (width, height) = SIZE;
    let mut command = Command::new("gst-launch-1.0");
    command.args(["-q", "pipewiresrc", "fd=0", &format!("path={node}")]);
    // A screen on which nothing moves still has to be sent.
    command.args(["do-timestamp=true", "keepalive-time=100", "!"]);
    command.args(["videorate", "!", "video/x-raw,framerate=15/1", "!"]);
    command.args(["videoconvert", "!", "videoscale", "add-borders=true", "!"]);
    command.arg(format!(
        "video/x-raw,format=RGB,width={width},height={height},pixel-aspect-ratio=1/1"
    ));
    command.args(["!", "fdsink", "fd=1", "sync=false"]);
    command.stdin(Stdio::from(screen));
    command
}

/// Reads one raw picture after the other from what `command` writes.
fn read(mut command: Command, shared: &Shared, show: &impl Fn(Option<Picture>)) -> bool {
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let Some(mut out) = child.stdout.take() else {
        crate::tool::end(child);
        return false;
    };
    // Read elsewhere, so that sharing can be stopped even if nothing comes.
    let (send, pictures) = sync_channel(1);
    let reading = std::thread::Builder::new()
        .name("screen pictures".into())
        .spawn(move || {
            let (width, height) = SIZE;
            let mut bytes = vec![0; (width * height * 3) as usize];
            while out.read_exact(&mut bytes).is_ok() {
                let Some(image) = RgbImage::from_raw(width, height, bytes.clone()) else {
                    break;
                };
                // One that nobody waits for is dropped.
                if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = send.try_send(image) {
                    break;
                }
            }
        });
    drop(reading);
    let mut worked = false;
    while !shared.stop.load(Ordering::Relaxed) {
        match pictures.recv_timeout(Duration::from_millis(100)) {
            Ok(image) => {
                worked = true;
                let height = SHOWN * image.height() / image.width().max(1);
                let small = imageops::thumbnail(&image, SHOWN, height.max(1));
                let picture = Picture {
                    row: 0,
                    width: small.width(),
                    height: small.height(),
                    rgb: small.into_raw(),
                    preview: false,
                    full: false,
                };
                let latest = shared.latest.lock();
                *latest.unwrap_or_else(PoisonError::into_inner) = Some(image);
                show(Some(picture));
            }
            Err(RecvTimeoutError::Timeout) => {}
            // Ended from outside, as with the button of the desktop.
            Err(RecvTimeoutError::Disconnected) => {
                worked = false;
                break;
            }
        }
    }
    crate::tool::end(child);
    worked
}

/// Asks the desktop for a screen: its PipeWire connection and the stream on it.
fn portal() -> zbus::Result<(Connection, std::os::fd::OwnedFd, u32)> {
    let connection = Connection::session()?;
    let cast = Proxy::new(
        &connection,
        PORTAL,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.ScreenCast",
    )?;
    let made = answer(&connection, "walrust_create", |token| {
        let options = HashMap::from([
            ("handle_token", Value::from(token)),
            ("session_handle_token", Value::from("walrust_screen")),
        ]);
        cast.call::<_, _, OwnedObjectPath>("CreateSession", &(options,))?;
        Ok(())
    })?;
    let session = made.get("session_handle").and_then(|v| match &**v {
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    });
    let session = session.ok_or_else(|| zbus::Error::Failure("no session".into()))?;
    let session = ObjectPath::try_from(session.as_str())?;
    answer(&connection, "walrust_select", |token| {
        // Screens and windows, with the pointer drawn in.
        let options = HashMap::from([
            ("handle_token", Value::from(token)),
            ("types", Value::from(3u32)),
            ("cursor_mode", Value::from(2u32)),
        ]);
        cast.call::<_, _, OwnedObjectPath>("SelectSources", &(&session, options))?;
        Ok(())
    })?;
    let mut started = answer(&connection, "walrust_start", |token| {
        let options = HashMap::from([("handle_token", Value::from(token))]);
        cast.call::<_, _, OwnedObjectPath>("Start", &(&session, "", options))?;
        Ok(())
    })?;
    let node = started.remove("streams").and_then(|v| match &*v {
        Value::Array(streams) => match streams.inner().first()? {
            Value::Structure(stream) => match stream.fields().first()? {
                Value::U32(node) => Some(*node),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    });
    let node = node.ok_or_else(|| zbus::Error::Failure("no stream".into()))?;
    let none = HashMap::<&str, Value>::new();
    let screen: OwnedFd = cast.call("OpenPipeWireRemote", &(&session, none))?;
    drop(cast);
    Ok((connection, screen.into(), node))
}

/// Makes a request of the portal and waits for what it answers, perhaps after the person
/// has chosen something.
fn answer(
    connection: &Connection,
    token: &str,
    ask: impl FnOnce(&str) -> zbus::Result<()>,
) -> zbus::Result<HashMap<String, OwnedValue>> {
    let sender = connection
        .unique_name()
        .ok_or_else(|| zbus::Error::Failure("no name".into()))?;
    let sender = sender.trim_start_matches(':').replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let request = Proxy::new(connection, PORTAL, path, "org.freedesktop.portal.Request")?;
    // Listened for before it is asked, so that a quick answer is not missed.
    let mut answers = request.receive_signal("Response")?;
    ask(token)?;
    let answer = answers
        .next()
        .ok_or_else(|| zbus::Error::Failure("no answer".into()))?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    match code {
        0 => Ok(results),
        _ => Err(zbus::Error::Failure("refused".into())),
    }
}
