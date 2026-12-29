//! Stickers: kept decoded within limits, moving while they can be seen, and made.
use super::ui::PictureView;
use super::*;
use crate::lang::t;
use crate::model::{Cut, Frame, Kept, Moving, Recipe};
use crate::voice::Clock;
use slint::{Rgba8Pixel, Timer, TimerMode};
use std::time::{Duration, Instant};

/// The id of the one being made.
const TRIED: i32 = -1;
/// Of all decoded pictures together, in bytes.
const MOST: usize = 32 << 20;
/// The least time between two drawings, on a computer that can keep up, and on one that
/// cannot.
const PACE: Duration = Duration::from_millis(25);
const SLOW_PACE: Duration = Duration::from_millis(140);
/// How many stickers are read in full at once. The first picture of each comes before.
const READ_AT_ONCE: usize = 2;
/// A sticker follows its sound again once it is off by more than this.
const OFF: Duration = Duration::from_millis(70);

struct Reel {
    size: (u32, u32),
    frames: Vec<Frame>,
    /// Only the first picture is here, and the others are still to be asked for.
    more: bool,
    /// The one on screen, and its place in the list.
    drawn: Option<(usize, Image)>,
    bytes: usize,
    used: u64,
    /// When it began, on the clock that all share.
    start: Duration,
}

impl Reel {
    fn new(moving: Moving, used: u64) -> Self {
        Self {
            size: (moving.width, moving.height),
            bytes: moving.frames.iter().map(|f| f.packed.len()).sum(),
            frames: moving.frames,
            more: moving.more,
            drawn: None,
            used,
            start: Duration::ZERO,
        }
    }

    /// The picture for this moment, and how long it stays.
    fn at(&mut self, now: Duration) -> (Image, Duration) {
        let length = self.frames.last().map_or(0, |f| f.until).max(1);
        let now = now.saturating_sub(self.start);
        let now = (now.as_millis() % u128::from(length)) as u32;
        let at = self.frames.iter().position(|f| f.until > now).unwrap_or(0);
        let frame = self.frames.get(at);
        let stays = frame.map_or(0, |f| f.until.saturating_sub(now));
        let stays = Duration::from_millis(stays.into());
        if let Some((_, image)) = self.drawn.as_ref().filter(|d| d.0 == at) {
            return (image.clone(), stays);
        }
        let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(self.size.0, self.size.1);
        if !frame.is_some_and(|f| f.unpack(pixels.make_mut_bytes())) {
            return (Image::default(), stays);
        }
        let image = Image::from_rgba8_premultiplied(pixels);
        self.drawn = Some((at, image.clone()));
        (image, stays)
    }

    /// Only its first picture stays.
    fn freeze(&mut self) {
        self.bytes /= self.frames.len().max(1);
        self.frames.truncate(1);
        self.more = false;
        self.drawn = None;
    }
}

/// What a sticker is kept under: the same one has a different id in every message.
type Name = Rc<str>;

/// Separate from [`State`] for the same reason as [`Pictures`]. The key is the sticker and
/// its size.
pub(super) struct Stickers {
    pub(super) commands: UnboundedSender<Command>,
    pub(super) window: slint::Weak<AppWindow>,
    /// The hash of the sticker in each message.
    names: HashMap<i32, Name>,
    shown: HashMap<(Name, u32), Reel>,
    /// Asked for, for this message.
    waiting: HashMap<(Name, u32), i32>,
    reading: HashMap<(Name, u32), i32>,
    pub(super) failed: HashSet<i32>,
    clock: u64,
    /// The clock at the last beat: what was asked for since is on screen.
    last_beat: u64,
    began: Instant,
    timer: Timer,
    /// The least time between two beats, and when the next one was due.
    pace: Duration,
    due: Instant,
    /// When the next picture of anything on screen follows.
    next: Option<Duration>,
    /// The one that is heard, and how far its sound is.
    heard: Option<(i32, Clock)>,
    /// Nothing moves while the window is not in use.
    pub(super) resting: bool,
}

