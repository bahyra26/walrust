//! Keeps the PC from going to sleep in the middle of a call. Each desktop listens to
//! something else, so all of them are asked. What is held is given back when its connection
//! closes, also if Walrust is ended.
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};
use zbus::blocking::Connection;
use zbus::zvariant::OwnedFd;

const WHY: &str = "Walrust call";
/// Of `org.gnome.SessionManager`: no suspend.
const NO_SUSPEND: u32 = 4;

/// What keeps the PC awake, as long as it lives.
#[derive(Default)]
struct Held {
    _sleep: Option<OwnedFd>,
    session: Option<Connection>,
}

impl Held {
    fn take(video: bool) -> Self {
        // systemd and elogind: what they give is closed to let go.
        let sleep = Connection::system().and_then(|bus| -> zbus::Result<OwnedFd> {
            bus.call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "Inhibit",
                &("sleep:idle", "Walrust", WHY, "block"),
            )?
            .body()
            .deserialize::<OwnedFd>()
        });
        let session = Connection::session().ok();
        if let Some(bus) = &session {
            // GNOME suspends an idle PC without asking logind.
            let _ = bus.call_method(
                Some("org.gnome.SessionManager"),
                "/org/gnome/SessionManager",
                Some("org.gnome.SessionManager"),
                "Inhibit",
                &("walrust", 0u32, WHY, NO_SUSPEND),
            );
            // With video the screen stays on, too.
            if video {
                let _ = bus.call_method(
                    Some("org.freedesktop.ScreenSaver"),
                    "/org/freedesktop/ScreenSaver",
                    Some("org.freedesktop.ScreenSaver"),
                    "Inhibit",
                    &("Walrust", WHY),
                );
            }
        }
        Self {
            _sleep: sleep.ok(),
            session,
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(bus) = self.session.take() {
            let _ = bus.close();
        }
    }
}

/// `Some` while there is a call, and whether it has video.
pub fn during_call(video: Option<bool>) {
    static KEEPER: OnceLock<Option<Sender<Option<bool>>>> = OnceLock::new();
    // Nothing to let go of, so no thread is needed yet.
    if video.is_none() && KEEPER.get().is_none() {
        return;
    }
    // On a thread of its own: the window must not wait for the bus.
    let keeper = KEEPER.get_or_init(|| {
        let (tell, told) = channel::<Option<bool>>();
        let thread = std::thread::Builder::new().name("awake".into());
        let started = thread.spawn(move || {
            let (mut wanted, mut held) = (None, Held::default());
            for video in told {
                if video != wanted {
                    wanted = video;
                    // The old one is let go only once the new one holds.
                    held = video.map(Held::take).unwrap_or_default();
                }
            }
            drop(held);
        });
        started.ok().map(|_| tell)
    });
    if let Some(keeper) = keeper {
        let _ = keeper.send(video);
    }
}
