//! What is shown before the chats: opening the data, linking a phone, and its history.
use super::*;
use crate::lang::t;
use crate::model::{HistoryPart, Trouble};
use std::time::{Duration, Instant};

/// The first screen stays at least this long, or it would only flash.
const SHOWN: Duration = Duration::from_millis(1000);
/// The phone sends its history in parts. Nothing for this long means that was the last;
/// if another one comes after all, it is stored while the chats are shown already.
const QUIET: Duration = Duration::from_secs(12);
/// It may take a while to put the first part together.
const FIRST: Duration = Duration::from_secs(90);
/// After this the user may go on without the rest.
const LONG: Duration = Duration::from_secs(6);
/// Enough for the bar to become full, and to be seen like that for half a second.
const FULL: Duration = Duration::from_millis(900);

/// How the history of a phone that was just linked comes along.
#[derive(Clone, Copy, Debug)]
struct Sync {
    began: Instant,
    /// When something last came.
    last: Option<Instant>,
    /// Those that are stored.
    chats: u32,
    /// 0 while the phone does not say.
    percent: u32,
    complete: bool,
    /// Since when the bar is full.
    full: Option<Instant>,
}

impl Sync {
    fn new(now: Instant) -> Self {
        Self {
            began: now,
            last: None,
            chats: 0,
            percent: 0,
            complete: false,
            full: None,
        }
    }

    /// The parts are not always in order, and the bar does not go back.
    fn part(&mut self, now: Instant, part: HistoryPart) {
        self.last = Some(now);
        self.chats = self.chats.max(part.chats);
        self.percent = self.percent.max(part.percent.unwrap_or(0).min(100));
        self.complete |= part.last;
    }

    fn is_over(&self, now: Instant) -> bool {
        self.complete
            || match self.last {
                Some(last) => now - last >= QUIET,
                None => now - self.began >= FIRST,
            }
    }
}

pub(super) struct Begin {
    since: Instant,
    /// How long this screen stays at least.
    shown: Duration,
    /// The chats are there to be shown.
    chats: bool,
    over: bool,
    sync: Option<Sync>,
    timer: slint::Timer,
}

impl Begin {
    pub(super) fn new() -> Self {
        Self {
            since: Instant::now(),
            shown: SHOWN,
            chats: false,
            over: false,
            sync: None,
            timer: slint::Timer::default(),
        }
    }

    /// Nobody sees it, so it does not have to stay.
    pub(super) fn at_once(&mut self) {
        self.shown = Duration::ZERO;
    }
}

/// What to tell about a missing connection.
pub(super) fn trouble(why: Trouble) -> &'static str {
    t(match why {
        Trouble::Unknown => "Cek internetmu. Walrust menyambung lagi sendiri.",
        Trouble::NoInternet => {
            "PC ini tidak ada internet. Walrust menyambung lagi begitu internetnya kembali."
        }
        Trouble::Unreachable => {
            "Internet ada, tapi WhatsApp belum terjangkau. Coba jaringan lain, atau matikan VPN dan antivirus sebentar."
        }
        Trouble::Outdated => "WhatsApp menolak versi ini. Pakai Walrust versi terbaru.",
        Trouble::Replaced => {
            "Akun ini sedang dibuka di aplikasi lain dengan tautan yang sama. Tutup yang lain, lalu sambungkan."
        }
        Trouble::Refused => {
            "WhatsApp menolak akun ini untuk sementara. Cek WhatsApp di HP. Chat di PC ini tetap aman."
        }
    })
}

/// A code in two halves, as phones show it.
fn halves(code: &str) -> String {
    match (code.is_ascii(), code.len()) {
        (true, 8) => format!("{}-{}", &code[..4], &code[4..]),
        _ => code.into(),
    }
}

impl State {
    /// The first list of chats came.
    pub(super) fn chats_there(&mut self) {
        if !std::mem::replace(&mut self.begin.chats, true) {
            self.bridge(|b| b.set_not_started("".into()));
            let queue = self.queue.clone();
            let left = self.begin.shown.saturating_sub(self.begin.since.elapsed());
            slint::Timer::single_shot(left, move || queue.send(UiUpdate::Tick));
        }
    }

