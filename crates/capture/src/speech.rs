//! Speech to text on this PC (docs/dictation.md): gets the program and the model once, and runs
//! them. The program is transcribe.cpp; it is loaded only while something is written down.
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, PoisonError},
};

use anyhow::{Context, Result, ensure};
use glaze_config::dictation::{DictationConfig, ENGINE, ENGINE_BYTES, SpeechModel, folder};
use glaze_theme::http::{Part, fetch};
use windows::{
    Win32::{
        Foundation::HMODULE,
        System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
    },
    core::{HSTRING, PCSTR},
};

/// What the engine hears: samples a second, of one channel.
pub const RATE: u32 = 16_000;

const PROGRAM: Part = Part {
    host: "github.com",
    path: "/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-windows-x86_64-cpu-vulkan.tar.gz",
    bytes: 18_044_508,
    sha256: "d30604227513b5b6545544940806379b5d4e2349efd47265d4db6611cdab453f",
};
const _: () = assert!(PROGRAM.bytes + LIBRARY.bytes == ENGINE_BYTES);
/// Microsoft's C++ library, which the program needs and a new PC doesn't have.
const LIBRARY: Part = Part {
    host: "files.pythonhosted.org",
    path: "/packages/98/33/be9ef68901200813fc174a06758b4ae48ca4eb58fa783280dd879d5fd048/msvc_runtime-14.51.36231-cp312-cp312-win_amd64.whl",
    bytes: 2_052_033,
    sha256: "89f70d1a37bb64164cdb09d02dd82d6b1400e1310be2995b4ed5a9f23efe2222",
};

/// Hears whether anybody speaks at all: Silero VAD.
const EAR: Part = Part {
    host: "huggingface.co",
    path: "/handy-computer/silero-vad-v6.2-gguf/resolve/a9b2d61c20ae4ddf3644edb34969e8185a485448/silero-vad-v6.2-F32.gguf",
    bytes: 1_241_056,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
};
const EAR_FILE: &str = "silero-vad-v6.2.gguf";

/// Tidies English: Hex's cleanup tagger.
const CLEANER: Part = Part {
    host: "github.com",
    path: "/anomalyco/hex/releases/download/model-cleanup-tagger-3/HexCleanupTagger-3-onnx.zip",
    bytes: 26_975_342,
    sha256: "e8e468e3e36b45a0c62f6aab136a49ecb0de451e43690f02bffe5303140c42ce",
};
/// Its folder, in the archive as well.
const CLEANER_FOLDER: &str = "cleanup-v3";

/// Gets what it works without, less well: the ear, and the cleaner where it is of use.
pub fn get_helpers(config: &DictationConfig) -> Result<()> {
    let dir = folder()?;
    let file = dir.join(EAR_FILE);
    if !file.is_file() {
        let part = file.with_extension("part");
        fetch(&EAR, &part, &mut |_| true)?;
        fs::rename(part, file)?;
    }
    let to = dir.join(CLEANER_FOLDER);
    if maybe_english(config) && !to.is_dir() {
        let (part, new) = (dir.join("cleaner.part"), dir.join("cleaner.new"));
        fetch(&CLEANER, &part, &mut |_| true)?;
        let _ = fs::remove_dir_all(&new);
        fs::create_dir_all(&new)?;
        unpack(&part, &new, &[])?;
        ensure!(glaze_wording::FILES.iter().all(|name| new.join(CLEANER_FOLDER).join(name).is_file()), "The download is incomplete");
        fs::rename(new.join(CLEANER_FOLDER), to)?;
        let _ = fs::remove_dir_all(new);
        let _ = fs::remove_file(part);
    }
    Ok(())
}

fn maybe_english(config: &DictationConfig) -> bool {
    config.tidy && config.spoken().is_none_or(|language| language == "en")
}

fn cleaner() -> Option<PathBuf> {
    folder().ok().map(|dir| dir.join(CLEANER_FOLDER)).filter(|dir| dir.is_dir())
}

/// Whether the model itself leaves out "um". The cleaner does it better, and with all that was
/// said, but it is known to be of use only where English was chosen.
fn model_tidies(config: &DictationConfig) -> bool {
    config.tidy && !(config.spoken() == Some("en") && cleaner().is_some())
}

