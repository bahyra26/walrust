//! The password in front of the window.
use super::*;
use crate::lang::t;
use crate::say;
use std::time::{Duration, Instant};

/// Wrong passwords in a row before one has to wait.
const TRIES: u32 = 5;
const WAIT: Duration = Duration::from_secs(30);
/// Without use, the folder closes sooner than the app.
const FOLDER: Duration = Duration::from_secs(5 * 60);

/// The folder as an index of [`view::Filter`].
const LOCKED: i32 = 9;

/// Fewest letters of a password.
const SHORTEST: usize = 4;

/// What the page for a password is open for, as `Bridge.lock-form`.
const MAKE: i32 = 1;
const REMOVE: i32 = 3;

/// A chat, and the place in it that is to be shown.
type Place = (String, Option<Cursor>);

/// What the first password was wanted for.
enum Next {
    /// This chat goes behind it.
    Lock(String),
    /// The folder is opened, with a chat of it.
    Show(Option<Place>),
}

pub(super) struct Guard {
    /// A password is set.
    pub(super) set: bool,
    /// Also until the backend said whether there is one.
    pub(super) locked: bool,
    used: Instant,
    wrong: u32,
    wait: Option<Instant>,
    /// The backend is still at the last one.
    checking: bool,
    timer: slint::Timer,
    /// The chats behind the password can be seen.
    pub(super) folder: bool,
    /// The password is asked for to see them, and which one is wanted.
    wanted: Option<Option<Place>>,
    /// The page for a password, 0 while it is closed.
    form: i32,
    next: Option<Next>,
}

impl Guard {
    pub(super) fn new() -> Self {
        Self {
            set: false,
            locked: true,
            used: Instant::now(),
            wrong: 0,
            wait: None,
            checking: false,
            timer: slint::Timer::default(),
            folder: false,
            wanted: None,
            form: 0,
            next: None,
        }
    }
}

impl State {
    /// A password was set or removed, or the app just started.
    pub(super) fn lock_known(&mut self, set: bool) {
        let starting = self.guard.locked && !self.guard.set;
        self.guard.set = set;
        self.guard.used = Instant::now();
        self.bridge(|b| {
            b.set_has_lock(set);
            b.set_lock_known(true);
        });
        if set {
            let queue = self.queue.clone();
            let every = Duration::from_secs(5);
            let ask = move || queue.send(UiUpdate::Tick);
            self.guard
                .timer
                .start(slint::TimerMode::Repeated, every, ask);
        } else {
            self.guard.timer.stop();
        }
        self.guard.locked = set && starting;
        if self.guard.form == 0 {
            return self.show_lock();
        }
        (self.guard.wrong, self.guard.wait) = (0, None);
        let next = self.guard.next.take();
        self.close_lock_form();
        match next.filter(|_| set) {
            Some(Next::Lock(chat)) => self.lock_chat(&chat, true),
            // Whoever just made the password does not have to give it.
            Some(Next::Show(chat)) => {
                self.guard.folder = true;
                self.open_folder(chat);
            }
            None => {}
        }
    }

    /// The page to make, change or remove the password.
    pub(super) fn open_lock_form(&mut self, kind: i32) {
        self.guard.form = kind;
        self.bridge(|b| {
            b.set_lock_form_problem("".into());
            b.set_lock_form(kind);
        });
    }

    pub(super) fn close_lock_form(&mut self) {
        (self.guard.form, self.guard.next) = (0, None);
        self.bridge(|b| b.set_lock_form(0));
        self.focus_back();
    }

    pub(super) fn save_lock(&mut self, old: &str, new: &str, same: &str) {
        let problem = match self.guard.form {
            0 => return,
            _ if self.must_wait().is_some() => self.must_wait().unwrap_or_default(),
            REMOVE => String::new(),
            _ if new.chars().count() < SHORTEST => t("Minimal 4 karakter.").into(),
            _ if new != same => t("Kedua kata sandi belum sama.").into(),
            _ => String::new(),
        };
        self.bridge(|b| b.set_lock_form_problem(problem.as_str().into()));
        if problem.is_empty() {
            let new = if self.guard.form == REMOVE { "" } else { new };
            self.send(Command::SetLock {
                old: model::Secret(old.into()),
                new: model::Secret(new.into()),
            });
        }
    }

    pub(super) fn lock_refused(&mut self, wrong: bool, why: &str) {
        if wrong {
            self.count_wrong();
        }
        self.bridge(|b| b.set_lock_form_problem(why.into()));
    }

    /// Too many wrong ones in a row.
    fn must_wait(&self) -> Option<String> {
        let left = self
            .guard
            .wait?
            .checked_duration_since(Instant::now())?
            .as_secs()
            + 1;
        Some(say!(
            "Terlalu banyak salah. Coba lagi dalam {left} detik.",
            left
        ))
    }

    fn count_wrong(&mut self) {
        self.guard.wrong += 1;
        if self.guard.wrong >= TRIES {
            self.guard.wait = Some(Instant::now() + WAIT);
        }
    }

