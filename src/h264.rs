//! The video format of calls. Windows itself does the work, so nothing is shipped for it.
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, CLSID_MSH264EncoderMFT, CODECAPI_AVDecNumWorkerThreads,
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFMediaBuffer,
    IMFMediaType, IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_VERSION, MFMediaType_Video, MFSTARTUP_LITE,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, eAVEncCommonRateControlMode_CBR,
    eAVEncH264VProfile_ConstrainedBase,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Variant::VARIANT;
pub use windows::core::Result;
use windows::core::{Error, GUID, HRESULT, Interface, PCSTR, s, w};

/// Pictures per second, as the phones send them.
pub const PACE: u32 = 15;
/// Bits per second. Enough for a face at 640 by 480, and little enough for mobile data.
pub const RATE: u32 = 800_000;
/// The same for a screen: fine letters in a larger picture, which seldom moves.
pub const SCREEN_RATE: u32 = 1_500_000;
/// Pictures until a whole one is sent without being asked for: ten seconds.
const WHOLE: u32 = PACE * 10;
/// No picture of a call is larger, coded or not.
const LARGEST: usize = 16 << 20;
/// Of a second, as Windows counts time here.
const TICKS: i64 = 10_000_000;

/// The size of a picture, and three bytes for each of its pixels.
pub type Plain = ((u32, u32), Vec<u8>);

type Make = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type MakeBuffer = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;

/// Editions of Windows without media have no such file. Were it linked like the others,
/// Walrust would not even start there.
struct Platform {
    media_type: Make,
    sample: Make,
    buffer: MakeBuffer,
}

impl Platform {
    fn get() -> Result<&'static Self> {
        static LOADED: OnceLock<Option<Platform>> = OnceLock::new();
        let loaded = LOADED.get_or_init(|| Self::load().ok());
        loaded.as_ref().ok_or_else(Error::empty)
    }

    fn load() -> Result<Self> {
        // SAFETY: the library stays loaded, and these are the types that its functions have.
        unsafe {
            let library = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let find = |name: PCSTR| GetProcAddress(library, name).ok_or_else(Error::from_thread);
            type Found = unsafe extern "system" fn() -> isize;
            type Start = unsafe extern "system" fn(u32, u32) -> HRESULT;
            let start = std::mem::transmute::<Found, Start>(find(s!("MFStartup"))?);
            start(MF_VERSION, MFSTARTUP_LITE).ok()?;
            Ok(Self {
                media_type: std::mem::transmute::<Found, Make>(find(s!("MFCreateMediaType"))?),
                sample: std::mem::transmute::<Found, Make>(find(s!("MFCreateSample"))?),
                buffer: std::mem::transmute::<Found, MakeBuffer>(find(s!("MFCreateMemoryBuffer"))?),
            })
        }
    }

    /// An empty description of a video in this format.
    fn video(&self, format: &GUID) -> Result<IMFMediaType> {
        // SAFETY: on success the function has written an object that is ours.
        unsafe {
            let mut made = std::ptr::null_mut();
            (self.media_type)(&mut made).ok()?;
            let made = IMFMediaType::from_raw(made);
            made.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            made.SetGUID(&MF_MT_SUBTYPE, format)?;
            Ok(made)
        }
    }

    fn sample(&self, room: u32) -> Result<(IMFSample, IMFMediaBuffer)> {
        // SAFETY: on success the functions have written objects that are ours.
        unsafe {
            let (mut sample, mut buffer) = (std::ptr::null_mut(), std::ptr::null_mut());
            (self.sample)(&mut sample).ok()?;
            let sample = IMFSample::from_raw(sample);
            (self.buffer)(room, &mut buffer).ok()?;
            let buffer = IMFMediaBuffer::from_raw(buffer);
            sample.AddBuffer(&buffer)?;
            Ok((sample, buffer))
        }
    }
}

/// Two numbers as Windows keeps them in one.
const fn pair(high: u32, low: u32) -> u64 {
    (high as u64) << 32 | low as u64
}