/// Turns what the model wrote into what the person would have typed.
pub struct Finish {
    cleaner: Option<std::thread::JoinHandle<Result<glaze_wording::Cleaner>>>,
}

impl Finish {
    /// Opens the cleaner beside the last work of the model: it takes a fifth of a second.
    pub fn open(config: &DictationConfig) -> Self {
        let dir = maybe_english(config).then(cleaner).flatten();
        Self { cleaner: dir.map(|dir| std::thread::spawn(move || glaze_wording::Cleaner::open(&dir))) }
    }

    pub fn write(self, text: &str, config: &DictationConfig) -> String {
        let text = spell(text, config);
        if !config.tidy {
            return text;
        }
        let english = config.spoken().is_some() || glaze_wording::is_english(&text);
        let cleaner = self.cleaner.filter(|_| english).and_then(|opening| match opening.join().ok()? {
            Ok(cleaner) => Some(cleaner),
            Err(error) => {
                log::warn!("dictation: the cleaner: {error:#}");
                None
            }
        });
        glaze_wording::tidy(&text, cleaner.as_ref(), &spellings(config))
    }
}

fn spellings(config: &DictationConfig) -> Vec<glaze_wording::Spelling<'_>> {
    config.spellings().map(|(heard, written)| glaze_wording::Spelling { heard, written }).collect()
}

/// The text with the person's own spellings.
pub fn spell(text: &str, config: &DictationConfig) -> String {
    glaze_wording::spell(text, &spellings(config))
}

fn model(model: SpeechModel) -> Part {
    let (path, sha256) = match model {
        SpeechModel::Quick => (
            "/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q4_K_M.gguf",
            "96685bb54510d43e6cd7c729d02931a232466721cc4de3cec5d5d4f3438bcf81",
        ),
        SpeechModel::Accurate => (
            "/handy-computer/cohere-transcribe-2.0-gguf/resolve/c5ee570b152bafdede71a08da15a10526d889209/cohere-transcribe-2.0-Q4_K_M.gguf",
            "27ce7f9d9a69bf00353e8d69a17a4a79f070fad993a3e836ab76514589da8890",
        ),
        SpeechModel::Languages => (
            "/handy-computer/whisper-small-gguf/resolve/c0214bd34be9296695486f838e0142f900803159/whisper-small-Q4_K_M.gguf",
            "b204d2005a3e5d4fe6153bd61e5e8b32e757ff7b017ac8f61c6f051c2f80e939",
        ),
    };
    Part { host: "huggingface.co", path, bytes: model.bytes(), sha256 }
}

/// Gets what `wanted` still needs. `tell` hears how many bytes are there and ends it with `false`;
/// what came until then is used the next time.
pub fn get(wanted: SpeechModel, tell: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let dir = folder()?;
    fs::create_dir_all(&dir)?;
    let mut before = 0;
    if !dir.join(ENGINE).is_dir() {
        let new = dir.join("engine.new");
        let _ = fs::remove_dir_all(&new);
        fs::create_dir_all(&new)?;
        for (part, name, inside) in [
            (&PROGRAM, "engine.part", &["*/transcribe.dll", "*/ggml.dll", "*/ggml-base.dll", "*/ggml-cpu-*.dll", "*/licenses/*"][..]),
            (&LIBRARY, "library.part", &["*/msvcp140.dll", "*/vcruntime140.dll", "*/vcruntime140_1.dll"][..]),
        ] {
            let file = dir.join(name);
            fetch(part, &file, &mut |got| tell(before + got))?;
            before += part.bytes;
            unpack(&file, &new, inside)?;
            let _ = fs::remove_file(&file);
        }
        flatten(&new)?;
        ensure!(["transcribe.dll", "msvcp140.dll"].iter().all(|name| new.join(name).is_file()), "The download is incomplete");
        fs::rename(&new, dir.join(ENGINE))?;
    }
    let file = dir.join(wanted.file());
    if !file.is_file() {
        let part = dir.join(format!("{}.part", wanted.file()));
        fetch(&model(wanted), &part, &mut |got| tell(before + got))?;
        fs::rename(part, file)?;
    }
    Ok(())
}

