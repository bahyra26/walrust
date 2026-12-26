//! The real backend: connects this PC straight to WhatsApp. All use of the protocol
//! library is inside this folder. Message text, numbers and pairing codes are never logged.
mod account;
mod avatars;
mod cards;
mod files;
mod ingest;
mod outbox;
mod polls;
mod status;
#[cfg(test)]
mod tests;

use super::{Backend, Updates, handle_local};
use crate::media;
use crate::model::{
    ChatAction, Command, Connection, Info, Kind, Media, Member, Mention, Message, MessageKey,
    NewMessage, Picture, STATUS, Status, UiUpdate,
};
use crate::store::{Avatar, Store, mention_token};
use ingest::{Effects, Ingest};
use outbox::{Change, Job, Quoted};
use rusqlite::Result;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::time::{Instant, timeout};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::store::device::DevicePropsOverride;
use whatsapp_rust::wacore::types::presence::{ChatActivity, ReceiptType};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::whatsapp as wa;
use whatsapp_rust::{AppStateResyncMode, WAPatchName};

/// Fast bursts, such as history sync, reach the UI at most this often.
const UI_INTERVAL: Duration = Duration::from_millis(100);
/// Phones repeat "typing" about every 10 seconds and may never say it stopped.
const TYPING_SHOWN: Duration = Duration::from_secs(15);
const TYPING_REPEAT: Duration = Duration::from_secs(8);
const TYPING_PAUSE: Duration = Duration::from_secs(4);
const PURGE_INTERVAL: Duration = Duration::from_secs(60);
/// How long a profile photo is taken to be current, in seconds. Changes are usually
/// reported at once.
const AVATAR_FRESH: i64 = 24 * 60 * 60;
/// WhatsApp deletes files after a few weeks. Older ones are uploaded again when forwarded.
const FILE_KEPT: i64 = 14 * 24 * 60 * 60;

pub struct WaBackend {
    folder: PathBuf,
}

impl WaBackend {
    /// `folder` holds the login session and the chat history; nothing is stored elsewhere.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }
}

