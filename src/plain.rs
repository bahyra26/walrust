//! Plays voice messages where Windows has no player: before Windows 10, and in editions
//! without media. It reads only Opus in an Ogg file, which is what phones record.
use crate::voice::{HEADER, RATE, headers, is_done, sound};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_MAPPER, waveOutClose, waveOutOpen, waveOutPrepareHeader,
    waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};

/// The sound that this user chose for news in Windows.
pub fn chime() {
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;
    // SAFETY: a plain call. Without a speaker nothing is heard.
    let _ = unsafe { MessageBeep(MB_ICONASTERISK) };
}

/// 50 ms: little enough that stopping is heard at once.
const PIECE: usize = RATE as usize / 20;
const PIECES: usize = 4;
/// Of a file. Google takes less, and phones seldom record more.
const MOST: u64 = 32 << 20;
/// Two hours.
const LONGEST: usize = 2 * 60 * 60 * RATE as usize;
/// Of one Opus packet, by its standard.
const PACKET: usize = RATE as usize * 120 / 1000;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    paused: AtomicBool,
    ended: AtomicBool,
    failed: AtomicBool,
    /// The next sample to be played.
    at: AtomicUsize,
    /// In hundredths.
    speed: AtomicU32,
    /// All samples, once they are read.
    length: OnceLock<usize>,
}

/// Silent once dropped.
pub struct Plain(Arc<Shared>);

impl Drop for Plain {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

/// Tells how far the sound is.
pub struct Hand(Arc<Shared>);

impl Hand {
    pub fn position(&self) -> Duration {
        Duration::from_secs_f64(self.0.at.load(Ordering::Relaxed) as f64 / f64::from(RATE))
    }
}

impl Plain {
    /// `None` if this is something else than a voice message.
    pub fn play(path: &Path, speed: f64) -> Option<Self> {
        let size = std::fs::metadata(path).ok()?.len();
        let file = (size <= MOST).then(|| std::fs::read(path).ok())??;
        let packets = packets(&file).filter(|p| !p.is_empty())?;
        let shared = Arc::new(Shared::default());
        let new = Self(shared.clone());
        new.set_speed(speed);
        std::thread::Builder::new()
            .name("plain sound".into())
            .spawn(move || {
                let samples = decode(&packets);
                let _ = shared.length.set(samples.len());
                let played = !samples.is_empty() && follow(&samples, &shared);
                shared.failed.store(!played, Ordering::Relaxed);
            })
            .ok()?;
        Some(new)
    }

    pub fn set_speed(&self, speed: f64) {
        let speed = (speed.clamp(0.5, 3.) * 100.) as u32;
        self.0.speed.store(speed, Ordering::Relaxed);
    }

    pub fn hold(&self, held: bool) {
        self.0.paused.store(held, Ordering::Relaxed);
    }

    pub fn paused(&self) -> bool {
        self.0.paused.load(Ordering::Relaxed)
    }

    pub fn failed(&self) -> bool {
        self.0.failed.load(Ordering::Relaxed)
    }

    pub fn ended(&self) -> bool {
        self.0.ended.load(Ordering::Relaxed)
    }

    /// Seconds played, and in total; the latter is 0 until known.
    pub fn progress(&self) -> (f64, f64) {
        let total = self.0.length.get().copied().unwrap_or(0);
        let at = Hand(self.0.clone()).position().as_secs_f64();
        (at, total as f64 / f64::from(RATE))
    }

    pub fn seek(&self, seconds: f64) {
        let to = (seconds.max(0.) * f64::from(RATE)) as usize;
        self.0.at.store(to, Ordering::Relaxed);
    }

    pub fn hand(&self) -> Hand {
        Hand(self.0.clone())
    }
}

/// Plays until the end or until told to stop. Returns whether there was a speaker.
fn follow(samples: &[i16], shared: &Shared) -> bool {
    while !shared.stop.load(Ordering::Relaxed) {
        let at = shared.at.load(Ordering::Relaxed);
        if at >= samples.len() {
            shared.ended.store(true, Ordering::Relaxed);
            return true;
        }
        if shared.paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        } else if !stretch(samples, shared) {
            return false;
        }
    }
    true
}

/// Plays from where it stands at one speed. Returns early for a pause, a jump or another
/// speed, and `false` if Windows has nothing to play on.
fn stretch(samples: &[i16], shared: &Shared) -> bool {
    let speed = shared.speed.load(Ordering::Relaxed);
    // shortcut: faster is also higher. Keeping the pitch would take a filter of its own.
    let format = sound(RATE * speed / 100);
    let mut device = HWAVEOUT::default();
    // SAFETY: the format and `device` live through the call.
    let opened = unsafe {
        let device = Some(&raw mut device);
        waveOutOpen(device, WAVE_MAPPER, &format, None, None, CALLBACK_NULL)
    };
    if opened != 0 {
        return false;
    }
    let mut buffers = vec![vec![0i16; PIECE]; PIECES];
    let mut headers = headers(&mut buffers);
    // Where the samples of each buffer begin, while it waits or is played.
    let mut starts = [None; PIECES];
    let mut given = shared.at.load(Ordering::Relaxed);
    let mut told = given;
    // SAFETY: buffers and headers stay where they are until the device is closed below, and
    // are written only while Windows does not play them.
    unsafe {
        for h in &mut headers {
            waveOutPrepareHeader(device, h, HEADER);
        }
        loop {
            let jumped = shared.at.load(Ordering::Relaxed) != told;
            let other = shared.speed.load(Ordering::Relaxed) != speed;
            let quiet = shared.paused.load(Ordering::Relaxed);
            if jumped || other || quiet || shared.stop.load(Ordering::Relaxed) {
                break;
            }
            for i in 0..PIECES {
                let header = &raw mut headers[i];
                if starts[i].is_some() && is_done(header) {
                    starts[i] = None;
                }
                if starts[i].is_none() && given < samples.len() {
                    let part = &samples[given..samples.len().min(given + PIECE)];
                    buffers[i][..part.len()].copy_from_slice(part);
                    (*header).dwBufferLength = size_of_val(part) as u32;
                    waveOutWrite(device, header, HEADER);
                    starts[i] = Some(given);
                    given += part.len();
                }
            }
            // What is heard now is the oldest that is not through.
            let heard = starts.iter().flatten().min().copied().unwrap_or(given);
            // Unless somebody jumped in the meantime.
            let order = Ordering::Relaxed;
            if shared
                .at
                .compare_exchange(told, heard, order, order)
                .is_err()
                || heard >= samples.len()
            {
                break;
            }
            told = heard;
            std::thread::sleep(Duration::from_millis(10));
        }
        waveOutReset(device);
        for h in &mut headers {
            waveOutUnprepareHeader(device, h, HEADER);
        }
        waveOutClose(device);
    }
    true
}

