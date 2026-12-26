//! Moves files between WhatsApp and the media folder.
use super::Client;
use crate::media;
use crate::model::Media;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use whatsapp_rust::download::{DownloadLimits, Downloadable, MediaType};
use whatsapp_rust::media::{
    AudioOptions, DocumentOptions, ImageOptions, VideoOptions, audio_message, document_message,
    image_message, video_message,
};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::upload::{UploadSource, encrypt_media_streaming};
use whatsapp_rust::waproto::{protobuf::MessageField, whatsapp as wa};
use whatsapp_rust::{MediaRetryResult, MediaReuploadRequest};

/// Whom to ask for a file that WhatsApp has already deleted.
pub struct Origin {
    pub chat: Jid,
    pub id: String,
    pub author: Option<Jid>,
}

/// The file of a received message, if it can be downloaded.
pub fn describe(base: &wa::Message) -> Option<Media> {
    let mut kept = wa::Message::default();
    let video = [&base.video_message, &base.ptv_message];
    let mut media = if let Some(i) = base.image_message.as_option() {
        let mut image = i.clone();
        let thumbnail = image.jpeg_thumbnail.take().unwrap_or_default();
        image.context_info = Default::default();
        image.caption = None;
        kept.image_message = MessageField::some(image);
        Media {
            mime: i.mimetype.clone().unwrap_or_default(),
            size: i.file_length.unwrap_or(0),
            width: i.width.unwrap_or(0),
            height: i.height.unwrap_or(0),
            thumbnail,
            ..Media::default()
        }
    } else if let Some(v) = video.into_iter().find_map(|v| v.as_option()) {
        let mut video = v.clone();
        let thumbnail = video.jpeg_thumbnail.take().unwrap_or_default();
        video.context_info = Default::default();
        video.caption = None;
        kept.video_message = MessageField::some(video);
        Media {
            mime: typed(&v.mimetype, "video/mp4"),
            size: v.file_length.unwrap_or(0),
            width: v.width.unwrap_or(0),
            height: v.height.unwrap_or(0),
            seconds: v.seconds.unwrap_or(0),
            thumbnail,
            ..Media::default()
        }
    } else if let Some(a) = base.audio_message.as_option() {
        let mut audio = a.clone();
        audio.context_info = Default::default();
        kept.audio_message = MessageField::some(audio);
        Media {
            mime: typed(&a.mimetype, "audio/ogg"),
            size: a.file_length.unwrap_or(0),
            seconds: a.seconds.unwrap_or(0),
            thumbnail: a.waveform.clone().unwrap_or_default(),
            ..Media::default()
        }
    } else if let Some(s) = base.sticker_message.as_option() {
        let mut sticker = s.clone();
        sticker.context_info = Default::default();
        sticker.png_thumbnail = None;
        kept.sticker_message = MessageField::some(sticker);
        Media {
            mime: "image/webp".into(),
            size: s.file_length.unwrap_or(0),
            width: s.width.unwrap_or(0),
            height: s.height.unwrap_or(0),
            ..Media::default()
        }
    } else {
        let d = base.document_message.as_option()?;
        let mut document = d.clone();
        document.jpeg_thumbnail = None;
        document.context_info = Default::default();
        document.caption = None;
        kept.document_message = MessageField::some(document);
        let name = [&d.file_name, &d.title];
        let name = name.into_iter().flatten().find(|n| !n.is_empty());
        Media {
            name: name.cloned().unwrap_or_else(|| "Dokumen".into()),
            mime: d.mimetype.clone().unwrap_or_default(),
            size: d.file_length.unwrap_or(0),
            ..Media::default()
        }
    };
    let file = downloadable(&kept)?;
    if file.direct_path().is_none() || file.media_key().is_none() {
        return None;
    }
    media.source = kept.encode_to_vec();
    Some(media)
}

/// The type WhatsApp named, as long as it is of the same family as `usual`.
fn typed(named: &Option<String>, usual: &str) -> String {
    let family = usual.split('/').next().unwrap_or_default();
    let named = named.as_deref().filter(|n| n.starts_with(family));
    named.unwrap_or(usual).into()
}

