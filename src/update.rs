//! Looks for a newer version on GitHub and puts it in the place of this one. Nothing about
//! the user is sent: the question is the same for everybody.
use crate::lang::t;
use crate::model::Release;
use crate::net::agent;
use crate::say;
use serde_json::Value;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/bahyra26/walrust/releases/latest";
/// Where a person can download it.
pub const PAGE: &str = "https://github.com/bahyra26/walrust/releases/latest";
/// Anything else in an answer is not followed.
const OURS: &str = "https://github.com/bahyra26/walrust/releases/download/";
/// Each program goes on with its own kind.
const PACKAGE: &str = match cfg!(target_vendor = "win7") {
    true => "walrust-windows7-x86.zip",
    false => "walrust-windows-x64.zip",
};
const PROGRAM: &str = "walrust.exe";
/// Several times the size of a release.
const MOST: u64 = 200 << 20;

/// `v1.2.3-linux_amd64.4`, as our releases are tagged, is version 1.2.3.
fn bare(tag: &str) -> &str {
    let tag = tag.trim_start_matches('v');
    let Some((version, built)) = tag.split_once('-') else {
        return tag;
    };
    let ours = built.split_once('.').is_some_and(|(target, build)| {
        let system = target.split_once('_').map(|(system, _)| system);
        matches!(system, Some("linux" | "windows" | "mac")) && build.parse::<u32>().is_ok()
    });
    if ours { version } else { tag }
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = bare(version).split('.');
    let mut next = || parts.next()?.parse().ok();
    let found = [next()?, next()?, next()?];
    parts.next().is_none().then_some(found)
}

fn is_newer(found: &str, than: &str) -> bool {
    match (numbers(found), numbers(than)) {
        (Some(found), Some(than)) => found > than,
        _ => false,
    }
}

/// The newest version, or `None` if this is it. Waits for the answer.
pub fn look() -> Result<Option<Release>, String> {
    let offline = || t("GitHub tidak bisa dihubungi. Cek internetmu, lalu coba lagi.").to_string();
    let mut answer = agent(0, Duration::from_secs(20))
        .get(LATEST)
        .header("accept", "application/vnd.github+json")
        .call()
        .map_err(|_| offline())?;
    match answer.status().as_u16() {
        200 => {}
        // Nothing was released.
        404 => return Ok(None),
        403 | 429 => return Err(t("GitHub sedang membatasi. Coba lagi nanti.").into()),
        _ => return Err(offline()),
    }
    let body = answer.body_mut().with_config().limit(1 << 20);
    let body = body.read_to_string().map_err(|_| offline())?;
    // Under Linux a package is the business of apt: a newer version is only told of.
    Ok(match cfg!(target_os = "linux") {
        true => told(&body, env!("CARGO_PKG_VERSION")),
        false => read(&body, env!("CARGO_PKG_VERSION")),
    })
}

/// A newer version, with nothing to download.
fn told(body: &str, current: &str) -> Option<Release> {
    let body: Value = serde_json::from_str(body).ok()?;
    let version = body["tag_name"].as_str()?;
    if !is_newer(version, current) {
        return None;
    }
    let notes = body["body"].as_str().unwrap_or_default();
    Some(Release {
        version: bare(version).into(),
        notes: notes.chars().take(4000).collect::<String>().trim().into(),
        url: String::new(),
        sha256: String::new(),
    })
}

fn read(body: &str, current: &str) -> Option<Release> {
    let body: Value = serde_json::from_str(body).ok()?;
    let version = body["tag_name"].as_str()?;
    if !is_newer(version, current) {
        return None;
    }
    let mut assets = body["assets"].as_array()?.iter();
    let asset = assets.find(|a| a["name"] == PACKAGE)?;
    let url = asset["browser_download_url"].as_str()?;
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    let sound = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    if !url.starts_with(OURS) || url.contains("..") || !sound {
        return None;
    }
    let notes = body["body"].as_str().unwrap_or_default();
    Some(Release {
        version: bare(version).into(),
        notes: notes.chars().take(4000).collect::<String>().trim().into(),
        url: url.into(),
        sha256: sha256.to_lowercase(),
    })
}

