//! Drives the demo UI and saves screenshots: `cargo run --example screenshots -- <folder>`.
use slint::{
    ComponentHandle, LogicalPosition, LogicalSize, Model, Timer, TimerMode,
    language::ColorScheme,
    platform::{PointerEventButton, WindowEvent},
};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use walrust::{backend::demo::DemoBackend, ui_bridge, ui_bridge::ui::*};

fn save(w: &AppWindow, path: PathBuf) {
    let b = w.window().take_snapshot().expect("snapshot");
    let mut ppm = format!("P6 {} {} 255\n", b.width(), b.height()).into_bytes();
    ppm.extend(b.as_slice().iter().flat_map(|p| [p.r, p.g, p.b]));
    std::fs::write(path, ppm).expect("write screenshot");
}

fn last(b: &Bridge) -> String {
    let row = b.get_rows().iter().last().expect("rows");
    row.spoken.into()
}

fn type_text(w: &AppWindow, text: &str) {
    for c in text.chars() {
        let text: slint::SharedString = c.into();
        let press = WindowEvent::KeyPressed { text: text.clone() };
        w.window().dispatch_event(press);
        w.window().dispatch_event(WindowEvent::KeyReleased { text });
    }
}

fn click(w: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        w.window().dispatch_event(event);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A failed step ends the run at once instead of leaving the window open.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        std::process::exit(101);
    }));
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: screenshots <folder>")?,
    );
    let app = ui_bridge::start(Box::new(DemoBackend::new(700)?), false)?;
    let window = &app.window;
    window.window().set_size(LogicalSize::new(1080., 720.));
    window
        .global::<Palette>()
        .set_color_scheme(ColorScheme::Light);
    let weak = window.as_weak();
    let mut step = 0;
    let mut rows = 0;
    let mut next = Instant::now();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let w = weak.unwrap();
        let b = w.global::<Bridge>();
        // Counted from the end of the last step: a slow PC must not shorten the time
        // the app has to answer.
        if Instant::now() < next {
            return;
        }
        step += 1;
        let began = Instant::now();
        match step {
            1 => {
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                save(&w, dir.join("0-empty.ppm"));
                b.invoke_open_chat("demo-0".into());
            }
            2 => {
                save(&w, dir.join("1-light.ppm"));
                b.invoke_send(
                    "Oke, aku bawa *kabel* sama _spidol_ ya\nSampai ketemu besok!".into(),
                );
                w.global::<Palette>().set_color_scheme(ColorScheme::Dark);
            }
            3 => {
                save(&w, dir.join("2-dark.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                b.invoke_query_changed("stasiun".into());
            }
            4 => b.invoke_open_result(3),
            5 => {
                save(&w, dir.join("3-search.ppm"));
                // The jump must end at the message found, not at the newest one.
                assert!(!w.get_at_bottom());
                assert_eq!(b.get_rows().iter().filter(|r| r.focused).count(), 1);
                // Older messages load above; the view must not move.
                b.invoke_near_top();
            }
            6 => {
                save(&w, dir.join("4-after-older.ppm"));
                rows = b.get_rows().row_count();
                let position = LogicalPosition::new(700., 400.);
                for _ in 0..40 {
                    w.window().dispatch_event(WindowEvent::PointerScrolled {
                        position,
                        delta_x: 0.,
                        delta_y: 400.,
                    });
                }
            }
            7 => {
                let now = b.get_rows().row_count();
                assert!(
                    now > rows,
                    "scrolling up should load older messages: {rows} -> {now}"
                );
                println!("wheel scroll loaded older messages: {rows} -> {now} rows");
                b.invoke_query_changed("".into());
                b.invoke_edit_last();
                w.window().set_size(LogicalSize::new(480., 720.));
            }
            8 => {
                save(&w, dir.join("5-narrow.ppm"));
                b.invoke_cancel_mode();
                w.window().set_size(LogicalSize::new(1080., 720.));
                for i in 0..5 {
                    b.invoke_send(format!("cepat {i}").into());
                }
            }
            9 => {
                assert!(w.get_at_bottom(), "own messages must be in view");
                assert!(last(&b).contains("cepat 4"));
                // Real key presses from here on.
                w.invoke_focus_composer();
                type_text(&w, "Hai @");
            }
            10 => {
                assert_eq!(
                    b.get_mentions().row_count(),
                    4,
                    "offered without another key"
                );
                assert!(b.get_typing());
                assert!(
                    w.get_at_bottom(),
                    "the mention list must not hide new messages"
                );
                save(&w, dir.join("8-mention.ppm"));
                type_text(&w, "d");
                assert_eq!(b.get_mentions().iter().collect::<Vec<_>>(), ["Dina"]);
                type_text(&w, "\n");
                assert_eq!(b.get_mentions().row_count(), 0);
                type_text(&w, "siap?\n");
            }
            11 => {
                assert!(last(&b).contains("Hai @Dina siap?"), "{}", last(&b));
                assert!(w.get_at_bottom());
                b.invoke_forward(b.get_rows().row_count() as i32 - 1);
            }
            12 => {
                // Rows of the dialog, then its button.
                for y in [264., 318.] {
                    click(&w, 496., y);
                }
                assert_eq!(b.get_forward_picked(), 2, "clicks pick chats");
                save(&w, dir.join("9-forward.ppm"));
            }
            13 => {
                click(&w, 660., 606.);
                assert!(!b.get_forwarding(), "the button forwards");
            }
            14 => {
                // Below the pinned one.
                b.invoke_open_chat(b.get_chats().row_data(1).unwrap().id);
            }
            15 => {
                assert!(last(&b).contains("Hai @Dina siap?"));
                assert!(b.get_rows().iter().last().unwrap().forwarded);
                save(&w, dir.join("11-label.ppm"));
                b.invoke_open_chat("demo-2".into());
                step = 49;
            }
            16 => {
                b.invoke_ask_revoke(b.get_rows().row_count() as i32 - 1);
                b.invoke_revoke();
                b.invoke_open_chat("demo-0".into());
                save(&w, dir.join("10-forwarded.ppm"));
                b.invoke_log_out();
                w.window().set_size(LogicalSize::new(480., 720.));
            }
            17 => {
                save(&w, dir.join("6-login-narrow.ppm"));
                w.window().set_size(LogicalSize::new(1080., 720.));
            }
            18 => save(&w, dir.join("7-login.ppm")),
            // The rest is reached before logging out.
            50 => {
                let photo = b.get_rows().iter().position(|r| r.media == 1).unwrap();
                b.invoke_open_media(photo as i32);
            }
            51 => {
                assert!(b.get_viewing());
                assert_eq!(b.get_viewer_image().size().width, w.window().size().width);
                save(&w, dir.join("12-viewer.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_viewing(), "Escape closes the viewer");
                // The profile photo in the header.
                click(&w, 485., 30.);
                assert!(b.get_viewing() && !b.get_viewer_can_save());
                step = 59;
            }
            60 => {
                save(&w, dir.join("15-avatar.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_viewing());
                assert_eq!(b.get_current_id(), "demo-2", "only the photo closes");
                // A mark next to the words, then Escape leaves the chat.
                type_text(&w, "satu dua");
                b.invoke_insert("satu dua".into(), 4, "😀".into());
                type_text(&w, "!\n");
            }
            61 => {
                assert!(last(&b).contains("satu😀! dua"), "{}", last(&b));
                type_text(&w, "\u{1b}");
                assert_eq!(b.get_current_id(), "", "Escape closes the chat");
                type_text(&w, "x\n");
                assert_eq!(b.get_error(), "", "keys go nowhere now");
                b.invoke_open_settings();
            }
            62 => {
                save(&w, dir.join("16-settings.ppm"));
                let mut new = b.get_settings();
                new.theme = 2;
                new.enter_sends = false;
                b.invoke_change_settings(new);
            }
            63 => {
                save(&w, dir.join("17-settings-dark.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_settings_open());
                let mut new = b.get_settings();
                new.theme = 1;
                b.invoke_change_settings(new.clone());
                // Enter only starts a new line now.
                b.invoke_open_chat("demo-0".into());
                let before = b.get_rows().row_count();
                type_text(&w, "\n");
                assert_eq!(b.get_rows().row_count(), before);
                new.enter_sends = true;
                b.invoke_change_settings(new);
                w.invoke_set_composer("".into());
                b.invoke_draft_changed("".into(), 0);
                step = 69;
            }
            70 => {
                b.invoke_open_chat("demo-1".into());
                walrust::ui_bridge::attach_for_test(&w, vec!["assets/logo.png".into()]);
            }
            71 => {
                assert_eq!(b.get_attachments().row_count(), 1);
                save(&w, dir.join("13-attach.ppm"));
                w.invoke_focus_composer();
                type_text(&w, "logo baru\n");
            }
            72 => {
                let row = b.get_rows().iter().last().unwrap();
                assert!(row.media == 1 && row.mine && row.spoken.contains("logo baru"));
                assert_eq!(b.get_attachments().row_count(), 0);
                assert!(w.get_at_bottom());
                save(&w, dir.join("14-sent-photo.ppm"));
                b.invoke_open_chat("demo-2".into());
                step = 79;
            }
            80 => {
                let video = b.get_rows().iter().position(|r| r.media == 3).unwrap();
                w.invoke_scroll_to_top(video as i32);
            }
            81 => {
                save(&w, dir.join("18-media.ppm"));
                let voice = b.get_rows().iter().position(|r| r.media == 4).unwrap();
                b.invoke_star(voice as i32);
                b.invoke_chat_action("demo-1".into(), "unread".into());
                b.invoke_open_info();
            }
            82 => {
                assert_eq!(b.get_info_members().row_count(), 5);
                save(&w, dir.join("19-info.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_info_open() && b.get_current_id() == "demo-2");
                b.invoke_set_filter(4);
            }
            83 => {
                assert_eq!(b.get_results().row_count(), 1, "one star");
                save(&w, dir.join("20-starred.ppm"));
                b.invoke_set_filter(3);
                assert_eq!(b.get_chats().row_count(), 1, "one archived chat");
                b.invoke_set_filter(1);
                assert!(b.get_chats().iter().any(|c| c.marked && c.id == "demo-1"));
                b.invoke_set_filter(0);
                b.invoke_open_start();
            }
            84 => {
                save(&w, dir.join("21-start.ppm"));
                // Whoever is not in the address book is reached by number.
                type_text(&w, "0812345678\n");
            }
            85 => {
                assert!(!b.get_start_open());
                let listed: Vec<_> = b.get_chats().iter().map(|c| c.id).collect();
                assert_eq!(
                    b.get_current_id(),
                    "0812345678@s.whatsapp.net",
                    "{listed:?} {}",
                    b.get_error()
                );
                assert_eq!(b.get_error(), "");
                // Only how it looks: tests must not listen to the microphone.
                b.set_recording(true);
                b.set_recorded_time("0.07".into());
            }
            86 => {
                save(&w, dir.join("22-recording.ppm"));
                b.set_recording(false);
                b.invoke_open_chat("demo-2".into());
            }
            87 => {
                assert_eq!(b.get_pinned_text(), "Dokumen: Susunan acara.pdf");
                let poll = b.get_rows().iter().position(|r| r.poll).unwrap();
                b.invoke_open_vote(poll as i32);
                b.invoke_toggle_vote(2);
                b.invoke_toggle_vote(0);
            }
            88 => {
                let picked: Vec<_> = b.get_vote_options().iter().map(|o| o.picked).collect();
                assert_eq!(picked, [true, false, false], "only one can be chosen");
                save(&w, dir.join("23-vote.ppm"));
                b.invoke_send_vote();
            }
            89 => {
                assert!(!b.get_voting());
                save(&w, dir.join("24-poll.ppm"));
                b.set_making_poll(true);
            }
            90 => {
                save(&w, dir.join("25-new-poll.ppm"));
                b.invoke_make_poll("Kapan?".into(), "Senin".into(), false);
                assert!(
                    b.get_making_poll() && b.get_error() != "",
                    "one option is no poll"
                );
                b.set_error("".into());
                b.invoke_make_poll("Kapan?".into(), "Senin\nSelasa".into(), true);
            }
            91 => {
                let rows = b.get_rows();
                let last = rows.iter().last().unwrap();
                assert!(last.poll && last.mine && !b.get_making_poll());
                b.invoke_unpin();
                b.invoke_open_info();
            }
            92 => {
                assert!(b.get_info_admin() && b.get_pinned_text() == "");
                save(&w, dir.join("26-group.ppm"));
                b.invoke_set_timer(86_400);
                b.invoke_copy_invite();
                b.invoke_rename("Panitia Baru".into());
                b.invoke_open_shared();
            }
            93 => {
                assert_eq!(b.get_current_name(), "Panitia Baru");
                assert!(b.get_shared().row_count() >= 3, "photo, document and video");
                b.set_error("".into());
                save(&w, dir.join("27-shared.ppm"));
                b.invoke_close_shared();
                b.invoke_open_chat("status@broadcast".into());
            }
            94 => {
                save(&w, dir.join("28-status.ppm"));
                let listed = b.get_chats().iter().any(|c| c.id == "status@broadcast");
                assert!(!listed && b.get_rows().row_count() == 3);
                b.invoke_set_filter(5);
                assert_eq!(b.get_chats().row_count(), 1);
                b.invoke_open_chat("demo@newsletter".into());
            }
            95 => {
                assert!(b.get_read_only());
                save(&w, dir.join("29-channel.ppm"));
                b.invoke_set_filter(0);
                b.invoke_open_pick(true);
            }
            96 => {
                assert_eq!(b.get_pick_people().row_count(), 3);
                b.invoke_pick_toggle(b.get_pick_people().row_data(1).unwrap().id);
                b.invoke_pick_query("a".into());
                assert_eq!(b.get_pick_count(), 1);
            }
            97 => {
                // Typed into the name, which has the focus.
                type_text(&w, "Arisan");
                save(&w, dir.join("30-new-group.ppm"));
                b.invoke_pick_done("Arisan".into());
            }
            98 => {
                assert!(!b.get_pick_open() && b.get_current_name() == "Arisan");
                b.invoke_set_filter(6);
                step = 99;
            }
            100 => {
                assert_eq!(b.get_statuses().row_count(), 2, "two people posted");
                b.invoke_open_status(1);
            }
            101 => {
                save(&w, dir.join("31-status-list.ppm"));
                assert_eq!(b.get_current_id(), "status@broadcast");
                b.invoke_set_filter(0);
                b.invoke_open_chat("demo-0".into());
            }
            102 => {
                b.invoke_open_find();
                b.invoke_find("stasiun".into());
            }
            103 => {
                assert!(b.get_found_count() > 1 && b.get_found_at() == 0);
                assert_eq!(b.get_rows().iter().filter(|r| r.focused).count(), 1);
                b.invoke_find_step(1);
            }
            104 => {
                assert_eq!(b.get_found_at(), 1);
                save(&w, dir.join("32-find.ppm"));
                b.invoke_close_find();
                b.invoke_open_chat("demo-1".into());
                b.set_emoji_open(true);
            }
            105 => {
                assert!(b.get_emoji().row_count() > 20);
                save(&w, dir.join("33-emoji.ppm"));
                b.invoke_load_stickers();
                type_text(&w, "\u{1b}");
                assert!(!b.get_emoji_open() && b.get_current_id() == "demo-1");
                let long = b.get_rows().iter().position(|r| r.has_text && !r.mine);
                b.invoke_translate(long.unwrap() as i32);
                b.invoke_digest(100);
            }
            106 => {
                assert_eq!(b.get_stickers().row_count(), 1);
                let answered = |r: &MessageRow| r.answer.contains("terjemahan");
                let row = b.get_rows().iter().position(|r| answered(&r)).unwrap();
                assert!(b.get_digest_open() && b.get_digest_text().contains("Jumat"));
                save(&w, dir.join("34-digest.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_digest_open());
                w.invoke_scroll_to_top(row as i32);
            }
            107 => {
                save(&w, dir.join("35-translated.ppm"));
                let last = b.get_rows().row_count() as i32 - 1;
                b.invoke_start_select(last);
                b.invoke_toggle_select(last - 1);
                w.invoke_scroll_to_end();
            }
            108 => {
                assert_eq!(b.get_selected_count(), 2);
                save(&w, dir.join("36-select.ppm"));
                assert_eq!(b.invoke_copy_selected().lines().count(), 2);
                assert!(!b.get_selecting());
                let mut new = b.get_settings();
                new.accent = slint::Color::from_rgb_u8(0x8b, 0x5c, 0xf6);
                b.invoke_change_settings(new);
                assert_eq!(b.invoke_theme_code(), "walrust-8B5CF6-1-0-1");
                assert!(b.invoke_use_theme("walrust-2F7DE1-2-3-1".into()));
                b.invoke_open_settings();
                b.set_settings_page(1);
            }
            109 => {
                save(&w, dir.join("37-look.ppm"));
                b.set_settings_page(5);
            }
            110 => {
                save(&w, dir.join("38-ai.ppm"));
                assert!(!b.invoke_use_theme("salah".into()));
                b.set_error("".into());
                w.window().set_size(LogicalSize::new(480., 720.));
            }
            111 => {
                save(&w, dir.join("39-settings-narrow.ppm"));
                type_text(&w, "\u{1b}");
                assert!(b.get_settings_open() && b.get_settings_page() == -1);
            }
            112 => {
                save(&w, dir.join("40-settings-list-narrow.ppm"));
                b.invoke_close_settings();
                w.window().set_size(LogicalSize::new(1080., 720.));
                assert!(b.invoke_use_theme("walrust-1DAA61-1-0-1".into()));
                b.invoke_open_chat("demo-1".into());
                b.invoke_open_contacts();
            }
            113 => {
                b.invoke_pick_toggle(b.get_pick_people().row_data(0).unwrap().id);
                b.invoke_pick_done("".into());
            }
            114 => {
                assert!(last(&b).contains("Kontak: Ayu"), "{}", last(&b));
                b.invoke_open_chat("demo-0".into());
                step = 15;
            }
            _ => slint::quit_event_loop().expect("event loop is running"),
        }
        if began.elapsed() > Duration::from_millis(900) {
            println!("step {step} took {:?}", began.elapsed());
        }
        next = Instant::now() + Duration::from_millis(600);
    });
    app.run(false)?;
    Ok(())
}
