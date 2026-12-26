use super::*;

fn key(sender: &str, id: &str) -> MessageKey {
    MessageKey {
        chat: "a".into(),
        sender: sender.into(),
        id: id.into(),
    }
}

fn msg(sender: &str, id: &str, timestamp: i64, body: &str) -> NewMessage {
    NewMessage {
        key: key(sender, id),
        timestamp,
        kind: Kind::Text,
        body: body.into(),
        quoted_id: None,
        status: Status::Pending,
        address: sender.into(),
        mentions: vec![],
        forwarded: false,
        expires_at: None,
        media: None,
    }
}

fn store() -> Store {
    let s = Store::in_memory().unwrap();
    s.upsert_chat("a", "Ayu", false).unwrap();
    s
}

fn bodies(messages: Vec<Message>) -> Vec<String> {
    messages.into_iter().map(|m| m.body).collect()
}

#[test]
fn reopening_keeps_data_and_does_not_rerun_migrations() {
    let path = std::env::temp_dir().join(format!("walrust-test-{}.db", std::process::id()));
    {
        let s = Store::open(&path).unwrap();
        s.upsert_chat("a", "Ayu", false).unwrap();
        s.insert_message(&msg("x", "1", 1, "halo")).unwrap();
    }
    let kept = Store::open(&path)
        .unwrap()
        .messages("a", None, PAGE)
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(bodies(kept), ["halo"]);
}

#[test]
fn duplicates_are_stored_and_counted_once() {
    let s = store();
    assert!(s.receive_message(&msg("x", "1", 1, "halo")).unwrap());
    assert!(!s.receive_message(&msg("x", "1", 1, "halo")).unwrap());
    assert!(
        s.receive_message(&msg("y", "1", 1, "same id, other sender"))
            .unwrap()
    );
    assert!(s.receive_message(&msg("", "2", 2, "mine")).unwrap());
    assert_eq!(s.chats().unwrap()[0].unread, 2);
}

#[test]
fn paging_is_ordered_without_gaps_even_with_equal_timestamps() {
    let s = store();
    for i in 0..25 {
        // Inserted newest first, five messages per second, as history sync may do.
        s.insert_message(&msg("x", &i.to_string(), 100 - i / 5, &i.to_string()))
            .unwrap();
    }
    let all = s.messages("a", None, 100).unwrap();
    let (mut paged, mut before) = (Vec::new(), None);
    loop {
        let mut page = s.messages("a", before, 7).unwrap();
        let Some(first) = page.first() else { break };
        before = Some(first.cursor);
        page.append(&mut paged);
        paged = page;
    }
    assert_eq!(all.len(), 25);
    assert!(all.is_sorted_by_key(|m| m.cursor));
    assert_eq!(paged, all);
}

#[test]
fn status_only_moves_forward() {
    let s = store();
    s.insert_message(&msg("", "1", 1, "hi")).unwrap();
    assert!(s.set_status("1", Status::Read).unwrap().is_some());
    assert!(!s.set_status("1", Status::Delivered).unwrap().is_some());
    assert!(!s.set_status("1", Status::Failed).unwrap().is_some());
    assert_eq!(s.messages("a", None, 1).unwrap()[0].status, Status::Read);
}

#[test]
fn search_matches_prefixes_and_survives_hostile_input() {
    let s = store();
    s.insert_message(&msg("x", "1", 1, "Rapat besok jam tujuh"))
        .unwrap();
    s.insert_message(&msg("x", "2", 2, "besok libur")).unwrap();
    assert_eq!(
        bodies(s.search(None, "BESOK", 10).unwrap()),
        ["besok libur", "Rapat besok jam tujuh"]
    );
    assert_eq!(
        bodies(s.search(None, "besok tuj", 10).unwrap()),
        ["Rapat besok jam tujuh"]
    );
    for q in [
        "",
        "\"",
        "*",
        "besok OR",
        "NEAR(",
        "body:x",
        "-a",
        "'; DROP TABLE chats",
    ] {
        s.search(None, q, 10).unwrap();
    }
}

#[test]
fn edit_and_revoke_update_search_and_respect_the_sender() {
    let s = store();
    s.insert_message(&msg("x", "1", 1, "rahasia")).unwrap();
    assert!(!s.edit_message(&key("y", "1"), "forged", &[]).unwrap());
    assert!(s.edit_message(&key("x", "1"), "diedit", &[]).unwrap());
    assert!(s.search(None, "rahasia", 10).unwrap().is_empty());
    assert!(s.revoke_message(&key("x", "1")).unwrap());
    assert!(!s.edit_message(&key("x", "1"), "back", &[]).unwrap());
    let m = s.messages("a", None, 1).unwrap().remove(0);
    assert!(m.revoked && m.body.is_empty());
    assert!(s.search(None, "diedit", 10).unwrap().is_empty());
}

