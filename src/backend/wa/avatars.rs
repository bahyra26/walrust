//! Profile photos. Asked for one at a time and only for people on screen, so that a long
//! chat list does not turn into hundreds of requests.
use super::{Client, From};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore_binary::JidExt as _;
use whatsapp_rust::{
    ProfilePictureLookup, ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType,
};

const PAUSE: Duration = Duration::from_millis(250);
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

/// Someone's id, and WhatsApp's id of the photo we have of them, if any.
pub type Wanted = (String, Option<String>);

pub async fn run(
    client: Arc<Client>,
    mut wanted: UnboundedReceiver<Wanted>,
    inbox: UnboundedSender<From>,
) {
    // With how often each was tried. What fails goes to the back, so that it does not
    // hold up the rest.
    let mut waiting = VecDeque::new();
    let mut failures = 0;
    loop {
        while let Ok(next) = wanted.try_recv() {
            waiting.push_back((next, 1));
        }
        let ((id, known), tries) = match waiting.pop_front() {
            Some(next) => next,
            None => match wanted.recv().await {
                Some(next) => (next, 1),
                None => return,
            },
        };
        let kind = ProfilePictureType::Preview;
        let found = fetch(&client, &id, kind, known.as_deref()).await;
        let mut pause = PAUSE;
        if found.is_some() {
            failures = 0;
        } else {
            // It can mean that we ask too often.
            pause = LONG_PAUSE * (1 << failures.min(4));
            failures += 1;
        }
        if found.is_none() && tries < TRIES {
            waiting.push_back(((id, known), tries + 1));
        } else if inbox.send(From::Avatar(id, found)).is_err() {
            return;
        }
        tokio::time::sleep(pause).await;
    }
}

/// `None` if it could not be found out.
pub async fn fetch(
    client: &Client,
    id: &str,
    kind: ProfilePictureType,
    known: Option<&str>,
) -> Option<Found> {
    let jid = match id.parse::<Jid>() {
        Ok(jid) if !jid.is_newsletter() => jid,
        _ => return Some(Found::Nothing),
    };
    let target = match jid.server {
        Server::Group => ProfilePictureTarget::Group(&jid),
        _ => ProfilePictureTarget::Contact(&jid),
    };
    let request = ProfilePictureRequest::new(target, kind).existing_id(known);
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
    if !from_whatsapp(&picture.url) {
        return None;
    }
    let download = client.http_client().execute(HttpRequest::get(picture.url));
    let file = tokio::time::timeout(TIMEOUT, download).await.ok()?.ok()?;
    (file.status_code == 200).then_some(Found::New {
        picture: picture.id,
        jpeg: file.body,
    })
}

fn from_whatsapp(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    host.is_some_and(|h| h.ends_with(".whatsapp.net") && !h.contains(['@', ':', '\\']))
}

#[cfg(test)]
mod tests {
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
