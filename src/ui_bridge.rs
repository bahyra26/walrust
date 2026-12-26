//! Connects the window to a backend. Everything here runs on the UI thread except the
//! update callback, which only queues and wakes it.
use crate::backend::Backend;
use crate::model::{self, Chat, Command, Cursor, Mention, Message, MessageKey, Picture, UiUpdate};
use crate::toast::Toasts;
use crate::voice::{Player, Recorder};
use crate::{media, view};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::{cell::RefCell, rc::Rc, sync::mpsc, thread::JoinHandle};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use ui::{AppWindow, Bridge, ComposerMode, Connection, Palette, PictureView, Tray};

#[allow(clippy::all)]
pub mod ui {
    slint::include_modules!();
}

enum Compose {
    New,
    Reply(MessageKey),
    Edit(MessageKey),
}

/// WhatsApp's own limit.
const FORWARD_LIMIT: usize = 5;

struct Forward {
    source: MessageKey,
    query: String,
    picked: Vec<String>,
}

/// People being chosen for a group.
struct Picking {
    /// The group to add them to; `None` for a new one.
    group: Option<String>,
    found: Vec<Mention>,
    picked: Vec<String>,
}

/// Most files sent at once.
const ATTACH_LIMIT: usize = 30;

/// Decoded photos of the bubbles in view and some around them. Separate from [`State`],
/// because the window asks for pictures while the state is being changed.
struct Pictures {
    commands: UnboundedSender<Command>,
    window: slint::Weak<AppWindow>,
    shown: HashMap<i32, Shown>,
    waiting: HashSet<i32>,
    failed: HashSet<i32>,
    clock: u64,
}

struct Shown {
    image: Image,
    bytes: usize,
    preview: bool,
    used: u64,
}

const PICTURE_CACHE: usize = 32 << 20;

impl Pictures {
    fn get(&mut self, id: i32) -> PictureView {
        self.clock += 1;
        let missing = self.shown.get(&id).is_none_or(|s| s.preview);
        if missing && !self.failed.contains(&id) && self.waiting.insert(id) {
            let scale = self
                .window
                .upgrade()
                .map_or(1., |w| w.window().scale_factor());
            let _ = self.commands.send(Command::LoadPicture {
                row: id.into(),
                side: (view::PHOTO_SIDE * scale) as u32,
                full: false,
            });
        }
        let shown = self.shown.get_mut(&id);
        PictureView {
            state: match &shown {
                _ if self.failed.contains(&id) => 2,
                Some(_) => 1,
                None => 0,
            },
            image: shown.map_or_else(Image::default, |s| {
                s.used = self.clock;
                s.image.clone()
            }),
        }
    }

    fn add(&mut self, p: Picture) {
        let id = p.row as i32;
        if !p.preview {
            self.waiting.remove(&id);
        }
        self.clock += 1;
        let shown = Shown {
            bytes: p.rgb.len(),
            preview: p.preview,
            used: self.clock,
            image: to_image(&p),
        };
        self.shown.insert(id, shown);
        while self.shown.values().map(|s| s.bytes).sum::<usize>() > PICTURE_CACHE {
            let oldest = self.shown.iter().min_by_key(|(_, s)| s.used);
            let Some((&oldest, _)) = oldest.filter(|(old, _)| **old != id) else {
                break;
            };
            self.shown.remove(&oldest);
        }
    }

    fn fail(&mut self, id: i32) {
        self.waiting.remove(&id);
        self.failed.insert(id);
    }

    fn clear(&mut self) {
        self.shown.clear();
        self.waiting.clear();
        self.failed.clear();
    }
}

/// Profile photos of the chats in view and some around them; a small one is about 27 kB.
struct Avatars {
    commands: UnboundedSender<Command>,
    /// The image, empty without a photo, and when it was last used.
    shown: HashMap<String, (Image, u64)>,
    waiting: HashSet<String>,
    clock: u64,
}

const AVATAR_CACHE: usize = 200;

impl Avatars {
    fn get(&mut self, id: &str) -> Image {
        if id.is_empty() {
            return Image::default();
        }
        self.clock += 1;
        if let Some((image, used)) = self.shown.get_mut(id) {
            *used = self.clock;
            return image.clone();
        }
        if self.waiting.insert(id.into()) {
            let _ = self.commands.send(Command::LoadAvatar { id: id.into() });
        }
        Image::default()
    }

    fn add(&mut self, id: String, picture: Option<&Picture>) {
        self.waiting.remove(&id);
        self.clock += 1;
        let image = picture.map_or_else(Image::default, to_image);
        self.shown.insert(id, (image, self.clock));
        if self.shown.len() > AVATAR_CACHE
            && let Some(oldest) = self.shown.iter().min_by_key(|(_, s)| s.1)
        {
            let oldest = oldest.0.clone();
            self.shown.remove(&oldest);
        }
    }

    fn clear(&mut self) {
        self.shown.clear();
        self.waiting.clear();
    }
}

fn to_image(p: &Picture) -> Image {
    if p.alpha {
        return Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
            &p.rgb, p.width, p.height,
        ));
    }
    Image::from_rgb8(SharedPixelBuffer::clone_from_slice(
        &p.rgb, p.width, p.height,
    ))
}

/// Lets other threads, and dialogs, talk to the window.
#[derive(Clone)]
struct Queue {
    updates: mpsc::Sender<UiUpdate>,
    window: slint::Weak<AppWindow>,
}

impl Queue {
    fn send(&self, update: UiUpdate) {
        // Both fail only while the app is closing.
        let _ = self.updates.send(update);
        let _ = self
            .window
            .upgrade_in_event_loop(|w| w.global::<Bridge>().invoke_wake());
    }
}

struct State {
    window: slint::Weak<AppWindow>,
    queue: Queue,
    tray: Option<slint::Weak<Tray>>,
    toasts: Option<Toasts>,
    /// Chats with a notification that may still be on screen.
    notified: HashSet<String>,
    pictures: Rc<RefCell<Pictures>>,
    avatars: Rc<RefCell<Avatars>>,
    /// Whose profile photo is in the viewer.
    viewing_avatar: Option<String>,
    settings: model::Settings,
    /// Started without a window; it appears only if the user has to sign in.
    hidden: bool,
    /// Files being fetched for the user.
    busy: HashSet<i64>,
    /// Files to send, and what as.
    attachments: Vec<(PathBuf, model::Kind)>,
    filter: view::Filter,
    /// The voice message being played, by row.
    player: Option<(i64, Player)>,
    /// How fast voice messages are played.
    speed: f64,
    recorder: Option<Recorder>,
    viewing: Option<i64>,
    picking: Option<Picking>,
    /// The poll we are voting in, and per option whether it is chosen.
    voting: Option<(MessageKey, model::Poll, Vec<bool>)>,
    shared: Vec<Message>,
    /// Searches for people that are not answered yet.
    finding: u32,
    people: Vec<Mention>,
    /// Enter was pressed after this text.
    start_first: Option<String>,
    /// What each row of the privacy settings is about.
    privacy: Vec<model::PrivacyItem>,
    /// A chat just started, opened as soon as it is listed.
    to_open: Option<String>,
    logged_out: bool,
    commands: UnboundedSender<Command>,
    updates: mpsc::Receiver<UiUpdate>,
    chats: Vec<Chat>,
    results: Vec<Message>,
    query: String,
    current: String,
    messages: Vec<Message>,
    /// Message index per visible row.
    index: Vec<Option<usize>>,
    focus: Option<Cursor>,
    compose: Compose,
    /// Who is typing, per chat.
    typing: HashMap<String, Vec<String>>,
    focused: bool,
    /// Members of the open group; loaded at the first "@".
    members: Option<Vec<Mention>>,
    /// Members now offered, and the text being replaced.
    offered: Vec<Mention>,
    /// People picked for the message being written.
    mentioned: Vec<Mention>,
    /// The text and cursor being written, for when the members arrive.
    writing: (String, i32),
    forward: Option<Forward>,
    to_revoke: Option<MessageKey>,
    /// A page was requested, or there is nothing older.
    older_blocked: bool,
    /// The oldest message is loaded, as far as we know.
    complete: bool,
    scroll_to_end: bool,
}

pub struct App {
    pub window: AppWindow,
    tray: Option<Tray>,
    queue: Queue,
    backend: JoinHandle<()>,
    state: std::rc::Weak<RefCell<State>>,
}

impl App {
    /// Brings the window to the front; can be called from any thread.
    pub fn shower(&self) -> impl Fn() + Send + 'static {
        let queue = self.queue.clone();
        move || queue.send(UiUpdate::Show(None))
    }

    /// Shows the window until the app is closed. The backend may still be saving then.
    /// `hidden` starts in the tray.
    pub fn run(self, hidden: bool) -> Result<JoinHandle<()>, slint::PlatformError> {
        if self.tray.is_some() {
            // The window can be hidden while the app goes on in the tray.
            if !hidden {
                self.window.show()?;
            } else if let Some(state) = self.state.upgrade() {
                state.borrow_mut().hidden = true;
            }
            slint::run_event_loop_until_quit()?;
        } else {
            self.window.run()?;
        }
        media::forget_pasted();
        Ok(self.backend)
    }
}

