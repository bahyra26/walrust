//! Stickers: kept decoded within limits, moving while they can be seen, and made.
use super::ui::PictureView;
use super::*;
use crate::lang::t;
use crate::model::{Cut, Frame, Kept, Moving, Recipe};
use slint::{Rgba8Pixel, Timer, TimerMode};
use std::time::{Duration, Instant};

/// The id of the one being made.
const TRIED: i32 = -1;
/// Of all decoded pictures together, in bytes.
const MOST: usize = 32 << 20;
/// How often the pictures change, on a computer that can keep up, and on one that cannot.
const BEAT: Duration = Duration::from_millis(40);
const SLOW_BEAT: Duration = Duration::from_millis(140);

struct Reel {
    size: (u32, u32),
    frames: Vec<Frame>,
    /// The one on screen, and its place in the list.
    drawn: Option<(usize, Image)>,
    bytes: usize,
    used: u64,
}

impl Reel {
    fn new(moving: Moving, used: u64) -> Self {
        let Moving {
            width,
            height,
            frames,
        } = moving;
        Self {
            size: (width, height),
            bytes: frames.iter().map(|f| f.packed.len()).sum(),
            frames,
            drawn: None,
            used,
        }
    }

    fn at(&mut self, now: Duration) -> Image {
        let length = self.frames.last().map_or(0, |f| f.until).max(1);
        let now = (now.as_millis() % u128::from(length)) as u32;
        let at = self.frames.iter().position(|f| f.until > now).unwrap_or(0);
        if let Some((_, image)) = self.drawn.as_ref().filter(|d| d.0 == at) {
            return image.clone();
        }
        let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(self.size.0, self.size.1);
        let frame = self.frames.get(at);
        if !frame.is_some_and(|f| f.unpack(pixels.make_mut_bytes())) {
            return Image::default();
        }
        let image = Image::from_rgba8_premultiplied(pixels);
        self.drawn = Some((at, image.clone()));
        image
    }

    /// Only its first picture stays.
    fn freeze(&mut self) {
        self.bytes /= self.frames.len().max(1);
        self.frames.truncate(1);
        self.drawn = None;
    }
}

/// Separate from [`State`] for the same reason as [`Pictures`]. The key is the message and
/// the size.
pub(super) struct Stickers {
    pub(super) commands: UnboundedSender<Command>,
    pub(super) window: slint::Weak<AppWindow>,
    shown: HashMap<(i32, u32), Reel>,
    waiting: HashSet<(i32, u32)>,
    pub(super) failed: HashSet<i32>,
    clock: u64,
    /// The clock at the last beat: what was asked for since is on screen.
    last_beat: u64,
    began: Instant,
    timer: Timer,
    /// How often it beats now, and when it last did.
    pace: Duration,
    beaten: Instant,
    /// Something that moves was asked for since the last beat.
    alive: bool,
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
            shown: HashMap::new(),
            waiting: HashSet::new(),
            failed: HashSet::new(),
            clock: 0,
            last_beat: 0,
            began: Instant::now(),
            timer: Timer::default(),
            pace: BEAT,
            beaten: Instant::now(),
            alive: false,
            resting: false,
        }
    }

    pub(super) fn get(this: &Rc<RefCell<Self>>, id: i32, side: i32) -> PictureView {
        let mut s = this.borrow_mut();
        let scale = s.window.upgrade().map_or(1., |w| w.window().scale_factor());
        let side = match id {
            TRIED => 0,
            _ => (side as f32 * scale) as u32,
        };
        let key = (id, side);
        s.clock += 1;
        let clock = s.clock;
        let resting = s.resting;
        let now = s.began.elapsed();
        if let Some(reel) = s.shown.get_mut(&key) {
            reel.used = clock;
            let moves = reel.frames.len() > 1;
            let image = reel.at(if resting { Duration::ZERO } else { now });
            if moves && !resting {
                s.alive = true;
                if !s.timer.running() {
                    let stickers = this.clone();
                    let beat = move || Self::beat(&stickers);
                    s.beaten = Instant::now();
                    s.timer.start(TimerMode::Repeated, s.pace, beat);
                }
            }
            return PictureView {
                rough: false,
                state: 1,
                image,
                moves,
            };
        }
        let failed = s.failed.contains(&id);
        if !failed && id != TRIED && s.waiting.insert(key) {
            let _ = s.commands.send(Command::LoadPicture {
                row: id.into(),
                side,
                full: false,
            });
        }
        PictureView {
            rough: false,
            state: if failed { 2 } else { 0 },
            image: Image::default(),
            moves: false,
        }
    }

    /// Goes on only while the window keeps asking, so nothing runs for stickers that are
    /// scrolled away or in a hidden window.
    fn beat(this: &Rc<RefCell<Self>>) {
        let mut s = this.borrow_mut();
        s.last_beat = s.clock;
        if !std::mem::take(&mut s.alive) || s.resting {
            s.timer.stop();
        }
        let pace = next_pace(s.pace, s.beaten.elapsed());
        s.beaten = Instant::now();
        if pace != s.pace {
            s.pace = pace;
            s.timer.set_interval(pace);
        }
        let window = s.window.clone();
        drop(s);
        if let Some(w) = window.upgrade() {
            let b = w.global::<Bridge>();
            b.set_sticker_beat(b.get_sticker_beat().wrapping_add(1));
        }
    }

    pub(super) fn add(&mut self, id: i32, side: u32, moving: Moving) {
        let key = (id, side);
        self.waiting.remove(&key);
        self.failed.remove(&id);
        self.clock += 1;
        self.shown.insert(key, Reel::new(moving, self.clock));
        while self.shown.values().map(|r| r.bytes).sum::<usize>() > MOST {
            let others = self.shown.iter().filter(|(k, _)| **k != key);
            let oldest = others
                .min_by_key(|(_, r)| r.used)
                .map(|(k, r)| (*k, r.used));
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
        self.waiting.retain(|k| k.0 != id);
        self.failed.insert(id);
    }

    pub(super) fn forget_tried(&mut self) {
        self.shown.remove(&(TRIED, 0));
    }

    pub(super) fn clear(&mut self) {
        self.shown.clear();
        self.waiting.clear();
        self.failed.clear();
    }
}