const fn unpair(both: u64) -> (u32, u32) {
    ((both >> 32) as u32, both as u32)
}

/// What the encoder and the decoder have in common. It belongs to the thread that made it.
struct Machine {
    platform: &'static Platform,
    transform: IMFTransform,
    pictures: i64,
}

enum Step {
    Made(Vec<u8>),
    /// The decoder found out the size of the pictures.
    Changed,
    Hungry,
}

impl Machine {
    fn new(kind: &GUID) -> Result<Self> {
        let platform = Platform::get()?;
        // SAFETY: plain calls. It does not matter if the thread was prepared before.
        let transform = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(kind, None, CLSCTX_INPROC_SERVER)?
        };
        Ok(Self {
            platform,
            transform,
            pictures: 0,
        })
    }

    fn begin(&self) -> Result<()> {
        // SAFETY: both messages carry nothing.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
        }
    }

    fn give(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() || bytes.len() > LARGEST {
            return Err(Error::empty());
        }
        let length = bytes.len() as u32;
        let (sample, buffer) = self.platform.sample(length)?;
        let each = TICKS / i64::from(PACE);
        // SAFETY: the buffer has room for `length` bytes, and is ours until it is unlocked.
        unsafe {
            let mut to = std::ptr::null_mut();
            buffer.Lock(&mut to, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(length)?;
            sample.SetSampleTime(self.pictures * each)?;
            sample.SetSampleDuration(each)?;
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        self.pictures += 1;
        Ok(())
    }

    fn take(&self) -> Result<Step> {
        // SAFETY: `out` holds one object at most, which is taken out again exactly once.
        unsafe {
            let info = self.transform.GetOutputStreamInfo(0)?;
            let own = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            let sample = match own {
                true => None,
                false => Some(self.platform.sample(info.cbSize.max(1))?.0),
            };
            let mut out = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(sample),
                ..Default::default()
            }];
            let mut status = 0;
            let made = self.transform.ProcessOutput(0, &mut out, &mut status);
            let sample = ManuallyDrop::take(&mut out[0].pSample);
            drop(ManuallyDrop::take(&mut out[0].pEvents));
            match made {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(Step::Hungry),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => return Ok(Step::Changed),
                Err(e) => return Err(e),
            }
            let sample = sample.ok_or_else(Error::empty)?;
            read(&sample.ConvertToContiguousBuffer()?).map(Step::Made)
        }
    }
}

fn read(buffer: &IMFMediaBuffer) -> Result<Vec<u8>> {
    let (mut from, mut length) = (std::ptr::null_mut(), 0);
    // SAFETY: while it is locked there are `length` bytes at `from`.
    unsafe {
        buffer.Lock(&mut from, None, Some(&mut length))?;
        let bytes = match from.is_null() {
            true => vec![],
            false => std::slice::from_raw_parts(from, length as usize).to_vec(),
        };
        buffer.Unlock()?;
        Ok(bytes)
    }
}

pub struct Encoder {
    machine: Machine,
    settings: ICodecAPI,
    /// What a decoder has to know before the first picture.
    header: Vec<u8>,
    size: (u32, u32),
}