/// Creates the window and starts `backend` on its own thread, which ends after the
/// window is dropped. `desktop` adds the tray icon and notifications.
pub fn start(backend: Box<dyn Backend>, desktop: bool) -> Result<App, Box<dyn std::error::Error>> {
    let window = AppWindow::new()?;
    let (commands, receiver) = unbounded_channel();
    let (queue, updates) = mpsc::channel();
    let queue = Queue {
        updates: queue,
        window: window.as_weak(),
    };
    let pictures = Rc::new(RefCell::new(Pictures {
        commands: commands.clone(),
        window: window.as_weak(),
        shown: HashMap::new(),
        waiting: HashSet::new(),
        failed: HashSet::new(),
        clock: 0,
    }));
    let avatars = Rc::new(RefCell::new(Avatars {
        commands: commands.clone(),
        shown: HashMap::new(),
        waiting: HashSet::new(),
        clock: 0,
    }));
    let tray = if desktop { Some(Tray::new()?) } else { None };
    let state = Rc::new(RefCell::new(State {
        window: window.as_weak(),
        queue: queue.clone(),
        tray: tray.as_ref().map(|t| t.as_weak()),
        // Without them everything else still works.
        toasts: desktop.then(Toasts::new).and_then(Result::ok),
        notified: HashSet::new(),
        pictures: pictures.clone(),
        avatars: avatars.clone(),
        viewing_avatar: None,
        settings: Default::default(),
        hidden: false,
        busy: HashSet::new(),
        attachments: vec![],
        filter: Default::default(),
        player: None,
        speed: 1.,
        recorder: None,
        viewing: None,
        picking: None,
        voting: None,
        shared: vec![],
        finding: 0,
        people: vec![],
        start_first: None,
        privacy: vec![],
        to_open: None,
        logged_out: false,
        commands,
        updates,
        chats: vec![],
        results: vec![],
        query: String::new(),
        current: String::new(),
        messages: vec![],
        index: vec![],
        focus: None,
        compose: Compose::New,
        typing: HashMap::new(),
        focused: false,
        members: None,
        offered: vec![],
        mentioned: vec![],
        writing: Default::default(),
        forward: None,
        to_revoke: None,
        older_blocked: true,
        complete: false,
        scroll_to_end: false,
    }));
    connect(&window, &state);
    window
        .global::<Bridge>()
        .on_picture(move |id, _| pictures.borrow_mut().get(id));
    window
        .global::<Bridge>()
        .on_avatar(move |id, _| avatars.borrow_mut().get(&id));
    window
        .global::<Bridge>()
        .set_version(env!("CARGO_PKG_VERSION").into());
    if let Some(tray) = &tray {
        let show = queue.clone();
        tray.on_open(move || show.send(UiUpdate::Show(None)));
        tray.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
        let closing = state.clone();
        window.window().on_close_requested(move || {
            let mut state = closing.borrow_mut();
            // Logged out there is nothing to wait for in the background.
            if state.logged_out || !state.settings.keep_running {
                let _ = slint::quit_event_loop();
            }
            state.set_focus(false);
            slint::CloseRequestResponse::HideWindow
        });
    }
    let focus = state.clone();
    window.window().on_winit_window_event(move |_, event| {
        if let WindowEvent::Focused(focused) = event {
            // Windows can report this while we are in the middle of something else.
            let (focus, focused) = (focus.clone(), *focused);
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                focus.borrow_mut().set_focus(focused);
            });
        }
        // Windows reports several files one by one.
        let hovering = matches!(event, WindowEvent::HoveredFile(_));
        if hovering
            || matches!(
                event,
                WindowEvent::HoveredFileCancelled | WindowEvent::DroppedFile(_)
            )
        {
            let (state, event) = (focus.clone(), event.clone());
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                let mut state = state.borrow_mut();
                let open = !state.current.is_empty();
                state.bridge(|b| b.set_dropping(hovering && open));
                if let (WindowEvent::DroppedFile(file), true) = (event, open) {
                    state.picked(vec![file], true);
                }
            });
        }
        EventResult::Propagate
    });
    let shower = queue.clone();
    let thread = std::thread::Builder::new()
        .name("backend".into())
        .spawn(move || {
            backend.run(receiver, Box::new(move |update| queue.send(update)));
        })?;
    state.borrow().show_settings();
    state.borrow().send(Command::LoadSettings);
    state.borrow().send(Command::LoadChats);
    Ok(App {
        window,
        tray,
        queue: shower,
        backend: thread,
        state: Rc::downgrade(&state),
    })
}

/// As if these photos were picked in the file dialog; for the screenshot run.
#[doc(hidden)]
pub fn attach_for_test(window: &AppWindow, files: Vec<PathBuf>) {
    window
        .global::<Bridge>()
        .invoke_attach_files(ModelRc::new(VecModel::from(
            files
                .iter()
                .map(|f| f.display().to_string().into())
                .collect::<Vec<slint::SharedString>>(),
        )));
}