impl Stickers {
    /// Lets go of all but those that are on screen.
    pub(super) fn rest(&mut self) {
        let beat = self.last_beat;
        self.shown.retain(|_, reel| reel.used > beat);
    }

    pub(super) fn new(commands: UnboundedSender<Command>, window: slint::Weak<AppWindow>) -> Self {
        Self {
            commands,
            window,
            names: HashMap::new(),
            shown: HashMap::new(),
            waiting: HashMap::new(),
            reading: HashMap::new(),
            failed: HashSet::new(),
            clock: 0,
            last_beat: 0,
            began: Instant::now(),
            timer: Timer::default(),
            pace: PACE,
            due: Instant::now(),
            next: None,
            heard: None,
            resting: false,
        }
    }

    /// Which sticker a message holds, so that one that is here already is not read again.
    pub(super) fn name(&mut self, id: i32, hash: &str) {
        if !hash.is_empty() && self.names.get(&id).is_none_or(|n| **n != *hash) {
            self.names.insert(id, hash.into());
        }
    }

    fn name_of(&self, id: i32) -> Name {
        let known = self.names.get(&id).cloned();
        known.unwrap_or_else(|| id.to_string().into())
    }

    pub(super) fn get(this: &Rc<RefCell<Self>>, id: i32, side: i32) -> PictureView {
        let mut s = this.borrow_mut();
        let scale = s.window.upgrade().map_or(1., |w| w.window().scale_factor());
        let side = match id {
            TRIED => 0,
            _ => (side as f32 * scale) as u32,
        };
        let found = s.look(id, side);
        if found.moves && !s.resting {
            let wait = s.next.unwrap_or_default().max(s.pace);
            // Another one on screen may be due sooner.
            if !s.timer.running() || Instant::now() + wait < s.due {
                Self::wait(this, &mut s, wait);
            }
        }
        found
    }

    fn look(&mut self, id: i32, side: u32) -> PictureView {
        let key = (self.name_of(id), side);
        self.clock += 1;
        let (clock, resting, now) = (self.clock, self.resting, self.began.elapsed());
        let ask = |s: &Self, full| {
            let row = id.into();
            let _ = s.commands.send(Command::LoadPicture { row, side, full });
        };
        let failed = self.failed.contains(&id);
        if !self.shown.contains_key(&key) {
            if !failed && id != TRIED && !self.waiting.contains_key(&key) {
                self.waiting.insert(key.clone(), id);
                ask(self, false);
            }
            // Better than nothing until then: the same one in another size.
            let other = self.shown.iter_mut().find(|(k, _)| k.0 == key.0);
            let image = other.map(|(_, reel)| reel.at(Duration::ZERO).0);
            return PictureView {
                rough: false,
                state: if image.is_some() {
                    1
                } else {
                    i32::from(failed) * 2
                },
                image: image.unwrap_or_default(),
                moves: false,
            };
        }
        let more = self.shown.get(&key).is_some_and(|r| r.more);
        if more && !resting && self.reading.len() < READ_AT_ONCE && !self.reading.contains_key(&key)
        {
            self.reading.insert(key.clone(), id);
            ask(self, true);
        }
        let sound = self.heard.as_ref().filter(|(of, _)| *of == id);
        let sound = sound.map(|(_, clock)| clock.position());
        let Some(reel) = self.shown.get_mut(&key) else {
            return PictureView::default();
        };
        reel.used = clock;
        let moves = reel.frames.len() > 1;
        if let Some(sound) = sound {
            let start = now.saturating_sub(sound);
            // Windows tells the position in small steps: not every one is worth a jump.
            if sound.is_zero() || start.abs_diff(reel.start) > OFF {
                reel.start = start;
            }
        }
        let (image, stays) = reel.at(if resting { reel.start } else { now });
        if moves && !resting {
            self.next = Some(self.next.map_or(stays, |n| n.min(stays)));
        }
        PictureView {
            rough: false,
            state: 1,
            image,
            moves,
        }
    }