impl Encoder {
    /// For pictures of this size, both sides even, with so many bits per second.
    pub fn new(size: (u32, u32), rate: u32) -> Result<Self> {
        let machine = Machine::new(&CLSID_MSH264EncoderMFT)?;
        let settings: ICodecAPI = machine.transform.cast()?;
        let describe = |format: &GUID| -> Result<IMFMediaType> {
            let kind = machine.platform.video(format)?;
            // SAFETY: plain calls.
            unsafe {
                kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(size.0, size.1))?;
                kind.SetUINT64(&MF_MT_FRAME_RATE, pair(PACE, 1))?;
                kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            }
            Ok(kind)
        };
        let coded = describe(&MFVideoFormat_H264)?;
        // SAFETY: plain calls, in the order that Windows asks for.
        let header = unsafe {
            coded.SetUINT32(&MF_MT_AVG_BITRATE, rate)?;
            let profile = eAVEncH264VProfile_ConstrainedBase.0 as u32;
            coded.SetUINT32(&MF_MT_MPEG2_PROFILE, profile)?;
            let mode = eAVEncCommonRateControlMode_CBR.0 as u32;
            settings.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(mode))?;
            settings.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(rate))?;
            settings.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(WHOLE))?;
            // Otherwise it holds pictures back to look ahead.
            settings.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true))?;
            machine.transform.SetOutputType(0, &coded, 0)?;
            let plain = describe(&MFVideoFormat_NV12)?;
            machine.transform.SetInputType(0, &plain, 0)?;
            blob(&machine.transform.GetOutputCurrentType(0)?)
        };
        machine.begin()?;
        Ok(Self {
            machine,
            settings,
            header,
            size,
        })
    }

    /// The next picture, as [`pixels::nv12_of_rgb`] makes it. `whole` asks for one that does
    /// not build on those before.
    pub fn encode(&mut self, nv12: &[u8], whole: bool) -> Result<Vec<Vec<u8>>> {
        if nv12.len() != (self.size.0 * self.size.1 * 3 / 2) as usize {
            return Err(Error::empty());
        }
        if whole {
            let one = VARIANT::from(1u32);
            // SAFETY: the value outlives the call.
            unsafe {
                self.settings
                    .SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &one)
            }?;
        }
        self.machine.give(nv12)?;
        let mut made = vec![];
        while let Step::Made(mut unit) = self.machine.take()? {
            let kinds: Vec<u8> = kinds(&unit).collect();
            if kinds.contains(&WHOLE_PICTURE) && !kinds.contains(&SIZES) {
                unit = [&self.header, unit.as_slice()].concat();
            }
            made.push(unit);
        }
        Ok(made)
    }
}

/// The sizes and settings of the pictures, if the encoder tells them apart from those.
fn blob(kind: &IMFMediaType) -> Vec<u8> {
    // SAFETY: the buffer has the length that is asked for.
    unsafe {
        let length = kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0);
        let mut bytes = vec![0; length as usize];
        let _ = kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut bytes, None);
        bytes
    }
}

/// What a part of the coded video is.
const WHOLE_PICTURE: u8 = 5;
const SIZES: u8 = 7;

/// Of the parts of one coded picture; each begins after 0, 0, 1.
fn kinds(unit: &[u8]) -> impl Iterator<Item = u8> {
    unit.windows(4)
        .filter(|w| w[..3] == [0, 0, 1])
        .map(|w| w[3] & 31)
}

/// How the pictures of a decoder lie in memory.
#[derive(Clone, Copy, Default)]
struct Shape {
    stride: usize,
    lines: usize,
    size: (u32, u32),
}

pub struct Decoder {
    machine: Machine,
    shape: Shape,
}

impl Decoder {
    pub fn new() -> Result<Self> {
        let machine = Machine::new(&CLSID_MSH264DecoderMFT)?;
        let coded = machine.platform.video(&MFVideoFormat_H264)?;
        // SAFETY: plain calls.
        unsafe {
            // Otherwise it waits for some pictures before it shows the first one.
            let attributes = machine.transform.GetAttributes()?;
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            // Usually it takes a thread for each core, and memory for each of them. These
            // pictures are small, and in a call with several people there are many decoders.
            let _ = attributes.SetUINT32(&CODECAPI_AVDecNumWorkerThreads, 1);
            machine.transform.SetInputType(0, &coded, 0)?;
        }
        let mut decoder = Self {
            machine,
            shape: Shape::default(),
        };
        decoder.choose()?;
        decoder.machine.begin()?;
        Ok(decoder)
    }

