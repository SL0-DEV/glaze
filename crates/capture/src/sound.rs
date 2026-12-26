//! What a recording hears: the PC and the microphone, each on the clock of the picture.
//!
//! Windows hands sound over in packets and says when each began. A PC that plays nothing sends
//! none at all, so a packet goes where it belongs, not after the one before it. Either source can
//! be switched on and off, unplugged or replaced while the recording runs on.
use crate::encode::{Movie, RATE};
use anyhow::Result;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::E_ACCESSDENIED,
    Media::Audio::*,
    System::{
        Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
};

/// Frames of sound a second, as the clock counts them.
const FRAMES: i64 = RATE as i64;
/// Packets come up to this late, so sound is written this far behind the picture.
const BEHIND: i64 = FRAMES / 10;
/// Less than this between two packets is the clock's own trembling, not silence.
const JITTER: i64 = FRAMES / 25;

/// A source as the stop control shows and switches it, and the recording reads it.
#[derive(Default)]
pub struct Heard {
    on: AtomicBool,
    level: AtomicU8,
    trouble: Mutex<Option<&'static str>>,
}
impl Heard {
    pub fn new(on: bool) -> Self {
        Self {
            on: on.into(),
            ..Self::default()
        }
    }
    pub fn on(&self) -> bool {
        self.on.load(Relaxed)
    }
    pub fn flip(&self) {
        self.on.fetch_xor(true, Relaxed);
    }
    /// How loud it is now, 0 to 100.
    pub fn level(&self) -> u8 {
        self.level.load(Relaxed)
    }
    /// Why nothing is heard although it is on.
    pub fn trouble(&self) -> Option<&'static str> {
        *self.trouble.lock().unwrap()
    }
    pub fn set(&self, level: u8, trouble: Option<&'static str>) {
        self.level.store(level, Relaxed);
        *self.trouble.lock().unwrap() = trouble;
    }
}

/// Stereo samples from one point of the recording on.
#[derive(Default)]
struct Track {
    from: i64,
    samples: VecDeque<i16>,
}
impl Track {
    /// Adds a packet that began at frame `at` and arrived at `now`.
    fn put(&mut self, at: i64, now: i64, packet: &[i16]) {
        let frames = packet.len() as i64 / 2;
        let end = self.from + self.samples.len() as i64 / 2;
        // Some drivers have no clock worth the name: then it was heard just now.
        let at = if (at - now).abs() > FRAMES { now - frames } else { at };
        let at = if (at - end).abs() < JITTER { end } else { at };
        self.samples.extend(std::iter::repeat_n(0, (at - end).max(0) as usize * 2));
        self.samples.extend(&packet[(end - at).clamp(0, frames) as usize * 2..]);
    }
    /// Moves what there is up to `until` into `mix`, on top of what is in it.
    fn mix(&mut self, until: i64, mix: &mut [i16]) {
        let have = self.samples.len().min(mix.len());
        for (sample, heard) in mix.iter_mut().zip(self.samples.drain(..have)) {
            *sample = sample.saturating_add(heard);
        }
        self.from = until;
    }
}

/// Windows' own clock, in the 100 nanoseconds its packets are stamped with.
fn clock() -> i64 {
    let (mut now, mut second) = (0, 0);
    // SAFETY: both only write the two numbers.
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut second);
    }
    (i128::from(now) * 10_000_000 / i128::from(second.max(1))) as i64
}

/// Which frame of a recording from `start` on belongs to `at`.
fn frame(at: i64, start: i64) -> i64 {
    (at - start) * FRAMES / 10_000_000
}

/// The device Windows plays through, or listens to, at the moment.
fn default_device(pc: bool) -> Result<(IMMDevice, String)> {
    // SAFETY: plain COM calls on the recording's own thread. The id is copied, then freed.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(if pc { eRender } else { eCapture }, eConsole)?;
        let id = device.GetId()?;
        let name = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        Ok((device, name?))
    }
}

