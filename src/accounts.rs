//! Several accounts, one at a time. Each has a folder of its own with its session, chats and
//! settings; the first is the folder Walrust always had. Another Walrust opens the next one.
use crate::ai::sealed;
use crate::say;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Where the number of the account in use is written.
const CHOSEN: &str = "account";
/// Where the number of the account used before that is written.
const BEFORE: &str = "account-before";
/// The [`Card`] of an account. Gone when it is signed out.
pub const CARD: &str = "account.card";
const FOLDER: &str = "account-";

/// Unset in the demo and the tests, which have no accounts.
static ROOT: OnceLock<PathBuf> = OnceLock::new();
/// Those read or written so far, by folder: opening one can mean asking the keyring.
static CARDS: Mutex<BTreeMap<PathBuf, Card>> = Mutex::new(BTreeMap::new());

/// Whose account it is, so that it can be chosen without opening its chats. On disk it is
/// encrypted as their key is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub name: String,
    /// The phone number, as it is shown.
    pub number: String,
    /// A small JPEG; empty without one.
    pub photo: Vec<u8>,
}

impl Card {
    fn read(folder: &Path) -> Option<Self> {
        let plain = sealed::open(&std::fs::read(folder.join(CARD)).ok()?).ok()?;
        let mut parts = plain.splitn(3, |b| *b == b'\n');
        let name = String::from_utf8(parts.next()?.to_vec()).ok()?;
        let number = String::from_utf8(parts.next()?.to_vec()).ok()?;
        let photo = parts.next()?.to_vec();
        Some(Self {
            name,
            number,
            photo,
        })
    }

    fn write(&self, folder: &Path) -> io::Result<()> {
        // People choose their name freely; here it is one line.
        let name = self.name.replace('\n', " ");
        let words = format!("{name}\n{}\n", self.number);
        let plain = [words.as_bytes(), &self.photo].concat();
        let sealed = sealed::seal(&plain).map_err(io::Error::other)?;
        std::fs::write(folder.join(CARD), sealed)
    }
}

/// Changes the card in this folder, and writes it if something is new.
pub fn remember(folder: &Path, change: impl FnOnce(&mut Card)) {
    let mut cards = CARDS.lock().unwrap_or_else(PoisonError::into_inner);
    let old = card_of(&mut cards, folder);
    let mut new = old.clone();
    change(&mut new);
    if new != old || !is_linked(folder) {
        // Only to tell the accounts apart; nothing depends on it.
        let _ = new.write(folder);
        cards.insert(folder.to_owned(), new);
    }
}

/// For an account that was signed out. The file goes with the rest of its data.
pub fn forget(folder: &Path) {
    let mut cards = CARDS.lock().unwrap_or_else(PoisonError::into_inner);
    cards.remove(folder);
}

fn card_of(cards: &mut BTreeMap<PathBuf, Card>, folder: &Path) -> Card {
    let known = cards.entry(folder.to_owned());
    let card = known.or_insert_with(|| Card::read(folder).unwrap_or_default());
    card.clone()
}

fn is_linked(folder: &Path) -> bool {
    folder.join(CARD).exists()
}

pub struct Account {
    pub id: u32,
    /// Empty only for the one in use, while it is not linked.
    pub name: String,
    pub number: String,
    /// A JPEG; empty without one.
    pub photo: Vec<u8>,
    pub current: bool,
}

/// Takes the folder of Walrust and returns that of the account in use.
pub fn start(root: PathBuf) -> PathBuf {
    let root = ROOT.get_or_init(|| root);
    folder(root, current(root))
}

/// The folder of Walrust, for what belongs to no account.
pub fn root() -> Option<&'static Path> {
    ROOT.get().map(PathBuf::as_path)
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

