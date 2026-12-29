# Windows

[Back to the README](../README.md)

| Download | For |
|---|---|
| **[walrust-setup.exe](https://github.com/bahyra26/walrust/releases/latest/download/walrust-setup.exe)** | **Every supported Windows.** The installer finds out which program fits this PC. It adds Walrust to the Start menu, needs no administrator, and can be removed like any other program |
| [walrust-windows-x64.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows-x64.zip) | 64-bit Windows 10 (1703 or newer) and 11, without installing: unzip it and open `walrust.exe` |
| [walrust-windows7-x86.zip](https://github.com/bahyra26/walrust/releases/latest/download/walrust-windows7-x86.zip) | The same for Windows 7 SP1, 8, 8.1 and 32-bit Windows 10 |

## Which Windows

| Windows | State |
|---|---|
| 11 | Made and tested on it |
| 10 | The automatic tests run on Windows Server 2022, its close relative. [A user reports](https://github.com/bahyra26/walrust/issues/1) that it runs well on Windows 10 |
| 7 SP1, 8, 8.1, and 32-bit | **A trial, never started on a real PC with Windows 7 yet.** Its tests run on a newer Windows with everything switched off that Windows 7 lacks |
| Vista, XP | Not possible: Rust and the window library need functions that these do not have |

What older versions of Windows lack, Walrust cannot do there: your own camera, films and PDF files inside the window (they open in another program), finding where this PC is, and notifications with text (the taskbar blinks and a sound plays instead). Voice messages play, but sound higher when sped up. Microsoft no longer closes security holes in Windows 7 and 8, so a newer one is safer for your chats.

Please [tell us](https://github.com/bahyra26/walrust/issues) how it goes on yours.

**Coming from 0.4 or older?** The first start encrypts your chats, which older versions then cannot read. There is no way back without signing in again.

## When the download is blocked

Walrust has no paid code signing certificate, so browsers and Windows do not know it yet. That is a warning about an unknown program, not a virus found in it. Do not turn off your antivirus. Instead:

[![Watch how to install Walrust safely, in one minute](../docs/video/readme.jpg)](https://bahyra26.github.io/walrust/#blokir)

- **Edge or Chrome holds the download back:** open the list of downloads and choose **Keep**.
- **"Windows protected your PC":** choose **More info**, then **Run anyway**.
- **Smart App Control blocks it:** it cannot make exceptions for single programs. Use another PC, or build Walrust yourself.

To be sure you have the real file, compare its checksum with the one on the [release page](https://github.com/bahyra26/walrust/releases/latest):

```powershell
Get-FileHash walrust-windows-x64.zip   # or walrust-setup.exe
```

If your antivirus names a specific threat, do not run the file, and please [tell us](../SECURITY.md).

## Build it yourself

Needs [Rust](https://rustup.rs) 1.95 or newer and the Visual Studio C++ build tools.

```powershell
cargo build --release --locked --bin walrust   # for older Windows: scripts\build.ps1 -Older
.\target\release\walrust.exe --demo   # made-up chats, no account or network
.\target\release\walrust.exe
```

A release build takes a while; `--profile quick` is faster but makes a bigger file. Closing the window keeps Walrust in the tray: right-click the icon to quit.
