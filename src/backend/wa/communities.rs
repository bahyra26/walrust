//! Communities: several groups under one roof.
use super::*;
use crate::model::{Branch, Community};
use whatsapp_rust::{CreateCommunityOptions, GroupHierarchy, SubgroupKind};

/// What a group is to a community, as it is stored.
pub(super) fn place_in(hierarchy: &GroupHierarchy) -> (String, Community) {
    match hierarchy {
        GroupHierarchy::Community => (String::new(), Community::Itself),
        GroupHierarchy::Subgroup { parent, kind } => (
            ingest::id(parent),
            match kind {
                SubgroupKind::Announcement => Community::News,
                _ => Community::None,
            },
        ),
        _ => (String::new(), Community::None),
    }
}

impl Engine<'_> {
    /// Names, sizes and communities of all groups we are in.
    pub(super) fn load_groups(&self) {
        self.ask(|client| async move {
            let groups = client.groups().list_participating().await.ok()?;
            let groups = groups.into_iter().map(|g| {
                let (parent, community) = place_in(&g.hierarchy);
                Joined {
                    id: ingest::id(&g.id),
                    name: g.subject.unwrap_or_default(),
                    members: g.participant_count,
                    parent,
                    community,
                }
            });
            Some(From::Groups(groups.collect()))
        });
    }

    pub(super) fn groups(&mut self, groups: Vec<Joined>) -> Result<()> {
        self.store.batch(|s| {
            groups.iter().try_for_each(|g| {
                s.upsert_chat(&g.id, &g.name, true)?;
                s.set_community(&g.id, &g.parent, g.community)?;
                g.members.map_or(Ok(()), |n| s.set_members(&g.id, n))
            })
        })?;
        self.changed.extend(groups.into_iter().map(|g| g.id));
        self.listed = Some(Instant::now());
        // The list does not tell who is in them.
        for group in self.store.groups_to_count()? {
            self.ask_about(group);
        }
        Ok(())
    }

    pub(super) fn load_community(&self, id: String) -> Result<()> {
        let (true, Ok(jid)) = (self.online, id.parse::<Jid>()) else {
            // The groups we are in are known anyway.
            return self.branches(id, String::new(), vec![]);
        };
        self.ask(|client| async move {
            let community = client.community();
            let groups = client.groups();
            let (found, about) =
                tokio::join!(community.get_subgroups(&jid), groups.fetch_metadata(&jid));
            let Ok(found) = found else {
                return Some(From::Problem(
                    "Komunitas ini belum bisa dibuka. Coba lagi.".into(),
                ));
            };
            let branches = found.into_iter().filter(|g| !g.is_hidden_group);
            let branches = branches.map(|g| Branch {
                id: ingest::id(&g.id),
                name: g.subject,
                members: g.participant_count.unwrap_or(0),
                joined: false,
                news: g.is_default_sub_group,
            });
            let about = about.ok().and_then(|m| m.description).unwrap_or_default();
            Some(From::Branches(id, about, branches.collect()))
        });
        Ok(())
    }

    pub(super) fn branches(
        &self,
        id: String,
        about: String,
        mut groups: Vec<Branch>,
    ) -> Result<()> {
        for group in &mut groups {
            group.joined = self.store.has_chat(&group.id)?;
        }
        groups.sort_by_cached_key(|g| (!g.news, !g.joined, g.name.to_lowercase()));
        (self.updates)(UiUpdate::Community {
            name: self.store.chat_name(&id)?,
            id,
            about,
            groups,
        });
        Ok(())
    }

    pub(super) fn create_community(&self, name: String, about: String) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(|client| async move {
            let failed = || From::Problem("Komunitas belum bisa dibuat. Coba lagi.".into());
            let Ok(mut options) = CreateCommunityOptions::new(name.as_str()) else {
                return Some(failed());
            };
            if let Ok(about) = whatsapp_rust::GroupDescription::new(about.trim())
                && !about.as_str().is_empty()
            {
                options = options.with_description(about);
            }
            Some(match client.community().create(options).await {
                Ok(made) => From::CommunityMade(ingest::id(&made.metadata.id), name),
                Err(_) => failed(),
            })
        });
    }

    pub(super) fn community_made(&mut self, id: String, name: String) -> Result<()> {
        self.store.upsert_chat(&id, &name, true)?;
        self.store.set_community(&id, "", Community::Itself)?;
        self.changed.insert(id.clone());
        // WhatsApp makes its first groups along with it.
        self.load_groups();
        self.load_community(id)
    }

    /// Makes a group inside a community. Only its admins may, unless they allowed all.
    pub(super) fn add_branch(
        &mut self,
        community: String,
        name: String,
        people: Vec<String>,
    ) -> Result<()> {
        let (true, Ok(roof)) = (self.connected_or_error(), community.parse::<Jid>()) else {
            return Ok(());
        };
        let people: Vec<Jid> = people.iter().filter_map(|p| p.parse().ok()).collect();
        self.ask(|client| async move {
            let made = client.community();
            let made = made.create_subgroup(name.as_str(), &people, roof).await;
            Some(match made {
                Ok(made) => From::Joined(ingest::id(&made.metadata.id), name),
                Err(_) => From::Problem(
                    "Grup belum bisa dibuat. Mungkin hanya admin komunitas yang boleh.".into(),
                ),
            })
        });
        Ok(())
    }

    pub(super) fn join_branch(&self, community: String, id: String) {
        let parsed = (community.parse::<Jid>(), id.parse::<Jid>());
        let (true, (Ok(roof), Ok(group))) = (self.connected_or_error(), parsed) else {
            return;
        };
        self.ask(|client| async move {
            Some(match client.community().join_subgroup(roof, group).await {
                Ok(joined) => {
                    let name = joined.subject.map(|s| s.to_string()).unwrap_or_default();
                    From::Joined(id, name)
                }
                Err(_) => From::Problem("Belum bisa bergabung ke grup ini. Coba lagi.".into()),
            })
        });
    }
}