fn downloadable(m: &wa::Message) -> Option<&dyn Downloadable> {
    fn any<T: Downloadable>(m: &T) -> &dyn Downloadable {
        m
    }
    (m.image_message.as_option().map(any))
        .or_else(|| m.video_message.as_option().map(any))
        .or_else(|| m.audio_message.as_option().map(any))
        .or_else(|| m.sticker_message.as_option().map(any))
        .or_else(|| m.document_message.as_option().map(any))
}

/// Where the phone has put a file that it uploaded again.
fn set_path(m: &mut wa::Message, path: String) {
    let (direct, url) = if let Some(m) = m.image_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.video_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.audio_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.sticker_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else if let Some(m) = m.document_message.as_option_mut() {
        (&mut m.direct_path, &mut m.url)
    } else {
        return;
    };
    (*direct, *url) = (Some(path), None);
}

/// The message to send for an uploaded file.
pub fn message(
    media: &Media,
    caption: String,
    context: Option<wa::ContextInfo>,
) -> Option<wa::Message> {
    let mut message = wa::Message::decode_from_slice(&media.source).ok()?;
    let caption = (!caption.is_empty()).then_some(caption);
    let context = context.map(MessageField::some).unwrap_or_default();
    let thumbnail = (!media.thumbnail.is_empty()).then(|| media.thumbnail.clone());
    if let Some(image) = message.image_message.as_option_mut() {
        image.caption = caption;
        image.context_info = context;
        image.jpeg_thumbnail = thumbnail;
    } else if let Some(video) = message.video_message.as_option_mut() {
        video.caption = caption;
        video.context_info = context;
        video.jpeg_thumbnail = thumbnail;
    } else if let Some(audio) = message.audio_message.as_option_mut() {
        audio.context_info = context;
    } else if let Some(sticker) = message.sticker_message.as_option_mut() {
        sticker.context_info = context;
    } else {
        let document = message.document_message.as_option_mut()?;
        document.caption = caption;
        document.context_info = context;
    }
    Some(message)
}

/// Deletes an unfinished file however the transfer ends.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temporary(folder: &Path, kind: &str, row: i64) -> std::io::Result<Temporary> {
    std::fs::create_dir_all(folder)?;
    Ok(Temporary(folder.join(format!("{UNFINISHED}{kind}-{row}"))))
}

const UNFINISHED: &str = "part-";

