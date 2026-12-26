<p align="center"><img src="assets/logo.png" width="112" alt="Walrust logo: a cartoon walrus"></p>
<h1 align="center">Walrust</h1>
<p align="center">A small, native WhatsApp client for Windows, written in Rust.</p>
<p align="center"><a href="https://bahyra26.github.io/walrust/">Website</a> · <a href="CONTRIBUTING.md">Contributing</a> · <a href="SECURITY.md">Security</a></p>

![Walrust in light mode, showing made-up chats](docs/light.png)

WhatsApp Desktop runs the WhatsApp website inside a browser engine. Walrust draws its own window and speaks the protocol directly, so it needs a fraction of the memory.

> **Unofficial.** Walrust is not made by, or affiliated with, WhatsApp or Meta. Using an unofficial client can get an account restricted or banned. Try it with a spare number.

## Memory

| Windows 11, both apps open and idle | Processes | Private memory | Committed memory |
|---|---:|---:|---:|
| Walrust 0.1 (test build) | 1 | 18.7 MB | 20.4 MB |
| WhatsApp Desktop 2.2649.103.0 | 10 | 627.3 MB | 1,194.0 MB |

Median of 5 readings, taken before the 0.2 redesign, on one PC (Ryzen 7 170, 24 GB RAM), counting every child process. The two apps were not set to the same chats or window size, so read it as an indication, not a controlled test. Measure your own with both apps open:

```powershell
powershell -ExecutionPolicy Bypass -File bench\compare.ps1
```

## What works

- Sign in by scanning a QR code
- Private and group chats, with history from your phone
- Reply, react, mention, forward, edit and delete for everyone
- Photos, videos, voice messages, stickers, contacts and documents; paste or drop files into a chat
- Select several messages to copy, star, delete or forward them
- Polls: create, vote, see the results
- Pin, archive, mute, star, block, disappearing messages, pinned messages
- Groups: create, name, photo and description, add and remove people, admins, invite links
- Status updates: view, answer, post text and photos. Channels: follow and read
- Search in all messages or in one chat, drafts, emoji, typing and read receipts
- Profile photo, name, about and privacy settings
- Translate a message or sum up a chat with your own Google Gemini API key
- Themes: light and dark, ten colours or any `#RRGGBB`, chat backgrounds, your own photo; share a theme as a short code
- Windows notifications, tray icon, text size

Most of these were tested with made-up chats only. Messages, history and sign-in have also been used with a real account.

The interface is in Indonesian for now.

**Not supported:** calls, communities, creating events, sending locations, pictures in channels, chat lock, separate chat windows and `whatsapp:` links. Messages Walrust cannot show say to open them on your phone.

## Privacy

- Walrust connects from your PC straight to WhatsApp. There is no Walrust server, account, analytics or crash reporting.
- Your session, messages and files are kept in `%LOCALAPPDATA%\Walrust`. They are **not encrypted** by Walrust, so anyone who can use your Windows account can read them.
- Logging out deletes the session, messages, downloaded files and API key.
- **Translate and summarise send text to Google**, only when you press them: that message, or the newest messages of that chat. Senders become P1, P2 and so on, but names and numbers written inside messages stay. On the free tier Google may use the text to improve its products. Without an API key nothing is ever sent.
- The API key is stored with Windows' own encryption for your account.
- Photos are made smaller before sending, which also removes the location stored in them. Documents are sent unchanged.

## Build

Needs [Rust](https://rustup.rs) 1.95 or newer and the Visual Studio C++ build tools.

```powershell
cargo build --release --locked --bin walrust
.\target\release\walrust.exe --demo   # made-up chats, no account or network
.\target\release\walrust.exe
```

A release build takes a while; `--profile quick` is faster but makes a bigger file. Closing the window keeps Walrust in the tray: right-click the icon to quit.

## How it is built

| Part | Choice |
|---|---|
| Protocol | [whatsapp-rust](https://crates.io/crates/whatsapp-rust), pinned to one version |
| Window | [Slint](https://slint.dev) with its software renderer, which used about 8 MB in our prototype against 135 MB with the GPU one |
| Messages | SQLite with full-text search |

The window never touches the network or the database. It sends commands to a backend on another thread and gets updates back. The demo is a second backend with made-up chats, which the tests also use.

## Contributing

Themes, fixes and translations are welcome. A new colour is one line of code: see [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

[GPL-3.0](LICENSE). The licences of all included libraries come with each download in `THIRD-PARTY-LICENSES.txt`.

WhatsApp is a trademark of its owner, used here only to say what Walrust connects to.
