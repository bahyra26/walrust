//! A look at a chat that stays unopened: nothing in it is marked as read, and nobody is told.
//! Small while the pointer rests on a chat, or to scroll through after Alt and a click.
use super::*;

/// How long the pointer has to rest.
const REST: std::time::Duration = std::time::Duration::from_millis(600);
/// Rows of the small one.
const FEW: usize = 6;

#[derive(Default)]
pub(super) struct Peek {
    /// Empty while nothing is looked at.
    pub(super) chat: String,
    /// Opened with a click, so it stays.
    pub(super) stays: bool,
    messages: Vec<Message>,
    /// Older ones are on their way, or there are none.
    blocked: bool,
    from_start: bool,
    /// The messages are here.
    loaded: bool,
    /// Those that were unread when it was opened.
    unread: u32,
    mark: Option<(Cursor, u32)>,
    /// The chat under the pointer, and how many there were.
    hovered: Option<String>,
    turn: u32,
}

impl State {
    pub(super) fn hover_chat(&mut self, id: &str, on: bool, y: f32) {
        if !on {
            // Without an id: whatever it was, it has moved away.
            if id.is_empty() || self.peek.hovered.as_deref() == Some(id) {
                self.leave_hovered();
            }
            return;
        }
        self.leave_hovered();
        if self.peek.stays || self.guard.locked {
            return;
        }
        // A click with Alt opens it there too.
        self.bridge(|b| b.set_peek_y(y));
        if !self.settings.peek || !self.focused_or_test() {
            return;
        }
        self.peek.hovered = Some(id.into());
        self.peek.turn = self.peek.turn.wrapping_add(1);
        let (queue, turn) = (self.queue.clone(), self.peek.turn);
        slint::Timer::single_shot(REST, move || queue.send(UiUpdate::Rested(turn)));
    }

    /// The test run has no real window that could have the focus.
    fn focused_or_test(&self) -> bool {
        self.focused || self.tray.is_none()
    }

    pub(super) fn leave_hovered(&mut self) {
        self.peek.hovered = None;
        if !self.peek.stays {
            self.close_peek();
        }
    }

    pub(super) fn rested(&mut self, turn: u32) {
        if turn == self.peek.turn
            && !self.peek.stays
            && !self.guard.locked
            && let Some(id) = self.peek.hovered.clone()
            // It is seen anyway.
            && id != self.current
        {
            self.open_peek(&id, false);
        }
    }

    pub(super) fn open_peek(&mut self, id: &str, stays: bool) {
        let Some(chat) = self.chats.iter().find(|c| c.id == id) else {
            return;
        };
        let (name, face) = (chat.name.clone(), view::chat_face(chat));
        self.peek = Peek {
            chat: id.into(),
            stays,
            blocked: true,
            unread: chat.unread,
            hovered: self.peek.hovered.take(),
            turn: self.peek.turn,
            ..Peek::default()
        };
        self.bridge(|b| {
            b.set_peek_rows(ModelRc::default());
            b.set_peek_id(id.into());
            b.set_peek_name(name.into());
            b.set_peek_initials(face.into());
            b.set_peek_tint(view::tint(id));
            b.set_peek_loading(true);
            b.set_peek_pinned(stays);
            // The small one appears together with what it shows.
            b.set_peek_open(stays);
        });
        self.show_peek_mark();
        self.load_peek(None);
    }

    fn load_peek(&self, before: Option<Cursor>) {
        let chat = self.peek.chat.clone();
        self.send(Command::Peek { chat, before });
    }

    pub(super) fn peeked(&mut self, chat: &str, before: Option<Cursor>, page: Vec<Message>) {
        if self.peek.chat != chat {
            return;
        }
        let more = page.len() >= crate::store::PAGE as usize;
        let first = !std::mem::replace(&mut self.peek.loaded, true);
        let peek = &mut self.peek;
        if before.is_some() {
            let mut page = page;
            page.append(&mut peek.messages);
            peek.messages = page;
        } else {
            updates::merge_newest(&mut peek.messages, None, page);
        }
        if first || before.is_some() {
            peek.blocked = !more;
            peek.from_start = !more && !view::is_channel(chat);
        }
        if first && peek.unread > 0 {
            let others = peek.messages.iter().rev().filter(|m| !m.key.from_me());
            let oldest = others.take(peek.unread as usize).last();
            peek.mark = oldest.map(|m| (m.cursor, peek.unread));
        }
        self.show_peek();
        self.bridge(|b| {
            b.set_peek_loading(false);
            b.set_peek_open(true);
            if first {
                b.set_peek_shown(b.get_peek_shown().wrapping_add(1));
            }
        });
    }

    fn show_peek(&self) {
        let peek = &self.peek;
        let group = self.chats.iter().any(|c| c.id == peek.chat && c.is_group);
        let marks = view::Marks {
            unread: peek.mark,
            from_start: peek.from_start && peek.stays,
            ..Default::default()
        };
        let now = chrono::Local::now();
        let (mut rows, _) = view::message_rows(&peek.messages, group, &marks, &now);
        if !peek.stays {
            rows.drain(..rows.len().saturating_sub(FEW));
        }
        self.bridge(|b| {
            updates::keep_lists(&b.get_peek_rows(), &mut rows);
            replace(b.get_peek_rows(), rows, |m| b.set_peek_rows(m));
        });
    }

    pub(super) fn older_peeked(&mut self) {
        if self.peek.blocked {
            return;
        }
        if let Some(first) = self.peek.messages.first().map(|m| m.cursor) {
            self.peek.blocked = true;
            self.load_peek(Some(first));
        }
    }

    /// Something in these chats is new.
    pub(super) fn refresh_peek(&self, chats: &[String]) {
        if !self.peek.chat.is_empty() && chats.contains(&self.peek.chat) {
            self.load_peek(None);
        }
    }

    pub(super) fn show_peek_mark(&self) {
        let chat = self.chats.iter().find(|c| c.id == self.peek.chat);
        let waits = chat.is_some_and(|c| c.unread > 0 || c.marked);
        self.bridge(|b| b.set_peek_unread(waits));
    }

    /// Only here is the sender told, because the user asks for it.
    pub(super) fn mark_peeked(&self) {
        let id = self.peek.chat.clone();
        let Some(chat) = self.chats.iter().find(|c| c.id == id) else {
            return;
        };
        let (unread, marked) = (chat.unread > 0, chat.marked);
        if unread {
            self.send(Command::MarkRead { chat: id.clone() });
        }
        if marked || !unread {
            let action = model::ChatAction::Unread(!marked);
            self.send(Command::Chat { chat: id, action });
        }
    }

    pub(super) fn open_peeked(&mut self) {
        let id = self.peek.chat.clone();
        self.close_peek();
        self.open(&id, None);
    }

    pub(super) fn close_peek(&mut self) {
        if self.peek.chat.is_empty() {
            return;
        }
        let stayed = self.peek.stays;
        self.peek = Peek {
            hovered: self.peek.hovered.take(),
            turn: self.peek.turn,
            ..Peek::default()
        };
        self.bridge(|b| {
            b.set_peek_open(false);
            b.set_peek_pinned(false);
            b.set_peek_rows(ModelRc::default());
        });
        if stayed {
            self.focus_back();
        }
    }
}