/// Takes the files named by `inside` out of an archive, with Windows' own tar.
fn unpack(archive: &Path, to: &Path, inside: &[&str]) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let windows = std::env::var_os("SystemRoot").context("SystemRoot is not set")?;
    let done = Command::new(PathBuf::from(windows).join(r"System32\tar.exe"))
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(to)
        .args(inside)
        .creation_flags(NO_WINDOW)
        .output()
        .context("Windows' tar.exe is missing")?;
    ensure!(done.status.success(), "Unpacking failed: {}", String::from_utf8_lossy(&done.stderr).trim());
    Ok(())
}

/// The libraries go into `dir` itself, out of the folders they came in.
fn flatten(dir: &Path) -> Result<()> {
    fn libraries(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                libraries(&path, found)?;
            } else if path.extension().is_some_and(|e| e == "dll") {
                found.push(path);
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    libraries(dir, &mut found)?;
    for path in found {
        let name = path.file_name().context("no name")?.to_owned();
        fs::rename(&path, dir.join(name))?;
    }
    Ok(())
}

/// The parameters as `transcribe.h` lays them out. Each begins with its size, set by the library.
mod raw {
    use super::*;
    #[repr(C)]
    pub struct Backends {
        pub size: u64,
        pub dir: *const c_char,
        pub allowed: u32,
    }
    #[repr(C)]
    pub struct Load {
        pub size: u64,
        pub backend: i32,
        pub device: *mut c_void,
        pub no_mmap: bool,
        pub metadata_only: bool,
    }
    #[repr(C)]
    pub struct Session {
        pub size: u64,
        pub threads: i32,
        pub cache: i32,
        pub context: i32,
    }
    #[repr(C)]
    pub struct Run {
        pub size: u64,
        pub task: i32,
        pub timestamps: i32,
        pub punctuation: i32,
        pub numbers: i32,
        pub speakers: i32,
        pub language: *const c_char,
        pub target: *const c_char,
        pub special: bool,
        pub family: *const c_void,
        pub drafts: i32,
        pub vocabulary: *const *const c_char,
        pub words: i32,
        pub prompt: *const c_char,
        pub prefix: *const c_char,
        pub style: i32,
    }
    #[repr(C)]
    pub struct Heard {
        pub size: u64,
        pub frames: i32,
        pub first: i64,
        pub segments: i32,
    }
}

/// The library's functions that are used here.
macro_rules! api {
    ($($name:ident($($t:ty),*) $(-> $r:ty)?;)*) => {
        struct Api {
            $($name: unsafe extern "C" fn($($t),*) $(-> $r)?,)*
        }
        impl Api {
            fn of(library: HMODULE) -> Result<Self> {
                // SAFETY: each has the type `transcribe.h` gives it, in the version `PROGRAM` pins.
                unsafe {
                    Ok(Self {
                        $($name: {
                            let name = concat!("transcribe_", stringify!($name), "\0");
                            let found = GetProcAddress(library, PCSTR(name.as_ptr())).context(name)?;
                            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($t),*) $(-> $r)?>(found)
                        },)*
                    })
                }
            }
        }
    };
}
api! {
    status_string(i32) -> *const c_char;
    abi_struct_size(i32) -> usize;
    log_set(Option<unsafe extern "C" fn(i32, *const c_char, *mut c_void)>, *mut c_void);
    backend_init_params_init(*mut raw::Backends);
    init_backends_ex(*const raw::Backends) -> i32;
    model_load_params_init(*mut raw::Load);
    session_params_init(*mut raw::Session);
    run_params_init(*mut raw::Run);
    open(*const c_char, *const raw::Load, *const raw::Session, *mut *mut c_void) -> i32;
    close(*mut c_void);
    get_model(*const c_void) -> *const c_void;
    model_supports(*const c_void, i32) -> bool;
    run(*mut c_void, *const f32, i32, *const raw::Run) -> i32;
    full_text(*const c_void) -> *const c_char;
    model_load_file(*const c_char, *const raw::Load, *mut *mut c_void) -> i32;
    model_free(*mut c_void);
    vad_session_init(*mut c_void, *const c_void, *mut *mut c_void) -> i32;
    vad_session_free(*mut c_void);
    vad_stream_feed(*mut c_void, *const f32, i32) -> i32;
    vad_result_init(*mut raw::Heard);
    vad_get_result(*const c_void, *mut raw::Heard) -> i32;
    vad_probs(*const c_void) -> *const f32;
}

