//! Voice messages: records with the default microphone and plays with Windows' own
//! player. For calls also both at once. All of it only while it is needed.
#[cfg(windows)]
use crate::film::{Latest, Screen};
use crate::model::Voice;
#[cfg(windows)]
use crate::plain::Plain;
#[cfg(windows)]
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
#[cfg(windows)]
use std::time::{Duration, Instant};
use whatsapp_rust::async_channel::{self, Receiver, Sender};
#[cfg(windows)]
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
#[cfg(windows)]
use windows::Media::Core::MediaSource;
#[cfg(windows)]
use windows::Media::Playback::{MediaPlaybackState, MediaPlayer};
#[cfg(windows)]
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEIN, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR,
    WHDR_DONE, waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset,
    waveInStart, waveInUnprepareHeader, waveOutClose, waveOutOpen, waveOutPrepareHeader,
    waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};
#[cfg(windows)]
use windows::core::{PSTR, Ref, Result};

#[cfg(target_os = "linux")]
#[path = "linux/voice.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Clock, Player, convert, length};
#[cfg(target_os = "linux")]
use linux::{listen, speak};

pub(crate) const RATE: u32 = 16_000;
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
    /// How loud each tenth of a second was, from 0 to 1.
    levels: Arc<Mutex<Vec<f32>>>,
    thread: Option<JoinHandle<Vec<i16>>>,
}

impl Recorder {
    /// `None` without a microphone, or when Windows does not let apps use it.
    /// `mic` is the chosen one, as in the settings.
    pub fn start(mic: i32) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let length = Arc::new(AtomicU32::new(0));
        let levels = Arc::new(Mutex::new(vec![]));
        let (started, ready) = std::sync::mpsc::channel();
        let (stopping, counting, drawing) = (stop.clone(), length.clone(), levels.clone());
        let thread = std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || record(mic, &stopping, &counting, &drawing, &started))
            .ok()?;
        ready.recv().ok()?.then_some(Self {
            stop,
            length,
            levels,
            thread: Some(thread),
        })
    }

    /// How loud the last `count` tenths of a second were, from 0 to 1.
    pub fn levels(&self, count: usize) -> Vec<f32> {
        let levels = self.levels.lock().unwrap_or_else(PoisonError::into_inner);
        levels[levels.len().saturating_sub(count)..].to_vec()
    }

    /// For some time now, and nothing but silence: the microphone may be muted or a wrong one.
    pub fn hears_nothing(&self) -> bool {
        let levels = self.levels.lock().unwrap_or_else(PoisonError::into_inner);
        is_silent(&levels)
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
    mic: i32,
    stop: &AtomicBool,
    length: &AtomicU32,
    levels: &Mutex<Vec<f32>>,
    started: &std::sync::mpsc::Sender<bool>,
) -> Vec<i16> {
    let mut samples = Vec::new();
    listen(mic, RATE as usize / 10, stop, started, |new| {
        samples.extend_from_slice(new);
        let mut levels = levels.lock().unwrap_or_else(PoisonError::into_inner);
        levels.push(level(new));
        length.store(samples.len() as u32, Ordering::Relaxed);
        samples.len() < LONGEST
    });
    samples
}

/// Loudness as it is heard: from 0 at -60 dB, which is a quiet room, to 1 at the loudest.
fn level(samples: &[i16]) -> f32 {
    let power = samples.iter().map(|s| f32::from(*s).powi(2)).sum::<f32>();
    let loud = (power / samples.len().max(1) as f32).sqrt() / f32::from(i16::MAX);
    (loud.max(1e-6).log10() / 3. + 1.).clamp(0., 1.)
}

fn is_silent(levels: &[f32]) -> bool {
    levels.len() >= 25 && levels.iter().all(|l| *l < 0.05)
}

#[cfg(windows)]
/// Mono, with so many samples per second.
pub(crate) const fn sound(rate: u32) -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}
#[cfg(windows)]
const SOUND: WAVEFORMATEX = sound(RATE);
#[cfg(windows)]
pub(crate) const HEADER: u32 = size_of::<WAVEHDR>() as u32;

