//! PDF files shown in the window.
use super::*;
use crate::pdf::{Reader, Told};

/// Bytes of drawn pages.
const MOST: usize = 40 << 20;

/// The drawn pages of the open file. Separate from [`State`] for the same reason as
/// [`Pictures`].
#[derive(Default)]
pub(super) struct Papers {
    reader: Option<Reader>,
    /// By page: how wide it was asked for, and when it was last looked at.
    drawn: HashMap<u32, (u32, Image, u64)>,
    waiting: HashSet<(u32, u32)>,
    clock: u64,
}

impl Papers {
    /// The page as it is now. A sharper one follows if this has another size.
    pub(super) fn get(&mut self, page: i32, width: f32) -> Image {
        let (Ok(page), width) = (u32::try_from(page), width.round() as u32) else {
            return Image::default();
        };
        self.clock += 1;
        let known = self.drawn.get_mut(&page);
        let sharp = known.as_ref().is_some_and(|k| k.0 == width);
        if let Some(reader) = &self.reader
            && !sharp
            && width > 0
            && self.waiting.insert((page, width))
        {
            reader.draw(page, width);
        }
        known.map_or_else(Image::default, |(_, image, used)| {
            *used = self.clock;
            image.clone()
        })
    }

    pub(super) fn add(&mut self, page: u32, width: u32, picture: Option<&model::Picture>) {
        self.waiting.remove(&(page, width));
        let Some(picture) = picture else { return };
        self.clock += 1;
        self.drawn
            .insert(page, (width, to_image(picture), self.clock));
        let bytes = |i: &Image| i.size().width as usize * i.size().height as usize * 3;
        while self.drawn.len() > 1 && self.drawn.values().map(|d| bytes(&d.1)).sum::<usize>() > MOST
        {
            let oldest = self.drawn.iter().min_by_key(|(_, d)| d.2);
            let Some(oldest) = oldest.map(|(page, _)| *page) else {
                break;
            };
            self.drawn.remove(&oldest);
        }
    }
}

impl State {
    /// Whether this document can be read here.
    pub(super) fn is_paper(m: &Message) -> bool {
        let name = m.media.as_ref().map_or("", |f| &f.name);
        m.kind == model::Kind::Document && media::extension(name) == "pdf"
    }

    pub(super) fn open_paper(&mut self, m: &Message) {
        *self.papers.borrow_mut() = Papers::default();
        let row = m.cursor.row;
        self.reading = Some(m.clone());
        self.bridge(|b| {
            b.set_paper_name(m.media.as_ref().map_or("", |f| &f.name).into());
            b.set_paper_pages(Default::default());
            b.set_paper_state(0);
            b.set_paper_open(true);
        });
        // The file, wherever it is by now.
        self.send(Command::PlayFile { row });
    }

    /// Whether the file of this message is waited for.
    pub(super) fn is_reading(&self, row: i64) -> bool {
        self.reading.as_ref().is_some_and(|m| m.cursor.row == row)
    }

    pub(super) fn paper_here(&mut self, row: i64, path: &std::path::Path) {
        let queue = self.queue.clone();
        let tell = move |told| queue.send(UiUpdate::Paper { row, told });
        match Reader::open(path, tell) {
            Ok(reader) => self.papers.borrow_mut().reader = Some(reader),
            Err(_) => self.paper_failed(),
        }
    }

    pub(super) fn paper_failed(&self) {
        self.bridge(|b| b.set_paper_state(2));
    }

    pub(super) fn paper_told(&mut self, told: Told) {
        match told {
            Told::Opened(sizes) => self.bridge(|b| {
                let shape = sizes.iter().map(|s| *s as f32 / 1000.);
                b.set_paper_pages(ModelRc::new(VecModel::from(shape.collect::<Vec<_>>())));
                b.set_paper_state(1);
            }),
            Told::Failed => self.paper_failed(),
            Told::Page {
                page,
                width,
                picture,
            } => {
                let mut papers = self.papers.borrow_mut();
                papers.add(page, width, picture.as_ref());
                drop(papers);
                self.bridge(|b| b.set_paper_version(b.get_paper_version().wrapping_add(1)));
            }
        }
    }

    pub(super) fn close_paper(&mut self) {
        if self.reading.take().is_some() {
            *self.papers.borrow_mut() = Papers::default();
            self.bridge(|b| {
                b.set_paper_open(false);
                b.set_paper_pages(Default::default());
            });
            self.focus_back();
        }
    }
}
