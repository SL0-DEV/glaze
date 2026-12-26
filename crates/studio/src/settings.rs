//! Every setting Studio shows from a file, in one table: its label and hint, the document and
//! JSON pointer it edits, its control, and where it lives. Pages draw their rows from it, and
//! the command palette searches it (plans/native/studio-redesign.md, 3.2: "every setting has
//! an id"). Settings that need their own drawing (tiles, lists) are here too, as `Custom`, so
//! search still finds them.

use crate::actions::{Bar, Page, Panel, Section};
use crate::docs::DocId;

/// How a setting is edited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Switch { default: bool },
    /// A few named values (a segmented control, or a select when long). Values are JSON.
    Choice {
        options: &'static [(&'static str, &'static str)],
        default: &'static str,
    },
    /// The same, always shown as a select.
    Select {
        options: &'static [(&'static str, &'static str)],
        default: &'static str,
    },
    /// A number: stored values times `factor` are what the readout shows, with `unit`.
    Slider {
        min: f64,
        max: f64,
        step: f64,
        unit: &'static str,
        factor: f64,
        default: f64,
    },
    Text { placeholder: &'static str },
    /// One of a bar's colors: the design's, the accent, the text's, or any other.
    Color,
    /// Drawn by its page (tiles, lists, colours).
    Custom,
}

/// Where a setting lives: the palette goes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Page(Page),
    Themes,
    /// Look, on its Windows tab or not.
    Look { windows: bool },
    /// Bars with a bar (or a panel) selected; `None` is the overview.
    Bars(Option<Bar>),
    BarsPanel(Panel),
    Settings(Section),
}

impl Place {
    /// The breadcrumb the palette shows ("Look › Windows").
    pub fn crumb(self) -> &'static str {
        match self {
            Place::Page(Page::Home) => "Home",
            Place::Page(Page::Wallpapers) => "Wallpapers",
            Place::Page(Page::Widgets) => "Widgets",
            Place::Page(Page::Integrations) => "Integrations",
            Place::Page(_) => "Studio",
            Place::Themes => "Themes",
            Place::Look { windows: false } => "Look",
            Place::Look { windows: true } => "Look › Windows",
            Place::Bars(None) => "Bars",
            Place::Bars(Some(Bar::Top)) => "Bars › Top bar",
            Place::Bars(Some(Bar::Dock)) => "Bars › Dock",
            Place::BarsPanel(Panel::Start) => "Bars › Start menu",
            Place::BarsPanel(Panel::Calendar) => "Bars › Calendar",
            Place::BarsPanel(Panel::Tray) => "Bars › Tray",
            Place::BarsPanel(Panel::Notifications) => "Bars › Notifications",
            Place::Settings(Section::General) => "Settings › General",
            Place::Settings(Section::Time) => "Settings › Time & calendar",
            Place::Settings(Section::Desktop) => "Settings › Right-click menu",
            Place::Settings(Section::Arrange) => "Settings › Moving windows",
            Place::Settings(Section::Extras) => "Settings › Extras",
            Place::Settings(Section::Replace) => "Settings › In place of Windows",
            Place::Settings(Section::Files) => "Settings › Files & search",
            Place::Settings(Section::Capture) => "Settings › Capture",
            Place::Settings(Section::Performance) => "Settings › Performance",
            Place::Settings(Section::Assistant) => "Settings › AI & agents",
            Place::Settings(Section::Privacy) => "Settings › Privacy",
            Place::Settings(Section::Backup) => "Settings › Backup",
            Place::Settings(Section::Troubleshoot) => "Settings › Troubleshoot",
            Place::Settings(Section::Keyboard) => "Settings › Shortcuts",
            Place::Settings(Section::About) => "Settings › About",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setting {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub doc: DocId,
    pub path: &'static str,
    pub kind: Kind,
    pub place: Place,
    /// Inside a More disclosure (named): search opens it.
    pub more: Option<&'static str>,
    /// Other words people search with.
    pub keywords: &'static str,
}

impl Setting {
    /// Finds a setting by id. Pages name their rows by id, so a typo is a bug: it panics in
    /// debug builds' tests (see the test below), and draws nothing in release.
    pub fn get(id: &str) -> Option<&'static Setting> {
        SETTINGS.iter().find(|s| s.id == id)
    }

    /// The setting that has to be changed before `id` has a row at all: found by name, that one
    /// is shown instead.
    pub fn waits_for(id: &str) -> Option<&'static str> {
        Some(match id {
            "hijri_method" | "hijri_offset" => "hijri",
            "dictation_language" | "dictation_model" | "dictation_tidy" | "dictation_pause" | "dictation_words" => "dictation_shortcut",
            "dock_align" | "dock_titles" | "dock_button" | "dock_clock_seconds" => "dock_style",
            "dock_magnify_scale" | "dock_magnify_range" | "dock_motion_magnify" => "dock_magnify",
            "top_align" => "top_width",
            _ => return None,
        })
    }
}

const fn sw(
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    doc: DocId,
    path: &'static str,
    default: bool,
    place: Place,
) -> Setting {
    Setting {
        id,
        label,
        hint,
        doc,
        path,
        kind: Kind::Switch { default },
        place,
        more: None,
        keywords: "",
    }
}

#[allow(clippy::too_many_arguments)]
const fn ch(
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    doc: DocId,
    path: &'static str,
    options: &'static [(&'static str, &'static str)],
    default: &'static str,
    place: Place,
) -> Setting {
    Setting {
        id,
        label,
        hint,
        doc,
        path,
        kind: Kind::Choice { options, default },
        place,
        more: None,
        keywords: "",
    }
}

#[allow(clippy::too_many_arguments)]
const fn sel(
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    doc: DocId,
    path: &'static str,
    options: &'static [(&'static str, &'static str)],
    default: &'static str,
    place: Place,
) -> Setting {
    Setting {
        id,
        label,
        hint,
        doc,
        path,
        kind: Kind::Select { options, default },
        place,
        more: None,
        keywords: "",
    }
}

#[allow(clippy::too_many_arguments)]
const fn sl(
    id: &'static str,
    label: &'static str,
    doc: DocId,
    path: &'static str,
    (min, max, step): (f64, f64, f64),
    unit: &'static str,
    factor: f64,
    default: f64,
    place: Place,
) -> Setting {
    Setting {
        id,
        label,
        hint: "",
        doc,
        path,
        kind: Kind::Slider {
            min,
            max,
            step,
            unit,
            factor,
            default,
        },
        place,
        more: None,
        keywords: "",
    }
}

/// A text value (a colour, a format); clearing it removes the key.
const fn txt(id: &'static str, label: &'static str, doc: DocId, path: &'static str, placeholder: &'static str, place: Place) -> Setting {
    Setting {
        kind: Kind::Text { placeholder },
        ..sw(id, label, "", doc, path, false, place)
    }
}

/// `txt`'s shape for one of a bar's colors.
const fn color(id: &'static str, label: &'static str, path: &'static str, place: Place) -> Setting {
    Setting { kind: Kind::Color, ..sw(id, label, "", DocId::Bars, path, false, place) }
}

/// What "Your words" shows while it is empty.
const WORDS_HINT: &str = "One on each line: Glaze. Or what is heard and what you write: cloud code = Claude Code";

const fn custom(id: &'static str, label: &'static str, hint: &'static str, place: Place) -> Setting {
    Setting {
        id,
        label,
        hint,
        doc: DocId::Config,
        path: "",
        kind: Kind::Custom,
        place,
        more: None,
        keywords: "",
    }
}

impl Setting {
    const fn more(mut self, group: &'static str) -> Self {
        self.more = Some(group);
        self
    }

    const fn words(mut self, keywords: &'static str) -> Self {
        self.keywords = keywords;
        self
    }

    const fn hint(mut self, hint: &'static str) -> Self {
        self.hint = hint;
        self
    }
}

use DocId::{Bars as B, Config as C, Studio as S, Widgets as W};

