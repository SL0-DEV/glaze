//! Icons the shared set doesn't have, from Lucide (ISC licence, as the rest) on its 24-unit grid.
use glaze_ui::icons::{Icon, IconPath};

macro_rules! icons {
    ($($(#[$doc:meta])* $name:ident = $d:literal;)*) => {
        $($(#[$doc])* pub const $name: Icon = Icon::Path(&IconPath { name: stringify!($name), d: $d });)*
    };
}
icons! {
    CROP = "M6 2v14a2 2 0 0 0 2 2h14M18 22V8a2 2 0 0 0-2-2H2";
    TURN_LEFT = "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5";
    TURN_RIGHT = "M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8M21 3v5h-5";
    FLIP = "M3 7l5 5-5 5V7ZM21 7l-5 5 5 5V7ZM12 20v2M12 14v2M12 8v2M12 2v2";
    HIGHLIGHTER = "M9 11l-6 6v3h9l3-3M22 12l-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4";
    SELECT = "M5 3l14 9-6.5 1.5L10 20 5 3Z";
    LINE = "M5 19L19 5";
    ARROW = "M10 5H19V14M19 5L5 19";
    SQUARE = "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z";
    ELLIPSE = "M12 5a7 7 0 1 0 0 14 7 7 0 1 0 0-14Z";
    DIAMOND = "M12 3l9 9-9 9-9-9 9-9Z";
    TEXT = "M4 7V4h16v3M9 20h6M12 4v16";
    ERASER = "m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21M22 21H7M5 11l9 9";
    FILL = "M12 2.7l5.7 5.7a8 8 0 1 1-11.4 0L12 2.7Z";
    CONVERT = "M8 3 4 7l4 4M4 7h16M16 21l4-4-4-4M20 17H4";
    BOARD = "M3 4h18a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1ZM8 21l4-4 4 4M7 12l3-3 2 2 5-4";
    SHARE = "M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8M16 6l-4-4-4 4M12 2v13";
    /// A checkerboard: what it hides can't be read.
    BLUR = "M4 4h4v4H4ZM16 4h4v4h-4ZM10 10h4v4h-4ZM4 16h4v4H4ZM16 16h4v4h-4Z";
    FULL_SCREEN = "M8 3H5a2 2 0 0 0-2 2v3M21 8V5a2 2 0 0 0-2-2h-3M3 16v3a2 2 0 0 0 2 2h3M16 21h3a2 2 0 0 0 2-2v-3";
    LEAVE_FULL_SCREEN = "M8 3v3a2 2 0 0 1-2 2H3M21 8h-3a2 2 0 0 1-2-2V3M3 16h3a2 2 0 0 1 2 2v3M16 21v-3a2 2 0 0 1 2-2h3";
    MAXIMIZE = "M7 5h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2Z";
    /// The window that was behind shows at the corner: back to its own size.
    RESTORE = "M7 9h6a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-6a2 2 0 0 1 2-2ZM9.5 5H17a2 2 0 0 1 2 2v7.5";
    /// A window with its sidebar.
    SIDEBAR = "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM9 3v18";
    /// An open book: for reading.
    READ = "M12 7v14M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z";
    FUNNEL = "M10 20a1 1 0 0 0 .553.895l2 1A1 1 0 0 0 14 21v-7a2 2 0 0 1 .517-1.341L21.74 4.67A1 1 0 0 0 21 3H3a1 1 0 0 0-.742 1.67l7.225 7.989A2 2 0 0 1 10 14z";
    HASH = "M4 9h16M4 15h16M10 3 8 21M16 3l-2 18";
    BOLD = "M6 12h9a4 4 0 0 1 0 8H7a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1h7a4 4 0 0 1 0 8";
    ITALIC = "M19 4h-9M14 20H5M15 4 9 20";
    STRIKE = "M16 4H9a3 3 0 0 0-2.83 4M14 12a4 4 0 0 1 0 8H6M4 12h16";
    HEADING = "M6 12h12M6 20V4M18 20V4";
    LINK = "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71";
    LIST = "M3 5h.01M3 12h.01M3 19h.01M8 5h13M8 12h13M8 19h13";
    NUMBERED = "M11 5h10M11 12h10M11 19h10M4 4h1v5M4 9h2M6.5 20H3.4c0-1 2.6-1.925 2.6-3.5a1.5 1.5 0 0 0-2.6-1.02";
    TASKS = "M13 5h8M13 12h8M13 19h8M3 17l2 2 4-4M3 7l2 2 4-4";
    QUOTE = "M17 5H3M21 12H8M21 19H8M3 12v7";
    CODE = "M16 18l6-6-6-6M8 6l-6 6 6 6";
    EYE_OFF = "M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49M14.084 14.158a3 3 0 0 1-4.242-4.242M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143M2 2l20 20";
    SAVE = "M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7M7 3v4a1 1 0 0 0 1 1h7";
}
