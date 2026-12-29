//! Profile photos. Asked for only for people on screen, the newest wish first, a few at a
//! time and never more than so many in a minute. Those of groups are asked for together.
use super::{Client, From};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until};
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore_binary::JidExt as _;
use whatsapp_rust::{
    GroupProfilePictureOutcome, PictureType, ProfilePictureLookup, ProfilePictureRequest,
    ProfilePictureTarget, ProfilePictureType,
};

const AT_ONCE: usize = 4;
/// Between two questions; also how long to wait for others to ask with.
const PAUSE: Duration = Duration::from_millis(150);
/// Most questions in a minute, so that scrolling through a long list stays harmless.
const PER_MINUTE: usize = 120;
/// Groups in one question.
const GROUPS: usize = 100;
/// After an error. Doubles with each one that follows.
const LONG_PAUSE: Duration = Duration::from_secs(2);
const TRIES: u8 = 3;
const TIMEOUT: Duration = Duration::from_secs(30);

pub enum Found {
    /// The one we already have.
    Same,
    /// There is none, or we may not see it.
    Nothing,
    New {
        picture: String,
        jpeg: Vec<u8>,
    },
}

#[derive(Clone)]
pub struct Wanted {
    pub id: String,
    /// WhatsApp's id of the photo we have of them, if any.
    pub known: Option<String>,
    /// A group we share. Many show their photo only to those who know them, and this
    /// proves it for people who are not in the address book.
    pub common: Option<String>,
    /// Those are asked for in another way than groups.
    pub community: bool,
}
/// With how often it was tried.
type Tried = (Wanted, u8);

pub async fn run(
    client: Arc<Client>,
    mut wanted: UnboundedReceiver<Wanted>,
    inbox: UnboundedSender<From>,
) {
    // The next one is at the end. What fails goes to the front, so that it does not hold
    // up the rest.
    let mut waiting: VecDeque<Tried> = VecDeque::new();
    let mut working = JoinSet::new();
    let mut asked = Pace::default();
    let mut failures = 0;
    loop {
        tokio::select! {
            next = wanted.recv() => match next {
                Some(next) => {
                    if waiting.is_empty() {
                        asked.not_before(Instant::now() + PAUSE);
                    }
                    waiting.push_back((next, 1));
                }
                None => return,
            },
            Some(failed) = working.join_next() => {
                let failed: Vec<Tried> = failed.unwrap_or_default();
                if failed.is_empty() {
                    failures = 0;
                    continue;
                }
                // It can mean that we ask too often.
                asked.not_before(Instant::now() + LONG_PAUSE * (1 << failures.min(4)));
                failures += 1;
                for (next, tries) in failed {
                    if tries < TRIES {
                        waiting.push_front((next, tries + 1));
                    } else if inbox.send(From::Avatar(next.id, None)).is_err() {
                        return;
                    }
                }
            }
            () = sleep_until(asked.next), if !waiting.is_empty() && working.len() < AT_ONCE => {
                asked.now(Instant::now());
                let Some(next) = waiting.pop_back() else { continue };
                let together = |(w, tries): &Tried| *tries == 1 && !w.community && w.id.ends_with("@g.us");
                let (client, inbox) = (client.clone(), inbox.clone());
                if !together(&next) {
                    working.spawn(one(client, inbox, next));
                    continue;
                }
                let mut groups = vec![next];
                waiting.retain(|w| {
                    let taken = groups.len() < GROUPS && together(w);
                    if taken {
                        groups.push(w.clone());
                    }
                    !taken
                });
                working.spawn(many(client, inbox, groups));
            }
        }
    }
}

/// When the next question may be asked.
struct Pace {
    next: Instant,
    /// Those of the last minute.
    recent: VecDeque<Instant>,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            next: Instant::now(),
            recent: VecDeque::new(),
        }
    }
}

impl Pace {
    fn not_before(&mut self, time: Instant) {
        self.next = self.next.max(time);
    }

    fn now(&mut self, now: Instant) {
        self.recent.push_back(now);
        self.not_before(now + PAUSE);
        if self.recent.len() >= PER_MINUTE
            && let Some(first) = self.recent.pop_front()
        {
            self.not_before(first + Duration::from_secs(60));
        }
    }
}

/// Returns what failed.
async fn one(client: Arc<Client>, inbox: UnboundedSender<From>, next: Tried) -> Vec<Tried> {
    let kind = ProfilePictureType::Preview;
    match fetch(&client, &next.0, kind).await {
        None => vec![next],
        found => {
            let _ = inbox.send(From::Avatar(next.0.id, found));
            vec![]
        }
    }
}

