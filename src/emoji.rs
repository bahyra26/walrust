//! The emoji to pick from, and the font that draws them.
use crate::lang::t;
use crate::say;
use emojis::{Emoji, Group};
use slint::fontique_012::{fontique, shared_collection};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How many are next to each other in the window.
pub const ACROSS: usize = 9;

/// The tabs after the first, which holds those used last.
const GROUPS: [Group; 9] = [
    Group::SmileysAndEmotion,
    Group::PeopleAndBody,
    Group::AnimalsAndNature,
    Group::FoodAndDrink,
    Group::Activities,
    Group::TravelAndPlaces,
    Group::Objects,
    Group::Symbols,
    Group::Flags,
];

/// Windows draws newer ones as empty boxes, and this one in black and white.
fn is_known(emoji: &Emoji) -> bool {
    let version = emoji.emoji_version();
    emoji.as_str() != "☺️" && (version.major(), version.minor()) <= (15, 0)
}

fn words(emoji: &Emoji) -> &'static str {
    let found = WORDS.iter().find(|w| w.0 == emoji.as_str());
    found.map_or("", |w| w.1)
}

/// A `:code` that ends at `cursor`, from its colon on; `true` if a second colon closes it.
pub fn code_at(text: &str, cursor: usize) -> Option<(std::ops::Range<usize>, bool)> {
    let before = text.get(..cursor)?;
    let (word, closed) = match before.strip_suffix(':') {
        Some(word) => (word, true),
        None => (before, false),
    };
    let colon = word.rfind(':')?;
    let code = &word[colon + 1..];
    let named = |c: char| c.is_ascii_alphanumeric() || "_+-".contains(c);
    // Not in the middle of a word, as in "jam 10:30".
    let alone = word[..colon]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    (alone && code.len() >= 2 && code.chars().all(named)).then_some((colon..cursor, closed))
}

/// The emoji to offer for a code: that of this name first.
pub fn for_code(code: &str) -> Vec<&'static str> {
    let code = code.to_ascii_lowercase();
    let exact = emojis::get_by_shortcode(&code).filter(|e| is_known(e));
    let begins = emojis::iter()
        .filter(|e| is_known(e) && e.shortcodes().any(|name| name.starts_with(&code)));
    let mut found: Vec<&'static str> = vec![];
    let words = search(&code.replace('_', " "));
    for emoji in exact
        .into_iter()
        .chain(begins)
        .map(Emoji::as_str)
        .chain(words)
    {
        if !found.contains(&emoji) {
            found.push(emoji);
        }
        if found.len() == 8 {
            break;
        }
    }
    found
}

/// What stands for a code that was just closed with its second colon.
pub fn closed_code(text: &str, cursor: usize) -> Option<&'static str> {
    let (range, closed) = code_at(text, cursor)?;
    let name = text.get(range)?.trim_matches(':').to_ascii_lowercase();
    let emoji = closed.then(|| emojis::get_by_shortcode(&name))??;
    is_known(emoji).then(|| emoji.as_str())
}

/// Those with a word that starts with each word of `query`.
fn search(query: &str) -> Vec<&'static str> {
    let query = query.trim().to_lowercase();
    let starts = |text: &str, asked: &str| {
        let mut words = text.split([' ', '-', '_', ':']);
        words.any(|w| w.to_lowercase().starts_with(asked))
    };
    let matches = |emoji: &&'static Emoji| {
        let names = || emoji.shortcodes().chain([emoji.name(), words(emoji)]);
        query == emoji.as_str()
            || query
                .split_whitespace()
                .all(|asked| names().any(|name| starts(name, asked)))
    };
    let all = emojis::iter().filter(|e| is_known(e));
    // The words of this app come first: they are what most people mean.
    let (mut own, others): (Vec<_>, Vec<_>) = all.filter(matches).partition(|e| {
        query
            .split_whitespace()
            .all(|asked| starts(words(e), asked))
    });
    own.extend(others);
    own.into_iter().map(Emoji::as_str).collect()
}