/// Downloads `release` and puts it where this program is. It runs from the next start on.
pub fn install(release: &Release) -> Result<(), String> {
    let package = download(release)?;
    let place = std::env::current_exe().map_err(|e| e.to_string())?;
    replace(&place, &program(&package)?)
        .map_err(|e| say!("Folder Walrust tidak bisa ditulis: {e}", e))
}

fn download(release: &Release) -> Result<Vec<u8>, String> {
    let failed = || t("Unduhan gagal. Coba lagi.").to_string();
    // GitHub keeps the files at another address.
    let answer = agent(5, Duration::from_secs(900)).get(&release.url).call();
    let mut answer = answer.map_err(|_| failed())?;
    if answer.status().as_u16() != 200 {
        return Err(failed());
    }
    let body = answer.body_mut().with_config().limit(MOST);
    let package = body.read_to_vec().map_err(|_| failed())?;
    checked(package, &release.sha256)
}

fn checked(package: Vec<u8>, sha256: &str) -> Result<Vec<u8>, String> {
    let sum = ring::digest::digest(&ring::digest::SHA256, &package);
    let sum: String = sum.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    match sum == sha256 {
        true => Ok(package),
        false => Err(t("Unduhan rusak, jadi tidak dipasang. Coba lagi.").into()),
    }
}

/// The program inside the package.
fn program(package: &[u8]) -> Result<Vec<u8>, String> {
    let odd = || t("Isi pembaruan tidak dikenali, jadi tidak dipasang.").to_string();
    let mut archive = zip::ZipArchive::new(Cursor::new(package)).map_err(|_| odd())?;
    let is_program = |n: &String| n.rsplit(['/', '\\']).next() == Some(PROGRAM);
    let names = archive.file_names().filter_map(Result::ok);
    let name = names.map(|n| n.into_owned()).find(is_program);
    let file = archive.by_name(&name.ok_or_else(odd)?);
    let mut found = Vec::new();
    file.map_err(|_| odd())?
        .take(MOST)
        .read_to_end(&mut found)
        .map_err(|_| odd())?;
    if found.starts_with(b"MZ") {
        Ok(found)
    } else {
        Err(odd())
    }
}

fn beside(place: &Path, name: &str) -> PathBuf {
    place.with_extension(format!("{name}.exe"))
}

/// A running program cannot be overwritten, but Windows lets it be renamed.
fn replace(place: &Path, program: &[u8]) -> std::io::Result<()> {
    let (new, old) = (beside(place, "new"), beside(place, "old"));
    let written = std::fs::File::create(&new).and_then(|mut file| {
        file.write_all(program)?;
        file.sync_all()
    });
    let swapped = written.and_then(|()| {
        let _ = std::fs::remove_file(&old);
        std::fs::rename(place, &old)?;
        std::fs::rename(&new, place).inspect_err(|_| {
            // Better the old version than none.
            let _ = std::fs::rename(&old, place);
        })
    });
    if swapped.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    swapped
}