#[cfg(windows)]
pub(crate) fn headers(sound: &mut [Vec<i16>]) -> Vec<WAVEHDR> {
    let header = |buffer: &mut Vec<i16>| WAVEHDR {
        lpData: PSTR(buffer.as_mut_ptr().cast()),
        dwBufferLength: size_of_val(buffer.as_slice()) as u32,
        ..Default::default()
    };
    sound.iter_mut().map(header).collect()
}

/// Whether Windows is through with this buffer.
///
/// # Safety
/// `header` must point to a live header.
#[cfg(windows)]
pub(crate) unsafe fn is_done(header: *const WAVEHDR) -> bool {
    // SAFETY: the caller keeps it alive; Windows writes the flags from another thread.
    unsafe { (&raw const (*header).dwFlags).read_volatile() & WHDR_DONE != 0 }
}

#[cfg(windows)]
/// How the use of a sound device came to its end.
#[derive(PartialEq)]
enum End {
    /// As it was meant to.
    Done,
    /// It could not be used, or was unplugged.
    Gone,
}

#[cfg(windows)]
/// Nothing from a device for so long means that it is gone.
const PATIENCE: Duration = Duration::from_secs(2);

#[cfg(windows)]
/// Uses the chosen device, and the one Windows uses once that is gone. `started` hears
/// whether that worked at first.
fn with_device(
    chosen: u32,
    stop: &AtomicBool,
    started: &std::sync::mpsc::Sender<bool>,
    mut use_it: impl FnMut(u32, &mut dyn FnMut()) -> End,
) {
    let (mut device, mut began) = (chosen, false);
    while !stop.load(Ordering::Relaxed) {
        let mut on = || {
            if !std::mem::replace(&mut began, true) {
                let _ = started.send(true);
            }
        };
        if use_it(device, &mut on) == End::Done {
            return;
        }
        if device == WAVE_MAPPER {
            if !began {
                let _ = started.send(false);
                return;
            }
            // Another one may be plugged in later.
            std::thread::sleep(Duration::from_millis(500));
        }
        device = WAVE_MAPPER;
    }
}

/// Hands what the microphone hears to `heard`, `part` samples at a time, until that
/// returns false or `stop` is set.
#[cfg(windows)]
fn listen(
    mic: i32,
    part: usize,
    stop: &AtomicBool,
    started: &std::sync::mpsc::Sender<bool>,
    mut heard: impl FnMut(&[i16]) -> bool,
) {
    let chosen = crate::devices::microphone(mic);
    with_device(chosen, stop, started, |device, on| {
        listen_to(device, part, stop, on, &mut heard)
    });
}