/// Rows of what `query` finds, or else of a tab: 0 for those used last, then [`GROUPS`].
pub fn rows(query: &str, tab: usize, used: &[String]) -> Vec<Vec<String>> {
    let shown: Vec<String> = if !query.trim().is_empty() {
        search(query).into_iter().map(String::from).collect()
    } else if let Some(group) = tab.checked_sub(1).and_then(|i| GROUPS.get(i)) {
        let all = group.emojis().filter(|e| is_known(e));
        all.map(|e| e.as_str().into()).collect()
    } else {
        used.to_vec()
    };
    shown.chunks(ACROSS).map(<[_]>::to_vec).collect()
}

/// Larger than any emoji font there is.
const LARGEST: u64 = 400 << 20;

/// Whether a font, or the first one of a collection, has this table.
fn has_table(font: &[u8], tag: &[u8; 4]) -> bool {
    let number = |at: usize, bytes: usize| -> Option<usize> {
        let found = font.get(at..at.checked_add(bytes)?)?;
        Some(found.iter().fold(0, |n, b| n << 8 | usize::from(*b)))
    };
    let start = match font.starts_with(b"ttcf") {
        true => number(12, 4),
        false => Some(0),
    };
    let Some((start, count)) = start.and_then(|s| Some((s, number(s.checked_add(4)?, 2)?))) else {
        return false;
    };
    (0..count).any(|i| {
        font.get(start + 12 + i * 16..)
            .is_some_and(|t| t.starts_with(tag))
    })
}

/// Read by Windows only where it is needed: these files are large.
fn mapped(path: &Path) -> std::io::Result<memmap2::Mmap> {
    let file = std::fs::File::open(path)?;
    // SAFETY: Windows refuses to shorten a mapped file, and only we write to our folder.
    unsafe { memmap2::Mmap::map(&file) }
}

fn draws_emoji(font: memmap2::Mmap) -> bool {
    let pictures = [b"sbix", b"CBDT", b"COLR"];
    if !pictures.iter().any(|t| has_table(&font, t)) {
        return false;
    }
    let mut fonts = fontique::Collection::new(fontique::CollectionOptions {
        shared: false,
        system_fonts: false,
    });
    let found = fonts.register_fonts(fontique::Blob::new(Arc::new(font)), None);
    !found.is_empty()
}

/// Apple's emoji font, if the user has it among the fonts or downloads of this PC. Apple
/// does not let others hand it out, so Walrust cannot bring it.
#[cfg(windows)]
pub fn apple_font() -> Option<PathBuf> {
    let place = |name: &str, below: &str| std::env::var_os(name).map(|v| Path::new(&v).join(below));
    let places = [
        place("LOCALAPPDATA", r"Microsoft\Windows\Fonts"),
        place("WINDIR", "Fonts"),
        place("USERPROFILE", "Downloads"),
    ];
    places.iter().flatten().find_map(|p| apple_font_in(p))
}

#[cfg(target_os = "linux")]
pub fn apple_font() -> Option<PathBuf> {
    let home = crate::tool::home()?;
    let places = [
        crate::tool::base("XDG_DATA_HOME", ".local/share").map(|d| d.join("fonts")),
        Some(home.join(".fonts")),
        crate::media::downloads(),
    ];
    places.iter().flatten().find_map(|p| apple_font_in(p))
}

/// The emoji of the system.
const OWN_EMOJI: &str = if cfg!(windows) {
    "Segoe UI Emoji"
} else {
    "Noto Color Emoji"
};

fn apple_font_in(folder: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(folder).ok()?.flatten();
    files.map(|f| f.path()).find(|path| {
        let name = crate::media::file_name(path).to_lowercase();
        let font = ["ttf", "ttc", "otf"].contains(&crate::media::extension(&name).as_str());
        font && name.contains("apple")
            && name.contains("emoji")
            && mapped(path).is_ok_and(draws_emoji)
    })
}

/// Copies a font with emoji to `kept`, or tells why not.
pub fn keep_font(from: &Path, kept: &Path) -> Result<(), String> {
    let odd = || t("File ini bukan font emoji berwarna yang bisa dipakai.").to_string();
    let failed = |e: std::io::Error| say!("Font tidak bisa disimpan: {e}", e);
    let size = std::fs::metadata(from).map_err(failed)?.len();
    if size == 0 || size > LARGEST || !draws_emoji(mapped(from).map_err(failed)?) {
        return Err(odd());
    }
    // The one before can be in use, so it is only moved out of the way.
    let old = kept.with_extension("old");
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::rename(kept, &old);
    std::fs::copy(from, kept).map_err(failed)?;
    let _ = std::fs::remove_file(&old);
    Ok(())
}

