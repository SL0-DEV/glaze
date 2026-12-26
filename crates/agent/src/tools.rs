//! The list agents see. Descriptions are written for them: what it does, what comes back, and
//! what to do next. Every tool is a `glaze-ctl` command of the same name too.
use serde_json::{Value, json};

/// Who answers a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// `glaze-ctl` itself.
    Ctl,
    Studio,
    Files,
    Tasks,
    Calculator,
    Clock,
    Notes,
    Settings,
    Tools,
    Media,
    Photos,
    Capture,
}

impl Program {
    pub fn exe(self) -> &'static str {
        match self {
            Self::Ctl => "glaze-ctl",
            Self::Studio => "glaze-studio",
            Self::Files => "glaze-files",
            Self::Tasks => "glaze-tasks",
            Self::Calculator => "glaze-calculator",
            Self::Clock => "glaze-clock",
            Self::Notes => "glaze-notes",
            Self::Settings => "glaze-settings",
            Self::Tools => "glaze-tools",
            Self::Media => "glaze-media",
            Self::Photos => "glaze-photos",
            Self::Capture => "glaze-capture",
        }
    }
}

/// What a tool does to the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Nothing.
    Reads,
    /// Something that can be taken back or repeated.
    Changes,
    /// Something Glaze asks the person about first, unless they switched that off.
    Asks,
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub program: Program,
    pub effect: Effect,
    /// What words without a name mean on the command line.
    pub first: &'static str,
    pub input: fn() -> Value,
}

