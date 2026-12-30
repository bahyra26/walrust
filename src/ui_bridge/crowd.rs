//! Calls with several people: who is on the page, whom to call, links, and what of this PC is
//! shown to the others.
use super::*;
use crate::lang::t;
use crate::model::{Call, Caller, MOST_CALLERS, Presence, Target};
use crate::say;

/// The others at most: we are in the call too.
pub(super) const MOST: usize = MOST_CALLERS - 1;

/// What the page of a call remembers.
#[derive(Default)]
pub(super) struct Crowd {
    people: Vec<Caller>,
    speaking: Vec<String>,
    /// Who spoke last. The small window shows them.
    speaker: String,
    /// The last picture of those we look at.
    faces: HashMap<String, Image>,
    page: usize,
    /// How many tiles fit on the page, ours included.
    room: usize,
    large: String,
    /// It was made large because of what they show, and not by hand.
    by_itself: bool,
    /// The page can be seen, unless the window is away.
    watched: bool,
    /// Our screen is shown.
    pub(super) shares: bool,
    /// What there is to show, as listed.
    screens: Vec<Target>,
}

impl Crowd {
    /// Those on the page now, how many pages there are, and which this is.
    fn on_page(&self, ours: bool) -> (Vec<&Caller>, usize, usize) {
        let room = self.room.max(2) - usize::from(ours);
        let (large, others): (Vec<_>, Vec<_>) =
            self.people.iter().partition(|p| p.id == self.large);
        let each = room.saturating_sub(large.len()).max(1);
        let pages = others.len().div_ceil(each).max(1);
        let page = self.page.min(pages - 1);
        let shown = others.into_iter().skip(page * each).take(each);
        (large.into_iter().chain(shown).collect(), pages, page)
    }

    /// Who is to be seen in the small window.
    fn front(&self) -> Option<&Caller> {
        let there = || self.people.iter().filter(|p| p.presence == Presence::Here);
        let shows = there().find(|p| p.shares);
        let spoke = || there().find(|p| p.id == self.speaker);
        shows.or_else(spoke).or_else(|| there().next())
    }
}

fn caller_row(p: &Caller, speaks: bool) -> ui::CallerRow {
    ui::CallerRow {
        id: p.id.as_str().into(),
        chat: p.person.as_str().into(),
        initials: view::face(&p.name).into(),
        tint: view::tint(&p.person),
        name: p.name.as_str().into(),
        state: p.presence as i32,
        muted: p.muted,
        hand: p.hand,
        sees: p.sees,
        shares: p.shares,
        reaction: p.reaction.as_str().into(),
        volume: p.volume as i32,
        speaks,
    }
}

/// The head of a call as the window shows it.
pub(super) fn call_view(c: Call) -> ui::CallView {
    let there = c.people.iter().filter(|p| p.presence == Presence::Here);
    // Of a call without a group only its first person is known as a chat.
    let own_photo = !c.group || c.chat.ends_with("@g.us") || c.chat.starts_with("demo-");
    ui::CallView {
        initials: match c.group {
            true => view::GROUP.into(),
            false => view::face(&c.name).into(),
        },
        tint: view::tint(&c.chat),
        chat: if own_photo { c.chat.into() } else { "".into() },
        name: c.name.into(),
        what: "".into(),
        stage: c.stage as i32,
        can_answer: false,
        muted: c.muted,
        video: c.video,
        camera: c.camera,
        sees: c.sees,
        asks: c.asks,
        group: c.group,
        there: there.count() as i32,
        apart: c.apart,
        hand: c.hand,
        reaction: c.reaction.into(),
        shares: c.shares,
        can_share: (c.group && c.video || !c.group && cfg!(target_os = "linux"))
            && crate::screen::possible(),
        link: c.link.into(),
        lobby: c.lobby,
        approval: c.approval.map_or(-1, i32::from),
    }
}

