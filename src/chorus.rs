//! The sound of a call with several people. Everybody's voice arrives on its own, so it can be
//! told who speaks, and one of them can be made louder or quieter than the others.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use whatsapp_rust::async_channel::{Receiver, Sender, TryRecvError, TrySendError, bounded};
use whatsapp_rust::bytes::Bytes;
use whatsapp_rust::voip::{
    AudioCodec, AudioFormat, AudioRtpProfile, EncodedAudioFrame, depacketize_opus_from_mlow,
};
use whatsapp_rust::wacore::voip::group_audio::{GROUP_MIX_CHUNK_SAMPLES, ParticipantAudioMixer};
use whatsapp_rust::wacore::voip::rtp::RTP_PAYLOAD_TYPE_MLOW_RED;
use whatsapp_rust::wacore::voip::{MlowDecoder, MlowEncoder};

/// What we send. Others may send something else.
pub const FORMAT: AudioFormat = AudioFormat::MLOW_16KHZ_60MS;
/// Tells the others that there is nothing to hear, so that they do not think we are gone.
const SILENCE: [u8; 1] = [0x90];
/// Samples in one packet, and in one piece for the speaker.
const PIECE: usize = 960;
/// Two chunks of the mixer. Often enough that nothing comes late, and seldom enough to rest.
const STEP: Duration = Duration::from_millis(20);
const CHUNKS: usize = 2;
/// Late by more than this, the lost time is not made up for.
const LATE: Duration = Duration::from_millis(200);
/// Packets that wait: a second for each of a full call.
const ARRIVING: usize = 512;
/// As loud as this counts as speech: a quiet voice does, the hiss of a room does not.
const SPEECH: f32 = 330.;
/// How long somebody still speaks after the last sound, so that the sign does not flicker.
const PAUSE: Duration = Duration::from_millis(600);
/// How often the signs may change.
const TELL: Duration = Duration::from_millis(200);
/// Somebody who was silent so long left the call, or has lost the connection.
const GONE: Duration = Duration::from_secs(30);
/// The loudest that a voice can be made, in percent.
pub const LOUDEST: u32 = 200;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Our microphone is off.
    muted: AtomicBool,
    /// Of those that are not as loud as they came: 1 is that.
    volumes: Mutex<HashMap<String, f32>>,
}

/// Both directions of the sound. It ends once this is dropped.
pub struct Chorus(Arc<Shared>);

impl Drop for Chorus {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

/// What the call sends, and where it puts what it gets.
pub type Packets = (Receiver<Bytes>, Sender<EncodedAudioFrame>);

impl Chorus {
    /// Between the microphone and speaker on one side and the call on the other. `tell` gets
    /// the ids of those who speak whenever that changes.
    pub fn open(
        heard: Receiver<Vec<i16>>,
        said: Sender<Vec<i16>>,
        tell: impl Fn(Vec<String>) + Send + 'static,
    ) -> (Self, Packets) {
        let shared = Arc::new(Shared::default());
        let (out, sent) = bounded(4);
        let (arrive, arriving) = bounded(ARRIVING);
        let own = shared.clone();
        let sing = std::thread::Builder::new().name("own voice".into());
        // Without a thread there is no sound in that direction; the call goes on.
        drop(sing.spawn(move || sing_along(&own, &heard, &out)));
        let own = shared.clone();
        let hear = std::thread::Builder::new().name("voices".into());
        drop(hear.spawn(move || hear_all(&own, &arriving, &said, &tell)));
        (Self(shared), (sent, arrive))
    }

    /// Nothing of the microphone leaves this PC while it is muted.
    pub fn mute(&self, on: bool) {
        self.0.muted.store(on, Ordering::Relaxed);
    }

    /// How loud we hear somebody, in percent. The others notice nothing.
    pub fn set_volume(&self, who: &str, percent: u32) {
        let mut volumes = self
            .0
            .volumes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match percent {
            100 => volumes.remove(who),
            _ => volumes.insert(who.into(), percent.min(LOUDEST) as f32 / 100.),
        };
    }
}

fn sing_along(shared: &Shared, heard: &Receiver<Vec<i16>>, out: &Sender<Bytes>) {
    let mut coder = MlowEncoder::new();
    let mut packet = vec![];
    while let Ok(piece) = heard.recv_blocking() {
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let quiet = shared.muted.load(Ordering::Relaxed);
        let sent = if quiet || coder.encode_i16_into(&piece, &mut packet).is_err() {
            // What comes after a pause does not go on from what was before it.
            coder.reset();
            Bytes::from_static(&SILENCE)
        } else {
            Bytes::copy_from_slice(&packet)
        };
        // Late sound is worth nothing.
        if let Err(TrySendError::Closed(_)) = out.try_send(sent) {
            break;
        }
    }
}

/// The voice of one device.
struct Voice {
    /// Whose it is.
    who: String,
    mlow: MlowDecoder,
    /// Only for those who send it.
    opus: Option<Opus>,
    heard: Instant,
    spoke: Option<Instant>,
}

impl Voice {
    fn new(who: String, now: Instant) -> Self {
        Self {
            who,
            mlow: MlowDecoder::new(),
            opus: None,
            heard: now,
            spoke: None,
        }
    }

