//! Calls: tells about them, and takes part in voice calls with one person.
use super::{Engine, From, Result, Server, UiUpdate, ingest};
use crate::lang::t;
use crate::model::{Call, Kind, MessageKey, NewMessage, Outcome, PastCall, Stage, Status};
use crate::say;
use crate::voice::Line;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use whatsapp_rust::Jid;
use whatsapp_rust::async_channel::{Receiver, Sender};
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::voip::CallHandle;
use whatsapp_rust::wacore::voip_control::signaling::CallPhase;

/// How long the other side may take to answer.
const PATIENCE: Duration = Duration::from_secs(60);

/// A call that rings right now.
pub struct Ringing {
    chat: String,
    video: bool,
    /// What an answer refers to. Not for calls of a group.
    offer: Option<Box<IncomingCall>>,
}

/// What the microphone hears, and what is to be played.
type Ends = (Receiver<Vec<i16>>, Sender<Vec<i16>>);

/// The call we take part in. Dropping it turns the microphone off.
pub struct Talk {
    number: u64,
    shown: Call,
    /// `None` until WhatsApp took the call on.
    handle: Option<CallHandle>,
    mine: bool,
    /// When both could hear each other.
    began: Option<Instant>,
    _line: Line,
}

/// Someone else dealt with it: another device of ours, not the caller.
fn answered(reason: Option<&str>) -> bool {
    matches!(reason, Some("accepted_elsewhere" | "rejected_elsewhere"))
}

/// Also tells the other side.
fn end(handle: CallHandle) {
    tokio::spawn(async move { handle.terminate().await });
}

/// Tells how a call goes on until it is over.
async fn watch(handle: CallHandle, number: u64, inbox: mpsc::UnboundedSender<From>) {
    let began = Instant::now();
    let mut told = None;
    loop {
        tokio::select! {
            () = handle.wait_ended() => break,
            () = tokio::time::sleep(Duration::from_millis(400)) => {}
        }
        let stage = match handle.phase() {
            _ if handle.media_connected() => Stage::Active,
            Some(CallPhase::Ringing) => Stage::Ringing,
            Some(CallPhase::Connecting | CallPhase::Active) => Stage::Connecting,
            _ => Stage::Calling,
        };
        if stage != Stage::Active && began.elapsed() > PATIENCE {
            handle.terminate().await;
            break;
        }
        if told != Some(stage) && inbox.send(From::CallStage(number, stage)).is_err() {
            break;
        }
        told = Some(stage);
    }
    let _ = inbox.send(From::CallDown(number));
}

