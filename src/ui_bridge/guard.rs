//! The password in front of the window.
use super::*;
use crate::lang::t;
use crate::say;
use std::time::{Duration, Instant};

/// Wrong passwords in a row before one has to wait.
const TRIES: u32 = 5;
const WAIT: Duration = Duration::from_secs(30);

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
        self.show_lock();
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
            // Nothing may go on behind it.
            self.recorder = None;
            if self.camera.is_some() {
                self.close_camera();
            }
            // The call goes on, but nobody is filmed without seeing it.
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
    }

    pub(super) fn try_unlock(&mut self, word: &str) {
        let now = Instant::now();
        match self.guard.wait.filter(|until| *until > now) {
            Some(until) => {
                let left = (until - now).as_secs() + 1;
                let told = say!("Terlalu banyak salah. Coba lagi dalam {left} detik.", left);
                self.bridge(|b| b.set_lock_problem(told.into()));
            }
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
            self.show_lock();
            return self.mark_seen();
        }
        self.guard.wrong += 1;
        if self.guard.wrong >= TRIES {
            self.guard.wait = Some(Instant::now() + WAIT);
        }
        self.bridge(|b| b.set_lock_problem(t("Kata sandi salah.").into()));
    }
}
