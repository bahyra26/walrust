//! Status updates: listing them, looking at them and posting new ones.
use super::actions::color;
use super::connect::person_row;
use super::updates::replace;
use super::*;
use crate::lang::t;
use crate::story;
use model::{Kind, STATUS, Status};

/// Of someone else's update only our own reaction is known.
fn own_reaction(m: &Message) -> &str {
    m.reactions.first().map_or("", |(emoji, _)| emoji)
}

/// The updates being looked at.
#[derive(Default)]
pub(super) struct Story {
    /// Whose come one after another. Fixed at the start: looking changes the list.
    queue: Vec<String>,
    /// Whose now; empty for our own.
    person: String,
    /// The message shown now.
    id: String,
}

/// Photos and videos about to be posted, with their captions.
#[derive(Default)]
pub(super) struct Posting {
    files: Vec<(PathBuf, String)>,
    at: usize,
}

impl State {
    fn updates_of(&self, person: &str) -> Vec<&Message> {
        let theirs = |m: &&Message| m.key.sender == person && !m.revoked;
        self.updates_seen.iter().filter(theirs).collect()
    }

    pub(super) fn show_stories(&self) {
        let now = chrono::Local::now();
        let row = |p: &story::Person| {
            let last = p.updates[p.updates.len() - 1];
            let (fresh, old) =
                story::ring(p.updates.len(), if p.is_new() { p.seen() } else { 999 });
            let paper = last.paper.unwrap_or(story::PAPERS[0]);
            let words = last.kind == Kind::Text;
            ui::StoryRow {
                id: p.id.into(),
                name: p.name.into(),
                initials: view::face(p.name).into(),
                tint: view::tint(p.id),
                time: view::day_and_time(last.cursor.timestamp, &now).into(),
                ring_new: fresh.into(),
                ring_old: old.into(),
                media_id: match last.kind {
                    Kind::Image | Kind::Video => last.cursor.row as i32,
                    _ => -1,
                },
                text: if words { last.body.as_str() } else { "" }.into(),
                color: color(paper.color),
                dark_text: story::needs_dark_text(paper.color),
            }
        };
        let (mut fresh, mut seen, mut mine) = (vec![], vec![], None);
        for p in story::people(&self.updates_seen) {
            match (p.id, p.is_new()) {
                ("", _) => mine = Some(row(&p)),
                (_, true) => fresh.push(row(&p)),
                _ => seen.push(row(&p)),
            }
        }
        self.bridge(|b| {
            b.set_has_story(mine.is_some());
            b.set_story_mine(mine.unwrap_or_else(|| ui::StoryRow {
                id: b.get_me_id(),
                initials: b.get_me_initials(),
                tint: b.get_me_tint(),
                media_id: -1,
                ..Default::default()
            }));
            replace(b.get_stories_new(), fresh, |m| b.set_stories_new(m));
            replace(b.get_stories_seen(), seen, |m| b.set_stories_seen(m));
        });
    }

    /// Something about the updates changed, maybe the one on screen.
    pub(super) fn stories_changed(&mut self, updates: Vec<Message>) {
        self.updates_seen = updates;
        self.show_stories();
        if let Some(open) = &self.story {
            let (person, id) = (open.person.clone(), open.id.clone());
            match self.updates_of(&person).iter().any(|m| m.key.id == id) {
                true => self.show_story(),
                // Deleted, or its day is over.
                false => self.close_story(),
            }
        }
    }

    pub(super) fn open_story(&mut self, person: &str) {
        let people = story::people(&self.updates_seen);
        let Some(chosen) = people.iter().find(|p| p.id == person) else {
            return;
        };
        let alike = |p: &&story::Person| !p.id.is_empty() && p.is_new() == chosen.is_new();
        let queue: Vec<String> = match person {
            "" => vec![String::new()],
            _ => people.iter().filter(alike).map(|p| p.id.into()).collect(),
        };
        self.player = None;
        self.story = Some(Story {
            queue,
            ..Default::default()
        });
        self.start_person(person.into());
        self.bridge(|b| b.set_story_open(true));
    }

    /// At the first update not seen yet, or else at the first.
    fn start_person(&mut self, person: String) {
        let updates = self.updates_of(&person);
        let fresh = updates.iter().find(|m| !story::is_seen(m));
        let Some(id) = fresh.or(updates.first()).map(|m| m.key.id.clone()) else {
            return self.close_story();
        };
        if let Some(open) = &mut self.story {
            (open.person, open.id) = (person, id);
        }
        self.enter_story();
    }

