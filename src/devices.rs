//! The microphones, speakers and cameras of this PC, to choose from.
use crate::model::{Device, Devices};
use windows::Devices::Enumeration::{DeviceClass, DeviceInformation};
use windows::Win32::Media::Audio::{
    WAVE_MAPPER, WAVEINCAPSW, WAVEOUTCAPSW, waveInGetDevCapsW, waveInGetNumDevs,
    waveOutGetDevCapsW, waveOutGetNumDevs,
};
use windows::core::{HSTRING, Result};

/// Most letters of a name that the sound functions tell.
const TOLD: usize = 31;

/// How the settings remember a device: Windows counts them anew whenever one is plugged in.
/// Never 0, which stands for the one Windows uses.
fn id_of(name: &str) -> i32 {
    let mix = |hash: u32, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    name.bytes().fold(0x811c_9dc5, mix).max(1) as i32
}

fn text(name: &[u16]) -> String {
    let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

fn microphones() -> Vec<String> {
    let name = |i| {
        let mut told = WAVEINCAPSW::default();
        // SAFETY: `told` lives through the call and is as large as it is said to be.
        unsafe { waveInGetDevCapsW(i as usize, &mut told, size_of::<WAVEINCAPSW>() as u32) };
        text(&{ told.szPname })
    };
    // SAFETY: only counts.
    (0..unsafe { waveInGetNumDevs() }).map(name).collect()
}

fn speakers() -> Vec<String> {
    let name = |i| {
        let mut told = WAVEOUTCAPSW::default();
        // SAFETY: as above.
        unsafe { waveOutGetDevCapsW(i as usize, &mut told, size_of::<WAVEOUTCAPSW>() as u32) };
        text(&{ told.szPname })
    };
    // SAFETY: only counts.
    (0..unsafe { waveOutGetNumDevs() }).map(name).collect()
}

/// Where it is listed now. One that is gone gives way to the one Windows uses.
fn place(names: &[String], id: i32) -> u32 {
    let found = names.iter().position(|n| id != 0 && id_of(n) == id);
    found.map_or(WAVE_MAPPER, |i| i as u32)
}

pub fn microphone(id: i32) -> u32 {
    match id {
        0 => WAVE_MAPPER,
        id => place(&microphones(), id),
    }
}

pub fn speaker(id: i32) -> u32 {
    match id {
        0 => WAVE_MAPPER,
        id => place(&speakers(), id),
    }
}

/// Names and Windows' own ids. Not there before Windows 10.
fn listed(class: DeviceClass) -> Result<Vec<(String, HSTRING)>> {
    let found = DeviceInformation::FindAllAsyncDeviceClass(class)?.join()?;
    let known = found.into_iter().filter_map(|d| {
        let name = d.Name().ok()?.to_string();
        Some((name, d.Id().ok()?))
    });
    Ok(known.collect())
}

/// What the camera is called by Windows; `None` for the one it uses anyway.
pub fn webcam(id: i32) -> Option<HSTRING> {
    if id == 0 {
        return None;
    }
    let known = listed(DeviceClass::VideoCapture).ok()?;
    let found = known.into_iter().find(|(name, _)| id_of(name) == id);
    found.map(|(_, id)| id)
}

/// A name that was cut off, as far as the whole one is known.
fn whole(name: &str, known: &[(String, HSTRING)]) -> String {
    let cut = name.encode_utf16().count() >= TOLD;
    let longer = known.iter().find(|(k, _)| cut && k.starts_with(name));
    longer.map_or(name, |(k, _)| k).into()
}

/// Asks Windows, which can take a moment.
pub fn all() -> Devices {
    let sounds = |names: Vec<String>, class| {
        let known = listed(class).unwrap_or_default();
        let names = names.into_iter().filter(|n| !n.is_empty());
        let device = |name: String| Device {
            id: id_of(&name),
            name: whole(&name, &known),
        };
        names.map(device).collect()
    };
    let cameras = listed(DeviceClass::VideoCapture).unwrap_or_default();
    let camera = |(name, _): (String, _)| Device {
        id: id_of(&name),
        name,
    };
    Devices {
        mics: sounds(microphones(), DeviceClass::AudioCapture),
        speakers: sounds(speakers(), DeviceClass::AudioRender),
        webcams: cameras.into_iter().map(camera).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_found_again_wherever_it_is_listed() {
        let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let headset = id_of("Headset (USB)");
        assert!(headset != 0 && headset != id_of("Headset (USB) 2"));
        assert_eq!(place(&names(&["Mikrofon", "Headset (USB)"]), headset), 1);
        assert_eq!(place(&names(&["Headset (USB)", "Mikrofon"]), headset), 0);
        // Unplugged, or none was chosen.
        assert_eq!(place(&names(&["Mikrofon"]), headset), WAVE_MAPPER);
        assert_eq!(place(&names(&["Mikrofon"]), 0), WAVE_MAPPER);
        assert_eq!(id_of(""), id_of(""));
    }

    #[test]
    fn a_name_that_was_cut_off_is_shown_whole() {
        let long = "Microphone Array (Realtek(R) Audio)";
        let known = [(long.to_string(), HSTRING::new())];
        let cut: String = long.chars().take(TOLD).collect();
        assert_eq!(whole(&cut, &known), long);
        assert_eq!(whole("Microphone", &known), "Microphone");
        assert_eq!(text(&[72, 105, 0, 33]), "Hi");
    }

    /// Names only; nothing is turned on.
    #[test]
    fn listing_them_works_without_any() {
        let found = all();
        let named = |d: &Device| !d.name.is_empty() && d.id != 0;
        assert!(
            [found.mics, found.speakers, found.webcams]
                .concat()
                .iter()
                .all(named)
        );
    }
}