    fn wait(this: &Rc<RefCell<Self>>, s: &mut Self, wait: Duration) {
        let stickers = this.clone();
        s.due = Instant::now() + wait;
        s.timer.start(TimerMode::SingleShot, wait, move || {
            Self::beat(&stickers);
        });
    }

    /// Goes on only while the window keeps asking, so nothing runs for stickers that are
    /// scrolled away or in a hidden window.
    fn beat(this: &Rc<RefCell<Self>>) {
        let mut s = this.borrow_mut();
        s.last_beat = s.clock;
        s.pace = next_pace(s.pace, s.due.elapsed());
        s.next = None;
        let window = s.window.clone();
        drop(s);
        // What can be seen asks for its picture again, and that starts the next wait.
        if let Some(w) = window.upgrade() {
            let b = w.global::<Bridge>();
            b.set_sticker_beat(b.get_sticker_beat().wrapping_add(1));
        }
    }

    /// The sound of this message starts, or is over: its sticker moves along with it.
    pub(super) fn hear(&mut self, heard: Option<(i32, Clock)>) {
        self.heard = heard;
    }

    pub(super) fn add(&mut self, id: i32, side: u32, moving: Moving) {
        let key = (self.name_of(id), side);
        self.waiting.remove(&key);
        self.failed.remove(&id);
        if !moving.more {
            self.reading.remove(&key);
        }
        self.clock += 1;
        let mut reel = Reel::new(moving, self.clock);
        // From its first picture, which is what was on screen until now.
        reel.start = self.began.elapsed();
        self.shown.insert(key.clone(), reel);
        while self.shown.values().map(|r| r.bytes).sum::<usize>() > MOST {
            let others = self.shown.iter().filter(|(k, _)| **k != key);
            let oldest = others
                .min_by_key(|(_, r)| r.used)
                .map(|(k, r)| (k.clone(), r.used));
            match oldest {
                Some((oldest, used)) if used <= self.last_beat => {
                    self.shown.remove(&oldest);
                }
                // All the others can be seen: taking one away would only load it again.
                _ => {
                    if let Some(reel) = self.shown.get_mut(&key) {
                        reel.freeze();
                    }
                    break;
                }
            }
        }
    }

    pub(super) fn fail(&mut self, id: i32) {
        self.waiting.retain(|_, of| *of != id);
        // Its first picture stays.
        for (key, _) in self.reading.extract_if(|_, of| *of == id) {
            if let Some(reel) = self.shown.get_mut(&key) {
                reel.more = false;
            }
        }
        self.failed.insert(id);
    }

    pub(super) fn forget_tried(&mut self) {
        self.shown.remove(&(self.name_of(TRIED), 0));
    }

    pub(super) fn clear(&mut self) {
        self.names.clear();
        self.shown.clear();
        self.waiting.clear();
        self.reading.clear();
        self.failed.clear();
    }
}

/// Beats that come late mean that drawing takes all the time there is: then there are fewer,
/// so that the window still answers.
fn next_pace(pace: Duration, late: Duration) -> Duration {
    let next = if late > pace / 2 {
        pace * 5 / 4
    } else {
        pace * 19 / 20
    };
    next.clamp(PACE, SLOW_PACE)
}

/// Side by side in the panel.
const ACROSS: usize = 4;

