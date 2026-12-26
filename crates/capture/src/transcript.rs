//! Writes down what is said in a sound or video file, on this PC alone (docs/dictation.md).
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use glaze_config::DictationConfig;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
            Threading::{BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass},
        },
    },
    core::HSTRING,
};

use crate::{
    dictate::{QUIET, cut, loudest},
    speech::{Engine, RATE, spell},
};

/// What was said from one second of the file on.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Part {
    pub at: u32,
    pub text: String,
}

/// Writes down the sound of `path`. `tell` hears how many seconds are done of how many, and ends it
/// with `false`. Whoever works on this PC meanwhile comes first.
pub fn write_down(path: &Path, config: &DictationConfig, tell: &mut dyn FnMut(u32, u32) -> bool) -> Result<Vec<Part>> {
    // SAFETY: this process only does this. Media Foundation stays on this thread, and all that came
    // from it is gone before it is shut down.
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let done = MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(anyhow::Error::from).and_then(|()| {
            let done = parts(path, config, tell);
            let _ = MFShutdown();
            done
        });
        CoUninitialize();
        done
    }
}

fn parts(path: &Path, config: &DictationConfig, tell: &mut dyn FnMut(u32, u32) -> bool) -> Result<Vec<Part>> {
    let mut source = Source::open(path)?;
    let mut engine = Engine::open(config.model())?;
    let (mut sound, mut done, mut more) = (Vec::new(), 0, true);
    let mut parts = Vec::new();
    let second = |samples: usize| (samples / RATE as usize) as u32;
    while more || !sound.is_empty() {
        ensure!(tell(second(done), source.seconds), "Stopped");
        // A little more than a piece may be long, so that there is a pause to choose.
        while more && sound.len() < 32 * RATE as usize {
            more = source.read(&mut sound)?;
        }
        let end = cut(&sound).unwrap_or(sound.len());
        let piece: Vec<f32> = sound.drain(..end).collect();
        if loudest(&piece) > QUIET {
            // As it was said: only the person's own spellings.
            let text = spell(&engine.write(&piece, config)?, config);
            if !text.is_empty() {
                // Not the silence before it.
                let quiet = piece.chunks(RATE as usize / 50).take_while(|step| loudest(step) <= QUIET).count();
                parts.push(Part { at: second(done + quiet * RATE as usize / 50), text });
            }
        }
        done += end;
    }
    Ok(parts)
}

/// The sound of a file as the models want it: [`RATE`], one channel.
struct Source {
    reader: IMFSourceReader,
    seconds: u32,
}

const STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

impl Source {
    fn open(path: &Path) -> Result<Self> {
        // SAFETY: plain calls on the thread that started Media Foundation. The length is a number
        // the variant itself holds.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)
                .context("Windows can’t play this file")?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(STREAM, true).context("There is no sound in this file")?;
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            for (key, value) in [
                (&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE),
                (&MF_MT_AUDIO_NUM_CHANNELS, 1),
                (&MF_MT_AUDIO_BITS_PER_SAMPLE, 32),
                (&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4),
                (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4),
            ] {
                kind.SetUINT32(key, value)?;
            }
            reader.SetCurrentMediaType(STREAM, None, &kind).context("There is no sound in this file that Windows can read")?;
            let length = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION);
            let length = length.ok().and_then(|value| u64::try_from(&value).ok()).unwrap_or(0);
            Ok(Self { reader, seconds: (length / 10_000_000) as u32 })
        }
    }

    /// Adds the next samples to `sound`. `false` at the end of the file.
    fn read(&mut self, sound: &mut Vec<f32>) -> Result<bool> {
        // SAFETY: the reader fills its own buffer, read here only while it is locked and only as
        // long as it says.
        unsafe {
            let (mut flags, mut sample) = (0, None);
            self.reader.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut at, mut bytes) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut at, None, Some(&mut bytes))?;
                if !at.is_null() {
                    let bytes = std::slice::from_raw_parts(at, bytes as usize);
                    sound.extend(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
                }
                buffer.Unlock()?;
            }
            Ok(flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0)
        }
    }
}

/// `1:02:03`, or `4:05`.
pub fn time(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Saves it as a text beside `path`, each part with its time. Never replaces a file.
pub fn save(path: &Path, parts: &[Part]) -> Result<PathBuf> {
    let folder = path.parent().context("no folder")?;
    let name = path.file_stem().context("no name")?.to_string_lossy();
    let to = glaze_app::files::free_name(folder, &name, "txt")?;
    let text: Vec<String> = parts.iter().map(|part| format!("[{}] {}\r\n", time(part.at), part.text)).collect();
    std::fs::write(&to, text.join("\r\n")).context("The text can’t be saved beside the file")?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_has_the_times_and_replaces_nothing() {
        let dir = std::env::temp_dir().join(format!("glaze-transcript-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let parts = [Part { at: 0, text: "Hello.".into() }, Part { at: 3725, text: "Good night.".into() }];
        let film = dir.join("a talk.mp4");
        let first = save(&film, &parts).unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "[0:00] Hello.\r\n\r\n[1:02:05] Good night.\r\n");
        assert_ne!(save(&film, &parts[..1]).unwrap(), first);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "needs the speech files, and GLAZE_SPEECH: a sound or video file"]
    fn a_file_is_written_down() {
        let file = PathBuf::from(std::env::var_os("GLAZE_SPEECH").unwrap());
        let began = std::time::Instant::now();
        let parts = write_down(&file, &DictationConfig::default(), &mut |done, of| {
            println!("{done} of {of}");
            true
        });
        for part in parts.unwrap() {
            println!("[{}] {}", time(part.at), part.text);
        }
        println!("{:?}", began.elapsed());
    }
}
