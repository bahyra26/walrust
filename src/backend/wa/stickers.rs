//! The user's own stickers: saved here or on the phone, made here, and sent.
use super::*;
use crate::model::{Pack, Recipe, Sticker};
use crate::sticker::{self, Made, SIDE};
use whatsapp_rust::schemas;

/// How large a sticker is shown while it is made, in pixels.
const TRIED: u32 = 240;
/// Of one pack.
const PACK_SHOWN: usize = 40;

impl Engine<'_> {
    /// What is known is told at once; looking at new ones can take a while.
    pub(super) fn show_stickers(&mut self) -> Result<()> {
        self.tell_stickers()?;
        let completed = self.store.complete_stickers()?;
        if self.feel_stickers()? || completed {
            self.tell_stickers()?;
        }
        Ok(())
    }

    fn tell_stickers(&self) -> Result<()> {
        (self.updates)(UiUpdate::Stickers {
            saved: self.store.saved_stickers()?,
            used: self.store.used_stickers()?,
            // WhatsApp no longer has the files of older ones.
            received: self.store.received_stickers(now() - FILE_KEPT)?,
        });
        Ok(())
    }

    /// Reads what new stickers stand for. It is written in the message or in the file; one
    /// that is not downloaded yet is looked at again later.
    /// Returns whether there was something new.
    fn feel_stickers(&mut self) -> Result<bool> {
        let folder = self.folder.clone();
        let mut new = self.store.unfelt()?;
        // The message of one without a file says the same as last time.
        new.retain(|(hash, file)| !file.is_empty() || self.felt.insert(hash.clone()));
        if new.is_empty() {
            return Ok(false);
        }
        self.store.batch(|s| {
            let mut found = false;
            for (hash, file) in new {
                let told = files::sticker(&s.source_of(&hash)?).map(|s| s.feel);
                let told = told.filter(|f| !f.is_empty());
                let read = || (!file.is_empty()).then(|| sticker::feel(&folder.join(&file)));
                if let Some(feel) = told.or_else(read) {
                    s.set_feel(&hash, if feel.is_empty() { "-" } else { &feel })?;
                    found = true;
                }
            }
            Ok(found)
        })
    }

    /// Tells the pack of a sticker, with the others of it that came with messages. Only
    /// files are asked: WhatsApp has no way to fetch the rest.
    pub(super) fn look_for_pack(&self, row: i64, path: PathBuf, media: &Media) {
        let (folder, own) = (self.folder.clone(), media.sticker.hash.clone());
        let known = self.store.sticker_files().unwrap_or_default();
        self.ask(move |_| async move {
            let work = move || {
                let (id, name, maker) = sticker::pack(&path)?;
                let others = known.into_iter().filter(|(k, _)| k.hash != own);
                let same = others.filter(|(_, file)| {
                    sticker::pack(&folder.join(file)).is_some_and(|p| p.0 == id)
                });
                Some(Pack {
                    name,
                    maker,
                    stickers: same.map(|(k, _)| k).take(PACK_SHOWN).collect(),
                })
            };
            let pack = tokio::task::spawn_blocking(work).await.ok()?;
            Some(From::Told(vec![UiUpdate::Pack { row, pack }]))
        });
    }

    /// Those stored by earlier versions lack what tells them apart.
    pub(super) fn describe_stickers(&mut self) -> Result<()> {
        if !self.store.has_todo("hashes")? {
            return Ok(());
        }
        self.store.batch(|s| {
            for (row, source) in s.unhashed()? {
                if let Some(sticker) = files::sticker(&source) {
                    s.describe_sticker(row, &sticker)?;
                }
            }
            s.todo_done("hashes")
        })
    }

    /// Keeps the sticker of a message, or forgets it, here and on the phone.
    pub(super) fn keep_sticker(&mut self, row: i64, on: bool) -> Result<()> {
        let Some(media) = self.store.media(row)? else {
            return Ok(());
        };
        let hash = media.sticker.hash.clone();
        if hash.is_empty() {
            return Ok(());
        }
        let source = media.source.clone();
        if on {
            let file = media::duplicate(&self.folder, &media).unwrap_or_default();
            // What a channel holds has no key to send it by; the copy here is uploaded.
            let from = self.store.message_at(row)?;
            let open = from.is_some_and(|m| m.key.chat.ends_with("@newsletter"));
            let own = Media {
                source: match open && !file.is_empty() {
                    true => vec![],
                    false => media.source.clone(),
                },
                file,
                sticker: Sticker {
                    sound: self.copy_sound(&media),
                    ..media.sticker.clone()
                },
                ..media
            };
            let copies = [own.file.clone(), own.sticker.sound.clone()];
            match self.store.save_sticker(own, now())? {
                // WhatsApp deletes files after some weeks, so it is fetched now.
                Some(row) => self.with_file(row, Then::Keep)?,
                None => self.throw_away(&copies),
            }
        } else {
            self.store.forget_sticker(&hash)?;
        }
        self.show_stickers()?;
        self.tell_phone(&hash, &source, on);
        Ok(())
    }

    fn throw_away(&self, files: &[String]) {
        for file in files.iter().filter(|f| !f.is_empty()) {
            media::delete(&self.folder, file);
        }
    }

    fn copy_sound(&self, media: &Media) -> String {
        let sound = Media {
            file: media.sticker.sound.clone(),
            mime: "audio/ogg".into(),
            ..Media::default()
        };
        media::duplicate(&self.folder, &sound).unwrap_or_default()
    }

    /// The favourites on the phone follow. One that was never sent stays on this PC only.
    fn tell_phone(&self, hash: &str, source: &[u8], on: bool) {
        let Some(action) = files::as_favourite(source, on) else {
            return;
        };
        if !self.online {
            return;
        }
        let hash = hash.to_string();
        self.ask(|client| async move {
            let mut value = wa::SyncActionValue::default();
            value.timestamp = Some(now() * 1000);
            value.sticker_action = whatsapp_rust::waproto::protobuf::MessageField::some(action);
            let args = [hash.as_str()];
            // It is saved here either way.
            let _ = client
                .send_app_state_action(&schemas::FAVORITE_STICKER, &args, &value)
                .await;
            None
        });
    }

    /// A favourite was added or removed on the phone.
    pub(super) fn favourite(
        &mut self,
        hash: &str,
        action: &wa::sync_action_value::StickerAction,
        time: i64,
    ) -> Result<()> {
        if action.is_favorite == Some(true) {
            if let Some(media) = files::favourite(hash, action) {
                self.store.save_sticker(media, time)?;
            }
        } else {
            self.store.forget_sticker(hash)?;
        }
        self.show_stickers()
    }

    pub(super) fn send_sticker(
        &mut self,
        chat: &str,
        row: i64,
        quoted: Option<MessageKey>,
    ) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let chat = self.answer_status(chat, quoted.as_ref())?;
        if !self.may_post(&chat)? {
            return Ok(());
        }
        let (Some(sticker), Some(from)) = (self.store.media(row)?, self.store.message_at(row)?)
        else {
            return Ok(());
        };
        let old = self.server_now() - from.cursor.timestamp > FILE_KEPT
            || from.key.chat.ends_with("@newsletter");
        let mut media = Media {
            file: String::new(),
            ..sticker.clone()
        };
        // WhatsApp has the file already, unless it was made here or is old.
        if old || sticker.source.is_empty() {
            match media::duplicate(&self.folder, &sticker) {
                Ok(file) => {
                    media.file = file;
                    media.sticker.sound = self.copy_sound(&sticker);
                    // Without its sound here the source is still worth a try.
                    if !sticker.sticker.sounds || !media.sticker.sound.is_empty() {
                        media.source.clear();
                    }
                }
                Err(_) if sticker.source.is_empty() => {
                    self.error("Berkas stiker ini sudah tidak ada.");
                    return Ok(());
                }
                Err(_) => media.sticker.sound.clear(),
            }
        } else {
            media.sticker.sound.clear();
        }
        self.queue(Outgoing {
            chat,
            kind: Kind::Sticker,
            body: String::new(),
            mentions: vec![],
            quoted_id: quoted.map(|q| q.id),
            forwarded: false,
            media: Some(media),
        })?;
        self.send_pending()?;
        self.tell_stickers()
    }

    pub(super) fn try_sticker(&self, recipe: Recipe) {
        self.ask(|_| async move {
            let work = move || sticker::preview(&recipe, TRIED);
            let found = tokio::task::spawn_blocking(work).await;
            let (tried, problem) = match found {
                Ok(Ok(moving)) => (Some(moving), None),
                Ok(Err(problem)) => (None, Some(problem)),
                Err(_) => (None, Some(t("Stiker tidak bisa dibuat.").to_string())),
            };
            let problem = problem.map(UiUpdate::Error);
            let mut told = vec![UiUpdate::StickerTried(tried)];
            told.extend(problem);
            Some(From::Told(told))
        });
    }

    pub(super) fn make_sticker(&self, recipe: Recipe, chat: Option<String>) {
        self.ask(|_| async move {
            let work = tokio::task::spawn_blocking(move || sticker::make(&recipe));
            let failed = |_| Err(t("Stiker tidak bisa dibuat.").to_string());
            Some(From::StickerMade(
                work.await.unwrap_or_else(failed).map(Box::new),
                chat,
            ))
        });
    }

    pub(super) fn sticker_made(
        &mut self,
        made: std::result::Result<Box<Made>, String>,
        chat: Option<String>,
    ) -> Result<()> {
        let stored = made.and_then(|made| {
            let failed = |e: std::io::Error| say!("Stiker tidak bisa disimpan: {e}", e);
            store_made(&self.folder, *made).map_err(failed)
        });
        let media = match stored {
            Ok(media) => media,
            Err(problem) => {
                (self.updates)(UiUpdate::StickerMade(false));
                (self.updates)(UiUpdate::Error(problem));
                return Ok(());
            }
        };
        let hash = media.sticker.hash.clone();
        let copies = [media.file.clone(), media.sticker.sound.clone()];
        if self.store.save_sticker(media, now())?.is_none() {
            self.throw_away(&copies);
        }
        (self.updates)(UiUpdate::StickerMade(true));
        self.show_stickers()?;
        let saved = self.store.saved_stickers()?;
        match (chat, saved.iter().find(|s| s.hash == hash)) {
            (Some(chat), Some(new)) => self.send_sticker(&chat, new.row, None),
            _ => Ok(()),
        }
    }

    /// Plays the sound of a sticker, after downloading it if necessary.
    pub(super) fn play_sticker(&mut self, row: i64) -> Result<()> {
        let Some(media) = self.store.media(row)?.filter(|m| m.sticker.sounds) else {
            return Ok(());
        };
        let path = self.folder.join(&media.sticker.sound);
        if !media.sticker.sound.is_empty() {
            if path.is_file() {
                (self.updates)(UiUpdate::Play { row, path });
                return Ok(());
            }
            self.store.set_sound(row, "")?;
        }
        if media.source.is_empty() || !self.connected_or_error() {
            return Ok(());
        }
        let folder = self.folder.clone();
        self.ask(|client| async move {
            let found = files::download_sound(&client, &folder, row, &media);
            let found = timeout(Duration::from_secs(60), found).await;
            Some(From::SoundFetched(row, found.ok().flatten()))
        });
        Ok(())
    }

    pub(super) fn sound_fetched(&mut self, row: i64, file: Option<String>) -> Result<()> {
        let Some(file) = file else {
            self.error("Suara stiker ini tidak bisa diambil.");
            return Ok(());
        };
        if !self.store.set_sound(row, &file)? {
            media::delete(&self.folder, &file);
        }
        self.play_sticker(row)
    }

    /// Now that the file is here, it is known whether it moves.
    pub(super) fn look_at_sticker(&self, row: i64, media: &mut Media) -> Result<()> {
        let s = &mut media.sticker;
        if s.hash.is_empty() || s.moves || !sticker::moves(&self.folder.join(&media.file)) {
            return Ok(());
        }
        s.moves = true;
        self.store.describe_sticker(row, s)?;
        if let Some(source) = files::set_moving(&media.source) {
            self.store.set_source(row, &source)?;
            media.source = source;
        }
        Ok(())
    }
}

/// Puts a new sticker into the media folder.
fn store_made(folder: &Path, made: Made) -> std::io::Result<Media> {
    let mime = "image/webp";
    let (file, path) = media::new_file(folder, "", mime)?;
    std::fs::write(path, &made.webp)?;
    let mut media = Media {
        mime: mime.into(),
        size: made.webp.len() as u64,
        width: SIDE,
        height: SIDE,
        file,
        sticker: Sticker {
            hash: sticker::hash(&made.webp),
            moves: made.moves,
            ..Sticker::default()
        },
        ..Media::default()
    };
    if let Some(voice) = made.sound {
        let sound = media::prepare_voice(folder, voice)?;
        media.seconds = sound.seconds;
        media.sticker.sounds = true;
        media.sticker.sound = sound.file;
    }
    Ok(media)
}