/// The same for several groups with one question.
async fn many(client: Arc<Client>, inbox: UnboundedSender<From>, groups: Vec<Tried>) -> Vec<Tried> {
    let ids = groups.iter().filter_map(|g| g.0.id.parse().ok()).collect();
    let asked = client.groups();
    let answer = asked.get_profile_pictures(ids, PictureType::Preview);
    let Ok(Ok(answer)) = tokio::time::timeout(TIMEOUT, answer).await else {
        return groups;
    };
    let mut failed = vec![];
    let mut downloads = JoinSet::new();
    let turns = Arc::new(Semaphore::new(2 * AT_ONCE));
    for group in groups {
        let Wanted { id, known, .. } = &group.0;
        let outcome = answer
            .iter()
            .find(|p| super::ingest::id(&p.group_jid) == *id)
            .map(|p| p.outcome());
        let found = match outcome {
            Some(GroupProfilePictureOutcome::Unchanged) => Found::Same,
            Some(GroupProfilePictureOutcome::NotFound) => Found::Nothing,
            Some(GroupProfilePictureOutcome::Found { photo_id, .. })
                if photo_id.is_some() && photo_id == *known =>
            {
                Found::Same
            }
            Some(GroupProfilePictureOutcome::Found { url, photo_id, .. }) => {
                let (client, inbox, turns) = (client.clone(), inbox.clone(), turns.clone());
                downloads.spawn(async move {
                    let _turn = turns.acquire().await;
                    let Some(jpeg) = download(&client, url).await else {
                        return Some(group);
                    };
                    let picture = photo_id.unwrap_or_default();
                    let found = Some(Found::New { picture, jpeg });
                    let _ = inbox.send(From::Avatar(group.0.id, found));
                    None
                });
                continue;
            }
            _ => {
                failed.push(group);
                continue;
            }
        };
        let _ = inbox.send(From::Avatar(group.0.id, Some(found)));
    }
    while let Some(done) = downloads.join_next().await {
        failed.extend(done.ok().flatten());
    }
    failed
}

/// `None` if it could not be found out.
pub async fn fetch(client: &Client, wanted: &Wanted, kind: ProfilePictureType) -> Option<Found> {
    let jid = match wanted.id.parse::<Jid>() {
        Ok(jid) if jid.is_newsletter() => return channel(client, &jid, wanted).await,
        Ok(jid) => jid,
        Err(_) => return Some(Found::Nothing),
    };
    let common: Option<Jid> = wanted.common.as_ref().and_then(|c| c.parse().ok());
    let target = match jid.server {
        Server::Group if wanted.community => ProfilePictureTarget::Community(&jid),
        Server::Group => ProfilePictureTarget::Group(&jid),
        _ => ProfilePictureTarget::Contact(&jid),
    };
    let request = ProfilePictureRequest::new(target, kind)
        .existing_id(wanted.known.as_deref())
        .common_gid(common.as_ref());
    let pictures = client.pictures();
    let answer = tokio::time::timeout(TIMEOUT, pictures.lookup(request)).await;
    let picture = match answer.ok()?.ok()? {
        ProfilePictureLookup::Found(picture) => picture,
        ProfilePictureLookup::Unchanged => return Some(Found::Same),
        ProfilePictureLookup::NotFound | ProfilePictureLookup::NotAuthorized => {
            return Some(Found::Nothing);
        }
        _ => return None,
    };
    let jpeg = download(client, picture.url).await?;
    Some(Found::New {
        picture: picture.id,
        jpeg,
    })
}

/// A channel tells where its photo is with the rest about itself.
async fn channel(client: &Client, jid: &Jid, wanted: &Wanted) -> Option<Found> {
    let newsletters = client.newsletter();
    let about = tokio::time::timeout(TIMEOUT, newsletters.get_metadata(jid)).await;
    let about = about.ok()?.ok()?;
    let Some(path) = about.preview_url.or(about.picture_url) else {
        return Some(Found::Nothing);
    };
    // The path changes with the photo.
    if wanted.known.as_deref() == Some(path.as_str()) {
        return Some(Found::Same);
    }
    let mut jpeg = None;
    for host in ["https://pps.whatsapp.net", "https://mmg.whatsapp.net"] {
        if jpeg.is_none() && path.starts_with('/') {
            jpeg = download(client, format!("{host}{path}")).await;
        }
    }
    Some(Found::New {
        jpeg: jpeg?,
        picture: path,
    })
}

async fn download(client: &Client, url: String) -> Option<Vec<u8>> {
    if !from_whatsapp(&url) {
        return None;
    }
    let download = client.http_client().execute(HttpRequest::get(url));
    let file = tokio::time::timeout(TIMEOUT, download).await.ok()?.ok()?;
    (file.status_code == 200).then_some(file.body)
}

fn from_whatsapp(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    host.is_some_and(|h| h.ends_with(".whatsapp.net") && !h.contains(['@', ':', '\\']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_has_only_so_many_questions() {
        let (start, mut pace) = (Instant::now(), Pace::default());
        let (mut now, mut asked) = (start, 0);
        while now < start + Duration::from_secs(60) {
            pace.now(now);
            asked += 1;
            now = pace.next;
        }
        assert_eq!(asked, PER_MINUTE);
        assert!(now - start < Duration::from_secs(61));
    }

    #[test]
    fn photos_come_only_from_whatsapp() {
        for (url, ok) in [
            ("https://pps.whatsapp.net/v/t61.jpg?x=1", true),
            ("http://pps.whatsapp.net/a.jpg", false),
            ("https://pps.whatsapp.net.example.com/a.jpg", false),
            ("https://example.com/.whatsapp.net", false),
            ("https://evil.com:1@pps.whatsapp.net/a.jpg", false),
        ] {
            assert_eq!(super::from_whatsapp(url), ok, "{url}");
        }
    }
}
