//! The models: which ones this PC needs, and getting them once.
use std::{
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use glaze_theme::http::{self, Part};

macro_rules! part {
    ($repo:literal, $at:literal, $file:literal, $bytes:literal, $hash:literal) => {
        Part {
            host: "huggingface.co",
            path: concat!("/PaddlePaddle/", $repo, "_onnx/resolve/", $at, "/", $file),
            bytes: $bytes,
            sha256: $hash,
        }
    };
}

const LINES: Part = part!("PP-OCRv6_small_det", "28fe5895c24fd108c19eb3e8479f4ab385fbfc62", "inference.onnx", 9_880_512,
    "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e");
const WORDS: [Part; 2] = [
    part!("PP-OCRv6_small_rec", "b8f84f0b80c529de40b4fbb3544b84fa7233a513", "inference.onnx", 21_159_378,
        "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634"),
    part!("PP-OCRv6_small_rec", "b8f84f0b80c529de40b4fbb3544b84fa7233a513", "inference.yml", 150_579,
        "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1"),
];

/// A script with a model of its own.
pub struct Script {
    pub name: &'static str,
    /// Windows' numbers of the languages written in it.
    languages: &'static [u16],
    parts: [Part; 2],
}

macro_rules! script {
    ($name:literal, [$($language:literal),*], $repo:literal, $at:literal, $model:literal $hash:literal, $letters:literal $letters_hash:literal) => {
        Script {
            name: $name,
            languages: &[$($language),*],
            parts: [
                part!($repo, $at, "inference.onnx", $model, $hash),
                part!($repo, $at, "inference.yml", $letters, $letters_hash),
            ],
        }
    };
}

static SCRIPTS: [Script; 9] = [
    // Arabic, Persian, Urdu, Uyghur, Kurdish, Pashto, Sindhi
    script!("arabic", [0x01, 0x29, 0x20, 0x80, 0x92, 0x63, 0x59], "arabic_PP-OCRv5_mobile_rec", "14aaedcd75825982689ecf5cd64ab33ee083215a",
        7_998_947 "799113ebf267fbe742deb99eb36e8d42c9ddc5291ceacf92add41b4d52a59110",
        6_165 "21368419e6c016c31db55d316d59e11c128e1913e6e6fe10287084710043d3a6"),
    // Russian, Ukrainian, Belarusian
    script!("slavic", [0x19, 0x22, 0x23], "eslav_PP-OCRv5_mobile_rec", "9a32171fc5718746875e1a261818884517975013",
        7_887_627 "b3018ef2b09a0250b6e0c8e871c927098363e5fd4df890cc68e8358eb0aaf1bd",
        4_538 "025039bac23eb4a308efcefa4d58eab3af440767815c6ba6938468bf6353ee5a"),
    // Bulgarian, Serbian, Macedonian, Kazakh, Kyrgyz, Tajik, Tatar, Mongolian
    script!("cyrillic", [0x02, 0x1a, 0x2f, 0x3f, 0x40, 0x28, 0x44, 0x50], "cyrillic_PP-OCRv5_mobile_rec", "2cef88145434beb8afa9dd82d77d799eb1ad7b29",
        8_048_799 "5371ee1ddaa7983cc62d0818d99e982b6804638c85e4f960d59a574094e172e5",
        6_991 "5c76cc91fa98410178a09f498db10050d0ec1634a660053d3005ab7be581f501"),
    script!("greek", [0x08], "el_PP-OCRv5_mobile_rec", "8152b89d2ee0e1d4c92decab75fe75e5e3d836b6",
        7_808_735 "2acf17fcaea2bc81b878e311e6263b8885f48bb03796f75f9f30ed3242bbaa6d",
        3_317 "17d85b2fe2d2f24cd4ab07bcbc33e0c126859b956ced36e281dc65e2d0c1f0bf"),
    script!("korean", [0x12], "korean_PP-OCRv5_mobile_rec", "5c6f574b8e2230adf4287b33e736d71b9fabd28e",
        13_418_787 "92f0b7785e64fc9090106a241cf4c1eb97472824558272751b88a2a4476d3a08",
        96_039 "f757fa1c40e99edcf27e9cce879b93eb2a51fa46f5ef39095689b8c37dd75998"),
    script!("thai", [0x1e], "th_PP-OCRv5_mobile_rec", "1d4adbbafb1034a2fd6618498575b81ea7b69f69",
        7_891_015 "27618be66018f8598ac0a526a593f9f1cebf794e7eded93428e8fb016e537f5f",
        4_667 "f6ba7fefc38ca1ff398ddafa75d67d16e0b3757c4e6c833adffee98a981766c9"),
    // Hindi, Marathi, Nepali, Sanskrit, Konkani
    script!("devanagari", [0x39, 0x4e, 0x61, 0x4f, 0x57], "devanagari_PP-OCRv5_mobile_rec", "251aec19e36739540d35e2cc943f6aa7503b98e5",
        7_912_311 "cb789212ce96c69d3e74728ae4309d179281d68cb3945d0616b67cafab41c986",
        5_027 "9bd172dd26440c8ce94d1cde5d5baea6aefdc7cf3c5c8492e0beedef656d4e54"),
    script!("tamil", [0x49], "ta_PP-OCRv5_mobile_rec", "0db89798af0d5218fad9ea7ace0557526e9077f1",
        7_885_691 "c6d2b682d2a0ea4cb1fccdba295976f93fd439964d16cdc666cadef531accbee",
        4_579 "88a28f5a1bb30cabe38a0985cb5e6619fa4f0c7c78e57a08274674228c5219a6"),
    script!("telugu", [0x4a], "te_PP-OCRv5_mobile_rec", "f1197c83430241c58c64b0952b3a80366d04eeba",
        7_898_759 "8238bfc46d4cffe720ed6706e3842802467343497428693ff2bfb4e6b3caa36b",
        4_795 "acebbe53f1831bf28ddfed75aedf58225d7aa5d09100c1d5a9140a2a53b137ce"),
];

impl Script {
    /// Those of the languages this person types in.
    pub fn wanted() -> Vec<&'static Script> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};
        let mut layouts = [HKL::default(); 32];
        // SAFETY: a query into our own storage; it returns how many it filled.
        let n = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
        // The low word is a language, whose low ten bits leave out the country.
        let typed: Vec<u16> = layouts[..(n.max(0) as usize).min(32)].iter().map(|l| l.0 as usize as u16 & 0x3ff).collect();
        SCRIPTS.iter().filter(|script| script.languages.iter().any(|language| typed.contains(language))).collect()
    }
}

