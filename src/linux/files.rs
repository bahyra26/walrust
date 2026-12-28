//! The download folder, and showing a file in the file manager.
use crate::tool;
use std::io;
use std::path::{Path, PathBuf};

pub fn downloads() -> Option<PathBuf> {
    let mut ask = tool::quiet("xdg-user-dir");
    ask.arg("DOWNLOAD");
    let told = tool::output(ask)
        .ok()
        .and_then(|o| String::from_utf8(o).ok());
    // It answers with the home folder if none is set.
    let told = told.map(|t| PathBuf::from(t.trim()));
    let folder = told
        .filter(|t| Some(t) != tool::home().as_ref())
        .or_else(|| Some(tool::home()?.join("Downloads")))?;
    folder.is_dir().then_some(folder)
}

/// Marks the file in the file manager, or at least opens its folder. The file itself is
/// never opened.
pub fn reveal(path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    if show_items(&path).is_ok() {
        return Ok(());
    }
    let folder = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    open::that_detached(folder)
}

fn show_items(path: &Path) -> zbus::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let mut address = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            address.push(char::from(byte));
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    zbus::blocking::Connection::session()?.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowItems",
        &(vec![address], ""),
    )?;
    Ok(())
}