    /// Time passed, or something came: goes on to the chats once they are there.
    pub(super) fn look_ready(&mut self) {
        if self.begin.over || !self.begin.chats {
            return;
        }
        let now = Instant::now();
        let Some(sync) = &mut self.begin.sync else {
            if now - self.begin.since >= self.begin.shown {
                self.now_ready();
            }
            return;
        };
        if sync.full.is_none() && sync.is_over(now) {
            sync.full = Some(now);
            let queue = self.queue.clone();
            slint::Timer::single_shot(FULL, move || queue.send(UiUpdate::Tick));
        }
        let sync = *sync;
        if sync.full.is_some_and(|since| now - since >= FULL) {
            return self.now_ready();
        }
        self.bridge(|b| {
            b.set_sync_chats(sync.chats as i32);
            b.set_sync_percent(sync.percent as i32);
            b.set_sync_full(sync.full.is_some());
            b.set_sync_long(now - sync.began >= LONG);
        });
    }

    pub(super) fn now_ready(&mut self) {
        self.begin.over = true;
        self.begin.sync = None;
        self.begin.timer.stop();
        self.bridge(|b| {
            b.set_ready(true);
            b.set_syncing(false);
        });
        if !self.guard.locked {
            self.focus_back();
        }
        // The first code for the phone is awaited too, instead of showing that there is none.
        if !self.logged_out {
            self.arrive();
        }
    }

    pub(super) fn not_started(&mut self, why: &str) {
        match self.begin.chats {
            true => self.error(why),
            false => {
                self.bridge(|b| b.set_not_started(why.into()));
                self.arrive();
            }
        }
    }

    pub(super) fn no_code(&mut self, why: Option<Trouble>) {
        self.bridge(|b| {
            b.set_has_qr(false);
            b.set_qr_trouble(why.map(trouble).unwrap_or_default().into());
        });
        if why.is_some() {
            self.arrive();
        }
    }

    pub(super) fn link_number(&self, number: &str) {
        if number.trim().is_empty() {
            return;
        }
        self.bridge(|b| {
            b.set_linking(true);
            b.set_link_trouble("".into());
        });
        self.send(Command::LinkNumber(model::Secret(number.trim().into())));
    }

    pub(super) fn link_code(&self, code: &str) {
        self.bridge(|b| {
            b.set_linking(false);
            b.set_link_trouble("".into());
            b.set_link_code(halves(code).into());
        });
    }

    /// Also without a reason, when the user wants another one.
    pub(super) fn link_code_failed(&self, why: &str) {
        self.bridge(|b| {
            b.set_linking(false);
            b.set_link_code("".into());
            b.set_link_trouble(why.into());
        });
    }

    /// The phone accepted this PC: its history comes before the chats are shown.
    pub(super) fn linked(&mut self) {
        self.link_code_failed("");
        self.logged_out = false;
        self.begin.over = false;
        self.begin.sync = Some(Sync::new(Instant::now()));
        self.bridge(|b| {
            b.set_sync_chats(0);
            b.set_sync_percent(0);
            b.set_sync_full(false);
            b.set_sync_long(false);
            b.set_syncing(true);
            b.set_ready(false);
        });
        let queue = self.queue.clone();
        let every = Duration::from_secs(1);
        let ask = move || queue.send(UiUpdate::Tick);
        let timer = &self.begin.timer;
        timer.start(slint::TimerMode::Repeated, every, ask);
    }

    pub(super) fn history_told(&mut self, part: HistoryPart) {
        if let Some(sync) = &mut self.begin.sync {
            sync.part(Instant::now(), part);
            self.look_ready();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_shown_like_on_the_phone() {
        assert_eq!(halves("ABCD1234"), "ABCD-1234");
        assert_eq!(halves("ABC"), "ABC");
    }

    #[test]
    fn the_history_is_over_when_all_is_there_or_nothing_more_comes() {
        let start = Instant::now();
        let after = |s: u64| start + Duration::from_secs(s);
        let part = |chats, percent, last| HistoryPart {
            chats,
            percent,
            last,
        };
        let mut sync = Sync::new(start);
        assert!(!sync.is_over(after(60)) && sync.is_over(after(90)));
        sync.part(after(70), part(3, Some(40), false));
        sync.part(after(80), part(9, None, false));
        sync.part(after(85), part(8, Some(12), false));
        assert_eq!((sync.percent, sync.chats), (40, 9), "it does not go back");
        assert!(!sync.is_over(after(96)) && sync.is_over(after(97)));
        sync.part(after(96), part(9, Some(100), true));
        assert!(sync.is_over(after(96)));
    }
}