fn connect(window: &AppWindow, state: &Rc<RefCell<State>>) {
    let bridge = window.global::<Bridge>();
    macro_rules! on {
        ($register:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {{
            let state = state.clone();
            bridge.$register(move |$($arg),*| { let $s = &mut *state.borrow_mut(); $body });
        }};
    }
    on!(on_wake, |s| s.drain());
    on!(on_open_chat, |s, id| s.open(id.as_str(), None));
    on!(on_open_result, |s, i| {
        if let Some(m) = s.results.get(i as usize) {
            let (chat, target) = (m.key.chat.clone(), m.cursor);
            s.open(&chat, Some(target));
        }
    });
    on!(on_close_chat, |s| s.close_chat());
    on!(on_open_settings, |s| {
        s.bridge(|b| {
            b.set_autostart(crate::autostart::is_on());
            b.set_settings_open(true);
        });
        s.send(Command::LoadPrivacy);
    });
    on!(on_close_settings, |s| {
        s.bridge(|b| b.set_settings_open(false));
        s.focus_back();
    });
    on!(on_change_settings, |s, new| {
        s.settings = model::Settings {
            theme: model::Theme::from_i64(new.theme.into()),
            notify: new.notify,
            preview: new.preview,
            enter_sends: new.enter_sends,
            keep_running: new.keep_running,
            text_size: new.text_size as u32,
            wallpaper: new.wallpaper,
        };
        s.show_settings();
        s.apply_theme();
        s.send(Command::SaveSettings(s.settings));
    });
    on!(on_change_autostart, |s, on| {
        if let Err(e) = crate::autostart::set(on) {
            s.error(&format!("Pengaturan Windows tidak bisa diubah: {e}"));
        }
        s.bridge(|b| b.set_autostart(crate::autostart::is_on()));
    });
    on!(on_view_avatar, |s| s.view_avatar());
    on!(on_insert, |s, text, cursor, added| {
        let mut text = text.to_string();
        let at = usize::try_from(cursor).unwrap_or(0).min(text.len());
        if !text.is_char_boundary(at) {
            return;
        }
        text.insert_str(at, &added);
        let cursor = (at + added.len()) as i32;
        if let Some(w) = s.window.upgrade() {
            w.invoke_set_composer_at(text.as_str().into(), cursor);
        }
        s.written(&text, cursor);
    });
    on!(on_paste, |s| {
        let editing = matches!(s.compose, Compose::Edit(_));
        let found = if editing { None } else { media::paste() };
        let any = found.is_some();
        if let Some(files) = found {
            s.picked(files, true);
        }
        any
    });
    on!(on_set_filter, |s, filter| {
        s.filter = view::Filter::from_index(filter);
        s.results.clear();
        s.bridge(|b| b.set_filter(filter));
        match s.filter {
            view::Filter::Starred => s.send(Command::LoadStarred),
            view::Filter::Channels => s.send(Command::LoadChannels),
            _ => {}
        }
        s.show_chats();
    });
    on!(on_chat_action, |s, id, name| {
        if let Some(action) = chat_action(&name) {
            s.send(Command::Chat {
                chat: id.into(),
                action,
            });
        }
    });
    on!(on_star, |s, row| {
        if let Some((target, on)) = s.at(row).map(|m| (m.key.clone(), !m.starred)) {
            s.send(Command::Star { target, on });
        }
    });
    on!(on_member_action, |s, id, action| {
        use model::ChatAction as A;
        let id = id.to_string();
        let action = match action.as_str() {
            "promote" => A::Admin(id, true),
            "demote" => A::Admin(id, false),
            "remove" => A::Remove(id),
            _ => {
                s.bridge(|b| b.set_info_open(false));
                return s.send(Command::StartChat { who: id });
            }
        };
        s.act(action);
    });
    on!(on_rename, |s, name| {
        let name = name.trim();
        if !name.is_empty() && s.chat().is_some_and(|c| c.name != name) {
            s.act(model::ChatAction::Rename(name.into()));
        }
    });
    on!(on_set_timer, |s, seconds| {
        s.bridge(|b| b.set_info_timer(seconds));
        s.act(model::ChatAction::Timer(seconds as u32));
    });
    on!(on_copy_invite, |s| s.send(Command::LoadInvite {
        chat: s.current.clone(),
    }));
    on!(on_leave_group, |s| {
        s.bridge(|b| b.set_info_open(false));
        s.act(model::ChatAction::Leave);
        s.focus_back();
    });
    on!(on_open_shared, |s| {
        s.shared.clear();
        s.show_shared();
        s.bridge(|b| {
            b.set_info_open(false);
            b.set_shared_open(true);
        });
        s.send(Command::LoadShared {
            chat: s.current.clone(),
        });
    });
    on!(on_close_shared, |s| {
        s.bridge(|b| b.set_shared_open(false));
        s.focus_back();
    });
    on!(on_open_shared_item, |s, i| {
        if let Some(m) = s.shared.get(i as usize) {
            let (chat, target) = (m.key.chat.clone(), m.cursor);
            s.bridge(|b| b.set_shared_open(false));
            s.open(&chat, Some(target));
        }
    });
    on!(on_open_pick, |s, new_group| {
        s.picking = Some(Picking {
            group: (!new_group).then(|| s.current.clone()),
            found: vec![],
            picked: vec![],
        });
        s.bridge(|b| b.set_info_open(false));
        s.show_picking();
        s.find_people("");
    });
    on!(on_pick_query, |s, query| {
        if s.picking.is_some() {
            s.find_people(&query);
        }
    });
    on!(on_pick_toggle, |s, id| {
        if let Some(p) = &mut s.picking {
            match p.picked.iter().position(|c| c == id.as_str()) {
                Some(i) => {
                    p.picked.remove(i);
                }
                None => p.picked.push(id.into()),
            }
        }
        s.show_picking();
    });
    on!(on_pick_done, |s, name| {
        if let Some(p) = s.picking.take() {
            match p.group {
                Some(chat) => s.send(Command::Chat {
                    chat,
                    action: model::ChatAction::Add(p.picked),
                }),
                None => s.send(Command::CreateGroup {
                    name: name.trim().into(),
                    people: p.picked,
                }),
            }
        }
        s.show_picking();
        s.focus_back();
    });
    on!(on_close_pick, |s| {
        s.picking = None;
        s.show_picking();
        s.focus_back();
    });
    on!(on_make_poll, |s, question, options, many| {
        match view::poll_options(&question, &options) {
            Ok(options) => {
                s.send(Command::CreatePoll {
                    chat: s.current.clone(),
                    question: question.trim().into(),
                    options,
                    many,
                });
                s.bridge(|b| b.set_making_poll(false));
                s.scroll_to_end = true;
                s.focus_back();
            }
            Err(problem) => s.error(problem),
        }
    });
    on!(on_open_vote, |s, row| {
        let found = s.at(row).and_then(|m| {
            let poll = m.poll.clone()?;
            let picked = poll.options.iter().map(|o| o.mine).collect();
            Some((m.body.clone(), (m.key.clone(), poll, picked)))
        });
        if let Some((question, voting)) = found {
            s.voting = Some(voting);
            s.bridge(|b| b.set_vote_question(question.into()));
            s.show_voting();
        }
    });
    on!(on_toggle_vote, |s, i| {
        if let Some((_, poll, picked)) = &mut s.voting {
            let on = !picked[i as usize];
            if !poll.many {
                picked.fill(false);
            }
            picked[i as usize] = on;
        }
        s.show_voting();
    });
    on!(on_send_vote, |s| {
        if let Some((target, poll, picked)) = s.voting.take() {
            let options = poll.options.into_iter().zip(picked);
            let options = options.filter(|(_, picked)| *picked).map(|(o, _)| o.name);
            s.send(Command::Vote {
                target,
                options: options.collect(),
            });
        }
        s.show_voting();
        s.focus_back();
    });
    on!(on_close_vote, |s| {
        s.voting = None;
        s.show_voting();
        s.focus_back();
    });
    on!(on_open_pinned, |s| {
        let pinned = s.chat().and_then(|c| c.pinned_message.clone());
        if let Some(p) = pinned {
            s.open(&p.key.chat, Some(p.cursor));
        }
    });
    on!(on_unpin, |s| {
        let pinned = s.chat().and_then(|c| c.pinned_message.clone());
        if let Some(p) = pinned {
            s.send(Command::Pin {
                target: p.key,
                on: false,
            });
        }
    });
    on!(on_pin, |s, row| {
        if let Some(target) = s.at(row).map(|m| m.key.clone()) {
            s.send(Command::Pin { target, on: true });
        }
    });
    on!(on_save_name, |s, name| {
        let name = name.trim();
        if name.is_empty() {
            s.error("Nama tidak boleh kosong.");
        } else {
            s.send(Command::SaveName(name.into()));
        }
    });
    on!(on_save_about, |s, about| s
        .send(Command::SaveAbout(about.trim().into())));
    on!(on_pick_photo, |s| s.pick_photo());
    on!(on_set_privacy, |s, i, audience| {
        if let Some(item) = s.privacy.get(i as usize) {
            let who = match audience {
                0 => model::Audience::Everyone,
                1 => model::Audience::Contacts,
                2 => return,
                _ => model::Audience::Nobody,
            };
            s.send(Command::SetPrivacy(*item, who));
        }
    });
    on!(on_unblock, |s, id| {
        s.send(Command::Chat {
            chat: id.into(),
            action: model::ChatAction::Block(false),
        });
        s.send(Command::LoadPrivacy);
    });
    bridge.on_is_link(|text| text.contains("whatsapp.com/"));
    on!(on_open_info, |s| {
        let id = s.current.clone();
        if id == model::STATUS {
            return;
        }
        s.bridge(|b| {
            b.set_info_about("".into());
            b.set_info_blocked(false);
            b.set_info_admin(false);
            b.set_info_timer(0);
            b.set_info_members(Default::default());
            b.set_info_open(true);
        });
        s.send(Command::LoadInfo { id });
    });
    on!(on_close_info, |s| {
        s.bridge(|b| b.set_info_open(false));
        s.focus_back();
    });
    on!(on_open_start, |s| {
        s.bridge(|b| b.set_start_open(true));
        s.find_people("");
    });
    on!(on_close_start, |s| {
        s.start_first = None;
        s.bridge(|b| b.set_start_open(false));
        s.focus_back();
    });
    on!(on_start_query, |s, query| s.find_people(&query));
    on!(on_start_first, |s, text| {
        s.start_first = Some(text.trim().into());
        s.start_if_found();
    });
    on!(on_start_chat, |s, who| s
        .send(Command::StartChat { who: who.into() }));
    on!(on_play, |s, row| s.play(row));
    on!(on_seek, |s, part| {
        if let Some((_, player)) = &s.player {
            let _ = player.seek(player.progress().1 * f64::from(part));
        }
        s.show_playing();
    });
    on!(on_next_speed, |s| {
        s.speed = match s.speed {
            1. => 1.5,
            1.5 => 2.,
            _ => 1.,
        };
        if let Some((_, player)) = &s.player {
            let _ = player.set_speed(s.speed);
        }
        s.show_playing();
    });
    on!(on_tick, |s| s.show_playing());
    on!(on_record, |s| {
        // The microphone must not hear what is being played.
        s.player = None;
        s.recorder = Recorder::start();
        if s.recorder.is_none() {
            s.error("Mikrofon tidak bisa dipakai. Cek izin mikrofon di Pengaturan Windows.");
        }
        s.show_playing();
    });
    on!(on_record_cancel, |s| {
        s.recorder = None;
        s.show_playing();
        s.focus_back();
    });
    on!(on_record_send, |s| s.send_voice());
    on!(on_step_chat, |s, delta| s.step(delta));
    on!(on_query_changed, |s, text| {
        s.query = text.trim().into();
        if s.query.is_empty() {
            s.results.clear();
            if s.filter == view::Filter::Starred {
                s.send(Command::LoadStarred);
            }
        } else {
            s.send(Command::Search {
                query: s.query.clone(),
            });
        }
        s.show_chats();
    });
    on!(on_send, |s, text| s.submit(text.as_str()));
    on!(on_draft_changed, |s, text, cursor| s
        .written(text.as_str(), cursor));
    on!(on_pick_mention, |s, index, text, cursor| {
        s.pick_mention(index as usize, text.as_str(), cursor);
    });
    on!(on_close_mentions, |s| s.offer(vec![]));
    on!(on_retry, |s, row| {
        if let Some(target) = s.at(row).map(|m| m.key.clone()) {
            s.send(Command::Retry { target });
        }
    });
    on!(on_forward, |s, row| {
        if let Some(source) = s.at(row).map(|m| m.key.clone()) {
            s.forward = Some(Forward {
                source,
                query: String::new(),
                picked: vec![],
            });
            s.show_forward();
        }
    });
    on!(on_forward_query, |s, text| {
        if let Some(f) = &mut s.forward {
            f.query = text.into();
        }
        s.show_forward();
    });
    on!(on_forward_toggle, |s, id| {
        if let Some(f) = &mut s.forward {
            if let Some(i) = f.picked.iter().position(|c| c == id.as_str()) {
                f.picked.remove(i);
            } else if f.picked.len() < FORWARD_LIMIT {
                f.picked.push(id.into());
            } else {
                s.error("Pesan bisa diteruskan ke paling banyak 5 chat sekaligus.");
            }
        }
        s.show_forward();
    });
    on!(on_forward_send, |s| {
        if let Some(f) = s.forward.take() {
            s.send(Command::Forward {
                source: f.source,
                chats: f.picked,
            });
        }
        s.show_forward();
    });
    on!(on_forward_cancel, |s| {
        s.forward = None;
        s.show_forward();
    });
    on!(on_new_qr, |s| {
        s.bridge(|b| {
            b.set_qr_expired(false);
            b.set_has_qr(false);
        });
        s.send(Command::NewQr);
    });
    on!(on_retry_picture, |s, id| {
        s.pictures.borrow_mut().failed.remove(&id);
        s.pictures_changed();
    });
    on!(on_attach, |s, photos| s.pick_files(photos));
    on!(on_attach_files, |s, files| {
        s.picked(files.iter().map(|f| f.as_str().into()).collect(), true);
    });
    on!(on_detach, |s, i| {
        if (i as usize) < s.attachments.len() {
            s.attachments.remove(i as usize);
            s.show_attachments();
        }
    });
    on!(on_open_media, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            match m.kind {
                model::Kind::Image => s.view_photo(&m),
                model::Kind::Sticker => {}
                _ => s.send(Command::OpenFile { row: m.cursor.row }),
            }
        }
    });
    on!(on_save_media, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            s.save_as(&m);
        }
    });
    on!(on_save_viewed, |s| {
        let viewed = |m: &&Message| Some(m.cursor.row) == s.viewing;
        if let Some(m) = s.messages.iter().find(viewed).cloned() {
            s.save_as(&m);
        }
    });
    on!(on_close_viewer, |s| s.close_viewer());
    on!(on_near_top, |s| {
        if !s.older_blocked
            && let Some(first) = s.messages.first()
        {
            s.older_blocked = true;
            s.send(Command::LoadMessages {
                chat: s.current.clone(),
                before: Some(first.cursor),
            });
        }
    });
    on!(on_copy, |s, row| s.at(row).map_or("".into(), |m| {
        let name = m.media.as_ref().map_or("", |f| &f.name);
        view::caption(&m.body, name).into()
    }));
    on!(on_reply, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            let author = if m.key.from_me() {
                "Kamu"
            } else {
                &m.sender_name
            };
            s.set_mode(
                Compose::Reply(m.key.clone()),
                &format!("Balas {author}"),
                &view::one_line(m.kind, &m.body),
            );
        }
    });
    on!(on_edit, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            s.edit(&m);
        }
    });
    on!(on_edit_last, |s| {
        let own = |m: &&Message| {
            let sent = m.status >= model::Status::Sent;
            m.key.from_me() && !m.revoked && m.kind == model::Kind::Text && sent
        };
        if let Some(m) = s.messages.iter().rev().find(own).cloned() {
            s.edit(&m);
        }
    });
    on!(on_ask_revoke, |s, row| s.to_revoke =
        s.at(row).map(|m| m.key.clone()));
    on!(on_delete_for_me, |s| {
        if let Some(target) = s.to_revoke.take() {
            s.send(Command::DeleteForMe { target });
        }
    });
    on!(on_revoke, |s| {
        if let Some(target) = s.to_revoke.take() {
            s.send(Command::Revoke { target });
        }
    });
    on!(on_react, |s, row, emoji| {
        if let Some(target) = s.at(row).map(|m| m.key.clone()) {
            s.send(Command::React {
                target,
                emoji: emoji.into(),
            });
        }
    });
    on!(on_cancel_mode, |s| s.leave_mode());
    on!(on_dismiss_error, |s| s.bridge(|b| b.set_error("".into())));
    on!(on_open_link, |s, url| {
        // Message text is untrusted: never hand Windows anything but a web address.
        let web = url.starts_with("https://") || url.starts_with("http://");
        if web && let Err(e) = open::that_detached(url.as_str()) {
            s.error(&format!("Link tidak bisa dibuka: {e}"));
        }
    });
    on!(on_log_out, |s| s.send(Command::LogOut));
}