/// Marks a title for the translators; it is translated when shown.
const fn shelf(title: &'static str) -> &'static str {
    title
}

/// Saved, sent and received stickers, each the latest first.
#[derive(Default, PartialEq)]
pub(super) struct Shelf {
    saved: Vec<Kept>,
    used: Vec<Kept>,
    received: Vec<Kept>,
}

impl Shelf {
    pub(super) fn has(&self, row: i64) -> bool {
        let mut all = self.saved.iter().chain(&self.used).chain(&self.received);
        all.any(|k| k.row == row)
    }

    /// What one part of the panel lists, under its titles: 0 everything, 1 the favourites,
    /// 2 sent last, 3 those that move, 4 those with a sound, and from 5 on a feeling.
    fn part(&self, part: i32) -> Vec<(&'static str, Vec<&Kept>)> {
        let mut seen = HashSet::new();
        let mut once = |list: &'_ [Kept]| -> Vec<usize> {
            let new = |(i, k): (usize, &Kept)| seen.insert(k.hash.clone()).then_some(i);
            list.iter().enumerate().filter_map(new).collect()
        };
        let lists = [
            (shelf("Favorit"), &self.saved),
            (shelf("Terakhir dikirim"), &self.used),
            (shelf("Dari chat"), &self.received),
        ];
        let wanted = |k: &&Kept| match part {
            3 => k.moves,
            4 => k.sounds,
            0..=2 => true,
            mood => crate::sticker::has_mood(&k.feel, mood as usize - 5),
        };
        let mut found = vec![];
        for (i, (title, list)) in lists.into_iter().enumerate() {
            let one = usize::try_from(part).unwrap_or(0);
            if matches!(one, 1 | 2) && one != i + 1 {
                continue;
            }
            let kept = once(list).into_iter().map(|i| &list[i]);
            let kept: Vec<_> = kept.filter(wanted).collect();
            if !kept.is_empty() {
                found.push((title, kept));
            }
        }
        found
    }
}

/// The tile that opens the maker.
const CREATE: i32 = -2;

impl State {
    pub(super) fn show_stickers(&mut self, saved: Vec<Kept>, used: Vec<Kept>, received: Vec<Kept>) {
        self.marks.kept = saved.iter().map(|k| k.hash.clone()).collect();
        let mut stickers = self.stickers.borrow_mut();
        for k in saved.iter().chain(&used).chain(&received) {
            stickers.name(k.row as i32, &k.hash);
        }
        drop(stickers);
        let rows = saved.iter().map(|k| self.sticker_row(k)).collect();
        self.bridge(|b| replace(b.get_stickers(), rows, |m| b.set_stickers(m)));
        let shelf = Shelf {
            saved,
            used,
            received,
        };
        // Building the panel again would only make it blink.
        if shelf == self.shelf {
            return;
        }
        self.shelf = shelf;
        self.show_shelf();
        self.show_messages();
        self.show_pack();
    }

    /// Whose sticker the user looks at.
    pub(super) fn look_for_pack(&mut self, row: i64) {
        self.pack = Default::default();
        self.show_pack();
        self.bridge(|b| {
            b.set_pack_of(row as i32);
            b.set_pack_state(0);
        });
        self.send(Command::LoadPack { row });
    }

    pub(super) fn pack_found(&mut self, row: i64, pack: Option<model::Pack>) {
        let mut wanted = false;
        self.bridge(|b| {
            wanted = b.get_pack_of() == row as i32;
            if wanted {
                b.set_pack_state(if pack.is_some() { 1 } else { 2 });
            }
        });
        if wanted {
            self.pack = pack.unwrap_or_default();
            self.show_pack();
        }
    }

    fn show_pack(&self) {
        let rows: Vec<_> = (self.pack.stickers.iter())
            .map(|k| self.sticker_row(k))
            .collect();
        self.bridge(|b| {
            b.set_pack_name(self.pack.name.as_str().into());
            b.set_pack_maker(self.pack.maker.as_str().into());
            replace(b.get_pack(), rows, |m| b.set_pack(m));
        });
    }

    fn sticker_row(&self, k: &Kept) -> ui::StickerRow {
        ui::StickerRow {
            id: k.row as i32,
            saved: self.marks.kept.contains(&k.hash),
            sounds: k.sounds,
        }
    }

