//! Shows PDF files in the window. Windows itself reads them, one page at a time; here only
//! what is looked at is drawn. Nothing in a file is run or followed.
use crate::model::Picture;
#[cfg(windows)]
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
#[cfg(windows)]
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
#[cfg(windows)]
use windows::Graphics::Imaging::BitmapEncoder;
#[cfg(windows)]
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
#[cfg(windows)]
use windows::core::Result;
#[cfg(target_os = "linux")]
#[path = "linux/pdf.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::pages;
#[cfg(target_os = "linux")]
use linux::{draw, read, sizes};

/// Larger files are for a program made for them.
const MOST: u64 = 200 << 20;
const PAGES: u32 = 3000;
/// Pixels of one page, whatever shape it claims to have.
const PIXELS: f32 = 12e6;
/// Pages waiting to be drawn. While somebody scrolls fast, the oldest are not worth it.
const WAITING: usize = 16;

/// What the reader has to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    /// How high every page is, in thousandths of its width.
    Opened(Vec<u32>),
    /// Damaged, too large, or closed with a password.
    Failed,
    /// `None` if it was not drawn. `width` is the one that was asked for.
    Page {
        page: u32,
        width: u32,
        picture: Option<Picture>,
    },
}

/// Reads on its own thread, which ends when this is dropped.
pub struct Reader {
    ask: Sender<(u32, u32)>,
}

impl Reader {
    pub fn open(path: &Path, tell: impl Fn(Told) + Send + 'static) -> std::io::Result<Self> {
        let (ask, asked) = channel();
        let path = path.to_owned();
        std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || work(path, &asked, &tell))?;
        Ok(Self { ask })
    }

    /// Asks for a page so many pixels wide.
    pub fn draw(&self, page: u32, width: u32) {
        // Fails only if the file could not be read.
        let _ = self.ask.send((page, width));
    }
}

fn work(path: PathBuf, asked: &Receiver<(u32, u32)>, tell: &impl Fn(Told)) {
    let opened = read(&path).and_then(|d| sizes(&d).ok().map(|s| (d, s)));
    let Some((document, sizes)) = opened.filter(|(_, s)| !s.is_empty()) else {
        return tell(Told::Failed);
    };
    tell(Told::Opened(sizes));
    let mut waiting = vec![];
    while let Ok(first) = asked.recv() {
        waiting.push(first);
        while !waiting.is_empty() {
            waiting.extend(asked.try_iter());
            let late = waiting.len().saturating_sub(WAITING);
            for (page, width) in waiting.drain(..late) {
                let picture = None;
                tell(Told::Page {
                    page,
                    width,
                    picture,
                });
            }
            // What was asked for last is on screen now.
            if let Some((page, width)) = waiting.pop() {
                tell(Told::Page {
                    page,
                    width,
                    picture: draw(&document, page, width),
                });
            }
        }
    }
}

#[cfg(windows)]
fn read(path: &Path) -> Option<PdfDocument> {
    if std::fs::metadata(path).ok()?.len() > MOST {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let open = || -> Result<PdfDocument> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        PdfDocument::LoadFromStreamAsync(&stream)?.join()
    };
    open().ok()
}

/// How many pages a file has; 0 if it cannot be read.
#[cfg(windows)]
pub fn pages(path: &Path) -> u32 {
    read(path).and_then(|d| d.PageCount().ok()).unwrap_or(0)
}

#[cfg(windows)]
fn sizes(document: &PdfDocument) -> Result<Vec<u32>> {
    let size = |i| {
        let size = document.GetPage(i)?.Size()?;
        Ok((shape(size) * 1000.).round() as u32)
    };
    (0..document.PageCount()?.min(PAGES)).map(size).collect()
}

/// A page as flat as a line would make the list endless or empty.
#[cfg(windows)]
fn shape(size: windows::Foundation::Size) -> f32 {
    (size.Height / size.Width.max(1.)).clamp(0.05, 20.)
}

