//! What Windows knows about a video file, so that nothing has to decode it here.
use std::path::Path;
use windows::Storage::FileProperties::ThumbnailMode;
use windows::Storage::StorageFile;
use windows::Storage::Streams::DataReader;
use windows::core::{HSTRING, Result};

#[derive(Debug, Default)]
pub struct Probed {
    pub width: u32,
    pub height: u32,
    pub seconds: u32,
    /// A picture of it in any common format; empty if there is none.
    pub picture: Vec<u8>,
}

/// Blocks until Windows has answered.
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

fn picture(file: &StorageFile) -> Result<Vec<u8>> {
    let stream = file
        .GetThumbnailAsyncOverloadDefaultOptions(ThumbnailMode::SingleItem, 640)?
        .join()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream)?;
    reader.LoadAsync(size)?.join()?;
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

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