#[test]
fn one_reaction_per_person() {
    let s = store();
    s.insert_message(&msg("x", "1", 1, "hi")).unwrap();
    s.react(&key("x", "1"), "y", "👍").unwrap();
    s.react(&key("x", "1"), "y", "❤️").unwrap();
    s.react(&key("x", "1"), "", "❤️").unwrap();
    assert_eq!(
        s.messages("a", None, 1).unwrap()[0].reactions,
        [("❤️".to_string(), 2)]
    );
    s.react(&key("x", "1"), "", "").unwrap();
    assert_eq!(
        s.messages("a", None, 1).unwrap()[0].reactions,
        [("❤️".to_string(), 1)]
    );
    assert!(!s.react(&key("x", "missing"), "y", "👍").unwrap());
}

#[test]
fn failed_batch_rolls_back() {
    let mut s = store();
    let r: Result<()> = s.batch(|s| {
        s.insert_message(&msg("x", "1", 1, "hi"))?;
        Err(rusqlite::Error::InvalidQuery)
    });
    assert!(r.is_err());
    assert!(s.messages("a", None, 1).unwrap().is_empty());
    s.batch(|s| s.insert_message(&msg("x", "1", 1, "hi")))
        .unwrap();
    assert_eq!(s.messages("a", None, 1).unwrap().len(), 1);
}

#[test]
fn wipe_leaves_no_text_on_disk() {
    let path = std::env::temp_dir().join(format!("walrust-wipe-{}.db", std::process::id()));
    let s = Store::open(&path).unwrap();
    s.upsert_chat("a", "Ayu", false).unwrap();
    s.insert_message(&msg("x", "1", 1, "rahasiabanget"))
        .unwrap();
    s.wipe().unwrap();
    assert!(s.chats().unwrap().is_empty());
    let wal = std::fs::read(path.with_extension("db-wal")).unwrap_or_default();
    let db = std::fs::read(&path).unwrap();
    drop(s);
    std::fs::remove_file(&path).unwrap();
    for bytes in [db, wal] {
        assert!(!bytes.windows(13).any(|w| w == b"rahasiabanget"));
    }
}

#[test]
fn replies_carry_the_quoted_author_and_text() {
    let s = store();
    s.set_person("x", "Bagas").unwrap();
    s.insert_message(&msg("x", "1", 1, "asli")).unwrap();
    for (id, quoted) in [("2", "1"), ("3", "missing")] {
        let mut reply = msg("", id, 2, "balasan");
        reply.quoted_id = Some(quoted.into());
        s.insert_message(&reply).unwrap();
    }
    let m = s.messages("a", None, PAGE).unwrap();
    assert_eq!(m[0].sender_name, "Bagas");
    let expected = Quote {
        from_me: false,
        author: "Bagas".into(),
        kind: Some(Kind::Text),
        body: "asli".into(),
    };
    assert_eq!(m[1].quote, Some(expected));
    assert_eq!(m[2].quote, Some(Quote::default()));
}

#[test]
fn loading_from_a_target_includes_it_and_the_newest() {
    let s = store();
    for i in 0..400 {
        s.insert_message(&msg("x", &i.to_string(), i, &i.to_string()))
            .unwrap();
    }
    let target = s.search(None, "50", 1).unwrap()[0].cursor;
    let loaded = s.messages_from("a", target).unwrap();
    assert_eq!((loaded[0].body.as_str(), loaded.len()), ("30", 370));
}

#[test]
fn history_from_earlier_versions_is_kept() {
    for version in 1..schema::MIGRATIONS.len() {
        let path = std::env::temp_dir().join(format!(
            "walrust-upgrade-{version}-{}.db",
            std::process::id()
        ));
        let db = Connection::open(&path).unwrap();
        db.execute_batch(&schema::MIGRATIONS[..version].concat())
            .unwrap();
        db.pragma_update(None, "user_version", version as u32)
            .unwrap();
        db.execute_batch(
            "INSERT INTO chats (id, name) VALUES ('a', 'Ayu');
             INSERT INTO messages (chat, sender, id, timestamp, kind, body, status, address, mentions)
             VALUES ('a', 'x', '1', 1, 0, 'halo', 1, 'x', ''), ('a', 'x', '2', 2, 1, '', 1, 'x', '');",
        )
        .unwrap();
        drop(db);
        let s = Store::open(&path).unwrap();
        let kept = s.messages("a", None, PAGE).unwrap();
        assert!(!kept[0].forwarded && kept[1].media.is_none());
        assert_eq!(bodies(kept), ["halo", ""]);
        // The last version that missed something the phone still has is number 4.
        assert_eq!(s.has_todo("resync").unwrap(), version < 5);
        s.todo_done("resync").unwrap();
        drop(s);
        let s = Store::open(&path).unwrap();
        assert!(!s.has_todo("resync").unwrap(), "asked for only once");
        drop(s);
        std::fs::remove_file(&path).unwrap();
    }
    assert!(!store().has_todo("resync").unwrap(), "not in a new history");
}