    pub(super) fn step_story(&mut self, delta: i32) {
        let Some(open) = &self.story else { return };
        let updates = self.updates_of(&open.person);
        let at = updates
            .iter()
            .position(|m| m.key.id == open.id)
            .unwrap_or(0) as i64;
        let next = usize::try_from(at + i64::from(delta)).ok();
        if let Some(m) = next.and_then(|i| updates.get(i)) {
            let id = m.key.id.clone();
            if let Some(open) = &mut self.story {
                open.id = id;
            }
            return self.enter_story();
        }
        let now = open
            .queue
            .iter()
            .position(|p| *p == open.person)
            .unwrap_or(0) as i64;
        let next = usize::try_from(now + i64::from(delta)).ok();
        match next.and_then(|i| open.queue.get(i)).cloned() {
            Some(person) => self.start_person(person),
            None if delta > 0 => self.close_story(),
            None => {}
        }
    }

    fn current_story(&self) -> Option<&Message> {
        let open = self.story.as_ref()?;
        let shown = |m: &&Message| m.key.sender == open.person && m.key.id == open.id;
        self.updates_seen.iter().find(shown)
    }

    /// Another update came on screen.
    fn enter_story(&mut self) {
        let Some(m) = self.current_story().cloned() else {
            return;
        };
        self.bridge(|b| {
            b.set_viewer_image(Image::default());
            b.set_story_views(Default::default());
        });
        self.viewing = None;
        self.film = None;
        if matches!(m.kind, Kind::Video | Kind::Audio) {
            self.load_film();
        }
        if !story::is_seen(&m) {
            self.send(Command::SeeStatus {
                target: m.key.clone(),
            });
        }
        if m.key.from_me() {
            self.send(Command::LoadViewers { row: m.cursor.row });
        }
        if m.kind == Kind::Image {
            self.viewing = Some(m.cursor.row);
            self.send(Command::LoadPicture {
                row: m.cursor.row,
                side: self.longest_side(),
                full: true,
            });
        }
        self.show_story();
        // What comes next is there when its turn comes.
        for row in self.ahead_of(&m) {
            self.send(Command::FetchFile { row });
        }
    }

    /// The next three of this person, and where the person after them begins.
    fn ahead_of(&self, shown: &Message) -> Vec<i64> {
        let later = self.updates_of(&shown.key.sender).into_iter();
        let later = later.filter(|u| u.cursor > shown.cursor).take(3);
        let mut ahead: Vec<&Message> = later.collect();
        if let Some(open) = &self.story
            && let Some(at) = open.queue.iter().position(|p| *p == open.person)
            && let Some(person) = open.queue.get(at + 1)
        {
            let theirs = self.updates_of(person);
            let first = theirs.iter().find(|m| !story::is_seen(m));
            ahead.extend(first.or(theirs.first()));
        }
        let with_file = ahead.into_iter().filter(|m| m.media.is_some());
        with_file.map(|m| m.cursor.row).collect()
    }

    /// A reaction to the update on screen; the same one again takes it back.
    pub(super) fn react_story(&mut self, emoji: &str) {
        let Some(m) = self.current_story().filter(|m| !m.key.from_me()) else {
            return;
        };
        let (target, given) = (m.key.clone(), own_reaction(m));
        let emoji = if given == emoji { "" } else { emoji };
        self.send(Command::React {
            target,
            emoji: emoji.into(),
        });
        // Seen at once; what WhatsApp says follows.
        self.bridge(|b| {
            let mut story = b.get_story();
            story.reaction = emoji.into();
            b.set_story(story);
        });
    }

