//! Speech to text on this PC (docs/dictation.md): gets the program and the model once, and runs
//! them. The program is transcribe.cpp; it is loaded only while something is written down.
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use glaze_config::dictation::{ENGINE, ENGINE_BYTES, SpeechModel, folder};
use sha2::{Digest, Sha256};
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

/// One download. Its hash is of the file that was tried here.
struct Part {
    host: &'static str,
    path: &'static str,
    bytes: u64,
    sha256: &'static str,
}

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

/// Downloads `part` to `file`, going on where an earlier try ended, and checks it.
fn fetch(part: &Part, file: &Path, tell: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let (mut hash, mut got) = (Sha256::new(), 0);
    let mut out = File::options().read(true).write(true).create(true).truncate(false).open(file)?;
    let mut piece = vec![0; 1 << 20];
    if out.metadata()?.len() > part.bytes {
        out.set_len(0)?;
    }
    loop {
        let read = out.read(&mut piece)?;
        if read == 0 {
            break;
        }
        hash.update(&piece[..read]);
        got += read as u64;
    }
    if got < part.bytes {
        glaze_theme::http::get(part.host, part.path, got, &mut |piece| {
            got += piece.len() as u64;
            ensure!(got <= part.bytes, "The download is larger than expected");
            hash.update(piece);
            out.write_all(piece)?;
            ensure!(tell(got), "Stopped");
            Ok(())
        })?;
        out.flush()?;
    }
    drop(out);
    ensure!(got == part.bytes, "The download is incomplete");
    if format!("{:x}", hash.finalize()) != part.sha256 {
        let _ = fs::remove_file(file);
        bail!("The download is damaged");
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
}

/// An open model. It stays on the thread that opened it.
pub struct Engine {
    api: Api,
    session: *mut c_void,
    styles: bool,
}

unsafe extern "C" fn silent(_: i32, _: *const c_char, _: *mut c_void) {}

impl Engine {
    pub fn open(model: SpeechModel) -> Result<Self> {
        const CPU_ONLY: u32 = 1;
        const CPU: i32 = 1;
        const STYLES: i32 = 11;
        let dir = folder()?;
        let engine = dir.join(ENGINE);
        let utf8 = |path: &Path| -> Result<CString> { Ok(CString::new(path.to_str().context("The folder's name can't be read")?)?) };
        let (parts, file) = (utf8(&engine)?, utf8(&dir.join(model.file()))?);
        // As many as there are real cores: the halves of one get in each other's way.
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(2, 8);
        // SAFETY: the library was checked against its hash when it was fetched, and is loaded by its
        // full path, with what it needs only from beside it and from Windows. The structures are the
        // sizes it says, filled by it first; the strings outlive the calls.
        unsafe {
            let from = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
            let library = LoadLibraryExW(&HSTRING::from(engine.join("transcribe.dll").as_path()), None, from)
                .context("The speech program doesn't start")?;
            let api = Api::of(library)?;
            let sizes = [size_of::<raw::Load>(), size_of::<raw::Session>(), size_of::<raw::Run>()];
            ensure!((0..3).all(|i| (api.abi_struct_size)(i as i32) == sizes[i]), "The speech program is another version");
            (api.log_set)(Some(silent), std::ptr::null_mut());
            let mut backends = std::mem::zeroed();
            (api.backend_init_params_init)(&mut backends);
            backends.dir = parts.as_ptr();
            backends.allowed = CPU_ONLY;
            api.done((api.init_backends_ex)(&backends))?;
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
    pub fn write(&mut self, sound: &[f32], language: Option<&str>, tidy: bool) -> Result<String> {
        const CLEAN: i32 = 2;
        const CUT_SHORT: i32 = 18;
        const REPEATS: i32 = 19;
        // No word is this short, and the models refuse it.
        if sound.len() < RATE as usize / 4 {
            return Ok(String::new());
        }
        let language = language.map(CString::new).transpose()?;
        // SAFETY: an open session of this thread's; the samples and strings outlive the call, and the
        // text is copied before the next one.
        unsafe {
            let mut run = std::mem::zeroed();
            (self.api.run_params_init)(&mut run);
            run.language = language.as_ref().map_or(std::ptr::null(), |code| code.as_ptr());
            run.style = if tidy && self.styles { CLEAN } else { 0 };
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
        let text = engine.write(&sound, None, true).unwrap();
        println!("{text}\nopened in {open:?}, {:?} for {:.1} s", began.elapsed() - open, sound.len() as f32 / RATE as f32);
        assert!(!text.is_empty());
        assert_eq!(engine.write(&[0.; 100], None, true).unwrap(), "", "too short to be a word");
    }
}