/// Deletes the version from before an update. It may need a moment to close.
pub fn tidy() {
    let Ok(place) = std::env::current_exe() else {
        return;
    };
    let old = beside(&place, "old");
    if old.exists() {
        std::thread::spawn(move || {
            for _ in 0..20 {
                if std::fs::remove_file(&old).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(version: &str, url: &str, digest: &str) -> String {
        serde_json::json!({ "tag_name": version, "body": " Baru \n", "assets": [
            { "name": "walrust-windows-x64.zip.sha256" },
            { "name": PACKAGE, "browser_download_url": url, "digest": digest },
        ]})
        .to_string()
    }

    #[test]
    fn a_newer_version_is_told_of_without_anything_to_download() {
        let body = r#"{ "tag_name": "v9.0.0", "body": " Baru ", "assets": [] }"#;
        let found = told(body, "0.8.0").unwrap();
        assert_eq!((found.version.as_str(), found.url.as_str()), ("9.0.0", ""));
        assert!(told(body, "9.0.0").is_none());
    }

    #[test]
    fn a_tag_of_one_system_is_read_as_its_version() {
        assert!(is_newer("v1.2.4-windows_amd64.1", "1.2.3"));
        assert!(!is_newer("v1.2.3-linux_amd64.7", "1.2.3"));
        assert!(!is_newer("v1.2.4-linux_amd64.x", "1.2.3"));
        assert!(!is_newer("v1.2.4-beta.1", "1.2.3"));
        assert_eq!(bare("v1.2.3-mac_arm64.12"), "1.2.3");
    }

    #[test]
    fn only_a_newer_version_of_ours_is_offered() {
        let url = format!("{OURS}v0.10.0/{PACKAGE}");
        let digest = format!("sha256:{}", "AB".repeat(32));
        let found = read(&answer("v0.10.0", &url, &digest), "0.9.1").unwrap();
        assert_eq!((&*found.version, &*found.notes), ("0.10.0", "Baru"));
        assert_eq!(found.sha256, "ab".repeat(32));
        for (version, url, digest) in [
            ("v0.9.1", &*url, &*digest),
            ("v0.9.0", &url, &digest),
            ("besok", &url, &digest),
            ("v0.10.0-beta", &url, &digest),
            ("v0.10.0", "https://example.com/a.zip", &digest),
            ("v0.10.0", &format!("{OURS}../../../x/y.zip"), &digest),
            ("v0.10.0", &url, "sha256:12"),
            ("v0.10.0", &url, ""),
        ] {
            let found = read(&answer(version, url, digest), "0.9.1");
            assert_eq!(found, None, "{version} {url} {digest}");
        }
        assert_eq!(read("rusak", "0.9.1"), None);
    }

    fn package(name: &str, content: &[u8]) -> Vec<u8> {
        let mut archive = zip::ZipWriter::new(Cursor::new(vec![]));
        let plain = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        archive.start_file(name, plain).unwrap();
        archive.write_all(content).unwrap();
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn only_an_unharmed_program_is_installed() {
        let good = package("walrust-1.0.0-windows-x64/walrust.exe", b"MZ baru");
        assert_eq!(program(&good).unwrap(), b"MZ baru");
        assert!(program(&package("walrust.exe", b"bukan program")).is_err());
        assert!(program(&package("lain.exe", b"MZ")).is_err());
        assert!(program(b"rusak").is_err());
        assert!(checked(b"abc".to_vec(), &"0".repeat(64)).is_err());
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(checked(b"abc".to_vec(), sum).is_ok());
    }

    #[test]
    fn the_old_program_makes_way_for_the_new_one() {
        let folder = std::env::temp_dir().join(format!("walrust-update-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let place = folder.join("walrust.exe");
        std::fs::write(&place, "lama").unwrap();
        // Left over from the update before.
        std::fs::write(folder.join("walrust.old.exe"), "purba").unwrap();
        replace(&place, b"baru").unwrap();
        assert_eq!(std::fs::read(&place).unwrap(), b"baru");
        assert_eq!(
            std::fs::read(folder.join("walrust.old.exe")).unwrap(),
            b"lama"
        );
        assert!(!folder.join("walrust.new.exe").exists());
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(replace(&place, b"x").is_err(), "a folder that is gone");
    }

    /// Asks GitHub for real, and downloads what it names.
    #[test]
    #[ignore = "needs the internet"]
    fn github_answers() {
        look().unwrap();
        let mut answer = agent(0, Duration::from_secs(20))
            .get(LATEST)
            .call()
            .unwrap();
        let body = answer.body_mut().read_to_string().unwrap();
        let release = read(&body, "0.0.1").unwrap();
        assert!(program(&download(&release).unwrap()).unwrap().len() > 1 << 20);
    }
}