impl State {
    /// The people of the call, or none once it is over.
    pub(super) fn crowd_changed(&mut self, call: Option<&Call>) {
        let Some(call) = call.filter(|c| c.group) else {
            // With one person there is no crowd, but the screen can be shown, as under Linux.
            let one = call.is_some();
            let shares = call.is_some_and(|c| c.shares);
            if !self.crowd.people.is_empty() || (self.crowd.shares && !shares) {
                let (room, watched) = (self.crowd.room, self.crowd.watched);
                self.crowd = Crowd {
                    room,
                    watched,
                    ..Crowd::default()
                };
            }
            self.crowd.shares = shares;
            self.bridge(|b| {
                b.set_callers_open(false);
                if !one {
                    b.set_screens_open(false);
                    b.set_screens(ModelRc::default());
                }
                b.set_callers(ModelRc::default());
                b.set_tiles(ModelRc::default());
                b.set_tile_faces(ModelRc::default());
                b.set_call_waiting(ModelRc::default());
            });
            return;
        };
        let crowd = &mut self.crowd;
        let showed = |id: &str| crowd.people.iter().any(|p| p.id == id && p.shares);
        let new = call.people.iter().find(|p| p.shares && !showed(&p.id));
        let new = new.map(|p| p.id.clone());
        crowd.shares = call.shares;
        crowd.people.clone_from(&call.people);
        // Whatever somebody shows is to be read, so it is made large.
        if let (Some(id), true) = (new, crowd.large.is_empty()) {
            (crowd.large, crowd.by_itself) = (id, true);
        }
        let large = crowd.people.iter().find(|p| p.id == crowd.large);
        if large.is_none_or(|p| crowd.by_itself && !p.shares) {
            (crowd.large, crowd.by_itself) = (String::new(), false);
        }
        let seen = |id: &String| crowd.people.iter().any(|p| p.id == *id && p.sees);
        crowd.faces.retain(|id, _| seen(id));
        let waiting = call.waiting.iter().map(|(id, name)| ui::PersonRow {
            id: id.as_str().into(),
            name: name.as_str().into(),
            ..Default::default()
        });
        let waiting = waiting.collect();
        self.bridge(|b| {
            replace(b.get_call_waiting(), waiting, |m| b.set_call_waiting(m));
        });
        self.show_tiles();
    }

    fn show_tiles(&mut self) {
        let crowd = &self.crowd;
        let (shown, pages, page) = crowd.on_page(self.seen);
        let row = |p: &Caller| caller_row(p, crowd.speaking.contains(&p.id));
        let tiles = shown.iter().map(|p| row(p)).collect();
        let faces = shown.iter().map(|p| crowd.faces.get(&p.id).cloned());
        let faces = faces.map(Option::unwrap_or_default).collect();
        let all = crowd.people.iter().map(row).collect();
        self.bridge(|b| {
            // The pictures first: a tile must not show those of whoever was there before.
            replace(b.get_tile_faces(), faces, |m| b.set_tile_faces(m));
            replace(b.get_tiles(), tiles, |m| b.set_tiles(m));
            replace(b.get_callers(), all, |m| b.set_callers(m));
            b.set_tile_large(!crowd.large.is_empty());
            b.set_tile_page(page as i32);
            b.set_tile_pages(pages as i32);
        });
        self.crowd.page = page;
        self.look_at_tiles();
    }

    /// Only pictures that somebody can see are made: each takes work and memory.
    pub(super) fn look_at_tiles(&mut self) {
        if self.crowd.people.is_empty() {
            return;
        }
        let mut who: Vec<String> = vec![];
        if self.crowd.watched && !self.is_away() && !self.guard.locked {
            let (shown, ..) = self.crowd.on_page(self.seen);
            let seen = shown.into_iter().filter(|p| p.sees || p.shares);
            who.extend(seen.map(|p| p.id.clone()));
        }
        let front = self.crowd.front().filter(|p| p.sees || p.shares);
        if let (true, Some(front)) = (self.mini.is_open(), front)
            && !who.contains(&front.id)
        {
            who.push(front.id.clone());
        }
        self.crowd.faces.retain(|id, _| who.contains(id));
        self.call_faces.crowd.look_at(&who);
    }

    /// New pictures of those we look at.
    pub(super) fn show_crowd_faces(&mut self) {
        let new = self.call_faces.crowd.take();
        if new.is_empty() {
            return;
        }
        let front = self.crowd.front().map(|p| p.id.clone());
        let (shown, ..) = self.crowd.on_page(self.seen);
        let shown: Vec<_> = shown.into_iter().map(|p| p.id.clone()).collect();
        for (who, picture) in new {
            let image = super::pictures::to_image(&picture);
            if front.as_ref() == Some(&who) {
                self.show_mini_face(&image);
            }
            if let Some(at) = shown.iter().position(|id| *id == who) {
                self.bridge(|b| {
                    let faces = b.get_tile_faces();
                    if at < faces.row_count() {
                        faces.set_row_data(at, image.clone());
                    }
                });
            }
            self.crowd.faces.insert(who, image);
        }
    }