/// Fonts for words come before the one for emoji, and some of them, such as DejaVu Sans,
/// have black and white drawings of emoji. So it goes right after the first of them.
fn before_other_fonts(fonts: &mut fontique::Collection, emoji: fontique::FamilyId) {
    use fontique::GenericFamily::{SansSerif, SystemUi};
    for generic in [SystemUi, SansSerif] {
        let mut families: Vec<_> = fonts.generic_families(generic).collect();
        families.retain(|f| *f != emoji);
        families.insert(families.len().min(1), emoji);
        fonts.set_generic_families(generic, families.into_iter());
    }
}

/// Draws emoji with this font from now on, or with that of the system again. Only on the
/// thread of the window.
pub fn use_font(font: Option<&Path>) -> bool {
    let mut fonts = shared_collection();
    let family = match font {
        Some(path) => mapped(path).ok().and_then(|font| {
            let found = fonts.register_fonts(fontique::Blob::new(Arc::new(font)), None);
            found.first().map(|f| f.0)
        }),
        None => fonts.family_id(OWN_EMOJI),
    };
    if let Some(family) = family {
        fonts.set_generic_families(fontique::GenericFamily::Emoji, [family].into_iter());
        if cfg!(target_os = "linux") {
            before_other_fonts(&mut fonts, family);
        }
    }
    family.is_some()
}

/// Windows names a single font for the characters of Chinese and Japanese, often a Japanese
/// one, and what that lacks was left out. The Chinese ones that come with Windows fill it up,
/// or go before it if the window speaks Chinese. Only on the thread of the window.
#[cfg(windows)]
pub fn read_chinese(first: bool) {
    let mut fonts = shared_collection();
    let names = [
        "Microsoft JhengHei UI",
        "Microsoft JhengHei",
        "Microsoft YaHei UI",
        "Microsoft YaHei",
    ];
    let names = names.iter().filter_map(|name| fonts.family_id(name));
    let chinese: Vec<_> = names.collect();
    let characters = fontique::Script::from_bytes(*b"Hani");
    let others = fonts.fallback_families(characters);
    let others: Vec<_> = others.filter(|f| !chinese.contains(f)).collect();
    let order = match first {
        true => [chinese, others],
        false => [others, chinese],
    };
    fonts.set_fallbacks(characters, order.into_iter().flatten());
}

