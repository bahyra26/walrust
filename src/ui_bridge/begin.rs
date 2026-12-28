//! What is shown before the chats: opening the data, linking a phone, and its history.
use super::*;
use crate::lang::t;
use crate::model::Trouble;
use std::time::{Duration, Instant};

/// The first screen stays at least this long, or it would only flash.
const SHOWN: Duration = Duration::from_millis(1000);
/// The phone sends its history in parts. Nothing for this long means that was the last.
const QUIET: Duration = Duration::from_secs(20);
/// It may take a while to put the first part together.
const FIRST: Duration = Duration::from_secs(90);
/// After this the user may go on without the rest.
const LONG: Duration = Duration::from_secs(6);

/// How the history of a phone that was just linked comes along.
#[derive(Clone, Copy, Debug)]
struct Sync {
    began: Instant,
    /// When the last part came.
    last: Option<Instant>,
    percent: u32,
}

impl Sync {
    fn new(now: Instant) -> Self {
        Self {
            began: now,
            last: None,
            percent: 0,
        }
    }

    /// The parts are not always in order, and the bar does not go back.
    fn part(&mut self, now: Instant, percent: Option<u32>) {
        self.last = Some(now);
        self.percent = self.percent.max(percent.unwrap_or(0).min(100));
    }

    fn is_over(&self, now: Instant) -> bool {
        self.percent >= 100
            || match self.last {
                Some(last) => now - last >= QUIET,
                None => now - self.began >= FIRST,
            }
    }
}

pub(super) struct Begin {
    since: Instant,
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
            chats: false,
            over: false,
            sync: None,
            timer: slint::Timer::default(),
        }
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
            let left = SHOWN.saturating_sub(self.begin.since.elapsed());
            slint::Timer::single_shot(left, move || queue.send(UiUpdate::Tick));
        }
    }

    /// Time passed, or something came: goes on to the chats once they are there.
    pub(super) fn look_ready(&mut self) {
        if self.begin.over || !self.begin.chats {
            return;
        }
        let now = Instant::now();
        match self.begin.sync {
            Some(sync) if !sync.is_over(now) => self.bridge(|b| {
                b.set_sync_percent(sync.percent as i32);
                b.set_sync_long(now - sync.began >= LONG);
            }),
            None if now - self.begin.since < SHOWN => {}
            _ => self.now_ready(),
        }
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
    }

    pub(super) fn not_started(&mut self, why: &str) {
        match self.begin.chats {
            true => self.error(why),
            false => self.bridge(|b| b.set_not_started(why.into())),
        }
    }

    pub(super) fn no_code(&self, why: Option<Trouble>) {
        self.bridge(|b| {
            b.set_has_qr(false);
            b.set_qr_trouble(why.map(trouble).unwrap_or_default().into());
        });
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
            b.set_sync_percent(0);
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

    pub(super) fn history_told(&mut self, percent: Option<u32>) {
        if let Some(sync) = &mut self.begin.sync {
            sync.part(Instant::now(), percent);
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
        let mut sync = Sync::new(start);
        assert!(!sync.is_over(after(60)) && sync.is_over(after(90)));
        sync.part(after(70), Some(40));
        sync.part(after(80), None);
        sync.part(after(85), Some(12));
        assert_eq!(sync.percent, 40, "it does not go back");
        assert!(!sync.is_over(after(100)) && sync.is_over(after(105)));
        sync.part(after(100), Some(100));
        assert!(sync.is_over(after(100)));
    }
}
