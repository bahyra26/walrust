//! Pictures kept decoded for the window, within limits.
use super::ui::{AppWindow, PictureView};
use crate::model::{Command, Picture};
use crate::view;
use pixels as fine;
use slint::{ComponentHandle, Image, SharedPixelBuffer};
use std::collections::{HashMap, HashSet};
use tokio::sync::mpsc::UnboundedSender;

/// Decoded photos of the bubbles in view and some around them. Separate from [`State`],
/// because the window asks for pictures while the state is being changed.
pub(super) struct Pictures {
    pub(super) commands: UnboundedSender<Command>,
    pub(super) window: slint::Weak<AppWindow>,
    pub(super) shown: HashMap<i32, Shown>,
    pub(super) waiting: HashSet<i32>,
    pub(super) failed: HashSet<i32>,
    /// Small and round, and whether made from a preview.
    pub(super) round: HashMap<i32, (Image, bool)>,
    pub(super) clock: u64,
}

pub(super) struct Shown {
    pub(super) image: Image,
    pub(super) bytes: usize,
    pub(super) preview: bool,
    pub(super) used: u64,
}

pub(super) const PICTURE_CACHE: usize = 32 << 20;

impl Pictures {
    pub(super) fn get(&mut self, id: i32) -> PictureView {
        self.clock += 1;
        let missing = self.shown.get(&id).is_none_or(|s| s.preview);
        if missing && !self.failed.contains(&id) && self.waiting.insert(id) {
            let scale = self
                .window
                .upgrade()
                .map_or(1., |w| w.window().scale_factor());
            let _ = self.commands.send(Command::LoadPicture {
                row: id.into(),
                // More, since only the middle of high ones is shown.
                side: (view::PHOTO_SIDE * scale * 1.5) as u32,
                full: false,
            });
        }
        let shown = self.shown.get_mut(&id);
        PictureView {
            state: match &shown {
                _ if self.failed.contains(&id) => 2,
                Some(_) => 1,
                None => 0,
            },
            moves: false,
            rough: shown.as_ref().is_some_and(|s| s.preview),
            image: shown.map_or_else(Image::default, |s| {
                s.used = self.clock;
                s.image.clone()
            }),
        }
    }

    /// Empty until the picture is there.
    pub(super) fn thumb(&mut self, id: i32) -> Image {
        if let Some((image, false)) = self.round.get(&id) {
            return image.clone();
        }
        let image = self.get(id).image;
        let Some(preview) = self.shown.get(&id).map(|s| s.preview) else {
            return Image::default();
        };
        let small = round_thumb(&image);
        // Only those of one day are asked for, but the app can run for weeks.
        if self.round.len() > 200 {
            self.round.clear();
        }
        self.round.insert(id, (small.clone(), preview));
        small
    }

    pub(super) fn add(&mut self, p: Picture) {
        let id = p.row as i32;
        if !p.preview {
            self.waiting.remove(&id);
        }
        // A map that was missing can be drawn later.
        self.failed.remove(&id);
        self.clock += 1;
        let shown = Shown {
            bytes: p.rgb.len(),
            preview: p.preview,
            used: self.clock,
            image: to_image(&p),
        };
        self.shown.insert(id, shown);
        self.keep(PICTURE_CACHE);
    }

    /// Lets go of those that were not used for the longest time, but never of the last one.
    fn keep(&mut self, most: usize) {
        while self.shown.len() > 1 && self.shown.values().map(|s| s.bytes).sum::<usize>() > most {
            let oldest = self.shown.iter().min_by_key(|(_, s)| s.used);
            let Some(oldest) = oldest.map(|(id, _)| *id) else {
                break;
            };
            self.shown.remove(&oldest);
        }
    }

    /// Nobody looks at the window: what is on screen fits into this, the rest is loaded
    /// again when it is needed.
    pub(super) fn rest(&mut self) {
        self.keep(PICTURE_CACHE / 8);
        self.round.clear();
    }

    /// The file of a small preview is here now.
    pub(super) fn sharpen(&mut self, id: i32) -> bool {
        self.shown.get(&id).is_some_and(|s| s.preview) && self.waiting.remove(&id)
    }

    pub(super) fn fail(&mut self, id: i32) {
        self.waiting.remove(&id);
        self.failed.insert(id);
    }

    pub(super) fn clear(&mut self) {
        self.shown.clear();
        self.waiting.clear();
        self.failed.clear();
        self.round.clear();
    }
}