#[cfg(windows)]
fn listen_to(
    chosen: u32,
    part: usize,
    stop: &AtomicBool,
    on: &mut dyn FnMut(),
    heard: &mut impl FnMut(&[i16]) -> bool,
) -> End {
    let mut device = HWAVEIN::default();
    // SAFETY: the format and `device` live through the call.
    let opened =
        unsafe { waveInOpen(Some(&mut device), chosen, &SOUND, None, None, CALLBACK_NULL) };
    if opened != 0 {
        return End::Gone;
    }
    // Filled in turn.
    let mut sound = vec![vec![0i16; part]; 8];
    let mut headers = headers(&mut sound);
    // SAFETY: buffers and headers stay where they are until the device is closed below.
    let running = unsafe {
        for h in &mut headers {
            waveInPrepareHeader(device, h, HEADER);
            waveInAddBuffer(device, h, HEADER);
        }
        waveInStart(device) == 0
    };
    if running {
        on();
    }
    let (mut next, mut more, mut there) = (0, running, running);
    let mut last = Instant::now();
    while more && there && !stop.load(Ordering::Relaxed) {
        let header = &raw mut headers[next];
        // SAFETY: a buffer is read only after Windows is done with it, and handed back
        // afterwards.
        unsafe {
            if !is_done(header) {
                there = last.elapsed() < PATIENCE;
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            last = Instant::now();
            let filled = (*header).dwBytesRecorded as usize / 2;
            more = heard(&sound[next][..filled]);
            there = waveInAddBuffer(device, header, HEADER) == 0;
        }
        next = (next + 1) % headers.len();
    }
    // SAFETY: after the reset Windows no longer writes to any buffer.
    unsafe {
        waveInReset(device);
        // The last words are in the buffer that was being filled.
        let filled = headers[next].dwBytesRecorded as usize / 2;
        if more {
            heard(&sound[next][..filled]);
        }
        for h in &mut headers {
            waveInUnprepareHeader(device, h, HEADER);
        }
        waveInClose(device);
    }
    if there { End::Done } else { End::Gone }
}

/// Samples in one piece of a call: 60 ms, what WhatsApp's call sound is cut into.
const PIECE: usize = 960;

/// 20 ms of silence, and how many of them go ahead of the sound of a call.
#[cfg(windows)]
const SILENCE: usize = 320;
#[cfg(windows)]
const CUSHION: usize = 4;

/// Tells on the terminal how much sound passes in a call, to find sound that comes twice:
/// each way should be close to 16000 samples a second. Nothing of the sound is told.
struct Meter {
    way: &'static str,
    since: std::time::Instant,
    samples: usize,
}

impl Meter {
    fn new(way: &'static str) -> Self {
        Self {
            way,
            since: std::time::Instant::now(),
            samples: 0,
        }
    }

    fn count(&mut self, samples: usize) {
        self.samples += samples;
        let seconds = self.since.elapsed().as_secs_f64();
        if seconds >= 5. {
            let rate = self.samples as f64 / seconds;
            eprintln!("call {}: {rate:.0} samples a second", self.way);
            *self = Self::new(self.way);
        }
    }
}

/// Keeps what the speaker plays from going back to the other side through the microphone,
/// where they would hear themselves a second time.
#[derive(Default)]
pub(crate) struct Echo {
    /// Of what arrives for the speaker.
    heard: Mutex<Option<Meter>>,
    /// When something loud was last played, and how loud.
    played: Mutex<Option<(std::time::Instant, u16)>>,
}

/// Quieter than this leaves no echo worth the name.
const LOUD: u16 = 1_000;
/// From writing sound out until its echo is over.
const ECHO: std::time::Duration = std::time::Duration::from_millis(450);

fn peak(sound: &[i16]) -> u16 {
    sound.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}

impl Echo {
    fn played(&self, piece: &[i16]) {
        let mut meter = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let meter = meter.get_or_insert_with(|| Meter::new("speaker"));
        meter.count(piece.len());
        let loud = peak(piece);
        let mut last = self.played.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = last.is_some_and(|(at, was)| at.elapsed() < ECHO / 2 && was > loud);
        if loud > LOUD && !fresh {
            *last = Some((std::time::Instant::now(), loud));
        }
    }

    /// Turns down what the microphone heard, unless somebody speaks up over the speaker.
    fn quieten(&self, heard: &mut [i16]) {
        let last = *self.played.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|(at, far)| at.elapsed() < ECHO && peak(heard) < far / 2) {
            heard.iter_mut().for_each(|s| *s /= 8);
        }
    }
}

/// Microphone and speaker during a call. Dropping it turns both off.
pub struct Line {
    pub heard: Receiver<Vec<i16>>,
    pub said: Sender<Vec<i16>>,
    /// The other ends of both, for when a device is changed in the middle of the call.
    ear: Sender<Vec<i16>>,
    mouth: Receiver<Vec<i16>>,
    /// Stop what listens and what speaks now.
    deaf: Arc<AtomicBool>,
    mute: Arc<AtomicBool>,
    echo: Arc<Echo>,
}

impl Line {
    /// `None` without a microphone or a speaker. Those chosen are given as in the settings.
    pub fn open(mic: i32, speaker: i32) -> Option<Self> {
        // Late sound is worth nothing, so little is kept.
        let (ear, heard) = async_channel::bounded(4);
        let (said, mouth) = async_channel::bounded(8);
        let mut line = Self {
            heard,
            said,
            ear,
            mouth,
            deaf: Default::default(),
            mute: Default::default(),
            echo: Default::default(),
        };
        (line.hear_with(mic) && line.speak_with(speaker)).then_some(line)
    }

    /// This microphone from now on; false if there is none at all.
    pub fn hear_with(&mut self, mic: i32) -> bool {
        self.deaf.store(true, Ordering::Relaxed);
        self.deaf = Default::default();
        let (stop, ear, echo) = (self.deaf.clone(), self.ear.clone(), self.echo.clone());
        let (started, ready) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("call mic".into());
        let running = thread.spawn(move || {
            let mut meter = Meter::new("microphone");
            listen(mic, PIECE, &stop, &started, |piece| {
                meter.count(piece.len());
                if piece.len() == PIECE {
                    let mut piece = piece.to_vec();
                    echo.quieten(&mut piece);
                    let _ = ear.try_send(piece);
                }
                !ear.is_closed()
            });
        });
        running.is_ok() && ready.recv() == Ok(true)
    }

