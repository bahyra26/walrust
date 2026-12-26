pub mod demo;
pub mod wa;

use crate::model::{Command, STATUS, UiUpdate};
use crate::store::{MOST, PAGE, Store};
use tokio::sync::mpsc::UnboundedReceiver;

/// Delivers an update to the UI; must be callable from the backend's thread.
pub type Updates = Box<dyn Fn(UiUpdate) + Send>;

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
        Command::LoadStickers => updates(UiUpdate::Stickers(store.stickers()?)),
        Command::LoadStarred => updates(UiUpdate::Starred(store.starred()?)),
        Command::LoadShared { chat } => updates(UiUpdate::Shared(store.shared(chat)?)),
        Command::FindPeople { query } => updates(UiUpdate::People(store.find_people(query)?)),
        Command::SaveDraft { chat, text } => store.set_draft(chat, text)?,
        _ => return Ok(false),
    }
    Ok(true)
}