/// Where the models are kept.
pub fn folder() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join("glaze").join("reading"))
}

/// The files this PC needs, with their names there.
fn needed() -> Vec<(String, &'static Part)> {
    static FIRST: [(&str, Part); 3] = [("lines.onnx", LINES), ("words.onnx", WORDS[0]), ("words.yml", WORDS[1])];
    let scripts = Script::wanted().into_iter().flat_map(|script| {
        ["onnx", "yml"].into_iter().zip(&script.parts).map(|(kind, part)| (format!("{}.{kind}", script.name), part))
    });
    FIRST.iter().map(|(name, part)| ((*name).to_owned(), part)).chain(scripts).collect()
}

fn missing(dir: &Path) -> Vec<(String, &'static Part)> {
    needed().into_iter().filter(|(name, _)| !dir.join(name).is_file()).collect()
}

/// Whether [`crate::Reader`] can be opened.
pub fn ready() -> bool {
    folder().is_ok_and(|dir| missing(&dir).is_empty())
}

/// How many bytes there still are to get.
pub fn left() -> u64 {
    folder().map_or(0, |dir| missing(&dir).iter().map(|(_, part)| part.bytes).sum())
}

/// Gets what is missing. `tell` hears how many bytes came and ends it with `false`; what came
/// until then is used the next time. One program at a time: a second one is told so.
pub fn get(tell: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir)?;
    let mut one = std::fs::File::options();
    let _one = one.write(true).create(true).truncate(true).share_mode(0).open(dir.join("getting"));
    let _one = _one.context("Another program is getting the reader")?;
    let mut before = 0;
    for (name, part) in missing(&dir) {
        let file = dir.join(format!("{name}.part"));
        http::fetch(part, &file, &mut |got| tell(before + got))?;
        std::fs::rename(&file, dir.join(name))?;
        before += part.bytes;
    }
    ensure!(missing(&dir).is_empty(), "The download is incomplete");
    Ok(())
}