    /// The same for the speaker.
    pub fn speak_with(&mut self, speaker: i32) -> bool {
        self.mute.store(true, Ordering::Relaxed);
        self.mute = Default::default();
        let (stop, mouth, echo) = (self.mute.clone(), self.mouth.clone(), self.echo.clone());
        let (started, ready) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("call sound".into());
        let running = thread.spawn(move || {
            #[cfg(windows)]
            with_device(
                crate::devices::speaker(speaker),
                &stop,
                &started,
                |device, on| speak_to(device, &mouth, &stop, &echo, on),
            );
            #[cfg(target_os = "linux")]
            speak(speaker, &mouth, &stop, &started, &echo);
        });
        running.is_ok() && ready.recv() == Ok(true)
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.deaf.store(true, Ordering::Relaxed);
        self.mute.store(true, Ordering::Relaxed);
        self.said.close();
    }
}

/// Plays what comes in until the channel is closed or `stop` is set.
#[cfg(windows)]
fn speak_to(
    chosen: u32,
    pieces: &Receiver<Vec<i16>>,
    stop: &AtomicBool,
    echo: &Echo,
    on: &mut dyn FnMut(),
) -> End {
    let mut device = HWAVEOUT::default();
    // SAFETY: the format and `device` live through the call.
    let opened =
        unsafe { waveOutOpen(Some(&mut device), chosen, &SOUND, None, None, CALLBACK_NULL) };
    if opened != 0 {
        return End::Gone;
    }
    on();
    // What comes in is mostly 20 ms long, so many are needed to hold enough of it.
    let mut sound = vec![vec![0i16; PIECE]; 16];
    let mut headers = headers(&mut sound);
    let mut used = vec![false; headers.len()];
    let mut next = 0;
    let (mut end, mut last) = (End::Done, Instant::now());
    // SAFETY: buffers and headers stay where they are until the device is closed below, and
    // are written only while Windows does not play them.
    unsafe {
        for h in &mut headers {
            waveOutPrepareHeader(device, h, HEADER);
        }
        while let Ok(piece) = pieces.recv_blocking() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            // The other side comes as the network lets it through. When all was played,
            // some silence first, so that a late piece is not heard as a gap.
            let idle = (0..headers.len()).all(|i| !used[i] || is_done(&raw mut headers[i]));
            if idle {
                for _ in 0..CUSHION {
                    sound[next].fill(0);
                    let header = &raw mut headers[next];
                    (*header).dwBufferLength = SILENCE as u32 * 2;
                    if waveOutWrite(device, header, HEADER) != 0 {
                        break;
                    }
                    used[next] = true;
                    next = (next + 1) % headers.len();
                }
            }
            let header = &raw mut headers[next];
            // All are waiting to be played: the call would lag behind more and more.
            if used[next] && !is_done(header) {
                if last.elapsed() > PATIENCE {
                    end = End::Gone;
                    break;
                }
                continue;
            }
            last = Instant::now();
            echo.played(&piece);
            let length = piece.len().min(PIECE);
            sound[next][..length].copy_from_slice(&piece[..length]);
            (*header).dwBufferLength = length as u32 * 2;
            if waveOutWrite(device, header, HEADER) != 0 {
                end = End::Gone;
                break;
            }
            used[next] = true;
            next = (next + 1) % headers.len();
        }
        waveOutReset(device);
        for h in &mut headers {
            waveOutUnprepareHeader(device, h, HEADER);
        }
        waveOutClose(device);
    }
    end
}

/// The first `seconds` of the sound in any file Windows can play, films too.
#[cfg(windows)]
pub fn convert(path: &Path, seconds: u32) -> Option<Voice> {
    let wave = to_wave(path, seconds).ok()?;
    let samples = samples(&wave)?;
    (samples.len() >= RATE as usize / 10).then(|| encode(&samples))
}

