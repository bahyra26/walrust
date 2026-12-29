//! Windows notifications. The text stays on this PC, in Windows' notification centre,
//! until the chat is read.
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    NotificationSetting, ToastNotification, ToastNotificationManager,
    ToastNotificationManagerForUser, ToastNotificationMode, ToastNotifier,
};
use windows::core::{HSTRING, Result};

const APP: &str = "Walrust.Desktop";
const GROUP: &str = "chat";

/// Silent, as Walrust has its own sound.
const MESSAGE: &str = "<toast><visual><binding template='ToastGeneric'><text/><text/></binding></visual>\
    <audio silent='true'/></toast>";
/// Stays on screen and rings until it is closed or taken back. Windows can let calls
/// through while it keeps other notifications quiet.
const CALL: &str = "<toast scenario='incomingCall'><visual><binding template='ToastGeneric'><text/><text/></binding></visual>\
    <actions><action content='Tutup' arguments='dismiss' activationType='system'/></actions>\
    <audio src='ms-winsoundevent:Notification.Looping.Call' loop='true'/></toast>";

/// Why Windows does not show our notifications on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// Do not disturb is on: they only go to the notification centre.
    DoNotDisturb,
    /// Turned off for Walrust, or for all apps.
    Off,
}

pub struct Toasts {
    notifier: ToastNotifier,
}

impl Toasts {
    pub fn new() -> Result<Self> {
        // Windows takes the name shown above a notification from here.
        windows_registry::CURRENT_USER
            .create(format!(r"Software\Classes\AppUserModelId\{APP}"))?
            .set_string("DisplayName", "Walrust")?;
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&APP.into())?;
        Ok(Self { notifier })
    }

    /// What keeps notifications off the screen right now, if anything does.
    pub fn silence(&self) -> Option<Silence> {
        if self.notifier.Setting() != Ok(NotificationSetting::Enabled) {
            return Some(Silence::Off);
        }
        // Older versions of Windows cannot tell.
        let mode = ToastNotificationManager::GetDefault().and_then(|m| m.NotificationMode());
        let quiet = mode.is_ok_and(|m| m != ToastNotificationMode::Unrestricted);
        quiet.then_some(Silence::DoNotDisturb)
    }

    /// Replaces the previous notification of this chat. `clicked` runs on another thread.
    pub fn show(
        &self,
        chat: &str,
        title: &str,
        body: &str,
        clicked: impl Fn() + Send + 'static,
    ) -> Result<()> {
        self.present(MESSAGE, chat, title, body, clicked)
    }

    /// Rings until [`Self::remove`] is called with the same `call`.
    pub fn ring(
        &self,
        call: &str,
        title: &str,
        body: &str,
        clicked: impl Fn() + Send + 'static,
    ) -> Result<()> {
        self.present(CALL, call, title, body, clicked)
    }

    fn present(
        &self,
        layout: &str,
        chat: &str,
        title: &str,
        body: &str,
        clicked: impl Fn() + Send + 'static,
    ) -> Result<()> {
        let xml = XmlDocument::new()?;
        xml.LoadXml(&layout.into())?;
        // Set as text, never as XML: names and messages are untrusted.
        let lines = xml.GetElementsByTagName(&"text".into())?;
        lines.Item(0)?.SetInnerText(&clean(title, 100))?;
        lines.Item(1)?.SetInnerText(&clean(body, 300))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&tag(chat))?;
        toast.SetGroup(&GROUP.into())?;
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            clicked();
            Ok(())
        }))?;
        self.notifier.Show(&toast)
    }

    pub fn remove(&self, chat: &str) {
        // Fails when there is none.
        let _ = history()
            .and_then(|h| h.RemoveGroupedTagWithId(&tag(chat), &GROUP.into(), &APP.into()));
    }

    pub fn clear(&self) {
        let _ = history().and_then(|h| h.ClearWithId(&APP.into()));
    }
}

fn history() -> Result<windows::UI::Notifications::ToastNotificationHistory> {
    let manager: ToastNotificationManagerForUser = ToastNotificationManager::GetDefault()?;
    manager.History()
}

/// Shortens the text and drops characters that XML does not allow.
fn clean(text: &str, limit: usize) -> HSTRING {
    let allowed = |c: &char| !c.is_control() || *c == '\n';
    let clean: String = text.chars().filter(allowed).take(limit).collect();
    clean.into()
}

/// Tags have at most 64 characters, and must not contain a phone number.
fn tag(chat: &str) -> HSTRING {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    chat.hash(&mut hash);
    format!("{:x}", hash.finish()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows a real notification for a moment: `cargo test toast -- --ignored`.
    #[test]
    #[ignore = "visible on the desktop"]
    fn a_notification_appears_and_goes_away() {
        let toasts = Toasts::new().unwrap();
        let count = || {
            let all = history().unwrap().GetHistoryWithId(&APP.into()).unwrap();
            all.Size().unwrap()
        };
        let before = count();
        let title = "Tes <b>Walrust</b> & \u{1}";
        toasts
            .show("tes", title, "Ini cuma tes notifikasi", || {})
            .unwrap();
        toasts
            .show("tes", title, "Diganti, bukan ditambah", || {})
            .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert_eq!(count(), before + 1);
        toasts.remove("tes");
        toasts.ring("telepon", title, "Tes telepon", || {}).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        toasts.remove("telepon");
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert_eq!(count(), before);
    }
}
