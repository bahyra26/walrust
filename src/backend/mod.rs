pub mod demo;
mod lock;
pub mod wa;

use crate::lang::t;
use crate::model::{Command, STATUS, UiUpdate};
use crate::say;
use crate::store::{MOST, PAGE, Store};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;

/// Delivers an update to the UI; must be callable from any thread.
pub type Updates = Arc<dyn Fn(UiUpdate) + Send + Sync>;

/// Owns the store and, for the real one, the network. Runs on its own thread
/// until the command channel closes.
pub trait Backend: Send + 'static {
    fn run(self: Box<Self>, commands: UnboundedReceiver<Command>, updates: Updates);
}

/// Handles commands that need only the store. Returns false for the rest.
pub(crate) fn handle_local(
    store: &Store,
    command: &Command,
    updates: &Updates,
) -> rusqlite::Result<bool> {
    match command {
        Command::LoadChats => updates(UiUpdate::Chats(store.chats()?)),
        Command::LoadMessages { chat, before } => updates(UiUpdate::Messages {
            chat: chat.clone(),
            before: *before,
            focus: None,
            since: None,
            messages: store.messages(chat, *before, PAGE)?,
        }),
        Command::Peek { chat, before } => updates(UiUpdate::Peeked {
            chat: chat.clone(),
            before: *before,
            messages: store.messages(chat, *before, PAGE)?,
        }),
        Command::LoadFrom { chat, target } => updates(UiUpdate::Messages {
            chat: chat.clone(),
            before: None,
            focus: Some(*target),
            since: None,
            messages: store.messages_from(chat, *target)?,
        }),
        Command::Reload { chat, from } => updates(UiUpdate::Messages {
            chat: chat.clone(),
            before: None,
            focus: None,
            since: Some(*from),
            messages: store.messages_since(chat, *from)?,
        }),
        Command::LoadSettings => updates(UiUpdate::Settings(store.settings()?)),
        Command::SaveSettings(settings) => store.save_settings(settings)?,
        Command::Search { chat, query } => updates(UiUpdate::SearchResults {
            chat: chat.clone(),
            query: query.clone(),
            messages: store.search(chat.as_deref(), query, PAGE)?,
        }),
        Command::LoadStatuses => {
            updates(UiUpdate::Statuses(store.messages(STATUS, None, MOST)?));
        }
        Command::LoadViewers { row } => updates(UiUpdate::Viewers {
            row: *row,
            people: store.viewers(*row)?,
        }),
        Command::LoadReactions { row } => updates(UiUpdate::Reactions {
            row: *row,
            people: store.reactions(*row)?,
        }),
        Command::LoadEmoji => updates(UiUpdate::Emoji(store.used_emoji()?)),
        Command::UseEmoji(emoji) => {
            store.use_emoji(emoji, chrono::Utc::now().timestamp_millis())?;
        }
        Command::LoadStarred { chat } => updates(UiUpdate::Starred {
            chat: chat.clone(),
            messages: store.starred(chat.as_deref())?,
            elsewhere: store.stars_elsewhere(chat.as_deref())?,
        }),
        Command::LoadCalls | Command::CallsSeen | Command::Favorite { .. } => {
            match command {
                Command::CallsSeen => store.calls_seen()?,
                Command::Favorite { chat, on } => store.set_favorite(chat, *on)?,
                _ => {}
            }
            updates(UiUpdate::Calls {
                calls: store.calls()?,
                favorites: store.favorites()?,
                missed: store.missed_calls()?,
            });
        }
        Command::Export { chat, to } => {
            let text = store.export(chat)?;
            // Marked as UTF-8, or old programs show other letters.
            let told = match std::fs::write(to, format!("\u{feff}{text}")) {
                Ok(()) => t("Chat sudah diekspor.").into(),
                Err(e) => say!("Chat tidak bisa diekspor: {e}", e),
            };
            updates(UiUpdate::Error(told));
        }
        Command::LoadShared { chat } => updates(UiUpdate::Shared(store.shared(chat)?)),
        Command::LoadBeside { chat, at } => updates(UiUpdate::Beside {
            at: *at,
            photos: store.beside(chat, *at)?,
        }),
        Command::FindPeople { query } => updates(UiUpdate::People(store.find_people(query)?)),
        Command::LoadLock => updates(UiUpdate::Lock(store.lock()?.is_some())),
        Command::Unlock(word) => {
            let right = store.lock()?.is_none_or(|p| lock::fits(&word.0, &p));
            updates(UiUpdate::Unlocked(right));
        }
        Command::SetLock { old, new } => {
            if store.lock()?.is_some_and(|p| !lock::fits(&old.0, &p)) {
                let why = t("Kata sandi lama tidak cocok.").into();
                updates(UiUpdate::LockRefused { wrong: true, why });
                return Ok(true);
            }
            // Without a password anybody could make one and look at them.
            if new.0.is_empty() && store.has_locked_chats()? {
                let why = t("Masih ada chat terkunci. Buka dulu kunci chat itu satu per satu.");
                updates(UiUpdate::LockRefused {
                    wrong: false,
                    why: why.into(),
                });
                return Ok(true);
            }
            let proof = (!new.0.is_empty()).then(|| lock::proof(&new.0));
            store.set_lock(proof.as_deref())?;
            updates(UiUpdate::Lock(proof.is_some()));
        }
        Command::SaveDraft {
            chat,
            text,
            mentions,
        } => store.set_draft(chat, text, mentions)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Secret;

    #[test]
    fn the_password_stays_while_chats_are_behind_it() {
        let store = Store::in_memory().unwrap();
        store.upsert_chat("a", "Ayu", false).unwrap();
        let (out, told) = std::sync::mpsc::channel();
        let updates: Updates = Arc::new(move |u| out.send(u).unwrap());
        // What was answered: the password there is now, or whether the old one was wrong.
        let set = |old: &str, new: &str| {
            let [old, new] = [old, new].map(|w| Secret(w.into()));
            let command = Command::SetLock { old, new };
            assert!(handle_local(&store, &command, &updates).unwrap());
            match told.try_recv().unwrap() {
                UiUpdate::Lock(on) => Ok(on),
                UiUpdate::LockRefused { wrong, .. } => Err(wrong),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(set("", "anjing laut"), Ok(true));
        store.set_chat_locked("a", true).unwrap();
        assert_eq!(set("salah", ""), Err(true));
        assert_eq!(set("anjing laut", ""), Err(false));
        assert!(store.lock().unwrap().is_some());
        assert_eq!(set("anjing laut", "singa laut"), Ok(true), "changed");
        store.set_chat_locked("a", false).unwrap();
        assert_eq!(set("singa laut", ""), Ok(false));
        assert!(store.lock().unwrap().is_none());
    }
}
