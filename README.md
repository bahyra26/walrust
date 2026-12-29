<p align="center"><img src="assets/logo.png" width="112" alt="Walrust logo: a cartoon walrus"></p>
<h1 align="center">Walrust</h1>
<p align="center">A small, native WhatsApp client for Windows and Linux, written in Rust.</p>
<p align="center"><a href="https://bahyra26.github.io/walrust/">Website</a> · <a href="https://github.com/bahyra26/walrust/releases/latest">Download</a> · <a href="CONTRIBUTING.md">Contributing</a> · <a href="SECURITY.md">Security</a></p>

![Walrust in light mode, showing made-up chats](docs/light.png)

WhatsApp Desktop runs the WhatsApp website inside a browser engine. Walrust draws its own window and speaks the protocol directly, so it needs a fraction of the memory.

> **Unofficial.** Walrust is not made by, or affiliated with, WhatsApp or Meta. Using an unofficial client can get an account restricted or banned. Try it with a spare number.

## Memory

| Windows 11, the same real account signed in to both, idle | Processes | Private memory | Committed memory | CPU (one core) |
|---|---:|---:|---:|---:|
| Walrust, a test build of 0.6 | 1 | 38.0 MB | 41.5 MB | 0.0% |
| WhatsApp Desktop 2.2649.103.0 | 9 | 500.5 MB | 1,255.9 MB | 0.3% |

Median of 6 readings on one PC (Ryzen 7 170, 24 GB RAM) on 27 December 2026, counting every child process. The account has about 100,000 messages, and Walrust had been opened 11 minutes before, used, and then left alone for a few minutes. Your numbers will differ.

With the sample chats of `--demo`, 0.7.2 uses 13.4 MB, about the same as 0.7.1 with 13.2 MB (private memory, median of 3 starts side by side, 29 December 2026).

**In use it takes more:** 108 to 138 MB (committed) with the same account while chats, photos and stickers were being opened. Pictures are kept for a while so that scrolling stays smooth. One minute after you leave the window most of that goes back to Windows: in this test it fell from 122 to 39 MB.

Measure them with both apps open:

```powershell
powershell -ExecutionPolicy Bypass -File bench\compare.ps1
```

### Compared with ZapFast