/// One open device. Asks the shared-mode engine for the same PCM format from both kinds.
struct Input {
    device: String,
    channels: usize,
    client: IAudioClient,
    reader: IAudioCaptureClient,
}
impl Input {
    /// `rate` frames a second, of `channels` samples each.
    fn open(pc: bool, rate: u32, channels: u16) -> Result<Self> {
        let (device, id) = default_device(pc)?;
        // SAFETY: both interfaces remain on this COM worker. A sample has two bytes.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(channels) * 2,
                nBlockAlign: channels * 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                | if pc { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
            let reader = client.GetService()?;
            client.Start()?;
            Ok(Self {
                device: id,
                channels: channels.into(),
                client,
                reader,
            })
        }
    }
    /// Takes every packet there is, with when it began. Silent ones are left out. Returns the
    /// loudest sample.
    fn drain(&mut self, mut take: impl FnMut(i64, &[i16])) -> Result<u16> {
        let mut peak = 0;
        // SAFETY: the engine owns this packet until ReleaseBuffer. Silent packets can be null.
        unsafe {
            while self.reader.GetNextPacketSize()? > 0 {
                let (mut ptr, mut count, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                self.reader.GetBuffer(&mut ptr, &mut count, &mut flags, None, Some(&mut at))?;
                let silent = ptr.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                if !silent {
                    let packet = std::slice::from_raw_parts(ptr.cast::<i16>(), count as usize * self.channels);
                    peak = packet.iter().fold(peak, |most, s| most.max(s.unsigned_abs()));
                    take(at as i64, packet);
                }
                self.reader.ReleaseBuffer(count)?;
            }
        }
        Ok(peak)
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: balances the successful Start on this thread.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Why the microphone can't be heard.
fn deaf(error: &anyhow::Error) -> &'static str {
    let blocked = error.downcast_ref::<windows::core::Error>().is_some_and(|e| e.code() == E_ACCESSDENIED);
    if blocked { "Microphone is blocked" } else { "No microphone" }
}

/// The microphone alone, for speech: one channel, and no silence between what it hands over.
pub struct Microphone(Input);
impl Microphone {
    /// On a thread with COM, which keeps it.
    pub fn open(rate: u32) -> Result<Self, &'static str> {
        Input::open(false, rate, 1).map(Self).map_err(|error| {
            log::warn!("the microphone: {error:#}");
            deaf(&error)
        })
    }
    /// Adds what was heard since the last time, and says how loud it was (0 to 100).
    pub fn read(&mut self, to: &mut Vec<f32>) -> Result<u8, &'static str> {
        let peak = self.0.drain(|_, packet| to.extend(packet.iter().map(|s| f32::from(*s) / 32768.)));
        peak.map(loudness).map_err(|error| {
            log::warn!("the microphone went away: {error:#}");
            "The microphone went away"
        })
    }
}

/// A sample's loudness for a meter: from -48 dB, a quiet room, to as loud as it gets.
fn loudness(peak: u16) -> u8 {
    let db = 20. * (f32::from(peak.max(1)) / 32768.).log10();
    ((db / 48. + 1.).clamp(0., 1.) * 100.) as u8
}

/// One source of the recording, with the device it comes from while it is on.
struct Lane<'a> {
    heard: &'a Heard,
    pc: bool,
    input: Option<Input>,
    /// When to look for a device again, or whether Windows has changed to another.
    look: Instant,
    track: Track,
}
impl Lane<'_> {
    fn listen(&mut self, start: i64) {
        let now = Instant::now();
        if !self.heard.on() {
            // Closing it turns off Windows' sign that a microphone is in use, too.
            if self.input.take().is_some() || self.heard.trouble().is_some() {
                self.heard.set(0, None);
            }
            self.look = now;
            return;
        }
        if now >= self.look {
            let moved = |input: &Input| default_device(self.pc).is_ok_and(|(_, id)| id != input.device);
            if self.input.as_ref().is_none_or(moved) {
                self.input = match Input::open(self.pc, RATE, 2) {
                    Ok(input) => Some(input),
                    Err(error) => {
                        if self.heard.trouble().is_none() {
                            log::warn!("recording {}: {error:#}", if self.pc { "PC sound" } else { "the microphone" });
                        }
                        self.heard.set(0, Some(if self.pc { "No PC sound" } else { deaf(&error) }));
                        None
                    }
                };
            }
            self.look = now + Duration::from_secs(1);
        }
        let Some(input) = &mut self.input else { return };
        match input.drain(|at, packet| self.track.put(frame(at, start), frame(clock(), start), packet)) {
            // Falls slowly, so a word can be seen between two looks.
            Ok(peak) => self.heard.set(loudness(peak).max(self.heard.level().saturating_sub(6)), None),
            // Unplugged. Windows has settled on another device in a moment.
            Err(error) => {
                log::info!("recording lost a sound device: {error:#}");
                self.input = None;
                self.look = now + Duration::from_millis(250);
            }
        }
    }
}