#[cfg(windows)]
fn draw(document: &PdfDocument, page: u32, width: u32) -> Option<Picture> {
    let paint = || -> Result<Vec<u8>> {
        let page = document.GetPage(page)?;
        let shape = shape(page.Size()?);
        let width = (width as f32).min((PIXELS / shape).sqrt()).max(1.);
        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth(width as u32)?;
        options.SetDestinationHeight((width * shape).round().max(1.) as u32)?;
        // Not compressed: it is unpacked again right away.
        options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?
            .join()?;
        let length = stream.Size()? as u32;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(length)?.join()?;
        let mut bytes = vec![0; length as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = paint().ok()?;
    let format = image::ImageFormat::Bmp;
    let image = image::load(Cursor::new(bytes), format).ok()?.into_rgb8();
    Some(Picture {
        row: page.into(),
        width: image.width(),
        height: image.height(),
        rgb: image.into_raw(),
        preview: false,
        full: false,
    })
}

/// A small file with a red box at the bottom left of each of its pages, for the tests.
#[doc(hidden)]
pub fn sample(pages: usize) -> Vec<u8> {
    let mut parts = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_string()];
    let kids: Vec<_> = (0..pages).map(|i| format!("{} 0 R", 4 + i)).collect();
    let kids = kids.join(" ");
    parts.push(format!(
        "<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 200 300] >>"
    ));
    let paint = "1 0 0 rg 0 0 100 150 re f";
    parts.push(format!(
        "<< /Length {} >>\nstream\n{paint}\nendstream",
        paint.len()
    ));
    let page = "<< /Type /Page /Parent 2 0 R /Contents 3 0 R /Resources << >> >>";
    parts.extend((0..pages).map(|_| page.to_string()));
    let mut file = "%PDF-1.4\n".to_string();
    let mut places = vec![];
    for (i, part) in parts.iter().enumerate() {
        places.push(file.len());
        file += &format!("{} 0 obj\n{part}\nendobj\n", i + 1);
    }
    let start = file.len();
    file += &format!("xref\n0 {}\n0000000000 65535 f \n", parts.len() + 1);
    for place in places {
        file += &format!("{place:010} 00000 n \n");
    }
    let size = parts.len() + 1;
    file += &format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n");
    file.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn open(name: &str, bytes: &[u8]) -> (Reader, Receiver<Told>, PathBuf) {
        let name = format!("walrust-pdf-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).unwrap();
        let (tell, told) = channel();
        let tell = move |t| {
            let _ = tell.send(t);
        };
        (Reader::open(&path, tell).unwrap(), told, path)
    }

    #[test]
    #[cfg_attr(feature = "pretend-old", ignore = "needs Windows 10")]
    fn pages_are_drawn_in_the_size_that_is_asked_for() {
        let (reader, told, path) = open("good", &sample(3));
        let wait = || told.recv_timeout(Duration::from_secs(20)).unwrap();
        let Told::Opened(sizes) = wait() else {
            panic!("not opened")
        };
        assert_eq!(sizes, [1500; 3]);
        reader.draw(2, 400);
        let Told::Page {
            page: 2,
            width: 400,
            picture: Some(p),
        } = wait()
        else {
            panic!("not drawn")
        };
        assert_eq!((p.width, p.height), (400, 600));
        let at = |x: usize, y: usize| p.rgb[(y * 400 + x) * 3..][..3].to_vec();
        assert_eq!(at(50, 550), [255, 0, 0]);
        assert_eq!(at(350, 50), [255, 255, 255]);
        // One that is not there does not end the reader.
        reader.draw(9, 400);
        assert!(matches!(wait(), Told::Page { picture: None, .. }));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn what_is_no_pdf_is_refused() {
        for (name, bytes) in [("text", b"bukan pdf".as_slice()), ("empty", b"")] {
            let (_reader, told, path) = open(name, bytes);
            let first = told.recv_timeout(Duration::from_secs(20)).unwrap();
            assert!(matches!(first, Told::Failed));
            std::fs::remove_file(path).unwrap();
        }
    }
}