[ZapFast](https://github.com/crmne/zapfast) is also written in Rust and uses the same WhatsApp library. It is more mature and runs on more systems. Choose it if you need group calls or several numbers. Walrust aims to be as light as possible on Windows, with the layout of WhatsApp.

| | Walrust | ZapFast 0.22.2 |
|---|---|---|
| Idle RAM | 38.0 MB on Windows 11 (private memory) | about 200 MB on Linux (PSS) |
| Runs on | Windows | Windows, macOS, Linux |
| Windows download (zip) | 22.0 MB | 34.8 MB |
| Graphics card | not needed | OpenGL 2.1 |
| Post status, create communities | yes, communities are experimental | not yet |
| Voice and video calls | with one person, experimental | yes, groups are experimental |
| Answer messages with buttons from businesses | not yet | yes |
| Chat database | encrypted, key kept by Windows | encrypted, key kept by the system |
| Several numbers at once | not yet | yes |
| Interface languages | 3 | 18 |
| Licence | GPL-3.0 | MIT |

The two RAM figures come from different PCs, systems and ways of counting, so they are not a direct contest. What is said about ZapFast comes from its own [measurements](https://zapfast.rocks/benchmarks/) and [documentation](https://zapfast.rocks/what-is-zapfast/), read on 27 December 2026.

## What is new in 0.7.2

- Link your phone with its number and a code, if scanning the QR code does not work
- Finds its way back sooner after a long time offline or a broken network, and says why there is no connection
- Mention everyone with `@all`, see who mentioned you in the chat list, and jump to those messages
- Lock single chats: they move to a folder behind your password, and are left out of search, starred messages and notifications
- Group permissions for admins: who may write, change the group info and add people, and who asked to join. A group photo can be changed by everyone who is allowed to
- Choose the microphone, speaker and camera, also in the middle of a call. Turn voice or video calls off on this PC only
- A video call stays in sight in a small window above other apps
- Sound waves while you record, with a warning if the microphone hears nothing
- Slide from one photo to the next, by dragging or on the touchpad
- After linking your phone you see how many chats have arrived, until all of them are there
- Several accounts, one at a time: change between them from your picture at the bottom left, and the window stays where it is. Only the one in use gets messages
- The groups of a community are folded under it in the chat list
- Find a status by name and react to one with an emoji; photos, videos and voice in channels
- Type `:smile` for an emoji, copy a picture, and hear a short sound for new messages (it can be turned off)
- A first [version for Linux](#linux-debian-ubuntu), for Debian, Ubuntu and their derivatives

## What works

- Sign in by scanning a QR code
- Private and group chats, with history from your phone
- Peek at a chat without opening it: rest the pointer on it for its last messages, or Alt + click to scroll through all of it. The sender is not told
- Reply, react, mention, forward, edit and delete for everyone
- Take a photo with your camera and send it
- Photos, videos, voice messages, contacts and documents; paste or drop files into a chat. Several photos sent together are one album
- Photos, videos and PDF files open inside Walrust. Other documents, such as Word or Excel files, open in the program you have for them. Save any file where you like, or straight to Downloads
- Stickers, still or moving, with or without sound. Save the ones you like, or make your own from a photo, GIF or video
- Link previews with picture, title and description, for links you get and links you send
- Places: search, move the map or use where this PC is, with a small map in the chat
- Select several messages to copy, star, delete, forward or sum up
- Polls: create, vote with one click, see who voted for what. Events: create
- Calls: history with missed calls, favourites, and voice and video calls with one person. Walrust asks before it uses the microphone or the camera, and a video call can be answered without the camera
- Pin, archive, mute, star, block, disappearing messages, pinned messages
- Communities: see their groups, move between them, join them, create one
- Starred messages of one chat or of all, with a jump to where they were written
- Save a chat as a text file, or empty it
- Groups: create, name, photo and description, add and remove people, admins, invite links
- Info pages for people and groups, with their media, documents, links and the groups you share
- Status updates: view, answer, see who viewed yours, post text, photos and videos. Channels: follow and read
- Search in all messages or in one chat, drafts, emoji, typing and read receipts
- Profile photo, name, about and privacy settings
- Translate a message, write down a voice message, or sum up a chat with your own Google Gemini API key: the newest messages, a range of dates and times, or the messages you select
- Themes: light and dark, ten colours or any `#RRGGBB`, chat backgrounds, your own photo; share a theme as a short code
- Windows notifications for messages, reactions, missed and incoming calls; tray icon
- Everything from 80% to 150% of its size, text size, a choice of fonts, your own emoji font, and a chat list as wide as you like
- Photo quality (data saver, standard, HD) and what is downloaded without asking
- Keyboard shortcuts for most things, listed in Settings, and a search in Settings
- Says when there is no connection, and connects again by itself or when you press the button
- Tells you when a new version is out, and installs it if you want
- App lock with a password (Ctrl+L)
- Interface in Indonesian, English and Spanish

Most of these were tested with made-up chats only. Messages, history and sign-in have also been used with a real account.

**Experimental, never tried with a real account yet:** stickers with sound (older WhatsApp versions may not show them), taking a photo with the camera, creating communities and events, sending places, previews on links you send, voice and video calls with one person (use headphones, there is no echo cancellation), Meta AI, and saving contacts to your phone. Group calls ring, but have to be answered on the phone.

Of the new things in 0.7.2, changing accounts has been tried with real ones. The rest was tested with made-up chats only, and so were reconnecting and locked chats on the phone side.

**Not supported:** group calls (being worked on), several accounts connected at the same time, live locations, separate chat windows and `whatsapp:` links. Messages Walrust cannot show say to open them on your phone, and so do photos, videos and voice messages that can be viewed only once: their content is never kept here.

## Privacy

- Walrust connects from your PC straight to WhatsApp. There is no Walrust server, account, analytics or crash reporting.
- Your session, messages and files are kept in `%LOCALAPPDATA%\Walrust`. The databases with your **session and messages are encrypted** (XTS-AES-256) with a key that Windows seals for your account. A copied file or another Windows account cannot read them. Programs that run as you can still ask Windows for the key.
- **Downloaded photos, videos and documents are not encrypted**, so that other programs can open them.
- The app lock hides the window behind a password, and locked chats in the same way. It does not add encryption.
- **Calls are end-to-end encrypted**, sound and picture alike, by the same library that encrypts the messages. Walrust never records them, and the camera goes off as soon as you turn it off, hang up or close the window.
- Files of status updates are deleted when you leave the update, close Walrust, or the update ends.
- Logging out deletes the session, messages, downloaded files and API key.
- **Translate, summarise and transcribe send content to Google**, only when you press them: that message, that voice message, or the messages you chose to sum up. Senders become P1, P2 and so on, but names and numbers written inside messages stay. On the free tier Google may use the text to improve its products. Without an API key nothing is ever sent.
- The API key is stored with Windows' own encryption for your account.
- Once a day Walrust asks GitHub for the newest version. GitHub sees your IP address, as with any website, and nothing else about you. You can turn this off under Settings, About.
- Stickers you save are also saved in WhatsApp on your phone, as in the official app.
- The camera is on only while its page is open, without the microphone. A photo is a temporary file until you send it, and is deleted when Walrust closes.
- Camera, location and microphone are asked for before their first use, and can be turned off under Settings, Privacy.
- Your location is asked from Windows only when you press the button, and sent only when you press send. The map comes from OpenStreetMap, which sees your IP address and the part of the map you look at: while that page is open, and once for the small map that goes with the message. A place that others send shows the map that came with it. If there is none, Walrust asks OpenStreetMap only when you press **Show map**.
- **Peeking at a chat** (Alt + click, or resting the pointer on it) reads only what is already on your PC. Nothing is marked as read until you open the chat or say so.
- **Links you write are opened by Walrust** to get their title and picture, so that website sees your IP address. No cookies are sent. You can turn this off under Settings, Privacy. Links others send are never opened by themselves: their preview comes with the message.
- Photos are made smaller before sending, which also removes the location stored in them. Documents are sent unchanged.

## Install

| Download | For |
|---|---|
| **[walrust-setup.exe](https://github.com/bahyra26/walrust/releases/latest/download/walrust-setup.exe)** | **Every supported Windows.** The installer finds out which program fits this PC. It adds Walrust to the Start menu, needs no administrator, and can be removed like any other program |
| [walrust-windows-x64.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows-x64.zip) | 64-bit Windows 10 (1703 or newer) and 11, without installing: unzip it and open `walrust.exe` |
| [walrust-windows7-x86.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows7-x86.zip) | The same for Windows 7 SP1, 8, 8.1 and 32-bit Windows 10 |

| Windows | State |
|---|---|
| 11 | Made and tested on it |
| 10 | The automatic tests run on Windows Server 2022, its close relative. [A user reports](https://github.com/bahyra26/walrust/issues/1) that it runs well on Windows 10 |
| 7 SP1, 8, 8.1, and 32-bit | **A trial, never started on a real PC with Windows 7 yet.** Its tests run on a newer Windows with everything switched off that Windows 7 lacks |
| Vista, XP | Not possible: Rust and the window library need functions that these do not have |

What older versions of Windows lack, Walrust cannot do there: your own camera, films and PDF files inside the window (they open in another program), finding where this PC is, and notifications with text (the taskbar blinks and a sound plays instead). Voice messages play, but sound higher when sped up. Microsoft no longer closes security holes in Windows 7 and 8, so a newer one is safer for your chats.

Please [tell us](https://github.com/bahyra26/walrust/issues) how it goes on yours.

**Coming from 0.4 or older?** The first start encrypts your chats, which older versions then cannot read. There is no way back without signing in again.

### When the download is blocked

Walrust has no paid code signing certificate, so browsers and Windows do not know it yet. That is a warning about an unknown program, not a virus found in it. Do not turn off your antivirus. Instead:

[![Watch how to install Walrust safely, in one minute](docs/video/readme.jpg)](https://bahyra26.github.io/walrust/#blokir)

- **Edge or Chrome holds the download back:** open the list of downloads and choose **Keep**.
- **"Windows protected your PC":** choose **More info**, then **Run anyway**.
- **Smart App Control blocks it:** it cannot make exceptions for single programs. Use another PC, or build Walrust yourself.

To be sure you have the real file, compare its checksum with the one on the [release page](https://github.com/bahyra26/walrust/releases/latest):

```powershell
Get-FileHash walrust-windows-x64.zip   # or walrust-setup.exe
```

If your antivirus names a specific threat, do not run the file, and please [tell us](SECURITY.md).

## Linux (Debian, Ubuntu)

The Linux port is new and has had far less use than the Windows version. It was ported and tried on **Ubuntu 26.10**. It is made for Debian, Ubuntu and their derivatives on 64-bit Intel or AMD.

### Download

The releases do not carry Linux files yet. GitHub Actions builds them from the code: open the [latest build of `main`](https://github.com/bahyra26/walrust/actions/workflows/build.yml?query=branch%3Amain), sign in to GitHub, and take **walrust-linux-x86_64** under Artifacts. Unzip it, then:

```bash
sudo apt install ./walrust_*.deb
```

| System | How it is checked |
|---|---|
| Ubuntu 26.10 | Ported and tried on it; every build installs it and starts the demo |
| Debian 13, Debian 12, Ubuntu 22.04, 24.04, 26.04 | Every build installs it and starts the demo |
| Derivatives, such as Linux Mint, LMDE, Pop!_OS, MX Linux | Not tried. They should work if based on one of the releases above |

### Build it yourself

```bash
make deps       # build tools, ffmpeg and poppler (uses sudo apt)
make demo       # made-up chats, no account or network
make package    # dist/*.deb and dist/*.AppImage
sudo apt install ./dist/walrust_*.deb
```

Building needs [Rust](https://rustup.rs) 1.95 or newer. A package starts only on systems whose C library is at least as new as that of the machine that built it, so build on the oldest release you want to support.

| Needed for | Program or service | In the .deb |
|---|---|---|
| Voice messages, video, camera, calls | `ffmpeg` with PulseAudio or PipeWire | required |
| PDF files | `poppler-utils` | required |
| Keeping the key of your chats | GNOME Keyring or KWallet | recommended |
| "Use my location" | GeoClue | recommended |
| File dialogs | xdg-desktop-portal | recommended |

The AppImage does not carry these: install them yourself.

What differs from Windows:

- Chats are in `~/.local/share/Walrust`, readable only by you. Their key is in your keyring. Without a keyring it is in `~/.config/walrust/master.key`, so a copy of your whole home folder can then read the chats.
- Walrust does not update itself: install the newer .deb or AppImage.
- For another sound for new messages, put your own file in `~/.local/share/Walrust`, named `notification.ogg`, `.mp3`, `.m4a` or `.wav`.
- Video calls use [OpenH264](https://github.com/cisco/openh264), compiled from source. Cisco's patent licence covers only the binaries Cisco ships, which matters if you hand packages to others.
- The tray icon on GNOME needs the AppIndicator extension, which Ubuntu has turned on.

## Build on Windows

Needs [Rust](https://rustup.rs) 1.95 or newer and the Visual Studio C++ build tools.

```powershell
cargo build --release --locked --bin walrust   # for older Windows: scripts\build.ps1 -Older
.\target\release\walrust.exe --demo   # made-up chats, no account or network
.\target\release\walrust.exe
```

A release build takes a while; `--profile quick` is faster but makes a bigger file. Closing the window keeps Walrust in the tray: right-click the icon to quit.

## How it is built

| Part | Choice |
|---|---|
| Protocol | [whatsapp-rust](https://crates.io/crates/whatsapp-rust), pinned to one version |
| Window | [Slint](https://slint.dev) with its software renderer, which used about 8 MB in our prototype against 135 MB with the GPU one |
| Messages | SQLite with full-text search, encrypted on disk |

The window never touches the network or the database. It sends commands to a backend on another thread and gets updates back. The demo is a second backend with made-up chats, which the tests also use.

## Contributing

Walrust is open, and anybody can join in:

1. **Fork** this repository on GitHub
2. **Change the code** and look at it with `cargo run -- --demo`, which needs no WhatsApp account
3. **Open a pull request** and say what changes
4. Once it is approved and merged, **you are a contributor**

[CONTRIBUTING.md](CONTRIBUTING.md) shows each step in detail. Found a bug or have an idea? [Write it down](https://github.com/bahyra26/walrust/issues/new/choose), in English or Indonesian.

### Contributors

| Who | What |
|---|---|
| [bahyra26](https://github.com/bahyra26) | Started Walrust and looks after it |
| [cakadi190](https://github.com/cakadi190) | The Linux port and its packages, several accounts, a new look for sign-in and settings, and security fixes ([#2](https://github.com/bahyra26/walrust/pull/2)) |

Is your pull request merged? Then add yourself here.

## Licence

[GPL-3.0](LICENSE). The licences of all included libraries come with each download in `THIRD-PARTY-LICENSES.txt`.

WhatsApp is a trademark of its owner, used here only to say what Walrust connects to.