    /// Takes the format that [`pixels::rgb_of_nv12`] reads, and looks up its size.
    fn choose(&mut self) -> Result<()> {
        // SAFETY: plain calls; the end of the list is an error, which ends the loop.
        unsafe {
            for i in 0.. {
                let kind = self.machine.transform.GetOutputAvailableType(0, i)?;
                if kind.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12 {
                    continue;
                }
                self.machine.transform.SetOutputType(0, &kind, 0)?;
                let (width, lines) = unpair(kind.GetUINT64(&MF_MT_FRAME_SIZE)?);
                let stride = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(width);
                // Codecs work in steps of 16, so a few lines can be too many.
                let mut area = [0; 16];
                let seen = kind.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None);
                let side = |at: usize| {
                    let bytes = area[at..at + 4].try_into().unwrap_or_default();
                    u32::from_le_bytes(bytes)
                };
                let size = match seen {
                    Ok(()) if side(8) > 0 && side(12) > 0 => (side(8), side(12)),
                    _ => (width, lines),
                };
                self.shape = Shape {
                    stride: stride.max(width) as usize,
                    lines: lines as usize,
                    size: (size.0.min(width), size.1.min(lines)),
                };
                return Ok(());
            }
        }
        Err(Error::empty())
    }

    /// Returns the newest picture if there is one, turned clockwise by `turns` quarters.
    /// Without `shown` it is only remembered for the next ones.
    pub fn decode(&mut self, unit: &[u8], turns: u8, shown: bool) -> Result<Option<Plain>> {
        self.machine.give(unit)?;
        let mut latest = None;
        loop {
            match self.machine.take()? {
                Step::Made(bytes) => latest = Some(bytes),
                Step::Changed => self.choose()?,
                Step::Hungry => break,
            }
        }
        let Some(bytes) = latest.filter(|_| shown) else {
            return Ok(None);
        };
        let picture = pixels::Nv12 {
            bytes: &bytes,
            stride: self.shape.stride,
            lines: self.shape.lines,
            size: self.shape.size,
        };
        Ok(pixels::rgb_of_nv12(&picture, turns))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bright field that wanders over soft colours.
    fn picture(i: u32, (width, height): (u32, u32)) -> Vec<u8> {
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for (y, x) in (0..height).flat_map(|y| (0..width).map(move |x| (y, x))) {
            let inside = (i * 6..i * 6 + 80).contains(&x) && (60..140).contains(&y);
            rgb.extend(match inside {
                true => [240, 200, 60],
                false => [(x / 4) as u8, (y / 3) as u8, 110],
            });
        }
        rgb
    }

    #[test]
    fn a_video_survives_the_way_there_and_back() {
        // 360 is no multiple of 16, so the decoder has lines that must not be seen.
        let size = (640, 360);
        // Editions of Windows without media cannot do it.
        let (Ok(mut encoder), Ok(mut decoder)) = (Encoder::new(size, RATE), Decoder::new()) else {
            return eprintln!("no H.264 here");
        };
        let mut shown = 0;
        for i in 0..40 {
            let rgb = picture(i, size);
            let units = encoder
                .encode(&pixels::nv12_of_rgb(&rgb, size), i == 20)
                .unwrap();
            assert_eq!(units.len(), 1, "nothing is held back");
            let kinds: Vec<u8> = kinds(&units[0]).collect();
            let whole = kinds.contains(&WHOLE_PICTURE);
            assert_eq!(whole, i == 0 || i == 20, "picture {i}: {kinds:?}");
            assert!(!whole || kinds.contains(&SIZES));
            let turns = u8::from(i == 39);
            let Some((found, back)) = decoder.decode(&units[0], turns, true).unwrap() else {
                continue;
            };
            shown += 1;
            if turns == 1 {
                assert_eq!(found, (360, 640));
                continue;
            }
            assert_eq!(found, size);
            let off: u64 = rgb
                .iter()
                .zip(&back)
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            assert!(off / (rgb.len() as u64) < 8, "picture {i} is off by {off}");
        }
        assert!(shown >= 39, "{shown}");
        assert!(encoder.encode(&[0; 10], false).is_err());
        // Nonsense from the other side does no harm.
        let _ = decoder.decode(&[0, 0, 0, 1, 0x67, 1, 2, 3], 0, true);
        assert!(decoder.decode(&[], 0, true).is_err());
    }
}