    fn decode(&mut self, frame: &EncodedAudioFrame) -> Vec<i16> {
        if frame.codec == AudioCodec::Opus {
            let mut packet = frame.data.to_vec();
            // Inside the other format the first byte has another meaning.
            let wrapped = frame.format.rtp_profile == AudioRtpProfile::Mlow;
            if wrapped && depacketize_opus_from_mlow(&mut packet).is_err() {
                return vec![];
            }
            if self.opus.is_none() {
                self.opus = Opus::new();
            }
            let decoded = self.opus.as_mut().map(|opus| opus.decode(&packet));
            return decoded.unwrap_or_default();
        }
        let twice = frame.payload_type == RTP_PAYLOAD_TYPE_MLOW_RED;
        self.mlow.set_redundancy(i32::from(twice));
        let whole = |v: f32| (v * 32767.).clamp(-32768., 32767.) as i16;
        self.mlow
            .decode(&frame.data)
            .into_iter()
            .map(whole)
            .collect()
    }
}

fn hear_all(
    shared: &Shared,
    arriving: &Receiver<EncodedAudioFrame>,
    said: &Sender<Vec<i16>>,
    tell: &impl Fn(Vec<String>),
) {
    let mut voices: HashMap<String, Voice> = HashMap::new();
    let mut mixer = ParticipantAudioMixer::new();
    let mut piece: Vec<i16> = Vec::with_capacity(PIECE);
    let mut speaking = vec![];
    let mut next = Instant::now();
    let mut told = next;
    while !shared.stop.load(Ordering::Relaxed) {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        let now = Instant::now();
        next = (next + STEP).max(now.checked_sub(LATE).unwrap_or(now));
        loop {
            let frame = match arriving.try_recv() {
                Ok(frame) => frame,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => return,
            };
            let Some(who) = &frame.sender else { continue };
            let who = who.to_non_ad_string();
            // Each device has a stream of its own.
            let device = frame.device.as_ref().map_or(who.clone(), |d| d.to_string());
            let fresh = || Voice::new(who, now);
            let voice = voices.entry(device.clone()).or_insert_with(fresh);
            let mut samples = voice.decode(&frame);
            voice.heard = now;
            if loudness(&samples) > SPEECH {
                voice.spoke = Some(now);
            }
            change_volume(shared, &voice.who, &mut samples);
            mixer.push(&device, &samples);
        }
        for _ in 0..CHUNKS {
            match mixer.mix_chunk() {
                Some(chunk) => piece.extend(chunk),
                // Nobody speaks. What was begun is still played to its end.
                None if piece.is_empty() => continue,
                None => piece.resize(piece.len() + GROUP_MIX_CHUNK_SAMPLES, 0),
            }
            if piece.len() >= PIECE
                && let Err(TrySendError::Closed(_)) = said.try_send(std::mem::take(&mut piece))
            {
                return;
            }
        }
        if now.duration_since(told) < TELL {
            continue;
        }
        told = now;
        voices.retain(|device, voice| {
            let here = now.duration_since(voice.heard) < GONE;
            if !here {
                mixer.reset(device);
            }
            here
        });
        let loud = |v: &&Voice| v.spoke.is_some_and(|at| now.duration_since(at) < PAUSE);
        let now_speaking: HashSet<&String> = voices.values().filter(loud).map(|v| &v.who).collect();
        let mut now_speaking: Vec<String> = now_speaking.into_iter().cloned().collect();
        now_speaking.sort_unstable();
        if now_speaking != speaking {
            speaking.clone_from(&now_speaking);
            tell(now_speaking);
        }
    }
}

/// How loud it is on average, as samples are counted.
fn loudness(samples: &[i16]) -> f32 {
    let sum: f32 = samples.iter().map(|v| f32::from(*v).powi(2)).sum();
    (sum / samples.len().max(1) as f32).sqrt()
}

fn change_volume(shared: &Shared, who: &str, samples: &mut [i16]) {
    let volumes = shared
        .volumes
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(volume) = volumes.get(who) else {
        return;
    };
    for v in samples {
        // Too loud stays at the loudest there is.
        *v = (f32::from(*v) * volume) as i16;
    }
}

/// The other format of voices, which the library leaves to us.
struct Opus(Vec<u128>);

/// The longest packet there is: 120 ms.
const LONGEST: usize = 1_920;

impl Opus {
    fn new() -> Option<Self> {
        use unsafe_libopus::{opus_decoder_get_size, opus_decoder_init};
        // SAFETY: the decoder lives in memory of the size it asks for, aligned to 16 bytes.
        // It holds no pointers into itself, and the memory does not move anyway.
        unsafe {
            let size = opus_decoder_get_size(1) as usize;
            let mut memory = vec![0u128; size.div_ceil(16)];
            let ready = opus_decoder_init(memory.as_mut_ptr().cast(), 16_000, 1);
            (ready == 0).then_some(Self(memory))
        }
    }

