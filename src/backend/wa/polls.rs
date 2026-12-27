//! Polls: making them, voting, and reading the votes of others.
use super::ingest::Vote;
use super::{Engine, From, Result, outbox};
use crate::model::{Kind, MessageKey};
use whatsapp_rust::Jid;
use whatsapp_rust::wacore::poll::{
    PollVoteCiphertext, compute_option_hash, decrypt_poll_vote_with_secret,
};

pub struct Made {
    pub chat: String,
    pub id: String,
    pub question: String,
    pub options: Vec<String>,
    pub many: bool,
    pub secret: Vec<u8>,
}

/// The names of the options that were voted for.
pub fn chosen(options: &[String], hashes: &[Vec<u8>]) -> Vec<String> {
    let voted = |name: &&String| hashes.iter().any(|h| *h == compute_option_hash(name));
    options.iter().filter(voted).cloned().collect()
}

impl Engine<'_> {
    pub fn create_poll(
        &mut self,
        chat: &str,
        question: String,
        options: Vec<String>,
        many: bool,
    ) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let Ok(to) = chat.parse::<Jid>() else {
            return Ok(());
        };
        if !self.connected_or_error() {
            return Ok(());
        }
        self.ask(move |client| async move {
            let most = if many { 0 } else { 1 };
            let made = client.polls().create(to, &question, &options, most).await;
            Some(match made {
                Ok(made) => From::PollMade(Made {
                    chat,
                    id: made.send_result().message_id.to_string(),
                    question,
                    options,
                    many,
                    secret: made.secret().as_bytes().to_vec(),
                }),
                Err(_) => From::Problem("Polling belum terkirim. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    /// Answers to it are read and given on the phone.
    pub fn create_event(&mut self, chat: &str, m: crate::model::Meeting) -> Result<()> {
        use whatsapp_rust::EventCreationParams;
        use whatsapp_rust::waproto::whatsapp as wa;
        let chat = self.store.canonical(chat)?;
        let Ok(to) = chat.parse::<Jid>() else {
            return Ok(());
        };
        if !self.may_post(&chat)? || !self.connected_or_error() {
            return Ok(());
        }
        let place = (!m.place.is_empty()).then(|| {
            let mut place = wa::message::LocationMessage::default();
            place.name = Some(m.place.clone());
            place
        });
        let body = super::cards::event(&m.name, false, Some(m.starts), &m.place, &m.about, "");
        self.ask(move |client| async move {
            let event = EventCreationParams::builder()
                .name(m.name)
                .maybe_description((!m.about.is_empty()).then_some(m.about))
                .start_time(m.starts)
                .maybe_location(place)
                .build();
            Some(match client.events().create(to, event).await {
                Ok(made) => From::Made(chat, made.send_result().message_id.to_string(), body),
                Err(_) => From::Problem("Acara belum terkirim. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    pub fn poll_made(&mut self, p: Made) -> Result<()> {
        let key = self.made(p.chat.clone(), p.id, Kind::Poll, p.question)?;
        self.store.add_poll(&key, &p.options, p.many, &p.secret)?;
        self.changed.insert(p.chat);
        Ok(())
    }

    pub fn vote(&mut self, target: MessageKey, options: Vec<String>) -> Result<()> {
        let key = self.current_key(target)?;
        let (Some((_, secret)), Some(m)) = (self.store.poll(&key)?, self.store.message(&key)?)
        else {
            return Ok(());
        };
        if secret.is_empty() {
            self.error("Suara untuk polling ini hanya bisa dikirim dari HP.");
            return Ok(());
        }
        let Ok(chat) = key.chat.parse::<Jid>() else {
            return Ok(());
        };
        if !self.connected_or_error() {
            return Ok(());
        }
        let creator = m.address.parse::<Jid>().ok().filter(|_| !key.from_me());
        let time = self.server_now();
        self.ask(move |client| async move {
            let creator = match creator {
                Some(creator) => creator,
                None => outbox::own_address(&client, &chat).await?,
            };
            let polls = client.polls();
            let sent = polls.vote_raw(chat, &key.id, &creator, &secret, &options);
            Some(match sent.await {
                Ok(_) => From::Voted(key, options, time),
                Err(_) => From::Problem("Suaramu belum terkirim. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    /// All ids a person may have voted under; empty means ourselves.
    fn addresses(&self, address: &str) -> Result<Vec<String>> {
        if address.is_empty() {
            return Ok(self.me.clone());
        }
        let mut all = vec![address.to_string(), self.store.canonical(address)?];
        all.extend(self.store.hidden_ids(&all[1])?);
        all.dedup();
        Ok(all)
    }

    /// Which ids were used is not said, but only the right ones decrypt.
    pub fn count_vote(&mut self, v: Vote) -> Result<()> {
        let sealed = PollVoteCiphertext {
            enc_payload: &v.payload,
            enc_iv: &v.iv,
        };
        let voters = self.addresses(&v.voter)?;
        for creator in self.addresses(&v.creator)? {
            for voter in &voters {
                let open =
                    decrypt_poll_vote_with_secret(sealed, &v.secret, &v.poll.id, &creator, voter);
                if let Ok(hashes) = open {
                    let voter = match v.voter.is_empty() {
                        true => String::new(),
                        false => self.store.canonical(&v.voter)?,
                    };
                    let options = chosen(&v.options, &hashes);
                    if self.store.vote(&v.poll, &voter, &options, v.time)? {
                        self.changed.insert(v.poll.chat);
                    }
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}
