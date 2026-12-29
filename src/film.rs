//! Shows a video inside the window: Windows plays it with its sound, and hands over each
//! picture instead of drawing it itself.
use crate::model::Picture;
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(windows)]
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
#[cfg(windows)]
use windows::Media::Playback::MediaPlayer;
#[cfg(windows)]
use windows::Win32::Foundation::HMODULE;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::IDXGISurface;
#[cfg(windows)]
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface;
#[cfg(windows)]
use windows::core::{Error, Interface, Result};

/// Longest side of a picture; the window is seldom larger, and each has to be copied.
const SIDE: u32 = 900;

/// The latest picture that nobody has looked at yet. An older one is dropped, so a slow
/// window never falls behind the sound.
#[derive(Clone, Default)]
pub struct Latest {
    picture: Arc<Mutex<Option<Picture>>>,
    /// The pixels there are for it on the screen, if that is known.
    room: Arc<Mutex<Option<(u32, u32)>>>,
}

/// Two are equal if they are the same place.
impl PartialEq for Latest {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.picture, &other.picture)
    }
}

impl Eq for Latest {}

impl std::fmt::Debug for Latest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Latest")
    }
}

impl Latest {
    pub fn take(&self) -> Option<Picture> {
        let mut latest = self.picture.lock().unwrap_or_else(PoisonError::into_inner);
        latest.take()
    }

    /// From now on pictures are drawn as large as fits there.
    pub fn set_room(&self, (width, height): (u32, u32)) {
        let known = width > 0 && height > 0;
        *self.room.lock().unwrap_or_else(PoisonError::into_inner) =
            known.then_some((width, height));
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn room(&self) -> Option<(u32, u32)> {
        *self.room.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns whether the one before was taken, so the window has to be told.
    pub fn put(&self, picture: Picture) -> bool {
        let mut latest = self.picture.lock().unwrap_or_else(PoisonError::into_inner);
        latest.replace(picture).is_none()
    }
}

/// Where Windows draws, and a copy of it that can be read.
#[cfg(windows)]
struct Paper {
    size: (u32, u32),
    surface: IDirect3DSurface,
    drawn: ID3D11Texture2D,
    readable: ID3D11Texture2D,
}

/// Turns what a player shows into pictures.
#[cfg(windows)]
pub struct Screen {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    paper: Mutex<Option<Paper>>,
    latest: Latest,
}

// SAFETY: these objects of Direct3D belong to no particular thread, and the context, which
// only one thread may use at a time, is used only while `paper` is locked.
#[cfg(windows)]
unsafe impl Send for Screen {}

#[cfg(windows)]
impl Screen {
    pub fn new(latest: Latest) -> Result<Self> {
        // Without a usable graphics card Windows does it in software.
        let (device, context) =
            device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| device(D3D_DRIVER_TYPE_WARP))?;
        Ok(Self {
            device,
            context,
            paper: Mutex::new(None),
            latest,
        })
    }

    /// Takes the picture that `player` shows now. Returns whether the window must be told.
    pub fn follow(&self, player: &MediaPlayer) -> Result<bool> {
        let session = player.PlaybackSession()?;
        let natural = (session.NaturalVideoWidth()?, session.NaturalVideoHeight()?);
        let room = *self
            .latest
            .room
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let size = match room {
            Some(room) => within(natural, room),
            None => fitting(natural.0, natural.1),
        };
        let mut paper = self.paper.lock().unwrap_or_else(PoisonError::into_inner);
        if paper.as_ref().is_none_or(|p| p.size != size) {
            *paper = Some(self.paper(size)?);
        }
        let paper = paper.as_ref().ok_or_else(Error::empty)?;
        player.CopyFrameToVideoSurface(&paper.surface)?;
        Ok(self.latest.put(self.read(paper)?))
    }

    fn paper(&self, (width, height): (u32, u32)) -> Result<Paper> {
        let drawn = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let readable = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..drawn
        };
        let texture = |of: &D3D11_TEXTURE2D_DESC| {
            let mut made = None;
            // SAFETY: both point to values that outlive the call.
            unsafe { self.device.CreateTexture2D(of, None, Some(&mut made)) }?;
            made.ok_or_else(Error::empty)
        };
        let (drawn, readable) = (texture(&drawn)?, texture(&readable)?);
        let surface: IDXGISurface = drawn.cast()?;
        // SAFETY: the surface is valid and keeps itself alive.
        let surface = unsafe { CreateDirect3D11SurfaceFromDXGISurface(&surface) }?.cast()?;
        Ok(Paper {
            size: (width, height),
            surface,
            drawn,
            readable,
        })
    }

    fn read(&self, paper: &Paper) -> Result<Picture> {
        let (width, height) = paper.size;
        let across = width as usize;
        let mut rgb = vec![0; across * height as usize * 3];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: only one thread at a time gets here, as `paper` is locked. Between Map and
        // Unmap the driver keeps `height` lines of `RowPitch` bytes at `pData`, each at least
        // `width` pixels of 4 bytes.
        unsafe {
            self.context.CopyResource(&paper.readable, &paper.drawn);
            self.context
                .Map(&paper.readable, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for (y, rgb) in rgb.chunks_exact_mut(across * 3).enumerate() {
                let line = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                let line = std::slice::from_raw_parts(line, across * 4);
                pixels::rgb_of_bgra(line, rgb);
            }
            self.context.Unmap(&paper.readable, 0);
        }
        Ok(Picture {
            row: 0,
            width,
            height,
            rgb,
            preview: false,
            full: true,
        })
    }
}

#[cfg(windows)]
fn device(kind: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: the pointers are to values that outlive the call.
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }?;
    device.zip(context).ok_or_else(Error::empty)
}

/// The same shape, as large as fits into `room`. Four times as many pixels as a phone films
/// would only be slow.
pub(crate) fn within(natural: (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let room = (room.0.min(1920), room.1.min(1920));
    pixels::fitting(natural, room)
}

/// The same shape with no side above [`SIDE`], and never empty.
pub(crate) fn fitting(width: u32, height: u32) -> (u32, u32) {
    let most = width.max(height).max(1);
    let to = |v: u32| match most > SIDE {
        true => (u64::from(v) * u64::from(SIDE) / u64::from(most)) as u32,
        false => v,
    };
    (to(width).max(1), to(height).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_films_are_made_smaller_and_keep_their_shape() {
        assert_eq!(fitting(1080, 1920), (506, 900));
        assert_eq!(fitting(640, 360), (640, 360));
        assert_eq!(fitting(0, 0), (1, 1));
        assert_eq!(fitting(20_000, 1), (900, 1));
        assert_eq!(within((640, 360), (1280, 900)), (1280, 720));
        assert_eq!(within((0, 0), (1280, 900)), (900, 900));
    }

    #[test]
    fn only_the_latest_picture_is_kept() {
        let picture = |row| Picture {
            row,
            width: 1,
            height: 1,
            rgb: vec![0; 3],
            preview: false,
            full: true,
        };
        let latest = Latest::default();
        assert!(latest.put(picture(1)) && !latest.put(picture(2)));
        assert_eq!(latest.take().map(|p| p.row), Some(2));
        assert!(latest.take().is_none() && latest.put(picture(3)));
    }
}