    fn show_story(&self) {
        let (Some(open), Some(m)) = (&self.story, self.current_story()) else {
            return;
        };
        let updates = self.updates_of(&open.person);
        let mine = m.key.from_me();
        let paper = m.paper.unwrap_or(story::PAPERS[0]);
        let name = m.media.as_ref().map_or("", |f| &f.name);
        let kind = match m.kind {
            Kind::Text => 0,
            Kind::Image => 1,
            Kind::Video => 3,
            Kind::Audio => 4,
            _ => 5,
        };
        let now = chrono::Local::now();
        self.bridge(|b| {
            let (me, initials, tint) = (b.get_me_id(), b.get_me_initials(), b.get_me_tint());
            let person = if mine { t("Statusku") } else { &m.sender_name };
            b.set_story(ui::StoryView {
                id: if mine {
                    me
                } else {
                    open.person.as_str().into()
                },
                name: person.into(),
                initials: if mine {
                    initials
                } else {
                    view::face(person).into()
                },
                tint: if mine { tint } else { view::tint(&open.person) },
                mine,
                reaction: match mine {
                    true => "".into(),
                    false => own_reaction(m).into(),
                },
                time: view::day_and_time(m.cursor.timestamp, &now).into(),
                kind,
                media_id: m.cursor.row as i32,
                text: match kind {
                    5 => view::one_line(m.kind, &m.body).into(),
                    _ => view::caption(&m.body, name).into(),
                },
                color: color(paper.color),
                dark_text: story::needs_dark_text(paper.color),
                font: paper.font,
                index: updates
                    .iter()
                    .position(|u| u.key.id == open.id)
                    .unwrap_or(0) as i32,
                count: updates.len() as i32,
                state: match m.status {
                    Status::Failed => -1,
                    Status::Pending => 0,
                    _ => 1,
                },
            });
        });
    }

    pub(super) fn close_story(&mut self) {
        self.story = None;
        self.viewing = None;
        self.film = None;
        self.bridge(|b| {
            b.set_story_open(false);
            b.set_viewer_image(Image::default());
        });
        self.send(Command::ForgetStatusFiles);
        self.focus_back();
    }

    pub(super) fn reply_story(&self, text: &str) {
        if let Some(m) = self.current_story() {
            self.send(Command::SendText {
                chat: STATUS.into(),
                text: text.into(),
                quoted: Some(m.key.clone()),
                mentions: vec![],
            });
        }
    }

    pub(super) fn delete_story(&mut self) {
        if let Some(target) = self.current_story().map(|m| m.key.clone()) {
            self.send(Command::Revoke { target });
        }
        self.close_story();
    }

    pub(super) fn retry_story(&self) {
        if let Some(target) = self.current_story().map(|m| m.key.clone()) {
            self.send(Command::Retry { target });
        }
    }

    /// Fetches the video or sound on screen, to be played there.
    pub(super) fn load_film(&mut self) {
        self.film = None;
        if let Some(row) = self.current_story().map(|m| m.cursor.row) {
            self.bridge(|b| {
                b.set_story_film(0);
                b.set_story_part(0.);
            });
            self.send(Command::PlayFile { row });
        }
    }

    pub(super) fn is_story(&self, row: i64) -> bool {
        self.current_story().is_some_and(|m| m.cursor.row == row)
    }

    pub(super) fn start_film(&mut self, path: &std::path::Path) {
        // The one before must be silent first.
        self.film = None;
        self.frames = Default::default();
        let queue = self.queue.clone();
        let tell = move || queue.send(UiUpdate::Film);
        self.film = Player::film(path, self.frames.clone(), tell).ok();
        let held = self.window.upgrade().is_some_and(|w| {
            let b = w.global::<Bridge>();
            b.set_story_film(if self.film.is_some() { 1 } else { 2 });
            b.get_story_held()
        });
        self.hold_film(held);
        let muted = |w: AppWindow| w.global::<Bridge>().get_story_muted();
        self.mute_film(self.window.upgrade().is_some_and(muted));
    }

    pub(super) fn mute_film(&self, muted: bool) {
        if let Some(film) = &self.film {
            // Without the control it is heard as before.
            let _ = film.set_volume(if muted { 0. } else { 1. });
        }
    }

    pub(super) fn save_story(&self) {
        if let Some(m) = self.current_story() {
            self.save_as(m);
        }
    }

    pub(super) fn hold_film(&self, held: bool) {
        self.bridge(|b| b.set_story_held(held));
        if let Some(film) = &self.film
            && film.paused() != held
        {
            let _ = film.hold(held);
        }
    }

    /// Moves the bar along, and goes on when the film is over.
    pub(super) fn watch_film(&mut self) {
        let Some(film) = &self.film else { return };
        if film.failed() {
            self.film = None;
            return self.bridge(|b| b.set_story_film(2));
        }
        if film.ended() {
            self.film = None;
            return self.step_story(1);
        }
        let (at, total) = film.progress();
        self.bridge(|b| b.set_story_part((at / total.max(0.1)).min(1.) as f32));
    }

    pub(super) fn film_missing(&self) {
        if self.film.is_none() {
            self.bridge(|b| b.set_story_film(2));
        }
    }

    /// In the program Windows has for it.
    pub(super) fn play_story(&self) {
        if let Some(m) = self.current_story() {
            self.send(Command::OpenFile { row: m.cursor.row });
        }
    }

