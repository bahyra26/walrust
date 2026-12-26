//! The AI helper: only for what the user points at, and only with their own key.
use super::*;
use crate::ai;
use crate::lang::t;
use crate::model::{Secret, Wish};
use crate::say;

impl Engine<'_> {
    pub(super) fn load_ai(&mut self) {
        self.ai_key = ai::load_key(&self.home);
        (self.updates)(UiUpdate::Ai(self.ai_key.is_some()));
    }

    pub(super) fn save_ai_key(&mut self, key: Secret) {
        match ai::save_key(&self.home, &key) {
            Ok(()) => self.load_ai(),
            Err(e) => self.error(&say!("API key tidak bisa disimpan: {e}", e)),
        }
    }

    pub(super) fn ask_ai(&mut self, row: i64, wish: Wish) -> Result<()> {
        let to = self.store.settings()?.language;
        let message = self.store.message_at(row)?;
        let question = message.filter(|m| !m.revoked).map(|m| {
            let name = m.media.as_ref().map_or("", |f| &f.name);
            ai::about(wish, crate::view::caption(&m.body, name), to)
        });
        self.consult(question, move |text| UiUpdate::Answer { row, text });
        Ok(())
    }

    pub(super) fn digest(&mut self, chat: String, count: u32) -> Result<()> {
        let to = self.store.settings()?.language;
        let messages = self
            .store
            .messages(&self.store.canonical(&chat)?, None, count)?;
        let question = ai::digest(&messages, to);
        self.consult(question, move |text| UiUpdate::Digest {
            chat: chat.clone(),
            text,
        });
        Ok(())
    }

    fn consult(
        &self,
        question: Option<ai::Question>,
        tell: impl Fn(Option<String>) -> UiUpdate + Send + 'static,
    ) {
        let (Some(key), Some(question)) = (self.ai_key.clone(), question) else {
            return (self.updates)(tell(None));
        };
        self.ask(|_| async move {
            let work = tokio::task::spawn_blocking(move || ai::ask(&key, &question));
            let answer = work
                .await
                .unwrap_or_else(|_| Err(t("Bantuan AI gagal.").into()));
            Some(From::Told(match answer {
                Ok(text) => vec![tell(Some(text))],
                Err(problem) => vec![tell(None), UiUpdate::Error(problem)],
            }))
        });
    }
}
