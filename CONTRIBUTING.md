# Contributing

Bug reports, themes, translations and code are welcome, in English or Indonesian. For a bigger change, open an issue first so nobody works for nothing.

## Start

You need [Rust](https://rustup.rs) 1.95 or newer and the Visual Studio C++ build tools.

```powershell
cargo run -- --demo     # made-up chats: no account, no network
cargo test
cargo clippy --all-targets -- -D warnings
cargo run --example screenshots -- shots    # clicks through the app and saves pictures
```

Work in the demo whenever you can. If you need a real account, use a spare number: unofficial clients can get an account banned.

## Add a colour

One line in `PRESETS` in [`src/look.rs`](src/look.rs):

```rust
("Lavender", 0x9b_7ede),
```

Walrust works out the shades for light and dark itself. `cargo test look` tells you whether every text on them can be read. Wallpapers are in `Theme.wall` in [`ui/theme.slint`](ui/theme.slint), and the small drawings in `assets/doodles.svg` (`python assets/render.py` turns them into a PNG).

You can also share a theme without code: copy it in Settings > Tampilan and paste it in an issue.

## Add a language

Copy `lang/en/LC_MESSAGES/walrust.po` to a folder named after the language code and translate every `msgstr`. Add it to `FILES` in [`src/lang.rs`](src/lang.rs) and to the choices in [`ui/settings.slint`](ui/settings.slint). `cargo test lang` lists what is missing.

## Where things are

| Folder | What |
|---|---|
| `ui/` | The window, in Slint. It only shows what the bridge gives it. |
| `src/ui_bridge/` | Between window and backend: `connect` clicks, `actions` what they do, `updates` what comes back |
| `src/view.rs`, `src/look.rs` | From stored data to what is shown. Pure functions, easy to test. |
| `src/backend/wa/` | Everything that talks to WhatsApp |
| `src/backend/demo.rs` | The same commands with made-up data |
| `src/store/` | SQLite: schema, migrations, search |
| `src/vault.rs` | Encrypts the databases on disk |
| `src/net.rs`, `src/unfurl.rs`, `src/map.rs` | Connections other than WhatsApp's; link previews; the map |
| `src/ai.rs`, `src/update.rs` | Translation and summaries; looking for a new version and installing it |
| `src/older.rs`, `src/plain.rs`, `scripts/build.ps1` | The program for Windows 7 to 8.1 and 32-bit PCs, and what it does without newer Windows |
| `src/sticker.rs`, `src/camera.rs`, `src/place.rs` | Stickers, photos from the camera, places |

A new feature usually needs a `Command` and a `UiUpdate` in `src/model.rs`, both backends, and a test.

## Rules that do not bend

- No server of ours, no analytics, no crash reports. Nothing leaves the PC except to WhatsApp, to Google when the user asks for a translation, summary or transcript, to GitHub to ask for the newest version, to OpenStreetMap while the user chooses a place, and to the page of a link that the user writes, for its preview.
- Ask before the first use of camera, location or microphone.
- Never log message text, phone numbers, QR codes or keys.
- No bulk or automatic messages.
- No code, icons, sounds or texts copied from WhatsApp.
- Keep it light: measure with `bench\measure.ps1` before and after adding a library.
- Change a released migration in `src/store/schema.rs` never; add a new one.

By contributing you agree that your work is published under [GPL-3.0](LICENSE).