impl Backend for WaBackend {
    fn run(self: Box<Self>, commands: mpsc::UnboundedReceiver<Command>, updates: Updates) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("net")
            .enable_all()
            .build();
        let result = match &runtime {
            Ok(runtime) => runtime.block_on(run(&self.folder, commands, &updates)),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result {
            updates(UiUpdate::Connection(Connection::Offline));
            updates(UiUpdate::Error(e));
        }
        if let Ok(runtime) = runtime {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// The app was called Enteng at first. Moves its session and history to the new folder.
fn adopt_old_data(folder: &Path) -> Result<(), String> {
    let old = folder.with_file_name("Enteng");
    if folder.exists() || !old.exists() {
        return Ok(());
    }
    // Fails while the old app is open. Starting empty instead would strand the session.
    std::fs::rename(&old, folder)
        .map_err(|e| format!("Tutup dulu aplikasi Enteng, lalu buka ulang Walrust. ({e})"))
}

/// Only one process may use a session, or WhatsApp keeps disconnecting both.
fn lock(folder: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(folder.join("walrust.lock"))
}

const SESSION: [&str; 3] = ["session.db", "session.db-wal", "session.db-shm"];

fn media_folder(folder: &Path) -> PathBuf {
    folder.join("media")
}

/// Deletes the login session and all photos and documents. The session's database may need a moment to close.
async fn delete_session(folder: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        let failed = SESSION
            .iter()
            .filter_map(|f| std::fs::remove_file(folder.join(f)).err())
            .find(|e| e.kind() != std::io::ErrorKind::NotFound);
        match failed {
            None => break,
            Some(e) if tries == 20 => return Err(e),
            Some(_) => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
    match std::fs::remove_dir_all(media_folder(folder)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

async fn run(
    folder: &Path,
    mut commands: mpsc::UnboundedReceiver<Command>,
    updates: &Updates,
) -> Result<(), String> {
    adopt_old_data(folder)?;
    std::fs::create_dir_all(folder).map_err(|e| format!("Folder data tidak bisa dibuat: {e}"))?;
    let _lock = lock(folder)
        .map_err(|_| "Walrust sudah terbuka di jendela lain. Tutup salah satunya.".to_string())?;
    let database = |e| format!("Riwayat chat tidak bisa dibuka: {e}");
    let mut store = Store::open(&folder.join("messages.db")).map_err(database)?;
    // Left behind when the PC or the app stopped in the middle of logging out.
    let marker = folder.join("logout");
    if marker.exists() {
        store.wipe().map_err(database)?;
        delete_session(folder)
            .await
            .map_err(|e| format!("Sesi lama tidak bisa dihapus: {e}"))?;
        let _ = std::fs::remove_file(&marker);
    }
    files::delete_unfinished(&media_folder(folder));
    loop {
        match session(folder, &mut store, &mut commands, updates).await? {
            End::Closed => return Ok(()),
            End::Restart => {}
            End::LoggedOut => {
                let failed =
                    |e| format!("Data lokal belum terhapus semua: {e}. Buka ulang Walrust.");
                let _ = std::fs::write(&marker, "");
                store.wipe().map_err(|e| failed(e.to_string()))?;
                updates(UiUpdate::Connection(Connection::LoggedOut));
                delete_session(folder)
                    .await
                    .map_err(|e| failed(e.to_string()))?;
                let _ = std::fs::remove_file(&marker);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum End {
    /// The window was closed.
    Closed,
    /// Connect again with the same session.
    Restart,
    LoggedOut,
}

/// What reaches the engine from the network, in order.
pub(crate) enum From {
    /// Answered once the messages are safely stored; only then does WhatsApp forget them.
    Messages(Vec<InboundMessage>, oneshot::Sender<bool>),
    Event(Arc<Event>),
    SendFailed(String),
    Changed(MessageKey, Change),
    ReadsSent(String, u32),
    Problem(String),
    /// A file of ours is ready to be queued.
    Prepared(Box<Outgoing>),
    /// The source of an uploaded file, or `None` if that failed.
    Uploaded {
        row: i64,
        id: String,
        source: Option<Vec<u8>>,
    },
    /// The name of a downloaded file and its new source, or `None` if that failed.
    Fetched(i64, Option<(String, Option<Vec<u8>>)>),
    /// `None` if the file could not be read as a photo.
    Decoded(i64, Option<Picture>),
    /// `None` if it could not be found out.
    Avatar(String, Option<avatars::Found>),
    AvatarFull(String, Option<Picture>),
    Resynced,
    /// WhatsApp accepted it.
    ChatChanged(String, ChatAction),
    Starred(MessageKey, bool),
    DeletedForMe(MessageKey),
    /// Members come with whether they are an admin.
    Info(Info, Vec<(Jid, bool)>),
    /// A number that is on WhatsApp, and the other id of that account.
    Found(Jid, Option<Jid>),
    Linked(Jid, Jid),
    PollMade(polls::Made),
    Voted(MessageKey, Vec<String>, i64),
    Account(account::Account),
    AccountChanged,
    Named(String),
    PhotoSaved,
    Invite(String),
    /// A group just made or joined.
    Joined(String, String),
    Channels(Vec<(String, String)>),
    Posts(String, Vec<status::Post>),
    /// Id, name and, if WhatsApp said so, the number of members.
    Groups(Vec<(String, String, Option<u32>)>),
    Group(Box<whatsapp_rust::GroupMetadata>),
    /// Whether WhatsApp confirmed that this device was unlinked.
    LoggedOut(bool),
}

/// A message of ours before it is stored.
pub(crate) struct Outgoing {
    chat: String,
    kind: Kind,
    body: String,
    mentions: Vec<String>,
    quoted_id: Option<String>,
    forwarded: bool,
    media: Option<Media>,
}

/// What to do with a file once it is on disk.
enum Then {
    Show { side: u32, full: bool },
    Open,
    Play,
    Save(PathBuf),
}

enum History {
    Chat(Box<wa::Conversation>),
    Rest(Box<wa::HistorySync>),
}

struct Hook(mpsc::UnboundedSender<From>);

#[whatsapp_rust::async_trait]
impl whatsapp_rust::InboundDurabilityHook for Hook {
    async fn on_messages(
        &self,
        _: Arc<Client>,
        batch: &[InboundMessage],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let (done, stored) = oneshot::channel();
        self.0
            .send(From::Messages(batch.to_vec(), done))
            .map_err(|_| "closing")?;
        if stored.await? {
            Ok(())
        } else {
            Err("not stored".into())
        }
    }
}

struct Forward(mpsc::UnboundedSender<From>);

impl EventHandler for Forward {
    fn handle_event(&self, event: Arc<Event>) {
        // Fails only while closing.
        let _ = self.0.send(From::Event(event));
    }
}

/// Unpacks history one chat at a time, so a large one never sits in memory whole.
fn unpack_history(events: std::sync::mpsc::Receiver<Arc<Event>>, out: mpsc::Sender<History>) {
    for event in events {
        let Event::HistorySync(sync) = &*event else {
            continue;
        };
        let mut stream = sync.stream();
        while let Ok(Some(chat)) = stream.next_conversation() {
            if out.blocking_send(History::Chat(Box::new(chat))).is_err() {
                return;
            }
        }
        if let Ok(rest) = stream.remainder()
            && out.blocking_send(History::Rest(Box::new(rest))).is_err()
        {
            return;
        }
    }
}

async fn session(
    folder: &Path,
    store: &mut Store,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    updates: &Updates,
) -> Result<End, String> {
    updates(UiUpdate::Connection(Connection::Connecting));
    let path = folder.join(SESSION[0]);
    let path = path
        .to_str()
        .ok_or("Nama folder data tidak didukung.")?
        .to_string();
    let failed = |e: String| format!("Sesi WhatsApp tidak bisa dibuka: {e}");
    let sessions = SqliteStore::open(&path)
        .await
        .map_err(|e| failed(e.to_string()))?;
    let (inbox, mut from) = mpsc::unbounded_channel();
    let bot = Bot::builder()
        .with_backend(sessions)
        .with_inbound_durability_hook(Hook(inbox.clone()))
        .with_event_handler(Forward(inbox.clone()))
        // Appearing online all day would silence the phone's notifications.
        .with_presence_policy(whatsapp_rust::PresencePolicy::Manual)
        .with_device_props(DevicePropsOverride::new().with_os("Walrust"))
        .build()
        .await
        .map_err(|e| failed(e.to_string()))?;
    let client = bot.client();
    let released = client.store_release();
    if client.pn().is_none() {
        updates(UiUpdate::Connection(Connection::LoggedOut));
    }
    let (jobs, queue) = mpsc::unbounded_channel();
    let worker = tokio::spawn(outbox::run(client.clone(), queue, inbox.clone()));
    let (wanted, faces) = mpsc::unbounded_channel();
    let faces = tokio::spawn(avatars::run(client.clone(), faces, inbox.clone()));
    let (history_events, events) = std::sync::mpsc::channel();
    let (unpacked, mut history) = mpsc::channel(2);
    std::thread::Builder::new()
        .name("history".into())
        .spawn(move || unpack_history(events, unpacked))
        .map_err(|e| e.to_string())?;

    let mut engine = Engine::new(store, updates);
    engine.folder = media_folder(folder);
    engine.network = Some(Network {
        client,
        decoding: Arc::new(Semaphore::new(2)),
        jobs,
        avatars: wanted,
        inbox,
        history: history_events,
    });
    // Known before there is a connection.
    engine.show_me().map_err(|e| e.to_string())?;
    let handle = bot.spawn();
    let end = loop {
        let next = engine.next_tick();
        let result = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => engine.command(command),
                None => break End::Closed,
            },
            Some(input) = from.recv() => engine.input(input),
            Some(part) = history.recv() => engine.history(part),
            () = tokio::time::sleep_until(next) => Ok(()),
        };
        let result = result.and_then(|()| {
            let time = engine.server_now();
            engine.tick(Instant::now(), time)
        });
        if let Err(e) = result {
            updates(UiUpdate::Error(format!("Database error: {e}")));
        }
        if let Some(end) = engine.end.take() {
            break end;
        }
    };
    // Unanswered batches fail here, so WhatsApp delivers them again next time.
    drop((from, history));
    engine.network = None;
    worker.abort();
    faces.abort();
    let _ = timeout(Duration::from_secs(5), handle.shutdown()).await;
    let _ = timeout(Duration::from_secs(5), released.wait()).await;
    Ok(end)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

struct Network {
    client: Arc<Client>,
    jobs: mpsc::UnboundedSender<Job>,
    avatars: mpsc::UnboundedSender<avatars::Wanted>,
    inbox: mpsc::UnboundedSender<From>,
    history: std::sync::mpsc::Sender<Arc<Event>>,
    /// A decoded photo can take 100 MB for a moment, so only a few at a time.
    decoding: Arc<Semaphore>,
}

/// Decides what every command and event does. `network` is absent in tests.
struct Engine<'a> {
    store: &'a mut Store,
    updates: &'a Updates,
    network: Option<Network>,
    me: Vec<String>,
    online: bool,
    focused: bool,
    logging_out: bool,
    /// How far WhatsApp's clock is ahead of this PC's, in seconds.
    clock_skew: i64,
    changed: BTreeSet<String>,
    shown_at: Instant,
    purge_at: Instant,
    typing: HashMap<(String, String), Instant>,
    /// Chat we are writing in, when we last typed and when we last said so.
    writing: Option<(String, Instant, Instant)>,
    /// Already handed to the outbox since the last disconnect.
    sending: HashSet<String>,
    asked: HashSet<String>,
    watched: HashSet<String>,
    /// Photos and documents.
    folder: PathBuf,
    fetching: HashMap<i64, Vec<Then>>,
    uploading: HashSet<i64>,
    /// The chat on screen.
    open: String,
    /// Profile photos to ask for once connected.
    faces: BTreeSet<String>,
    end: Option<End>,
    #[cfg(test)]
    sent: std::cell::RefCell<Vec<Job>>,
}

impl<'a> Engine<'a> {
    fn new(store: &'a mut Store, updates: &'a Updates) -> Self {
        let now = Instant::now();
        Self {
            store,
            updates,
            network: None,
            me: vec![],
            online: false,
            focused: false,
            logging_out: false,
            clock_skew: 0,
            changed: BTreeSet::new(),
            shown_at: now,
            purge_at: now,
            typing: HashMap::new(),
            writing: None,
            sending: HashSet::new(),
            asked: HashSet::new(),
            watched: HashSet::new(),
            folder: PathBuf::new(),
            fetching: HashMap::new(),
            uploading: HashSet::new(),
            open: String::new(),
            faces: BTreeSet::new(),
            end: None,
            #[cfg(test)]
            sent: Default::default(),
        }
    }

    /// The time in WhatsApp's clock. The PC's own can be hours off, which would sort our
    /// messages above older ones.
    fn server_now(&self) -> i64 {
        now() + self.clock_skew
    }

    /// The same message under the ids in use now; the UI may still hold older ones.
    fn current_key(&self, key: MessageKey) -> Result<MessageKey> {
        Ok(MessageKey {
            chat: self.store.canonical(&key.chat)?,
            sender: self.store.canonical(&key.sender)?,
            id: key.id,
        })
    }

    /// `false` after telling that this needs a connection.
    fn connected_or_error(&self) -> bool {
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
        }
        self.online
    }

    fn error(&self, text: &str) {
        (self.updates)(UiUpdate::Error(text.into()));
    }

    fn job(&self, job: Job) {
        #[cfg(test)]
        if self.network.is_none() {
            return self.sent.borrow_mut().push(job);
        }
        if let Some(n) = &self.network {
            let _ = n.jobs.send(job);
        }
    }

    /// Runs `f` on the network and feeds its answer back into the engine.
    fn ask<F>(&self, f: impl FnOnce(Arc<Client>) -> F)
    where
        F: Future<Output = Option<From>> + Send + 'static,
    {
        if let Some(n) = &self.network {
            let (work, inbox) = (f(n.client.clone()), n.inbox.clone());
            tokio::spawn(async move {
                if let Some(answer) = work.await {
                    let _ = inbox.send(answer);
                }
            });
        }
    }

    fn next_tick(&self) -> Instant {
        let flush = (!self.changed.is_empty()).then(|| self.shown_at + UI_INTERVAL);
        let pause = self.writing.as_ref().map(|w| w.1 + TYPING_PAUSE);
        let typing = self.typing.values().copied();
        typing
            .chain(flush)
            .chain(pause)
            .chain([self.purge_at])
            .min()
            .unwrap_or(self.purge_at)
    }

    fn tick(&mut self, at: Instant, now: i64) -> Result<()> {
        if at >= self.purge_at {
            self.purge_at = at + PURGE_INTERVAL;
            self.changed.extend(self.store.purge_expired(now)?);
            for file in self.store.trash()? {
                // One that is open in another program is tried again later.
                if media::delete(&self.folder, &file) {
                    self.store.trashed(&file)?;
                }
            }
        }
        if let Some((chat, typed, _)) = &self.writing
            && at >= *typed + TYPING_PAUSE
        {
            let chat = chat.clone();
            self.writing = None;
            self.say_typing(&chat, false);
        }
        let typing = self.typing.iter();
        let stopped: Vec<_> = typing
            .filter(|(_, until)| at >= **until)
            .map(|(who, _)| who.clone())
            .collect();
        for (chat, person) in stopped {
            self.stopped_typing(&chat, &person)?;
        }
        if !self.changed.is_empty() && at >= self.shown_at + UI_INTERVAL {
            self.shown_at = at;
            let chats = std::mem::take(&mut self.changed).into_iter().collect();
            (self.updates)(UiUpdate::ChatsChanged(chats));
        }
        Ok(())
    }

    /// Stores something in one transaction, then acts on what it revealed.
    fn ingest(&mut self, f: impl FnOnce(&mut Ingest) -> Result<()>) -> Result<()> {
        let mut effects = Effects::default();
        let me = &self.me;
        self.store.batch(|store| {
            f(&mut Ingest {
                store,
                me,
                effects: &mut effects,
            })
        })?;
        for (from, to) in effects.moved {
            self.changed.remove(&from);
            (self.updates)(UiUpdate::ChatMoved { from, to });
        }
        self.changed.extend(effects.changed);
        for key in effects.arrived {
            self.arrived(&key)?;
        }
        for (chat, person) in effects.spoke {
            self.stopped_typing(&chat, &person)?;
        }
        for vote in effects.votes {
            self.count_vote(vote)?;
        }
        for lid in effects.unknown_lids {
            if self.asked.insert(lid.clone())
                && let Ok(jid) = lid.parse::<Jid>()
            {
                self.ask(|client| async move {
                    let known = client.get_lid_pn_entry(&jid).await.ok()??;
                    Some(From::Linked(
                        jid,
                        Jid::new(&*known.phone_number, Server::Pn),
                    ))
                });
            }
        }
        for group in effects.unnamed_groups {
            if self.asked.insert(group.clone()) {
                self.fetch_group(&group);
            }
        }
        Ok(())
    }

    /// Tells the UI about a new message, unless its chat is muted.
    fn arrived(&self, key: &MessageKey) -> Result<()> {
        // The chat may have moved to another id in the same batch.
        let key = self.current_key(key.clone())?;
        let Some(message) = self.store.message(&key)? else {
            return Ok(());
        };
        let quiet = self.store.is_muted(&key.chat, self.server_now())?;
        if message.revoked || quiet || self.store.is_archived(&key.chat)? {
            return Ok(());
        }
        (self.updates)(UiUpdate::Arrived {
            chat_name: self.store.chat_name(&key.chat)?,
            is_group: key.chat.ends_with("@g.us"),
            message: Box::new(message),
        });
        Ok(())
    }

    fn fetch_group(&self, group: &str) {
        if let Ok(jid) = group.parse::<Jid>() {
            self.ask(|client| async move {
                let found = client.groups().fetch_metadata(&jid).await.ok()?;
                Some(From::Group(Box::new(found)))
            });
        }
    }

    fn history(&mut self, part: History) -> Result<()> {
        self.ingest(|i| match &part {
            History::Chat(chat) => i.history(chat),
            History::Rest(rest) => i.history_people(rest),
        })
    }

    fn input(&mut self, input: From) -> Result<()> {
        match input {
            From::Messages(batch, stored) => {
                let result = self.ingest(|i| batch.iter().try_for_each(|m| i.live(m)));
                let _ = stored.send(result.is_ok());
                // Nothing is sent in the future, so a later time means our clock is slow.
                if let Some(latest) = batch.iter().map(|m| m.info.timestamp.as_secs()).max() {
                    self.clock_skew = self.clock_skew.max(latest - now());
                }
                result?;
            }
            From::Event(event) => self.event(&event)?,
            From::SendFailed(id) => {
                self.sending.remove(&id);
                // Without a connection it stays pending and is sent after reconnecting.
                if self.online {
                    self.changed
                        .extend(self.store.set_status(&id, Status::Failed)?);
                }
            }
            From::Changed(target, change) => {
                let changed = match &change {
                    Change::React(emoji) => self.store.react(&target, "", emoji)?,
                    Change::Edit { body, mentions } => {
                        self.store.edit_message(&target, body, mentions)?
                    }
                    Change::Revoke => self.store.revoke_message(&target)?,
                    Change::Pin(on) => {
                        let id = if *on { target.id.as_str() } else { "" };
                        self.store.set_pinned_message(&target.chat, id)?;
                        true
                    }
                };
                if changed {
                    self.changed.insert(target.chat);
                }
            }
            From::ReadsSent(chat, count) => self.store.reads_sent(&chat, count)?,
            From::Problem(text) => self.error(&text),
            From::Prepared(outgoing) => {
                self.queue(*outgoing)?;
                self.send_pending()?;
            }
            From::Uploaded { row, id, source } => {
                self.uploading.remove(&row);
                match source {
                    Some(source) => self.store.set_source(row, &source)?,
                    None if self.online => {
                        self.changed
                            .extend(self.store.set_status(&id, Status::Failed)?);
                    }
                    // Stays pending, and is uploaded after reconnecting.
                    None => {}
                }
                self.send_pending()?;
            }
            From::Fetched(row, found) => self.fetched(row, found)?,
            From::Decoded(_, Some(picture)) => (self.updates)(UiUpdate::Picture(picture)),
            From::Decoded(row, None) => (self.updates)(UiUpdate::PictureFailed(row)),
            From::Avatar(id, found) => self.avatar_found(id, found)?,
            From::AvatarFull(id, picture) => {
                (self.updates)(UiUpdate::AvatarFull { id, picture });
            }
            From::Resynced => self.store.todo_done("resync")?,
            From::ChatChanged(chat, action) => self.chat_changed(chat, action)?,
            From::Starred(key, on) => {
                if self.store.set_starred(&key, on)? {
                    self.changed.insert(key.chat);
                }
            }
            From::DeletedForMe(key) => {
                if self.store.delete_message(&key)? {
                    self.changed.insert(key.chat);
                }
            }
            From::Info(mut info, members) => {
                for (jid, admin) in members {
                    let address = ingest::id(&jid);
                    let me = self.is_me(&address)?;
                    let name = match me {
                        true => "Kamu".into(),
                        false => self.store.person_name(&address)?,
                    };
                    info.members.push(Member {
                        id: address,
                        name,
                        admin,
                        me,
                    });
                }
                info.timer = self.store.expiration(&info.id)?;
                info.members
                    .sort_by_cached_key(|m| (!m.admin, m.name.to_lowercase()));
                (self.updates)(UiUpdate::Info(info));
            }
            From::Found(pn, lid) => {
                if let Some(lid) = lid {
                    self.ingest(|i| i.link(&lid, &pn))?;
                }
                self.start_chat(&ingest::id(&pn))?;
            }
            From::PollMade(poll) => self.poll_made(poll)?,
            From::Voted(key, options, time) => {
                if self.store.vote(&key, "", &options, time)? {
                    self.changed.insert(key.chat);
                }
            }
            From::Account(account) => self.show_account(account)?,
            From::AccountChanged => self.load_account(),
            From::Named(name) => self.named(&name)?,
            From::PhotoSaved => self.photo_saved()?,
            From::Invite(link) => (self.updates)(UiUpdate::Invite(link)),
            From::Joined(chat, name) => {
                self.store.upsert_chat(&chat, &name, true)?;
                if chat.ends_with("@g.us") {
                    self.fetch_group(&chat);
                }
                self.changed.insert(chat.clone());
                (self.updates)(UiUpdate::Started(chat));
            }
            From::Channels(channels) => {
                let listed = channels.iter().map(|c| c.0.as_str()).collect::<Vec<_>>();
                // Unfollowed on the phone.
                for gone in self.store.channels()? {
                    if !listed.contains(&gone.as_str()) {
                        self.store.delete_chat(&gone)?;
                        self.changed.insert(gone);
                    }
                }
                for (id, name) in &channels {
                    self.store.upsert_chat(id, name, true)?;
                    self.changed.insert(id.clone());
                }
            }
            From::Posts(chat, posts) => self.posts(chat, posts)?,
            From::Linked(lid, pn) => self.ingest(|i| i.link(&lid, &pn))?,
            From::Groups(groups) => {
                self.store.batch(|s| {
                    groups.iter().try_for_each(|(id, name, size)| {
                        s.upsert_chat(id, name, true)?;
                        size.map_or(Ok(()), |size| s.set_members(id, size))
                    })
                })?;
                self.changed.extend(groups.into_iter().map(|g| g.0));
            }
            From::Group(group) => self.group(*group)?,
            From::LoggedOut(confirmed) => {
                if !confirmed {
                    self.error(
                        "Data di PC ini dihapus, tapi WhatsApp belum mengonfirmasi. \
                         Cek Perangkat tertaut di HP dan keluarkan Walrust dari sana.",
                    );
                }
                self.end = Some(End::LoggedOut);
            }
        }
        Ok(())
    }

    fn group(&mut self, group: whatsapp_rust::GroupMetadata) -> Result<()> {
        let chat = ingest::id(&group.id);
        let name = group.subject.as_deref().unwrap_or_default();
        self.ingest(|i| {
            i.store.upsert_chat(&chat, name, true)?;
            i.store
                .set_members(&chat, group.participants.len() as u32)?;
            for p in &group.participants {
                for alias in [&p.phone_number, &p.lid].into_iter().flatten() {
                    i.link(&p.jid, alias)?;
                }
            }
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

    fn is_me(&self, address: &str) -> Result<bool> {
        let id = self.store.canonical(address)?;
        Ok(self.me.iter().any(|m| m == address || *m == id))
    }

    fn event(&mut self, event: &Arc<Event>) -> Result<()> {
        match &**event {
            Event::Connected(_) => self.connected()?,
            Event::Disconnected(_) => {
                self.online = false;
                self.sending.clear();
                self.watched.clear();
                self.asked.clear();
                // Nobody will tell us that they stopped.
                for (chat, _) in std::mem::take(&mut self.typing).into_keys() {
                    (self.updates)(UiUpdate::Typing {
                        chat,
                        names: vec![],
                    });
                }
                if !self.logging_out {
                    (self.updates)(UiUpdate::Connection(Connection::Offline));
                }
            }
            // While logging out ourselves, wait for the result of that instead.
            Event::LoggedOut(_) if !self.logging_out => self.end = Some(End::LoggedOut),
            Event::PairingQrCode(qr) => (self.updates)(UiUpdate::PairingQr(qr.code.clone())),
            Event::PairingQrCodesExhausted(_) => (self.updates)(UiUpdate::PairingExpired),
            Event::PairSuccess(_) => {
                (self.updates)(UiUpdate::Connection(Connection::Connecting));
            }
            Event::PairError(_) => self.error("HP belum berhasil ditautkan. Scan kodenya lagi."),
            Event::QrScannedWithoutMultidevice(_) => {
                self.error("WhatsApp di HP terlalu lama. Perbarui dulu, lalu scan lagi.");
            }
            Event::ClientOutdated(_) => {
                self.error("WhatsApp menolak versi ini. Pakai Walrust versi terbaru.");
            }
            Event::TemporaryBan(_) => self.error(
                "WhatsApp memblokir nomor ini untuk sementara. Tutup Walrust dan cek WhatsApp di HP.",
            ),
            Event::StreamReplaced(_) => {
                self.error("Sesi ini dipakai aplikasi lain, jadi Walrust terputus.");
            }
            // Anything the hook already stored is skipped.
            Event::Messages(batch) if !batch.hook_committed => {
                self.ingest(|i| batch.iter().try_for_each(|m| i.live(m)))?;
            }
            Event::UndecryptableMessage(m) => self.ingest(|i| i.undecryptable(&m.info))?,
            Event::HistorySync(_) => {
                if let Some(n) = &self.network {
                    let _ = n.history.send(event.clone());
                }
            }
            Event::ServerAck(ack) if ack.class.as_deref() == Some("message") => {
                self.sending.remove(&ack.id);
                let status = if ack.error.is_some() {
                    Status::Failed
                } else {
                    Status::Sent
                };
                self.changed.extend(self.store.set_status(&ack.id, status)?);
                if let Some(time) = ack.timestamp.map(|t| t.as_secs()) {
                    self.clock_skew = time - now();
                    self.changed.extend(self.store.set_time(&ack.id, time)?);
                }
            }
            Event::Receipt(r) => self.receipt(r)?,
            Event::ChatPresence(p) => {
                let chat = self.store.canonical(&ingest::id(&p.source.chat))?;
                let address = ingest::id(&p.source.sender);
                if self.is_me(&address)? {
                    return Ok(());
                }
                let person = self.store.canonical(&address)?;
                if p.state == ChatActivity::Idle {
                    self.stopped_typing(&chat, &person)?;
                } else {
                    let until = Instant::now() + TYPING_SHOWN;
                    if self.typing.insert((chat.clone(), person), until).is_none() {
                        self.show_typing(&chat)?;
                    }
                }
            }
            Event::GroupUpdate(g) => {
                // Names and members both can have changed; ask instead of guessing.
                self.fetch_group(&ingest::id(&g.group_jid));
            }
            Event::PictureUpdate(p) => {
                let id = self.store.canonical(&ingest::id(&p.jid))?;
                if p.removed {
                    self.avatar_found(id, Some(avatars::Found::Nothing))?;
                } else if self.store.avatar(&id)?.is_some() {
                    self.asked.remove(&format!("avatar {id}"));
                    self.want_avatar(id)?;
                }
            }
            Event::ContactUpdate(c) => self.ingest(|i| i.contact(&c.jid, &c.action))?,
            Event::MarkChatAsReadUpdate(m) => {
                let chat = self.store.canonical(&ingest::id(&m.jid))?;
                let read = m.action.read == Some(true);
                if read {
                    self.store.set_unread(&chat, 0)?;
                }
                self.store.set_marked(&chat, !read)?;
                self.changed.insert(chat);
            }
            Event::PinUpdate(p) => {
                let chat = self.store.canonical(&ingest::id(&p.jid))?;
                let since = match p.action.pinned {
                    Some(true) => p.timestamp.as_secs().max(1),
                    _ => 0,
                };
                self.store.set_pinned(&chat, since)?;
                self.changed.insert(chat);
            }
            Event::ArchiveUpdate(a) => {
                let chat = self.store.canonical(&ingest::id(&a.jid))?;
                self.store
                    .set_archived(&chat, a.action.archived == Some(true))?;
                self.changed.insert(chat);
            }
            Event::StarUpdate(s) => {
                let who = s.participant_jid.as_ref();
                let key = self.key(&s.chat_jid, who, s.from_me, &s.message_id)?;
                if self.store.set_starred(&key, s.action.starred == Some(true))? {
                    self.changed.insert(key.chat);
                }
            }
            Event::MuteUpdate(m) => {
                let chat = self.store.canonical(&ingest::id(&m.jid))?;
                let until = match m.action.muted {
                    Some(true) => ingest::muted_until(m.action.mute_end_timestamp.unwrap_or(-1)),
                    _ => 0,
                };
                self.store.set_muted(&chat, until)?;
                self.changed.insert(chat);
            }
            Event::ClearChatUpdate(c) => {
                let chat = self.store.canonical(&ingest::id(&c.jid))?;
                self.store.clear_chat(&chat)?;
                self.changed.insert(chat);
            }
            Event::DeleteChatUpdate(c) => {
                let chat = self.store.canonical(&ingest::id(&c.jid))?;
                self.store.delete_chat(&chat)?;
                self.changed.insert(chat);
            }
            Event::DeleteMessageForMeUpdate(d) => {
                let who = d.participant_jid.as_ref();
                let key = self.key(&d.chat_jid, who, d.from_me, &d.message_id)?;
                if self.store.delete_message(&key)? {
                    self.changed.insert(key.chat);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The stored key of a message as the phone names it.
    fn key(&self, chat: &Jid, who: Option<&Jid>, from_me: bool, id: &str) -> Result<MessageKey> {
        let chat = self.store.canonical(&ingest::id(chat))?;
        let sender = match (who, from_me) {
            (_, true) => String::new(),
            (Some(p), false) => self.store.canonical(&ingest::id(p))?,
            (None, false) => chat.clone(),
        };
        Ok(MessageKey {
            chat,
            sender,
            id: id.into(),
        })
    }

    fn start_chat(&mut self, id: &str) -> Result<()> {
        let id = self.store.canonical(id)?;
        self.store.start_chat(&id)?;
        self.changed.insert(id.clone());
        (self.updates)(UiUpdate::Started(id));
        Ok(())
    }

    fn chat_changed(&mut self, chat: String, action: ChatAction) -> Result<()> {
        match action {
            ChatAction::Pin(on) => {
                let since = if on { self.server_now() } else { 0 };
                self.store.set_pinned(&chat, since)?;
            }
            ChatAction::Archive(on) => {
                self.store.set_archived(&chat, on)?;
                // WhatsApp unpins what is archived.
                if on {
                    self.store.set_pinned(&chat, 0)?;
                }
            }
            ChatAction::Mute(until) => self.store.set_muted(&chat, until)?,
            ChatAction::Unread(on) => {
                self.store.set_marked(&chat, on)?;
            }
            ChatAction::Block(blocked) => {
                let id = chat.clone();
                (self.updates)(UiUpdate::Blocked { id, blocked });
            }
            ChatAction::Delete => self.store.delete_chat(&chat)?,
            ChatAction::Timer(seconds) => self.store.set_expiration(&chat, seconds)?,
            ChatAction::Rename(name) => self.store.upsert_chat(&chat, &name, true)?,
            ChatAction::Leave if chat.ends_with("@newsletter") => self.store.delete_chat(&chat)?,
            // What was written there stays readable.
            ChatAction::Leave => {}
            ChatAction::Add(_) | ChatAction::Remove(_) | ChatAction::Admin(..) => {
                self.load_info(&chat)?;
            }
        }
        self.changed.insert(chat);
        Ok(())
    }

    /// Asks WhatsApp first: the phone and this PC must not disagree.
    fn chat_action(&mut self, chat: &str, action: ChatAction) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let Ok(jid) = chat.parse::<Jid>() else {
            return Ok(());
        };
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        let newest = self.store.newest(&chat)?;
        #[cfg(test)]
        if self.network.is_none() {
            return self.chat_changed(chat, action);
        }
        self.ask(move |client| async move {
            let range = || Some(whatsapp_rust::message_range(newest, None, []));
            let actions = client.chat_actions();
            let done = match action {
                ChatAction::Pin(true) => actions.pin_chat(&jid).await.is_ok(),
                ChatAction::Pin(false) => actions.unpin_chat(&jid).await.is_ok(),
                ChatAction::Archive(true) => actions.archive_chat(&jid, range()).await.is_ok(),
                ChatAction::Archive(false) => actions.unarchive_chat(&jid, range()).await.is_ok(),
                ChatAction::Mute(0) => actions.unmute_chat(&jid).await.is_ok(),
                ChatAction::Mute(i64::MAX) => actions.mute_chat(&jid).await.is_ok(),
                ChatAction::Mute(until) => {
                    let until = until.saturating_mul(1000);
                    actions.mute_chat_until(&jid, until).await.is_ok()
                }
                ChatAction::Unread(on) => {
                    let marked = actions.mark_chat_as_read(&jid, !on, range()).await;
                    marked.is_ok()
                }
                ChatAction::Block(true) => client.blocking().block(&jid).await.is_ok(),
                ChatAction::Block(false) => client.blocking().unblock(&jid).await.is_ok(),
                ChatAction::Delete => actions.delete_chat(&jid, true, range()).await.is_ok(),
                ChatAction::Timer(seconds) if jid.is_group() => {
                    let set = client.groups().set_ephemeral(&jid, seconds).await;
                    set.is_ok()
                }
                ChatAction::Timer(seconds) => {
                    let chat = jid.clone();
                    let set = client.set_chat_disappearing_timer(chat, seconds).await;
                    set.is_ok()
                }
                ChatAction::Leave if jid.is_newsletter() => {
                    client.newsletter().leave(&jid).await.is_ok()
                }
                ChatAction::Leave => client.groups().leave(&jid).await.is_ok(),
                ref change => change_group(&client, &jid, change).await,
            };
            Some(match done {
                true => From::ChatChanged(chat, action),
                false => From::Problem("WhatsApp belum menerima perubahan ini. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    /// Stars a message, or deletes it on our own devices only.
    fn own_change(&mut self, target: MessageKey, star: Option<bool>) -> Result<()> {
        let key = self.current_key(target)?;
        let Some(m) = self.store.message(&key)? else {
            return Ok(());
        };
        let done = match star {
            Some(on) => From::Starred(key.clone(), on),
            None => From::DeletedForMe(key.clone()),
        };
        // WhatsApp does not know it, so there is nothing to tell.
        if m.status == Status::Failed && star.is_none() {
            return self.input(done);
        }
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        let (Ok(chat), author) = (key.chat.parse::<Jid>(), m.address.parse::<Jid>().ok()) else {
            return Ok(());
        };
        let time = m.cursor.timestamp;
        self.ask(move |client| async move {
            let id = whatsapp_rust::MessageId::new(&key.id).ok()?;
            let from_me = key.from_me();
            let author = author.filter(|_| !from_me && chat.is_group());
            let target =
                whatsapp_rust::MessageRef::new(&chat, id, author.as_ref(), from_me).ok()?;
            let actions = client.chat_actions();
            let accepted = match star {
                Some(true) => actions.star_message(&target).await.is_ok(),
                Some(false) => actions.unstar_message(&target).await.is_ok(),
                None => {
                    let deleted = actions.delete_message_for_me(&target, true, Some(time));
                    deleted.await.is_ok()
                }
            };
            Some(match accepted {
                true => done,
                false => From::Problem("WhatsApp belum menerima perubahan ini. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    fn load_info(&mut self, id: &str) -> Result<()> {
        let id = self.store.canonical(id)?;
        let Ok(jid) = id.parse::<Jid>() else {
            return Ok(());
        };
        self.ask(move |client| async move {
            let mut info = Info {
                id,
                ..Info::default()
            };
            if jid.is_group() {
                let group = client.groups().fetch_metadata(&jid).await.ok()?;
                info.about = group.description.clone().unwrap_or_default();
                let members = group.participants.iter();
                let members = members.map(|p| (p.jid.clone(), p.is_admin())).collect();
                return Some(From::Info(info, members));
            }
            let found = client
                .contacts()
                .get_user_info(std::slice::from_ref(&jid))
                .await;
            let found = found.ok().and_then(|all| all.into_values().next());
            info.about = found.and_then(|f| f.status).unwrap_or_default();
            info.blocked = client.blocking().is_blocked(&jid).await.unwrap_or(false);
            Some(From::Info(info, vec![]))
        });
        Ok(())
    }

    fn join_group(&self, code: String) {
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

    fn follow_channel(&self, code: String) {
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

    fn create_group(&self, name: String, people: Vec<String>) {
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

    fn load_invite(&self, chat: &str) {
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

    /// `who` is an id, or a phone number as people write it.
    fn find_and_start(&mut self, who: &str) -> Result<()> {
        if who.contains('@') {
            return self.start_chat(who);
        }
        if let Some((_, code)) = who.split_once("chat.whatsapp.com/") {
            self.join_group(code.into());
            return Ok(());
        }
        if let Some((_, code)) = who.split_once("whatsapp.com/channel/") {
            self.follow_channel(code.into());
            return Ok(());
        }
        let own = self.network.as_ref().and_then(|n| n.client.pn());
        let own = own.map_or(String::new(), |j| j.user.to_string());
        let Some(number) = full_number(who, &own) else {
            self.error("Tulis nomor dengan kode negara, misalnya +62 812 3456 7890.");
            return Ok(());
        };
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        self.ask(|client| async move {
            let asked = [Jid::pn(number)];
            Some(match client.contacts().is_on_whatsapp(&asked).await {
                Ok(found) => match found.into_iter().find(|f| f.is_registered) {
                    Some(f) => {
                        let pn = f.pn_jid.unwrap_or(f.jid);
                        From::Found(pn, f.lid)
                    }
                    None => From::Problem("Nomor ini tidak memakai WhatsApp.".into()),
                },
                Err(_) => From::Problem("Nomor belum bisa dicek. Coba lagi.".into()),
            })
        });
        Ok(())
    }

    fn connected(&mut self) -> Result<()> {
        self.online = true;
        if let Some(n) = &self.network {
            let own = [n.client.pn(), n.client.lid()];
            self.me = own.iter().flatten().map(ingest::id).collect();
            let name = n.client.push_name();
            if let [Some(pn), Some(lid)] = own {
                self.ingest(|i| i.link(&lid, &pn))?;
            }
            // So that people mentioning us appear to mention a name.
            if let (Some(me), false) = (self.me.first(), name.is_empty()) {
                self.store.set_push_name(me, &name)?;
            }
        }
        self.show_me()?;
        self.store.upsert_chat(STATUS, "Status", true)?;
        self.changed.insert(STATUS.into());
        (self.updates)(UiUpdate::Connection(Connection::Online));
        self.job(Job::Online(self.focused));
        self.watch_open();
        for id in std::mem::take(&mut self.faces) {
            self.want_avatar(id)?;
        }
        if self.asked.insert("groups".into()) {
            self.ask(|client| async move {
                let groups = client.groups().list_participating().await.ok()?;
                let groups = groups.into_iter().map(|g| {
                    (
                        ingest::id(&g.id),
                        g.subject.unwrap_or_default(),
                        g.participant_count,
                    )
                });
                Some(From::Groups(groups.collect()))
            });
        }
        // Contacts, mutes, pins and stars, which earlier versions did not keep.
        if self.store.has_todo("resync")? && self.asked.insert("resync".into()) {
            self.ask(|client| async move {
                let wanted = [
                    WAPatchName::CriticalUnblockLow,
                    WAPatchName::RegularHigh,
                    WAPatchName::RegularLow,
                ];
                let report = client
                    .resync_app_state(wanted, AppStateResyncMode::Snapshot)
                    .await;
                report.ok()?.all_synced().then_some(From::Resynced)
            });
        }
        self.send_pending()?;
        self.send_reads()
    }

    fn receipt(&mut self, r: &whatsapp_rust::types::events::Receipt) -> Result<()> {
        let status = match r.r#type {
            ReceiptType::Delivered | ReceiptType::Inactive => Status::Delivered,
            ReceiptType::Read | ReceiptType::Played => Status::Read,
            ReceiptType::ReadSelf | ReceiptType::PlayedSelf => {
                let chat = self.store.canonical(&ingest::id(&r.source.chat))?;
                let ids: Vec<String> = r.message_ids.iter().map(|i| i.to_string()).collect();
                if self.store.read_elsewhere(&chat, &ids)? {
                    self.changed.insert(chat);
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        let person = ingest::id(&r.source.sender);
        // Our own other devices report back too; that is not the recipient.
        if r.source.is_from_me || self.is_me(&person)? {
            return Ok(());
        }
        let person = self.store.canonical(&person)?;
        for id in &r.message_ids {
            let changed = if r.source.chat.server == Server::Group {
                self.store.group_receipt(id, &person, status)?
            } else {
                self.store.set_status(id, status)?
            };
            self.changed.extend(changed);
        }
        Ok(())
    }

    fn stopped_typing(&mut self, chat: &str, person: &str) -> Result<()> {
        if self
            .typing
            .remove(&(chat.to_string(), person.to_string()))
            .is_some()
        {
            self.show_typing(chat)?;
        }
        Ok(())
    }

    fn show_typing(&self, chat: &str) -> Result<()> {
        let mut names = Vec::new();
        for (_, person) in self.typing.keys().filter(|(c, _)| c == chat) {
            names.push(self.store.person_name(person)?);
        }
        names.sort();
        (self.updates)(UiUpdate::Typing {
            chat: chat.into(),
            names,
        });
        Ok(())
    }

    fn say_typing(&self, chat: &str, active: bool) {
        if self.online
            && let Ok(chat) = chat.parse()
        {
            self.job(Job::Typing { chat, active });
        }
    }

    /// Keeps up with the chat on screen; both kinds of news end with the connection.
    fn watch_open(&mut self) {
        let chat = self.open.clone();
        if !self.online || chat.is_empty() || chat == STATUS {
            return;
        }
        if chat.ends_with("@newsletter") {
            if self.watched.insert(chat.clone()) {
                self.load_posts(&chat);
            }
            return;
        }
        if chat.ends_with("@g.us") {
            // Names, members and size of a group.
            if self.asked.insert(format!("members {chat}")) {
                self.fetch_group(&chat);
            }
        } else if let Ok(jid) = chat.parse()
            && self.watched.insert(chat)
        {
            // Someone typing is reported only for people we asked about.
            self.job(Job::Watch(jid));
        }
    }

    /// Tells the UI whose account this is.
    fn show_me(&mut self) -> Result<()> {
        let Some(own) = self.network.as_ref().and_then(|n| n.client.pn()) else {
            return Ok(());
        };
        let id = ingest::id(&own);
        let name = self.store.person_name(&id)?;
        (self.updates)(UiUpdate::Me { id, name });
        Ok(())
    }

    fn load_avatar(&mut self, id: &str) -> Result<()> {
        let id = self.store.canonical(id)?;
        if id == STATUS {
            let picture = None;
            (self.updates)(UiUpdate::Avatar { id, picture });
            return Ok(());
        }
        let stored = self.store.avatar(&id)?;
        let checked = stored.as_ref().map_or(0, |a| a.checked);
        if let Some(stored) = stored {
            let picture = media::load_avatar(&stored.jpeg);
            (self.updates)(UiUpdate::Avatar {
                id: id.clone(),
                picture,
            });
        }
        if (now() - checked).abs() >= AVATAR_FRESH {
            self.want_avatar(id)?;
        }
        Ok(())
    }

    fn want_avatar(&mut self, id: String) -> Result<()> {
        if !self.online {
            self.faces.insert(id);
        } else if self.asked.insert(format!("avatar {id}"))
            && let Some(n) = &self.network
        {
            let known = self.store.avatar(&id)?.map(|a| a.picture);
            let known = known.filter(|picture| !picture.is_empty());
            let _ = n.avatars.send((id, known));
        }
        Ok(())
    }

    fn avatar_found(&mut self, id: String, found: Option<avatars::Found>) -> Result<()> {
        let (picture, jpeg) = match found {
            // Asked again with the next connection.
            None => {
                self.faces.insert(id);
                return Ok(());
            }
            Some(avatars::Found::Same) => return self.store.avatar_checked(&id, now()),
            Some(avatars::Found::Nothing) => (String::new(), vec![]),
            Some(avatars::Found::New { picture, jpeg }) => (picture, jpeg),
        };
        let shown = media::load_avatar(&jpeg);
        let avatar = Avatar {
            picture,
            jpeg,
            checked: now(),
        };
        self.store.set_avatar(&id, &avatar)?;
        (self.updates)(UiUpdate::Avatar { id, picture: shown });
        Ok(())
    }

    fn command(&mut self, command: Command) -> Result<()> {
        if let Command::LoadMessages { chat, before: None } | Command::LoadFrom { chat, .. } =
            &command
        {
            if self.open != *chat {
                // The next visit to a channel looks for news again.
                self.watched.retain(|c| !c.ends_with("@newsletter"));
            }
            self.open.clone_from(chat);
            self.watch_open();
        }
        if handle_local(self.store, &command, self.updates)? {
            return Ok(());
        }
        match command {
            Command::SendText {
                chat,
                text,
                quoted,
                mentions,
            } => {
                let chat = self.store.canonical(&chat)?;
                let chat = self.answer_status(chat, quoted.as_ref())?;
                if !self.may_post(&chat)? {
                    return Ok(());
                }
                if self.writing.take().is_some() {
                    self.say_typing(&chat, false);
                }
                let (body, mentions) = to_wire(text, mentions);
                self.queue(Outgoing {
                    chat,
                    kind: Kind::Text,
                    body,
                    mentions,
                    quoted_id: quoted.map(|q| q.id),
                    forwarded: false,
                    media: None,
                })?;
                self.send_pending()?;
            }
            Command::SendFiles {
                chat,
                files,
                kind,
                caption,
                quoted,
                mentions,
            } => {
                let chat = self.store.canonical(&chat)?;
                let chat = self.answer_status(chat, quoted.as_ref())?;
                if !self.may_post(&chat)? {
                    return Ok(());
                }
                let (caption, mentions) = to_wire(caption, mentions);
                self.prepare(chat, files, kind, caption, quoted.map(|q| q.id), mentions);
            }
            Command::SendVoice {
                chat,
                voice,
                quoted,
            } => {
                let chat = self.store.canonical(&chat)?;
                let chat = self.answer_status(chat, quoted.as_ref())?;
                match media::prepare_voice(&self.folder, voice) {
                    Ok(file) => {
                        self.queue(Outgoing {
                            chat,
                            kind: Kind::Audio,
                            body: String::new(),
                            mentions: vec![],
                            quoted_id: quoted.map(|q| q.id),
                            forwarded: false,
                            media: Some(file),
                        })?;
                        self.send_pending()?;
                    }
                    Err(e) => self.error(&format!("Pesan suara tidak bisa disimpan: {e}")),
                }
            }
            Command::LoadPicture { row, side, full } => {
                // A video is fetched only to be played.
                if let Some(video) = self.store.media(row)?
                    && video.mime.starts_with("video/")
                {
                    let preview = media::load_thumbnail(row, &video.thumbnail);
                    let shown = preview.map_or_else(
                        || media::dark(row),
                        |p| Picture {
                            preview: false,
                            ..p
                        },
                    );
                    (self.updates)(UiUpdate::Picture(shown));
                    return Ok(());
                }
                self.with_file(row, Then::Show { side, full })?;
            }
            Command::LoadAvatar { id } => self.load_avatar(&id)?,
            Command::ViewAvatar { id, side } => {
                if !self.online {
                    self.error("Sedang offline. Coba lagi setelah tersambung.");
                    return Ok(());
                }
                self.ask(|client| async move {
                    let kind = whatsapp_rust::ProfilePictureType::Full;
                    let picture = match avatars::fetch(&client, &id, kind, None).await {
                        Some(avatars::Found::New { jpeg, .. }) => {
                            let decoding =
                                tokio::task::spawn_blocking(move || media::load_bytes(&jpeg, side));
                            decoding.await.ok().flatten()
                        }
                        _ => None,
                    };
                    Some(From::AvatarFull(id, picture))
                });
            }
            Command::OpenFile { row } => self.with_file(row, Then::Open)?,
            Command::PlayFile { row } => self.with_file(row, Then::Play)?,
            Command::Chat { chat, action } => self.chat_action(&chat, action)?,
            Command::Star { target, on } => self.own_change(target, Some(on))?,
            Command::DeleteForMe { target } => self.own_change(target, None)?,
            Command::LoadInfo { id } => self.load_info(&id)?,
            Command::CreatePoll {
                chat,
                question,
                options,
                many,
            } => self.create_poll(&chat, question, options, many)?,
            Command::Vote { target, options } => self.vote(target, options)?,
            Command::Pin { target, on } => self.change(target, Change::Pin(on))?,
            Command::CreateGroup { name, people } => self.create_group(name, people),
            Command::LoadInvite { chat } => self.load_invite(&chat),
            Command::SaveName(name) => self.save_name(name),
            Command::SaveAbout(about) => self.save_about(about),
            Command::SavePhoto(file) => self.save_photo(file),
            Command::LoadPrivacy => self.load_account(),
            Command::SetPrivacy(item, who) => self.set_privacy(item, who),
            Command::LoadChannels => self.load_channels(),
            Command::StartChat { who } => self.find_and_start(&who)?,
            Command::SaveFile { row, to } => self.with_file(row, Then::Save(to))?,
            Command::Forward { source, chats } => {
                let source = self.current_key(source)?;
                let Some(m) = self.store.message(&source)? else {
                    self.error("Pesan ini sudah tidak ada, jadi tidak bisa diteruskan.");
                    return Ok(());
                };
                let media = self.store.media(m.cursor.row)?;
                let known = matches!(m.kind, Kind::Text | Kind::Card) || media.is_some();
                if !known || m.revoked {
                    self.error("Pesan jenis ini belum bisa diteruskan.");
                    return Ok(());
                }
                if media.as_ref().is_some_and(|m| m.source.is_empty()) {
                    self.error("File ini belum selesai dikirim. Teruskan setelah terkirim.");
                    return Ok(());
                }
                let old = self.server_now() - m.cursor.timestamp > FILE_KEPT;
                // Names instead of mentions: forwarding must not notify anyone.
                for chat in chats {
                    let chat = self.store.canonical(&chat)?;
                    let media = match media.clone() {
                        // WhatsApp may have deleted it, so ours is uploaded again.
                        Some(m) if old => match media::duplicate(&self.folder, &m) {
                            Ok(file) => Some(Media {
                                file,
                                source: vec![],
                                ..m
                            }),
                            Err(_) => {
                                self.error("File ini sudah lama. Buka dulu, lalu teruskan lagi.");
                                break;
                            }
                        },
                        // WhatsApp already has the file. It is fetched here again if looked at.
                        media => media.map(|m| Media {
                            file: String::new(),
                            ..m
                        }),
                    };
                    self.queue(Outgoing {
                        chat,
                        // Places and contacts are passed on in words.
                        kind: if m.kind == Kind::Card {
                            Kind::Text
                        } else {
                            m.kind
                        },
                        body: m.body.clone(),
                        mentions: vec![],
                        quoted_id: None,
                        forwarded: true,
                        media,
                    })?;
                }
                self.send_pending()?;
            }
            Command::Retry { target } => {
                if self.store.retry(&target.id)? {
                    self.changed.insert(self.store.canonical(&target.chat)?);
                    self.send_pending()?;
                }
            }
            Command::React { target, emoji } => self.change(target, Change::React(emoji))?,
            Command::Edit {
                target,
                text,
                mentions,
            } => {
                let (body, mentions) = to_wire(text, mentions);
                self.change(target, Change::Edit { body, mentions })?;
            }
            Command::Revoke { target } => {
                match self.store.message(&self.current_key(target.clone())?)? {
                    // WhatsApp never got it, so there is nothing to take back.
                    Some(m) if m.status == Status::Failed && target.from_me() => {
                        self.store.delete_message(&m.key)?;
                        self.changed.insert(m.key.chat);
                    }
                    _ => self.change(target, Change::Revoke)?,
                }
            }
            Command::MarkRead { chat } => {
                let chat = self.store.canonical(&chat)?;
                if self.store.mark_read(&chat)? {
                    self.changed.insert(chat);
                    self.send_reads()?;
                }
            }
            Command::LoadMembers { chat } => {
                // Those who wrote here are known at once; the full list follows.
                let members = self.store.senders(&chat)?;
                (self.updates)(UiUpdate::Members {
                    chat: chat.clone(),
                    members,
                });
                self.fetch_group(&chat);
            }
            Command::Typing { chat } => {
                let now = Instant::now();
                let said = match &self.writing {
                    Some((c, _, said)) if *c == chat && now < *said + TYPING_REPEAT => *said,
                    _ => {
                        self.say_typing(&chat, true);
                        now
                    }
                };
                self.writing = Some((chat, now, said));
            }
            Command::Focus(focused) => {
                self.focused = focused;
                if self.online {
                    self.job(Job::Online(focused));
                }
            }
            Command::NewQr => self.end = Some(End::Restart),
            Command::LogOut => {
                self.logging_out = true;
                (self.updates)(UiUpdate::Connection(Connection::Connecting));
                self.ask(|client| async move {
                    let report = timeout(Duration::from_secs(20), client.logout()).await;
                    let confirmed = report.is_ok_and(|r| {
                        matches!(r.deregistration, DeregistrationOutcome::Confirmed)
                    });
                    Some(From::LoggedOut(confirmed))
                });
            }
            // Handled by `handle_local`.
            Command::LoadChats
            | Command::LoadMessages { .. }
            | Command::LoadFrom { .. }
            | Command::Reload { .. }
            | Command::LoadSettings
            | Command::LoadStarred
            | Command::FindPeople { .. }
            | Command::LoadShared { .. }
            | Command::SaveSettings(_)
            | Command::Search { .. }
            | Command::SaveDraft { .. } => {}
        }
        Ok(())
    }

    /// Stores a message of ours as pending.
    fn queue(&mut self, m: Outgoing) -> Result<()> {
        let chat = m.chat;
        let id = match &self.network {
            Some(n) => n.client.generate_message_id().into_string(),
            None => format!("test-{}", self.store.pending()?.len()),
        };
        let expiration = match chat.as_str() {
            STATUS => ingest::STATUS_SHOWN as u32,
            _ => self.store.expiration(&chat)?,
        };
        // Always below what is already there, whatever the clocks say. The server's
        // acknowledgement brings the exact time.
        let timestamp = self.server_now().max(self.store.newest(&chat)?);
        self.store.insert_message(&NewMessage {
            key: MessageKey {
                chat: chat.clone(),
                sender: String::new(),
                id,
            },
            timestamp,
            kind: m.kind,
            body: m.body,
            quoted_id: m.quoted_id,
            status: Status::Pending,
            address: String::new(),
            mentions: m.mentions,
            forwarded: m.forwarded,
            expires_at: (expiration > 0).then(|| timestamp + i64::from(expiration)),
            media: m.media,
        })?;
        self.changed.insert(chat);
        Ok(())
    }

    /// Hands every pending message to the outbox, oldest first. One left over from an
    /// earlier attempt keeps its id, so recipients never see it twice.
    fn send_pending(&mut self) -> Result<()> {
        if !self.online {
            return Ok(());
        }
        for m in self.store.pending()? {
            // Ticks in a group need to know how many people are in it.
            let group = &m.key.chat;
            if group.ends_with("@g.us")
                && !self.store.has_members(group)?
                && self.asked.insert(format!("members {group}"))
            {
                self.fetch_group(group);
            }
            let row = m.cursor.row;
            let media = self.store.media(row)?;
            if m.kind != Kind::Text && media.is_none() {
                self.store.set_status(&m.key.id, Status::Failed)?;
                continue;
            }
            if let Some(media) = &media
                && media.source.is_empty()
            {
                // Uploads run on their own, so a large file does not hold up the rest.
                if self.uploading.insert(row) {
                    self.upload(row, m.key.id, media.clone());
                }
                continue;
            }
            if !self.sending.insert(m.key.id.clone()) {
                continue;
            }
            let Ok(chat) = m.key.chat.parse() else {
                self.store.set_status(&m.key.id, Status::Failed)?;
                continue;
            };
            if m.key.chat == STATUS {
                let body = match &media {
                    Some(media) => crate::view::caption(&m.body, &media.name).into(),
                    None => m.body,
                };
                match self.status_people()? {
                    Some(people) => self.job(Job::Status {
                        id: m.key.id,
                        body,
                        media,
                        people,
                    }),
                    None => {
                        self.store.set_status(&m.key.id, Status::Failed)?;
                    }
                }
                continue;
            }
            let quoted = match self.store.quoted_id(&m.key.id)? {
                Some(id) => match self.store.message_by_id(&m.key.chat, &id)? {
                    Some(m) => Some(quoted_message(m)),
                    None => self.store.message_by_id(STATUS, &id)?.map(quoted_message),
                },
                None => None,
            };
            let expiration = self.store.expiration(&m.key.chat)?;
            let body = match &media {
                Some(media) => crate::view::caption(&m.body, &media.name).into(),
                None => m.body,
            };
            let (body, mentions) = to_wire(body, m.mentions);
            self.job(Job::Text {
                id: m.key.id,
                chat,
                body,
                mentions,
                quoted,
                forwarded: m.forwarded,
                expiration,
                media,
            });
        }
        Ok(())
    }

    /// Copies our files into the media folder, then queues them one after the other.
    fn prepare(
        &self,
        chat: String,
        files: Vec<PathBuf>,
        kind: Kind,
        mut caption: String,
        mut quoted_id: Option<String>,
        mut mentions: Vec<String>,
    ) {
        let Some(n) = &self.network else { return };
        let (inbox, folder) = (n.inbox.clone(), self.folder.clone());
        tokio::task::spawn_blocking(move || {
            for file in files {
                let prepared = match kind {
                    Kind::Image => media::prepare_photo(&folder, &file),
                    Kind::Video => media::prepare_video(&folder, &file),
                    _ => media::prepare_document(&folder, &file),
                };
                let answer = prepared.map(|media| {
                    let caption = std::mem::take(&mut caption);
                    Outgoing {
                        chat: chat.clone(),
                        kind,
                        body: ingest::with_name(&media.name, &caption),
                        mentions: std::mem::take(&mut mentions),
                        quoted_id: quoted_id.take(),
                        forwarded: false,
                        media: Some(media),
                    }
                });
                let _ = inbox.send(match answer {
                    Ok(outgoing) => From::Prepared(Box::new(outgoing)),
                    Err(problem) => From::Problem(problem),
                });
            }
        });
    }

    fn upload(&self, row: i64, id: String, media: Media) {
        let folder = self.folder.clone();
        self.ask(|client| async move {
            let limit = transfer_time(media.size);
            let sent = timeout(limit, files::upload(&client, &folder, row, &media)).await;
            let source = sent.ok().flatten();
            Some(From::Uploaded { row, id, source })
        });
    }

    /// Does `then` with a message's file, after downloading it if necessary.
    fn with_file(&mut self, row: i64, then: Then) -> Result<()> {
        let Some(media) = self.store.media(row)? else {
            self.no_file(row, then);
            return Ok(());
        };
        if !media.file.is_empty() {
            let path = self.folder.join(&media.file);
            if path.exists() {
                self.use_file(row, path, &media, then);
                return Ok(());
            }
            self.store.forget_file(row)?;
        }
        if let (Then::Show { full: false, .. }, false) = (&then, media.thumbnail.is_empty())
            && let Some(preview) = media::load_thumbnail(row, &media.thumbnail)
        {
            (self.updates)(UiUpdate::Picture(preview));
        }
        let message = self.store.message_at(row)?;
        let (true, false, Some(m)) = (self.online, media.source.is_empty(), message) else {
            self.no_file(row, then);
            return Ok(());
        };
        let Ok(chat) = m.key.chat.parse() else {
            self.no_file(row, then);
            return Ok(());
        };
        if !matches!(then, Then::Show { .. }) {
            (self.updates)(UiUpdate::Busy { row, busy: true });
        }
        let waiting = self.fetching.entry(row).or_default();
        waiting.push(then);
        if waiting.len() > 1 {
            return Ok(());
        }
        let origin = files::Origin {
            chat,
            author: m.address.parse().ok().filter(|_| !m.key.from_me()),
            id: m.key.id,
        };
        let folder = self.folder.clone();
        self.ask(|client| async move {
            let limit = transfer_time(media.size);
            let found = files::download(&client, &folder, row, &media, origin);
            Some(From::Fetched(
                row,
                timeout(limit, found).await.ok().flatten(),
            ))
        });
        Ok(())
    }

    fn no_file(&self, row: i64, then: Then) {
        if matches!(then, Then::Show { .. }) {
            return (self.updates)(UiUpdate::PictureFailed(row));
        }
        self.error(if self.online {
            "File ini sudah tidak ada di WhatsApp. Coba buka chat ini di HP."
        } else {
            "Sedang offline. Coba lagi setelah tersambung."
        });
    }

    fn fetched(&mut self, row: i64, found: Option<(String, Option<Vec<u8>>)>) -> Result<()> {
        let waiting = self.fetching.remove(&row).unwrap_or_default();
        (self.updates)(UiUpdate::Busy { row, busy: false });
        if let Some((file, source)) = found {
            if let Some(source) = source {
                self.store.set_source(row, &source)?;
            }
            // The message can be deleted while its file is on the way.
            if !self.store.set_file(row, &file)? {
                media::delete(&self.folder, &file);
            }
        }
        match self.store.media(row)?.filter(|m| !m.file.is_empty()) {
            Some(media) => {
                for then in waiting {
                    self.use_file(row, self.folder.join(&media.file), &media, then);
                }
            }
            None => waiting.into_iter().for_each(|then| self.no_file(row, then)),
        }
        Ok(())
    }

    fn use_file(&self, row: i64, path: PathBuf, media: &Media, then: Then) {
        let Some(n) = &self.network else { return };
        let (inbox, decoding) = (n.inbox.clone(), n.decoding.clone());
        let untrusted = !media.name.is_empty();
        let sticker = media.mime == "image/webp" && !untrusted;
        if matches!(then, Then::Play) {
            return (self.updates)(UiUpdate::Play { row, path });
        }
        tokio::spawn(async move {
            let _turn = match &then {
                Then::Show { .. } => decoding.acquire_owned().await.ok(),
                _ => None,
            };
            let work = tokio::task::spawn_blocking(move || match then {
                Then::Show { side, full } => {
                    let picture = match sticker {
                        true => media::load_sticker(row, &path, side),
                        false => media::load(row, &path, side),
                    };
                    Some(From::Decoded(row, picture.map(|p| Picture { full, ..p })))
                }
                Then::Play => None,
                Then::Open => media::open(&path)
                    .err()
                    .map(|e| From::Problem(format!("File tidak bisa dibuka: {e}"))),
                Then::Save(to) => match std::fs::copy(&path, &to) {
                    Ok(_) => {
                        if untrusted {
                            media::mark_untrusted(&to);
                        }
                        None
                    }
                    Err(e) => Some(From::Problem(format!("File tidak bisa disimpan: {e}"))),
                },
            });
            if let Ok(Some(answer)) = work.await {
                let _ = inbox.send(answer);
            }
        });
    }

    fn send_reads(&self) -> Result<()> {
        if !self.online {
            return Ok(());
        }
        for reads in self.store.unsent_reads()? {
            let Ok(jid) = reads.chat.parse() else {
                continue;
            };
            let by_sender = reads.by_sender.into_iter();
            self.job(Job::Read {
                chat: reads.chat,
                jid,
                count: reads.count,
                by_sender: by_sender
                    .filter_map(|(address, ids)| Some((address.parse().ok()?, ids)))
                    .collect(),
            });
        }
        Ok(())
    }

    fn change(&mut self, target: MessageKey, change: Change) -> Result<()> {
        if !self.online {
            self.error("Sedang offline. Coba lagi setelah tersambung.");
            return Ok(());
        }
        if !target.from_me() && !matches!(change, Change::React(_) | Change::Pin(_)) {
            self.error("Hanya pesan sendiri yang bisa diubah.");
            return Ok(());
        }
        let target = self.current_key(target)?;
        let Some(m) = self.store.message(&target)? else {
            self.error("Pesan ini sudah tidak ada.");
            return Ok(());
        };
        if m.status <= Status::Pending && target.from_me() {
            self.error("Pesan ini belum terkirim.");
            return Ok(());
        }
        if target.chat == STATUS && change == Change::Revoke {
            return self.revoke_status(&m);
        }
        if let Ok(chat) = target.chat.parse() {
            self.job(Job::Change {
                chat,
                author: m.address.parse().ok().filter(|_| !target.from_me()),
                target,
                change,
            });
        }
        Ok(())
    }
}

async fn change_group(client: &Client, group: &Jid, change: &ChatAction) -> bool {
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

/// Generous, but a stalled transfer must end some day: 64 kB per second at least.
fn transfer_time(size: u64) -> Duration {
    Duration::from_secs(120 + size / (64 << 10))
}

/// Digits with the country code. Numbers written the local way get that of `own`.
fn full_number(written: &str, own: &str) -> Option<String> {
    let digits: String = written.chars().filter(char::is_ascii_digit).collect();
    let odd = |c: char| !c.is_ascii_digit() && !" +-().".contains(c);
    let number = match digits.strip_prefix('0') {
        _ if written.chars().any(odd) => return None,
        Some(rest) if rest.starts_with('0') => rest[1..].into(),
        // Which part of our number is the country code is known only for Indonesia.
        Some(rest) if own.starts_with("62") => format!("62{rest}"),
        Some(_) => return None,
        None => digits,
    };
    (8..=15).contains(&number.len()).then_some(number)
}

fn quoted_message(m: Message) -> Quoted {
    let from_me = m.key.from_me();
    Quoted {
        id: m.key.id,
        status: m.key.chat == STATUS,
        author: m.address.parse().ok().filter(|_| !from_me),
        quote: crate::model::Quote {
            from_me,
            author: String::new(),
            kind: Some(m.kind),
            body: m.body,
        },
    }
}

/// Turns `@name` into the `@<user>` form WhatsApp uses, for people still in the text.
fn to_wire(mut text: String, mut mentions: Vec<Mention>) -> (String, Vec<String>) {
    // Longest first, so "@Ani" does not cut "@Anita" in half.
    mentions.sort_by_key(|m| std::cmp::Reverse(m.name.len()));
    let mut used = Vec::new();
    for m in mentions {
        let shown = format!("@{}", m.name);
        if text.contains(&shown) {
            text = text.replace(&shown, &mention_token(&m.address));
            used.push(m.address);
        }
    }
    (text, used)
}