    pub(super) fn show_viewers(&self, row: i64, people: Vec<Mention>) {
        if self.current_story().is_some_and(|m| m.cursor.row == row) {
            let rows: Vec<_> = people.into_iter().map(person_row).collect();
            self.bridge(|b| b.set_story_views(ModelRc::new(VecModel::from(rows))));
        }
    }

    pub(super) fn post_story(&self, text: &str, paper: i32, font: i32) -> bool {
        let text = text.trim();
        if text.chars().count() > story::LONGEST {
            self.error("Status teks paling panjang 700 huruf.");
            return false;
        }
        let paper = story::PAPERS.get(paper as usize);
        let font = story::FONTS.get(font as usize);
        if let (Some(paper), Some(&font), false) = (paper, font, text.is_empty()) {
            self.send(Command::PostStatus {
                text: text.into(),
                paper: model::Paper { font, ..*paper },
            });
            return true;
        }
        false
    }

    pub(super) fn pick_story_files(&self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .add_filter(t("Foto dan video"), &["jpg", "jpeg", "png", "webp", "mp4"]);
        let queue = self.queue.clone();
        let picking = slint::spawn_local(async move {
            if let Some(files) = dialog.pick_files().await {
                let files = files.iter().map(|f| f.path().to_owned()).collect();
                queue.send(UiUpdate::StatusFiles(files));
            }
        });
        if picking.is_err() {
            self.error("Pilihan file tidak bisa dibuka.");
        }
    }

    pub(super) fn add_story_files(&mut self, files: Vec<PathBuf>) {
        let fits = |f: &PathBuf| matches!(media::shown_as(f), Kind::Image | Kind::Video);
        let files: Vec<_> = files.into_iter().filter(fits).take(ATTACH_LIMIT).collect();
        if files.is_empty() {
            return self.error("Status hanya bisa berisi foto (JPG, PNG, WebP) dan video MP4.");
        }
        self.posting = Posting {
            files: files.into_iter().map(|f| (f, String::new())).collect(),
            at: 0,
        };
        self.show_posting();
    }

    pub(super) fn step_story_files(&mut self, delta: i32, caption: &str) {
        let p = &mut self.posting;
        if let Some(file) = p.files.get_mut(p.at) {
            file.1 = caption.into();
        }
        let last = p.files.len().saturating_sub(1);
        p.at = (p.at as i64 + i64::from(delta)).clamp(0, last as i64) as usize;
        self.show_posting();
    }

    fn show_posting(&self) {
        let p = &self.posting;
        let shown = p.files.get(p.at);
        self.bridge(|b| {
            b.set_story_preview(Image::default());
            b.set_story_file(p.at as i32);
            b.set_story_files(p.files.len() as i32);
            if let Some((file, caption)) = shown {
                b.set_story_file_name(media::file_name(file).into());
                b.set_story_is_video(media::shown_as(file) == Kind::Video);
                b.set_story_caption(caption.as_str().into());
            }
        });
        let Some((file, _)) = shown.cloned() else {
            return;
        };
        let (queue, side) = (self.queue.clone(), self.longest_side());
        let loading = std::thread::Builder::new().name("preview".into());
        // Without a preview the name is shown.
        let _ = loading.spawn(move || {
            let picture = media::preview(&file, media::shown_as(&file), side);
            queue.send(UiUpdate::StatusPreview(file, picture));
        });
    }

    pub(super) fn show_preview(&self, file: &std::path::Path, picture: Option<&model::Picture>) {
        let now = self.posting.files.get(self.posting.at);
        if let (Some(p), true) = (picture, now.is_some_and(|f| f.0 == file)) {
            self.bridge(|b| b.set_story_preview(to_image(p)));
        }
    }

    pub(super) fn drop_story_files(&mut self) {
        self.posting = Posting::default();
        self.show_posting();
        self.focus_back();
    }

    pub(super) fn post_story_files(&mut self, caption: &str) {
        let p = &mut self.posting;
        if let Some(file) = p.files.get_mut(p.at) {
            file.1 = caption.into();
        }
        for (file, caption) in std::mem::take(&mut p.files) {
            let kind = media::shown_as(&file);
            self.send(Command::SendFiles {
                chat: STATUS.into(),
                files: vec![file],
                kind,
                caption: caption.trim().into(),
                quoted: None,
                mentions: vec![],
            });
        }
        self.drop_story_files();
    }
}
