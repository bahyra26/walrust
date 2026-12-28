//! The microphones, speakers and cameras of this PC, to choose from. The sound ones are
//! asked of PulseAudio or PipeWire through ffmpeg, the cameras of the kernel.
use crate::model::{Device, Devices};
use crate::tool;
use std::path::PathBuf;

/// What the sound server calls its own choice.
const USUAL: &str = "default";

/// How the settings remember a device. Never 0, which stands for the usual one.
fn id_of(name: &str) -> i32 {
    let mix = |hash: u32, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    name.bytes().fold(0x811c_9dc5, mix).max(1) as i32
}

/// Lines such as `* alsa_input.usb [Headset Microphone] (none)`, as pairs of the name
/// the server knows and the one people read.
fn parsed(listing: &str) -> Vec<(String, String)> {
    let line = |line: &str| {
        let line = line.trim_start_matches(['*', ' ']);
        let (name, rest) = line.split_once(" [")?;
        let (shown, _) = rest.rsplit_once(']')?;
        // What a speaker plays can be recorded too, but is no microphone.
        (!name.ends_with(".monitor")).then(|| (name.into(), shown.into()))
    };
    listing.lines().filter_map(line).collect()
}

/// `kind` is "-sources" for microphones and "-sinks" for speakers.
fn sound(kind: &str) -> Vec<(String, String)> {
    let mut command = tool::quiet("ffmpeg");
    command.args(["-hide_banner", kind, "pulse"]);
    let listing = tool::output(command).unwrap_or_default();
    parsed(&String::from_utf8_lossy(&listing))
}

/// The chosen one, or the usual one if it is gone.
fn chosen(kind: &str, id: i32) -> String {
    let found = (id != 0).then(|| sound(kind).into_iter().find(|d| id_of(&d.0) == id));
    found.flatten().map_or_else(|| USUAL.into(), |d| d.0)
}

pub fn microphone(id: i32) -> String {
    chosen("-sources", id)
}

pub fn speaker(id: i32) -> String {
    chosen("-sinks", id)
}

/// Each camera with its place and its name.
fn cameras() -> Vec<(PathBuf, String)> {
    let Ok(folder) = std::fs::read_dir("/sys/class/video4linux") else {
        return vec![];
    };
    let mut found: Vec<_> = folder
        .flatten()
        .filter_map(|entry| {
            let name = std::fs::read_to_string(entry.path().join("name")).ok()?;
            // Some cameras have further places that only tell about the pictures.
            let index = std::fs::read_to_string(entry.path().join("index")).ok()?;
            let place = PathBuf::from("/dev").join(entry.file_name());
            (index.trim() == "0").then(|| (place, name.trim().to_owned()))
        })
        .collect();
    found.sort();
    found
}

/// Where the chosen camera is; `None` to take whichever works.
pub fn webcam(id: i32) -> Option<PathBuf> {
    let found = (id != 0).then(|| cameras().into_iter().find(|c| id_of(&c.1) == id));
    found.flatten().map(|c| c.0)
}

/// Asks the system, which can take a moment.
pub fn all() -> Devices {
    let device = |(name, shown): (String, String)| Device {
        id: id_of(&name),
        name: shown,
    };
    Devices {
        mics: sound("-sources").into_iter().map(device).collect(),
        speakers: sound("-sinks").into_iter().map(device).collect(),
        webcams: cameras()
            .into_iter()
            .map(|(_, name)| Device {
                id: id_of(&name),
                name,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphones_are_told_apart_from_what_speakers_play() {
        let listing = "Auto-detected sources for pulse:\n  \
                       out.monitor [Monitor of Speaker] (none)\n\
                       * in.usb [Headset [USB]] (none)\n";
        let found = parsed(listing);
        assert_eq!(found, [("in.usb".into(), "Headset [USB]".into())]);
        assert!(id_of("in.usb") != 0);
    }
}