#[test]
fn files_of_deleted_messages_end_up_in_the_trash() {
    let s = store();
    let with_file = |id: &str| NewMessage {
        media: Some(Media {
            file: format!("{id}.jpg"),
            ..Media::default()
        }),
        ..msg("x", id, 1, "")
    };
    for id in ["1", "2", "3", "4"] {
        s.insert_message(&with_file(id)).unwrap();
    }
    s.delete_message(&key("x", "1")).unwrap();
    s.revoke_message(&key("x", "2")).unwrap();
    assert_eq!(s.trash().unwrap(), ["1.jpg", "2.jpg"]);
    s.trashed("1.jpg").unwrap();
    s.clear_chat("a").unwrap();
    assert_eq!(s.trash().unwrap(), ["2.jpg", "3.jpg", "4.jpg"]);
    s.wipe().unwrap();
    assert!(s.trash().unwrap().is_empty());
}

#[test]
fn settings_survive_logging_out_but_profile_photos_do_not() {
    let s = store();
    assert_eq!(s.settings().unwrap(), Settings::default());
    let mine = Settings {
        theme: Theme::Dark,
        preview: false,
        ..Settings::default()
    };
    s.save_settings(&mine).unwrap();
    let photo = Avatar {
        picture: "1".into(),
        jpeg: vec![1],
        checked: 5,
    };
    s.set_avatar("a", &photo).unwrap();
    assert_eq!(s.avatar("a").unwrap().unwrap().checked, 5);
    s.wipe().unwrap();
    assert_eq!(s.settings().unwrap(), mine);
    assert!(s.avatar("a").unwrap().is_none());
}

#[test]
fn reloading_covers_everything_from_the_first_message_on() {
    let s = store();
    for i in 0..150 {
        s.insert_message(&msg("x", &i.to_string(), i, "m")).unwrap();
    }
    let first = s.messages("a", None, 130).unwrap()[0].cursor;
    s.react(&key("x", "30"), "", "👍").unwrap();
    let again = s.messages_since("a", first).unwrap();
    assert_eq!((again.len(), again[0].cursor), (130, first));
    assert_eq!(again[10].reactions.len(), 1);
}

#[test]
fn stickers_are_listed_once_and_only_if_they_can_be_sent_again() {
    let s = store();
    for (id, time, source) in [("1", 1, "x"), ("2", 2, "y"), ("3", 3, "x"), ("4", 4, "")] {
        let mut m = msg("x", id, time, "");
        m.kind = Kind::Sticker;
        m.media = Some(Media {
            source: source.into(),
            ..Media::default()
        });
        s.insert_message(&m).unwrap();
    }
    let rows = s.stickers().unwrap();
    let times: Vec<_> = rows
        .iter()
        .map(|r| s.message_at(*r).unwrap().unwrap().cursor.timestamp)
        .collect();
    assert_eq!(times, [3, 2]);
}

#[test]
fn a_search_can_stay_in_one_chat() {
    let s = store();
    s.upsert_chat("b", "Budi", false).unwrap();
    s.insert_message(&msg("x", "1", 1, "rapat")).unwrap();
    let mut other = msg("x", "2", 2, "rapat juga");
    other.key.chat = "b".into();
    s.insert_message(&other).unwrap();
    assert_eq!(s.search(None, "rapat", 10).unwrap().len(), 2);
    let found = s.search(Some("b"), "rapat", 10).unwrap();
    assert_eq!(bodies(found), ["rapat juga"]);
}

#[test]
fn joining_two_ids_keeps_the_pinned_message_and_admins() {
    let s = store();
    s.upsert_chat("7@lid", "", false).unwrap();
    s.insert_message(&NewMessage {
        key: MessageKey {
            chat: "7@lid".into(),
            ..key("7@lid", "1")
        },
        ..msg("7@lid", "1", 1, "alamat")
    })
    .unwrap();
    s.set_pinned_message("7@lid", "1").unwrap();
    s.set_admins("a", &["7@lid".into()]).unwrap();
    let pn = "62811@s.whatsapp.net";
    assert!(!s.may_manage("a", pn).unwrap());
    s.link("7@lid", pn).unwrap();
    assert!(s.may_manage("a", pn).unwrap() && s.may_manage("b", pn).unwrap());
    let chats = s.chats().unwrap();
    let chat = chats.iter().find(|c| c.id == pn).unwrap();
    assert_eq!(chat.pinned_message.as_ref().unwrap().line, "alamat");
}
