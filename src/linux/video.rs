//! What ffmpeg knows about a video file, so that nothing has to decode it here.
use super::Probed;
use crate::tool;
use serde_json::Value;
use std::io;
use std::path::Path;

/// The first real film in a file; a cover picture of a song is none.
pub fn film_of(info: &Value) -> Option<&Value> {
    let streams = info["streams"].as_array()?;
    streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
}

/// The size as it is seen. Phones store upright videos lying down, with a note to turn them.
pub fn size_of(film: &Value) -> (u32, u32) {
    let side = |name: &str| film[name].as_u64().unwrap_or(0) as u32;
    let turned = film["side_data_list"]
        .as_array()
        .and_then(|all| all.iter().find_map(|d| d["rotation"].as_i64()))
        .is_some_and(|r| r.rem_euclid(180) == 90);
    match turned {
        true => (side("height"), side("width")),
        false => (side("width"), side("height")),
    }
}

pub fn seconds_of(info: &Value) -> Option<f64> {
    info["format"]["duration"].as_str()?.parse().ok()
}

/// Blocks until ffmpeg has answered.
pub fn probe(path: &Path) -> io::Result<Probed> {
    let info = tool::probe(path)?;
    let film = film_of(&info).ok_or_else(|| io::Error::other("no video"))?;
    let (width, height) = size_of(film);
    Ok(Probed {
        width,
        height,
        seconds: seconds_of(&info).unwrap_or(0.) as u32,
        picture: picture(path).unwrap_or_default(),
    })
}

fn picture(path: &Path) -> io::Result<Vec<u8>> {
    let mut command = tool::ffmpeg();
    tool::input(&mut command, path, 0.)?;
    command.args([
        "-frames:v",
        "1",
        "-vf",
        "scale=640:640:force_original_aspect_ratio=decrease",
    ]);
    command.args(["-f", "image2pipe", "-vcodec", "bmp", "pipe:1"]);
    tool::output(command)
}

/// Pictures from the first `seconds` of a film, in any common format.
pub fn pictures(path: &Path, seconds: u32) -> io::Result<Vec<Vec<u8>>> {
    let mut command = tool::ffmpeg();
    command.args(["-t", &seconds.to_string()]);
    tool::input(&mut command, path, 0.)?;
    // Only the height is given, so the shape stays.
    let filters = format!("fps={},scale=-2:540", super::PER_SECOND);
    command.args(["-an", "-vf", &filters]);
    command.args(["-frames:v", &(seconds * super::PER_SECOND).to_string()]);
    command.args(["-f", "image2pipe", "-vcodec", "bmp", "pipe:1"]);
    let found = tool::output(command)?;
    // Each file of the stream starts with "BM" and its length.
    let mut rest = found.as_slice();
    let mut pictures = vec![];
    while let Some(&[b'B', b'M', a, b, c, d]) = rest.first_chunk::<6>() {
        let length = u32::from_le_bytes([a, b, c, d]) as usize;
        let Some((picture, after)) = rest.split_at_checked(length.max(6)) else {
            break;
        };
        pictures.push(picture.to_vec());
        rest = after;
    }
    Ok(pictures)
}

#[cfg(test)]
mod tests {
    use crate::tool;

    #[test]
    fn ffmpeg_tells_the_size_length_and_pictures_of_a_video() {
        let film = std::env::temp_dir().join(format!("walrust-film-{}.mp4", std::process::id()));
        let mut make = tool::ffmpeg();
        make.args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=15:duration=2",
        ]);
        make.arg(&film);
        // Without ffmpeg there is nothing to test.
        if tool::output(make).is_err() {
            return eprintln!("no ffmpeg here");
        }
        let found = super::probe(&film).unwrap();
        assert_eq!((found.width, found.height, found.seconds), (320, 240, 2));
        assert!(image::load_from_memory(&found.picture).is_ok());
        let all = super::pictures(&film, 1).unwrap();
        assert_eq!(all.len(), 10);
        assert!(all.iter().all(|p| image::load_from_memory(p).is_ok()));
        std::fs::remove_file(&film).unwrap();
    }
}
