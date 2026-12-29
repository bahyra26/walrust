# Linux

[Back to the README](../README.md)

The Linux port is new and has had far less use than the Windows version.

```bash
make deps       # build tools, ffmpeg and poppler (uses sudo apt)
make demo       # made-up chats, no account or network
make package    # dist/*.deb and dist/*.AppImage
sudo apt install ./dist/walrust_*.deb
```

Needs [Rust](https://rustup.rs) 1.95 or newer. A package starts only on systems whose C library is at least as new as that of the machine that built it, so build on the oldest release you want to support.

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
- Video calls use [OpenH264](https://github.com/cisco/openh264), compiled from source. Cisco's patent licence covers only the binaries Cisco ships, which matters if you hand packages to others.
- The tray icon on GNOME needs the AppIndicator extension, which Ubuntu has turned on.
