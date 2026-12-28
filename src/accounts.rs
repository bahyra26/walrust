//! Several accounts, one at a time. Each has a folder of its own with its session, chats and
//! settings; the first is the folder Walrust always had. Changing starts Walrust again.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Where the number of the account in use is written.
const CHOSEN: &str = "account";
/// The name of an account, to tell them apart. Gone when it is signed out.
pub const NAME: &str = "account.name";
/// The phone number of an account, as it is shown. Gone when it is signed out.
pub const PHONE: &str = "account.phone";
/// The photo of an account, small. Gone when it is signed out.
pub const PHOTO: &str = "account.photo";
const FOLDER: &str = "account-";

/// Unset in the demo and the tests, which have no accounts.
static ROOT: OnceLock<PathBuf> = OnceLock::new();

pub struct Account {
    pub id: u32,
    /// Empty while it is not linked.
    pub name: String,
    /// Empty until the account was used once.
    pub number: String,
    /// A JPEG; empty without one, or until the account was used once.
    pub photo: Vec<u8>,
    pub current: bool,
}

/// Takes the folder of Walrust and returns that of the account in use.
pub fn start(root: PathBuf) -> PathBuf {
    let root = ROOT.get_or_init(|| root);
    repair(root);
    bring_back_names(root);
    folder(root, current(root))
}

/// An earlier build kept the session in the file that is meant for the name. Moves it back,
/// so that nobody has to link again.
fn repair(root: &Path) {
    for id in std::iter::once(0).chain(others(root)) {
        let folder = folder(root, id);
        let wrong = folder.join(NAME);
        // A name is a few letters; a database is pages of them.
        let database = std::fs::metadata(&wrong).is_ok_and(|m| m.len() >= 4096);
        let session = folder.join("session.db");
        if !database || session.exists() || std::fs::rename(&wrong, &session).is_err() {
            continue;
        }
        for end in ["-wal", "-shm"] {
            let _ = std::fs::rename(
                folder.join(format!("{NAME}{end}")),
                folder.join(format!("session.db{end}")),
            );
        }
        // The first account was linked before there were several. Without a name it could
        // not be chosen; the real one is written as soon as it is used.
        if id == 0 {
            let _ = std::fs::write(&wrong, "Akun 1");
        }
    }
}

/// An earlier build wrote the name and number among the photos, where the menu of the
/// accounts does not look.
fn bring_back_names(root: &Path) {
    for id in std::iter::once(0).chain(others(root)) {
        let folder = folder(root, id);
        for file in [NAME, PHONE] {
            // Fails where there is nothing to move.
            let _ = std::fs::rename(folder.join("media").join(file), folder.join(file));
        }
    }
}

fn folder(root: &Path, id: u32) -> PathBuf {
    match id {
        0 => root.to_owned(),
        n => root.join(format!("{FOLDER}{n}")),
    }
}

fn current(root: &Path) -> u32 {
    let chosen = std::fs::read_to_string(root.join(CHOSEN)).ok();
    let chosen = chosen.and_then(|c| c.trim().parse().ok()).unwrap_or(0);
    // A folder that is gone is no account anymore.
    if folder(root, chosen).is_dir() {
        chosen
    } else {
        0
    }
}

fn name(root: &Path, id: u32) -> String {
    written(root, id, NAME)
}

fn written(root: &Path, id: u32, file: &str) -> String {
    let name = std::fs::read_to_string(folder(root, id).join(file));
    name.map(|n| n.trim().to_string()).unwrap_or_default()
}

fn others(root: &Path) -> Vec<u32> {
    let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
    let mut ids: Vec<u32> = entries
        .filter_map(|e| e.file_name().to_str()?.strip_prefix(FOLDER)?.parse().ok())
        .collect();
    ids.sort_unstable();
    ids
}

/// The accounts that are linked, and the one in use.
pub fn list() -> Vec<Account> {
    let Some(root) = ROOT.get() else {
        return vec![];
    };
    let used = current(root);
    let all = std::iter::once(0).chain(others(root));
    let account = |id| Account {
        id,
        name: name(root, id),
        number: written(root, id, PHONE),
        photo: std::fs::read(folder(root, id).join(PHOTO)).unwrap_or_default(),
        current: id == used,
    };
    all.map(account)
        .filter(|a| a.current || !a.name.is_empty())
        .collect()
}

/// The folder and number of each account that is not in use and has no photo kept yet.
pub fn without_photo() -> Vec<(PathBuf, String)> {
    let Some(root) = ROOT.get() else {
        return vec![];
    };
    let used = current(root);
    let all = std::iter::once(0).chain(others(root));
    all.filter(|&id| id != used && !folder(root, id).join(PHOTO).exists())
        .map(|id| (folder(root, id), written(root, id, PHONE)))
        .filter(|(_, number)| !number.is_empty())
        .collect()
}

/// The account that is used from the next start on.
pub fn choose(id: u32) -> std::io::Result<()> {
    let Some(root) = ROOT.get() else {
        return Ok(());
    };
    std::fs::create_dir_all(folder(root, id))?;
    std::fs::write(root.join(CHOSEN), id.to_string())
}

/// Chooses a place without an account, to link one there.
pub fn add() -> std::io::Result<()> {
    let Some(root) = ROOT.get() else {
        return Ok(());
    };
    // One that was never linked is used again.
    let taken = others(root);
    let unused = std::iter::once(0).chain(taken.iter().copied());
    let free = unused
        .filter(|&id| id != current(root))
        .find(|&id| name(root, id).is_empty());
    let next = taken.last().map_or(1, |n| n + 1);
    choose(free.unwrap_or(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_among_the_photos_is_brought_back() {
        let root = std::env::temp_dir().join(format!("walrust-names-{}", std::process::id()));
        std::fs::create_dir_all(root.join("media")).unwrap();
        std::fs::write(root.join(NAME), "Akun 1").unwrap();
        std::fs::write(root.join("media").join(NAME), "Rani").unwrap();
        bring_back_names(&root);
        assert_eq!(name(&root, 0), "Rani");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_session_in_the_place_of_the_name_is_moved_back() {
        let root = std::env::temp_dir().join(format!("walrust-repair-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(NAME), [7; 8192]).unwrap();
        std::fs::write(root.join("account.name-wal"), "wal").unwrap();
        repair(&root);
        assert_eq!(std::fs::read(root.join("session.db")).unwrap(), [7; 8192]);
        assert_eq!(std::fs::read(root.join("session.db-wal")).unwrap(), b"wal");
        assert_eq!(name(&root, 0), "Akun 1");
        // A real name stays where it is.
        repair(&root);
        assert_eq!(name(&root, 0), "Akun 1");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