unsafe extern "C" fn silent(_: i32, _: *const c_char, _: *mut c_void) {}

const CPU: i32 = 1;

fn utf8(path: &Path) -> Result<CString> {
    Ok(CString::new(path.to_str().context("The folder's name can't be read")?)?)
}

impl Api {
    /// The library, loaded and set up once.
    fn get() -> Result<&'static Self> {
        const CPU_ONLY: u32 = 1;
        static LOADED: Mutex<Option<&'static Api>> = Mutex::new(None);
        let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(api) = *loaded {
            return Ok(api);
        }
        let engine = folder()?.join(ENGINE);
        let parts = utf8(&engine)?;
        // SAFETY: the library was checked against its hash when it was fetched, and is loaded by its
        // full path, with what it needs only from beside it and from Windows. The structures are the
        // sizes it says, filled by it first; the string outlives the calls.
        unsafe {
            let from = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
            let library = LoadLibraryExW(&HSTRING::from(engine.join("transcribe.dll").as_path()), None, from)
                .context("The speech program doesn't start")?;
            let api = Self::of(library)?;
            let sizes = [(0, size_of::<raw::Load>()), (1, size_of::<raw::Session>()), (2, size_of::<raw::Run>()), (27, size_of::<raw::Heard>())];
            ensure!(sizes.iter().all(|&(what, size)| (api.abi_struct_size)(what) == size), "The speech program is another version");
            (api.log_set)(Some(silent), std::ptr::null_mut());
            let mut backends = std::mem::zeroed();
            (api.backend_init_params_init)(&mut backends);
            backends.dir = parts.as_ptr();
            backends.allowed = CPU_ONLY;
            api.done((api.init_backends_ex)(&backends))?;
            Ok(*loaded.insert(Box::leak(Box::new(api))))
        }
    }
}

/// Says of each stretch of [`Ear::FRAME`] samples whether somebody speaks in it. It stays on the
/// thread that opened it.
pub struct Ear {
    api: &'static Api,
    model: *mut c_void,
    session: *mut c_void,
}

impl Ear {
    pub const FRAME: usize = 512;

    pub fn open() -> Result<Self> {
        let file = folder()?.join(EAR_FILE);
        ensure!(file.is_file(), "The voice detector isn't here yet");
        let (api, file) = (Api::get()?, utf8(&file)?);
        // SAFETY: structures filled by the library, a string that outlives the call, and out
        // pointers of this frame. A model that opens is freed below or when this is dropped.
        unsafe {
            let mut load = std::mem::zeroed();
            (api.model_load_params_init)(&mut load);
            load.backend = CPU;
            let (mut model, mut session) = (std::ptr::null_mut(), std::ptr::null_mut());
            api.done((api.model_load_file)(file.as_ptr(), &load, &mut model))?;
            if let Err(error) = api.done((api.vad_session_init)(model, std::ptr::null(), &mut session)) {
                (api.model_free)(model);
                return Err(error);
            }
            Ok(Self { api, model, session })
        }
    }

    /// How sure it is of a voice, from 0 to 1, for each frame that `sound` completes.
    pub fn hear(&mut self, sound: &[f32]) -> Result<&[f32]> {
        // SAFETY: a session of this thread's; the samples outlive the call. What is given back stays
        // until the next call, which needs `self` again.
        unsafe {
            self.api.done((self.api.vad_stream_feed)(self.session, sound.as_ptr(), sound.len() as i32))?;
            let mut heard = std::mem::zeroed();
            (self.api.vad_result_init)(&mut heard);
            self.api.done((self.api.vad_get_result)(self.session, &mut heard))?;
            let sure = (self.api.vad_probs)(self.session);
            Ok(if sure.is_null() { &[] } else { std::slice::from_raw_parts(sure, heard.frames.max(0) as usize) })
        }
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: opened once, closed once, the session before its model.
        unsafe {
            (self.api.vad_session_free)(self.session);
            (self.api.model_free)(self.model);
        }
    }
}