impl Engine<'_> {
    pub fn call(&mut self, call: &IncomingCall) -> Result<()> {
        match &call.action {
            CallAction::Offer {
                call_id,
                call_creator,
                caller_pn,
                is_video,
                group_jid,
                ..
            } => {
                if let Some(number) = caller_pn {
                    self.ingest(|i| i.link(call_creator, number))?;
                }
                let group = group_jid.as_ref();
                let offer = group.is_none().then(|| Box::new(call.clone()));
                self.ring(call_id, call_creator, group, *is_video, offer)
            }
            CallAction::OfferNotice {
                call_id,
                call_creator,
                is_video,
                ..
            } => {
                let group = Some(&call.from).filter(|from| from.server == Server::Group);
                self.ring(call_id, call_creator, group, *is_video, None)
            }
            CallAction::Terminate {
                call_id, reason, ..
            } => {
                let time = call.timestamp.map_or(self.server_now(), |t| t.as_secs());
                self.call_over(call_id, !answered(reason.as_deref()), time)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn ring(
        &mut self,
        id: &str,
        caller: &Jid,
        group: Option<&Jid>,
        video: bool,
        offer: Option<Box<IncomingCall>>,
    ) -> Result<()> {
        let address = ingest::id(caller);
        // The offer can come twice, and our own calls from the phone are no news.
        if self.ringing.contains_key(id) || self.is_me(&address)? {
            return Ok(());
        }
        let person = self.store.canonical(&address)?;
        let who = self.store.person_name(&person)?;
        let what = match video {
            true => t("Panggilan video masuk"),
            false => t("Panggilan suara masuk"),
        };
        let (chat, name, what) = match group {
            Some(group) => {
                let chat = ingest::id(group);
                let name = self.store.chat_name(&chat)?;
                (chat, name, say!("{what} dari {who}", what, who))
            }
            None => (person, who, what.to_string()),
        };
        (self.updates)(UiUpdate::Ringing {
            can_answer: offer.is_some() && !video,
            call: id.into(),
            chat: chat.clone(),
            name,
            what,
        });
        let call = Ringing { chat, video, offer };
        self.ringing.insert(id.into(), call);
        Ok(())
    }

    /// Notes one down that the phone, or this PC, knows of.
    pub(super) fn past_call(
        &mut self,
        id: Option<&str>,
        creator: Option<&Jid>,
        mine: bool,
        r: &whatsapp_rust::waproto::whatsapp::CallLogRecord,
    ) -> Result<()> {
        use whatsapp_rust::waproto::whatsapp::call_log_record::CallResult as R;
        let group = r.group_jid.as_deref().filter(|g| g.ends_with("@g.us"));
        let mut others = vec![];
        for p in r.participants.iter().filter_map(|p| p.user_jid.as_deref()) {
            if let Ok(jid) = p.parse::<Jid>() {
                let address = ingest::id(&jid);
                if !self.is_me(&address)? {
                    others.push(address);
                }
            }
        }
        let creator = creator.map(ingest::id);
        let who = match (group, mine) {
            (Some(group), _) => Some(group.to_string()),
            (None, true) => others.into_iter().next(),
            (None, false) => creator.or_else(|| others.into_iter().next()),
        };
        // The creator can be ourselves where the direction is unknown.
        let who = match who {
            Some(who) if !self.is_me(&who)? => who,
            _ => return Ok(()),
        };
        let outcome = match r.call_result {
            Some(R::CONNECTED | R::ACCEPTEDELSEWHERE | R::ONGOING) => Outcome::Answered,
            Some(R::REJECTED) => Outcome::Declined,
            Some(R::UPCOMING) => return Ok(()),
            _ => Outcome::Missed,
        };
        let (Some(id), Some(started)) = (id.or(r.call_id.as_deref()), r.start_time) else {
            return Ok(());
        };
        self.store.add_call(&PastCall {
            id: id.into(),
            chat: who,
            name: String::new(),
            mine,
            video: r.is_video == Some(true),
            // Some devices write milliseconds.
            started: if started > 1 << 36 {
                started / 1000
            } else {
                started
            },
            seconds: r.duration.unwrap_or(0).clamp(0, 1 << 24) as u32,
            outcome,
        })?;
        self.calls_changed = true;
        Ok(())
    }

    /// Notes down the call we took part in.
    fn note_talk(&mut self, talk: &Talk, declined: bool) {
        let Some(handle) = &talk.handle else { return };
        let seconds = talk
            .began
            .map_or(0, |b| b.elapsed().as_secs().max(1) as u32);
        let noted = self.store.add_call(&PastCall {
            id: handle.call_id().into(),
            chat: talk.shown.chat.clone(),
            name: String::new(),
            mine: talk.mine,
            video: false,
            started: self.server_now() - i64::from(seconds),
            seconds,
            outcome: match talk.began {
                Some(_) => Outcome::Answered,
                None if declined => Outcome::Declined,
                None => Outcome::Missed,
            },
        });
        // Without the note only the list lacks a line.
        self.calls_changed |= noted.is_ok();
    }

    /// How they end will not be heard.
    pub(super) fn stop_ringing(&mut self) {
        for call in std::mem::take(&mut self.ringing).into_keys() {
            (self.updates)(UiUpdate::RingingOver(call));
        }
    }

    /// It rings no more. `missed`: nobody answered or declined it.
    pub fn call_over(&mut self, id: &str, missed: bool, time: i64) -> Result<()> {
        // Unknown ones were never told about, or are over already.
        let Some(call) = self.ringing.remove(id) else {
            return Ok(());
        };
        (self.updates)(UiUpdate::RingingOver(id.into()));
        match missed {
            true => self.missed_call(id, call.chat, Some(call.video), time),
            false => Ok(()),
        }
    }

    /// Turns microphone and speaker on, or says why there is no call.
    fn pick_up(&mut self, chat: String, stage: Stage) -> Result<Option<(u64, Ends)>> {
        if self.talk.is_some() {
            self.error("Akhiri dulu panggilan yang sedang berjalan.");
            return Ok(None);
        }
        if !self.connected_or_error() {
            return Ok(None);
        }
        let Some(line) = Line::open() else {
            self.error(
                "Mikrofon atau speaker tidak bisa dipakai. Cek izin mikrofon di pengaturan Windows.",
            );
            return Ok(None);
        };
        self.talks += 1;
        let shown = Call {
            name: self.store.person_name(&chat)?,
            chat,
            stage,
            muted: false,
        };
        let ends = (line.heard.clone(), line.said.clone());
        self.talk = Some(Talk {
            number: self.talks,
            shown,
            handle: None,
            mine: stage == Stage::Calling,
            began: None,
            _line: line,
        });
        self.tell_call();
        Ok(Some((self.talks, ends)))
    }

    fn tell_call(&self) {
        let call = self.talk.as_ref().map(|t| t.shown.clone());
        (self.updates)(UiUpdate::Call(call));
    }
    pub fn start_call(&mut self, chat: &str) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let jid = match chat.parse::<Jid>() {
            Ok(jid) if matches!(jid.server, Server::Pn | Server::Lid) => jid,
            _ => {
                self.error("Hanya chat pribadi yang bisa ditelepon dari sini.");
                return Ok(());
            }
        };
        let Some((talk, (heard, said))) = self.pick_up(chat, Stage::Calling)? else {
            return Ok(());
        };
        self.ask(move |client| async move {
            let voip = client.voip();
            let call = voip.call(&jid).audio(heard, said).start().await;
            Some(From::CallUp(talk, call.ok().map(Box::new)))
        });
        Ok(())
    }

    pub fn answer_call(&mut self, id: &str) -> Result<()> {
        let answerable = |r: &&Ringing| r.offer.is_some() && !r.video;
        let Some(chat) = self
            .ringing
            .get(id)
            .filter(answerable)
            .map(|r| r.chat.clone())
        else {
            return Ok(());
        };
        let Some((talk, (heard, said))) = self.pick_up(chat, Stage::Connecting)? else {
            return Ok(());
        };
        let Some(offer) = self.ringing.remove(id).and_then(|r| r.offer) else {
            return Ok(());
        };
        (self.updates)(UiUpdate::RingingOver(id.into()));
        self.ask(move |client| async move {
            let voip = client.voip();
            let call = voip.accept(&offer).audio(heard, said).start().await;
            Some(From::CallUp(talk, call.ok().map(Box::new)))
        });
        Ok(())
    }

    pub fn decline_call(&mut self, id: &str) -> Result<()> {
        let offer = self.ringing.get_mut(id).and_then(|r| r.offer.take());
        if let Some(offer) = offer {
            self.ask(move |client| async move {
                let declined = client.voip().reject(&offer).await;
                let failed = t("Panggilan belum bisa ditolak. Tolak di HP kamu.");
                declined.err().map(|_| From::Problem(failed.into()))
            });
        }
        // One of a group just stops ringing here.
        self.call_over(id, false, 0)
    }

    /// WhatsApp took the call on, or did not.
    pub(super) fn call_up(&mut self, number: u64, handle: Option<CallHandle>) {
        let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) else {
            // Given up meanwhile.
            if let Some(handle) = handle {
                end(handle);
            }
            return;
        };
        let Some(handle) = handle else {
            self.talk = None;
            self.tell_call();
            return self.error("Panggilan tidak tersambung. Coba lagi, atau pakai HP kamu.");
        };
        talk.handle = Some(handle.clone());
        if let Some(n) = &self.network {
            tokio::spawn(watch(handle, number, n.inbox.clone()));
        }
    }

    pub(super) fn call_stage(&mut self, number: u64, stage: Stage) {
        if let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) {
            talk.shown.stage = stage;
            if stage == Stage::Active {
                talk.began.get_or_insert_with(Instant::now);
            }
            self.tell_call();
        }
    }

    pub(super) fn call_down(&mut self, number: u64) {
        if let Some(talk) = self.talk.take_if(|t| t.number == number) {
            self.note_talk(&talk, false);
            self.tell_call();
            if talk.shown.stage != Stage::Active {
                self.error("Panggilan tidak tersambung.");
            }
        }
    }

    pub fn hang_up(&mut self) {
        if let Some(talk) = self.talk.take() {
            self.note_talk(&talk, true);
            self.tell_call();
            if let Some(handle) = talk.handle {
                end(handle);
            }
        }
    }

    pub fn mute_call(&mut self, on: bool) {
        let Some(talk) = &mut self.talk else { return };
        let Some(handle) = talk.handle.clone() else {
            return;
        };
        talk.shown.muted = on;
        self.tell_call();
        tokio::spawn(async move {
            // The sound stops or goes on here either way.
            let _ = handle.set_muted(on).await;
        });
    }

    /// One that came while this PC was away, or just ended.
    pub fn missed_call(
        &mut self,
        id: &str,
        chat: String,
        video: Option<bool>,
        time: i64,
    ) -> Result<()> {
        let chat = self.store.canonical(&chat)?;
        let is_group = chat.ends_with("@g.us");
        if chat.ends_with("@call") || self.is_me(&chat)? {
            return Ok(());
        }
        let what = match video {
            Some(true) => t("Panggilan video tak terjawab"),
            Some(false) => t("Panggilan suara tak terjawab"),
            None => t("Panggilan tak terjawab"),
        };
        self.store.add_call(&PastCall {
            id: id.into(),
            chat: chat.clone(),
            name: String::new(),
            mine: false,
            video: video == Some(true),
            started: time,
            seconds: 0,
            outcome: Outcome::Missed,
        })?;
        self.calls_changed = true;
        self.store.upsert_chat(&chat, "", is_group)?;
        // Not counted as unread: there is nothing to send a read receipt for.
        let new = self.store.insert_message(&NewMessage {
            key: MessageKey {
                chat: chat.clone(),
                sender: chat.clone(),
                id: format!("call-{id}"),
            },
            timestamp: time,
            kind: Kind::Call,
            body: what.into(),
            quoted_id: None,
            status: Status::Read,
            address: String::new(),
            mentions: vec![],
            forwarded: false,
            expires_at: None,
            media: None,
        })?;
        if new {
            self.changed.insert(chat.clone());
            (self.updates)(UiUpdate::Notice {
                title: self.store.chat_name(&chat)?,
                chat,
                body: what.into(),
                discreet: what.into(),
            });
        }
        Ok(())
    }
}
