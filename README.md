<p align="center"><img src="assets/logo.png" width="112" alt="Walrust logo: a cartoon walrus"></p>
<h1 align="center">Walrust</h1>
<p align="center">A small, native WhatsApp client for Windows, written in Rust.</p>
<p align="center"><a href="https://bahyra26.github.io/walrust/">Website</a> · <a href="https://github.com/bahyra26/walrust/releases/latest">Download</a> · <a href="CONTRIBUTING.md">Contributing</a> · <a href="SECURITY.md">Security</a></p>

![Walrust in light mode, showing made-up chats](docs/light.png)

WhatsApp Desktop runs the WhatsApp website inside a browser engine. Walrust draws its own window and speaks the protocol directly, so it needs a fraction of the memory.

> **Unofficial.** Walrust is not made by, or affiliated with, WhatsApp or Meta. Using an unofficial client can get an account restricted or banned. Try it with a spare number.

## Memory

| Windows 11, both windows visible, same size, idle | Processes | Private memory | Committed memory | CPU (one core) |
|---|---:|---:|---:|---:|
| Walrust 0.3, sample chats | 1 | 11.4 MB | 12.4 MB | 0.0% |
| WhatsApp Desktop 2.2649.103.0, a real account | 8 | 714.5 MB | 1,349.6 MB | 2.5% |

Median of 8 readings on one PC (Ryzen 7 170, 24 GB RAM), counting every child process. Walrust 0.4, measured on its own in its usual window size, used 11.6 MB, and 11.4 MB while connected to WhatsApp and waiting for the QR code. The chats were not the same in both apps, and Walrust grows with a real account: an early test build signed in to one used 18.7 MB. Measure your own with both apps open:

```powershell
powershell -ExecutionPolicy Bypass -File bench\compare.ps1
```

## What works

- Sign in by scanning a QR code
- Private and group chats, with history from your phone
- Reply, react, mention, forward, edit and delete for everyone
- Take a photo with your camera and send it
- Photos, videos, voice messages, contacts and documents; paste or drop files into a chat
- Stickers, still or moving, with or without sound. Save the ones you like, or make your own from a photo, GIF or video
- Places: send where this PC is, or a Google Maps link or coordinates
- Select several messages to copy, star, delete or forward them
- Polls: create, vote with one click, see who voted for what
- Pin, archive, mute, star, block, disappearing messages, pinned messages
- Communities: see their groups, join them, create one
- Groups: create, name, photo and description, add and remove people, admins, invite links
- Info pages for people and groups, with their media, documents and links
- Status updates: view, answer, see who viewed yours, post text, photos and videos. Channels: follow and read
- Search in all messages or in one chat, drafts, emoji, typing and read receipts
- Profile photo, name, about and privacy settings
- Translate a message or sum up a chat with your own Google Gemini API key
- Themes: light and dark, ten colours or any `#RRGGBB`, chat backgrounds, your own photo; share a theme as a short code
- Windows notifications for messages, reactions, missed and incoming calls; tray icon
- Text size, a choice of fonts, your own emoji font, and a chat list as wide as you like
- Tells you when a new version is out, and installs it if you want
- App lock with a password (Ctrl+L)
- Interface in Indonesian, English and Spanish

Most of these were tested with made-up chats only. Messages, history and sign-in have also been used with a real account.

**Experimental, never tried with a real account yet:** stickers with sound (older WhatsApp versions may not show them), taking a photo with the camera, creating communities, sending places, voice calls with one person (use headphones, there is no echo cancellation), Meta AI, and saving contacts to your phone. Video and group calls ring, but have to be answered on the phone.

**Not supported:** video calls, creating events, live locations, pictures in channels, locking single chats, separate chat windows and `whatsapp:` links. Messages Walrust cannot show say to open them on your phone.

## Privacy

- Walrust connects from your PC straight to WhatsApp. There is no Walrust server, account, analytics or crash reporting.
- Your session, messages and files are kept in `%LOCALAPPDATA%\Walrust`. They are **not encrypted** by Walrust, so anyone who can use your Windows account can read them.
- The app lock hides the window behind a password. It does not encrypt those files.
- Logging out deletes the session, messages, downloaded files and API key.
- **Translate and summarise send text to Google**, only when you press them: that message, or the newest messages of that chat. Senders become P1, P2 and so on, but names and numbers written inside messages stay. On the free tier Google may use the text to improve its products. Without an API key nothing is ever sent.
- The API key is stored with Windows' own encryption for your account.
- Once a day Walrust asks GitHub for the newest version. GitHub sees your IP address, as with any website, and nothing else about you. You can turn this off under Settings, About.
- Stickers you save are also saved in WhatsApp on your phone, as in the official app.
- The camera is on only while its page is open, without the microphone. A photo is a temporary file until you send it, and is deleted when Walrust closes.
- Your location is asked from Windows only when you press the button, and sent only when you press send. No map is loaded.
- Photos are made smaller before sending, which also removes the location stored in them. Documents are sent unchanged.

## Install

Download [walrust-windows-x64.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows-x64.zip), unzip it and open `walrust.exe`. Made for 64-bit Windows 11; not tested on Windows 10.

### When the download is blocked

Walrust has no paid code signing certificate, so browsers and Windows do not know it yet. That is a warning about an unknown program, not a virus found in it. Do not turn off your antivirus. Instead:

- **Edge or Chrome holds the download back:** open the list of downloads and choose **Keep**.
- **"Windows protected your PC":** choose **More info**, then **Run anyway**.
- **Smart App Control blocks it:** it cannot make exceptions for single programs. Use another PC, or build Walrust yourself.

To be sure you have the real file, compare its checksum with the one on the [release page](https://github.com/bahyra26/walrust/releases/latest):

```powershell
Get-FileHash walrust-windows-x64.zip
```

If your antivirus names a specific threat, do not run the file, and please [tell us](SECURITY.md).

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
