//! Sending contacts, and messages that WhatsApp accepted before they were stored here.
use super::*;
use whatsapp_rust::waproto::protobuf::MessageField;

/// A contact as phones write it into messages.
fn vcard(name: &str, number: &str) -> String {
    let mut safe = String::new();
    for c in name.chars().filter(|c| !c.is_control()) {
        if matches!(c, '\\' | ',' | ';') {
            safe.push('\\');
        }
        safe.push(c);
    }
    format!(
        "BEGIN:VCARD\nVERSION:3.0\nN:;{safe};;;\nFN:{safe}\n\
         item1.TEL;waid={number}:+{number}\nitem1.X-ABLabel:Ponsel\nEND:VCARD"
    )
}

pub(super) fn message(person: &Mention) -> Option<wa::Message> {
    let number = crate::view::number(&person.address);
    let mut contact = wa::message::ContactMessage::default();
    contact.display_name = Some(person.name.clone());
    contact.vcard = Some(vcard(&person.name, number.strip_prefix('+')?));
    let mut message = wa::Message::default();
    message.contact_message = MessageField::some(contact);
    Some(message)
}

impl Engine<'_> {
    pub(super) fn send_contacts(&mut self, chat: &str, people: Vec<Mention>) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let (true, Ok(to)) = (self.connected_or_error(), chat.parse::<Jid>()) else {
            return Ok(());
        };
        let Some(n) = &self.network else {
            return Ok(());
        };
        let (client, inbox) = (n.client.clone(), n.inbox.clone());
        tokio::spawn(async move {
            for person in people {
                let Some(message) = message(&person) else {
                    continue;
                };
                let body = cards::card(&message).unwrap_or_default();
                let answer = match client.send(SendRequest::new(&to, message)).await {
                    Ok(sent) => From::Made(chat.clone(), sent.message_id.to_string(), body),
                    Err(_) => From::Problem("Kontak belum terkirim. Coba lagi.".into()),
                };
                if inbox.send(answer).is_err() {
                    return;
                }
            }
        });
        Ok(())
    }

    /// Stores a message of ours that is already sent.
    pub(super) fn made(
        &mut self,
        chat: String,
        id: String,
        kind: Kind,
        body: String,
    ) -> Result<MessageKey> {
        let expiration = self.store.expiration(&chat)?;
        let timestamp = self.server_now().max(self.store.newest(&chat)?);
        let key = MessageKey {
            chat: chat.clone(),
            sender: String::new(),
            id,
        };
        self.store.insert_message(&NewMessage {
            key: key.clone(),
            timestamp,
            kind,
            body,
            quoted_id: None,
            status: Status::Sent,
            address: String::new(),
            mentions: vec![],
            forwarded: false,
            expires_at: (expiration > 0).then(|| timestamp + i64::from(expiration)),
            media: None,
        })?;
        self.changed.insert(chat);
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sent_contact_reads_like_a_received_one() {
        let person = |address: &str| Mention {
            address: address.into(),
            name: "Dina; Kos\n2".into(),
        };
        let sent = message(&person("62811@s.whatsapp.net")).unwrap();
        let card = sent.contact_message.vcard.as_deref().unwrap();
        assert!(card.contains("FN:Dina\\; Kos2\n") && card.lines().count() == 7);
        assert!(cards::card(&sent).unwrap().ends_with("+62811"));
        assert!(message(&person("7@lid")).is_none(), "no number to pass on");
    }
}
