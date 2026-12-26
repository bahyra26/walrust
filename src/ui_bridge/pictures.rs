//! Pictures kept decoded for the window, within limits.
use super::ui::{AppWindow, PictureView};
use crate::model::{Command, Picture};
use crate::view;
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
                side: (view::PHOTO_SIDE * scale) as u32,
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
            image: shown.map_or_else(Image::default, |s| {
                s.used = self.clock;
                s.image.clone()
            }),
        }
    }

    pub(super) fn add(&mut self, p: Picture) {
        let id = p.row as i32;
        if !p.preview {
            self.waiting.remove(&id);
        }
        self.clock += 1;
        let shown = Shown {
            bytes: p.rgb.len(),
            preview: p.preview,
            used: self.clock,
            image: to_image(&p),
        };
        self.shown.insert(id, shown);
        while self.shown.values().map(|s| s.bytes).sum::<usize>() > PICTURE_CACHE {
            let oldest = self.shown.iter().min_by_key(|(_, s)| s.used);
            let Some((&oldest, _)) = oldest.filter(|(old, _)| **old != id) else {
                break;
            };
            self.shown.remove(&oldest);
        }
    }

    pub(super) fn fail(&mut self, id: i32) {
        self.waiting.remove(&id);
        self.failed.insert(id);
    }

    pub(super) fn clear(&mut self) {
        self.shown.clear();
        self.waiting.clear();
        self.failed.clear();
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

    pub(super) fn add(&mut self, id: String, picture: Option<&Picture>) {
        self.waiting.remove(&id);
        self.clock += 1;
        let image = picture.map_or_else(Image::default, round_image);
        self.shown.insert(id, (image, self.clock));
        if self.shown.len() > AVATAR_CACHE
            && let Some(oldest) = self.shown.iter().min_by_key(|(_, s)| s.1)
        {
            let oldest = oldest.0.clone();
            self.shown.remove(&oldest);
        }
    }

    pub(super) fn clear(&mut self) {
        self.shown.clear();
        self.waiting.clear();
    }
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
    if p.alpha {
        return Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
            &p.rgb, p.width, p.height,
        ));
    }
    Image::from_rgb8(SharedPixelBuffer::clone_from_slice(
        &p.rgb, p.width, p.height,
    ))
}