/// How many seconds a sound file lasts, as far as Windows knows.
#[cfg(windows)]
pub fn length(path: &Path) -> Option<u32> {
    use windows::Storage::StorageFile;
    let read = || {
        let path = windows::core::HSTRING::from(std::path::absolute(path)?.as_path());
        let file = StorageFile::GetFileFromPathAsync(&path)?.join()?;
        let music = file.Properties()?.GetMusicPropertiesAsync()?.join()?;
        music.Duration()
    };
    let length: Result<TimeSpan> = read();
    u32::try_from(length.ok()?.Duration / 10_000_000).ok()
}

#[cfg(windows)]
fn to_wave(path: &Path, seconds: u32) -> Result<Vec<u8>> {
    use windows::Media::MediaProperties::{
        AudioEncodingProperties, AudioEncodingQuality, MediaEncodingProfile,
    };
    use windows::Media::Transcoding::MediaTranscoder;
    use windows::Storage::Streams::InMemoryRandomAccessStream;
    use windows::Storage::{FileAccessMode, StorageFile};
    let path = windows::core::HSTRING::from(std::path::absolute(path)?.as_path());
    let file = StorageFile::GetFileFromPathAsync(&path)?.join()?;
    let from = file.OpenAsync(FileAccessMode::Read)?.join()?;
    let profile = MediaEncodingProfile::CreateWav(AudioEncodingQuality::Low)?;
    profile.SetAudio(&AudioEncodingProperties::CreatePcm(RATE, 1, 16)?)?;
    let work = MediaTranscoder::new()?;
    work.SetTrimStopTime(TimeSpan {
        Duration: i64::from(seconds) * 10_000_000,
    })?;
    let to = InMemoryRandomAccessStream::new()?;
    let ready = work
        .PrepareStreamTranscodeAsync(&from, &to, &profile)?
        .join()?;
    ready.TranscodeAsync()?.join()?;
    crate::video::bytes(&to)
}