/// Profile photos of the chats in view and some around them; a small one is about 27 kB.
pub(super) struct Avatars {
    pub(super) commands: UnboundedSender<Command>,
    /// The image, empty without a photo, and when it was last used.
    pub(super) shown: HashMap<String, (Image, u64)>,
    pub(super) waiting: HashSet<String>,
    pub(super) clock: u64,
}

pub(super) const AVATAR_CACHE: usize = 200;

impl Avatars {
    pub(super) fn get(&mut self, id: &str) -> Image {
        if id.is_empty() {
            return Image::default();
        }
        self.clock += 1;
        if let Some((image, used)) = self.shown.get_mut(id) {
            *used = self.clock;
            return image.clone();
        }
        if self.waiting.insert(id.into()) {
            let _ = self.commands.send(Command::LoadAvatar { id: id.into() });
        }
        Image::default()
    }

    /// The one we have, with its corners.
    pub(super) fn square(&self, id: &str) -> Image {
        let round = self.shown.get(id).and_then(|(image, _)| image.to_rgba8());
        round.map_or_else(Image::default, |round| {
            let rgb: Vec<u8> = round
                .as_slice()
                .iter()
                .flat_map(|p| [p.r, p.g, p.b])
                .collect();
            let (w, h) = (round.width(), round.height());
            Image::from_rgb8(SharedPixelBuffer::clone_from_slice(&rgb, w, h))
        })
    }

    pub(super) fn add(&mut self, id: String, picture: Option<&Picture>) {
        self.waiting.remove(&id);
        self.clock += 1;
        let image = picture.map_or_else(Image::default, round_image);
        self.shown.insert(id, (image, self.clock));
        self.keep(AVATAR_CACHE);
    }

    fn keep(&mut self, most: usize) {
        while self.shown.len() > most
            && let Some(oldest) = self.shown.iter().min_by_key(|(_, s)| s.1)
        {
            let oldest = oldest.0.clone();
            self.shown.remove(&oldest);
        }
    }

    pub(super) fn rest(&mut self) {
        self.keep(AVATAR_CACHE / 4);
    }

    pub(super) fn clear(&mut self) {
        self.shown.clear();
        self.waiting.clear();
    }
}

/// The middle of a picture as a small circle.
fn round_thumb(image: &Image) -> Image {
    const SIDE: u32 = 112;
    let Some(from) = image.to_rgb8() else {
        return Image::default();
    };
    let size = (from.width(), from.height());
    round_image(&Picture {
        row: 0,
        width: SIDE,
        height: SIDE,
        rgb: fine::draw_rgb(
            from.as_bytes(),
            size,
            fine::middle(size, (SIDE, SIDE)),
            (SIDE, SIDE),
        ),
        preview: false,
        full: false,
    })
}

/// Pictures drawn for their place on the screen. The window asks for all of them again
/// whenever one of them changes.
#[derive(Default)]
pub(super) struct Drawn {
    /// The last used one at the end.
    kept: Vec<Kept>,
}

struct Kept {
    /// Its pixels stay where they are as long as this is kept, so their place names it.
    from: Image,
    size: (u32, u32),
    whole: bool,
    corner: u32,
    drawn: Image,
}

/// Bytes of drawn pictures.
const DRAWN_CACHE: usize = 12 << 20;

impl Drawn {
    pub(super) fn rest(&mut self) {
        self.kept.clear();
    }

    /// `corner` is how round its corners are.
    pub(super) fn get(
        &mut self,
        photo: &Image,
        (width, height): (f32, f32),
        whole: bool,
        corner: f32,
    ) -> Image {
        let size = (width.round() as u32, height.round() as u32);
        let corner = corner.round() as u32;
        let place = place(photo);
        let same = |k: &Kept| {
            (k.size, k.whole, k.corner) == (size, whole, corner) && self::place(&k.from) == place
        };
        if place != 0
            && let Some(at) = self.kept.iter().position(same)
        {
            let found = self.kept.remove(at);
            let drawn = found.drawn.clone();
            self.kept.push(found);
            return drawn;
        }
        let mut drawn = fine(photo, width, height, whole);
        if corner > 0 {
            drawn = cut_corners(drawn, corner);
        }
        self.kept.push(Kept {
            from: photo.clone(),
            size,
            whole,
            corner,
            drawn: drawn.clone(),
        });
        let bytes = |k: &Kept| {
            let size = |i: &Image| i.size().width as usize * i.size().height as usize * 4;
            size(&k.drawn) + size(&k.from)
        };
        let mut all: usize = self.kept.iter().map(bytes).sum();
        while all > DRAWN_CACHE && !self.kept.is_empty() {
            all -= bytes(&self.kept.remove(0));
        }
        drawn
    }
}

