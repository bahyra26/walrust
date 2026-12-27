//! Videos of the chats, played in the window.
use super::*;
use std::path::Path;

/// What is being watched.
pub(super) struct Cinema {
    message: Message,
    /// The file, once it is here: played again from the start after the end.
    path: Option<PathBuf>,
    /// From 0 to 1.
    volume: f64,
}

/// `film-state` in the window.
const LOADING: i32 = 0;
const PLAYING: i32 = 1;
const FAILED: i32 = 2;
const OVER: i32 = 3;

/// Files that are shown here even if they were sent as documents.
pub(super) fn kind_of(m: &Message) -> model::Kind {
    let name = m.media.as_ref().map_or("", |f| &f.name);
    match (m.kind, media::extension(name).as_str()) {
        (model::Kind::Document, "jpg" | "jpeg" | "png" | "webp") => model::Kind::Image,
        // Sound too: the page is the same, only without a picture.
        (
            model::Kind::Document,
            "mp4" | "mov" | "m4v" | "mkv" | "webm" | "mp3" | "m4a" | "wav" | "flac",
        ) => model::Kind::Video,
        (kind, _) => kind,
    }
}

impl State {
    pub(super) fn open_film(&mut self, m: &Message) {
        // Neither a voice message nor the video before goes on beside it.
        self.player = None;
        self.show_playing();
        self.film = None;
        let row = m.cursor.row;
        self.cinema = Some(Cinema {
            message: m.clone(),
            path: None,
            volume: 1.,
        });
        // A document has none.
        let small = match m.kind {
            model::Kind::Video => self.pictures.borrow_mut().get(row as i32).image,
            _ => Image::default(),
        };
        let who = match m.key.from_me() {
            true => crate::lang::t("Kamu").into(),
            false => m.sender_name.clone(),
        };
        let name = m.media.as_ref().map_or("", |f| &f.name);
        self.bridge(|b| {
            b.set_viewer_image(small);
            b.set_film_from(who.into());
            let words = match m.kind {
                model::Kind::Document => name,
                _ => view::caption(&m.body, name),
            };
            b.set_film_caption(words.into());
            b.set_film_state(LOADING);
            b.set_film_part(0.);
            b.set_film_time("".into());
            b.set_film_volume(1.);
            b.set_film_open(true);
        });
        self.send(Command::PlayFile { row });
    }

    pub(super) fn is_watching(&self, row: i64) -> bool {
        let watched = self.cinema.as_ref();
        watched.is_some_and(|c| c.message.cursor.row == row)
    }

    pub(super) fn film_here(&mut self, path: &Path) {
        self.film = None;
        self.frames = Default::default();
        self.fit_film();
        let queue = self.queue.clone();
        let tell = move || queue.send(UiUpdate::Film);
        self.film = Player::film(path, self.frames.clone(), tell).ok();
        if let (Some(c), Some(film)) = (&mut self.cinema, &self.film) {
            c.path = Some(path.into());
            let _ = film.set_volume(c.volume);
        }
        let state = if self.film.is_some() { PLAYING } else { FAILED };
        self.bridge(|b| b.set_film_state(state));
        self.tick_film();
    }

    pub(super) fn film_failed(&mut self) {
        self.film = None;
        self.bridge(|b| b.set_film_state(FAILED));
    }

    /// Windows draws the pictures as large as they are shown.
    pub(super) fn fit_film(&self) {
        self.bridge(|b| {
            let room = (b.get_film_width() as u32, b.get_film_height() as u32);
            self.frames.set_room(room);
        });
    }

    /// Moves the bar along, and notices the end.
    pub(super) fn tick_film(&mut self) {
        let Some(film) = &self.film else { return };
        if film.failed() {
            return self.film_failed();
        }
        let (at, total) = film.progress();
        let (over, paused) = (film.ended(), film.paused());
        let time = format!(
            "{} / {}",
            view::length(at as u32),
            view::length(total as u32)
        );
        self.bridge(|b| {
            b.set_film_state(if over { OVER } else { PLAYING });
            b.set_film_paused(paused || over);
            b.set_film_part((at / total.max(0.1)).min(1.) as f32);
            b.set_film_time(time.into());
        });
    }

    pub(super) fn toggle_film(&mut self) {
        if self.film.as_ref().is_some_and(Player::ended) {
            let path = self.cinema.as_ref().and_then(|c| c.path.clone());
            return path.into_iter().for_each(|p| self.film_here(&p));
        }
        if let Some(film) = &self.film {
            let _ = film.toggle();
        }
    }

    /// To a part of the whole, or by some seconds.
    pub(super) fn seek_film(&mut self, part: f32, by: f32) {
        // After the end nothing is played any more.
        if self.film.as_ref().is_some_and(Player::ended) {
            self.toggle_film();
        }
        if let Some(film) = &self.film {
            let (at, total) = film.progress();
            let to = if by == 0. {
                total * f64::from(part)
            } else {
                at + f64::from(by)
            };
            let _ = film.seek(to.clamp(0., (total - 0.2).max(0.)));
        }
        self.tick_film();
    }

    pub(super) fn set_film_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0., 1.);
        if let Some(c) = &mut self.cinema {
            c.volume = volume.into();
        }
        if let Some(film) = &self.film {
            let _ = film.set_volume(volume.into());
        }
        self.bridge(|b| b.set_film_volume(volume));
    }

    pub(super) fn film_full(&self, full: bool) {
        if let Some(w) = self.window.upgrade() {
            w.window().set_fullscreen(full);
            w.global::<Bridge>().set_film_full(full);
        }
    }

    pub(super) fn save_film(&self) {
        if let Some(c) = &self.cinema {
            self.save_as(&c.message);
        }
    }

    pub(super) fn film_outside(&mut self) {
        if let Some(row) = self.cinema.as_ref().map(|c| c.message.cursor.row) {
            self.close_film();
            self.send(Command::OpenFile { row });
        }
    }

    pub(super) fn close_film(&mut self) {
        if self.cinema.take().is_some() {
            self.film = None;
            self.frames = Default::default();
            if self
                .window
                .upgrade()
                .is_some_and(|w| w.window().is_fullscreen())
            {
                self.film_full(false);
            }
            self.bridge(|b| {
                b.set_film_open(false);
                b.set_viewer_image(Image::default());
            });
            self.focus_back();
        }
    }
}