    pub(super) fn speaking(&mut self, who: Vec<String>) {
        if self.crowd.people.is_empty() {
            return;
        }
        let new = who.iter().find(|id| !self.crowd.speaking.contains(id));
        let changed = new.is_some() && new != Some(&self.crowd.speaker);
        if let Some(new) = new {
            self.crowd.speaker.clone_from(new);
        }
        self.crowd.speaking = who;
        self.show_tiles();
        if changed && self.mini.is_open() {
            self.follow_mini();
        }
    }

    /// The name, letters and picture for the small window.
    pub(super) fn front_of_crowd(&self) -> Option<(ui::CallerRow, Image)> {
        let front = self.crowd.front()?;
        let face = self.crowd.faces.get(&front.id).cloned();
        Some((caller_row(front, false), face.unwrap_or_default()))
    }

    /// The page of the call came or went.
    pub(super) fn call_watched(&mut self, on: bool) {
        self.crowd.watched = on;
        self.look_at_tiles();
    }

    pub(super) fn fit_tiles(&mut self, count: i32) {
        let room = usize::try_from(count).unwrap_or(0);
        if self.crowd.room != room {
            self.crowd.room = room;
            self.show_tiles();
        }
    }

    pub(super) fn turn_tiles(&mut self, by: i32) {
        // The last page is known where they are laid out.
        self.crowd.page = self.crowd.page.saturating_add_signed(by as isize);
        self.show_tiles();
    }

    pub(super) fn enlarge(&mut self, id: &str) {
        (self.crowd.large, self.crowd.by_itself) = (id.into(), false);
        self.crowd.page = 0;
        self.show_tiles();
    }

    /// Asks whom of a group to call: it must not ring for everybody by mistake.
    pub(super) fn start_group_call(&mut self, chat: &str, video: bool) {
        self.start_picking(Purpose::CallGroup(chat.into(), video));
    }

    pub(super) fn call_more(&mut self) {
        let group = self.window.upgrade().map(|w| {
            let call = w.global::<Bridge>().get_call();
            call.chat.to_string()
        });
        // Those of the group the call belongs to, or else anybody.
        let group = group.filter(|chat| self.is_group_chat(chat));
        self.start_picking(Purpose::CallMore(group));
    }

    pub(super) fn is_group_chat(&self, id: &str) -> bool {
        let known = self.chats.iter().find(|c| c.id == id);
        known.map_or(id.ends_with("@g.us"), |c| c.is_group)
    }

    /// Whether somebody is in the call already, or it rings for them.
    pub(super) fn is_in_call(&self, id: &str) -> bool {
        let there = |p: &&Caller| p.presence != Presence::Away;
        let mut people = self.crowd.people.iter().filter(there);
        people.any(|p| p.person == id || p.id == id)
    }

    /// How many more fit into the call.
    pub(super) fn room_in_call(&self) -> usize {
        MOST.saturating_sub(self.crowd.people.len().max(1))
    }

    pub(super) fn show_screens(&mut self, found: Vec<crate::screen::Source>) {
        let open = self.window.upgrade();
        if !open.is_some_and(|w| w.global::<Bridge>().get_screens_open()) {
            // Closed meanwhile, and the pictures are not kept.
            return;
        }
        self.crowd.screens = found.iter().map(|s| s.target).collect();
        let rows = found.into_iter().map(|s| ui::SourceRow {
            name: match s.target {
                Target::Screen(_) => say!("Layar {number}", number = s.name).into(),
                Target::Window(_) => s.name.into(),
            },
            picture: s
                .picture
                .map_or_else(Image::default, |p| super::pictures::to_image(&p)),
        });
        let rows = rows.collect();
        self.bridge(|b| replace(b.get_screens(), rows, |m| b.set_screens(m)));
    }

    /// One of those listed, or none with -1.
    pub(super) fn share_screen(&mut self, index: i32) {
        let target = usize::try_from(index)
            .ok()
            .and_then(|i| self.crowd.screens.get(i).copied());
        self.crowd.screens.clear();
        self.bridge(|b| {
            b.set_screens_open(false);
            b.set_screens(ModelRc::default());
        });
        if index < 0 || target.is_some() {
            self.send(Command::ShareScreen(target));
        }
    }

    pub(super) fn make_call_link(&mut self, video: bool) {
        if self.may_call(video) {
            self.bridge(|b| b.set_link_sheet(2));
            self.send(Command::MakeCallLink { video });
        }
    }