fn cut_corners(photo: Image, corner: u32) -> Image {
    let Some(mut pixels) = photo.to_rgba8_premultiplied() else {
        return photo;
    };
    let (w, h) = (pixels.width(), pixels.height());
    let corner = corner.min(w / 2).min(h / 2);
    let radius = corner as f32;
    let all = pixels.make_mut_slice();
    for y in 0..corner {
        for x in 0..corner {
            let away = (radius - x as f32 - 0.5).hypot(radius - y as f32 - 0.5);
            let inside = (radius - away + 0.5).clamp(0., 1.);
            for (x, y) in [
                (x, y),
                (w - 1 - x, y),
                (x, h - 1 - y),
                (w - 1 - x, h - 1 - y),
            ] {
                let p = &mut all[(y * w + x) as usize];
                for c in [&mut p.r, &mut p.g, &mut p.b, &mut p.a] {
                    *c = (f32::from(*c) * inside) as u8;
                }
            }
        }
    }
    Image::from_rgba8_premultiplied(pixels)
}

/// Where the pixels lie in memory; 0 if there are none.
fn place(photo: &Image) -> usize {
    let rgb = photo.to_rgb8().map(|p| p.as_bytes().as_ptr() as usize);
    let rgba = || photo.to_rgba8().map(|p| p.as_bytes().as_ptr() as usize);
    rgb.or_else(rgba).unwrap_or(0)
}

/// `photo` for a space of so many pixels on the screen: all of it, or the middle.
fn fine(photo: &Image, width: f32, height: f32, whole: bool) -> Image {
    let size = photo.size();
    let from = (size.width, size.height);
    let to = (width.round() as u32, height.round() as u32);
    if from.0 == 0 || from.1 == 0 || to.0 == 0 || to.1 == 0 {
        return Image::default();
    }
    if whole {
        let to = fine::fitting(from, to);
        draw(photo, fine::middle(from, from), to)
    } else {
        draw(photo, fine::middle(from, to), to)
    }
}

/// The part of `photo` at these shares of its size.
pub(super) fn fine_part(photo: &Image, part: (f32, f32, f32, f32), to: (f32, f32)) -> Image {
    let size = photo.size();
    let (w, h) = (size.width as f32, size.height as f32);
    let part = fine::Part {
        x: part.0 * w,
        y: part.1 * h,
        width: part.2 * w,
        height: part.3 * h,
    };
    draw(photo, part, (to.0.round() as u32, to.1.round() as u32))
}

fn draw(photo: &Image, part: fine::Part, to: (u32, u32)) -> Image {
    // Larger than any screen: something is not laid out yet.
    if to.0.max(to.1) > 16_000 {
        return Image::default();
    }
    if let Some(from) = photo.to_rgb8() {
        let new = fine::draw_rgb(from.as_bytes(), (from.width(), from.height()), part, to);
        return Image::from_rgb8(SharedPixelBuffer::clone_from_slice(&new, to.0, to.1));
    }
    let Some(from) = photo.to_rgba8_premultiplied() else {
        return Image::default();
    };
    let new = fine::draw_rgba(from.as_bytes(), (from.width(), from.height()), part, to);
    Image::from_rgba8_premultiplied(SharedPixelBuffer::clone_from_slice(&new, to.0, to.1))
}

/// Cut to a circle here: the renderer cannot do that.
pub(super) fn round_image(p: &Picture) -> Image {
    let (w, h) = (p.width as f32, p.height as f32);
    let radius = w.min(h) / 2.;
    let mut rgba = Vec::with_capacity((p.width * p.height * 4) as usize);
    for (i, pixel) in p.rgb.as_chunks::<3>().0.iter().enumerate() {
        let (x, y) = (i as u32 % p.width, i as u32 / p.width);
        let away = (x as f32 + 0.5 - w / 2.).hypot(y as f32 + 0.5 - h / 2.);
        rgba.extend_from_slice(pixel);
        rgba.push(((radius - away + 0.5).clamp(0., 1.) * 255.) as u8);
    }
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
        &rgba, p.width, p.height,
    ))
}

pub(super) fn to_image(p: &Picture) -> Image {
    Image::from_rgb8(SharedPixelBuffer::clone_from_slice(
        &p.rgb, p.width, p.height,
    ))
}