    /// Line by line, so that only those in view are loaded.
    pub(super) fn show_shelf(&self) {
        // Words lead to emoji, and those to the stickers that stand for them.
        let looked_for = (!self.sticker_query.is_empty()).then(|| {
            let found = crate::emoji::rows(&self.sticker_query, 0, &[]);
            found.concat().concat()
        });
        let row = |k: &Kept| self.sticker_row(k);
        let line = |items: Vec<ui::StickerRow>| ui::StickerLine {
            title: "".into(),
            items: ModelRc::new(VecModel::from(items)),
        };
        self.bridge(|b| {
            let mut lines = vec![];
            let part = b.get_sticker_part();
            if let Some(emoji) = looked_for {
                let all = self.shelf.part(0).into_iter().flat_map(|p| p.1);
                let fits = |k: &&Kept| {
                    let mut signs = k.feel.chars().filter(|c| *c > '\u{2000}');
                    signs.any(|c| !matches!(c, '\u{fe0f}' | '\u{200d}') && emoji.contains(c))
                };
                let found: Vec<_> = all.filter(fits).map(row).collect();
                lines.extend(found.chunks(ACROSS).map(|c| line(c.to_vec())));
                return replace(b.get_sticker_lines(), lines, |m| b.set_sticker_lines(m));
            }
            let mut create = matches!(part, 0 | 1);
            for (title, list) in self.shelf.part(part) {
                lines.push(ui::StickerLine {
                    title: t(title).into(),
                    items: Default::default(),
                });
                let tile = std::mem::take(&mut create).then(|| ui::StickerRow {
                    id: CREATE,
                    ..Default::default()
                });
                let items = tile.into_iter().chain(list.into_iter().map(row));
                let items: Vec<_> = items.collect();
                lines.extend(items.chunks(ACROSS).map(|c| line(c.to_vec())));
            }
            b.set_sticker_count(self.shelf.part(0).len() as i32);
            replace(b.get_sticker_lines(), lines, |m| b.set_sticker_lines(m));
        });
    }

    pub(super) fn send_sticker(&mut self, row: i32) {
        let quoted = match &self.compose {
            Compose::Reply(q) => Some(q.clone()),
            _ => None,
        };
        self.send(Command::SendSticker {
            chat: self.current.clone(),
            row: row.into(),
            quoted,
        });
        self.scroll_to_end = true;
        self.bridge(|b| b.set_emoji_open(false));
        if !matches!(self.compose, Compose::New) {
            self.leave_mode();
        }
        self.focus_back();
    }

    /// The sound of a sticker: again to stop it.
    pub(super) fn play_sticker(&mut self, row: i64) {
        if self.player.as_ref().is_some_and(|(id, _)| *id == row) {
            self.player = None;
            self.show_playing();
        } else {
            self.send(Command::PlaySticker { row });
        }
    }

    pub(super) fn open_maker(&mut self) {
        self.maker = Some(Maker::default());
        self.bridge(|b| {
            b.set_emoji_open(false);
            b.set_making_sticker(true);
        });
        self.show_maker(0);
        self.pick_for_maker(false);
    }

    pub(super) fn close_maker(&mut self) {
        self.maker = None;
        self.stickers.borrow_mut().forget_tried();
        self.bridge(|b| b.set_making_sticker(false));
        self.focus_back();
    }

