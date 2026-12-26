//! Groups: making, joining and changing them.
use super::*;

impl Engine<'_> {
    pub(super) fn fetch_group(&self, group: &str) {
        if let Ok(jid) = group.parse::<Jid>() {
            self.ask(|client| async move {
                let found = client.groups().fetch_metadata(&jid).await.ok()?;
                Some(From::Group(Box::new(found)))
            });
        }
    }

    pub(super) fn group(&mut self, group: whatsapp_rust::GroupMetadata) -> Result<()> {
        let chat = ingest::id(&group.id);
        let name = group.subject.as_deref().unwrap_or_default();
        self.ingest(|i| {
            i.store.upsert_chat(&chat, name, true)?;
            i.store
                .set_members(&chat, group.participants.len() as u32)?;
            let (parent, community) = communities::place_in(&group.hierarchy());
            i.store.set_community(&chat, &parent, community)?;
            for p in &group.participants {
                for alias in [&p.phone_number, &p.lid].into_iter().flatten() {
                    i.link(&p.jid, alias)?;
                }
            }
            for p in &group.participants {
                let shown = p.details.as_ref().and_then(|d| d.display_name.as_deref());
                // For people without a name WhatsApp shows part of their number there.
                let named = shown.filter(|n| n.chars().any(char::is_alphabetic));
                let id = i.store.canonical(&ingest::id(&p.jid))?;
                if let Some(name) = named
                    && !i.store.has_name(&id)?
                {
                    i.store.set_push_name(&id, name)?;
                }
            }
            let mut admins = Vec::new();
            for p in group.participants.iter().filter(|p| p.is_admin()) {
                admins.push(i.store.canonical(&ingest::id(&p.jid))?);
            }
            i.store.set_admins(&chat, &admins)?;
            i.effects.changed.insert(chat.clone());
            Ok(())
        })?;
        let mut members = Vec::new();
        for p in &group.participants {
            let address = ingest::id(&p.jid);
            if !self.is_me(&address)? {
                let name = self.store.person_name(&address)?;
                members.push(Mention { address, name });
            }
        }
        members.sort_by_cached_key(|m| m.name.to_lowercase());
        (self.updates)(UiUpdate::Members { chat, members });
        Ok(())
    }

    pub(super) fn join_group(&self, code: String) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(|client| async move {
            use whatsapp_rust::JoinGroupResult::{Joined, PendingApproval};
            let groups = client.groups();
            let name = groups.get_invite_info(&code).await.ok();
            let name = name.and_then(|g| g.subject).unwrap_or_default();
            Some(match groups.join_with_invite_code(&code).await {
                Ok(Joined(jid)) => From::Joined(ingest::id(&jid), name),
                Ok(PendingApproval(_)) => {
                    From::Problem("Permintaan bergabung terkirim. Tunggu disetujui admin.".into())
                }
                Err(_) => From::Problem("Link undangan ini tidak bisa dipakai.".into()),
            })
        });
    }

    pub(super) fn follow_channel(&self, code: String) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(|client| async move {
            let channels = client.newsletter();
            let code = code.split(['/', '?']).next().unwrap_or_default();
            let found = channels.get_metadata_by_invite(code).await.ok();
            if let Some(c) = found
                && channels.join(&c.jid).await.is_ok()
            {
                return Some(From::Joined(ingest::id(&c.jid), c.name));
            }
            Some(From::Problem("Saluran ini tidak bisa diikuti.".into()))
        });
    }

    pub(super) fn create_group(&self, name: String, people: Vec<String>) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(|client| async move {
            let mut options = whatsapp_rust::GroupCreateOptions::new(name.as_str());
            let people = people.iter().filter_map(|p| p.parse().ok());
            options.participants = people
                .map(whatsapp_rust::GroupParticipantOptions::new)
                .collect();
            Some(match client.groups().create_group(options).await {
                Ok(made) => From::Joined(ingest::id(&made.metadata.id), name),
                Err(_) => From::Problem("Grup belum bisa dibuat. Coba lagi.".into()),
            })
        });
    }

    pub(super) fn load_invite(&self, chat: &str) {
        let (true, Ok(jid)) = (self.connected_or_error(), chat.parse::<Jid>()) else {
            return;
        };
        self.ask(|client| async move {
            Some(match client.groups().get_invite_link(jid, false).await {
                Ok(link) => From::Invite(link),
                Err(_) => From::Problem(
                    "Link undangan tidak bisa diambil. Mungkin hanya admin yang boleh.".into(),
                ),
            })
        });
    }
}

pub(super) async fn change_group(client: &Client, group: &Jid, change: &ChatAction) -> bool {
    let groups = client.groups();
    let people = |ids: &[String]| -> Vec<Jid> {
        let ids = ids.iter().filter_map(|id| id.parse().ok());
        ids.collect()
    };
    let one = std::slice::from_ref::<String>;
    let done = match change {
        ChatAction::Rename(name) => {
            let Ok(name) = whatsapp_rust::GroupSubject::new(name) else {
                return false;
            };
            return groups.set_subject(group, name).await.is_ok();
        }
        ChatAction::Describe(text) => {
            let text = match text.as_str() {
                "" => None,
                text => match whatsapp_rust::GroupDescription::new(text) {
                    Ok(text) => Some(text),
                    Err(_) => return false,
                },
            };
            let before = whatsapp_rust::PreviousDescription::Resolve;
            return groups.set_description(group, text, before).await.is_ok();
        }
        ChatAction::Add(ids) => groups.add_participants(group, &people(ids)).await,
        ChatAction::Remove(id) => groups.remove_participants(group, &people(one(id))).await,
        ChatAction::Admin(id, true) => {
            let people = people(one(id));
            groups.promote_participants(group, &people).await
        }
        ChatAction::Admin(id, false) => groups.demote_participants(group, &people(one(id))).await,
        _ => return false,
    };
    // Every person is answered for separately.
    done.is_ok_and(|all| all.iter().any(|p| p.error.is_none()))
}