/// The first, and all that have a folder.
fn places(root: &Path) -> Vec<u32> {
    let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
    let numbered =
        entries.filter_map(|e| e.file_name().to_str()?.strip_prefix(FOLDER)?.parse().ok());
    let mut ids: Vec<u32> = numbered.chain([0]).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The account that was chosen last; 0 without any.
pub fn in_use() -> u32 {
    ROOT.get().map_or(0, |root| current(root))
}

/// The accounts that are linked, and the one in use.
pub fn list() -> Vec<Account> {
    ROOT.get().map_or(vec![], |root| listed(root))
}

fn listed(root: &Path) -> Vec<Account> {
    let used = current(root);
    let mut cards = CARDS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut accounts = vec![];
    for id in places(root) {
        let (folder, current) = (folder(root, id), id == used);
        if !current && !is_linked(&folder) {
            continue;
        }
        let card = card_of(&mut cards, &folder);
        // One whose card cannot be read must not be lost from sight.
        let name = match card.name {
            name if current || !name.is_empty() => name,
            _ if !card.number.is_empty() => card.number.clone(),
            _ => say!("Akun {number}", number = id + 1),
        };
        accounts.push(Account {
            id,
            name,
            number: card.number,
            photo: card.photo,
            current,
        });
    }
    accounts
}

/// The account that is used from the next start on.
pub fn choose(id: u32) -> io::Result<()> {
    let Some(root) = ROOT.get() else {
        return Ok(());
    };
    switch(root, id)
}

fn switch(root: &Path, id: u32) -> io::Result<()> {
    std::fs::create_dir_all(folder(root, id))?;
    let left = current(root);
    if left != id {
        std::fs::write(root.join(BEFORE), left.to_string())?;
    }
    std::fs::write(root.join(CHOSEN), id.to_string())
}

/// The account that was used before the one in use.
pub fn before() -> Option<u32> {
    ROOT.get().and_then(|root| used_before(root))
}

fn used_before(root: &Path) -> Option<u32> {
    let written = std::fs::read_to_string(root.join(BEFORE)).ok()?;
    written.trim().parse().ok()
}

/// Chooses a place without an account, to link one there.
pub fn add() -> io::Result<()> {
    ROOT.get().map_or(Ok(()), |root| choose(free(root)))
}

/// One that was never linked, or was signed out, is used again.
fn free(root: &Path) -> u32 {
    let (places, used) = (places(root), current(root));
    let unused = |id: &&u32| **id != used && !is_linked(&folder(root, **id));
    let next = places.last().map_or(1, |last| last + 1);
    places.iter().find(unused).copied().unwrap_or(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("walrust-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn the_account_used_before_is_remembered() {
        let root = root("before");
        assert_eq!(used_before(&root), None);
        switch(&root, 2).unwrap();
        switch(&root, 2).unwrap();
        assert_eq!((current(&root), used_before(&root)), (2, Some(0)));
        switch(&root, 0).unwrap();
        assert_eq!(used_before(&root), Some(2));
        assert_eq!(places(&root), [0, 2]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_card_comes_back_and_says_nothing_on_disk() {
        let root = root("card");
        let photo = b"\xff\xd8 a photo\nwith lines\n".to_vec();
        remember(&root, |card| {
            card.name = "Rani\nAyu".into();
            card.number = "+62 812-3456-7890".into();
        });
        remember(&root, |card| card.photo = photo.clone());
        let card = Card::read(&root).unwrap();
        assert_eq!(card.name, "Rani Ayu");
        assert_eq!(card.number, "+62 812-3456-7890");
        assert_eq!(card.photo, photo);
        let file = std::fs::read(root.join(CARD)).unwrap();
        for word in ["Rani", "812", "photo"] {
            assert!(!file.windows(word.len()).any(|w| w == word.as_bytes()));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn linked_accounts_are_listed_and_free_places_used_again() {
        let root = root("accounts");
        let names = |root: &Path| -> Vec<_> {
            let all = listed(root).into_iter();
            all.map(|a| (a.id, a.name, a.current)).collect()
        };
        // Not linked yet, and still the one in use.
        assert_eq!(names(&root), [(0, String::new(), true)]);
        remember(&root, |card| card.name = "Rani".into());
        assert_eq!(free(&root), 1);
        for id in [1, 2] {
            std::fs::create_dir(folder(&root, id)).unwrap();
        }
        // Damaged, but there may be an account.
        std::fs::write(folder(&root, 2).join(CARD), "?").unwrap();
        std::fs::write(root.join(CHOSEN), "2").unwrap();
        assert_eq!(free(&root), 1);
        std::fs::write(root.join(CHOSEN), "0").unwrap();
        let (first, last) = ((0, "Rani".into(), true), (2, "Akun 3".into(), false));
        assert_eq!(names(&root), [first, last]);
        // Its folder is gone.
        std::fs::write(root.join(CHOSEN), "7").unwrap();
        assert_eq!(current(&root), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
