//! What Windows knows about a video file, so that nothing has to decode it here.
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use windows::Foundation::TimeSpan;
#[cfg(windows)]
use windows::Media::Editing::{MediaClip, MediaComposition, VideoFramePrecision};
#[cfg(windows)]
use windows::Storage::FileProperties::ThumbnailMode;
#[cfg(windows)]
use windows::Storage::StorageFile;
#[cfg(windows)]
use windows::Storage::Streams::{DataReader, IRandomAccessStream};
#[cfg(windows)]
use windows::core::{HSTRING, Interface, Result};
#[cfg(windows)]
use windows_collections::IIterable;
#[cfg(target_os = "linux")]
#[path = "linux/video.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::{film_of, seconds_of, size_of};
#[cfg(target_os = "linux")]
pub use linux::{pictures, probe};

#[derive(Debug, Default)]
pub struct Probed {
    pub width: u32,
    pub height: u32,
    pub seconds: u32,
    /// A picture of it in any common format; empty if there is none.
    pub picture: Vec<u8>,
}

/// Blocks until Windows has answered.
#[cfg(windows)]
pub fn probe(path: &Path) -> Result<Probed> {
    // Without a full path Windows does not find it.
    let path = std::path::absolute(path)?;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_path()))?.join()?;
    let video = file.Properties()?.GetVideoPropertiesAsync()?.join()?;
    let (mut width, mut height) = (video.Width()?, video.Height()?);
    // Phones store upright videos lying down, with a note to turn them.
    if matches!(video.Orientation()?.0, 90 | 270) {
        std::mem::swap(&mut width, &mut height);
    }
    Ok(Probed {
        width,
        height,
        seconds: (video.Duration()?.Duration / 10_000_000) as u32,
        picture: picture(&file).unwrap_or_default(),
    })
}

/// Pictures taken from a film for every second.
pub const PER_SECOND: u32 = 10;

/// Pictures from the first `seconds` of a film, in any common format.
#[cfg(windows)]
pub fn pictures(path: &Path, seconds: u32) -> Result<Vec<Vec<u8>>> {
    let path = std::path::absolute(path)?;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_path()))?.join()?;
    let clip = MediaClip::CreateFromFileAsync(&file)?.join()?;
    let film = MediaComposition::new()?;
    film.Clips()?.Append(&clip)?;
    let step = 10_000_000 / i64::from(PER_SECOND);
    let length = film.Duration()?.Duration;
    let count = (length / step).clamp(1, i64::from(seconds * PER_SECOND));
    let times: Vec<TimeSpan> = (0..count)
        .map(|i| TimeSpan { Duration: i * step })
        .collect();
    let times: IIterable<TimeSpan> = times.into();
    // Only the height is given, so the shape stays.
    let found = film
        .GetThumbnailsAsync(&times, 0, 540, VideoFramePrecision::NearestFrame)?
        .join()?;
    found.into_iter().map(|p| bytes(&p)).collect()
}

#[cfg(windows)]
fn picture(file: &StorageFile) -> Result<Vec<u8>> {
    let stream = file
        .GetThumbnailAsyncOverloadDefaultOptions(ThumbnailMode::SingleItem, 640)?
        .join()?;
    bytes(&stream)
}

/// Everything in a stream, from the start.
#[cfg(windows)]
pub fn bytes(stream: &impl Interface) -> Result<Vec<u8>> {
    let stream: IRandomAccessStream = stream.cast()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    /// Reads a film that comes with Windows, so nothing of the user is touched.
    #[test]
    #[ignore = "needs a video that not every Windows has"]
    fn windows_tells_the_size_length_and_picture_of_a_video() {
        let film = std::path::Path::new(
            r"C:\Windows\SystemApps\Microsoft.Windows.CloudExperienceHost_cw5n1h2txyewy\media\oobe-intro.mp4",
        );
        let found = super::probe(film).unwrap();
        assert!(found.width > 0 && found.height > 0 && found.seconds > 0);
        assert!(image::load_from_memory(&found.picture).is_ok());
        let folder = std::env::temp_dir().join(format!("walrust-video-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let ready = crate::media::prepare_video(&folder, film).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!((ready.width, ready.seconds), (found.width, found.seconds));
        assert!(!ready.thumbnail.is_empty());
    }
}
