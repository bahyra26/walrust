//! What the user does in the window.
use super::updates::replace;
use super::*;

impl State {
    /// Changes something about the open chat.
    pub(super) fn act(&self, action: model::ChatAction) {
        self.send(Command::Chat {
            chat: self.current.clone(),
            action,
        });
    }

    pub(super) fn find_people(&mut self, query: &str) {
        self.finding += 1;
        self.send(Command::FindPeople {
            query: query.trim().into(),
        });
    }

    /// Waits for the last search: an older list could start a chat with the wrong person.
    pub(super) fn start_if_found(&mut self) {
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

    pub(super) fn show_shared(&self) {
        let now = chrono::Local::now();
        let rows = view::result_rows(&self.shared, &self.chats, &now);
        self.bridge(|b| b.set_shared(ModelRc::new(VecModel::from(rows))));
    }

    pub(super) fn show_picking(&self) {
        self.bridge(|b| {
            let Some(p) = &self.picking else {
                return b.set_pick_open(false);
            };
            let rows = p.found.iter().map(|m| ui::ForwardRow {
                id: m.address.as_str().into(),
                name: m.name.as_str().into(),
                initials: view::initials(&m.name).into(),
                tint: view::tint(&m.address),
                picked: p.picked.iter().any(|c| c.address == m.address),
            });
            replace(b.get_pick_people(), rows.collect(), |m| {
                b.set_pick_people(m)
            });
            let (title, action) = match p.purpose {
                Purpose::NewGroup => ("Grup baru", "Buat grup"),
                Purpose::AddTo(_) => ("Tambah anggota", "Tambah"),
                Purpose::Contacts(_) => ("Kirim kontak", "Kirim"),
            };
            b.set_pick_title(title.into());
            b.set_pick_action(action.into());
            b.set_pick_naming(matches!(p.purpose, Purpose::NewGroup));
            b.set_pick_count(p.picked.len() as i32);
            b.set_pick_open(true);
        });
    }

    pub(super) fn show_voting(&self) {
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
    pub(super) fn close_pages(&mut self) {
        self.picking = None;
        self.voting = None;
        self.show_picking();
        self.show_voting();
        self.stop_select();
        self.close_find();
        self.bridge(|b| {
            b.set_digest_open(false);
            b.set_emoji_open(false);
            b.set_info_open(false);
            b.set_shared_open(false);
            b.set_making_poll(false);
        });
    }

    pub(super) fn pick_image(&self, then: impl FnOnce(PathBuf) -> Command + 'static) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&w.window().window_handle())
            .add_filter("Foto", &["jpg", "jpeg", "png", "webp"]);
        let commands = self.commands.clone();
        let picking = slint::spawn_local(async move {
            if let Some(file) = dialog.pick_file().await {
                let _ = commands.send(then(file.path().to_owned()));
            }
        });
        if picking.is_err() {
            self.error("Pilihan file tidak bisa dibuka.");
        }
    }

    pub(super) fn start_picking(&mut self, purpose: Purpose) {
        self.picking = Some(Picking {
            purpose,
            found: vec![],
            picked: vec![],
        });
        self.bridge(|b| b.set_info_open(false));
        self.show_picking();
        self.find_people("");
    }

    pub(super) fn start_forward(&mut self, sources: Vec<MessageKey>) {
        self.forward = Some(Forward {
            sources,
            query: String::new(),
            picked: vec![],
        });
        self.show_forward();
    }

    /// The chosen messages, oldest first.
    pub(super) fn selected(&self) -> impl Iterator<Item = &Message> {
        let chosen = |m: &&Message| self.marks.selected.contains(&m.cursor.row);
        self.messages.iter().filter(chosen)
    }

    pub(super) fn toggle_select(&mut self, row: i32) {
        if let Some(id) = self.at(row).map(|m| m.cursor.row)
            && !self.marks.selected.remove(&id)
        {
            self.marks.selected.insert(id);
        }
        self.show_messages();
        self.show_selecting();
    }

    pub(super) fn stop_select(&mut self) {
        if std::mem::take(&mut self.selecting) {
            self.marks.selected.clear();
            self.show_messages();
            self.show_selecting();
        }
    }

    pub(super) fn show_selecting(&self) {
        self.bridge(|b| {
            b.set_selecting(self.selecting);
            b.set_selected_count(self.selected().count() as i32);
        });
    }

    pub(super) fn close_find(&mut self) {
        self.find = None;
        self.found.clear();
        self.show_found();
    }

    pub(super) fn show_found(&self) {
        self.bridge(|b| {
            b.set_finding(self.find.is_some());
            b.set_found_count(self.found.len() as i32);
            b.set_found_at(self.found_at as i32);
        });
    }

    /// Goes to an older or newer message with the words looked for.
    pub(super) fn find_step(&mut self, delta: i32) {
        let count = self.found.len() as i32;
        if count > 0 {
            self.found_at = (self.found_at as i32 + delta).rem_euclid(count) as usize;
            self.show_find();
        }
    }

    pub(super) fn show_find(&mut self) {
        self.show_found();
        let Some(m) = self.found.get(self.found_at) else {
            return;
        };
        self.marks.focus = Some(m.cursor);
        self.older_blocked = true;
        self.send(Command::LoadFrom {
            chat: self.current.clone(),
            target: m.cursor,
        });
    }

    /// Whether the AI helper can be asked; if not, shows where its key goes.
    fn has_ai(&self) -> bool {
        if !self.ai_ready {
            self.bridge(|b| {
                b.set_settings_page(5);
                b.set_settings_open(true);
            });
            self.error("Terjemahan dan rangkuman butuh API key Google Gemini. Isi dulu di sini.");
        }
        self.ai_ready
    }

    pub(super) fn ask_ai(&mut self, row: i32, wish: model::Wish) {
        let Some(row) = self.at(row).map(|m| m.cursor.row) else {
            return;
        };
        if self.has_ai() {
            self.marks.answers.insert(row, None);
            self.send(Command::Ask { row, wish });
            self.show_messages();
        }
    }

    pub(super) fn digest(&self, count: i32) {
        if !self.has_ai() {
            return;
        }
        self.bridge(|b| {
            b.set_digest_count(count);
            b.set_digest_text("".into());
            b.set_digesting(true);
            b.set_digest_open(true);
        });
        self.send(Command::Digest {
            chat: self.current.clone(),
            count: count as u32,
        });
    }

    pub(super) fn use_settings(&mut self, new: model::Settings) {
        self.settings = new;
        self.show_settings();
        self.apply_theme();
        self.send(Command::SaveSettings(new));
    }

    pub(super) fn play(&mut self, row: i32) {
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
    pub(super) fn show_playing(&mut self) {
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

    pub(super) fn send_voice(&mut self) {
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

    pub(super) fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            self.error("Layanan chat berhenti. Buka ulang Walrust.");
        }
    }

    pub(super) fn bridge(&self, f: impl FnOnce(Bridge)) {
        if let Some(w) = self.window.upgrade() {
            f(w.global::<Bridge>());
        }
    }

    pub(super) fn error(&self, text: &str) {
        self.bridge(|b| b.set_error(text.into()));
    }

    pub(super) fn set_focus(&mut self, focused: bool) {
        self.focused = focused;
        // Fails only while closing.
        let _ = self.commands.send(Command::Focus(focused));
        self.mark_seen();
    }

    /// Brings the window to the front, also from the tray.
    pub(super) fn show_window(&self) {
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

    pub(super) fn arrived(&mut self, chat_name: &str, is_group: bool, m: &Message) {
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
    pub(super) fn remove_read_notifications(&mut self) {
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

    pub(super) fn pictures_changed(&self) {
        self.bridge(|b| b.set_picture_version(b.get_picture_version().wrapping_add(1)));
    }

    pub(super) fn view_photo(&mut self, m: &Message) {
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

    pub(super) fn longest_side(&self) -> u32 {
        let size = self.window.upgrade().map(|w| w.window().size());
        size.map_or(1080, |s| s.width.max(s.height).max(320))
    }

    /// Shows the profile photo of the open chat.
    pub(super) fn view_avatar(&mut self) {
        if let Some(name) = self.chat().map(|c| c.name.clone()) {
            self.view_photo_of(self.current.clone(), &name);
        }
    }

    /// Asks for our own photo in the size of the profile page, while that can be seen.
    pub(super) fn load_me(&self) {
        let open = |w: AppWindow| {
            let b = w.global::<Bridge>();
            b.get_settings_open() && b.get_connection() == Connection::Online
        };
        if !self.me.is_empty() && self.window.upgrade().is_some_and(open) {
            self.send(Command::ViewAvatar {
                id: self.me.clone(),
                side: 320,
            });
        }
    }

    pub(super) fn view_me(&mut self) {
        let Some(w) = self.window.upgrade() else {
            return;
        };
        let b = w.global::<Bridge>();
        self.view_photo_of(b.get_me_id().into(), &b.get_me_name());
    }

    /// First the small one we have.
    fn view_photo_of(&mut self, id: String, name: &str) {
        let small = self.avatars.borrow_mut().get(&id);
        if small.size().width == 0 {
            return;
        }
        self.viewing_avatar = Some(id.clone());
        self.bridge(|b| {
            b.set_viewer_image(small);
            b.set_viewer_caption(name.into());
            b.set_viewer_can_save(false);
            b.set_viewing(true);
        });
        self.send(Command::ViewAvatar {
            id,
            side: self.longest_side(),
        });
    }

    pub(super) fn show_settings(&self) {
        let s = &self.settings;
        let shown = ui::Settings {
            theme: s.theme as i32,
            notify: s.notify,
            preview: s.preview,
            enter_sends: s.enter_sends,
            keep_running: s.keep_running,
            text_size: s.text_size as i32,
            wallpaper: s.wallpaper,
            doodles: s.doodles,
            accent: color(s.accent),
            language: s.language,
        };
        let light = crate::look::look(s.accent, false);
        let dark = crate::look::look(s.accent, true);
        let look = ui::Look {
            light_accent: color(light.accent),
            light_on: color(light.on),
            light_mine: color(light.mine),
            dark_accent: color(dark.accent),
            dark_on: color(dark.on),
            dark_mine: color(dark.mine),
        };
        self.bridge(|b| {
            b.set_look(look);
            b.set_settings(shown);
        });
    }

    pub(super) fn apply_theme(&self) {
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

    pub(super) fn close_chat(&mut self) {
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
    pub(super) fn focus_back(&self) {
        if let Some(w) = self.window.upgrade() {
            if self.current.is_empty() {
                w.invoke_focus_window();
            } else {
                w.invoke_focus_composer();
            }
        }
    }

    pub(super) fn written(&mut self, text: &str, cursor: i32) {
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

    pub(super) fn close_viewer(&mut self) {
        self.viewing = None;
        self.viewing_avatar = None;
        self.bridge(|b| {
            b.set_viewing(false);
            b.set_viewer_image(Image::default());
        });
        self.focus_back();
    }

    pub(super) fn pick_files(&self, shown: bool) {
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

    pub(super) fn save_as(&self, m: &Message) {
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

    pub(super) fn picked(&mut self, files: Vec<PathBuf>, shown: bool) {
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

    pub(super) fn show_attachments(&self) {
        let names = self.attachments.iter().map(|(f, kind)| {
            let kind = view::one_line(*kind, "");
            format!("{kind}: {}", media::file_name(f)).into()
        });
        let names: Vec<slint::SharedString> = names.collect();
        self.bridge(|b| b.set_attachments(ModelRc::new(VecModel::from(names))));
    }

    /// Marks the open chat read, but only while someone can actually see it.
    pub(super) fn mark_seen(&self) {
        if self.focused && self.chat().is_some_and(|c| c.unread > 0) {
            self.send(Command::MarkRead {
                chat: self.current.clone(),
            });
        }
    }

    pub(super) fn offer(&mut self, members: Vec<Mention>) {
        self.offered = members;
        let names = self.offered.iter().map(|m| m.name.as_str().into());
        let names: Vec<slint::SharedString> = names.collect();
        self.bridge(|b| b.set_mentions(ModelRc::new(VecModel::from(names))));
    }

    pub(super) fn offer_mentions(&mut self, text: &str, cursor: i32) {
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

    pub(super) fn pick_mention(&mut self, index: usize, text: &str, cursor: i32) {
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

    pub(super) fn show_forward(&self) {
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
    pub(super) fn show_subtitle(&self) {
        let Some(chat) = self.chat() else { return };
        let typing = self.typing.get(&chat.id);
        let text = match typing {
            Some(names) => view::typing_text(names, chat.is_group),
            None if chat.id == model::STATUS => "Hilang sendiri setelah 24 jam".into(),
            None if view::is_channel(&chat.id) => "Saluran".into(),
            None if chat.is_group => match self.group_names.get(&chat.id) {
                Some(names) => names.clone(),
                None => "Grup".into(),
            },
            None => {
                let (online, seen) = self.presence.get(&chat.id).copied().unwrap_or_default();
                view::presence_text(online, seen, &chrono::Local::now())
            }
        };
        self.bridge(|b| {
            b.set_typing(typing.is_some());
            b.set_current_kind(text.into());
        });
    }

    pub(super) fn at(&self, row: i32) -> Option<&Message> {
        let i = (*self.index.get(usize::try_from(row).ok()?)?)?;
        self.messages.get(i)
    }

    pub(super) fn chat(&self) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == self.current)
    }

    pub(super) fn open(&mut self, id: &str, target: Option<Cursor>) {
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
        self.marks.focus = target;
        self.older_blocked = true;
        if !same {
            self.messages.clear();
            self.marks.answers.clear();
            self.marks.unread = None;
            self.opened_unread = if target.is_none() { chat.unread } else { 0 };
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

    pub(super) fn show_pinned(&self) {
        let pinned = self.chat().and_then(|c| c.pinned_message.as_ref());
        let text = pinned.map_or("", |p| &p.line);
        self.bridge(|b| b.set_pinned_text(text.into()));
    }

    pub(super) fn step(&mut self, delta: i32) {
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

    pub(super) fn save_draft(&mut self, text: &str) {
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

    pub(super) fn submit(&mut self, text: &str) {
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
            self.marks.unread = None;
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
            // Whoever answers has read what was there.
            self.marks.unread = None;
            self.scroll_to_end = true;
            self.save_draft("");
        }
        self.leave_mode();
    }

    /// Photos first, then videos and documents; the text and the quote go with the first file.
    pub(super) fn send_files(
        &self,
        files: Vec<(PathBuf, model::Kind)>,
        text: String,
        mentions: Vec<Mention>,
    ) {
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

    pub(super) fn edit(&mut self, m: &Message) {
        self.set_mode(Compose::Edit(m.key.clone()), "Edit pesan", &m.body);
        self.mentioned = m.mentions.clone();
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer(m.body.as_str().into());
        }
    }

    pub(super) fn set_mode(&mut self, mode: Compose, title: &str, body: &str) {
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
    pub(super) fn leave_mode(&mut self) {
        self.writing = Default::default();
        self.offer(vec![]);
        self.set_mode(Compose::New, "", "");
        let draft = self.chat().map_or(String::new(), |c| c.draft.clone());
        if let Some(w) = self.window.upgrade() {
            w.invoke_set_composer(draft.into());
        }
    }
}

pub(super) fn color(rgb: u32) -> slint::Color {
    slint::Color::from_argb_encoded(0xff00_0000 | rgb)
}