const LOOK: Place = Place::Look { windows: false };
const WIN: Place = Place::Look { windows: true };
const TOP: Place = Place::Bars(Some(Bar::Top));
const DOCK: Place = Place::Bars(Some(Bar::Dock));
const BARS: Place = Place::Bars(None);
const GENERAL: Place = Place::Settings(Section::General);
const PERF: Place = Place::Settings(Section::Performance);
const DESKTOP: Place = Place::Settings(Section::Desktop);
const EXTRAS: Place = Place::Settings(Section::Extras);
const ARRANGE: Place = Place::Settings(Section::Arrange);
const ASSISTANT: Place = Place::Settings(Section::Assistant);
const BACKUP: Place = Place::Settings(Section::Backup);
const FILES: Place = Place::Settings(Section::Files);
const REPLACE: Place = Place::Settings(Section::Replace);
const TIME: Place = Place::Settings(Section::Time);
const CAPTURE: Place = Place::Settings(Section::Capture);
const PRIVACY: Place = Place::Settings(Section::Privacy);
const WINDOWS_SWITCH: &[(&str, &str)] = &[
    ("null", "Leave Windows alone"), ("true", "On"), ("false", "Off"),
];

const EDGES: &[(&str, &str)] = &[(r#""top""#, "Top"), (r#""bottom""#, "Bottom")];
/// A bar's look while a window fills its display.
pub const FILLED: &[(&str, &str)] = &[
    ("null", "Stays the same"),
    (r#""blend""#, "Blends into the window"),
    (r#""solid""#, "Turns solid"),
    (r#""glass""#, "Turns to glass"),
    (r#""transparent""#, "Loses its background"),
];
/// A bar's own style over Look's: the same five the shell draws.
const ON_OFF_STYLE: &[(&str, &str)] = &[
    (r#""liquid""#, "Liquid"),
    (r#""oneui""#, "One UI"),
    (r#""fluent""#, "Fluent"),
    (r#""solid""#, "Solid"),
    (r#""mono""#, "Mono"),
];
const DISPLAYS: &[(&str, &str)] = &[(r#""all""#, "All"), (r#""primary""#, "Main display")];
const SCHEME: &[(&str, &str)] = &[
    (r#""light""#, "Light"),
    (r#""dark""#, "Dark"),
    (r#""auto""#, "Match Windows"),
];
const MOTION_STYLE: &[(&str, &str)] = &[
    (r#""slide""#, "Slide"),
    (r#""fade""#, "Fade"),
    (r#""pop""#, "Pop"),
    (r#""scale""#, "Scale"),
    (r#""morph""#, "Morph"),
    (r#""none""#, "None"),
];
const FAMILY: &[(&str, &str)] = &[
    (r#""mono""#, "Glaze"),
    (r#""fluent""#, "Windows 11"),
    (r#""macos""#, "macOS"),
    (r#""material""#, "ChromeOS"),
];
/// The line around a bar: its design's, none, or one of a few that suit most backgrounds.
const EDGE: &[(&str, &str)] = &[
    ("null", "From the design"),
    (r#"{"width":0}"#, "None"),
    (r##"{"width":1,"color":"#ffffff33"}"##, "Thin light line"),
    (r##"{"width":1,"color":"#00000033"}"##, "Thin dark line"),
    (r#"{"width":1.5,"color":"accent"}"#, "Accent line"),
    (r#"{"width":3,"color":"accent"}"#, "Thick accent line"),
];
/// What a dock shows after its apps.
const AFTER_APPS: &[(&str, &str)] = &[
    (r#"["desktop","trash"]"#, "Show Desktop and Recycle Bin"),
    (r#"["trash"]"#, "Recycle Bin"),
    (r#"["desktop"]"#, "Show Desktop"),
    ("[]", "Nothing"),
];
/// A bar's shadow at rest: its design's, none, or a soft one.
const SHADOW: &[(&str, &str)] = &[
    ("null", "From the design"),
    (r#"{"color":"transparent"}"#, "None"),
    (r##"{"color":"#00000059","y":4,"blur":16}"##, "Soft"),
];
const CURVES: &[(&str, &str)] = &[
    (r#""smooth""#, "Smooth"),
    (r#""snappy""#, "Snappy"),
    (r#""emphasized""#, "Emphasized"),
    (r#""spring""#, "Spring"),
    (r#""spring-soft""#, "Soft spring"),
    (r#""spring-bouncy""#, "Bouncy spring"),
    (r#""ease-out""#, "Ease out"),
    (r#""linear""#, "Linear"),
];

/// The table. Ids are stable: deep links and pages use them.
pub static SETTINGS: &[Setting] = &[
    // --- Settings › General -------------------------------------------------------------------
    custom("autostart", "Start with Windows", "Glaze starts when you sign in", GENERAL)
        .words("startup login boot"),
    sw(
        "wallpaper_enabled",
        "Glaze wallpaper",
        "Turn off to keep your Windows background or another wallpaper app",
        C,
        "/wallpaper_enabled",
        true,
        GENERAL,
    )
    .words("disable background engine widgets only"),
    sw(
        "static_snapshot",
        "Show the wallpaper while Windows starts",
        "Windows shows a still of it before Glaze runs",
        C,
        "/static_snapshot",
        true,
        GENERAL,
    )
    .words("startup snapshot still"),
    ch(
        "studio_appearance",
        "Studio appearance",
        "",
        S,
        "/appearance",
        &[
            (r#""match""#, "Match theme"),
            (r#""light""#, "Light"),
            (r#""dark""#, "Dark"),
        ],
        r#""match""#,
        GENERAL,
    )
    .words("theme dark light mode"),
    sw("booby_mode", "Booby mode", "Everything jiggles.", C, "/fun/booby_mode", false, EXTRAS)
        .words("just for fun jiggle bounce"),
    sw("booby_sound", "Booby mode sound", "Play a boing when things jiggle", C, "/fun/booby_sound", true, EXTRAS)
        .words("just for fun boing audio"),
    custom("windows_displays", "Windows display settings", "", GENERAL).words("displays resolution monitors scale"),
    custom("windows_sound", "Windows sound settings", "", GENERAL).words("volume speakers output"),
    custom("windows_settings", "Windows Settings", "", GENERAL),
    // Files & search
    sel("extensions", "File extensions", "", C, "/system/show_extensions", WINDOWS_SWITCH, "null", FILES)
        .words("explorer show hide known file types"),
    sel("hidden", "Hidden files", "", C, "/system/show_hidden", WINDOWS_SWITCH, "null", FILES)
        .words("explorer show hidden folders"),
    sel("separate_process", "Separate Explorer process", "", C, "/system/separate_process", WINDOWS_SWITCH, "null", FILES)
        .words("launch folder windows separately"),
    // Experimental features (`config.json` › `experimental`): new or unproven, each its own switch.
    sw(
        "experimental_file_index",
        "File index",
        "Instant file search and folder sizes in the launcher",
        C,
        "/experimental/file_index",
        false,
        FILES,
    )
    .words("experimental search files index filenames folder size"),
    sw(
        "experimental_files_default",
        "Open folders in Glaze Files",
        "Folders and Win+E open in Files instead of Explorer",
        C,
        "/experimental/files_default",
        false,
        FILES,
    )
    .words("experimental explorer files win+e default"),
    sw(
        "experimental_app_styler",
        "Restyle inside Explorer and Settings",
        "Can crash some Settings pages and grow Explorer's memory",
        C,
        "/experimental/app_styler",
        false,
        EXTRAS,
    )
    .words("experimental explorer settings styler restyle theme"),
    sw(
        "without_explorer",
        "Sign in without Explorer",
        "Saves about 500 MB of memory. From the next sign-in; hold Shift while signing in for Explorer",
        C,
        "/experimental/without_explorer",
        false,
        REPLACE,
    )
    .words("experimental explorer shell replace taskbar memory ram lighter winlogon"),
    // The picker uses studio.json because older versions reject new keys in config.json.
    custom("replace_all", "Use Glaze for everything", "One switch for everything below", REPLACE)
        .words("replace windows apps default everything"),
    sw("replace_file_dialogs", "Open and save windows", "Choose files and folders in Files", S, "/replace/file_dialogs", false, REPLACE)
        .words("replace windows file picker open save folder upload"),
    sw("replace_settings", "Settings", "Win+I", C, "/replace/settings", false, REPLACE)
        .words("replace windows settings control panel shortcut"),
    sw("replace_tasks", "Task Manager", "Ctrl+Shift+Esc", C, "/replace/tasks", false, REPLACE)
        .words("replace windows task manager processes shortcut"),
    sw("replace_search", "Search, Run, clipboard history and emoji", "Win+S, Win+Q, Win+R, Win+V and Win+.", C, "/replace/search", false, REPLACE)
        .words("replace windows launcher run box clipboard emoji shortcut"),
    sw("replace_switcher", "Window switcher", "Alt+Tab, with a live picture of each window", C, "/replace/switcher", false, REPLACE)
        .words("replace windows alt tab task switch windows shortcut"),
    sw("replace_volume", "Volume and language keys", "Small panels over the dock, for Win+Space too, instead of Windows' own", C, "/replace/volume", false, REPLACE)
        .words("replace windows volume keys sound osd popup overlay mute win space keyboard layout input switch"),
    sw("replace_calculator", "Calculator", "The keyboard's calculator key", C, "/replace/calculator", false, REPLACE)
        .words("replace windows calculator key"),
    sw("replace_clock", "Clock", "Offers Clock for Windows clock links", C, "/replace/clock", false, REPLACE)
        .words("replace windows clock alarms timers stopwatch"),
    sw("replace_notes", "Text and documents", "Offers Notes for them", C, "/replace/notes", false, REPLACE)
        .words("replace windows notepad notes txt markdown pdf word book default app"),
    sw("replace_photos", "Pictures", "Offers Photos for them", C, "/replace/photos", false, REPLACE)
        .words("replace windows photos image viewer default app"),
    sw("replace_media", "Music and video", "Offers Media for them", C, "/replace/media", false, REPLACE)
        .words("replace windows media player movies default app"),
    // Moving windows
    custom("tiling", "Windows that arrange themselves", "Every window finds its place, and none covers another", ARRANGE)
        .words("tiling tile automatic arrange layout columns row stack scroll workspaces overview niri hyprland i3 komorebi"),
    sw("arrange_drag", "Win and the mouse", "Hold the Windows key and drag a window from anywhere in it. The right button resizes it", C, "/arrange/drag", false, ARRANGE)
        .words("move resize window drag alt super linux modifier anywhere"),
    sw("arrange_keys", "Win and the arrows", "A frame shows where the window goes. The same arrow again shows other sizes, letting go puts it there", C, "/arrange/keys", false, ARRANGE)
        .words("move window half third corner tile snap keyboard shortcut rectangle"),
    sl("arrange_gap", "Room between windows", C, "/arrange/gap", (0.0, 32.0, 1.0), "px", 1.0, 0.0, ARRANGE)
        .words("gap margin padding space tile snap window"),
    custom("arrange_zones", "Zones", "Hold Shift while you drag a window, and it drops into one", ARRANGE)
        .words("zones fancyzones grid columns ultrawide layout tile snap window"),
    // Time & calendar
    sel("hours", "Time format", "", C, "/time/hours",
        &[(r#""auto""#, "Like the bar's clock"), (r#""12""#, "12 hour"), (r#""24""#, "24 hour")], r#""auto""#, TIME)
        .words("12 hour 24 hour am pm clock"),
    sel("hijri", "Hijri calendar", "", C, "/time/hijri",
        &[(r#""off""#, "Off"), (r#""beside""#, "Beside Gregorian"), (r#""primary""#, "Primary")], r#""off""#, TIME)
        .words("islamic calendar muslim gregorian date"),
    ch("hijri_method", "Hijri method", "", C, "/time/hijri_method",
        &[(r#""umm-al-qura""#, "Umm al-Qura"), (r#""civil""#, "Civil")], r#""umm-al-qura""#, TIME)
        .words("islamic calendar umm al qura civil calculation"),
    sel("hijri_offset", "Hijri day offset", "", C, "/time/hijri_offset",
        &[("-2", "−2 days"), ("-1", "−1 day"), ("0", "No adjustment"), ("1", "+1 day"), ("2", "+2 days")], "0", TIME)
        .words("islamic calendar moon sighting adjustment"),
    sel("calendar_first_day", "Week starts on", "", C, "/time/first_day",
        &[(r#""auto""#, "Automatic"), (r#""saturday""#, "Saturday"), (r#""sunday""#, "Sunday"), (r#""monday""#, "Monday")],
        r#""auto""#, TIME).words("calendar week first day weekday"),
    sw("week_numbers", "Week numbers", "", C, "/time/week_numbers", false, TIME),
    // Capture
    sw("capture_shortcuts", "Use Glaze for screenshots", "Print Screen and Win+Shift+S", C, "/capture/shortcuts", false, CAPTURE)
        .words("print screen snipping tool prtsc win shift s hotkeys"),
    sw("capture_markup", "Mark up before copying", "Draw arrows, boxes and words on it first (D)", C, "/capture/markup", false, CAPTURE)
        .words("screenshot annotate edit draw blur"),
    sw("capture_reader", "Read words in pictures better", "Glaze’s own reader, 31 MB once. Off: Windows’ reader", C, "/capture/reader", true, CAPTURE)
        .words("text recognition ocr copy text from picture screenshot photo pdf scan arabic"),
    sw("capture_copy", "Copy to clipboard", "", C, "/capture/copy", true, CAPTURE).words("screenshot"),
    sw("capture_save", "Save screenshots as PNG", "", C, "/capture/save", true, CAPTURE),
    sw("capture_shelf", "Keep screenshots on the shelf", "In the bar, to drag them where you need them", C, "/capture/shelf", false, CAPTURE)
        .words("screenshot drag bar dock drop"),
    txt("capture_folder", "Screenshot folder", C, "/capture/folder", r"Pictures\Screenshots", CAPTURE)
        .words("save location path directory"),
    sw("capture_cursor", "Include the pointer", "", C, "/capture/cursor", false, CAPTURE)
        .words("screenshot mouse cursor"),
    sw("record_sound", "Record PC sound", "Everything you hear while recording", C, "/capture/recording/sound", true, CAPTURE)
        .words("screen recording video system audio record"),
    sw("record_mic", "Record the microphone", "Your voice, from the microphone Windows uses", C, "/capture/recording/mic", false, CAPTURE)
        .words("screen recording video audio voice mic record"),
    sw("record_pointer", "Record the pointer", "", C, "/capture/recording/pointer", true, CAPTURE)
        .words("screen recording video mouse cursor record"),
    sw("record_gif", "Also save a GIF", "The first 15 seconds, without sound", C, "/capture/recording/gif", false, CAPTURE)
        .words("screen recording video animation record"),
    sw("dictation_shortcut", "Dictate with Ctrl+Win", "Hold both while you speak, and the words appear where you type. With Space it listens without holding", C, "/dictation/shortcut", false, CAPTURE)
        .words("dictation speech voice typing speak text microphone write words whisper talk win h hands free"),
    sel("dictation_pause", "Stops by itself", "Without holding, once nobody speaks", C, "/dictation/pause",
        &[("3", "After 3 seconds"), ("5", "After 5 seconds"), ("10", "After 10 seconds"), ("30", "After 30 seconds"), ("0", "Never")], "5", CAPTURE)
        .words("dictation speech voice silence end hands free automatic"),
    sel("dictation_language", "Spoken language", "", C, "/dictation/language",
        &[("null", "Heard each time"), (r#""en""#, "English"), (r#""ar""#, "Arabic"), (r#""zh""#, "Chinese"), (r#""cs""#, "Czech"),
            (r#""nl""#, "Dutch"), (r#""fr""#, "French"), (r#""de""#, "German"), (r#""el""#, "Greek"), (r#""he""#, "Hebrew"),
            (r#""hi""#, "Hindi"), (r#""id""#, "Indonesian"), (r#""it""#, "Italian"), (r#""ja""#, "Japanese"), (r#""ko""#, "Korean"),
            (r#""fa""#, "Persian"), (r#""pl""#, "Polish"), (r#""pt""#, "Portuguese"), (r#""ro""#, "Romanian"), (r#""ru""#, "Russian"),
            (r#""es""#, "Spanish"), (r#""sv""#, "Swedish"), (r#""tr""#, "Turkish"), (r#""uk""#, "Ukrainian"), (r#""ur""#, "Urdu"),
            (r#""vi""#, "Vietnamese")], "null", CAPTURE).words("dictation speech voice"),
    sel("dictation_model", "Understanding", "Automatic is the quick one, and “Fewer mistakes” with an Arabic keyboard", C, "/dictation/model",
        &[("null", "Automatic"), (r#""quick""#, "Quick (335 MB)"), (r#""accurate""#, "Fewer mistakes (1.4 GB)"), (r#""languages""#, "99 languages (172 MB)")],
        "null", CAPTURE).words("dictation speech voice model quality whisper arabic"),
    sw("dictation_tidy", "Write it as if typed", "Leaves out “um” and what you take back, and writes lists, numbers and “new line”", C, "/dictation/tidy", true, CAPTURE)
        .words("dictation speech voice filler words tidy clean repeats format punctuation"),
    txt("dictation_words", "Your words", C, "/dictation/words", WORDS_HINT, CAPTURE)
        .words("dictation speech voice spelling names dictionary vocabulary"),
    custom("dictation_files", "Speech files", "", CAPTURE).words("dictation speech voice download remove space"),
    // Privacy
    sw("usage", "Share usage reports", "Features used and display layout", C, "/privacy/usage", false, PRIVACY)
        .words("tracking analytics telemetry statistics data"),
    sw("errors", "Share error reports", "Crashes, errors and rendering problems", C, "/privacy/errors", false, PRIVACY)
        .words("tracking diagnostics telemetry data"),
    custom("reports", "See what was sent", "", PRIVACY).words("tracking telemetry reports"),
    custom("forget", "Delete my data", "", PRIVACY).words("tracking telemetry forget clear"),
    // AI & agents
    sw("agents_ask", "Ask before agents clear files or end programs", "", C, "/agents/ask", true, ASSISTANT)
        .words("claude code codex opencode gemini cursor mcp cli agent permission confirm"),
    sel("assistant", "Assistant in Glaze's apps", "Optional help in Glaze's apps", C, "/assistant/provider",
        &[(r#""off""#, "Off"), (r#""claude""#, "Claude, with your own key"), (r#""local""#, "A model on this PC")], r#""off""#, ASSISTANT)
        .words("ai help claude ollama llm model api key"),
    // Backup
    custom("setup_file", "Your setup in a file", "Keep it, or move it to another PC", BACKUP)
        .words("export import backup restore move transfer save"),
    custom("history_days", "Desktop history", "Earlier desktops you can go back to", BACKUP)
        .words("history undo restore earlier keep clear"),
    custom("themes", "Themes", "Colors, glass, windows and wallpaper in one click", Place::Themes)
        .words("theme look color scheme palette skin catppuccin nord dracula gruvbox tokyo night rose pine everforest kanagawa solarized one dark flexoki oxocarbon github dark light"),
    custom("presets", "Complete setups", "Wallpaper, look, bars and widgets in one choice", Place::Themes)
        .words("preset starter template theme setup desktop"),
    // --- Settings › Performance ----------------------------------------------------
    sel("power_mode", "Power mode", "", C, "/system/power_mode",
        &[("null", "Leave Windows alone"), (r#""efficiency""#, "Efficient"),
          (r#""balanced""#, "Balanced"), (r#""performance""#, "Performance")], "null", PERF)
        .words("windows battery efficiency balanced"),
    sw("foreground_first", "Front app first", "Busy background programs wait while the PC is full. Never games.", C, "/system/foreground_first", true, PERF)
        .words("smooth lag stutter slow priority processor cpu load busy build compile background governor"),
    sel("game_mode", "Game Mode", "", C, "/system/game_mode", WINDOWS_SWITCH, "null", PERF)
        .words("windows gaming"),
    sel("idle_fps", "After 1 minute idle", "", C, "/engine/idle_fps",
        &[("null", "No extra limit"), ("12", "12 fps"), ("24", "24 fps"), ("30", "30 fps")], "null", PERF)
        .words("wallpaper frame rate cap limit inactive"),
    custom("gpu", "Graphics card", "Draws on the card your screens use", PERF)
        .words("gpu integrated discrete nvidia amd intel high performance"),
    sel(
        "fps",
        "Wallpaper frame rate",
        "",
        C,
        "/engine/fps",
        &[
            ("null", "The wallpaper's own"),
            ("24", "24 fps"),
            ("30", "30 fps"),
            ("60", "60 fps"),
            ("120", "120 fps"),
            ("144", "144 fps"),
        ],
        "null",
        PERF,
    )
    .words("fps frame rate cap hz"),
    custom("per_wallpaper", "Per wallpaper", "Frame rate and graphics card for one wallpaper", Place::Page(Page::Wallpapers))
        .words("gpu fps cap performance"),
    sw(
        "pause_on_battery",
        "Pause on battery",
        "The wallpaper rests while the laptop is unplugged",
        C,
        "/pause_on_battery",
        true,
        PERF,
    )
    .words("battery power laptop"),
    sw(
        "pause_on_fullscreen",
        "Pause behind fullscreen apps",
        "Games and videos get the whole graphics card",
        C,
        "/pause_on_fullscreen",
        true,
        PERF,
    )
    .words("games fullscreen"),
    ch(
        "during_games",
        "During games",
        "Choose whether uncovered screens keep animating while a game runs",
        C,
        "/engine/during_games",
        &[(r#""pause""#, "Pause"), (r#""keep""#, "Keep playing")],
        r#""pause""#,
        PERF,
    )
    .words("games wallpaper animation power"),
    ch(
        "save_power",
        "Save power",
        "Fewer animations and no blur on every surface",
        B,
        "/performance",
        &[
            (r#""auto""#, "On battery"),
            (r#""on""#, "Always"),
            (r#""off""#, "Never"),
        ],
        r#""auto""#,
        PERF,
    )
    .words("performance battery blur"),
    ch(
        "reduce_motion",
        "Reduce motion",
        "",
        B,
        "/animation/reduceMotion",
        &[
            (r#""system""#, "Like Windows"),
            (r#""always""#, "Always"),
            (r#""never""#, "Never"),
        ],
        r#""system""#,
        PERF,
    )
    .words("animation motion accessibility"),
    // --- Settings › Right-click menu ---------------------------------------------------------------------
    sw(
        "desktop_menu",
        "Use Glaze's right-click menu",
        "On the bare desktop",
        C,
        "/desktop_menu/enabled",
        true,
        DESKTOP,
    )
    .words("context menu right click"),
    custom("desktop_menu_items", "Menu items", "Reorder, hide or add your own", DESKTOP)
        .words("context menu items custom"),
    sw(
        "classic_menu",
        "Full menus in Explorer",
        "The classic Windows 11 right-click menu everywhere",
        C,
        "/classic_context_menu",
        false,
        DESKTOP,
    )
    .words("classic context menu show more options explorer"),
    // --- Look › Desktop -------------------------------------------------------------------------
    custom("style", "Style", "Liquid, One UI, Solid, Fluent or Mono", LOOK)
        .words("liquid glass oneui solid fluent mono theme"),
    sl(
        "clarity",
        "Clarity",
        C,
        "/look/material/clarity",
        (0.0, 1.0, 0.01),
        "%",
        100.0,
        0.88,
        LOOK,
    )
    .words("opacity transparency tint glass"),
    sl(
        "blur",
        "Blur",
        C,
        "/look/material/blur",
        (0.0, 32.0, 1.0),
        "px",
        1.0,
        12.0,
        LOOK,
    )
    .words("frosted glass"),
    sl(
        "refraction",
        "Refraction",
        C,
        "/look/material/refraction",
        (0.0, 1.0, 0.01),
        "%",
        100.0,
        0.6,
        LOOK,
    )
    .words("bend lens liquid"),
    sl(
        "highlight",
        "Highlight",
        C,
        "/look/material/highlight",
        (0.0, 1.0, 0.01),
        "%",
        100.0,
        0.55,
        LOOK,
    )
    .words("shine specular rim"),
    custom("tint", "Tint", "The glass color", LOOK).words("color colour surface"),
    ch(
        "appearance",
        "Appearance",
        "",
        C,
        "/look/appearance",
        SCHEME,
        r#""dark""#,
        LOOK,
    )
    .words("dark light mode"),
    custom("accent", "Accent", "One accent for everything", LOOK).words("color colour highlight"),
    Setting {
        kind: Kind::Text {
            placeholder: "Segoe UI Variable",
        },
        ..sw("font", "Font", "", C, "/look/text/font", false, LOOK)
    }
    .more("Text and icons")
    .words("typeface family"),
    sl(
        "text_size",
        "Size",
        C,
        "/look/text/size",
        (0.5, 2.0, 0.05),
        "%",
        100.0,
        1.0,
        LOOK,
    )
    .more("Text and icons")
    .words("scale text size"),
    sw(
        "text_shadow",
        "Text shadow",
        "Legible on any wallpaper",
        C,
        "/look/text/shadow",
        true,
        LOOK,
    )
    .more("Text and icons"),
    ch(
        "text_tone",
        "Text on the wallpaper",
        "",
        C,
        "/look/text/tone",
        &[
            (r#""auto""#, "Auto"),
            (r#""light""#, "Light"),
            (r#""dark""#, "Dark"),
        ],
        r#""auto""#,
        LOOK,
    )
    .more("Text and icons"),
    ch(
        "icon_style",
        "Icon style",
        "",
        C,
        "/look/text/icons",
        &[(r#""lucide""#, "Lucide"), (r#""fluent""#, "Fluent")],
        r#""fluent""#,
        LOOK,
    )
    .more("Text and icons")
    .words("glyphs symbols"),
    custom("icon_pack", "Icon pack", "The dock, top bar and launcher", LOOK)
        .more("Text and icons")
        .words("icons apps pack"),
    sl(
        "corners",
        "Corners",
        C,
        "/look/shape/corners",
        (0.0, 32.0, 1.0),
        "px",
        1.0,
        16.0,
        LOOK,
    )
    .more("Shape")
    .words("radius rounded"),
    sw(
        "edge",
        "Edge line",
        "A hairline around every surface",
        C,
        "/look/shape/edge",
        true,
        LOOK,
    )
    .more("Shape")
    .words("border outline"),
    custom("different", "Different for", "Bars, widgets, or menus and panels", LOOK)
        .more("Different for")
        .words("override bars widgets menus"),
    // --- Look › Windows -------------------------------------------------------------------------
    custom("windows_look", "Windows look", "As is, Match Glaze, Glass or Sharp", WIN)
        .words("windows styling dwm"),
    custom("windows_accent", "Accent", "", WIN).words("accent colour windows taskbar start"),
    ch(
        "windows_apps",
        "Apps",
        "",
        C,
        "/look/windows/apps",
        &[
            (r#""match""#, "Match"),
            (r#""light""#, "Light"),
            (r#""dark""#, "Dark"),
            (r#""as-is""#, "As is"),
        ],
        r#""as-is""#,
        WIN,
    )
    .hint("Light or dark apps")
    .words("apps light dark mode"),
    ch(
        "windows_corners",
        "Corners",
        "Supported Windows app frames",
        C,
        "/look/windows/corners",
        &[
            ("null", "As is"),
            (r#""default""#, "Default"),
            (r#""round""#, "Round"),
            (r#""small""#, "Small"),
            (r#""square""#, "Square"),
        ],
        "null",
        WIN,
    )
    .words("window corners rounded square"),
    sel(
        "windows_material",
        "Window material",
        "",
        C,
        "/look/windows/backdrop",
        &[
            ("null", "As is"),
            (r#""mica""#, "Mica"),
            (r#""acrylic""#, "Acrylic"),
            (r#""tabbed""#, "Mica tabbed"),
            (r#""none""#, "None"),
            (r#""auto""#, "Windows decides"),
        ],
        "null",
        WIN,
    )
    .words("mica acrylic backdrop"),
    custom("pointer", "Pointer", "", WIN).words("cursor mouse pointer dark light"),
    custom("window_edge", "Window edge", "", WIN)
        .more("Edges and title bars")
        .words("border edge"),
    custom("title_bar", "Title bar", "", WIN)
        .more("Edges and title bars")
        .words("caption"),
    custom("title_text", "Title text", "", WIN)
        .more("Edges and title bars")
        .words("caption text"),
    // --- Bars -----------------------------------------------------------------------------------
    sw("top_enabled", "Show the top bar", "", B, "/top/enabled", true, TOP).words("menu bar"),
    sw("dock_enabled", "Show the dock", "", B, "/dock/enabled", true, DOCK).words("taskbar"),
    custom("preset", "Presets", "macOS, Windows 11, ChromeOS…", BARS)
        .words("pairing macos windows chromeos islands"),
    ch(
        "taskbar_mode",
        "Windows taskbar",
        "",
        B,
        "/taskbar/mode",
        &[
            (r#""keep""#, "Keep"),
            (r#""autohide""#, "Auto-hide"),
            (r#""hide""#, "Hide"),
        ],
        r#""keep""#,
        BARS,
    )
    .words("hide taskbar"),
    ch(
        "taskbar_alignment",
        "Taskbar icons",
        "",
        B,
        "/taskbar/alignment",
        &[
            ("null", "As is"),
            (r#""left""#, "Left"),
            (r#""center""#, "Center"),
        ],
        "null",
        BARS,
    )
    .words("alignment"),
    custom("top_design", "Design", "", TOP),
    custom("top_background", "Background", "Transparent, glass or solid", TOP)
        .words("transparent glass solid body plate see-through clear"),
    custom("dock_background", "Background", "Transparent, glass or solid", DOCK)
        .words("transparent glass solid body plate see-through clear"),
    sw("top_hide", "Hide until pointed at", "", B, "/top/autohide", false, TOP).words("visibility auto hide autohide"),
    sw("top_reserve", "Keep windows clear of it", "Off: windows go under the bar", B, "/top/reserve", true, TOP).more("Layout").words("reserve space overlap"),
    sel("top_maximized", "When a window fills the screen", "", B, "/top/maximized", FILLED, "null", TOP).words("maximized full screen transparent solid blend hide"),
    ch(
        "top_edge",
        "Edge",
        "",
        B,
        "/top/position",
        EDGES,
        r#""top""#,
        TOP,
    ),
    sl(
        "top_height",
        "Height",
        B,
        "/top/height",
        (20.0, 64.0, 1.0),
        "px",
        1.0,
        32.0,
        TOP,
    ),
    ch(
        "top_shape",
        "Shape",
        "",
        B,
        "/top/layout",
        &[
            (r#""strip""#, "Strip"),
            (r#""floating""#, "Floating"),
            (r#""islands""#, "Islands"),
        ],
        r#""strip""#,
        TOP,
    ),
    sel(
        "top_width",
        "Bar width",
        "",
        B,
        "/top/width",
        &[
            (r#""full""#, "Whole edge"),
            (r#""90%""#, "90 %"),
            (r#""75%""#, "75 %"),
            (r#""60%""#, "60 %"),
            (r#""auto""#, "As its modules need"),
        ],
        r#""full""#,
        TOP,
    )
    .more("Layout"),
    ch("top_align", "Position", "Where a narrower bar sits", B, "/top/align", &[(r#""start""#, "Left"), (r#""center""#, "Middle"), (r#""end""#, "Right")], r#""center""#, TOP).more("Layout"),
    sl(
        "top_margin",
        "Margin",
        B,
        "/top/margin",
        (0.0, 32.0, 1.0),
        "px",
        1.0,
        0.0,
        TOP,
    )
    .more("Layout"),
    sl(
        "top_padding",
        "Padding",
        B,
        "/top/padding",
        (0.0, 24.0, 1.0),
        "px",
        1.0,
        5.0,
        TOP,
    )
    .more("Layout"),
    sl(
        "top_spacing",
        "Spacing",
        B,
        "/top/spacing",
        (0.0, 24.0, 1.0),
        "px",
        1.0,
        1.0,
        TOP,
    )
    .more("Layout"),
    sw(
        "top_clock_seconds",
        "Clock seconds",
        "",
        B,
        "/top/clock/seconds",
        false,
        TOP,
    )
    .more("Clock"),
    Setting {
        kind: Kind::Text {
            placeholder: "Thu 5 Nov 10:42",
        },
        ..sw("top_clock_format", "Clock format", "", B, "/top/clock/format", false, TOP)
    }
    .more("Clock"),
    ch(
        "top_displays",
        "Displays",
        "",
        B,
        "/top/monitors",
        DISPLAYS,
        r#""all""#,
        TOP,
    )
    .more("Displays"),
    ch(
        "top_style",
        "Style",
        "Its own, over Look",
        B,
        "/top/look/style",
        ON_OFF_STYLE,
        r#""liquid""#,
        TOP,
    )
    .more("Look"),
    ch(
        "top_scheme",
        "Light or dark",
        "",
        B,
        "/top/look/scheme",
        SCHEME,
        r#""auto""#,
        TOP,
    )
    .more("Look"),
    sl(
        "top_radius",
        "Corners",
        B,
        "/top/look/radius",
        (0.0, 64.0, 1.0),
        "px",
        1.0,
        12.0,
        TOP,
    )
    .more("Look"),
    sl(
        "top_font_size",
        "Text size",
        B,
        "/top/look/font/size",
        (9.0, 24.0, 0.5),
        "px",
        1.0,
        12.0,
        TOP,
    )
    .more("Look"),
    sw(
        "top_motion",
        "Animations",
        "",
        B,
        "/top/animation/enabled",
        true,
        TOP,
    )
    .more("Motion"),
    sel(
        "top_motion_style",
        "Appearing",
        "",
        B,
        "/top/animation/bar/top/style",
        MOTION_STYLE,
        r#""slide""#,
        TOP,
    )
    .more("Motion"),
    sel(
        "top_motion_curve",
        "Curve",
        "",
        B,
        "/top/animation/curve",
        CURVES,
        r#""smooth""#,
        TOP,
    )
    .more("Motion"),
    sl(
        "top_motion_duration",
        "Duration",
        B,
        "/top/animation/duration",
        (0.0, 1000.0, 10.0),
        "ms",
        1.0,
        240.0,
        TOP,
    )
    .more("Motion"),
    // A bar's own look beyond the common few, and each movement's timing (spec 2.4, 2.7).
    sel("top_family", "Drawn like", "", B, "/top/look/family", FAMILY, r#""mono""#, TOP).more("Look"),
    sel("top_edge_line", "Outline", "", B, "/top/look/border/rest", EDGE, "null", TOP).words("outline border line rim"),
    sl("top_edge_width", "Outline width", B, "/top/look/border/rest/width", (0.0, 8.0, 0.5), "px", 1.0, 0.0, TOP).more("Outline and buttons"),
    color("top_edge_color", "Outline color", "/top/look/border/rest/color", TOP).more("Outline and buttons"),
    ch("top_shadow", "Shadow", "", B, "/top/look/shadow/rest", SHADOW, r#"null"#, TOP).more("Outline and buttons"),
    sl("top_button_radius", "Button corners", B, "/top/look/items/radius", (0.0, 24.0, 1.0), "px", 1.0, 8.0, TOP).more("Outline and buttons"),
    color("top_button_rest_fill", "At rest: fill", "/top/look/items/rest/background", TOP).more("Outline and buttons"),
    color("top_button_rest_text", "At rest: text", "/top/look/items/rest/color", TOP).more("Outline and buttons"),
    color("top_button_hover_fill", "Pointed at: fill", "/top/look/items/hover/background", TOP).more("Outline and buttons"),
    color("top_button_hover_text", "Pointed at: text", "/top/look/items/hover/color", TOP).more("Outline and buttons"),
    color("top_button_active_fill", "Pressed: fill", "/top/look/items/active/background", TOP).more("Outline and buttons"),
    color("top_button_active_text", "Pressed: text", "/top/look/items/active/color", TOP).more("Outline and buttons"),
    sl("top_motion_hover", "Pointing", B, "/top/animation/hover/duration", (0.0, 1000.0, 10.0), "ms", 1.0, 160.0, TOP).more("Motion"),
    sl("top_motion_press", "Pressing", B, "/top/animation/press/duration", (0.0, 1000.0, 10.0), "ms", 1.0, 160.0, TOP).more("Motion"),
    sel("top_menu_style", "Open menus", "", B, "/top/animation/bar/top/open/style", MOTION_STYLE, r#""slide""#, TOP).more("Motion"),
    sl("top_motion_open", "Menus opening", B, "/top/animation/bar/top/open/duration", (0.0, 1000.0, 10.0), "ms", 1.0, 160.0, TOP).more("Motion"),
    sel("dock_family", "Drawn like", "", B, "/dock/look/family", FAMILY, r#""mono""#, DOCK).more("Look"),
    sel("dock_edge_line", "Outline", "", B, "/dock/look/border/rest", EDGE, "null", DOCK).words("outline border line rim"),
    sl("dock_edge_width", "Outline width", B, "/dock/look/border/rest/width", (0.0, 8.0, 0.5), "px", 1.0, 0.0, DOCK).more("Outline and buttons"),
    color("dock_edge_color", "Outline color", "/dock/look/border/rest/color", DOCK).more("Outline and buttons"),
    ch("dock_shadow", "Shadow", "", B, "/dock/look/shadow/rest", SHADOW, r#"null"#, DOCK).more("Outline and buttons"),
    sl("dock_button_radius", "Button corners", B, "/dock/look/items/radius", (0.0, 24.0, 1.0), "px", 1.0, 8.0, DOCK).more("Outline and buttons"),
    color("dock_button_rest_fill", "At rest: fill", "/dock/look/items/rest/background", DOCK).more("Outline and buttons"),
    color("dock_button_rest_text", "At rest: text", "/dock/look/items/rest/color", DOCK).more("Outline and buttons"),
    color("dock_button_hover_fill", "Pointed at: fill", "/dock/look/items/hover/background", DOCK).more("Outline and buttons"),
    color("dock_button_hover_text", "Pointed at: text", "/dock/look/items/hover/color", DOCK).more("Outline and buttons"),
    color("dock_button_active_fill", "Pressed: fill", "/dock/look/items/active/background", DOCK).more("Outline and buttons"),
    color("dock_button_active_text", "Pressed: text", "/dock/look/items/active/color", DOCK).more("Outline and buttons"),
    color("dock_indicator_running", "Running", "/dock/look/indicator/running", DOCK).more("Running indicators"),
    color("dock_indicator_active", "In front", "/dock/look/indicator/active", DOCK).more("Running indicators"),
    color("dock_indicator_attention", "Wants attention", "/dock/look/indicator/attention", DOCK).more("Running indicators"),
    sel("dock_motion_curve", "Curve", "", B, "/dock/animation/curve", CURVES, r#""smooth""#, DOCK).more("Motion"),
    sl("dock_motion_duration", "Duration", B, "/dock/animation/duration", (0.0, 1000.0, 10.0), "ms", 1.0, 240.0, DOCK).more("Motion"),
    sl("dock_motion_hover", "Pointing", B, "/dock/animation/hover/duration", (0.0, 1000.0, 10.0), "ms", 1.0, 160.0, DOCK).more("Motion"),
    sl("dock_motion_press", "Pressing", B, "/dock/animation/press/duration", (0.0, 1000.0, 10.0), "ms", 1.0, 160.0, DOCK).more("Motion"),
    sel("dock_menu_style", "Open menus", "", B, "/dock/animation/bar/dock/open/style", MOTION_STYLE, r#""slide""#, DOCK).more("Motion"),
    sl("dock_motion_open", "Menus opening", B, "/dock/animation/bar/dock/open/duration", (0.0, 1000.0, 10.0), "ms", 1.0, 160.0, DOCK).more("Motion"),
    sl("dock_motion_magnify", "Magnify", B, "/dock/animation/bar/dock/magnify/duration", (0.0, 2000.0, 10.0), "ms", 1.0, 300.0, DOCK).more("Motion"),
    sl("dock_motion_bounce", "Launch bounce", B, "/dock/animation/bar/dock/bounce/duration", (0.0, 2000.0, 10.0), "ms", 1.0, 300.0, DOCK).more("Motion"),
    sl("dock_motion_attention", "Attention", B, "/dock/animation/bar/dock/attention/duration", (0.0, 2000.0, 10.0), "ms", 1.0, 300.0, DOCK).more("Motion"),
    custom("top_modules", "Modules", "Start, middle and end", TOP).words("modules clock tray"),
    custom("dock_design", "Design", "", DOCK),
    ch(
        "dock_style",
        "Style",
        "",
        B,
        "/dock/style",
        &[(r#""floating""#, "Floating"), (r#""taskbar""#, "Taskbar")],
        r#""floating""#,
        DOCK,
    ),
    ch(
        "dock_edge",
        "Edge",
        "",
        B,
        "/dock/position",
        &[
            (r#""bottom""#, "Bottom"),
            (r#""left""#, "Left"),
            (r#""right""#, "Right"),
            (r#""top""#, "Top"),
        ],
        r#""bottom""#,
        DOCK,
    ),
    sl(
        "dock_size",
        "Icon size",
        B,
        "/dock/size",
        (24.0, 96.0, 1.0),
        "px",
        1.0,
        48.0,
        DOCK,
    ),
    sw("dock_hide", "Hide until pointed at", "", B, "/dock/autohide", false, DOCK).words("visibility auto hide autohide always Mac"),
    sw(
        "dock_magnify",
        "Magnify",
        "",
        B,
        "/dock/magnify/enabled",
        false,
        DOCK,
    ),
    sl(
        "dock_margin",
        "Margin",
        B,
        "/dock/margin",
        (0.0, 32.0, 1.0),
        "px",
        1.0,
        8.0,
        DOCK,
    )
    .more("Layout"),
    sl(
        "dock_padding",
        "Padding",
        B,
        "/dock/padding",
        (0.0, 24.0, 1.0),
        "px",
        1.0,
        5.0,
        DOCK,
    )
    .more("Layout"),
    sl(
        "dock_spacing",
        "Spacing",
        B,
        "/dock/spacing",
        (0.0, 24.0, 1.0),
        "px",
        1.0,
        6.0,
        DOCK,
    )
    .more("Layout"),
    sl(
        "dock_magnify_scale",
        "Magnify scale",
        B,
        "/dock/magnify/scale",
        (1.0, 2.5, 0.05),
        "%",
        100.0,
        1.5,
        DOCK,
    )
    .more("Layout"),
    sl(
        "dock_magnify_range",
        "Magnify reach",
        B,
        "/dock/magnify/range",
        (1.0, 4.0, 0.5),
        "",
        1.0,
        2.0,
        DOCK,
    )
    .more("Layout"),
    ch(
        "dock_align",
        "Apps",
        "Where the taskbar's apps sit",
        B,
        "/dock/align",
        &[(r#""start""#, "Start"), (r#""center""#, "Center")],
        r#""center""#,
        DOCK,
    )
    .more("Taskbar"),
    sw(
        "dock_titles",
        "Window titles",
        "",
        B,
        "/dock/titles",
        false,
        DOCK,
    )
    .more("Taskbar"),
    // Missing: the icon plus 16, or 168 with titles; the slider starts at the icon's.
    sl(
        "dock_button",
        "Button length",
        B,
        "/dock/button",
        (16.0, 240.0, 4.0),
        "px",
        1.0,
        48.0,
        DOCK,
    )
    .more("Taskbar"),
    sw(
        "dock_clock_seconds",
        "Clock seconds",
        "The taskbar's clock",
        B,
        "/dock/clock/seconds",
        false,
        DOCK,
    )
    .more("Taskbar"),
    ch(
        "dock_running",
        "Running apps",
        "",
        B,
        "/dock/running",
        &[
            ("true", "All"),
            (r#""monitor""#, "This display"),
            ("false", "Pinned only"),
        ],
        "true",
        DOCK,
    )
    .more("Apps"),
    sw(
        "dock_split",
        "One per window",
        "",
        B,
        "/dock/split",
        false,
        DOCK,
    )
    .more("Apps"),
    sw(
        "dock_counter",
        "Count badge",
        "",
        B,
        "/dock/counter",
        false,
        DOCK,
    )
    .more("Apps"),
    sw(
        "dock_previews",
        "Window previews",
        "",
        B,
        "/dock/preview/enabled",
        true,
        DOCK,
    )
    .more("Apps"),
    sl(
        "dock_preview_delay",
        "Preview delay",
        B,
        "/dock/preview/delay",
        (0.0, 2000.0, 50.0),
        "ms",
        1.0,
        500.0,
        DOCK,
    )
    .more("Apps"),
    sw(
        "dock_bounce",
        "Bounce on launch",
        "",
        B,
        "/dock/bounce",
        true,
        DOCK,
    )
    .more("Apps"),
    ch(
        "dock_attention",
        "Attention",
        "",
        B,
        "/dock/attention",
        &[
            (r#""pulse""#, "Pulse"),
            (r#""bounce""#, "Bounce"),
            (r#""none""#, "None"),
        ],
        r#""pulse""#,
        DOCK,
    )
    .more("Apps"),
    sel(
        "dock_indicator",
        "Running indicator",
        "",
        B,
        "/dock/indicator",
        &[
            (r#""dot""#, "Dot"),
            (r#""bar""#, "Bar"),
            (r#""pill""#, "Pill"),
            (r#""dots""#, "A dot for each window"),
            (r#""line""#, "Line"),
            (r#""tile""#, "Tile behind the icon"),
            (r#""glow""#, "Glow"),
            (r#""none""#, "None"),
        ],
        r#""dot""#,
        DOCK,
    )
    .more("Apps"),
    sel("dock_app_click", "Click on the app in front", "", B, "/dock/app_click", &[(r#""minimize""#, "Minimizes it"), (r#""cycle""#, "Goes to its next window"), (r#""previews""#, "Shows its windows"), (r#""keep""#, "Does nothing")], r#""minimize""#, DOCK).more("Apps"),
    sel("dock_app_middle", "Middle click on an app", "", B, "/dock/app_middle", &[(r#""new""#, "Opens another window"), (r#""close""#, "Closes its window"), (r#""none""#, "Does nothing")], r#""new""#, DOCK).more("Apps"),
    sel("dock_app_wheel", "Wheel over an app", "", B, "/dock/app_wheel", &[(r#""windows""#, "Goes through its windows"), (r#""volume""#, "Changes its volume"), (r#""none""#, "Does nothing")], r#""windows""#, DOCK).more("Apps").words("scroll sound loud"),
    sel("dock_folders", "Click on a folder", "", B, "/dock/folders", &[(r#""grid""#, "Shows its newest files"), (r#""list""#, "Shows them as a list"), (r#""open""#, "Opens it")], r#""grid""#, DOCK).more("Apps").words("downloads stack newest pinned"),
    sel("dock_app_icons", "Icon colors", "", B, "/dock/app_icons", &[(r#""color""#, "Their own"), (r#""gray""#, "Gray"), (r#""mono""#, "The text color")], r#""color""#, DOCK).more("Apps").words("monochrome grayscale"),
    sw("dock_dim", "Fade the apps behind", "Only the app in front stays bright", B, "/dock/dim", false, DOCK).more("Apps"),
    sw("dock_reserve", "Keep windows clear of it", "Off: windows go under the dock", B, "/dock/reserve", true, DOCK).more("Layout").words("reserve space overlap"),
    sel("dock_maximized", "When a window fills the screen", "", B, "/dock/maximized", FILLED, "null", DOCK).words("maximized full screen transparent solid blend hide"),
    sel("dock_extras", "After the apps", "", B, "/dock/extras", AFTER_APPS, "[]", DOCK).words("show desktop recycle bin trash"),
    ch(
        "dock_displays",
        "Displays",
        "",
        B,
        "/dock/monitors",
        DISPLAYS,
        r#""all""#,
        DOCK,
    )
    .more("Displays"),
    ch(
        "dock_style_own",
        "Style",
        "Its own, over Look",
        B,
        "/dock/look/style",
        ON_OFF_STYLE,
        r#""liquid""#,
        DOCK,
    )
    .more("Look"),
    sl(
        "dock_radius",
        "Corners",
        B,
        "/dock/look/radius",
        (0.0, 64.0, 1.0),
        "px",
        1.0,
        18.0,
        DOCK,
    )
    .more("Look"),
    sw(
        "dock_motion",
        "Animations",
        "",
        B,
        "/dock/animation/enabled",
        true,
        DOCK,
    )
    .more("Motion"),
    sel(
        "dock_motion_style",
        "Appearing",
        "",
        B,
        "/dock/animation/bar/dock/style",
        MOTION_STYLE,
        r#""slide""#,
        DOCK,
    )
    .more("Motion"),
    custom("dock_pinned", "Pinned apps", "Windows' pins or your own", DOCK)
        .words("pins favourites apps"),
    custom("dock_modules", "Modules", "Beside the apps (taskbar style)", DOCK),
    custom("start_pinned", "Pinned apps", "Start's own, or the dock's", Place::BarsPanel(Panel::Start))
        .words("start pins favourites apps"),
    custom("start_snippets", "Snippets", "Texts to paste, or to unfold while you type", Place::BarsPanel(Panel::Start))
        .words("text expander abbreviation autotext shortcut"),
    // --- Bars › Panels --------------------------------------------------------------------------
    sel(
        "start_layout",
        "Layout",
        "",
        B,
        "/launcher/layout",
        &[(r#""win11""#, "Pinned apps first"), (r#""compact""#, "Suggestions only")],
        r#""win11""#,
        Place::BarsPanel(Panel::Start),
    )
    .words("start menu launcher search"),
    sel(
        "start_size",
        "Size",
        "",
        B,
        "/launcher/size",
        &[(r#""regular""#, "Regular"), (r#""large""#, "Large"), (r#""larger""#, "Larger")],
        r#""regular""#,
        Place::BarsPanel(Panel::Start),
    )
    .words("start menu launcher search scale bigger"),
    sw(
        "start_files",
        "Search files",
        "",
        B,
        "/launcher/files",
        true,
        Place::BarsPanel(Panel::Start),
    )
    .words("start search files"),
    sel(
        "start_web",
        "Search the web",
        "The last result, for what is typed",
        B,
        "/launcher/web",
        &[
            (r#""off""#, "Off"),
            (r#""duckduckgo""#, "DuckDuckGo"),
            (r#""google""#, "Google"),
            (r#""bing""#, "Bing"),
            (r#""brave""#, "Brave"),
            (r#""ecosia""#, "Ecosia"),
            (r#""startpage""#, "Startpage"),
        ],
        r#""duckduckgo""#,
        Place::BarsPanel(Panel::Start),
    )
    .words("launcher start internet browser engine google bing"),
    sw(
        "start_paste",
        "Paste what you pick",
        "Copied text, snippets and emoji go into the window in front",
        B,
        "/launcher/paste",
        true,
        Place::BarsPanel(Panel::Start),
    )
    .words("launcher clipboard history emoji snippet"),
    sw(
        "start_currency",
        "Convert money",
        "Fetches exchange rates from open.er-api.com",
        B,
        "/launcher/currency",
        true,
        Place::BarsPanel(Panel::Start),
    )
    .words("launcher currency exchange rate calculator"),
    sw(
        "start_win_key",
        "The Windows key opens it",
        "",
        B,
        "/launcher/winKey",
        true,
        Place::BarsPanel(Panel::Start),
    )
    .words("windows key start"),
    custom(
        "calendar_zones",
        "Other time zones",
        "Clocks under the calendar",
        Place::BarsPanel(Panel::Calendar),
    )
    .words("world clock time zone"),
    sw(
        "tray_host",
        "Collect the tray icons",
        "Not while the Windows taskbar is hidden",
        B,
        "/tray/host",
        true,
        Place::BarsPanel(Panel::Tray),
    )
    .words("notification area tray icons"),
    // --- Widgets ----------------------------------------------------------------------------------
    sw(
        "always_on_top",
        "Always on top",
        "Widgets float over your windows",
        W,
        "/overlay",
        false,
        Place::Page(Page::Widgets),
    )
    .words("overlay widgets top"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_values_are_json() {
        let mut ids: Vec<_> = SETTINGS.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "duplicate setting ids");
        for s in SETTINGS {
            if let Kind::Choice { options, default } | Kind::Select { options, default } = s.kind {
                for (value, _) in options {
                    serde_json::from_str::<serde_json::Value>(value)
                        .unwrap_or_else(|e| panic!("{}: {value}: {e}", s.id));
                }
                assert!(options.iter().any(|(v, _)| *v == default), "{}: default", s.id);
            }
            if s.kind != Kind::Custom {
                assert!(s.path.starts_with('/'), "{}", s.id);
            }
        }
    }

    /// The launcher's copy of this table (it can't link Studio). `GLAZE_BLESS=1` rewrites it.
    #[test]
    fn the_launcher_knows_every_setting() {
        let list: String = SETTINGS
            .iter()
            // Windows' own pages are in the launcher already; reports need a build that sends them.
            .filter(|s| !matches!(s.id, "windows_displays" | "windows_sound" | "windows_settings" | "reports" | "forget"))
            .map(|s| {
                let place = s.place.crumb().rsplit(" › ").next().unwrap_or_default();
                format!("{}\t{}\t{place}\t{}\n", s.id, s.label, s.keywords)
            })
            .collect();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../shell/src/flyouts/studio_settings.txt");
        if std::env::var_os("GLAZE_BLESS").is_some() {
            std::fs::write(path, &list).unwrap();
        }
        let saved = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert_eq!(saved, list, "run this test with GLAZE_BLESS=1 to update {path}");
    }

    /// Each setting, written alone into an empty file with every value it offers, passes the
    /// owning program's parser: the rows point at real fields with real values.
    #[test]
    fn settings_write_what_their_program_accepts() {
        use crate::docs::{DocId, Op, apply_op};
        use serde_json::json;
        for s in SETTINGS.iter().filter(|s| s.doc != DocId::Studio) {
            let values: Vec<serde_json::Value> = match s.kind {
                Kind::Switch { default } => vec![json!(default), json!(!default)],
                Kind::Choice { options, .. } | Kind::Select { options, .. } => {
                    options.iter().map(|(v, _)| serde_json::from_str(v).unwrap()).collect()
                }
                Kind::Slider { min, max, default, .. } => [min, max, default].map(crate::app::number).to_vec(),
                Kind::Color => vec![json!("#336699"), json!("accent"), json!("text")],
                Kind::Text { .. } | Kind::Custom => continue,
            };
            for value in values {
                let mut root = json!({});
                apply_op(&mut root, &Op { doc: s.doc, path: s.path.into(), value: Some(value.clone()) });
                if let Err(e) = s.doc.parse(&root.to_string()) {
                    panic!("{} = {value}: {e:#}", s.id);
                }
            }
        }
    }
}
