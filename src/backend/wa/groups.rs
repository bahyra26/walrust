//! Groups: making, joining and changing them.
use super::*;
use crate::model::{MOST_FOR_EVERYONE, Rule, Rules};
use whatsapp_rust::{MemberAddMode, MembershipApprovalMode};

/// Groups in one question, and how long to wait before the next.
const REGROUP: usize = 50;
const REGROUP_PAUSE: Duration = Duration::from_secs(2);

impl Engine<'_> {
    pub(super) fn fetch_group(&self, group: &str) {
        if let Ok(jid) = group.parse::<Jid>() {
            self.ask(|client| async move {
                let found = client.groups().fetch_metadata(&jid).await.ok()?;
                Some(From::Group(Box::new(found)))
            });
        }
    }

    /// Asks about a group soon, together with others: a big one can change many times in
    /// a minute.
    pub(super) fn ask_about(&mut self, group: String) {
        if self.regroup.is_empty() {
            self.regroup_at = self.regroup_at.max(Instant::now() + REGROUP_PAUSE);
        }
        self.regroup.insert(group);
    }

    pub(super) fn fetch_groups(&mut self) {
        let mut ids = vec![];
        while ids.len() < REGROUP
            && let Some(group) = self.regroup.pop_first()
        {
            ids.extend(group.parse::<Jid>().ok());
        }
        self.regroup_at = Instant::now() + REGROUP_PAUSE;
        self.ask(|client| async move {
            use whatsapp_rust::GroupMetadataResult as Told;
            let found = client.groups().fetch_metadata_batch(&ids).await.ok()?;
            let (mut groups, mut sizes) = (vec![], vec![]);
            for told in found {
                match told {
                    Told::Found(group) => groups.push(*group),
                    Told::Truncated {
                        id,
                        participant_count,
                    } => sizes.push((ingest::id(&id), participant_count)),
                    // We left it, or it is gone.
                    _ => {}
                }
            }
            Some(From::ManyGroups(groups, sizes))
        });
    }

    pub(super) fn groups_told(
        &mut self,
        groups: Vec<whatsapp_rust::GroupMetadata>,
        sizes: Vec<(String, u32)>,
    ) -> Result<()> {
        self.ingest(|i| {
            for (chat, count) in sizes {
                i.store.set_members(&chat, count)?;
            }
            groups.iter().try_for_each(|g| store_group(i, g))
        })?;
        for group in &groups {
            let chat = ingest::id(&group.id);
            if chat == self.open {
                self.show_members(&chat)?;
            }
            self.show_info(&chat)?;
        }
        Ok(())
    }

    /// Everybody but us in the group on screen, as far as they are known.
    pub(super) fn show_members(&self, chat: &str) -> Result<()> {
        let members = self.store.member_list(chat)?;
        if !members.is_empty() {
            (self.updates)(UiUpdate::Members {
                chat: chat.into(),
                members: to_mention(members),
            });
        }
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

    /// Who waits to be let in. Only admins are told.
    pub(super) fn load_requests(&self, chat: &str) -> Result<()> {
        let Ok(jid) = chat.parse::<Jid>() else {
            return Ok(());
        };
        let asked = self.store.rules(chat)?.approval && self.store.is_admin(chat)? == Some(true);
        if !self.online || !asked {
            (self.updates)(UiUpdate::Requests {
                chat: chat.into(),
                people: vec![],
            });
            return Ok(());
        }
        let chat = chat.to_string();
        self.ask(|client| async move {
            let found = client.groups().get_membership_requests(&jid).await.ok()?;
            let mut people = vec![];
            for request in found {
                let known = client.get_lid_pn_entry(&request.jid).await.ok().flatten();
                let number = known.map(|k| Jid::new(&*k.phone_number, Server::Pn));
                people.push((request.jid, number));
            }
            Some(From::Requests(chat, people))
        });
        Ok(())
    }

    pub(super) fn requests_told(
        &mut self,
        chat: String,
        people: Vec<(Jid, Option<Jid>)>,
    ) -> Result<()> {
        self.ingest(|i| {
            let mut known = people
                .iter()
                .filter_map(|(id, pn)| Some((id, pn.as_ref()?)));
            known.try_for_each(|(id, number)| i.link(id, number))
        })?;
        let member = |(jid, _): &(Jid, Option<Jid>)| {
            let id = ingest::id(jid);
            let person = self.store.canonical(&id)?;
            Ok(Member {
                name: self.store.person_name(&person)?,
                number: crate::view::number(&person),
                id,
                ..Default::default()
            })
        };
        let people = people.iter().map(member).collect::<Result<_>>()?;
        (self.updates)(UiUpdate::Requests { chat, people });
        Ok(())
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

/// The members as people to mention, without us.
pub(super) fn others(members: Vec<Member>) -> Vec<Mention> {
    let others = members.into_iter().filter(|m| !m.me);
    let mut others: Vec<_> = others
        .map(|m| Mention {
            address: m.id,
            name: m.name,
        })
        .collect();
    others.sort_by_cached_key(|m| crate::store::by_name(&m.name));
    others
}

/// Whom to offer after "@": everyone at once comes first, where WhatsApp allows that.
pub fn to_mention(members: Vec<Member>) -> Vec<Mention> {
    let small = members.len() <= MOST_FOR_EVERYONE;
    let all = members.iter().any(|m| m.me && (small || m.admin));
    let mut found = others(members);
    if all && !found.is_empty() {
        found.insert(0, Mention::everyone());
    }
    found
}

fn store_group(i: &mut Ingest, group: &whatsapp_rust::GroupMetadata) -> Result<()> {
    let chat = ingest::id(&group.id);
    let name = group.subject.as_deref().unwrap_or_default();
    i.store.upsert_chat(&chat, name, true)?;
    let (parent, community) = communities::place_in(&group.hierarchy());
    i.store.set_community(&chat, &parent, community)?;
    let about = group.description.as_deref().unwrap_or_default();
    i.store.set_about(&chat, about)?;
    let rules = Rules {
        locked: group.is_locked,
        quiet: group.is_announcement,
        approval: group.membership_approval,
        open: group.member_add_mode == Some(MemberAddMode::AllMemberAdd),
    };
    i.store.set_rules(&chat, rules)?;
    for p in &group.participants {
        for alias in [&p.phone_number, &p.lid].into_iter().flatten() {
            i.link(&p.jid, alias)?;
        }
    }
    let mut members = vec![];
    for p in &group.participants {
        let address = ingest::id(&p.jid);
        let shown = p.details.as_ref().and_then(|d| d.display_name.as_deref());
        // For people without a name WhatsApp shows part of their number there.
        let named = shown.filter(|n| n.chars().any(char::is_alphabetic));
        let id = i.store.canonical(&address)?;
        if let Some(name) = named
            && !i.store.has_name(&id)?
        {
            i.store.set_push_name(&id, name)?;
        }
        members.push(Member {
            id: address,
            admin: p.is_admin(),
            ..Default::default()
        });
    }
    i.store.set_member_list(&chat, &members)?;
    i.effects.changed.insert(chat);
    Ok(())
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
        ChatAction::Rule(rule, on) => {
            let done = match (rule, on) {
                (Rule::Locked, on) => groups.set_locked(group, *on).await,
                (Rule::Quiet, on) => groups.set_announce(group, *on).await,
                (Rule::Approval, true) => {
                    let mode = MembershipApprovalMode::On;
                    groups.set_membership_approval(group, mode).await
                }
                (Rule::Approval, false) => {
                    let mode = MembershipApprovalMode::Off;
                    groups.set_membership_approval(group, mode).await
                }
                (Rule::Open, true) => {
                    let mode = MemberAddMode::AllMemberAdd;
                    groups.set_member_add_mode(group, mode).await
                }
                (Rule::Open, false) => {
                    groups
                        .set_member_add_mode(group, MemberAddMode::AdminAdd)
                        .await
                }
            };
            return done.is_ok();
        }
        ChatAction::Admit(id, true) => {
            let people = people(one(id));
            groups.approve_membership_requests(group, &people).await
        }
        ChatAction::Admit(id, false) => {
            let people = people(one(id));
            groups.reject_membership_requests(group, &people).await
        }
        _ => return false,
    };
    // Every person is answered for separately.
    done.is_ok_and(|all| all.iter().any(|p| p.error.is_none()))
}