/// Deletes what an interrupted run left behind.
pub fn delete_unfinished(folder: &Path) {
    let Ok(files) = std::fs::read_dir(folder) else {
        return;
    };
    for file in files.flatten() {
        if file.file_name().to_string_lossy().starts_with(UNFINISHED) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Downloads into the media folder and returns the file's name there, and the new
/// source if the sender's phone had to upload the file again.
pub async fn download(
    client: &Client,
    folder: &Path,
    row: i64,
    media: &Media,
    origin: Origin,
) -> Option<(String, Option<Vec<u8>>)> {
    let part = temporary(folder, "in", row).ok()?;
    let mut message = wa::Message::decode_from_slice(&media.source).ok()?;
    let mut renewed = false;
    if fetch(client, &part.0, &message).await.is_none() {
        let path = ask_again(client, &message, &origin).await?;
        set_path(&mut message, path);
        fetch(client, &part.0, &message).await?;
        renewed = true;
    }
    let (name, path) = media::new_file(folder, &media.name, &media.mime).ok()?;
    if std::fs::rename(&part.0, &path).is_err() {
        media::delete(folder, &name);
        return None;
    }
    if !media.mime.starts_with("image/") || !media.name.is_empty() {
        media::mark_untrusted(&path);
    }
    Some((name, renewed.then(|| message.encode_to_vec())))
}

async fn fetch(client: &Client, to: &Path, message: &wa::Message) -> Option<()> {
    let file = std::fs::File::create(to).ok()?;
    // A little more than the file itself, for a retry.
    let limit = match message.image_message.is_set() || message.sticker_message.is_set() {
        true => 64 << 20,
        false => 2 * media::MAX_FILE + (1 << 20),
    };
    let source = downloadable(message)?;
    client
        .download_to_writer(source, file, DownloadLimits::new(limit, limit))
        .await
        .ok()
        .map(drop)
}

/// WhatsApp keeps files for a few weeks; after that the phone has to upload it again.
async fn ask_again(client: &Client, message: &wa::Message, origin: &Origin) -> Option<String> {
    let key: [u8; 32] = downloadable(message)?.media_key()?.try_into().ok()?;
    let id = MessageId::new(&origin.id).ok()?;
    let author = origin.author.as_ref();
    let request = MediaReuploadRequest {
        target: MessageRef::new(&origin.chat, id, author, author.is_none()).ok()?,
        media_key: &key,
    };
    match client.media_reupload().request(&request).await {
        Ok(MediaRetryResult::Success { direct_path, .. }) => Some(direct_path),
        _ => None,
    }
}

struct Encrypted {
    path: PathBuf,
    size: u64,
}

impl UploadSource for Encrypted {
    fn len(&self) -> u64 {
        self.size
    }

    fn reader_from(&self, offset: u64) -> std::io::Result<Box<dyn Read + Send>> {
        let mut file = std::fs::File::open(&self.path)?;
        file.seek(SeekFrom::Start(offset))?;
        Ok(Box::new(file))
    }
}

/// Uploads one of our own files, a piece at a time, and returns its source.
pub async fn upload(client: &Client, folder: &Path, row: i64, media: &Media) -> Option<Vec<u8>> {
    let kind = match media.mime.split('/').next() {
        _ if !media.name.is_empty() => MediaType::Document,
        Some("video") => MediaType::Video,
        Some("audio") => MediaType::Ptt,
        _ => MediaType::Image,
    };
    let part = temporary(folder, "out", row).ok()?;
    let (from, to) = (folder.join(&media.file), part.0.clone());
    let encrypted = tokio::task::spawn_blocking(move || {
        let from = std::fs::File::open(from).ok()?;
        let to = std::io::BufWriter::new(std::fs::File::create(to).ok()?);
        encrypt_media_streaming(std::io::BufReader::new(from), to, kind).ok()
    });
    let info = encrypted.await.ok()??;
    let size = std::fs::metadata(&part.0).ok()?.len();
    let source = Encrypted {
        path: part.0.clone(),
        size,
    };
    let uploaded = client.upload_stream(source, info, kind).await.ok()?;
    let message = if media.name.is_empty() && media.mime.starts_with("video/") {
        let mut options = VideoOptions::default();
        options.mimetype = Some(media.mime.clone());
        options.duration_seconds = Some(media.seconds);
        let mut message = video_message(uploaded, options);
        if let Some(video) = message.video_message.as_option_mut()
            && media.width > 0
        {
            video.width = Some(media.width);
            video.height = Some(media.height);
        }
        message
    } else if media.name.is_empty() && media.mime.starts_with("audio/") {
        let mut options = AudioOptions::default();
        options.mimetype = Some(media.mime.clone());
        options.duration_seconds = Some(media.seconds);
        options.ptt = Some(true);
        options.waveform = Some(media.thumbnail.clone());
        audio_message(uploaded, options)
    } else if media.name.is_empty() {
        let options = ImageOptions::default().with_mimetype(&*media.mime);
        let mut message = image_message(uploaded, options);
        if let Some(image) = message.image_message.as_option_mut() {
            image.width = Some(media.width);
            image.height = Some(media.height);
        }
        message
    } else {
        let mut options = DocumentOptions::default();
        options.mimetype = Some(media.mime.clone());
        options.file_name = Some(media.name.clone());
        options.title = Some(media.name.clone());
        document_message(uploaded, options)
    };
    Some(message.encode_to_vec())
}