/// Beats that come late mean that drawing takes all the time there is: then there are fewer,
/// so that the window still answers.
fn next_pace(pace: Duration, took: Duration) -> Duration {
    let next = if took > pace * 3 / 2 {
        pace * 5 / 4
    } else if took < pace * 6 / 5 {
        pace * 19 / 20
    } else {
        pace
    };
    next.clamp(BEAT, SLOW_BEAT)
}

/// Side by side in the panel.
const ACROSS: usize = 4;

/// Marks a title for the translators; it is translated when shown.
const fn shelf(title: &'static str) -> &'static str {
    title
}

/// Saved, sent and received stickers, each the latest first.
#[derive(Default)]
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
        let rows = saved.iter().map(|k| self.sticker_row(k)).collect();
        self.bridge(|b| replace(b.get_stickers(), rows, |m| b.set_stickers(m)));
        self.shelf = Shelf {
            saved,
            used,
            received,
        };
        self.show_shelf();
        self.show_messages();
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
        let frame = |i| Frame {
            packed: vec![0; bytes],
            until: (i + 1) * 100,
        };
        Moving {
            width: 1,
            height: bytes as u32 / 4,
            frames: (0..count).map(frame).collect(),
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
        let mut kept: Vec<_> = s.shown.keys().map(|k| k.0).collect();
        kept.sort();
        assert_eq!(kept, [2, 3]);
        // Those on screen do not: the new one stands still instead.
        s.last_beat = 0;
        s.add(9, 80, moving(3, 4 << 20));
        assert_eq!(s.shown.len(), 3);
        assert_eq!(s.shown[&(9, 80)].frames.len(), 1);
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
        let frame = |i: u8| Frame::new(&[i, i, i, 255], (u32::from(i) + 1) * 100);
        let moving = Moving {
            width: 1,
            height: 1,
            frames: (0..3).map(frame).collect(),
        };
        let mut reel = Reel::new(moving, 0);
        let mut shown = |ms| {
            let image = reel.at(Duration::from_millis(ms)).to_rgba8_premultiplied();
            image.unwrap().as_slice()[0].r
        };
        assert_eq!([0, 150, 160, 299, 300].map(&mut shown), [0, 1, 1, 2, 0]);
    }

    #[test]
    fn a_slow_computer_draws_less_often() {
        let ms = Duration::from_millis;
        let mut pace = BEAT;
        for _ in 0..20 {
            pace = next_pace(pace, ms(400));
        }
        assert_eq!(pace, SLOW_BEAT);
        for _ in 0..60 {
            pace = next_pace(pace, pace);
        }
        assert_eq!(pace, BEAT);
    }
}