    pub(super) fn pick_for_maker(&self, sound: bool) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let films = ["mp4", "mov", "webm", "mkv"];
        let (name, kinds) = match sound {
            true => (
                t("Suara"),
                &["mp3", "m4a", "ogg", "opus", "wav", "aac", "flac", "wma"][..],
            ),
            false => (
                t("Foto, GIF, atau video"),
                &["jpg", "jpeg", "png", "webp", "gif"][..],
            ),
        };
        let kinds: Vec<_> = kinds.iter().chain(&films).copied().collect();
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .add_filter(name, &kinds);
        let queue = self.queue.clone();
        let picking = slint::spawn_local(async move {
            if let Some(file) = dialog.pick_file().await {
                queue.send(UiUpdate::ForSticker(file.path().to_owned(), sound));
            }
        });
        if picking.is_err() {
            self.error("Pilihan file tidak bisa dibuka.");
        }
    }

    pub(super) fn picked_for_maker(&mut self, file: PathBuf, sound: bool) {
        let Some(maker) = &mut self.maker else {
            return;
        };
        match sound {
            true => maker.sound = Some(file),
            false => maker.from = Some(file),
        }
        match sound {
            true => self.show_maker(-1),
            false => self.try_sticker(),
        }
    }

    pub(super) fn cut_maker(&mut self, cut: i32) {
        if let Some(maker) = &mut self.maker {
            maker.cut = match cut {
                1 => Cut::Square,
                2 => Cut::Circle,
                _ => Cut::Whole,
            };
            self.try_sticker();
        }
    }

    fn try_sticker(&mut self) {
        let Some(recipe) = self.maker.as_ref().and_then(Maker::recipe) else {
            return self.show_maker(0);
        };
        if let Some(maker) = &mut self.maker {
            maker.trying += 1;
        }
        self.show_maker(1);
        self.send(Command::TrySticker(recipe));
    }

    pub(super) fn sticker_tried(&mut self, moving: Option<Moving>) {
        let Some(maker) = &mut self.maker else {
            return;
        };
        maker.trying = maker.trying.saturating_sub(1);
        // Something else was chosen since.
        if maker.trying > 0 {
            return;
        }
        let state = if moving.is_some() { 2 } else { 3 };
        self.stickers.borrow_mut().forget_tried();
        if let Some(moving) = moving {
            self.stickers.borrow_mut().add(TRIED, 0, moving);
        }
        self.pictures_changed();
        self.show_maker(state);
    }

    pub(super) fn finish_maker(&mut self, send: bool) {
        let Some(recipe) = self.maker.as_ref().and_then(Maker::recipe) else {
            return;
        };
        self.show_maker(1);
        let chat = (send && !self.current.is_empty()).then(|| self.current.clone());
        self.scroll_to_end |= chat.is_some();
        self.send(Command::MakeSticker { recipe, chat });
    }

    pub(super) fn sticker_made(&mut self, worked: bool) {
        if worked {
            self.close_maker();
        } else if self.maker.is_some() {
            self.show_maker(2);
        }
    }

    /// `state` as in the window, or -1 to leave it.
    pub(super) fn show_maker(&self, state: i32) {
        let Some(maker) = &self.maker else { return };
        let name = |file: &Option<PathBuf>| file.as_deref().map(media::file_name);
        self.bridge(|b| {
            if state >= 0 {
                b.set_maker_state(state);
            }
            b.set_maker_cut(maker.cut as i32);
            b.set_maker_file(name(&maker.from).unwrap_or_default().into());
            b.set_maker_sound(name(&maker.sound).unwrap_or_default().into());
        });
    }
}

/// A sticker being made.
#[derive(Default)]
pub(super) struct Maker {
    from: Option<PathBuf>,
    cut: Cut,
    pub(super) sound: Option<PathBuf>,
    /// Previews that are not there yet.
    trying: u32,
}

