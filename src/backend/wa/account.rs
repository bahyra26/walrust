//! Our own profile, who may see it, and the people we blocked.
use super::{Engine, From, Result, ingest};
use crate::model::{Audience, Mention, PrivacyItem, UiUpdate};
use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory, PrivacyValue};
use whatsapp_rust::{Jid, PushNameOutcome};

const FAILED: &str = "WhatsApp belum menerima perubahan ini. Coba lagi.";

pub struct Account {
    about: String,
    items: Vec<(PrivacyItem, Audience)>,
    blocked: Vec<Jid>,
}

fn category(item: PrivacyItem) -> PrivacyCategory {
    match item {
        PrivacyItem::LastSeen => PrivacyCategory::Last,
        PrivacyItem::Photo => PrivacyCategory::Profile,
        PrivacyItem::About => PrivacyCategory::Status,
        PrivacyItem::Groups => PrivacyCategory::GroupAdd,
        PrivacyItem::ReadReceipts => PrivacyCategory::ReadReceipts,
    }
}

/// `None` for a choice we do not know, which is then not shown.
fn audience(value: &PrivacyValue) -> Option<Audience> {
    Some(match value {
        PrivacyValue::All => Audience::Everyone,
        PrivacyValue::Contacts => Audience::Contacts,
        PrivacyValue::ContactBlacklist => Audience::Except,
        PrivacyValue::None => Audience::Nobody,
        _ => return None,
    })
}

impl Engine<'_> {
    pub fn load_account(&self) {
        self.ask(|client| async move {
            let own = client.pn()?.to_non_ad();
            let (settings, people, blocked) = tokio::join!(
                client.fetch_privacy_settings(),
                async {
                    let contacts = client.contacts();
                    contacts.get_user_info(std::slice::from_ref(&own)).await
                },
                async { client.blocking().get_blocklist().await },
            );
            let Ok(settings) = settings else {
                return Some(From::Problem(
                    "Pengaturan privasi belum bisa dimuat. Coba lagi.".into(),
                ));
            };
            let items = PrivacyItem::ALL.into_iter().filter_map(|item| {
                let value = settings.get_value(&category(item))?;
                Some((item, audience(value)?))
            });
            let me = people.ok().and_then(|all| all.into_values().next());
            Some(From::Account(Account {
                about: me.and_then(|me| me.status).unwrap_or_default(),
                items: items.collect(),
                blocked: blocked
                    .map(|all| all.into_iter().map(|b| b.jid).collect())
                    .unwrap_or_default(),
            }))
        });
    }

    /// Our about and username. Neither is told by itself when the connection begins.
    pub fn load_profile(&self) {
        self.ask(|client| async move {
            let own = client.pn()?.to_non_ad();
            let (contacts, mex) = (client.contacts(), client.mex());
            let (people, username) = tokio::join!(
                contacts.get_user_info(std::slice::from_ref(&own)),
                mex.get_username(),
            );
            let me = people.ok().and_then(|all| all.into_values().next());
            Some(From::Profile {
                about: me.map(|me| me.status.unwrap_or_default()),
                // Empty when there is none; unknown when it could not be asked.
                username: username
                    .ok()
                    .map(|u| u.and_then(|u| u.username).unwrap_or_default()),
            })
        });
    }

    pub fn show_account(&self, a: Account) -> Result<()> {
        let blocked = a.blocked.iter().map(|jid| {
            let address = self.store.canonical(&ingest::id(jid))?;
            let name = self.store.person_name(&address)?;
            Ok(Mention { address, name })
        });
        (self.updates)(UiUpdate::Privacy {
            about: a.about,
            items: a.items,
            blocked: blocked.collect::<Result<_>>()?,
        });
        Ok(())
    }

    pub fn set_privacy(&self, item: PrivacyItem, who: Audience) {
        let value = match who {
            Audience::Everyone => PrivacyValue::All,
            Audience::Contacts => PrivacyValue::Contacts,
            Audience::Nobody => PrivacyValue::None,
            // Its list of people is kept on the phone.
            Audience::Except => return,
        };
        if self.connected_or_error() {
            self.ask(move |client| async move {
                let set = client.set_privacy_setting(category(item), value).await;
                Some(match set {
                    Ok(_) => From::AccountChanged,
                    Err(_) => From::Problem(FAILED.into()),
                })
            });
        }
    }

    pub fn save_name(&self, name: String) {
        if self.connected_or_error() {
            self.ask(|client| async move {
                Some(match client.profile().set_push_name(&name).await {
                    Ok(outcome) => {
                        // The phone learns of it on another way, which may not be ready yet.
                        if matches!(outcome, PushNameOutcome::SyncPending { .. }) {
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                            let _ = client.profile().sync_push_name(&name).await;
                        }
                        From::Named(name)
                    }
                    Err(_) => From::Problem(FAILED.into()),
                })
            });
        }
    }

    pub fn save_about(&self, about: String) {
        if self.connected_or_error() {
            self.ask(|client| async move {
                Some(match client.profile().set_status_text(&about).await {
                    Ok(()) => From::AccountChanged,
                    Err(_) => From::Problem(FAILED.into()),
                })
            });
        }
    }

    /// Of a group, or our own; `None` instead of a file removes it.
    pub fn save_photo(&self, group: Option<String>, file: Option<std::path::PathBuf>) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(|client| async move {
            let jpeg = match file {
                Some(file) => {
                    let work = move || crate::media::profile_photo(&file);
                    match tokio::task::spawn_blocking(work).await.ok()? {
                        Ok(jpeg) => Some(jpeg),
                        Err(problem) => return Some(From::Problem(problem)),
                    }
                }
                None => None,
            };
            let to = match &group {
                Some(group) => Some(group.parse::<Jid>().ok()?),
                None => None,
            };
            let done = match (to, jpeg) {
                (Some(to), Some(jpeg)) => {
                    let set = client.groups().set_profile_picture(to, jpeg).await;
                    set.is_ok()
                }
                (Some(to), None) => client.groups().remove_profile_picture(to).await.is_ok(),
                (None, Some(jpeg)) => client.profile().set_profile_picture(jpeg).await.is_ok(),
                (None, None) => client.profile().remove_profile_picture().await.is_ok(),
            };
            Some(match done {
                true => From::PhotoSaved(group),
                false => From::Problem(FAILED.into()),
            })
        });
    }

    pub fn photo_saved(&mut self, group: Option<String>) -> Result<()> {
        let Some(id) = group.or_else(|| self.me.first().cloned()) else {
            return Ok(());
        };
        let id = self.store.canonical(&id)?;
        self.asked.remove(&format!("avatar {id}"));
        self.want_avatar(id)
    }

    pub fn named(&mut self, name: &str) -> Result<()> {
        if let Some(me) = self.me.first() {
            self.store.set_push_name(me, name)?;
        }
        self.show_me()
    }
}