fn person_row(p: Mention) -> ui::PersonRow {
    ui::PersonRow {
        initials: view::initials(&p.name).into(),
        tint: view::tint(&p.address),
        number: view::number(&p.address).into(),
        name: p.name.into(),
        id: p.address.into(),
    }
}

fn chat_action(name: &str) -> Option<model::ChatAction> {
    use model::ChatAction as A;
    let later = |hours: i64| chrono::Utc::now().timestamp() + hours * 3600;
    Some(match name {
        "pin" => A::Pin(true),
        "unpin" => A::Pin(false),
        "archive" => A::Archive(true),
        "unarchive" => A::Archive(false),
        "mute-hours" => A::Mute(later(8)),
        "mute-week" => A::Mute(later(24 * 7)),
        "mute-always" => A::Mute(i64::MAX),
        "unmute" => A::Mute(0),
        "unread" => A::Unread(true),
        "read" => A::Unread(false),
        "block" => A::Block(true),
        "unblock" => A::Block(false),
        "delete" => A::Delete,
        _ => return None,
    })
}

impl State {
    /// Changes something about the open chat.
    fn act(&self, action: model::ChatAction) {
        self.send(Command::Chat {
            chat: self.current.clone(),
            action,
        });
    }

    fn find_people(&mut self, query: &str) {
        self.finding += 1;
        self.send(Command::FindPeople {
            query: query.trim().into(),
        });
    }

    /// Waits for the last search: an older list could start a chat with the wrong person.
    fn start_if_found(&mut self) {
        if self.finding > 0 {
            return;
        }
        let Some(text) = self.start_first.take() else {
            return;
        };
        let who = self.people.first().map(|p| p.address.clone());
        if !text.is_empty() || who.is_some() {
            self.send(Command::StartChat {
                who: who.unwrap_or(text),
            });
        }
    }

    fn show_shared(&self) {
        let now = chrono::Local::now();
        let rows = view::result_rows(&self.shared, &self.chats, &now);
        self.bridge(|b| b.set_shared(ModelRc::new(VecModel::from(rows))));
    }

    fn show_picking(&self) {
        self.bridge(|b| {
            let Some(p) = &self.picking else {
                return b.set_pick_open(false);
            };
            let rows = p.found.iter().map(|m| ui::ForwardRow {
                id: m.address.as_str().into(),
                name: m.name.as_str().into(),
                initials: view::initials(&m.name).into(),
                tint: view::tint(&m.address),
                picked: p.picked.contains(&m.address),
            });
            replace(b.get_pick_people(), rows.collect(), |m| {
                b.set_pick_people(m)
            });
            b.set_pick_naming(p.group.is_none());
            b.set_pick_count(p.picked.len() as i32);
            b.set_pick_open(true);
        });
    }

    fn show_voting(&self) {
        self.bridge(|b| {
            let Some((_, poll, picked)) = &self.voting else {
                return b.set_voting(false);
            };
            let rows = poll
                .options
                .iter()
                .zip(picked)
                .map(|(o, picked)| ui::VoteRow {
                    name: o.name.as_str().into(),
                    votes: o.votes as i32,
                    picked: *picked,
                });
            replace(b.get_vote_options(), rows.collect(), |m| {
                b.set_vote_options(m)
            });
            b.set_vote_many(poll.many);
            b.set_voting(true);
        });
    }

    /// Everything about one chat that lies over the window.
    fn close_pages(&mut self) {
        self.picking = None;
        self.voting = None;
        self.show_picking();
        self.show_voting();
        self.bridge(|b| {
            b.set_info_open(false);
            b.set_shared_open(false);
            b.set_making_poll(false);
        });
    }

    fn pick_photo(&self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .add_filter("Foto", &["jpg", "jpeg", "png", "webp"]);
        let commands = self.commands.clone();
        let _ = slint::spawn_local(async move {
            if let Some(file) = dialog.pick_file().await {
                let _ = commands.send(Command::SavePhoto(file.path().to_owned()));
            }
        });
    }

    fn play(&mut self, row: i32) {
        let Some(id) = self.at(row).map(|m| m.cursor.row) else {
            return;
        };
        match &self.player {
            Some((playing, player)) if *playing == id => {
                let _ = player.toggle();
            }
            _ => self.send(Command::PlayFile { row: id }),
        }
        self.show_playing();
    }