/// What people here look for them by. The library knows only English.
const WORDS: &[(&str, &str)] = &[
    ("😀", "senyum senang"),
    ("😃", "senang gembira"),
    ("😄", "tertawa senang"),
    ("😁", "nyengir"),
    ("😆", "ngakak tertawa"),
    ("😅", "keringat lega"),
    ("🤣", "ngakak guling"),
    ("😂", "ngakak tertawa nangis"),
    ("🙂", "senyum"),
    ("🙃", "terbalik"),
    ("😉", "kedip"),
    ("😊", "senyum malu"),
    ("😇", "malaikat baik"),
    ("🥰", "sayang cinta"),
    ("😍", "suka cinta"),
    ("🤩", "kagum bintang"),
    ("😘", "cium"),
    ("😗", "cium"),
    ("😚", "cium"),
    ("😙", "cium"),
    ("🥲", "haru sedih"),
    ("😋", "enak lezat"),
    ("😛", "melet"),
    ("😜", "melet kedip"),
    ("🤪", "gila konyol"),
    ("😝", "melet"),
    ("🤑", "uang kaya"),
    ("🤗", "peluk"),
    ("🤭", "ups malu"),
    ("🤫", "diam rahasia"),
    ("🤔", "mikir bingung"),
    ("🤐", "diam kunci"),
    ("🤨", "curiga"),
    ("😐", "datar"),
    ("😑", "datar"),
    ("😶", "diam"),
    ("😏", "sinis"),
    ("😒", "bete malas"),
    ("🙄", "malas"),
    ("😬", "kikuk"),
    ("🤥", "bohong"),
    ("😌", "lega tenang"),
    ("😔", "sedih murung"),
    ("😪", "ngantuk"),
    ("🤤", "ngiler"),
    ("😴", "tidur"),
    ("😷", "sakit masker"),
    ("🤒", "demam sakit"),
    ("🤕", "luka sakit"),
    ("🤢", "mual"),
    ("🤮", "muntah"),
    ("🤧", "pilek bersin"),
    ("🥵", "panas gerah"),
    ("🥶", "dingin beku"),
    ("🥴", "pusing"),
    ("😵", "pusing"),
    ("🤯", "kaget meledak"),
    ("🤠", "koboi"),
    ("🥳", "pesta ulang tahun"),
    ("😎", "keren kacamata"),
    ("🤓", "kutu buku"),
    ("🧐", "teliti"),
    ("😕", "bingung"),
    ("😟", "khawatir"),
    ("🙁", "sedih"),
    ("☹️", "sedih"),
    ("😮", "kaget"),
    ("😯", "kaget"),
    ("😲", "kaget"),
    ("😳", "malu kaget"),
    ("🥺", "memohon"),
    ("😦", "kaget"),
    ("😧", "cemas"),
    ("😨", "takut"),
    ("😰", "cemas"),
    ("😥", "sedih"),
    ("😢", "nangis sedih"),
    ("😭", "nangis"),
    ("😱", "takut teriak"),
    ("😖", "kesal"),
    ("😣", "menahan"),
    ("😞", "kecewa"),
    ("😓", "lelah"),
    ("😩", "capek lelah"),
    ("😫", "capek lelah"),
    ("🥱", "bosan ngantuk"),
    ("😤", "kesal"),
    ("😡", "marah"),
    ("😠", "marah"),
    ("🤬", "marah kasar"),
    ("😈", "setan nakal"),
    ("💀", "mati tengkorak"),
    ("💩", "tai"),
    ("🤡", "badut"),
    ("👻", "hantu"),
    ("👽", "alien"),
    ("🤖", "robot"),
    ("😺", "kucing"),
    ("🙈", "malu monyet"),
    ("🙉", "monyet"),
    ("🙊", "monyet rahasia"),
    ("👋", "halo dadah"),
    ("🤚", "tangan"),
    ("✋", "berhenti tangan"),
    ("👌", "oke"),
    ("🤏", "sedikit"),
    ("✌️", "damai"),
    ("🤞", "semoga"),
    ("🤟", "cinta"),
    ("🤘", "metal"),
    ("🤙", "telepon santai"),
    ("👈", "kiri"),
    ("👉", "kanan"),
    ("👆", "atas"),
    ("👇", "bawah"),
    ("☝️", "satu"),
    ("👍", "oke bagus jempol"),
    ("👎", "jelek"),
    ("✊", "semangat"),
    ("👊", "tinju"),
    ("👏", "tepuk hebat"),
    ("🙌", "hore"),
    ("👐", "tangan"),
    ("🤲", "doa"),
    ("🤝", "salaman setuju"),
    ("🙏", "terima kasih maaf mohon doa"),
    ("✍️", "tulis"),
    ("💅", "kuku"),
    ("🤳", "selfie"),
    ("💪", "kuat semangat"),
    ("👀", "lihat mata"),
    ("🧠", "otak"),
    ("🫶", "cinta hati"),
    ("🤦", "tepuk jidat"),
    ("🤷", "tidak tahu"),
    ("🙋", "angkat tangan"),
    ("🙇", "hormat maaf"),
    ("🏃", "lari"),
    ("💃", "joget"),
    ("🕺", "joget"),
    ("👶", "bayi"),
    ("👨‍👩‍👧", "keluarga"),
    ("❤️", "cinta hati"),
    ("🧡", "hati"),
    ("💛", "hati"),
    ("💚", "hati hijau"),
    ("💙", "hati biru"),
    ("💜", "hati ungu"),
    ("🖤", "hati hitam"),
    ("🤍", "hati putih"),
    ("🤎", "hati cokelat"),
    ("💔", "patah hati"),
    ("❤️‍🔥", "cinta api"),
    ("💕", "cinta"),
    ("💞", "cinta"),
    ("💖", "cinta"),
    ("💘", "cinta panah"),
    ("💯", "seratus sempurna"),
    ("💢", "marah"),
    ("💥", "ledakan"),
    ("💫", "pusing bintang"),
    ("💦", "air keringat"),
    ("💨", "cepat angin"),
    ("💤", "tidur"),
    ("🔥", "api keren"),
    ("✨", "kilau"),
    ("⭐", "bintang"),
    ("🌟", "bintang"),
    ("⚡", "petir"),
    ("☀️", "matahari cerah"),
    ("🌤️", "cerah berawan"),
    ("☁️", "awan"),
    ("🌧️", "hujan"),
    ("⛈️", "badai"),
    ("🌈", "pelangi"),
    ("❄️", "salju dingin"),
    ("🌙", "bulan malam"),
    ("🌊", "ombak laut"),
    ("🐶", "anjing"),
    ("🐱", "kucing"),
    ("🐭", "tikus"),
    ("🐰", "kelinci"),
    ("🦊", "rubah"),
    ("🐻", "beruang"),
    ("🐼", "panda"),
    ("🐯", "harimau"),
    ("🦁", "singa"),
    ("🐮", "sapi"),
    ("🐷", "babi"),
    ("🐸", "kodok"),
    ("🐵", "monyet"),
    ("🐔", "ayam"),
    ("🐧", "pinguin"),
    ("🐦", "burung"),
    ("🦋", "kupu"),
    ("🐝", "lebah"),
    ("🐢", "kura"),
    ("🐍", "ular"),
    ("🦀", "kepiting rust"),
    ("🐟", "ikan"),
    ("🐬", "lumba"),
    ("🐳", "paus"),
    ("🦭", "anjing laut"),
    ("🐘", "gajah"),
    ("🌸", "bunga"),
    ("🌹", "mawar"),
    ("🌻", "bunga matahari"),
    ("🌴", "kelapa"),
    ("🌱", "tanaman"),
    ("🍀", "daun untung"),
    ("🍎", "apel"),
    ("🍌", "pisang"),
    ("🍉", "semangka"),
    ("🍇", "anggur"),
    ("🍓", "stroberi"),
    ("🥭", "mangga"),
    ("🍍", "nanas"),
    ("🥥", "kelapa"),
    ("🥑", "alpukat"),
    ("🌶️", "cabai pedas"),
    ("🌽", "jagung"),
    ("🍞", "roti"),
    ("🍳", "telur"),
    ("🍔", "burger"),
    ("🍟", "kentang"),
    ("🍕", "pizza"),
    ("🌮", "taco"),
    ("🍜", "mi bakso"),
    ("🍝", "spageti"),
    ("🍣", "sushi"),
    ("🍚", "nasi"),
    ("🍛", "kari nasi"),
    ("🍲", "sup"),
    ("🍗", "ayam"),
    ("🍢", "sate"),
    ("🍦", "es krim"),
    ("🍩", "donat"),
    ("🍪", "kue"),
    ("🎂", "ulang tahun kue"),
    ("🍰", "kue"),
    ("🍫", "cokelat"),
    ("🍬", "permen"),
    ("☕", "kopi"),
    ("🍵", "teh"),
    ("🥤", "minum es"),
    ("🧋", "boba"),
    ("🍻", "bersulang"),
    ("⚽", "bola futsal"),
    ("🏀", "basket"),
    ("🏐", "voli"),
    ("🏸", "bulu tangkis"),
    ("🏓", "pingpong"),
    ("🎮", "game main"),
    ("🎯", "target"),
    ("🎲", "dadu"),
    ("🎤", "nyanyi"),
    ("🎧", "musik"),
    ("🎸", "gitar"),
    ("🎵", "musik lagu"),
    ("🎬", "film"),
    ("🎨", "seni gambar"),
    ("🏆", "juara piala"),
    ("🥇", "juara emas"),
    ("🎉", "selamat pesta"),
    ("🎊", "selamat pesta"),
    ("🎁", "hadiah"),
    ("🎈", "balon"),
    ("🎓", "wisuda lulus"),
    ("🚗", "mobil"),
    ("🏍️", "motor"),
    ("🚌", "bus"),
    ("🚆", "kereta"),
    ("🚲", "sepeda"),
    ("✈️", "pesawat"),
    ("🚀", "roket"),
    ("⛵", "perahu"),
    ("🚦", "lampu merah"),
    ("🏠", "rumah"),
    ("🏢", "kantor"),
    ("🏫", "sekolah"),
    ("🏥", "rumah sakit"),
    ("🕌", "masjid"),
    ("⛪", "gereja"),
    ("🏖️", "pantai"),
    ("⛰️", "gunung"),
    ("📍", "lokasi"),
    ("🗺️", "peta"),
    ("📱", "hp"),
    ("💻", "laptop"),
    ("⌨️", "keyboard"),
    ("🖨️", "printer"),
    ("📷", "foto kamera"),
    ("🎥", "video"),
    ("📞", "telepon"),
    ("🔋", "baterai"),
    ("🔌", "colokan"),
    ("💡", "ide lampu"),
    ("🔦", "senter"),
    ("📚", "buku"),
    ("📖", "buku baca"),
    ("📝", "catatan tugas"),
    ("✏️", "pensil"),
    ("📎", "klip"),
    ("📌", "pin"),
    ("📅", "tanggal kalender"),
    ("⏰", "alarm jam"),
    ("⏳", "tunggu"),
    ("💰", "uang"),
    ("💸", "uang bayar"),
    ("💳", "kartu"),
    ("🛒", "belanja"),
    ("🛍️", "belanja"),
    ("👕", "baju"),
    ("👟", "sepatu"),
    ("👓", "kacamata"),
    ("☂️", "payung"),
    ("🔑", "kunci"),
    ("🔒", "kunci"),
    ("🛠️", "alat perbaiki"),
    ("⚙️", "pengaturan"),
    ("🧹", "sapu bersih"),
    ("🚿", "mandi"),
    ("💊", "obat"),
    ("🔔", "notifikasi"),
    ("🔕", "bisu"),
    ("📢", "pengumuman"),
    ("✅", "selesai benar"),
    ("✔️", "benar"),
    ("❌", "salah batal"),
    ("❗", "penting"),
    ("❓", "tanya"),
    ("⚠️", "awas hati-hati"),
    ("🚫", "dilarang"),
    ("🆗", "oke"),
    ("🆕", "baru"),
    ("🔴", "merah"),
    ("🟢", "hijau"),
    ("🔵", "biru"),
    ("➡️", "kanan"),
    ("⬅️", "kiri"),
    ("⬆️", "atas"),
    ("⬇️", "bawah"),
    ("🔁", "ulang"),
    ("🇮🇩", "indonesia bendera"),
    ("🏁", "selesai"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_found_and_replaced() {
        assert_eq!(code_at("hai :smi", 8), Some((4..8, false)));
        assert_eq!(code_at("jam 10:30", 9), None);
        assert_eq!(code_at(":a", 2), None);
        assert_eq!(closed_code(":smile:", 7), Some("😄"));
        assert_eq!(for_code("joy").first(), Some(&"😂"));
    }

    #[test]
    fn emoji_are_found_by_words() {
        let find = |query| rows(query, 1, &[]).concat();
        assert_eq!(find("terima kas"), ["🙏"]);
        assert!(find(" SENANG ").contains(&"😀".into()));
        assert!(find("rocket").contains(&"🚀".into()));
        assert_eq!(find("🚀"), ["🚀"]);
        assert!(find("xyzxyz").is_empty());
    }

    #[test]
    fn every_tab_has_emoji() {
        for tab in 1..=GROUPS.len() {
            let rows = rows("", tab, &[]);
            assert!(!rows.is_empty() && rows.iter().all(|r| r.len() <= ACROSS));
        }
        assert_eq!(rows(" ", 0, &["🌊".into()]), [["🌊"]]);
        assert!(rows("", 0, &[]).is_empty());
    }

    #[test]
    fn our_words_belong_to_real_emoji() {
        for (emoji, _) in WORDS {
            let found = emojis::get(emoji).unwrap_or_else(|| panic!("{emoji}"));
            assert_eq!(words(found).is_empty(), found.as_str() != *emoji, "{emoji}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_fonts_with_pictures_are_taken() {
        let name = format!("walrust-font-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let kept = folder.join("emoji.ttf");
        let windows = Path::new("C:/Windows/Fonts");
        assert!(keep_font(&windows.join("arial.ttf"), &kept).is_err());
        let text = folder.join("a.ttf");
        std::fs::write(&text, b"ttcf\0\0").unwrap();
        assert!(keep_font(&text, &kept).is_err() && !kept.exists());
        keep_font(&windows.join("seguiemj.ttf"), &kept).unwrap();
        keep_font(&windows.join("seguiemj.ttf"), &kept).unwrap();
        assert!(kept.is_file());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