/// The Opus packets of an Ogg file, without the two that describe it. `None` if it holds
/// anything else. Everything received is untrusted.
fn packets(file: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut found: Vec<Vec<u8>> = vec![];
    let mut open = vec![];
    let mut rest = file;
    while let Some((head, body)) = rest.split_first_chunk::<27>() {
        if !head.starts_with(b"OggS") {
            break;
        }
        let Some((lengths, mut body)) = body.split_at_checked(head[26].into()) else {
            break;
        };
        for &length in lengths {
            // What comes before a break is still worth hearing.
            let (part, after) = body.split_at(body.len().min(length.into()));
            open.extend_from_slice(part);
            body = after;
            // A full one goes on in the next.
            if length < 255 {
                found.push(std::mem::take(&mut open));
            }
        }
        rest = body;
    }
    let is_voice = found.first()?.starts_with(b"OpusHead");
    is_voice.then(|| found.split_off(found.len().min(2)))
}

/// Mono samples at [`RATE`]. Broken packets are left out.
fn decode(packets: &[Vec<u8>]) -> Vec<i16> {
    use unsafe_libopus::{opus_decode, opus_decoder_get_size, opus_decoder_init};
    let mut samples = vec![];
    let mut part = vec![0i16; PACKET];
    // SAFETY: the decoder lives in memory of the size it asks for, aligned to 16 bytes, and
    // every buffer is as long as stated.
    unsafe {
        let size = opus_decoder_get_size(1) as usize;
        let mut memory = vec![0u128; size.div_ceil(16)];
        let decoder = memory.as_mut_ptr().cast();
        if opus_decoder_init(decoder, RATE as i32, 1) != 0 {
            return samples;
        }
        for packet in packets.iter().filter(|p| !p.is_empty()) {
            let made = opus_decode(
                decoder,
                packet.as_ptr(),
                packet.len() as i32,
                part.as_mut_ptr(),
                PACKET as i32,
                0,
            );
            let made = usize::try_from(made).unwrap_or(0).min(PACKET);
            samples.extend_from_slice(&part[..made]);
            if samples.len() > LONGEST {
                break;
            }
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_we_record_is_heard_again() {
        let wave = |i| ((i as f32 * 0.17).sin() * 8000.) as i16;
        let tone: Vec<i16> = (0..3 * RATE as usize).map(wave).collect();
        let file = crate::voice::encode(&tone).ogg;
        let found = packets(&file).unwrap();
        assert_eq!(found.len(), 150, "20 ms each");
        let back = decode(&found);
        assert_eq!(back.len(), tone.len());
        let loud = |s: &[i16]| s.iter().map(|v| f64::from(*v).abs()).sum::<f64>() / s.len() as f64;
        let (was, is) = (loud(&tone), loud(&back));
        assert!((was - is).abs() < was / 5., "{was} and {is}");
        // Broken files end, and do no harm.
        assert!(packets(b"RIFF").is_none() && packets(b"").is_none());
        for cut in (0..file.len()).step_by(97) {
            let mut odd = file[..cut].to_vec();
            if let Some(byte) = odd.get_mut(cut / 2) {
                *byte ^= 0x55;
            }
            packets(&odd).map(|p| decode(&p));
        }
    }

    /// Only silence is played.
    #[test]
    #[ignore = "needs a sound device"]
    fn it_plays_pauses_jumps_and_ends() {
        let path = std::env::temp_dir().join(format!("walrust-plain-{}.ogg", std::process::id()));
        let silence = vec![0; 4 * RATE as usize];
        std::fs::write(&path, crate::voice::encode(&silence).ogg).unwrap();
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        let player = Plain::play(&path, 1.).unwrap();
        // Reading the file and waking the speaker take a moment.
        let mut tries = 0;
        while player.progress().0 == 0. && tries < 500 {
            wait(10);
            tries += 1;
        }
        let (began, first) = (std::time::Instant::now(), player.progress().0);
        wait(1500);
        let (at, total) = player.progress();
        let pace = (at - first) / began.elapsed().as_secs_f64();
        println!("began after {tries}0 ms, pace {pace}");
        assert!((0.8..1.2).contains(&pace), "{pace}");
        assert!((3.9..4.1).contains(&total), "{total}");
        player.hold(true);
        wait(150);
        let held = player.progress().0;
        wait(300);
        assert_eq!(player.progress().0, held);
        player.set_speed(2.);
        player.seek(3.);
        player.hold(false);
        wait(1300);
        assert!(
            player.ended() && !player.failed(),
            "{:?}",
            player.progress()
        );
        std::fs::remove_file(&path).unwrap();
    }
}