    /// Called several times a second while something is played or recorded.
    fn show_playing(&mut self) {
        if self.player.as_ref().is_some_and(|(_, p)| p.failed()) {
            self.player = None;
            self.error(
                "Windows tidak bisa memutar suara ini. Simpan dulu, lalu buka di aplikasi lain.",
            );
        }
        if self.player.as_ref().is_some_and(|(_, p)| p.ended()) {
            self.player = None;
        }
        let playing = self
            .player
            .as_ref()
            .map(|(id, p)| (*id, p.paused(), p.progress()));
        let recorded = self.recorder.as_ref().map(|r| view::length(r.seconds()));
        self.bridge(|b| {
            let (id, paused, (at, total)) = playing.unwrap_or((-1, true, (0., 0.)));
            b.set_playing_id(id as i32);
            b.set_paused(paused);
            b.set_played((at / total.max(0.1)).min(1.) as f32);
            b.set_played_time(view::length(at as u32).into());
            b.set_speed(format!("{}x", self.speed).replace('.', ",").into());
            b.set_recording(recorded.is_some());
            b.set_recorded_time(recorded.unwrap_or_default().into());
        });
    }

    fn send_voice(&mut self) {
        let voice = self.recorder.take().and_then(Recorder::finish);
        match voice {
            Some(voice) => {
                let quoted = match &self.compose {
                    Compose::Reply(q) => Some(q.clone()),
                    _ => None,
                };
                self.send(Command::SendVoice {
                    chat: self.current.clone(),
                    voice,
                    quoted,
                });
                self.scroll_to_end = true;
                self.leave_mode();
            }
            None => self.error("Rekaman terlalu pendek."),
        }
        self.show_playing();
        self.focus_back();
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            self.error("Layanan chat berhenti. Buka ulang Walrust.");
        }
    }

    fn bridge(&self, f: impl FnOnce(Bridge)) {
        if let Some(w) = self.window.upgrade() {
            f(w.global::<Bridge>());
        }
    }

    fn error(&self, text: &str) {
        self.bridge(|b| b.set_error(text.into()));
    }

    fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        // Fails only while closing.
        let _ = self.commands.send(Command::Focus(focused));
        self.mark_seen();
    }

    /// Brings the window to the front, also from the tray.
    fn show_window(&self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        if w.show().is_ok() {
            w.window().with_winit_window(|w| {
                w.set_minimized(false);
                w.focus_window();
            });
        }
    }

    fn arrived(&mut self, chat_name: &str, is_group: bool, m: &Message) {
        if self.focused && self.current == m.key.chat {
            return;
        }
        let Some(toasts) = self.toasts.as_ref().filter(|_| self.settings.notify) else {
            return;
        };
        let mut body = if self.settings.preview {
            view::one_line(m.kind, &m.body)
        } else {
            "Pesan baru".into()
        };
        if is_group {
            body = format!("{}: {body}", m.sender_name);
        }
        let (queue, chat) = (self.queue.clone(), m.key.chat.clone());
        let clicked = move || queue.send(UiUpdate::Show(Some(chat.clone())));
        // Notifications can be turned off in Windows; the unread count still shows.
        if toasts.show(&m.key.chat, chat_name, &body, clicked).is_ok() {
            self.notified.insert(m.key.chat.clone());
        }
    }

    /// Takes back notifications of chats that were read, here or on the phone.
    fn remove_read_notifications(&mut self) {
        let Some(toasts) = &self.toasts else { return };
        let chats = &self.chats;
        self.notified.retain(|id| {
            let unread = chats.iter().any(|c| c.id == *id && c.unread > 0);
            if !unread {
                toasts.remove(id);
            }
            unread
        });
    }

    fn pictures_changed(&self) {
        self.bridge(|b| b.set_picture_version(b.get_picture_version().wrapping_add(1)));
    }

    fn view_photo(&mut self, m: &Message) {
        let row = m.cursor.row;
        self.viewing = Some(row);
        let small = self.pictures.borrow_mut().get(row as i32).image;
        self.bridge(|b| {
            b.set_viewer_image(small);
            b.set_viewer_caption(m.body.as_str().into());
            b.set_viewer_can_save(true);
            b.set_viewing(true);
        });
        self.send(Command::LoadPicture {
            row,
            side: self.longest_side(),
            full: true,
        });
    }

    fn longest_side(&self) -> u32 {
        let size = self.window.upgrade().map(|w| w.window().size());
        size.map_or(1080, |s| s.width.max(s.height).max(320))
    }

    /// Shows the profile photo of the open chat, first the small one we have.
    fn view_avatar(&mut self) {
        let small = self.avatars.borrow_mut().get(&self.current);
        let Some(name) = self.chat().map(|c| c.name.clone()) else {
            return;
        };
        if small.size().width == 0 {
            return;
        }
        self.viewing_avatar = Some(self.current.clone());
        self.bridge(|b| {
            b.set_viewer_image(small);
            b.set_viewer_caption(name.into());
            b.set_viewer_can_save(false);
            b.set_viewing(true);
        });
        self.send(Command::ViewAvatar {
            id: self.current.clone(),
            side: self.longest_side(),
        });
    }

    fn show_settings(&self) {
        let s = &self.settings;
        let shown = ui::Settings {
            theme: s.theme as i32,
            notify: s.notify,
            preview: s.preview,
            enter_sends: s.enter_sends,
            keep_running: s.keep_running,
            text_size: s.text_size as i32,
            wallpaper: s.wallpaper,
        };
        self.bridge(|b| b.set_settings(shown));
    }

    fn apply_theme(&self) {
        use slint::language::ColorScheme;
        let scheme = match self.settings.theme {
            model::Theme::System => ColorScheme::Unknown,
            model::Theme::Light => ColorScheme::Light,
            model::Theme::Dark => ColorScheme::Dark,
        };
        if let Some(w) = self.window.upgrade() {
            w.global::<Palette>().set_color_scheme(scheme);
        }
    }

    fn close_chat(&mut self) {
        self.recorder = None;
        self.player = None;
        self.show_playing();
        self.close_pages();
        self.current.clear();
        self.messages.clear();
        self.attachments.clear();
        self.show_attachments();
        self.compose = Compose::New;
        self.offer(vec![]);
        self.bridge(|b| {
            b.set_current_id("".into());
            b.set_mode(ComposerMode::New);
        });
        self.show_messages();
        self.focus_back();
    }

    /// Keys go to the open chat again, or nowhere.
    fn focus_back(&self) {
        if let Some(w) = self.window.upgrade() {
            if self.current.is_empty() {
                w.invoke_focus_window();
            } else {
                w.invoke_focus_composer();
            }
        }
    }

    fn written(&mut self, text: &str, cursor: i32) {
        if self.current.is_empty() {
            return;
        }
        // Text typed while editing is not a draft of a new message.
        if !matches!(self.compose, Compose::Edit(_)) {
            self.save_draft(text);
        }
        if !text.is_empty() {
            self.send(Command::Typing {
                chat: self.current.clone(),
            });
        }
        self.writing = (text.to_string(), cursor);
        self.offer_mentions(text, cursor);
    }

    fn close_viewer(&mut self) {
        self.viewing = None;
        self.viewing_avatar = None;
        self.bridge(|b| {
            b.set_viewing(false);
            b.set_viewer_image(Image::default());
        });
        self.focus_back();
    }

    fn pick_files(&self, shown: bool) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(&w.window().window_handle());
        if shown {
            let types = ["jpg", "jpeg", "png", "webp", "mp4"];
            dialog = dialog.add_filter("Foto dan video", &types);
        }
        let (queue, chat) = (self.queue.clone(), self.current.clone());
        let picking = slint::spawn_local(async move {
            if let Some(files) = dialog.pick_files().await {
                let files = files.iter().map(|f| f.path().to_owned()).collect();
                queue.send(UiUpdate::Picked { chat, files, shown });
            }
        });
        if picking.is_err() {
            self.error("Pilihan file tidak bisa dibuka.");
        }
    }

    fn save_as(&self, m: &Message) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let name = match &m.media {
            Some(f) if !f.name.is_empty() => media::safe_name(&f.name),
            _ => {
                let time = chrono::DateTime::from_timestamp(m.cursor.timestamp, 0);
                let time = time.unwrap_or_default().with_timezone(&chrono::Local);
                let end = match m.kind {
                    model::Kind::Video => "mp4",
                    model::Kind::Audio => "ogg",
                    model::Kind::Sticker => "webp",
                    _ => "jpg",
                };
                format!("Walrust {}.{end}", time.format("%Y-%m-%d %H.%M.%S"))
            }
        };
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .set_file_name(name);
        let (commands, row) = (self.commands.clone(), m.cursor.row);
        let _ = slint::spawn_local(async move {
            if let Some(to) = dialog.save_file().await {
                let to = to.path().to_owned();
                let _ = commands.send(Command::SaveFile { row, to });
            }
        });
    }

    fn picked(&mut self, files: Vec<PathBuf>, shown: bool) {
        let room = ATTACH_LIMIT.saturating_sub(self.attachments.len());
        if files.len() > room {
            self.error("Paling banyak 30 file sekali kirim.");
        }
        self.attachments
            .extend(files.into_iter().take(room).map(|f| {
                let kind = if shown {
                    media::shown_as(&f)
                } else {
                    model::Kind::Document
                };
                (f, kind)
            }));
        self.show_attachments();
        if let Some(w) = self.window.upgrade() {
            w.invoke_focus_composer();
        }
    }

    fn show_attachments(&self) {
        let names = self.attachments.iter().map(|(f, kind)| {
            let kind = view::one_line(*kind, "");
            format!("{kind}: {}", media::file_name(f)).into()
        });
        let names: Vec<slint::SharedString> = names.collect();
        self.bridge(|b| b.set_attachments(ModelRc::new(VecModel::from(names))));
    }

    /// Marks the open chat read, but only while someone can actually see it.
    fn mark_seen(&self) {
        if self.focused && self.chat().is_some_and(|c| c.unread > 0) {
            self.send(Command::MarkRead {
                chat: self.current.clone(),
            });
        }
    }

    fn offer(&mut self, members: Vec<Mention>) {
        self.offered = members;
        let names = self.offered.iter().map(|m| m.name.as_str().into());
        let names: Vec<slint::SharedString> = names.collect();
        self.bridge(|b| b.set_mentions(ModelRc::new(VecModel::from(names))));
    }

    fn offer_mentions(&mut self, text: &str, cursor: i32) {
        let range = view::mention_at(text, cursor as usize);
        let Some(range) = range.filter(|_| self.chat().is_some_and(|c| c.is_group)) else {
            if !self.offered.is_empty() {
                self.offer(vec![]);
            }
            return;
        };
        let query = &text[range.start + 1..range.end];
        // A finished "@Name " is not a search any more.
        let done = |m: &Mention| query.strip_prefix(m.name.as_str()) == Some(" ");
        match &self.members {
            _ if self.mentioned.iter().any(done) => self.offer(vec![]),
            Some(members) => {
                let found = view::matching_members(members, query);
                self.offer(found.into_iter().cloned().collect());
            }
            None => {
                self.members = Some(vec![]);
                self.send(Command::LoadMembers {
                    chat: self.current.clone(),
                });
            }
        }
    }

    fn pick_mention(&mut self, index: usize, text: &str, cursor: i32) {
        let range = view::mention_at(text, cursor as usize);
        let (Some(mut m), Some(range)) = (self.offered.get(index).cloned(), range) else {
            return;
        };
        m.name = crate::store::unused_name(m.name, &m.address, &self.mentioned);
        let name = format!("@{} ", m.name);
        let cursor = range.start + name.len();
        let mut text = text.to_string();
        text.replace_range(range, &name);
        self.mentioned.push(m);
        self.offer(vec![]);
        self.writing = Default::default();
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer_at(text.as_str().into(), cursor as i32);
            w.invoke_focus_composer();
        }
        if !matches!(self.compose, Compose::Edit(_)) {
            self.save_draft(&text);
        }
    }

    fn show_forward(&self) {
        let rows = self.forward.as_ref().map_or(vec![], |f| {
            view::forward_rows(&self.chats, &f.query, &f.picked)
        });
        self.bridge(|b| {
            b.set_forward_picked(self.forward.as_ref().map_or(0, |f| f.picked.len() as i32));
            replace(b.get_forward_chats(), rows, |m| b.set_forward_chats(m));
            b.set_forwarding(self.forward.is_some());
        });
    }

    /// The line under the chat's name.
    fn show_subtitle(&self) {
        let Some(chat) = self.chat() else { return };
        let typing = self.typing.get(&chat.id);
        let text = match typing {
            Some(names) => view::typing_text(names, chat.is_group),
            None if chat.id == model::STATUS => "Hilang sendiri setelah 24 jam".into(),
            None if view::is_channel(&chat.id) => "Saluran".into(),
            None if chat.is_group => "Grup".into(),
            None => "Chat pribadi".into(),
        };
        self.bridge(|b| {
            b.set_typing(typing.is_some());
            b.set_current_kind(text.into());
        });
    }

    fn at(&self, row: i32) -> Option<&Message> {
        let i = (*self.index.get(usize::try_from(row).ok()?)?)?;
        self.messages.get(i)
    }

    fn chat(&self) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == self.current)
    }

    fn open(&mut self, id: &str, target: Option<Cursor>) {
        let same = self.current == id;
        if !same {
            // Neither belongs to the chat that is opened.
            self.recorder = None;
            self.player = None;
            self.show_playing();
            self.close_pages();
        }
        self.current = id.into();
        let Some(chat) = self.chat().cloned() else {
            return;
        };
        self.focus = target;
        self.older_blocked = true;
        if !same {
            self.messages.clear();
            self.show_messages();
            self.compose = Compose::New;
            self.attachments.clear();
            self.show_attachments();
            self.members = None;
            self.mentioned.clear();
            self.writing = Default::default();
            self.offer(vec![]);
            self.show_subtitle();
            self.show_pinned();
            self.bridge(|b| {
                b.set_read_only(view::is_channel(id));
                b.set_mode(ComposerMode::New);
                b.set_current_name(chat.name.as_str().into());
                b.set_current_initials(view::initials(&chat.name).into());
                b.set_current_tint(view::tint(&chat.id));
                b.set_current_id(id.into());
            });
            if let Some(w) = self.window.upgrade() {
                w.invoke_set_composer(chat.draft.as_str().into());
            }
        }
        if let Some(w) = self.window.upgrade() {
            w.invoke_focus_composer();
        }
        self.scroll_to_end = target.is_none();
        self.send(match target {
            Some(target) => Command::LoadFrom {
                chat: id.into(),
                target,
            },
            None => Command::LoadMessages {
                chat: id.into(),
                before: None,
            },
        });
        if chat.unread > 0 {
            self.send(Command::MarkRead { chat: id.into() });
        }
        if chat.marked {
            let action = model::ChatAction::Unread(false);
            self.send(Command::Chat {
                chat: id.into(),
                action,
            });
        }
    }

    fn show_pinned(&self) {
        let pinned = self.chat().and_then(|c| c.pinned_message.as_ref());
        let text = pinned.map_or("", |p| &p.line);
        self.bridge(|b| b.set_pinned_text(text.into()));
    }

    fn step(&mut self, delta: i32) {
        let chats: Vec<_> = self.chats.iter().filter(|c| !view::is_apart(c)).collect();
        let count = chats.len() as i32;
        if count == 0 {
            return;
        }
        let now = chats.iter().position(|c| c.id == self.current);
        let next = now.map_or(0, |i| (i as i32 + delta).rem_euclid(count));
        let id = chats[next as usize].id.clone();
        self.open(&id, None);
    }

    fn save_draft(&mut self, text: &str) {
        let chat = self.current.clone();
        // Kept here too, so switching away and back does not wait for the database.
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
            c.draft = text.into();
        }
        self.send(Command::SaveDraft {
            chat,
            text: text.into(),
        });
    }

    fn submit(&mut self, text: &str) {
        let text = text.trim();
        let editing = matches!(self.compose, Compose::Edit(_));
        let files = match editing {
            true => vec![],
            false => std::mem::take(&mut self.attachments),
        };
        if (text.is_empty() && files.is_empty()) || self.current.is_empty() {
            return;
        }
        let chat = self.current.clone();
        let text = text.to_string();
        let mentions = std::mem::take(&mut self.mentioned);
        self.offer(vec![]);
        if !files.is_empty() {
            self.send_files(files, text, mentions);
            self.show_attachments();
            self.scroll_to_end = true;
            self.save_draft("");
            self.leave_mode();
            return;
        }
        self.send(match &self.compose {
            Compose::Edit(target) => Command::Edit {
                target: target.clone(),
                text,
                mentions,
            },
            Compose::Reply(q) => Command::SendText {
                chat,
                text,
                quoted: Some(q.clone()),
                mentions,
            },
            Compose::New => Command::SendText {
                chat,
                text,
                quoted: None,
                mentions,
            },
        });
        if !matches!(self.compose, Compose::Edit(_)) {
            self.scroll_to_end = true;
            self.save_draft("");
        }
        self.leave_mode();
    }

    /// Photos first, then videos and documents; the text and the quote go with the first file.
    fn send_files(&self, files: Vec<(PathBuf, model::Kind)>, text: String, mentions: Vec<Mention>) {
        let quoted = match &self.compose {
            Compose::Reply(q) => Some(q.clone()),
            _ => None,
        };
        let mut first = Some((text, quoted, mentions));
        for kind in [
            model::Kind::Image,
            model::Kind::Video,
            model::Kind::Document,
        ] {
            let same = files.iter().filter(|f| f.1 == kind);
            let files: Vec<_> = same.map(|f| f.0.clone()).collect();
            if files.is_empty() {
                continue;
            }
            let (caption, quoted, mentions) = first.take().unwrap_or_default();
            self.send(Command::SendFiles {
                chat: self.current.clone(),
                files,
                kind,
                caption,
                quoted,
                mentions,
            });
        }
    }

    fn edit(&mut self, m: &Message) {
        self.set_mode(Compose::Edit(m.key.clone()), "Edit pesan", &m.body);
        self.mentioned = m.mentions.clone();
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer(m.body.as_str().into());
        }
    }

    fn set_mode(&mut self, mode: Compose, title: &str, body: &str) {
        self.compose = mode;
        let mode = match self.compose {
            Compose::New => ComposerMode::New,
            Compose::Reply(_) => ComposerMode::Reply,
            Compose::Edit(_) => ComposerMode::Edit,
        };
        self.bridge(|b| {
            b.set_mode(mode);
            b.set_mode_title(title.into());
            b.set_mode_body(view::one_line(model::Kind::Text, body).into());
        });
        if let Some(w) = self.window.upgrade() {
            w.invoke_focus_composer();
        }
    }

    /// Back to a new message, with whatever draft the chat has.
    fn leave_mode(&mut self) {
        self.writing = Default::default();
        self.offer(vec![]);
        self.set_mode(Compose::New, "", "");
        let draft = self.chat().map_or(String::new(), |c| c.draft.clone());
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer(draft.into());
        }
    }

    fn drain(&mut self) {
        while let Ok(update) = self.updates.try_recv() {
            self.apply(update);
        }
    }

    fn apply(&mut self, update: UiUpdate) {
        match update {
            UiUpdate::Connection(c) => {
                self.logged_out = c == model::Connection::LoggedOut;
                if self.logged_out && std::mem::take(&mut self.hidden) {
                    self.show_window();
                }
                if c == model::Connection::Online {
                    // What could not be loaded before may work now.
                    let mut pictures = self.pictures.borrow_mut();
                    let retry = !pictures.failed.is_empty();
                    pictures.failed.clear();
                    drop(pictures);
                    if retry {
                        self.pictures_changed();
                    }
                }
                if self.logged_out {
                    media::forget_pasted();
                    self.recorder = None;
                    self.player = None;
                    self.show_playing();
                    self.close_pages();
                    self.bridge(|b| b.set_start_open(false));
                    self.shared.clear();
                    self.avatars.borrow_mut().clear();
                    self.bridge(|b| b.set_settings_open(false));
                    self.pictures.borrow_mut().clear();
                    self.busy.clear();
                    self.attachments.clear();
                    self.show_attachments();
                    self.close_viewer();
                    self.notified.clear();
                    if let Some(toasts) = &self.toasts {
                        toasts.clear();
                    }
                    (self.messages, self.chats, self.results) = (vec![], vec![], vec![]);
                    self.current.clear();
                    self.typing.clear();
                    self.forward = None;
                    self.show_forward();
                    self.show_chats();
                    self.show_messages();
                }
                let c = match c {
                    model::Connection::Connecting => Connection::Connecting,
                    model::Connection::Online => Connection::Online,
                    model::Connection::Offline => Connection::Offline,
                    model::Connection::LoggedOut => Connection::LoggedOut,
                };
                self.bridge(|b| {
                    b.set_connection(c);
                    b.set_qr_expired(false);
                    if c == Connection::LoggedOut {
                        b.set_current_id("".into());
                    } else {
                        b.set_has_qr(false);
                    }
                });
            }
            UiUpdate::PairingQr(code) => match qr_image(&code) {
                Ok(image) => self.bridge(|b| {
                    b.set_qr(image);
                    b.set_qr_expired(false);
                    b.set_has_qr(true);
                }),
                Err(e) => self.error(&format!("Kode QR gagal dibuat: {e}")),
            },
            UiUpdate::PairingExpired => self.bridge(|b| b.set_qr_expired(true)),
            UiUpdate::Chats(mut chats) => {
                // What is being written here is newer than what was stored when asked.
                if let Some(open) = self.chat()
                    && let Some(c) = chats.iter_mut().find(|c| c.id == open.id)
                {
                    c.draft = open.draft.clone();
                }
                self.chats = chats;
                self.remove_read_notifications();
                self.show_chats();
                self.show_current();
                self.show_pinned();
                self.mark_seen();
                if let Some(id) = self.to_open.take() {
                    self.open(&id, None);
                }
            }
            UiUpdate::ChatMoved { from, to } => {
                if self.current == from {
                    self.current = to.clone();
                    self.messages.clear();
                    self.bridge(|b| b.set_current_id(to.as_str().into()));
                    self.send(Command::LoadMessages {
                        chat: to,
                        before: None,
                    });
                }
                self.send(Command::LoadChats);
            }
            UiUpdate::Typing { chat, names } => {
                if names.is_empty() {
                    self.typing.remove(&chat);
                } else {
                    self.typing.insert(chat, names);
                }
                self.show_chats();
                self.show_subtitle();
            }
            UiUpdate::Members { chat, members } => {
                if chat == self.current {
                    self.members = Some(members);
                    let (text, cursor) = self.writing.clone();
                    self.offer_mentions(&text, cursor);
                }
            }
            UiUpdate::Messages {
                chat,
                before,
                focus,
                since,
                messages,
            } if chat == self.current => {
                self.add_messages(before, focus, since, messages);
            }
            UiUpdate::SearchResults { query, messages } if query == self.query => {
                self.results = messages;
                self.show_chats();
            }
            // Answers to a chat or search the user has already left.
            UiUpdate::Messages { .. } | UiUpdate::SearchResults { .. } => {}
            UiUpdate::ChatsChanged(chats) => {
                self.send(Command::LoadChats);
                if self.filter == view::Filter::Starred {
                    self.send(Command::LoadStarred);
                }
                if chats.contains(&self.current) {
                    self.reload();
                }
            }
            UiUpdate::Play { row, path } => {
                let shown = self.messages.iter().any(|m| m.cursor.row == row);
                if shown && self.recorder.is_none() {
                    // The one before must be silent first.
                    self.player = None;
                    match Player::play(&path, self.speed) {
                        Ok(player) => self.player = Some((row, player)),
                        Err(e) => self.error(&format!("Suara tidak bisa diputar: {e}")),
                    }
                    self.show_playing();
                }
            }
            UiUpdate::Info(info) if info.id == self.current => self.bridge(|b| {
                b.set_info_about(info.about.into());
                b.set_info_blocked(info.blocked);
                b.set_info_timer(info.timer as i32);
                b.set_info_admin(info.members.iter().any(|m| m.me && m.admin));
                let members = info.members.into_iter();
                let members = members.map(|m| ui::MemberRow {
                    initials: view::initials(&m.name).into(),
                    tint: view::tint(&m.id),
                    name: m.name.into(),
                    id: m.id.into(),
                    admin: m.admin,
                    me: m.me,
                });
                b.set_info_members(ModelRc::new(VecModel::from_iter(members)));
            }),
            UiUpdate::Blocked { id, blocked } if id == self.current => {
                self.bridge(|b| b.set_info_blocked(blocked));
            }
            UiUpdate::Info(_) | UiUpdate::Blocked { .. } => {}
            UiUpdate::Invite(link) => {
                if let Some(w) = self.window.upgrade() {
                    w.invoke_copy(link.into());
                }
                self.error("Link undangan disalin. Siapa pun yang punya link bisa bergabung.");
            }
            UiUpdate::Shared(messages) => {
                self.shared = messages;
                self.show_shared();
            }
            UiUpdate::Privacy {
                about,
                items,
                blocked,
            } => {
                self.privacy = items.iter().map(|i| i.0).collect();
                let rows = items.into_iter().map(|(item, who)| ui::PrivacyRow {
                    title: view::privacy_title(item).into(),
                    audience: who as i32,
                });
                let rows: Vec<_> = rows.collect();
                let blocked = blocked.into_iter().map(person_row);
                let blocked: Vec<_> = blocked.collect();
                self.bridge(|b| {
                    b.set_me_about(about.into());
                    b.set_privacy(ModelRc::new(VecModel::from(rows)));
                    b.set_blocked(ModelRc::new(VecModel::from(blocked)));
                });
            }
            UiUpdate::People(people) if self.picking.is_some() => {
                self.finding = self.finding.saturating_sub(1);
                if let Some(p) = &mut self.picking {
                    p.found = people;
                }
                self.show_picking();
            }
            UiUpdate::People(people) => {
                self.finding = self.finding.saturating_sub(1);
                let rows = people.iter().cloned().map(person_row);
                let rows: Vec<_> = rows.collect();
                self.bridge(|b| b.set_people(ModelRc::new(VecModel::from(rows))));
                self.people = people;
                self.start_if_found();
            }
            UiUpdate::Started(id) => {
                self.bridge(|b| b.set_start_open(false));
                self.to_open = Some(id);
                self.send(Command::LoadChats);
            }
            UiUpdate::Starred(messages) => {
                if self.filter == view::Filter::Starred && self.query.is_empty() {
                    self.results = messages;
                    self.show_chats();
                }
            }
            UiUpdate::Settings(settings) => {
                let themed = settings.theme != self.settings.theme;
                self.settings = settings;
                self.show_settings();
                if themed {
                    self.apply_theme();
                }
            }
            UiUpdate::Me { id, name } => self.bridge(|b| {
                let number = view::number(&id);
                b.set_me_initials(view::initials(&name).into());
                b.set_me_tint(view::tint(&id));
                b.set_me_name(name.into());
                b.set_me_number(number.into());
                b.set_me_id(id.into());
            }),
            UiUpdate::Avatar { id, picture } => {
                self.avatars.borrow_mut().add(id, picture.as_ref());
                self.bridge(|b| b.set_avatar_version(b.get_avatar_version().wrapping_add(1)));
            }
            UiUpdate::AvatarFull { id, picture } => {
                if self.viewing_avatar.as_ref() == Some(&id) {
                    match picture {
                        Some(p) => self.bridge(|b| b.set_viewer_image(to_image(&p))),
                        None => self.error("Foto profil ukuran penuh tidak bisa dimuat."),
                    }
                }
            }
            UiUpdate::Picture(p) if p.full => {
                if self.viewing == Some(p.row) {
                    self.bridge(|b| b.set_viewer_image(to_image(&p)));
                }
            }
            UiUpdate::Picture(p) => {
                self.pictures.borrow_mut().add(p);
                self.pictures_changed();
            }
            UiUpdate::PictureFailed(row) => {
                self.pictures.borrow_mut().fail(row as i32);
                self.pictures_changed();
            }
            UiUpdate::Busy { row, busy } => {
                let changed = if busy {
                    self.busy.insert(row)
                } else {
                    self.busy.remove(&row)
                };
                if changed {
                    self.show_messages();
                }
            }
            UiUpdate::Arrived {
                chat_name,
                is_group,
                message,
            } => self.arrived(&chat_name, is_group, &message),
            UiUpdate::Show(chat) => {
                self.show_window();
                if let Some(chat) = chat.filter(|id| self.chats.iter().any(|c| c.id == *id)) {
                    self.open(&chat, None);
                }
            }
            UiUpdate::Picked { chat, files, shown } => {
                if chat == self.current {
                    self.picked(files, shown);
                }
            }
            UiUpdate::Error(e) => self.error(&e),
        }
    }

    /// Asks for everything on screen again: older messages change too, for example when
    /// someone reacts to one.
    fn reload(&mut self) {
        let chat = self.current.clone();
        if std::mem::take(&mut self.complete) {
            // More history can have arrived since.
            self.older_blocked = false;
        }
        self.send(match self.messages.first() {
            Some(first) if self.messages.len() >= crate::store::PAGE as usize => Command::Reload {
                chat,
                from: first.cursor,
            },
            _ => Command::LoadMessages { chat, before: None },
        });
    }

    fn add_messages(
        &mut self,
        before: Option<Cursor>,
        focus: Option<Cursor>,
        since: Option<Cursor>,
        page: Vec<Message>,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let end = self.scroll_to_end || window.get_at_bottom();
        let more = page.len() >= crate::store::PAGE as usize;
        if before.is_some() {
            self.older_blocked = !more;
            self.complete = !more;
            let mut page = page;
            page.append(&mut self.messages);
            self.messages = page;
        } else if focus.is_some() || self.messages.is_empty() {
            self.older_blocked = !more;
            self.complete = !more;
            self.messages = page;
        } else {
            merge_newest(&mut self.messages, since, page);
        }
        self.show_messages();
        if let Some(focus) = focus {
            let is_target = |i: &Option<usize>| i.is_some_and(|i| self.messages[i].cursor == focus);
            if let Some(row) = self.index.iter().position(is_target) {
                // A few rows of context above the match.
                window.invoke_scroll_to_top(row.saturating_sub(3) as i32);
            }
        } else if before.is_none() && end {
            self.scroll_to_end = false;
            window.invoke_scroll_to_end();
        }
    }

    /// The open chat can be renamed or deleted from the phone.
    fn show_current(&mut self) {
        if self.current.is_empty() {
            return;
        }
        match self.chat() {
            Some(chat) => {
                let (name, initials) = (chat.name.clone(), view::initials(&chat.name));
                self.bridge(|b| {
                    b.set_current_name(name.into());
                    b.set_current_initials(initials.into());
                });
            }
            None => self.close_chat(),
        }
    }

    fn show_chats(&self) {
        let now = chrono::Local::now();
        let chats = view::chat_rows(&self.chats, &self.typing, &self.query, self.filter, &now);
        let results = view::result_rows(&self.results, &self.chats, &now);
        self.bridge(|b| {
            replace(b.get_chats(), chats, |m| b.set_chats(m));
            replace(b.get_results(), results, |m| b.set_results(m));
        });
        if let Some(tray) = self.tray.as_ref().and_then(|t| t.upgrade()) {
            tray.set_unread(
                self.chats
                    .iter()
                    .filter(|c| c.unread > 0 && !c.archived && !view::is_apart(c))
                    .count() as i32,
            );
        }
    }

    fn show_messages(&mut self) {
        let group = self.chat().is_some_and(|c| c.is_group);
        let now = chrono::Local::now();
        let (rows, index) = view::message_rows(&self.messages, group, self.focus, &self.busy, &now);
        self.index = index;
        self.bridge(|b| replace(b.get_rows(), rows, |m| b.set_rows(m)));
    }
}