/// What is in a WAV file with 16 bits per sample.
#[cfg(windows)]
fn samples(wave: &[u8]) -> Option<Vec<i16>> {
    let mut rest = wave.get(12..).filter(|_| wave.starts_with(b"RIFF"))?;
    while let Some((head, body)) = rest.split_first_chunk::<8>() {
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if head.starts_with(b"data") {
            let sound = &body[..size.min(body.len())];
            let pairs = sound.as_chunks::<2>().0.iter();
            return Some(pairs.map(|p| i16::from_le_bytes(*p)).collect());
        }
        rest = body.get(size + size % 2..)?;
    }
    None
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

/// Plays one sound or film.
#[cfg(windows)]
pub enum Player {
    Windows(Modern),
    /// Where Windows has no player. For voice messages only.
    Plain(Plain),
}

#[cfg(windows)]
impl Player {
    pub fn play(path: &Path, speed: f64) -> Result<Self> {
        match Modern::play(path, speed) {
            Ok(player) => Ok(Self::Windows(player)),
            Err(e) => Plain::play(path, speed).map(Self::Plain).ok_or(e),
        }
    }

    /// Also with pictures: `tell` is called when there is one after the last was taken.
    pub fn film(path: &Path, latest: Latest, tell: impl Fn() + Send + 'static) -> Result<Self> {
        Modern::film(path, latest, tell).map(Self::Windows)
    }

    pub fn set_speed(&self, speed: f64) -> Result<()> {
        match self {
            Self::Windows(p) => p.set_speed(speed),
            Self::Plain(p) => {
                p.set_speed(speed);
                Ok(())
            }
        }
    }

    /// Only films have a control for it.
    pub fn set_volume(&self, volume: f64) -> Result<()> {
        match self {
            Self::Windows(p) => p.player.SetVolume(volume),
            Self::Plain(_) => Ok(()),
        }
    }

    pub fn toggle(&self) -> Result<()> {
        self.hold(!self.paused())
    }

    pub fn hold(&self, held: bool) -> Result<()> {
        match self {
            Self::Windows(p) if held => p.player.Pause(),
            Self::Windows(p) => p.player.Play(),
            Self::Plain(p) => {
                p.hold(held);
                Ok(())
            }
        }
    }

    pub fn paused(&self) -> bool {
        match self {
            Self::Windows(p) => p.paused(),
            Self::Plain(p) => p.paused(),
        }
    }

    pub fn failed(&self) -> bool {
        match self {
            Self::Windows(p) => p.failed.load(Ordering::Relaxed),
            Self::Plain(p) => p.failed(),
        }
    }

    pub fn ended(&self) -> bool {
        match self {
            Self::Windows(p) => p.ended.load(Ordering::Relaxed),
            Self::Plain(p) => p.ended(),
        }
    }

    /// Tells how far it is, also to those that do not have the player.
    pub fn clock(&self) -> Option<Clock> {
        match self {
            Self::Windows(p) => p.player.PlaybackSession().ok().map(Clock::Windows),
            Self::Plain(p) => Some(Clock::Plain(p.hand())),
        }
    }

    /// Seconds played, and in total; the latter is 0 until known.
    pub fn progress(&self) -> (f64, f64) {
        match self {
            Self::Windows(p) => p.progress(),
            Self::Plain(p) => p.progress(),
        }
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        match self {
            Self::Windows(p) => p.seek(seconds),
            Self::Plain(p) => {
                p.seek(seconds);
                Ok(())
            }
        }
    }
}

/// Windows' own player. It is loaded with the first sound.
#[cfg(windows)]
pub struct Modern {
    player: MediaPlayer,
    failed: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
}

#[cfg(windows)]
impl Modern {
    fn play(path: &Path, speed: f64) -> Result<Self> {
        Self::start(MediaPlayer::new()?, path, speed)
    }

    /// Also with pictures: `tell` is called when there is one after the last was taken.
    fn film(path: &Path, latest: Latest, tell: impl Fn() + Send + 'static) -> Result<Self> {
        let player = MediaPlayer::new()?;
        player.SetIsVideoFrameServerEnabled(true)?;
        let screen = Screen::new(latest)?;
        player.VideoFrameAvailable(&TypedEventHandler::new(
            move |player: Ref<MediaPlayer>, _| {
                // One that is lost does not matter: the next comes soon.
                if let Some(true) = player.as_ref().and_then(|p| screen.follow(p).ok()) {
                    tell();
                }
                Ok(())
            },
        ))?;
        Self::start(player, path, 1.)
    }

    fn start(player: MediaPlayer, path: &Path, speed: f64) -> Result<Self> {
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

    fn set_speed(&self, speed: f64) -> Result<()> {
        self.player.PlaybackSession()?.SetPlaybackRate(speed)
    }

    fn paused(&self) -> bool {
        let state = self
            .player
            .PlaybackSession()
            .and_then(|s| s.PlaybackState());
        state == Ok(MediaPlaybackState::Paused)
    }

    /// Seconds played, and in total; the latter is 0 until known.
    fn progress(&self) -> (f64, f64) {
        let Ok(session) = self.player.PlaybackSession() else {
            return (0., 0.);
        };
        let seconds = |t: Result<TimeSpan>| t.map_or(0., |t| t.Duration as f64 / 1e7);
        (
            seconds(session.Position()),
            seconds(session.NaturalDuration()),
        )
    }

    fn seek(&self, seconds: f64) -> Result<()> {
        let to = TimeSpan {
            Duration: (seconds * 1e7) as i64,
        };
        self.player.PlaybackSession()?.SetPosition(to)
    }
}

#[cfg(windows)]
pub enum Clock {
    Windows(windows::Media::Playback::MediaPlaybackSession),
    Plain(crate::plain::Hand),
}

#[cfg(windows)]
impl Clock {
    /// Zero until something is heard.
    pub fn position(&self) -> Duration {
        match self {
            Self::Windows(session) => {
                let played = session.Position().map_or(0, |t| t.Duration);
                Duration::from_nanos(u64::try_from(played).unwrap_or(0) * 100)
            }
            Self::Plain(hand) => hand.position(),
        }
    }
}

#[cfg(windows)]
impl Drop for Modern {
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

    #[test]
    fn loudness_is_drawn_and_silence_is_noticed() {
        assert_eq!(level(&[]), 0.);
        assert_eq!(level(&[0; 1600]), 0.);
        assert!(level(&[i16::MAX; 1600]) > 0.99);
        let (quiet, normal) = (level(&[40, -40]), level(&tone(1)));
        assert!(
            quiet > 0. && quiet < 0.05 && normal > 0.6,
            "{quiet} {normal}"
        );
        assert!(!is_silent(&[0.; 10]), "too early to say");
        assert!(is_silent(&[0.01; 30]));
        let mut spoken = vec![0.; 30];
        spoken[3] = 0.4;
        assert!(!is_silent(&spoken));
    }

    #[cfg(windows)]
    #[test]
    fn a_device_that_is_gone_gives_way_to_the_usual_one() {
        let run = |chosen, ends: &[End]| {
            let (started, ready) = std::sync::mpsc::channel();
            let (stop, mut tried) = (AtomicBool::new(false), vec![]);
            let mut ends = ends.iter();
            with_device(chosen, &stop, &started, |device, on| {
                tried.push(device);
                match ends.next() {
                    // One that worked for a while.
                    Some(End::Done) => on(),
                    Some(End::Gone) => return End::Gone,
                    None => return End::Done,
                }
                End::Gone
            });
            (tried, ready.try_recv().ok())
        };
        const USUAL: u32 = WAVE_MAPPER;
        // It cannot be opened, and nor can the usual one.
        let nothing = run(3, &[End::Gone, End::Gone]);
        assert_eq!(nothing, (vec![3, USUAL], Some(false)));
        // The usual one can.
        let other = run(3, &[End::Gone, End::Done]);
        assert_eq!(other, (vec![3, USUAL, USUAL], Some(true)));
        // Unplugged in the middle.
        assert_eq!(run(3, &[End::Done]), (vec![3, USUAL], Some(true)));
    }

    #[cfg(windows)]
    /// Only silence is played.
    #[test]
    #[ignore = "needs a speaker"]
    fn the_speaker_can_be_changed_while_somebody_speaks() {
        let (ear, heard) = async_channel::bounded(4);
        let (said, mouth) = async_channel::bounded(8);
        let mut line = Line {
            heard,
            said,
            ear,
            mouth,
            deaf: Default::default(),
            mute: Default::default(),
            echo: Default::default(),
        };
        let speakers = crate::devices::all().speakers;
        let first = speakers.first().expect("a speaker").id;
        // The usual one, one of the list, and one that is not plugged in.
        for chosen in [0, first, 12345] {
            assert!(line.speak_with(chosen));
            for _ in 0..20 {
                line.said.send_blocking(vec![0; PIECE]).unwrap();
            }
            let waits = (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(20));
                line.said.is_empty()
            });
            assert!(waits, "{chosen} plays");
        }
    }

    /// Only silence is played, and what is heard is thrown away.
    #[test]
    #[ignore = "needs a microphone and a sound device"]
    fn a_call_hears_and_speaks_at_once() {
        let line = Line::open(0, 0).expect("microphone and speaker");
        for _ in 0..5 {
            line.said.send_blocking(vec![0; PIECE]).unwrap();
            assert_eq!(line.heard.recv_blocking().unwrap().len(), PIECE);
        }
        let heard = line.heard.clone();
        drop(line);
        // The microphone lets go by itself.
        while heard.recv_blocking().is_ok() {}
    }

    #[cfg(windows)]
    /// Plays a film that comes with Windows, without sound.
    #[test]
    #[ignore = "needs a video that not every Windows has"]
    fn a_film_gives_its_pictures() {
        let film = Path::new(
            r"C:\Windows\SystemApps\Microsoft.Windows.CloudExperienceHost_cw5n1h2txyewy\media\oobe-intro.mp4",
        );
        let latest = Latest::default();
        let (out, told) = std::sync::mpsc::channel();
        let player = Player::film(film, latest.clone(), move || {
            let _ = out.send(());
        })
        .unwrap();
        player.set_volume(0.).unwrap();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..40 {
            told.recv_timeout(Duration::from_secs(20))
                .expect("a picture");
            let p = latest.take().unwrap();
            assert_eq!(p.rgb.len(), (p.width * p.height * 3) as usize);
            assert!(p.width > 100 && p.height > 100);
            seen.insert(p.rgb);
        }
        assert!(seen.len() > 5, "only {} different pictures", seen.len());
        assert!(!player.failed() && player.progress().0 > 0.);
        let known = crate::video::probe(film).unwrap();
        assert!((player.progress().1 - f64::from(known.seconds)).abs() < 2.);
    }

    #[cfg(windows)]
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
