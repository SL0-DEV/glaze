//! Temporary per-boot persistence for Transparency Board inside `glaze-capture`.
//!
//! Boards are serialized as compact vector JSON under `%LOCALAPPDATA%\glaze\board-session\`
//! via [`glaze_desktop::boot_session`], which scopes storage to the current Windows boot using a
//! volatile registry token (`REG_OPTION_VOLATILE`). When the overlay closes, all GPU/surface
//! memory is released; reopening within the same boot restores every board, while shutdown or
//! sign-out wipes the session cleanly.

use glaze_app::{
    glaze_ui::{Point, Rgba},
    marks::{Mark, Shape},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const MAX_BOARDS: usize = 12;
const SCHEMA_VERSION: u32 = 1;

/// Contrast backdrop behind live board drawings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    #[default]
    Transparent,
    Dimmed,
    Dark,
    Light,
}

impl Backdrop {
    pub fn next(self) -> Self {
        match self {
            Self::Transparent => Self::Dimmed,
            Self::Dimmed => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::Transparent,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Transparent => "Clear",
            Self::Dimmed => "Dim",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    /// Backdrop color composited behind marks on export (and on canvas when non-transparent).
    pub fn overlay_rgba(self) -> Option<Rgba> {
        match self {
            Self::Transparent => None,
            Self::Dimmed => Some(Rgba::new(0.04, 0.04, 0.06, 0.45)),
            Self::Dark => Some(Rgba::new(0.08, 0.09, 0.11, 0.94)),
            Self::Light => Some(Rgba::new(0.96, 0.97, 0.98, 0.96)),
        }
    }
}

/// One in-memory Transparency Board page.
#[derive(Debug, Clone)]
pub struct BoardPage {
    pub id: u64,
    pub name: String,
    pub marks: Vec<Mark>,
}

impl BoardPage {
    pub fn new(id: u64, index: usize) -> Self {
        Self {
            id,
            name: format!("Board {}", index + 1),
            marks: Vec::new(),
        }
    }
}

/// All boards persisted across close/reopen within a single Windows boot.
#[derive(Debug, Clone)]
pub struct BoardSession {
    pub next_id: u64,
    pub active: usize,
    pub backdrop: Backdrop,
    pub boards: Vec<BoardPage>,
}

impl Default for BoardSession {
    fn default() -> Self {
        Self {
            next_id: 2,
            active: 0,
            backdrop: Backdrop::Transparent,
            boards: vec![BoardPage::new(1, 0)],
        }
    }
}

impl BoardSession {
    pub fn ensure_valid(&mut self) {
        if self.boards.is_empty() {
            let id = self.next_id.max(1);
            self.next_id = id + 1;
            self.boards.push(BoardPage::new(id, 0));
        }
        if self.boards.len() > MAX_BOARDS {
            self.boards.truncate(MAX_BOARDS);
        }
        let max_id = self.boards.iter().map(|b| b.id).max().unwrap_or(0);
        if self.next_id <= max_id {
            self.next_id = max_id + 1;
        }
        if self.active >= self.boards.len() {
            self.active = self.boards.len() - 1;
        }
    }

    pub fn active_board(&self) -> &BoardPage {
        &self.boards[self.active.min(self.boards.len().saturating_sub(1))]
    }

    pub fn active_board_mut(&mut self) -> &mut BoardPage {
        let idx = self.active.min(self.boards.len().saturating_sub(1));
        &mut self.boards[idx]
    }

    pub fn add_board(&mut self) -> bool {
        if self.boards.len() >= MAX_BOARDS {
            return false;
        }
        let id = self.next_id;
        self.next_id += 1;
        let idx = self.boards.len();
        self.boards.push(BoardPage::new(id, idx));
        self.active = idx;
        true
    }

    pub fn remove_board(&mut self, index: usize) -> bool {
        if self.boards.len() <= 1 || index >= self.boards.len() {
            return false;
        }
        self.boards.remove(index);
        if self.active >= self.boards.len() {
            self.active = self.boards.len() - 1;
        } else if self.active > index {
            self.active -= 1;
        }
        true
    }

    pub fn has_any_marks(&self) -> bool {
        self.boards.iter().any(|b| !b.marks.is_empty())
    }
}

/// Persisted DTOs — kept compact and independent of `glaze_ui`'s non-serde geometry types.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionFile {
    version: u32,
    next_id: u64,
    active: usize,
    backdrop: Backdrop,
    boards: Vec<BoardFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BoardFile {
    id: u64,
    name: String,
    marks: Vec<MarkDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MarkDto {
    shape: ShapeDto,
    colour: [f32; 4],
    width: f32,
    #[serde(default)]
    filled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ShapeDto {
    Pen { points: Vec<[f32; 2]> },
    Highlight { points: Vec<[f32; 2]> },
    Line { a: [f32; 2], b: [f32; 2] },
    Arrow { a: [f32; 2], b: [f32; 2] },
    Box { a: [f32; 2], b: [f32; 2] },
    Ellipse { a: [f32; 2], b: [f32; 2] },
    Diamond { a: [f32; 2], b: [f32; 2] },
    Text { at: [f32; 2], text: String },
    Step { at: [f32; 2], n: usize },
    Cover { a: [f32; 2], b: [f32; 2] },
}

fn pt_to_arr(p: Point) -> [f32; 2] {
    [p.x, p.y]
}

fn arr_to_pt([x, y]: [f32; 2]) -> Point {
    Point::new(x, y)
}

impl MarkDto {
    fn from_mark(mark: &Mark) -> Option<Self> {
        let shape = match &mark.shape {
            Shape::Pen(pts) => ShapeDto::Pen {
                points: pts.iter().copied().map(pt_to_arr).collect(),
            },
            Shape::Highlight(pts) => ShapeDto::Highlight {
                points: pts.iter().copied().map(pt_to_arr).collect(),
            },
            Shape::Marker(a, b) | Shape::Line(a, b) => ShapeDto::Line {
                a: pt_to_arr(*a),
                b: pt_to_arr(*b),
            },
            Shape::Arrow(a, b) => ShapeDto::Arrow {
                a: pt_to_arr(*a),
                b: pt_to_arr(*b),
            },
            Shape::Box(a, b) => ShapeDto::Box {
                a: pt_to_arr(*a),
                b: pt_to_arr(*b),
            },
            Shape::Ellipse(a, b) => ShapeDto::Ellipse {
                a: pt_to_arr(*a),
                b: pt_to_arr(*b),
            },
            Shape::Diamond(a, b) => ShapeDto::Diamond {
                a: pt_to_arr(*a),
                b: pt_to_arr(*b),
            },
            Shape::Text(at, text) => ShapeDto::Text {
                at: pt_to_arr(*at),
                text: text.to_string(),
            },
            Shape::Step(at, n) => ShapeDto::Step {
                at: pt_to_arr(*at),
                n: *n,
            },
            Shape::Cover(a, b) => ShapeDto::Cover {
                a: pt_to_arr(*a),
                b: pt_to_arr(*b),
            },
            Shape::Blur(..) => return None,
        };
        Some(Self {
            shape,
            colour: [mark.colour.r, mark.colour.g, mark.colour.b, mark.colour.a],
            width: mark.width,
            filled: mark.filled,
        })
    }

    fn into_mark(self) -> Mark {
        let shape = match self.shape {
            ShapeDto::Pen { points } => Shape::Pen(points.into_iter().map(arr_to_pt).collect()),
            ShapeDto::Highlight { points } => {
                Shape::Highlight(points.into_iter().map(arr_to_pt).collect())
            }
            ShapeDto::Line { a, b } => Shape::Line(arr_to_pt(a), arr_to_pt(b)),
            ShapeDto::Arrow { a, b } => Shape::Arrow(arr_to_pt(a), arr_to_pt(b)),
            ShapeDto::Box { a, b } => Shape::Box(arr_to_pt(a), arr_to_pt(b)),
            ShapeDto::Ellipse { a, b } => Shape::Ellipse(arr_to_pt(a), arr_to_pt(b)),
            ShapeDto::Diamond { a, b } => Shape::Diamond(arr_to_pt(a), arr_to_pt(b)),
            ShapeDto::Text { at, text } => Shape::Text(arr_to_pt(at), Arc::from(text)),
            ShapeDto::Step { at, n } => Shape::Step(arr_to_pt(at), n),
            ShapeDto::Cover { a, b } => Shape::Cover(arr_to_pt(a), arr_to_pt(b)),
        };
        Mark {
            shape,
            colour: Rgba::new(
                self.colour[0],
                self.colour[1],
                self.colour[2],
                self.colour[3],
            ),
            width: self.width.max(1.0),
            filled: self.filled,
        }
    }
}

/// Manages temporary per-boot storage for Transparency Board sessions.
pub struct Store {
    dir: PathBuf,
    file_name: String,
}

impl Store {
    /// Opens the live boot-scoped store, purging stale data from any previous Windows boot.
    pub fn open() -> anyhow::Result<Self> {
        let _ = glaze_desktop::boot_session::purge_stale();
        let token = glaze_desktop::boot_session::ensure_token()?;
        let dir = glaze_desktop::boot_session::session_dir()?;
        let file_name = glaze_desktop::boot_session::session_file_name(&token);
        Ok(Self { dir, file_name })
    }

    #[cfg(test)]
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            file_name: "boards-test.json".into(),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(&self.file_name)
    }

    /// Loads the current boot's boards. Returns `(session, restored_non_empty)`.
    /// Corrupt or incompatible files recover gracefully to a fresh session.
    pub fn load(&self) -> (BoardSession, bool) {
        let path = self.path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return (BoardSession::default(), false);
        };
        let parsed: SessionFile = match serde_json::from_str::<SessionFile>(&raw) {
            Ok(data) if data.version == SCHEMA_VERSION => data,
            Ok(data) => {
                log::warn!("ignoring board session with unsupported version {}", data.version);
                return (BoardSession::default(), false);
            }
            Err(error) => {
                log::warn!("corrupt board session at {}: {error}; starting fresh", path.display());
                return (BoardSession::default(), false);
            }
        };
        let mut session = BoardSession {
            next_id: parsed.next_id,
            active: parsed.active,
            backdrop: parsed.backdrop,
            boards: parsed
                .boards
                .into_iter()
                .map(|b| BoardPage {
                    id: b.id,
                    name: b.name,
                    marks: b.marks.into_iter().map(MarkDto::into_mark).collect(),
                })
                .collect(),
        };
        session.ensure_valid();
        let restored = session.boards.len() > 1 || session.has_any_marks();
        (session, restored)
    }

    /// Atomically writes the session JSON (write temp file, then replace target).
    pub fn save(&self, session: &BoardSession) -> anyhow::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let file = SessionFile {
            version: SCHEMA_VERSION,
            next_id: session.next_id,
            active: session.active,
            backdrop: session.backdrop,
            boards: session
                .boards
                .iter()
                .map(|b| BoardFile {
                    id: b.id,
                    name: b.name.clone(),
                    marks: b.marks.iter().filter_map(MarkDto::from_mark).collect(),
                })
                .collect(),
        };
        let bytes = serde_json::to_vec(&file)?;
        atomic_write(&self.path(), &bytes)?;
        Ok(())
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)?;
    if fs::rename(&tmp, path).is_err() {
        // On Windows `rename` can fail if target exists and is momentarily held.
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path)?;
    }
    Ok(())
}