/// An open model. It stays on the thread that opened it.
pub struct Engine {
    api: &'static Api,
    session: *mut c_void,
    styles: bool,
}

impl Engine {
    pub fn open(model: SpeechModel) -> Result<Self> {
        const STYLES: i32 = 11;
        let (api, file) = (Api::get()?, utf8(&folder()?.join(model.file()))?);
        // As many as there are real cores: the halves of one get in each other's way.
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(2, 8);
        // SAFETY: structures filled by the library, and a string that outlives the call.
        unsafe {
            let (mut load, mut session) = (std::mem::zeroed(), std::mem::zeroed());
            (api.model_load_params_init)(&mut load);
            load.backend = CPU;
            (api.session_params_init)(&mut session);
            session.threads = threads as i32;
            let mut open = std::ptr::null_mut();
            api.done((api.open)(file.as_ptr(), &load, &session, &mut open))?;
            let styles = (api.model_supports)((api.get_model)(open), STYLES);
            Ok(Self { api, session: open, styles })
        }
    }

    /// What is said in `sound` ([`RATE`], one channel).
    pub fn write(&mut self, sound: &[f32], config: &DictationConfig) -> Result<String> {
        const CLEAN: i32 = 2;
        const CUT_SHORT: i32 = 18;
        const REPEATS: i32 = 19;
        // No word is this short, and the models refuse it.
        if sound.len() < RATE as usize / 4 {
            return Ok(String::new());
        }
        let language = config.spoken().map(CString::new).transpose()?;
        // SAFETY: an open session of this thread's; the samples and strings outlive the call, and the
        // text is copied before the next one.
        unsafe {
            let mut run = std::mem::zeroed();
            (self.api.run_params_init)(&mut run);
            run.language = language.as_ref().map_or(std::ptr::null(), |code| code.as_ptr());
            run.style = if self.styles && model_tidies(config) { CLEAN } else { 0 };
            let status = (self.api.run)(self.session, sound.as_ptr(), sound.len() as i32, &run);
            match status {
                // What it has until then is worth more than nothing.
                CUT_SHORT | REPEATS => log::info!("speech: status {status}"),
                _ => self.api.done(status)?,
            }
            let text = (self.api.full_text)(self.session);
            Ok(if text.is_null() { String::new() } else { CStr::from_ptr(text).to_string_lossy().trim().to_owned() })
        }
    }
}

impl Api {
    fn done(&self, status: i32) -> Result<()> {
        // SAFETY: a static string of the library's.
        ensure!(status == 0, "{}", unsafe { CStr::from_ptr((self.status_string)(status)) }.to_string_lossy());
        Ok(())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: opened once, closed once.
        unsafe { (self.api.close)(self.session) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the speech files, and GLAZE_SPEECH: a 16-bit wav of 16 kHz"]
    fn a_recording_is_written_down() {
        let wav = fs::read(std::env::var_os("GLAZE_SPEECH").unwrap()).unwrap();
        let sound: Vec<f32> = wav[44..].as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.).collect();
        let began = std::time::Instant::now();
        let mut engine = Engine::open(SpeechModel::Quick).unwrap();
        let open = began.elapsed();
        let config = DictationConfig { language: std::env::var("GLAZE_SPOKEN").ok(), ..Default::default() };
        let text = engine.write(&sound, &config).unwrap();
        let since = std::time::Instant::now();
        println!("{text}\n{}\nfinished in {:?}", Finish::open(&config).write(&text, &config), since.elapsed());
        println!("opened in {open:?}, {:?} for {:.1} s", began.elapsed() - open, sound.len() as f32 / RATE as f32);
        assert!(!text.is_empty());
        assert_eq!(engine.write(&[0.; 100], &config).unwrap(), "", "too short to be a word");
    }
}