    fn show_lock(&self) {
        self.bridge(|b| b.set_locked(self.guard.locked));
        if !self.guard.locked {
            self.focus_back();
        }
    }

    pub(super) fn lock(&mut self) {
        if self.guard.set && !self.guard.locked {
            self.guard.locked = true;
            self.close_folder();
            self.close_lock_form();
            // Nothing may go on behind it.
            self.recorder = None;
            if self.camera.is_some() {
                self.close_camera();
            }
            // The call goes on, but nobody is filmed without seeing it, nor their screen shown.
            if self.crowd.shares {
                self.send(Command::ShareScreen(None));
            }
            // Also if it is only about to turn on, which is not known here yet.
            self.send(Command::Film(false));
            self.player = None;
            self.show_playing();
            self.peek.stays = false;
            self.leave_hovered();
            self.close_film();
            self.close_paper();
            if self.story.is_some() {
                self.close_story();
            }
            if let Some(toasts) = &self.toasts {
                toasts.clear();
            }
            self.notified.clear();
            self.bridge(|b| b.set_lock_problem("".into()));
            self.show_lock();
            self.follow_mini();
        }
    }

    pub(super) fn used(&mut self) {
        self.guard.used = Instant::now();
    }

    pub(super) fn lock_if_unused(&mut self) {
        let after = u64::from(self.settings.lock_after) * 60;
        let plays = self.player.is_some() || self.film.is_some();
        let busy = plays || self.recorder.is_some() || self.talking;
        if after > 0 && !busy && self.guard.used.elapsed().as_secs() >= after {
            self.lock();
        }
        if self.guard.folder && !busy && self.guard.used.elapsed() >= FOLDER {
            self.close_folder();
        }
    }

    /// Behind the password, which was not given yet.
    pub(super) fn is_hidden(&self, chat: &str) -> bool {
        !self.guard.folder && self.is_locked(chat)
    }

    pub(super) fn is_locked(&self, chat: &str) -> bool {
        self.chats.iter().any(|c| c.locked && c.id == chat)
    }

    /// There is none yet, and without it nothing can go behind it.
    fn make_password(&mut self, next: Next) {
        self.open_lock_form(MAKE);
        self.guard.next = Some(next);
    }

    /// Shows the locked chats, or one of them, once the password was given.
    pub(super) fn open_folder(&mut self, chat: Option<Place>) {
        if self.guard.folder {
            self.choose_filter(LOCKED);
            if let Some((id, target)) = chat {
                self.open(&id, target);
            }
        } else if !self.guard.set {
            self.make_password(Next::Show(chat));
        } else {
            self.guard.wanted = Some(chat);
            self.bridge(|b| {
                b.set_lock_problem("".into());
                b.set_folder_asks(true);
            });
        }
    }

    pub(super) fn leave_folder_alone(&mut self) {
        self.guard.wanted = None;
        self.bridge(|b| b.set_folder_asks(false));
        self.focus_back();
    }

    pub(super) fn close_folder(&mut self) {
        self.guard.wanted = None;
        self.bridge(|b| b.set_folder_asks(false));
        if !std::mem::take(&mut self.guard.folder) {
            return;
        }
        if self.is_locked(&self.current) {
            self.close_chat();
        }
        if self.filter == view::Filter::Locked {
            self.choose_filter(0);
        }
    }

    /// Puts a chat behind the password, or back to the others.
    pub(super) fn lock_chat(&mut self, chat: &str, on: bool) {
        if on && !self.guard.set {
            return self.make_password(Next::Lock(chat.into()));
        }
        // Also reachable from the page of a person in a group.
        if !on && !self.guard.folder {
            return self.open_folder(None);
        }
        if on && !self.guard.folder && self.current == chat {
            self.close_chat();
        }
        self.send(Command::Chat {
            chat: chat.into(),
            action: model::ChatAction::Lock(on),
        });
    }

    pub(super) fn try_unlock(&mut self, word: &str) {
        match self.must_wait() {
            Some(told) => self.bridge(|b| b.set_lock_problem(told.into())),
            None if word.is_empty() || self.guard.checking => {}
            None => {
                self.guard.checking = true;
                self.send(Command::Unlock(model::Secret(word.into())));
            }
        }
    }

    pub(super) fn unlocked(&mut self, right: bool) {
        self.guard.checking = false;
        if right {
            (self.guard.wrong, self.guard.wait) = (0, None);
            self.guard.locked = false;
            self.guard.used = Instant::now();
            self.bridge(|b| b.set_lock_problem("".into()));
            if let Some(chat) = self.guard.wanted.take() {
                self.guard.folder = true;
                self.bridge(|b| b.set_folder_asks(false));
                return self.open_folder(chat);
            }
            self.show_lock();
            self.follow_mini();
            return self.mark_seen();
        }
        self.count_wrong();
        self.bridge(|b| b.set_lock_problem(t("Kata sandi salah.").into()));
    }
}
