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
| Showing your screen in a call, under Wayland | GStreamer (`gstreamer1.0-tools`, `gstreamer1.0-pipewire`) and xdg-desktop-portal | recommended |

The AppImage does not carry these: install them yourself.

What differs from Windows:

- Chats are in `~/.local/share/Walrust`, readable only by you. Their key is in your keyring. Without a keyring it is in `~/.config/walrust/master.key`, so a copy of your whole home folder can then read the chats.
- Walrust does not update itself: install the newer .deb or AppImage.
- Your screen can be shown in calls with one person too. Under Wayland the desktop asks which screen or window.
- To take files dragged onto the window, Walrust runs through XWayland. `WALRUST_WAYLAND=1` keeps Wayland, without dragging files in.
- For another sound for new messages, put your own file in `~/.local/share/Walrust`, named `notification.ogg`, `.mp3`, `.m4a` or `.wav`.
- Video calls use [OpenH264](https://github.com/cisco/openh264), compiled from source. Cisco's patent licence covers only the binaries Cisco ships, which matters if you hand packages to others.
- The tray icon on GNOME needs the AppIndicator extension, which Ubuntu has turned on.

## Check a download

Releases carry `SHA256SUMS`, a GPG signature (`.asc`) for it and for each package, and the
public key `walrust-linux.asc`. With the files in one folder:

```sh
gpg --import walrust-linux.asc
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
```

A key that comes with the download only proves that the files belong together. Compare its
fingerprint (`gpg --fingerprint`) with one you got from the publisher by another way.