pub fn tool(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

fn object(required: &[&str], properties: Value) -> Value {
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn text(about: &str) -> Value {
    json!({"type": "string", "description": about})
}

fn yes(about: &str) -> Value {
    json!({"type": "boolean", "description": about})
}

fn limit(most: u32, usual: u32) -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": most, "description": format!("At most this many (usually {usual})")})
}

fn texts(about: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": 500, "description": about})
}

fn share(about: &str) -> Value {
    json!({"type": "number", "minimum": -1, "maximum": 1, "description": about})
}

fn nothing() -> Value {
    object(&[], json!({}))
}

use Effect::{Asks, Changes, Reads};
use Program::{Ctl, Files, Media, Photos, Studio, Tasks};

/// Named by what they are about, so that a sorted list keeps them together.
pub static TOOLS: &[Tool] = &[
    Tool {
        name: "clock_read",
        title: "Read Clock",
        about: "Alarms, timers (due in Unix milliseconds), stopwatch, cities and missed reminders.",
        program: Program::Clock,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "clock_set",
        title: "Set Clock",
        about: "Set a reminder or control the stopwatch. Returns clock_read.",
        program: Program::Clock,
        effect: Changes,
        first: "command",
        input: || object(&["command"], json!({"command": text("timer tea 4 min, alarm 7:30 (local), focus, stop <id>, stopwatch or pause")})),
    },
    Tool {
        name: "agenda_read",
        title: "Read the agenda",
        about: "The person's plans and to-dos, as the launcher, home panel and calendars show them.",
        program: Program::Clock,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "agenda_change",
        title: "Change the agenda",
        about: "Adds a plan (they are reminded 10 minutes before) or a to-do, ticks a to-do off or back, or removes either. Returns agenda_read.",
        program: Program::Clock,
        effect: Changes,
        first: "title",
        input: || object(&["do"], json!({
            "do": {"type": "string", "enum": ["event", "todo", "tick", "remove"]},
            "title": text("event, todo: what it is; an https link in it becomes the event's Join button"),
            "date": text("event: 2026-12-25; today when left out"),
            "time": text("event: 13:00, local; the whole day when left out"),
            "id": {"type": "integer", "description": "tick, remove"},
        })),
    },
    Tool {
        name: "calculate",
        title: "Calculate",
        about: "Solve a sum, percentage, unit or currency conversion, a multiline sheet, or graph points for y = expressions. Rates may be cached.",
        program: Program::Calculator,
        effect: Reads,
        first: "expression",
        input: || object(&["expression"], json!({"expression": text("For example 12% of 80 or 15 km in miles")})),
    },
    Tool {
        name: "notes_find",
        title: "Find notes",
        about: "The person's notes, newest first, or those with some words or a #tag: name, a line, tags, when changed.",
        program: Program::Notes,
        effect: Reads,
        first: "words",
        input: || object(&[], json!({"words": text("Words, or a #tag"), "limit": limit(200, 20)})),
    },
    Tool {
        name: "notes_read",
        title: "Read a note or document",
        about: "A note, or a document as text: PDF (scans too), Word, PowerPoint, Excel, e-book, web page, CSV or any text file. Long ones come in parts: ask again from `next`.",
        program: Program::Notes,
        effect: Reads,
        first: "note",
        input: || object(&["note"], json!({
            "note": text("A note's name, or a file's full path"),
            "from": {"type": "integer", "minimum": 1, "description": "The first line, or a PDF's first page"},
        })),
    },
    Tool {
        name: "notes_write",
        title: "Write a note",
        about: "Writes a note in Markdown, kept as a file in the person's notes folder. A note that exists is changed only with `how`; what is replaced goes to the Recycle Bin.",
        program: Program::Notes,
        effect: Changes,
        first: "note",
        input: || object(&["note", "text"], json!({
            "note": text("Its name; a / puts it in a folder"),
            "text": text("Markdown"),
            "how": {"type": "string", "enum": ["add", "replace"], "description": "For a note that exists: write under it, or anew"},
        })),
    },
    Tool {
        name: "notes_pdf",
        title: "Save as a PDF",
        about: "Saves a note or a document (Markdown, Word, Excel, e-book, web page, code, text) as a PDF with real text, laid out as Notes shows it. Never writes over a file.",
        program: Program::Notes,
        effect: Changes,
        first: "note",
        input: || object(&["note"], json!({
            "note": text("A note's name, or a file's full path"),
            "to": text("The PDF's full path; beside the document when left out"),
        })),
    },
    Tool {
        name: "notes_open",
        title: "Open in Notes",
        about: "Shows a note or a document in Glaze Notes without taking focus.",
        program: Program::Notes,
        effect: Changes,
        first: "path",
        input: || object(&["path"], json!({"path": text("A note's name, or a file's full path; empty for a new plain text document")})),
    },
    Tool {
        name: "notes_compare",
        title: "Compare two texts",
        about: "The lines that differ between two notes or text files.",
        program: Program::Notes,
        effect: Reads,
        first: "left",
        input: || object(&["left", "right"], json!({"left": text("A note's name, or a file's full path"), "right": text("The other one")})),
    },
    // --- The desktop ------------------------------------------------------------------------
    Tool {
        name: "glaze",
        title: "Glaze at a glance",
        about: "What is on this PC's Glaze desktop now: version, displays, wallpaper on each, running parts, other desktop programs, and what agents may do without asking.",
        program: Ctl,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "shelf_read",
        title: "Read the shelf",
        about: "The files the person put aside on the shelf, which they drag into other programs from there.",
        program: Ctl,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "shelf_change",
        title: "Change the shelf",
        about: "Puts files on the shelf, for example ones you made for the person, or takes them off; the files stay where they are. Returns shelf_read.",
        program: Ctl,
        effect: Changes,
        first: "add",
        input: || object(&[], json!({
            "add": {"type": "array", "items": text("a full path")},
            "remove": {"type": "array", "items": {"type": "integer"}, "description": "ids"},
        })),
    },
    Tool {
        name: "sound",
        title: "Sound and volume",
        about: "How loud the PC and each program are in percent, and where sound comes out. Give `level`, `mute` or `output` to change that; with `program`, one program's.",
        program: Ctl,
        effect: Changes,
        first: "level",
        input: || object(&[], json!({
            "level": {"type": "integer", "minimum": 0, "maximum": 100},
            "mute": yes("Silent or not"),
            "program": text("A name from `programs` in the answer"),
            "output": text("A name from `outputs` in the answer"),
        })),
    },
    Tool {
        name: "brightness",
        title: "Brightness",
        about: "How bright each screen is, in percent. `level` changes the brightest one and the others in step, or with `screen` only that one.",
        program: Ctl,
        effect: Changes,
        first: "level",
        input: || object(&[], json!({
            "level": {"type": "integer", "minimum": 0, "maximum": 100},
            "screen": text("A name from the answer"),
        })),
    },
    Tool {
        name: "ai_limits",
        title: "AI limits",
        about: "How much of the person's Claude, Codex, Cursor and other AI plans is used, when each limit starts over, and whether it runs out sooner.",
        program: Ctl,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "desktop_picture",
        title: "See the desktop",
        about: "A display's wallpaper, bars and widgets as set now, to check how a change looks. Without open windows; the time and what widgets tell are samples.",
        program: Studio,
        effect: Reads,
        first: "display",
        input: || object(&[], json!({"display": text("Which display, as `glaze` names it; the main one when left out")})),
    },
    Tool {
        name: "open",
        title: "Open a Glaze app",
        about: "Shows a Glaze app to the person, at a place in it, without taking the keyboard. Use it when they want to see or finish something themselves.",
        program: Ctl,
        effect: Changes,
        first: "app",
        input: || object(&["app"], json!({
            "app": {"type": "string", "enum": ["studio", "files", "storage", "photos", "media", "tasks", "settings", "notes", "calculator", "clock", "tools"]},
            "at": text("studio: a setting's id. files and storage: a folder. photos and media: a file or folder. settings: a page (display, sound, network, bluetooth, power, storage, apps, notifications, mouse, keyboard, time and language, accessibility, privacy, updates, about). notes: a file. calculator: a sum. clock: alarms, timers, stopwatch or world. tools: registry, events, devices or disks"),
        })),
    },
    // --- Settings ---------------------------------------------------------------------------
    Tool {
        name: "settings_find",
        title: "Find settings",
        about: "Finds Glaze's settings by words, such as \"dock size\", \"clock 12 hour\" or \"accent\": id, name, value now and the values it takes. Without words, lists where settings are and how many.",
        program: Studio,
        effect: Reads,
        first: "words",
        input: || object(&[], json!({"words": text("What the setting is about, in a few words"), "limit": limit(200, 20)})),
    },
    Tool {
        name: "settings_change",
        title: "Change settings",
        about: "Changes settings found with settings_find, as one step that undo_change takes back. Applies at once. Says what each was before, and why one was left out.",
        program: Studio,
        effect: Changes,
        first: "changes",
        input: || object(&["changes"], json!({
            "changes": {"type": "array", "minItems": 1, "maxItems": 60, "items": object(&["setting", "value"], json!({
                "setting": text("The setting's id"),
                "value": {"type": ["string", "number", "boolean"], "description": "One of its values as settings_find shows them, or a number in its range"},
            }))},
        })),
    },
    Tool {
        name: "changes",
        title: "What agents changed",
        about: "The changes made through these tools, newest first, with the id undo_change takes.",
        program: Ctl,
        effect: Reads,
        first: "",
        input: || object(&[], json!({"limit": limit(32, 10)})),
    },
    Tool {
        name: "undo_change",
        title: "Undo a change",
        about: "Takes back one change made through these tools, files in the Recycle Bin too. The newest one when no id is given. Refuses when the same thing was changed again since.",
        program: Ctl,
        effect: Changes,
        first: "id",
        input: || object(&[], json!({"id": text("From `changes`, or from the answer to the change")})),
    },
    Tool {
        name: "config_read",
        title: "Read a settings file",
        about: "One of Glaze's settings files as JSON, for what settings_find does not cover, such as the order of the top bar's modules. Private values are hidden. Ask for the schema before the first config_change.",
        program: Ctl,
        effect: Reads,
        first: "document",
        input: || object(&["document"], json!({
            "document": {"type": "string", "enum": ["config", "bars", "widgets", "integrations"]},
            "schema": yes("Also the paths it has and the values they take"),
        })),
    },
    Tool {
        name: "config_change",
        title: "Edit a settings file",
        about: "Edits Glaze's settings files by JSON pointer, checked by the programs that read them, as one step that undo_change takes back. Prefer settings_change where it covers the setting. It cannot set commands to run, addresses, credentials or privacy choices.",
        program: Ctl,
        effect: Changes,
        first: "",
        input: || object(&["ops"], json!({
            "summary": text("What this is for, in a few words, for the list of changes"),
            "ops": {"type": "array", "minItems": 1, "maxItems": 128, "items": object(&["op", "doc", "path"], json!({
                "op": {"type": "string", "enum": ["set", "remove"]},
                "doc": {"type": "string", "enum": ["config", "bars", "widgets", "integrations"]},
                "path": text("A JSON pointer, such as /dock/height"),
                "value": {"description": "For set"},
            }))},
        })),
    },
    // --- Themes -----------------------------------------------------------------------------
    Tool {
        name: "themes",
        title: "List themes",
        about: "Ready-made themes for the whole PC, such as Nord: colors, glass and corners for bars, widgets, windows and apps, and the wallpaper each was made for.",
        program: Studio,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "theme_use",
        title: "Use a theme",
        about: "Puts a theme on the whole PC as one step that undo_change takes back. Bars, widgets, font and icons stay. settings_change fine-tunes it after.",
        program: Studio,
        effect: Changes,
        first: "theme",
        input: || object(&["theme"], json!({
            "theme": text("A theme's id or name, from `themes`"),
            "keep_wallpaper": yes("Leave the wallpaper as it is"),
        })),
    },
    // --- Wallpapers -------------------------------------------------------------------------
    Tool {
        name: "wallpapers",
        title: "List wallpapers",
        about: "The wallpapers in the library, and which display shows which. Those the person has in Wallpaper Engine are listed too.",
        program: Studio,
        effect: Reads,
        first: "words",
        input: || object(&[], json!({"words": text("Only those whose name, kind, category or author has these words"), "limit": limit(500, 60)})),
    },
    Tool {
        name: "wallpaper_show",
        title: "Look at a wallpaper",
        about: "A wallpaper's picture and what it is made of: background, effect layers, their settings, and its shader code. For one from Wallpaper Engine, its own settings and what of it isn't shown.",
        program: Studio,
        effect: Reads,
        first: "wallpaper",
        input: || object(&["wallpaper"], json!({"wallpaper": text("Its id or name")})),
    },
    Tool {
        name: "wallpaper_use",
        title: "Use a wallpaper",
        about: "Puts a wallpaper on the desktop. undo_change brings the last one back. One from the Wallpaper Engine library becomes a wallpaper of Glaze first.",
        program: Studio,
        effect: Changes,
        first: "wallpaper",
        input: || object(&["wallpaper"], json!({
            "wallpaper": text("Its id or name"),
            "display": text("Only on this display, as `glaze` names it; every display when left out"),
            "settings": {"type": "object", "description": "For one from Wallpaper Engine: its own settings to change, by id, as wallpaper_show lists them; null is its maker's choice"},
        })),
    },
    Tool {
        name: "wallpaper_add",
        title: "Add a wallpaper",
        about: "Adds a picture, video, folder of pictures, 3D scene, WGSL shader, web page or the folder of a Wallpaper Engine project to the library, and puts it on the desktop. Pictures are copied in; the rest plays from where it is.",
        program: Studio,
        effect: Changes,
        first: "source",
        input: || object(&["source"], json!({
            "source": text("A full path, or a web page's https:// address"),
            "name": text("What to call it"),
            "use": yes("Put it on the desktop (yes unless false)"),
        })),
    },
    Tool {
        name: "wallpapers_online",
        title: "Look for wallpapers online",
        about: "Finds free pictures on Wikimedia Commons (featured ones, with their license) or Wallhaven, for wallpaper_get. Nothing moving; those are in `wallpapers`.",
        program: Studio,
        effect: Reads,
        first: "words",
        input: || object(&[], json!({
            "words": text("What it shows, such as `mountain lake`"),
            "site": {"type": "string", "enum": ["commons", "wallhaven"]},
            "page": {"type": "integer", "minimum": 1, "maximum": 50},
        })),
    },
    Tool {
        name: "wallpaper_get",
        title: "Get an online wallpaper",
        about: "Downloads one that wallpapers_online found into the library, with its credit, and puts it on the desktop.",
        program: Studio,
        effect: Changes,
        first: "id",
        input: || object(&["id"], json!({
            "id": text("Its id from wallpapers_online"),
            "words": text("The same words as there"),
            "site": {"type": "string", "enum": ["commons", "wallhaven"]},
            "page": {"type": "integer", "minimum": 1, "maximum": 50},
            "use": yes("Put it on the desktop (yes unless false)"),
        })),
    },
    Tool {
        name: "wallpaper_guide",
        title: "How to make a wallpaper",
        about: "What wallpaper_make can do: the backgrounds, every effect with its settings and ranges, and the rules for shader code. Read it before the first wallpaper_make.",
        program: Studio,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "wallpaper_make",
        title: "Make a wallpaper",
        about: "Makes a live wallpaper from a background (color, gradient or your own WGSL shader) and effect layers, checks that it runs, and returns its picture. With `from`, starts from an existing one: the background stays unless you give one, and layers you list by name in `layer` are kept.",
        program: Studio,
        effect: Changes,
        first: "",
        input: || object(&["name"], json!({
            "name": text("Two or three words"),
            "from": text("Start from this wallpaper (id or name)"),
            "replace": yes("Save over `from`, when it is one of the person's own. The version before goes to the Recycle Bin"),
            "background": object(&["kind"], json!({
                "kind": {"type": "string", "enum": ["keep", "color", "gradient", "radial", "shader"]},
                "colors": {"type": "array", "items": {"type": "string"}, "description": "#rrggbb: one for color, two to six for gradient and radial"},
                "angle": {"type": "number", "description": "Degrees, for gradient: 0 is left to right, 90 top to bottom"},
                "shader": text("WGSL, for shader"),
            })),
            "layers": {"type": "array", "maxItems": 12, "description": "Back to front. Left out with `from`, the layers stay as they are", "items": object(&[], json!({
                "layer": text("Keep this layer of `from`, by its name"),
                "effect": text("An effect's id, for a new layer"),
                "strength": {"type": "number", "minimum": 0, "maximum": 1},
                "settings": {"type": "object", "description": "The effect's settings that differ from their default, by id"},
            }))},
            "use": yes("Also put it on the desktop"),
        })),
    },
    Tool {
        name: "wallpaper_remove",
        title: "Remove a wallpaper",
        about: "Moves one of the person's own wallpapers to the Recycle Bin. Not one that is on the desktop, nor one that came with Glaze.",
        program: Studio,
        effect: Asks,
        first: "wallpaper",
        input: || object(&["wallpaper"], json!({
            "wallpaper": text("Its id or name"),
            "why": text("One short sentence the person reads before deciding"),
        })),
    },
    // --- Widgets ----------------------------------------------------------------------------
    Tool {
        name: "widgets",
        title: "List widgets",
        about: "The widgets on each display with their place on its grid, and every kind there is. With `kind`, that kind's settings and the values they take.",
        program: Ctl,
        effect: Reads,
        first: "kind",
        input: || object(&[], json!({"kind": text("A kind of widget, such as clock")})),
    },
    Tool {
        name: "widgets_change",
        title: "Change widgets",
        about: "Adds, moves, resizes, restyles and removes desktop widgets, as one step that undo_change takes back. `widget_add` takes widget, monitor, `at` or cell, and maybe size and settings; the others take the instance from `widgets`. `at` is a corner, and finds the free place nearest to it. Cells and sizes are [across, down]; widgets may not overlap.",
        program: Ctl,
        effect: Changes,
        first: "",
        input: || object(&["ops"], json!({
            "summary": text("What this is for, in a few words, for the list of changes"),
            "ops": {"type": "array", "minItems": 1, "maxItems": 60, "items": object(&["op"], json!({
                "op": {"type": "string", "enum": ["widget_add", "widget_move", "widget_remove", "widget_set_settings", "widget_set_appearance"]},
                "widget": text("widget_add: the kind"),
                "instance": text("Which one, for the others"),
                "monitor": text("The display, as `glaze` names it, or main"),
                "at": {"type": "string", "enum": ["top left", "top right", "bottom left", "bottom right"]},
                "cell": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2},
                "size": {"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2},
                "settings": {"type": "object", "description": "widget_add: its settings"},
                "values": {"type": "object", "description": "widget_set_settings and widget_set_appearance: what to set; null clears one"},
            }))},
        })),
    },
    // --- Files and storage ------------------------------------------------------------------
    Tool {
        name: "files_find",
        title: "Find files",
        about: "Finds files and folders by name on every drive. Filters: `ext:pdf,docx`, `path:\"D:\\Work\"`, `folder:name`, `file:name`. `text:phrase` finds pictures and PDFs read before by the words inside; with `folder` it looks inside all text, Office files, PDFs and pictures there.",
        program: Files,
        effect: Reads,
        first: "words",
        input: || object(&["words"], json!({"words": text("Parts of the name, and filters"), "folder": text("For `text:`, the folder to look in"), "limit": limit(200, 40)})),
    },
    Tool {
        name: "files_index_status",
        title: "How far the index is",
        about: "Whether Glaze's file index is ready, off or still reading a drive, and how many names it knows.",
        program: Files,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "files_list_zip",
        title: "Look into an archive",
        about: "The files in a ZIP, 7z, RAR or tar archive with their sizes, without unpacking it.",
        program: Files,
        effect: Reads,
        first: "path",
        input: || object(&["path"], json!({"path": text("The archive's full path")})),
    },
    Tool {
        name: "files_extract",
        title: "Unpack an archive",
        about: "Unpacks an archive into a new folder beside it.",
        program: Files,
        effect: Changes,
        first: "path",
        input: || object(&["path"], json!({"path": text("The archive's full path")})),
    },
    Tool {
        name: "files_places",
        title: "Cloud and Linux folders",
        about: "Cloud folders and WSL systems on this PC.",
        program: Files,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "storage_map",
        title: "What takes the space",
        about: "What takes the space in a drive or folder: its largest folders and files as a tree with sizes, and the largest single files. Quick when Glaze's index is on.",
        program: Files,
        effect: Reads,
        first: "path",
        input: || object(&["path"], json!({
            "path": text("A drive or folder, such as C:\\"),
            "depth": {"type": "integer", "minimum": 1, "maximum": 4, "description": "Folders inside folders (usually 2)"},
        })),
    },
    Tool {
        name: "storage_suggestions",
        title: "What could be cleared",
        about: "Reads a drive or folder and suggests what could go, in groups with a reason. `safe` groups are caches and temporary files that programs make again; anything else needs the person's judgment. A whole drive takes minutes. Clears nothing; files_recycle does that.",
        program: Files,
        effect: Reads,
        first: "path",
        input: || object(&["path"], json!({
            "path": text("A drive or folder, such as C:\\"),
            "duplicates": yes("Also compare files to find copies; slower"),
        })),
    },
    Tool {
        name: "files_recycle",
        title: "Move files to the Recycle Bin",
        about: "Moves files and folders to the Recycle Bin, never past it. Glaze shows the person the list and waits for their answer. undo_change puts them back.",
        program: Files,
        effect: Asks,
        first: "paths",
        input: || object(&["paths"], json!({
            "paths": texts("Full paths"),
            "why": text("One short sentence the person reads before deciding"),
        })),
    },
    Tool {
        name: "recycle_bin",
        title: "What is in the Recycle Bin",
        about: "What was deleted and can still come back, newest first, by the path each item had. files_restore puts items back.",
        program: Files,
        effect: Reads,
        first: "words",
        input: || object(&[], json!({"words": text("Parts of the old path"), "limit": limit(200, 40)})),
    },
    Tool {
        name: "files_restore",
        title: "Put deleted files back",
        about: "Takes files and folders out of the Recycle Bin, back to where they were. The newest one when several had the same path. Never replaces what is there now.",
        program: Files,
        effect: Changes,
        first: "paths",
        input: || object(&["paths"], json!({"paths": texts("Their old full paths, from recycle_bin")})),
    },
    // --- Windows ----------------------------------------------------------------------------
    Tool {
        name: "windows",
        title: "List open windows",
        about: "The open windows of every app, the topmost first, and the part of its display each covers, in percent.",
        program: Ctl,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "window_move",
        title: "Move a window",
        about: "Puts a window in a part of its display, on the next display, or out of sight. window_layouts back undoes it. live-on-top leaves it and floats a small live picture of it.",
        program: Ctl,
        effect: Changes,
        first: "window",
        input: || object(&["window", "to"], json!({
            "window": text("Its id, or words of its title or app that fit only it"),
            "to": {"type": "string", "enum": ["left-half", "right-half", "top-half", "bottom-half", "top-left", "top-right", "bottom-left",
                "bottom-right", "first-third", "center-third", "last-third", "first-two-thirds", "last-two-thirds", "full", "almost-full",
                "center", "next-display", "minimized", "live-on-top"]},
        })),
    },
    Tool {
        name: "window_layouts",
        title: "Keep and use window layouts",
        about: "Saves which windows are where under a name, and puts them back later, starting apps that aren't open (up to 30 seconds). back undoes the last move.",
        program: Ctl,
        effect: Changes,
        first: "do",
        input: || object(&["do"], json!({
            "do": {"type": "string", "enum": ["list", "save", "use", "back", "delete"]},
            "name": text("save, use, delete"),
        })),
    },
    // --- Programs ---------------------------------------------------------------------------
    Tool {
        name: "programs",
        title: "What is running",
        about: "How busy the PC is (processor, memory, disks, network, graphics) and which programs use the most, grouped by app.",
        program: Tasks,
        effect: Reads,
        first: "sort",
        input: || object(&[], json!({
            "sort": {"type": "string", "enum": ["cpu", "memory", "disk", "gpu"], "description": "What to put first (usually cpu)"},
            "limit": limit(100, 15),
        })),
    },
    Tool {
        name: "program_end",
        title: "End a program",
        about: "Ends a running program and loses what it has not saved. Glaze asks the person first. Never Windows' own processes, Glaze's, or another user's.",
        program: Tasks,
        effect: Asks,
        first: "name",
        input: || object(&["name"], json!({
            "name": text("As `programs` names it, such as chrome.exe"),
            "pid": {"type": "integer", "description": "Only this one of its processes"},
            "tree": {"type": "boolean", "description": "With what it started too"},
            "why": text("One short sentence the person reads before deciding"),
        })),
    },
    Tool {
        name: "performance",
        title: "Hardware and load",
        about: "Processor, memory, disks, network and graphics: models, clocks, temperatures, load now and since sign-in.",
        program: Tasks,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "whats_slow",
        title: "Find what is slow",
        about: "Why the PC feels slow: windows that don't answer, full memory, leaks in drivers, busy disks, slow start-ups.",
        program: Tasks,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "app_history",
        title: "What apps used",
        about: "Processor time, disk traffic and most memory of the running apps since each started.",
        program: Tasks,
        effect: Reads,
        first: "sort",
        input: || object(&[], json!({
            "sort": {"type": "string", "enum": ["cpu_time", "disk", "memory"]},
            "limit": limit(100, 20),
        })),
    },
    Tool {
        name: "startup_programs",
        title: "What starts with Windows",
        about: "The programs that start with Windows, who made them, and whether they are on.",
        program: Tasks,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "startup_change",
        title: "Change what starts with Windows",
        about: "Switches a program that starts with Windows on or off. The program itself stays installed.",
        program: Tasks,
        effect: Changes,
        first: "name",
        input: || object(&["name", "on"], json!({"name": text("As startup_programs names it"), "on": yes("Whether it starts with Windows")})),
    },
    // --- Windows' settings -------------------------------------------------------------------
    Tool {
        name: "windows_settings",
        title: "Find Windows settings",
        about: "Settings of Windows itself (mouse, power, privacy, VPN, sound, Bluetooth, security…) with their ids, values now and what each takes. `settings_find` has Glaze's own.",
        program: Program::Settings,
        effect: Reads,
        first: "query",
        input: || object(&[], json!({"query": text("Words to look for, such as `night light`; every setting when left out")})),
    },
    Tool {
        name: "windows_setting_change",
        title: "Change a Windows setting",
        about: "Sets one setting from `windows_settings` and returns what it was. Settings of the whole PC make Windows ask the person first.",
        program: Program::Settings,
        effect: Changes,
        first: "id",
        input: || object(&["id", "value"], json!({
            "id": text("The setting's id"),
            "value": {"description": "true or false, one of its choices, or a number from 0 to 100"},
        })),
    },
    Tool {
        name: "windows_apps",
        title: "Windows' own apps",
        about: "The apps Windows brings along and what they cost now (memory, CPU time, size), which can go, and its background work that can be turned off.",
        program: Program::Settings,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "windows_app_change",
        title: "Turn off or remove one of Windows' apps",
        about: "Turns off background work, removes an app for this account, or undoes either. `safe` turns off what nobody misses. The person confirms every removal.",
        program: Program::Settings,
        effect: Asks,
        first: "action",
        input: || object(&["action"], json!({
            "action": {"type": "string", "enum": ["stop", "undo", "safe", "remove", "get_back"]},
            "id": text("From windows_apps: a choice's id for stop and undo, an app's family for remove and get_back"),
        })),
    },
    Tool {
        name: "windows_network_usage",
        title: "Network traffic",
        about: "What each network adapter sent and received since Windows started.",
        program: Program::Settings,
        effect: Reads,
        first: "",
        input: nothing,
    },
    // --- System Tools -----------------------------------------------------------------------
    Tool {
        name: "system_list",
        title: "Inspect System Tools",
        about: "List variables, hosts, scheduled tasks, connections, start-up times or fonts. Only look up a remote address on request.",
        program: Program::Tools,
        effect: Reads,
        first: "page",
        input: || object(&["page"], json!({"page":{"type":"string","enum":["variables","hosts","scheduled","connections","startup","fonts"]},"find":text("Filter"),"lookup":text("Connected IP")})),
    },
    Tool {
        name: "system_change",
        title: "Change a system item",
        about: "Asks before changing one item from system_list. Save creates a variable (You/name or PC/name) or host (name) with value. Install takes a font path.",
        program: Program::Tools,
        effect: Asks,
        first: "page",
        input: || object(&["page","id","action"], json!({"page":text("As system_list"),"id":text("Item ID"),"action":{"type":"string","enum":["save","remove","enable","disable","run","stop","install","clean","up","down"]},"value":text("Value or address"),"index":{"type":"integer","minimum":0}})),
    },
    Tool {
        name: "registry_read",
        title: "Read a registry key",
        about: "Lists child keys and typed values. Give a value name to see just that value.",
        program: Program::Tools,
        effect: Reads,
        first: "path",
        input: || object(&["path"], json!({"path": text(r"A registry path such as HKCU\Software"), "name": text("Empty for the default value")})),
    },
    Tool {
        name: "events_find",
        title: "Find Windows events",
        about: "Recent events grouped by message, newest first. Usually errors and warnings in System and Application over the last day.",
        program: Program::Tools,
        effect: Reads,
        first: "words",
        input: || object(&[], json!({
            "words": text("Words in the message, source or number"), "source": text("Part of the provider name"),
            "log": text("Windows log name"), "hours": limit(8760, 24), "limit": limit(500, 50),
            "level": {"type":"string","enum":["problems","all","critical","error","warning","information","verbose"]}
        })),
    },
    Tool {
        name: "devices",
        title: "List devices",
        about: "Hardware, drivers and how to fix reported problems.",
        program: Program::Tools,
        effect: Reads,
        first: "",
        input: || object(&[], json!({"hidden": yes("Include disconnected devices"), "problems": yes("Only devices with a problem")})),
    },
    Tool {
        name: "disks",
        title: "List disks and volumes",
        about: "Physical disks, partition layout, file systems, health and space in bytes.",
        program: Program::Tools,
        effect: Reads,
        first: "",
        input: nothing,
    },
    // --- Music, video and pictures ----------------------------------------------------------
    Tool {
        name: "playing",
        title: "What is playing",
        about: "The music or video playing now in any app, and how far it is.",
        program: Media,
        effect: Reads,
        first: "",
        input: nothing,
    },
    Tool {
        name: "play",
        title: "Play and pause",
        about: "Plays, pauses or skips whatever is playing in any app. With `files`, plays those in Glaze Media.",
        program: Media,
        effect: Changes,
        first: "do",
        input: || object(&[], json!({
            "do": {"type": "string", "enum": ["play", "pause", "toggle", "next", "previous"]},
            "files": texts("Full paths of songs, videos or playlists to play in this order"),
        })),
    },
    Tool {
        name: "music_find",
        title: "Find music",
        about: "Finds songs in the person's music library by title, artist, album, genre or year. Without words, lists the artists, genres and playlists there are.",
        program: Media,
        effect: Reads,
        first: "words",
        input: || object(&[], json!({"words": text("All of these words"), "limit": limit(500, 60)})),
    },
    Tool {
        name: "playlist_save",
        title: "Save a playlist",
        about: "Saves songs as a new playlist in the person's music folder. Never replaces one.",
        program: Media,
        effect: Changes,
        first: "name",
        input: || object(&["name", "songs"], json!({"name": text("What to call it"), "songs": texts("Full paths, in order")})),
    },
    Tool {
        name: "capture_read",
        title: "Read a picture",
        about: "Reads text and QR codes in a picture file locally. Returns text and codes as data. Never follows links.",
        program: Program::Capture,
        effect: Reads,
        first: "path",
        input: || object(&["path"], json!({"path": text("Full path to a picture")})),
    },
    Tool {
        name: "speech_write_down",
        title: "Write down a recording",
        about: "Writes down what is said in a sound or video file, on this PC alone. Returns the text in parts, each with the second it starts `at`.",
        program: Program::Capture,
        effect: Reads,
        first: "path",
        input: || object(&["path"], json!({
            "path": text("Full path"),
            "language": text("Two-letter code, when it is known"),
        })),
    },
    Tool {
        name: "photo_edit",
        title: "Edit photos",
        about: "Edits pictures and saves each as a new copy beside the original, which is never changed. Returns the new files and a picture of the first.",
        program: Photos,
        effect: Changes,
        first: "paths",
        input: || object(&["paths"], json!({
            "paths": texts("Full paths of pictures; the same edit goes to each"),
            "turn": {"type": "integer", "enum": [90, 180, 270], "description": "Clockwise"},
            "mirror": yes("Left to right"),
            "straighten": {"type": "number", "minimum": -45, "maximum": 45, "description": "Degrees"},
            "crop": {"type": "array", "items": {"type": "number", "minimum": 0, "maximum": 1}, "minItems": 4, "maxItems": 4, "description": "Left, top, right and bottom to keep, each a fraction of the turned picture"},
            "auto": yes("Fix the light and color by itself"),
            "exposure": share("-1 darker to 1 brighter"),
            "contrast": share("-1 to 1"),
            "color": share("-1 grey to 1 vivid"),
            "warmth": share("-1 cooler to 1 warmer"),
            "longest": {"type": "integer", "minimum": 16, "maximum": 16384, "description": "Scale down to this many pixels on the long side"},
            "format": {"type": "string", "enum": ["jpg", "png", "webp"], "description": "The original's when left out"},
        })),
    },
    // --- Long work --------------------------------------------------------------------------
    Tool {
        name: "wait",
        title: "Wait for long work",
        about: "Waits up to a minute for work that answered with a `job`, and returns its answer or how far it is.",
        program: Ctl,
        effect: Reads,
        first: "job",
        input: || object(&["job"], json!({"job": text("From the earlier answer"), "stop": yes("Give it up instead")})),
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_can_be_listed_and_typed() {
        let mut names: Vec<_> = TOOLS.iter().map(|t| t.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), TOOLS.len(), "names are used once");
        for tool in TOOLS {
            assert!(tool.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", tool.name);
            let input = (tool.input)();
            let properties = input["properties"].as_object().unwrap();
            for name in input["required"].as_array().unwrap() {
                assert!(properties.contains_key(name.as_str().unwrap()), "{}: {name}", tool.name);
            }
            assert!(tool.first.is_empty() || properties.contains_key(tool.first), "{}: {}", tool.name, tool.first);
        }
        // An agent reads all of it in every session it is connected to.
        let size: usize = TOOLS.iter().map(|t| t.about.len() + (t.input)().to_string().len()).sum();
        assert!(size < 32_000, "{size} characters");
    }

    #[test]
    fn every_tool_is_known_by_its_program() {
        for tool in TOOLS {
            let answers = match tool.program {
                Ctl => concat!(include_str!("../../core/src/agent/desk.rs"), include_str!("../../core/src/agent/mcp.rs")),
                Studio => include_str!("../../studio/src/agent.rs"),
                Files => include_str!("../../files/src/agent.rs"),
                Tasks => include_str!("../../tasks/src/agent.rs"),
                Program::Calculator => include_str!("../../calculator/src/agent.rs"),
                Program::Clock => include_str!("../../clock/src/agent.rs"),
                Program::Notes => include_str!("../../notes/src/agent.rs"),
                Program::Settings => include_str!("../../settings/src/agent.rs"),
                Program::Tools => include_str!("../../tools/src/agent.rs"),
                Media => include_str!("../../media/src/agent.rs"),
                Program::Capture => include_str!("../../capture/src/agent.rs"),
                Photos => include_str!("../../photos/src/agent.rs"),
            };
            assert!(answers.contains(&format!("\"{}\"", tool.name)), "{} has no {}", tool.program.exe(), tool.name);
        }
    }
}