    /// Nothing if the packet is broken.
    fn decode(&mut self, packet: &[u8]) -> Vec<i16> {
        let mut samples = vec![0i16; LONGEST];
        // SAFETY: `new` has prepared the memory, and both buffers are as long as stated.
        let made = unsafe {
            unsafe_libopus::opus_decode(
                self.0.as_mut_ptr().cast(),
                packet.as_ptr(),
                packet.len() as i32,
                samples.as_mut_ptr(),
                LONGEST as i32,
                0,
            )
        };
        samples.truncate(made.max(0) as usize);
        samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::Jid;
    use whatsapp_rust::voip::packetize_opus_for_mlow;

    const RANI: &str = "111@lid";
    const BUDI: &str = "222@lid";

    /// A tone, so loud and so high.
    fn tone(pieces: usize, loud: f32, hertz: f32) -> Vec<Vec<i16>> {
        let sample = |i: usize| (i as f32 * hertz * std::f32::consts::TAU / 16_000.).sin() * loud;
        let all: Vec<i16> = (0..pieces * PIECE).map(|i| sample(i) as i16).collect();
        all.chunks(PIECE).map(<[i16]>::to_vec).collect()
    }

    fn frame(who: &str, format: AudioFormat, data: Vec<u8>) -> EncodedAudioFrame {
        let sender: Jid = who.parse().unwrap();
        let mut device = sender.clone();
        device.device = 3;
        EncodedAudioFrame::builder()
            .format(format)
            .codec(format.codec)
            .data(Bytes::from(data))
            .payload_type(120)
            .sequence_number(0)
            .timestamp(0)
            .marker(false)
            .sender(sender)
            .device(device)
            .build()
    }

    /// The same sound as MLOW, as Opus, and as Opus wrapped into the other.
    fn coded(pieces: &[Vec<i16>], format: AudioFormat) -> Vec<Vec<u8>> {
        use unsafe_libopus::*;
        if format.codec == AudioCodec::Mlow {
            let mut coder = MlowEncoder::new();
            let coded = pieces.iter().map(|piece| {
                let mut packet = vec![];
                coder.encode_i16_into(piece, &mut packet).unwrap();
                packet
            });
            return coded.collect();
        }
        let wrapped = format.rtp_profile == AudioRtpProfile::Mlow;
        let mut out = vec![];
        // SAFETY: as in `voice::encode`.
        unsafe {
            let size = opus_encoder_get_size(1) as usize;
            let mut memory = vec![0u128; size.div_ceil(16)];
            let coder = memory.as_mut_ptr().cast();
            // Only this kind can be wrapped.
            let kind = match wrapped {
                true => OPUS_APPLICATION_RESTRICTED_LOWDELAY,
                false => OPUS_APPLICATION_VOIP,
            };
            assert_eq!(opus_encoder_init(coder, 16_000, 1, kind), 0);
            for piece in pieces {
                let mut packet = vec![0u8; 1275];
                let n = opus_encode(coder, piece.as_ptr(), 960, packet.as_mut_ptr(), 1275);
                packet.truncate(n as usize);
                if wrapped {
                    packetize_opus_for_mlow(&mut packet).unwrap();
                }
                out.push(packet);
            }
        }
        out
    }

    /// Everything that is played while these arrive, and who spoke at any time.
    fn play(
        frames: Vec<Vec<EncodedAudioFrame>>,
        volumes: &[(&str, u32)],
    ) -> (Vec<i16>, Vec<String>) {
        let (_mic, heard) = bounded(1);
        let (said, played) = bounded(200);
        let (told, tells) = std::sync::mpsc::channel();
        let (chorus, (_, sink)) = Chorus::open(heard, said, move |who| drop(told.send(who)));
        for (who, percent) in volumes {
            chorus.set_volume(who, *percent);
        }
        for together in frames {
            for frame in together {
                sink.send_blocking(frame).unwrap();
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        std::thread::sleep(Duration::from_millis(400));
        drop(chorus);
        let mut all = vec![];
        while let Ok(piece) = played.recv_blocking() {
            assert_eq!(piece.len(), PIECE);
            all.extend(piece);
        }
        let mut spoke: Vec<String> = tells.try_iter().flatten().collect();
        spoke.sort_unstable();
        spoke.dedup();
        (all, spoke)
    }

    #[test]
    fn everybody_is_heard_in_whatever_format_they_send() {
        let sound = tone(8, 9000., 300.);
        for format in [
            AudioFormat::MLOW_16KHZ_60MS,
            AudioFormat::OPUS_16KHZ_60MS,
            AudioFormat::OPUS_MLOW_16KHZ_60MS,
        ] {
            let coded = coded(&sound, format);
            let frames = coded.into_iter().map(|c| vec![frame(RANI, format, c)]);
            let (played, spoke) = play(frames.collect(), &[]);
            let loud = loudness(&played[PIECE..played.len().min(PIECE * 6)]);
            assert!(loud > 2500., "{format:?}: {loud}");
            assert_eq!(spoke, [RANI], "{format:?}");
        }
    }

    #[test]
    fn one_of_two_can_be_made_silent_and_the_other_stays() {
        let mlow = AudioFormat::MLOW_16KHZ_60MS;
        let both = |volumes: &[(&str, u32)]| {
            let rani = coded(&tone(8, 9000., 300.), mlow);
            let budi = coded(&tone(8, 9000., 700.), AudioFormat::OPUS_16KHZ_60MS);
            let pairs = rani.into_iter().zip(budi).map(|(a, b)| {
                let budi = frame(BUDI, AudioFormat::OPUS_16KHZ_60MS, b);
                vec![frame(RANI, mlow, a), budi]
            });
            play(pairs.collect(), volumes)
        };
        /// How much of a tone there is.
        fn part(samples: &[i16], hertz: f32) -> f32 {
            let turn = |i: usize| i as f32 * hertz * std::f32::consts::TAU / 16_000.;
            let sum = |f: fn(f32) -> f32| {
                let each = samples.iter().enumerate();
                each.map(|(i, v)| f32::from(*v) * f(turn(i))).sum::<f32>()
            };
            sum(f32::sin).hypot(sum(f32::cos)) / samples.len() as f32
        }
        let middle = |s: &[i16]| s[PIECE..PIECE * 5].to_vec();
        let (played, spoke) = both(&[]);
        let whole = middle(&played);
        assert!(part(&whole, 300.) > 1000. && part(&whole, 700.) > 1000.);
        assert_eq!(spoke, [RANI, BUDI]);
        let (played, spoke) = both(&[(BUDI, 0)]);
        let one = middle(&played);
        assert!(part(&one, 300.) > 1000., "{}", part(&one, 300.));
        assert!(part(&one, 700.) < 100., "{}", part(&one, 700.));
        // It is still told that they speak.
        assert_eq!(spoke, [RANI, BUDI]);
    }

    #[test]
    fn nothing_of_a_muted_microphone_is_sent() {
        let (mic, heard) = bounded(4);
        let (said, _played) = bounded(4);
        let (chorus, (sent, _sink)) = Chorus::open(heard, said, |_| {});
        let loud = tone(1, 9000., 300.).remove(0);
        mic.send_blocking(loud.clone()).unwrap();
        assert!(sent.recv_blocking().unwrap().len() > 10);
        chorus.mute(true);
        for _ in 0..3 {
            mic.send_blocking(loud.clone()).unwrap();
            assert_eq!(sent.recv_blocking().unwrap()[..], SILENCE);
        }
        chorus.mute(false);
        mic.send_blocking(loud).unwrap();
        assert!(sent.recv_blocking().unwrap().len() > 10);
        // Once the call is over both ends close.
        drop((chorus, mic));
        assert!(sent.recv_blocking().is_err());
    }

    #[test]
    fn a_broken_packet_disturbs_nobody() {
        let mlow = AudioFormat::MLOW_16KHZ_60MS;
        let good = coded(&tone(8, 9000., 300.), mlow);
        let frames = good.into_iter().map(|c| {
            vec![
                frame(BUDI, AudioFormat::OPUS_16KHZ_60MS, vec![0xff, 0xff, 0xff]),
                frame(BUDI, AudioFormat::OPUS_MLOW_16KHZ_60MS, vec![1]),
                frame(RANI, mlow, c),
            ]
        });
        let (played, spoke) = play(frames.collect(), &[]);
        assert!(loudness(&played[PIECE..PIECE * 5]) > 2500.);
        assert_eq!(spoke, [RANI]);
        // Silence is not speech.
        let quiet = (0..4).map(|_| vec![frame(RANI, mlow, SILENCE.to_vec())]);
        assert_eq!(play(quiet.collect(), &[]).1, Vec::<String>::new());
    }
}