    pub(super) fn call_link_made(&self, url: String) {
        self.bridge(|b| {
            // Whoever closed it meanwhile does not want it any more.
            if b.get_link_sheet() == 2 {
                b.set_call_link(url.into());
                b.set_link_sheet(3);
            }
        });
    }

    /// Whether the text is a link to a call, which is looked up then.
    pub(super) fn opened_call_link(&mut self, text: &str) -> bool {
        let Some((url, _)) = view::call_link(text) else {
            return false;
        };
        self.send(Command::LookAtCallLink(url));
        true
    }

    /// Nobody joins a call by a click on a link alone.
    pub(super) fn ask_to_join(&self, link: model::LinkedCall) {
        let made = say!("Link ini dibuat oleh {name}.", name = link.name);
        let end = match link.waits {
            true => t("Kamu masuk setelah diizinkan."),
            false => t("Orang yang ada di panggilan langsung melihat dan mendengarmu."),
        };
        self.bridge(|b| {
            b.set_start_open(false);
            b.set_linked_video(link.video);
            b.set_linked_words(format!("{made} {end}").into());
            b.set_linked_url(link.url.into());
        });
    }

    pub(super) fn join_link(&mut self, url: &str, camera: bool) {
        self.bridge(|b| {
            b.set_link_sheet(0);
            b.set_linked_url("".into());
        });
        if let Some((url, video)) = view::call_link(url)
            && self.may_call(video)
        {
            self.with_permission(more::Ask::Join(url, camera && video));
        }
    }

    /// Adds a link to what is being written, for the user to send.
    pub(super) fn link_into_chat(&mut self, link: &str) {
        self.bridge(|b| {
            b.set_link_sheet(0);
            b.set_callers_open(false);
            b.set_call_small(true);
        });
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let mut text = w.get_draft().to_string();
        if !text.is_empty() && !text.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        text.push_str(link);
        w.invoke_set_composer_at(text.as_str().into(), text.len() as i32);
        w.invoke_focus_composer();
        if !matches!(self.compose, Compose::Edit(_)) {
            self.save_draft(&text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crowd(count: usize, room: usize) -> Crowd {
        let one = |i: usize| Caller {
            id: format!("{i}@lid"),
            ..Caller::default()
        };
        Crowd {
            people: (0..count).map(one).collect(),
            room,
            ..Crowd::default()
        }
    }

    fn ids(shown: &[&Caller]) -> Vec<usize> {
        let id = |p: &&Caller| p.id.trim_end_matches("@lid").parse().unwrap();
        shown.iter().map(id).collect()
    }

    #[test]
    fn everybody_is_on_one_page() {
        for (count, room, ours) in [(1, 9, true), (8, 9, true), (31, 9, false), (31, 9, true)] {
            let mut crowd = crowd(count, room);
            let mut seen = vec![];
            let (_, pages, _) = crowd.on_page(ours);
            for page in 0..pages {
                crowd.page = page;
                let (shown, ..) = crowd.on_page(ours);
                assert!(shown.len() + usize::from(ours) <= room);
                seen.extend(ids(&shown));
            }
            assert_eq!(seen, (0..count).collect::<Vec<_>>());
        }
        // A page that is no more, because people left or the window grew.
        let mut few = crowd(3, 9);
        few.page = 5;
        assert_eq!(ids(&few.on_page(true).0), [0, 1, 2]);
        assert_eq!(crowd(0, 9).on_page(true), (vec![], 1, 0));
    }

    #[test]
    fn whoever_is_large_stays_while_pages_turn() {
        let mut crowd = crowd(10, 4);
        crowd.large = "5@lid".into();
        assert_eq!(ids(&crowd.on_page(false).0), [5, 0, 1, 2]);
        crowd.page = 1;
        assert_eq!(ids(&crowd.on_page(false).0), [5, 3, 4, 6]);
        assert_eq!(ids(&crowd.on_page(true).0), [5, 2, 3]);
    }

    #[test]
    fn the_small_window_shows_who_speaks_or_shows_something() {
        let mut crowd = crowd(4, 9);
        assert!(crowd.front().is_none(), "nobody is there yet");
        for p in &mut crowd.people[1..] {
            p.presence = Presence::Here;
        }
        assert_eq!(crowd.front().unwrap().id, "1@lid");
        crowd.speaker = "3@lid".into();
        assert_eq!(crowd.front().unwrap().id, "3@lid");
        crowd.people[2].shares = true;
        assert_eq!(crowd.front().unwrap().id, "2@lid");
    }
}
