//! Showing the own screen in a call. Linux asks for it in a way of its own, which Walrust
//! does not know yet, so nothing is offered.
use crate::model::{Picture, Target};
use image::RgbImage;

pub const SIDE: u32 = 1280;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub target: Target,
    pub name: String,
    pub picture: Option<Picture>,
}

pub const fn possible() -> bool {
    false
}

pub fn sources() -> Vec<Source> {
    vec![]
}

pub struct Capture;

impl Capture {
    pub fn start(_: Target, show: impl Fn(Option<Picture>) + Send + 'static) -> Self {
        show(None);
        Self
    }

    pub fn take(&self) -> Option<RgbImage> {
        None
    }
}