/// Immediately wipes all boot-session files and clears the volatile boot token.
pub fn clear_all() {
    let _ = glaze_desktop::boot_session::clear_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_app::marks::COLOURS;

    #[test]
    fn round_trip_persists_all_board_shapes_and_recovers_from_corruption() {
        let dir = std::env::temp_dir().join(format!("glaze-board-store-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::in_dir(dir.clone());

        let mut session = BoardSession {
            backdrop: Backdrop::Dimmed,
            ..Default::default()
        };
        session.active_board_mut().marks = vec![
            Mark {
                shape: Shape::Box(Point::new(10.0, 20.0), Point::new(120.0, 90.0)),
                colour: COLOURS[0].1,
                width: 4.0,
                filled: true,
            },
            Mark {
                shape: Shape::Highlight(vec![Point::new(10.0, 10.0), Point::new(50.0, 12.0)]),
                colour: COLOURS[2].1,
                width: 6.0,
                filled: false,
            },
            Mark {
                shape: Shape::Diamond(Point::new(40.0, 40.0), Point::new(140.0, 120.0)),
                colour: COLOURS[4].1,
                width: 3.5,
                filled: true,
            },
            Mark {
                shape: Shape::Text(Point::new(80.0, 80.0), Arc::from("API Gateway")),
                colour: COLOURS[6].1,
                width: 5.0,
                filled: false,
            },
            Mark {
                shape: Shape::Step(Point::new(25.0, 25.0), 1),
                colour: COLOURS[3].1,
                width: 4.0,
                filled: false,
            },
        ];
        assert!(session.add_board());
        session.active_board_mut().marks.push(Mark {
            shape: Shape::Ellipse(Point::new(5.0, 5.0), Point::new(65.0, 45.0)),
            colour: COLOURS[1].1,
            width: 3.0,
            filled: false,
        });
        store.save(&session).unwrap();

        let (loaded, restored) = store.load();
        assert!(restored);
        assert_eq!(loaded.boards.len(), 2);
        assert_eq!(loaded.active, 1);
        assert_eq!(loaded.backdrop, Backdrop::Dimmed);
        assert_eq!(loaded.boards[0].marks.len(), 5);
        assert!(loaded.boards[0].marks[0].filled);
        assert_eq!(loaded.boards[1].marks.len(), 1);

        // Corrupt JSON recovers cleanly to default single board.
        fs::write(store.path(), b"{not valid json").unwrap();
        let (recovered, restored) = store.load();
        assert!(!restored);
        assert_eq!(recovered.boards.len(), 1);
        assert!(recovered.boards[0].marks.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn board_cap_and_removal_clamp_active_index() {
        let mut session = BoardSession::default();
        for _ in 1..MAX_BOARDS {
            assert!(session.add_board());
        }
        assert!(!session.add_board());
        assert_eq!(session.boards.len(), MAX_BOARDS);
        assert_eq!(session.active, MAX_BOARDS - 1);
        assert!(session.remove_board(MAX_BOARDS - 1));
        assert_eq!(session.active, MAX_BOARDS - 2);
        while session.boards.len() > 1 {
            assert!(session.remove_board(0));
        }
        assert!(!session.remove_board(0));
    }
}