/// Changes only the rows that differ: a list keeps its scroll position when rows are
/// inserted above the view, but not when the whole model is replaced.
fn replace<T: Clone + PartialEq + 'static>(
    model: ModelRc<T>,
    rows: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    let Some(old) = model.as_any().downcast_ref::<VecModel<T>>() else {
        return set(ModelRc::new(VecModel::from(rows)));
    };
    let shorter = old.row_count().min(rows.len());
    let same = |i: usize, j: usize| old.row_data(i).as_ref() == Some(&rows[j]);
    let head = (0..shorter).take_while(|&i| same(i, i)).count();
    let (old_len, new_len) = (old.row_count(), rows.len());
    let tail = (1..=shorter - head)
        .take_while(|&k| same(old_len - k, new_len - k))
        .count();
    let (removed, added) = (old_len - head - tail, new_len - head - tail);
    let changed = removed.min(added);
    // Changed rows sit next to the kept tail, so rows added on top go in above them.
    for _ in changed..removed {
        old.remove(head);
    }
    for (i, row) in rows[head..head + added - changed].iter().enumerate() {
        old.insert(head + i, row.clone());
    }
    for (i, row) in rows
        .into_iter()
        .enumerate()
        .take(head + added)
        .skip(head + added - changed)
    {
        old.set_row_data(i, row);
    }
}

