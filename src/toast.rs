//! Windows notifications. The text stays on this PC, in Windows' notification centre,
//! until the chat is read.
use crate::model::{Face, Note, Tap};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    NotificationSetting, ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
    ToastNotificationManagerForUser, ToastNotificationMode, ToastNotifier,
};
use windows::core::{HSTRING, Interface, Result};

const APP: &str = "Walrust.Desktop";
const GROUP: &str = "chat";

/// Silent, as Walrust has its own sound.
const MESSAGE: &str = "<toast><visual><binding template='ToastGeneric'><text/><text/></binding></visual>\
    <audio silent='true'/></toast>";
/// Stays on screen and rings until it is closed or taken back. Windows can let calls
/// through while it keeps other notifications quiet.
const CALL: &str = "<toast scenario='incomingCall'><visual><binding template='ToastGeneric'><text/><text/></binding></visual>\
    <actions/>\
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
        note: Note<'_>,
        clicked: impl Fn(Tap) + Send + 'static,
    ) -> Result<()> {
        self.present(MESSAGE, chat, note, clicked)
    }

    /// Rings until [`Self::remove`] is called with the same `call`.
    pub fn ring(
        &self,
        call: &str,
        note: Note<'_>,
        clicked: impl Fn(Tap) + Send + 'static,
    ) -> Result<()> {
        self.present(CALL, call, note, clicked)
    }

    fn present(
        &self,
        layout: &str,
        chat: &str,
        note: Note<'_>,
        clicked: impl Fn(Tap) + Send + 'static,
    ) -> Result<()> {
        let xml = XmlDocument::new()?;
        xml.LoadXml(&layout.into())?;
        // Set as text, never as XML: names and messages are untrusted.
        let lines = xml.GetElementsByTagName(&"text".into())?;
        lines.Item(0)?.SetInnerText(&clean(note.title, 100))?;
        lines.Item(1)?.SetInnerText(&clean(note.body, 300))?;
        // The photo of the chat, or the logo.
        if let Some(file) = picture_file(chat, note.face) {
            let image = xml.CreateElement(&"image".into())?;
            image.SetAttribute(&"placement".into(), &"appLogoOverride".into())?;
            image.SetAttribute(&"hint-crop".into(), &"circle".into())?;
            image.SetAttribute(&"src".into(), &file)?;
            let binding = xml.GetElementsByTagName(&"binding".into())?.Item(0)?;
            binding.AppendChild(&image)?;
        }
        let actions = xml.GetElementsByTagName(&"actions".into())?;
        if actions.Length()? > 0 || !note.taps.is_empty() {
            let actions = match actions.Length()? {
                0 => {
                    let added = xml.CreateElement(&"actions".into())?;
                    xml.DocumentElement()?.AppendChild(&added)?;
                    xml.GetElementsByTagName(&"actions".into())?.Item(0)?
                }
                _ => actions.Item(0)?,
            };
            let button = |content: &str, arguments: &str, how: &str| -> Result<()> {
                let action = xml.CreateElement(&"action".into())?;
                action.SetAttribute(&"content".into(), &content.into())?;
                action.SetAttribute(&"arguments".into(), &arguments.into())?;
                action.SetAttribute(&"activationType".into(), &how.into())?;
                actions.AppendChild(&action)?;
                Ok(())
            };
            for tap in note.taps {
                button(tap.label(), tap.key(), "foreground")?;
            }
            // A call stays on screen only with a button.
            if note.taps.is_empty() {
                button("Tutup", "dismiss", "system")?;
            }
        }
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&tag(chat))?;
        toast.SetGroup(&GROUP.into())?;
        toast.Activated(&TypedEventHandler::new(move |_, told| {
            let told = told
                .as_ref()
                .and_then(|t| t.cast::<ToastActivatedEventArgs>().ok());
            let key = told.and_then(|t| t.Arguments().ok()).unwrap_or_default();
            clicked(Tap::from_key(&key.to_string_lossy()));
            Ok(())
        }))?;
        self.notifier.Show(&toast)
    }

    pub fn remove(&self, chat: &str) {
        let _ = std::fs::remove_file(picture_path(chat));
        // Fails when there is none.
        let _ = history()
            .and_then(|h| h.RemoveGroupedTagWithId(&tag(chat), &GROUP.into(), &APP.into()));
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(picture_folder());
        let _ = history().and_then(|h| h.ClearWithId(&APP.into()));
    }
}

/// Windows reads pictures from files only. They go when their notification does.
fn picture_folder() -> std::path::PathBuf {
    std::env::temp_dir().join("walrust-notifications")
}

fn picture_path(chat: &str) -> std::path::PathBuf {
    picture_folder().join(format!("{}.png", tag(chat)))
}

fn picture_file(chat: &str, face: Option<&Face>) -> Option<HSTRING> {
    std::fs::create_dir_all(picture_folder()).ok()?;
    let file = picture_path(chat);
    match face {
        Some(face) => {
            let kind = image::ExtendedColorType::Rgba8;
            image::save_buffer(&file, &face.rgba, face.width, face.height, kind).ok()?;
        }
        None => std::fs::write(&file, include_bytes!("../assets/logo.png")).ok()?,
    }
    Some(file.to_str()?.into())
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
        let note = |body: &'static str| Note {
            title,
            body,
            face: None,
            taps: &[Tap::Read],
        };
        toasts
            .show("tes", note("Ini cuma tes notifikasi"), |_| {})
            .unwrap();
        toasts
            .show("tes", note("Diganti, bukan ditambah"), |_| {})
            .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert_eq!(count(), before + 1);
        toasts.remove("tes");
        toasts.ring("telepon", note("Tes telepon"), |_| {}).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        toasts.remove("telepon");
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert_eq!(count(), before);
    }
}
