//! Voice messages: records with the default microphone and plays with Windows' own
//! player, both only while they are needed.
use crate::model::Voice;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEIN, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
    waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart,
    waveInUnprepareHeader,
};
use windows::core::{PSTR, Result};

const RATE: u32 = 16_000;
/// 20 ms, the usual length of an Opus packet.
const FRAME: usize = RATE as usize / 50;
/// Bars in the drawing of a voice message.
const WAVEFORM: usize = 64;
/// An hour. A forgotten recording must end some day.
const LONGEST: usize = 60 * 60 * RATE as usize;

/// A recording in progress. Dropping it throws the sound away.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    /// Samples so far.
    length: Arc<AtomicU32>,
    thread: Option<JoinHandle<Vec<i16>>>,
}

impl Recorder {
    /// `None` without a microphone, or when Windows does not let apps use it.
    pub fn start() -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let length = Arc::new(AtomicU32::new(0));
        let (started, ready) = std::sync::mpsc::channel();
        let (stopping, counting) = (stop.clone(), length.clone());
        let thread = std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || record(&stopping, &counting, &started))
            .ok()?;
        ready.recv().ok()?.then_some(Self {
            stop,
            length,
            thread: Some(thread),
        })
    }

    pub fn seconds(&self) -> u32 {
        self.length.load(Ordering::Relaxed) / RATE
    }

    /// `None` if nothing was recorded.
    pub fn finish(mut self) -> Option<Voice> {
        self.stop.store(true, Ordering::Relaxed);
        let samples = self.thread.take()?.join().ok()?;
        (samples.len() >= RATE as usize / 4).then(|| encode(&samples))
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn record(
    stop: &AtomicBool,
    length: &AtomicU32,
    started: &std::sync::mpsc::Sender<bool>,
) -> Vec<i16> {
    const SIZE: u32 = size_of::<WAVEHDR>() as u32;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut samples = Vec::new();
    let mut device = HWAVEIN::default();
    // SAFETY: `format` and `device` live through the call.
    let opened = unsafe {
        waveInOpen(
            Some(&mut device),
            WAVE_MAPPER,
            &format,
            None,
            None,
            CALLBACK_NULL,
        )
    };
    if opened != 0 {
        let _ = started.send(false);
        return samples;
    }
    // Eight times 100 ms, filled in turn.
    let mut sound = vec![[0i16; RATE as usize / 10]; 8];
    let mut headers: Vec<WAVEHDR> = sound
        .iter_mut()
        .map(|buffer| WAVEHDR {
            lpData: PSTR(buffer.as_mut_ptr().cast()),
            dwBufferLength: size_of_val(buffer) as u32,
            ..Default::default()
        })
        .collect();
    // SAFETY: buffers and headers stay where they are until the device is closed below.
    let running = unsafe {
        for h in &mut headers {
            waveInPrepareHeader(device, h, SIZE);
            waveInAddBuffer(device, h, SIZE);
        }
        waveInStart(device) == 0
    };
    let _ = started.send(running);
    let mut next = 0;
    while running && !stop.load(Ordering::Relaxed) && samples.len() < LONGEST {
        let header = &raw mut headers[next];
        // SAFETY: Windows writes the flags from another thread; a buffer is read only
        // after they say it is done, and handed back afterwards.
        unsafe {
            if (&raw const (*header).dwFlags).read_volatile() & WHDR_DONE == 0 {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let filled = (*header).dwBytesRecorded as usize / 2;
            samples.extend_from_slice(&sound[next][..filled]);
            waveInAddBuffer(device, header, SIZE);
        }
        length.store(samples.len() as u32, Ordering::Relaxed);
        next = (next + 1) % headers.len();
    }
    // SAFETY: after the reset Windows no longer writes to any buffer.
    unsafe {
        waveInReset(device);
        // The last words are in the buffer that was being filled.
        let filled = headers[next].dwBytesRecorded as usize / 2;
        if running {
            samples.extend_from_slice(&sound[next][..filled]);
        }
        for h in &mut headers {
            waveInUnprepareHeader(device, h, SIZE);
        }
        waveInClose(device);
    }
    samples
}

/// How loud each part is, from 0 to 100.
fn waveform(samples: &[i16]) -> Vec<u8> {
    let part = samples.len().div_ceil(WAVEFORM).max(1);
    let loud = |s: &[i16]| s.iter().map(|v| f32::from(*v).abs()).sum::<f32>() / s.len() as f32;
    let mut bars: Vec<f32> = samples.chunks(part).map(loud).collect();
    bars.resize(WAVEFORM, 0.);
    let most = bars.iter().copied().fold(1., f32::max);
    bars.iter().map(|b| (b / most * 100.) as u8).collect()
}

/// Mono samples at [`RATE`] as Opus in an Ogg file, the way phones send them.
pub fn encode(samples: &[i16]) -> Voice {
    use unsafe_libopus::{
        OPUS_APPLICATION_VOIP, opus_encode, opus_encoder_get_size, opus_encoder_init,
    };
    let mut packets = Vec::new();
    // SAFETY: the encoder lives in memory of the size it asks for, aligned to 16 bytes,
    // and every buffer is as long as stated.
    unsafe {
        let size = opus_encoder_get_size(1) as usize;
        let mut memory = vec![0u128; size.div_ceil(16)];
        let encoder = memory.as_mut_ptr().cast();
        let ready = opus_encoder_init(encoder, RATE as i32, 1, OPUS_APPLICATION_VOIP);
        assert_eq!(ready, 0, "fixed settings that Opus supports");
        for chunk in samples.chunks(FRAME) {
            let mut frame = [0i16; FRAME];
            frame[..chunk.len()].copy_from_slice(chunk);
            let mut packet = vec![0u8; 1275];
            let written = opus_encode(
                encoder,
                frame.as_ptr(),
                FRAME as i32,
                packet.as_mut_ptr(),
                packet.len() as i32,
            );
            packet.truncate(written.max(0) as usize);
            packets.push(packet);
        }
    }
    Voice {
        ogg: ogg(&packets),
        seconds: (samples.len() as u32).div_ceil(RATE),
        waveform: waveform(samples),
    }
}

/// Samples the encoder needs before the first sound comes out, at 48 kHz.
const PRE_SKIP: u16 = 312;

fn ogg(packets: &[Vec<u8>]) -> Vec<u8> {
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend(PRE_SKIP.to_le_bytes());
    head.extend(RATE.to_le_bytes());
    head.extend([0, 0, 0]);
    let mut tags = b"OpusTags".to_vec();
    tags.extend([0; 8]);
    let mut out = Vec::new();
    page(&mut out, 0, 0, &[head], false);
    page(&mut out, 1, 0, &[tags], false);
    // One second per page. Packets this small always fit.
    let pages = packets.chunks(50);
    let last = pages.len();
    let mut position = u64::from(PRE_SKIP);
    for (i, packets) in pages.enumerate() {
        position += packets.len() as u64 * 960;
        page(&mut out, i as u32 + 2, position, packets, i + 1 == last);
    }
    out
}

fn page(out: &mut Vec<u8>, number: u32, position: u64, packets: &[Vec<u8>], last: bool) {
    let start = out.len();
    out.extend(b"OggS\0");
    out.push(u8::from(number == 0) * 2 + u8::from(last) * 4);
    out.extend(position.to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend(number.to_le_bytes());
    out.extend([0; 4]);
    let mut lengths = Vec::new();
    for p in packets {
        lengths.extend(std::iter::repeat_n(255, p.len() / 255));
        lengths.push((p.len() % 255) as u8);
    }
    out.push(lengths.len() as u8);
    out.extend(lengths);
    out.extend(packets.concat());
    let crc = out[start..].iter().fold(0u32, |crc, byte| {
        (0..8).fold(crc ^ (u32::from(*byte) << 24), |crc, _| {
            (crc << 1) ^ if crc >> 31 == 1 { 0x04c1_1db7 } else { 0 }
        })
    });
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
}

/// Plays one sound. Windows' player is loaded with the first one.
pub struct Player {
    player: MediaPlayer,
    failed: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
}

impl Player {
    pub fn play(path: &Path, speed: f64) -> Result<Self> {
        let player = MediaPlayer::new()?;
        // Otherwise Windows shows the message in its media controls and on the lock screen.
        player.CommandManager()?.SetIsEnabled(false)?;
        let (failed, ended) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (fails, ends) = (failed.clone(), ended.clone());
        player.MediaFailed(&TypedEventHandler::new(move |_, _| {
            fails.store(true, Ordering::Relaxed);
            Ok(())
        }))?;
        player.MediaEnded(&TypedEventHandler::new(move |_, _| {
            ends.store(true, Ordering::Relaxed);
            Ok(())
        }))?;
        let address = path.display().to_string().replace('\\', "/");
        let address = address.replace('%', "%25").replace('#', "%23");
        let address = format!("file:///{address}");
        let source = MediaSource::CreateFromUri(&Uri::CreateUri(&address.into())?)?;
        player.SetSource(&source)?;
        let new = Self {
            player,
            failed,
            ended,
        };
        new.set_speed(speed)?;
        new.player.Play()?;
        Ok(new)
    }

    pub fn set_speed(&self, speed: f64) -> Result<()> {
        self.player.PlaybackSession()?.SetPlaybackRate(speed)
    }

    pub fn set_volume(&self, volume: f64) -> Result<()> {
        self.player.SetVolume(volume)
    }

    pub fn toggle(&self) -> Result<()> {
        if self.paused() {
            self.player.Play()
        } else {
            self.player.Pause()
        }
    }

    pub fn paused(&self) -> bool {
        let state = self
            .player
            .PlaybackSession()
            .and_then(|s| s.PlaybackState());
        state == Ok(MediaPlaybackState::Paused)
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    /// Seconds played, and in total; the latter is 0 until known.
    pub fn progress(&self) -> (f64, f64) {
        let Ok(session) = self.player.PlaybackSession() else {
            return (0., 0.);
        };
        let seconds = |t: Result<TimeSpan>| t.map_or(0., |t| t.Duration as f64 / 1e7);
        (
            seconds(session.Position()),
            seconds(session.NaturalDuration()),
        )
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        let to = TimeSpan {
            Duration: (seconds * 1e7) as i64,
        };
        self.player.PlaybackSession()?.SetPosition(to)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.player.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: usize) -> Vec<i16> {
        let wave = |i| ((i as f32 * 0.17).sin() * 8000.) as i16;
        (0..seconds * RATE as usize).map(wave).collect()
    }

    #[test]
    fn a_recording_becomes_a_valid_small_file() {
        let voice = encode(&tone(3));
        assert_eq!((voice.seconds, voice.waveform.len()), (3, WAVEFORM));
        assert!(voice.waveform.iter().all(|b| *b <= 100) && voice.waveform.contains(&100));
        assert!(voice.ogg.len() > 2000 && voice.ogg.len() < 40_000);
        let pages = voice.ogg.windows(4).filter(|w| w == b"OggS").count();
        assert_eq!(pages, 5, "two headers and a page per second");
    }

    /// Without sound, because the volume is 0.
    #[test]
    #[ignore = "needs a sound device"]
    fn windows_plays_what_we_record() {
        let path = std::env::temp_dir().join(format!("walrust tes ä {}.ogg", std::process::id()));
        std::fs::write(&path, encode(&tone(3)).ogg).unwrap();
        let player = Player::play(&path, 2.).unwrap();
        player.set_volume(0.).unwrap();
        // The first sound waits for Windows to load its player.
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(50));
            if player.progress().0 > 0.3 {
                break;
            }
        }
        let (at, total) = player.progress();
        assert!(!player.failed() && !player.ended() && !player.paused());
        assert!((2.9..3.2).contains(&total) && at > 0.3, "{at} of {total}");
        player.toggle().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(player.paused());
        player.seek(2.5).unwrap();
        player.toggle().unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(player.ended());
        drop(player);
        std::fs::remove_file(&path).unwrap();
    }
}