/// Both sources of one recording, mixed into its sound.
pub struct Ears<'a> {
    lanes: [Lane<'a>; 2],
    start: i64,
    written: i64,
}
impl<'a> Ears<'a> {
    /// Opens what is on. The recording itself starts with [`Ears::begin`].
    pub fn open(pc: &'a Heard, mic: &'a Heard) -> Self {
        let lane = |heard, pc| Lane {
            heard,
            pc,
            input: None,
            look: Instant::now(),
            track: Track::default(),
        };
        let mut ears = Self {
            lanes: [lane(pc, true), lane(mic, false)],
            start: clock(),
            written: 0,
        };
        ears.listen();
        ears
    }
    pub fn begin(&mut self) {
        self.start = clock();
        for lane in &mut self.lanes {
            lane.track = Track::default();
        }
    }
    pub fn listen(&mut self) {
        for lane in &mut self.lanes {
            lane.listen(self.start);
        }
    }
    /// The picture stops at `at`: writes what was heard up to there.
    pub fn pause(&mut self, movie: &Movie, at: i64) -> Result<()> {
        self.write(movie, at, true)
    }
    /// Listens on without keeping it, so the meters still move and it goes on at once.
    pub fn ignore(&mut self) {
        self.listen();
        self.forget();
    }
    /// The picture goes on after being `away`.
    pub fn resume(&mut self, away: Duration) {
        self.start += (away.as_nanos() / 100) as i64;
        self.forget();
    }
    fn forget(&mut self) {
        for lane in &mut self.lanes {
            lane.track = Track { from: self.written, samples: VecDeque::new() };
        }
    }
    /// Writes the sound of a picture that has come to `at`, in 100 nanoseconds. What can still
    /// arrive for the last moment waits for the next call, unless this is the `last`.
    pub fn write(&mut self, movie: &Movie, at: i64, last: bool) -> Result<()> {
        let until = at * FRAMES / 10_000_000 - if last { 0 } else { BEHIND };
        while self.written < until {
            let next = until.min(self.written + FRAMES / 10);
            let mut mix = vec![0; (next - self.written) as usize * 2];
            for lane in &mut self.lanes {
                lane.track.mix(next, &mut mix);
            }
            movie.audio(&mix, self.written)?;
            self.written = next;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(track: &mut Track, until: i64) -> Vec<i16> {
        let mut mix = vec![0; (until - track.from) as usize * 2];
        track.mix(until, &mut mix);
        mix.chunks(2).map(|frame| frame[0]).collect()
    }

    #[test]
    fn a_packet_goes_where_it_was_heard() {
        let (packet, second) = ([7; 960], FRAMES);
        let mut track = Track::default();
        // Quiet for a second, then two packets with a trembling clock: no hole between them.
        track.put(second, second + 500, &packet);
        track.put(second + 490, second + 1000, &packet);
        let heard = taken(&mut track, second + 1200);
        assert!(heard[..second as usize].iter().all(|s| *s == 0));
        assert!(heard[second as usize..second as usize + 960].iter().all(|s| *s == 7));
        assert!(heard[second as usize + 960..].iter().all(|s| *s == 0));
        // What belongs to a part that is written already is left out, the rest is kept.
        track.put(second + 1200 - JITTER - 100, second + 1300, &[9; 8000]);
        assert_eq!(track.samples.len() as i64, 8000 - (JITTER + 100) * 2);
        // A driver without a clock is heard at once.
        let mut track = Track::default();
        track.put(-50 * second, 4000, &packet);
        assert_eq!(taken(&mut track, 4000).iter().filter(|s| **s == 7).count(), 480);
    }

    #[test]
    fn sound_goes_on_where_a_pause_began() {
        let (off, second) = (Heard::new(false), 10_000_000);
        let mut ears = Ears::open(&off, &off);
        // Two seconds are written, and one was paused.
        (ears.start, ears.written) = (0, 2 * FRAMES);
        ears.resume(Duration::from_secs(1));
        let put = |ears: &mut Ears, at| {
            let at = frame(at, ears.start);
            ears.lanes[0].track.put(at, at, &[7; 960]);
        };
        // Heard at the end of the pause, and half a second after it.
        put(&mut ears, 2 * second + second / 2);
        put(&mut ears, 3 * second + second / 2);
        let heard = taken(&mut ears.lanes[0].track, 3 * FRAMES);
        assert_eq!(heard.iter().position(|s| *s == 7), Some(FRAMES as usize / 2));
        assert_eq!(heard.iter().filter(|s| **s == 7).count(), 480);
    }

    #[test]
    fn the_meter_follows_what_people_hear() {
        assert_eq!((loudness(0), loudness(32768)), (0, 100));
        assert!((40..60).contains(&loudness(2000)));
    }

    /// Opens both devices for half a second. Nothing heard is kept.
    #[test]
    #[ignore = "live desktop: opens the PC's sound and the microphone for half a second"]
    fn both_devices_open_and_send_packets() -> Result<()> {
        let _media = crate::encode::Media::start()?;
        let (pc, mic) = (Heard::new(true), Heard::new(true));
        let mut ears = Ears::open(&pc, &mic);
        ears.begin();
        std::thread::sleep(Duration::from_millis(150));
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(33));
            ears.listen();
        }
        for (name, heard, lane) in [("PC", &pc, &ears.lanes[0]), ("microphone", &mic, &ears.lanes[1])] {
            println!("{name}: {:?}, {} frames, {}", heard.trouble(), lane.track.samples.len() / 2, lane.input.is_some());
            assert_eq!(heard.trouble(), None);
        }
        Ok(())
    }
}