impl Maker {
    fn recipe(&self) -> Option<Recipe> {
        Some(Recipe {
            from: self.from.clone()?,
            cut: self.cut,
            sound: self.sound.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moving(count: u32, bytes: usize) -> Moving {
        let frame = |i| {
            let mut frame = Frame::new(&[0; 4], 1, (i + 1) * 100);
            frame.packed = vec![0; bytes];
            frame
        };
        Moving {
            width: 1,
            height: bytes as u32 / 4,
            frames: (0..count).map(frame).collect(),
            more: false,
        }
    }

    #[test]
    fn stickers_stay_within_the_limit() {
        let (commands, _keep) = unbounded_channel();
        let mut s = Stickers::new(commands, slint::Weak::default());
        // Two that nobody looks at any more give way.
        for id in 0..4 {
            s.add(id, 80, moving(3, 4 << 20));
            s.last_beat = s.clock;
        }
        let mut kept: Vec<_> = s.shown.keys().map(|k| k.0.to_string()).collect();
        kept.sort();
        assert_eq!(kept, ["2", "3"]);
        // Those on screen do not: the new one stands still instead.
        s.last_beat = 0;
        s.add(9, 80, moving(3, 4 << 20));
        assert_eq!(s.shown.len(), 3);
        assert_eq!(s.shown[&("9".into(), 80)].frames.len(), 1);
        let all: usize = s.shown.values().map(|r| r.bytes).sum();
        assert!(all <= MOST, "{all}");
    }

    #[test]
    fn every_part_of_the_panel_shows_a_sticker_once() {
        let kept = |row, hash: &str, moves, sounds| Kept {
            row,
            hash: hash.into(),
            moves,
            sounds,
            feel: if hash == "c" { "😂" } else { "-" }.into(),
        };
        let shelf = Shelf {
            saved: vec![kept(1, "a", false, false)],
            used: vec![kept(2, "a", false, false), kept(3, "b", true, false)],
            received: vec![kept(4, "b", true, false), kept(5, "c", true, true)],
        };
        let rows = |part| -> Vec<(&str, Vec<i64>)> {
            let found = shelf.part(part).into_iter();
            let rows = |l: Vec<&Kept>| l.iter().map(|k| k.row).collect();
            found.map(|(title, list)| (title, rows(list))).collect()
        };
        let (own, sent, chat) = ("Favorit", "Terakhir dikirim", "Dari chat");
        assert_eq!(rows(0), [(own, vec![1]), (sent, vec![3]), (chat, vec![5])]);
        assert_eq!(rows(1), [(own, vec![1])]);
        assert_eq!(rows(2), [(sent, vec![2, 3])]);
        assert_eq!(rows(3), [(sent, vec![3]), (chat, vec![5])]);
        assert_eq!(rows(4), [(chat, vec![5])]);
        // What makes one laugh, and nothing to cry about.
        assert_eq!(rows(7), [(chat, vec![5])]);
        assert!(rows(8).is_empty());
        assert!(shelf.has(5) && !shelf.has(6));
    }

    #[test]
    fn pictures_follow_the_clock_and_start_again() {
        let frame = |i: u8| Frame::new(&[i, i, i, 255], 1, (u32::from(i) + 1) * 100);
        let moving = Moving {
            width: 1,
            height: 1,
            frames: (0..3).map(frame).collect(),
            more: false,
        };
        let mut reel = Reel::new(moving, 0);
        let mut shown = |ms| {
            let (image, stays) = reel.at(Duration::from_millis(ms));
            let image = image.to_rgba8_premultiplied().unwrap();
            (image.as_slice()[0].r, stays.as_millis())
        };
        let at = [0, 150, 160, 299, 300].map(&mut shown);
        assert_eq!(at, [(0, 100), (1, 50), (1, 40), (2, 1), (0, 100)]);
    }

    #[test]
    fn a_slow_computer_draws_less_often() {
        let ms = Duration::from_millis;
        let mut pace = PACE;
        for _ in 0..20 {
            pace = next_pace(pace, ms(400));
        }
        assert_eq!(pace, SLOW_PACE);
        for _ in 0..60 {
            pace = next_pace(pace, ms(3));
        }
        assert_eq!(pace, PACE);
    }

    #[test]
    fn the_same_sticker_is_read_once_and_in_full_only_when_seen() {
        let (commands, mut asked) = unbounded_channel();
        let mut s = Stickers::new(commands, slint::Weak::default());
        let mut next = || match asked.try_recv() {
            Ok(Command::LoadPicture { row, full, .. }) => Some((row, full)),
            _ => None,
        };
        for id in [1, 2] {
            s.name(id, "a");
            assert_eq!(s.look(id, 80).state, 0);
        }
        assert_eq!((next(), next()), (Some((1, false)), None));
        let first = Moving {
            more: true,
            ..moving(1, 4)
        };
        s.add(1, 80, first);
        assert_eq!(next(), None, "nobody has looked yet");
        assert!(s.look(2, 80).state == 1 && !s.look(1, 80).moves);
        assert_eq!((next(), next()), (Some((2, true)), None));
        // In another size there is something to show at once.
        assert_eq!((s.look(2, 150).state, next()), (1, Some((2, false))));
        s.add(2, 80, moving(3, 4));
        assert!(s.look(1, 80).moves && next().is_none());
        // One that cannot be read in full keeps its first picture.
        s.add(
            2,
            150,
            Moving {
                more: true,
                ..moving(1, 4)
            },
        );
        s.look(2, 150);
        assert_eq!(next(), Some((2, true)));
        s.fail(2);
        assert!(s.look(2, 150).state == 1 && next().is_none());
    }
}