/// Replaces the newest part of `messages` with a fresh `page`, keeping older pages.
/// The page covers everything from `since`, or else from its own first message.
fn merge_newest(messages: &mut Vec<Message>, since: Option<Cursor>, page: Vec<Message>) {
    let whole = page.len() < crate::store::MOST as usize;
    let first = page.first().map(|m| m.cursor);
    let Some(first) = since.filter(|_| whole).or(first) else {
        // The chat was cleared.
        messages.clear();
        return;
    };
    messages.retain(|m| m.cursor < first);
    messages.extend(page);
}

fn qr_image(code: &str) -> Result<Image, qrcode::types::QrError> {
    let qr = qrcode::QrCode::new(code)?;
    let width = qr.width() as u32;
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(width, width);
    for (pixel, color) in pixels.make_mut_slice().iter_mut().zip(qr.to_colors()) {
        *pixel = color.select(Rgb8Pixel::new(0, 0, 0), Rgb8Pixel::new(255, 255, 255));
    }
    Ok(Image::from_rgb8(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_always_ends_with_the_new_rows() {
        let cases: [(&[i32], &[i32]); 9] = [
            (&[], &[1, 2]),
            (&[1, 2], &[]),
            (&[3, 4], &[1, 2, 3, 4]),
            (&[1, 2], &[1, 2, 3]),
            (&[9, 3, 4], &[1, 2, 8, 3, 4]),
            (&[1, 2, 3, 4], &[1, 4]),
            (&[1, 1, 1], &[1, 1]),
            (&[1, 2, 3], &[4, 5]),
            (&[1, 2], &[1, 2]),
        ];
        for (old, new) in cases {
            let model = ModelRc::new(VecModel::from(old.to_vec()));
            replace(model.clone(), new.to_vec(), |_| {
                panic!("model should be reused")
            });
            assert_eq!(model.iter().collect::<Vec<_>>(), new, "{old:?} -> {new:?}");
        }
    }

    #[test]
    fn a_reload_replaces_what_it_covers_and_keeps_older_pages() {
        let message = |row: i64, body: &str| Message {
            cursor: Cursor {
                timestamp: row,
                row,
            },
            key: MessageKey {
                chat: "a".into(),
                sender: String::new(),
                id: row.to_string(),
            },
            sender_name: String::new(),
            address: String::new(),
            kind: model::Kind::Text,
            media: None,
            body: body.into(),
            mentions: vec![],
            quote: None,
            status: model::Status::Sent,
            forwarded: false,
            edited: false,
            revoked: false,
            starred: false,
            poll: None,
            link: None,
            reactions: vec![],
        };
        let mut shown: Vec<_> = (1..=5).map(|i| message(i, "lama")).collect();
        let since = shown[1].cursor;
        // Number 2, where the reload began, was deleted meanwhile.
        let page = vec![message(3, "baru"), message(4, "baru"), message(5, "baru")];
        merge_newest(&mut shown, Some(since), page);
        let rows: Vec<_> = shown.iter().map(|m| (m.cursor.row, &*m.body)).collect();
        assert_eq!(rows, [(1, "lama"), (3, "baru"), (4, "baru"), (5, "baru")]);
    }
}
