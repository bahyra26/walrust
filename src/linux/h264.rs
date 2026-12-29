//! The video format of calls, with Cisco's OpenH264.
use openh264::OpenH264API;
use openh264::decoder::Decoder as Read;
use openh264::encoder::{
    BitRate, Encoder as Write, EncoderConfig, FrameRate, IntraFramePeriod, Profile,
    RateControlMode, UsageType,
};
use openh264::formats::{YUVBuffer, YUVSource};

/// Pictures per second, as the phones send them.
pub const PACE: u32 = 15;
/// Bits per second. Enough for a face at 640 by 480, and little enough for mobile data.
pub const RATE: u32 = 800_000;
/// The same for a screen, which is larger and has to stay readable.
pub const SCREEN_RATE: u32 = 1_500_000;
/// Pictures until a whole one is sent without being asked for: ten seconds.
const WHOLE: u32 = PACE * 10;
/// No picture of a call is larger, coded or not.
const LARGEST: usize = 16 << 20;

/// The size of a picture, and three bytes for each of its pixels.
pub type Plain = ((u32, u32), Vec<u8>);

pub type Result<T> = std::result::Result<T, openh264::Error>;

fn wrong() -> openh264::Error {
    openh264::Error::msg("not a picture")
}

pub struct Encoder {
    inner: Write,
    size: (u32, u32),
}

impl Encoder {
    /// For pictures of this size, both sides even, with so many bits per second.
    pub fn new(size: (u32, u32), rate: u32) -> Result<Self> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(rate))
            .max_frame_rate(FrameRate::from_hz(PACE as f32))
            .rate_control_mode(RateControlMode::Bitrate)
            .usage_type(UsageType::CameraVideoRealTime)
            .profile(Profile::Baseline)
            .intra_frame_period(IntraFramePeriod::from_num_frames(WHOLE))
            // The call counts pictures as time.
            .skip_frames(false)
            .scene_change_detect(false);
        let inner = Write::with_api_config(OpenH264API::from_source(), config)?;
        Ok(Self { inner, size })
    }

    /// The next picture, as [`pixels::nv12_of_rgb`] makes it. `whole` asks for one that does
    /// not build on those before.
    pub fn encode(&mut self, nv12: &[u8], whole: bool) -> Result<Vec<Vec<u8>>> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        if nv12.len() != width * height * 3 / 2 {
            return Err(wrong());
        }
        if whole {
            self.inner.force_intra_frame();
        }
        // The colours lie in turns in NV12, and one after the other here.
        let (light, colours) = nv12.split_at(width * height);
        let mut planes = Vec::with_capacity(nv12.len());
        planes.extend_from_slice(light);
        planes.extend(colours.iter().step_by(2));
        planes.extend(colours.iter().skip(1).step_by(2));
        let coded = self
            .inner
            .encode(&YUVBuffer::from_vec(planes, width, height))?
            .to_vec();
        Ok(if coded.is_empty() {
            vec![]
        } else {
            vec![coded]
        })
    }
}

pub struct Decoder {
    inner: Read,
}

impl Decoder {
    pub fn new() -> Result<Self> {
        Ok(Self {
            inner: Read::new()?,
        })
    }

    /// Returns the newest picture if there is one, turned clockwise by `turns` quarters.
    /// Without `shown` it is only remembered for the next ones.
    pub fn decode(&mut self, unit: &[u8], turns: u8, shown: bool) -> Result<Option<Plain>> {
        if unit.is_empty() || unit.len() > LARGEST {
            return Err(wrong());
        }
        let Some(found) = self.inner.decode(unit)?.filter(|_| shown) else {
            return Ok(None);
        };
        let (width, height) = found.dimensions();
        let (light_step, u_step, v_step) = found.strides();
        let mut nv12 = Vec::with_capacity(width * height * 3 / 2);
        for line in found.y().chunks(light_step).take(height) {
            nv12.extend_from_slice(&line[..width]);
        }
        let colours = found.u().chunks(u_step).zip(found.v().chunks(v_step));
        for (u, v) in colours.take(height / 2) {
            nv12.extend(u.iter().zip(v).take(width / 2).flat_map(|(u, v)| [*u, *v]));
        }
        let picture = pixels::Nv12 {
            bytes: &nv12,
            stride: width,
            lines: height,
            size: (width as u32, height as u32),
        };
        Ok(pixels::rgb_of_nv12(&picture, turns))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_survives_the_way_there_and_back() {
        let size = (640, 360);
        let rgb: Vec<u8> = [200, 40, 60].repeat((size.0 * size.1) as usize);
        let mut encoder = Encoder::new(size, RATE).unwrap();
        let mut decoder = Decoder::new().unwrap();
        for i in 0..5 {
            let units = encoder
                .encode(&pixels::nv12_of_rgb(&rgb, size), i == 3)
                .unwrap();
            assert_eq!(units.len(), 1, "nothing is held back");
            let (found, back) = decoder.decode(&units[0], 0, true).unwrap().unwrap();
            assert_eq!(found, size);
            assert!(back[0].abs_diff(200) < 8 && back[1].abs_diff(40) < 8);
        }
        assert!(encoder.encode(&[0; 10], false).is_err());
        assert!(decoder.decode(&[], 0, true).is_err());
    }
}
