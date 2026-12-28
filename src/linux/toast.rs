//! Desktop notifications, as freedesktop.org describes them. They are taken back when the
//! chat is read.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::Value;
use zbus::{MatchRule, message::Type};

const SERVER: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// Why the desktop does not show our notifications on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// Do not disturb is on: they only go to the notification list.
    DoNotDisturb,
    /// Nothing on this desktop shows notifications.
    Off,
}

type Clicked = Box<dyn Fn() + Send>;

#[derive(Default)]
struct Shown {
    /// The number of the notification of each chat or call.
    numbers: HashMap<String, u32>,
    clicked: HashMap<u32, Clicked>,
}

pub struct Toasts {
    bus: Connection,
    server: Proxy<'static>,
    shown: Arc<Mutex<Shown>>,
    /// Some servers read the text as markup, so it has to be escaped for them.
    markup: bool,
}

impl Toasts {
    pub fn new() -> zbus::Result<Self> {
        let bus = Connection::session()?;
        let server = Proxy::new(&bus, SERVER, PATH, SERVER)?;
        let able: Vec<String> = server.call("GetCapabilities", &()).unwrap_or_default();
        let shown = Arc::<Mutex<Shown>>::default();
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(SERVER)?
            .member("ActionInvoked")?
            .build();
        let signals = MessageIterator::for_match_rule(rule, &bus, None)?;
        let own = shown.clone();
        let _ = std::thread::Builder::new()
            .name("notifications".into())
            .spawn(move || {
                for signal in signals.flatten() {
                    let Ok((number, _)) = signal.body().deserialize::<(u32, String)>() else {
                        continue;
                    };
                    let own = own.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(clicked) = own.clicked.get(&number) {
                        clicked();
                    }
                }
            });
        Ok(Self {
            bus,
            server,
            shown,
            markup: able.iter().any(|a| a == "body-markup"),
        })
    }

    /// What keeps notifications off the screen right now, if anything does.
    pub fn silence(&self) -> Option<Silence> {
        let info: zbus::Result<(String, String, String, String)> =
            self.server.call("GetServerInformation", &());
        if info.is_err() {
            return Some(Silence::Off);
        }
        // Only GNOME can be asked.
        let mut ask = crate::tool::quiet("gsettings");
        ask.args(["get", "org.gnome.desktop.notifications", "show-banners"]);
        let banners = crate::tool::output(ask);
        banners
            .is_ok_and(|b| b.starts_with(b"false"))
            .then_some(Silence::DoNotDisturb)
    }

    /// Replaces the previous notification of this chat. `clicked` runs on another thread.
    pub fn show(
        &self,
        chat: &str,
        title: &str,
        body: &str,
        clicked: impl Fn() + Send + 'static,
    ) -> zbus::Result<()> {
        self.present(false, chat, title, body, Box::new(clicked))
    }

    /// Stays until [`Self::remove`] is called with the same `call`.
    pub fn ring(
        &self,
        call: &str,
        title: &str,
        body: &str,
        clicked: impl Fn() + Send + 'static,
    ) -> zbus::Result<()> {
        self.present(true, call, title, body, Box::new(clicked))
    }

    fn present(
        &self,
        ringing: bool,
        chat: &str,
        title: &str,
        body: &str,
        clicked: Clicked,
    ) -> zbus::Result<()> {
        let mut hints = HashMap::from([("desktop-entry", Value::from("walrust"))]);
        if ringing {
            hints.insert("urgency", Value::from(2u8));
            hints.insert("sound-name", Value::from("phone-incoming-call"));
        } else {
            // Walrust has its own.
            hints.insert("suppress-sound", Value::from(true));
        }
        let mut body = clean(body, 300);
        if self.markup {
            body = body
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
        }
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let replaces = shown.numbers.get(chat).copied().unwrap_or(0);
        // 0 stays until it is closed, -1 is up to the desktop.
        let lasts: i32 = if ringing { 0 } else { -1 };
        let number: u32 = self.server.call(
            "Notify",
            &(
                "Walrust",
                replaces,
                "walrust",
                clean(title, 100),
                body,
                ["default", "Walrust"].as_slice(),
                hints,
                lasts,
            ),
        )?;
        shown.numbers.insert(chat.into(), number);
        shown.clicked.insert(number, clicked);
        Ok(())
    }

    pub fn remove(&self, chat: &str) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(number) = shown.numbers.remove(chat) {
            shown.clicked.remove(&number);
            self.close(number);
        }
    }

    pub fn clear(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.clicked.clear();
        for (_, number) in shown.numbers.drain() {
            self.close(number);
        }
    }

    fn close(&self, number: u32) {
        // Fails when it is gone already.
        let _ = self.bus.call_method(
            Some(SERVER),
            PATH,
            Some(SERVER),
            "CloseNotification",
            &(number,),
        );
    }
}

/// Shortens the text and drops control characters.
fn clean(text: &str, limit: usize) -> String {
    let allowed = |c: &char| !c.is_control() || *c == '\n';
    text.chars().filter(allowed).take(limit).collect()
}
