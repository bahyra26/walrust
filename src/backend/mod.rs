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
        Command::FindPeople { query } => updates(UiUpdate::People(store.find_people(query)?)),
        Command::LoadLock => updates(UiUpdate::Lock(store.lock()?.is_some())),
        Command::Unlock(word) => {
            let right = store.lock()?.is_none_or(|p| lock::fits(&word.0, &p));
            updates(UiUpdate::Unlocked(right));
        }
        Command::SetLock { old, new } => {
            if store.lock()?.is_some_and(|p| !lock::fits(&old.0, &p)) {
                updates(UiUpdate::Error(t("Kata sandi lama tidak cocok.").into()));
                return Ok(true);
            }
            let proof = (!new.0.is_empty()).then(|| lock::proof(&new.0));
            store.set_lock(proof.as_deref())?;
            updates(UiUpdate::Lock(proof.is_some()));
        }
        Command::SaveDraft { chat, text } => store.set_draft(chat, text)?,
        _ => return Ok(false),
    }
    Ok(true)
}
