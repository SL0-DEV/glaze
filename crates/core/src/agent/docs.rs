//! Document definitions, real owning parser integration, effective-state views, and read-only
//! environment discovery (displays, themes, built-in widget catalog).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, bail, ensure};
use glaze_widgets::layout::{Grid, GridSpec, Layout, RectF, VERSION as WIDGETS_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agent::privacy::redact_document;
use crate::agent::store::{AgentPaths, sha256_hex};

/// Maximum config/bars/widgets document size read or written by `glaze-ctl` (1 MiB).
pub const MAX_DOC_FILE_BYTES: usize = 1024 * 1024;
/// Maximum `integrations.json` size (matches `glaze_integrations::config::Config::parse`).
pub const MAX_INTEGRATIONS_BYTES: usize = 256 * 1024;

/// Managed Glaze JSON configuration documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocId {
    Config,
    Bars,
    Widgets,
    Integrations,
}

impl DocId {
    pub const ALL: [DocId; 4] = [
        DocId::Config,
        DocId::Bars,
        DocId::Widgets,
        DocId::Integrations,
    ];

    pub fn parse_name(name: &str) -> Option<Self> {
        match name {
            "config" | "config.json" => Some(Self::Config),
            "bars" | "bars.json" => Some(Self::Bars),
            "widgets" | "widgets.json" => Some(Self::Widgets),
            "integrations" | "integrations.json" => Some(Self::Integrations),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Bars => "bars",
            Self::Widgets => "widgets",
            Self::Integrations => "integrations",
        }
    }

    pub const fn filename(self) -> &'static str {
        match self {
            Self::Config => "config.json",
            Self::Bars => glaze_bars::config::FILE,
            Self::Widgets => "widgets.json",
            Self::Integrations => "integrations.json",
        }
    }

    pub const fn max_bytes(self) -> usize {
        match self {
            Self::Integrations => MAX_INTEGRATIONS_BYTES,
            _ => MAX_DOC_FILE_BYTES,
        }
    }

    /// Initial raw JSON object used when patching a document that does not yet exist on disk.
    pub fn initial_absent_raw(self) -> Value {
        match self {
            Self::Bars => serde_json::json!({ "version": 1 }),
            Self::Widgets => serde_json::json!({ "version": WIDGETS_VERSION }),
            Self::Config | Self::Integrations => Value::Object(Map::new()),
        }
    }

    /// Default JSON text used when inspecting/validating a missing file.
    pub const fn absent_default_json(self) -> &'static str {
        match self {
            Self::Bars => r#"{ "version": 1 }"#,
            _ => "{}",
        }
    }
}

/// Classification of a document on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocStatus {
    Valid,
    AbsentDefaults,
    NewerFormat,
    Malformed,
    InvalidInstances,
    Unavailable,
}

/// Result of parsing `text` with the real owning parser for `doc`.
#[derive(Debug, Clone)]
pub struct ParsedDocument {
    pub raw: Value,
    pub effective: Value,
    pub warnings: Vec<String>,
}

/// Parses and validates `text` using the real owning crate parser for `doc`.
///
/// Rejects oversized documents, non-object JSON roots, future schema versions, unknown fields,
/// invalid widget instance/widget IDs, and blank theme names.
pub fn parse_owned(doc: DocId, text: &str) -> Result<ParsedDocument> {
    ensure!(
        text.len() <= doc.max_bytes(),
        "{} exceeds maximum supported size of {} bytes",
        doc.filename(),
        doc.max_bytes()
    );
    let raw: Value = serde_json::from_str(text)?;
    ensure!(
        raw.is_object(),
        "{} must contain a JSON object",
        doc.filename()
    );

    let supported_version = match doc {
        DocId::Widgets => u64::from(WIDGETS_VERSION),
        _ => 1,
    };
    if let Some(version) = raw.get("version").and_then(Value::as_u64)
        && version > supported_version
    {
        bail!(
            "{} uses newer schema version {version} (this glaze-ctl supports up to {supported_version})",
            doc.filename()
        );
    }

    let mut warnings = Vec::new();
    let effective = match doc {
        DocId::Config => {
            let config = glaze_config::Config::parse(text)?;
            ensure!(
                !config.theme.trim().is_empty() && !config.theme.chars().any(|c| c.is_control()),
                "config.theme must be a non-empty theme name or path without control characters"
            );
            serde_json::to_value(&config)?
        }
        DocId::Bars => {
            let config = glaze_bars::BarsConfig::parse(text)?;
            let mut effective = serde_json::to_value(&config)?;
            let raw_map = raw.as_object().expect("checked object");
            let layered = glaze_bars::presets::layered(raw_map)?;
            glaze_bars::presets::merge(&mut effective, &layered);
            effective
        }
        DocId::Widgets => {
            if let Some(newer) = glaze_widgets::layout::newer_version(text) {
                bail!(
                    "widgets.json uses newer layout version {newer} (supported up to {WIDGETS_VERSION})"
                );
            }
            let invalid = glaze_widgets::layout::invalid_instances(text);
            if !invalid.is_empty() {
                bail!(
                    "widgets.json contains invalid instance or widget ids: {}",
                    invalid.join(", ")
                );
            }
            let layout = Layout::parse(text)?;
            if layout.version < WIDGETS_VERSION {
                warnings.push(format!(
                    "widgets.json is layout version {}; Glaze shell upgrades it to version {WIDGETS_VERSION} on load",
                    layout.version
                ));
            }
            serde_json::to_value(&layout)?
        }
        DocId::Integrations => {
            let config = glaze_integrations::config::Config::parse(text)?;
            serde_json::to_value(&config)?
        }
    };

    Ok(ParsedDocument {
        raw,
        effective,
        warnings,
    })
}

/// Classifies a parse failure into `NewerFormat`, `InvalidInstances`, or `Malformed`.
pub fn classify_parse_error(
    doc: DocId,
    text: &str,
    err: &anyhow::Error,
) -> (DocStatus, Option<usize>) {
    if doc == DocId::Widgets && !glaze_widgets::layout::invalid_instances(text).is_empty() {
        return (DocStatus::InvalidInstances, None);
    }
    let supported_version = match doc {
        DocId::Widgets => u64::from(WIDGETS_VERSION),
        _ => 1,
    };
    let future_version = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("version").and_then(Value::as_u64))
        .is_some_and(|v| v > supported_version);
    let unknown_schema = err.chain().any(|cause| {
        let msg = cause.to_string();
        msg.contains("unknown field")
            || msg.contains("unknown variant")
            || msg.contains("newer schema version")
            || msg.contains("newer layout version")
    });
    if future_version || unknown_schema {
        return (DocStatus::NewerFormat, None);
    }
    let line = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<serde_json::Error>())
        .map(|e| e.line().max(1));
    (DocStatus::Malformed, line)
}

/// Public inspection report for one document.
#[derive(Debug, Clone, Serialize)]
pub struct DocReport {
    pub doc: DocId,
    pub file: &'static str,
    pub exists: bool,
    pub valid: bool,
    pub status: DocStatus,
    pub sha256: Option<String>,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_effective: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub redacted_paths: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_line: Option<usize>,
}

/// Options controlling what `inspect_doc` includes.
#[derive(Debug, Clone, Default)]
pub struct InspectOptions {
    pub include_raw: bool,
    pub include_effective: bool,
    pub include_private: bool,
    pub monitor: Option<String>,
}

/// Reads and inspects one document on disk without modifying anything.
pub fn inspect_doc(paths: &AgentPaths, doc: DocId, opts: &InspectOptions) -> DocReport {
    let path = paths.doc_path(doc);
    let bytes = match std::fs::read(&path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return DocReport {
                doc,
                file: doc.filename(),
                exists: true,
                valid: false,
                status: DocStatus::Unavailable,
                sha256: None,
                bytes: 0,
                raw: None,
                effective: None,
                monitor_effective: None,
                redacted_paths: Vec::new(),
                warnings: Vec::new(),
                error: Some(format!("cannot read {}: {e}", doc.filename())),
                error_line: None,
            };
        }
    };

    let Some(bytes) = bytes else {
        let parsed = parse_owned(doc, doc.absent_default_json())
            .expect("absent default document must parse");
        let (raw, mut redacted_paths) = if opts.include_raw {
            let (val, red) = redact_document(doc, &Value::Object(Map::new()), opts.include_private);
            (Some(val), red)
        } else {
            (None, Vec::new())
        };
        let effective = if opts.include_effective {
            let (val, red) = redact_document(doc, &parsed.effective, opts.include_private);
            redacted_paths.extend(red);
            Some(val)
        } else {
            None
        };
        let monitor_effective =
            resolve_monitor_bars(doc, doc.absent_default_json(), opts, &mut redacted_paths);
        redacted_paths.sort();
        redacted_paths.dedup();
        return DocReport {
            doc,
            file: doc.filename(),
            exists: false,
            valid: true,
            status: DocStatus::AbsentDefaults,
            sha256: None,
            bytes: 0,
            raw,
            effective,
            monitor_effective,
            redacted_paths,
            warnings: parsed.warnings,
            error: None,
            error_line: None,
        };
    };

    let sha256 = Some(sha256_hex(&bytes));
    let byte_len = bytes.len() as u64;
    let text = match std::str::from_utf8(&bytes) {
        Ok(t) => t,
        Err(_) => {
            return DocReport {
                doc,
                file: doc.filename(),
                exists: true,
                valid: false,
                status: DocStatus::Malformed,
                sha256,
                bytes: byte_len,
                raw: None,
                effective: None,
                monitor_effective: None,
                redacted_paths: Vec::new(),
                warnings: Vec::new(),
                error: Some(format!("{} is not valid UTF-8", doc.filename())),
                error_line: None,
            };
        }
    };

    match parse_owned(doc, text) {
        Ok(mut parsed) => {
            if doc == DocId::Config
                && let Some(theme_name) = parsed.effective.get("theme").and_then(Value::as_str)
                && !theme_exists(paths, theme_name)
            {
                parsed.warnings.push(format!(
                    "configured theme {theme_name:?} was not found in discovered theme directories"
                ));
            }
            let mut redacted_paths = Vec::new();
            let raw = if opts.include_raw {
                let (val, red) = redact_document(doc, &parsed.raw, opts.include_private);
                redacted_paths.extend(red);
                Some(val)
            } else {
                None
            };
            let effective = if opts.include_effective {
                let (val, red) = redact_document(doc, &parsed.effective, opts.include_private);
                redacted_paths.extend(red);
                Some(val)
            } else {
                None
            };
            let monitor_effective = resolve_monitor_bars(doc, text, opts, &mut redacted_paths);
            redacted_paths.sort();
            redacted_paths.dedup();
            DocReport {
                doc,
                file: doc.filename(),
                exists: true,
                valid: true,
                status: DocStatus::Valid,
                sha256,
                bytes: byte_len,
                raw,
                effective,
                monitor_effective,
                redacted_paths,
                warnings: parsed.warnings,
                error: None,
                error_line: None,
            }
        }
        Err(err) => {
            let (status, error_line) = classify_parse_error(doc, text, &err);
            DocReport {
                doc,
                file: doc.filename(),
                exists: true,
                valid: false,
                status,
                sha256,
                bytes: byte_len,
                raw: None,
                effective: None,
                monitor_effective: None,
                redacted_paths: Vec::new(),
                warnings: Vec::new(),
                error: Some(format!("{err:#}")),
                error_line,
            }
        }
    }
}

fn resolve_monitor_bars(
    doc: DocId,
    text: &str,
    opts: &InspectOptions,
    redacted_paths: &mut Vec<String>,
) -> Option<Value> {
    if doc != DocId::Bars || !opts.include_effective {
        return None;
    }
    let monitor = opts.monitor.as_deref()?;
    let config = glaze_bars::BarsConfig::parse(text).ok()?;
    let is_primary = monitor.eq_ignore_ascii_case("primary")
        || glaze_desktop::monitor_infos()
            .into_iter()
            .any(|m| m.primary && same_monitor_name(&m.device, monitor));
    let resolved = config.for_monitor(monitor, is_primary).ok()?;
    let value = serde_json::to_value(&resolved).ok()?;
    let (sanitized, red) = redact_document(DocId::Bars, &value, opts.include_private);
    redacted_paths.extend(red);
    Some(sanitized)
}

pub(super) fn same_monitor_name(a: &str, b: &str) -> bool {
    let bare = |name: &str| {
        name.strip_prefix(r"\\.\")
            .unwrap_or(name)
            .to_ascii_uppercase()
    };
    bare(a) == bare(b)
}

/// Checks whether a theme name resolves in the profile's user themes folder or bundled themes.
pub fn theme_exists(paths: &AgentPaths, name: &str) -> bool {
    let user_dir = paths.user_themes_dir();
    if user_dir.join(name).join(glaze_theme::MANIFEST).is_file() {
        return true;
    }
    let direct = Path::new(name);
    if direct.is_absolute() && direct.join(glaze_theme::MANIFEST).is_file() {
        return true;
    }
    if !paths.isolated && glaze_theme::locate(Some(name)).is_ok() {
        return true;
    }
    bundled_themes_dir().is_some_and(|dir| {
        dir.join(name).join(glaze_theme::MANIFEST).is_file()
            || dir
                .join(glaze_theme::EXAMPLES_DIR)
                .join(name)
                .join(glaze_theme::MANIFEST)
                .is_file()
    })
}

fn bundled_themes_dir() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().and_then(|exe| {
        exe.ancestors()
            .skip(1)
            .map(|dir| dir.join("themes"))
            .find(|dir| dir.is_dir())
    })
}

/// Privacy-safe display summary (no hardware EDID or PnP device paths).
#[derive(Debug, Clone, Serialize)]
pub struct DisplaySummary {
    pub device: String,
    pub primary: bool,
    pub dpi: u32,
    pub scale: f64,
    pub rect: RectSummary,
    pub work: RectSummary,
    pub widget_grid: GridSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct RectSummary {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct GridSummary {
    pub cols: u32,
    pub rows: u32,
    pub cell_dip: [f64; 2],
    pub gap_dip: f64,
}

/// Reads currently attached Windows displays and computes each display's widget grid.
pub fn inspect_displays(grid_spec: &GridSpec) -> Vec<DisplaySummary> {
    let icon_cell = glaze_widgets::layout::icon_cell();
    glaze_desktop::monitor_infos()
        .into_iter()
        .map(|m| {
            let scale = f64::from(m.dpi.max(96)) / 96.0;
            let work_dip = RectF {
                x: f64::from(m.work.x) / scale,
                y: f64::from(m.work.y) / scale,
                width: f64::from(m.work.width.max(1)) / scale,
                height: f64::from(m.work.height.max(1)) / scale,
            };
            let grid = Grid::new(grid_spec, icon_cell, work_dip);
            DisplaySummary {
                device: m.device,
                primary: m.primary,
                dpi: m.dpi,
                scale: (scale * 100.0).round() / 100.0,
                rect: RectSummary {
                    x: m.rect.x,
                    y: m.rect.y,
                    width: m.rect.width,
                    height: m.rect.height,
                },
                work: RectSummary {
                    x: m.work.x,
                    y: m.work.y,
                    width: m.work.width,
                    height: m.work.height,
                },
                widget_grid: GridSummary {
                    cols: grid.cols,
                    rows: grid.rows,
                    cell_dip: [
                        (grid.cell[0] * 100.0).round() / 100.0,
                        (grid.cell[1] * 100.0).round() / 100.0,
                    ],
                    gap_dip: grid.gap,
                },
            }
        })
        .collect()
}

/// Privacy-safe theme summary (exposes logical IDs and sources, never absolute user profile paths).
#[derive(Debug, Clone, Serialize)]
pub struct ThemeSummary {
    pub id: String,
    pub name: String,
    pub wallpaper_kind: &'static str,
    pub source: &'static str,
    pub hidden: bool,
    pub active: bool,
}

/// Discovers themes under the profile's user themes folder and bundled themes.
pub fn inspect_themes(paths: &AgentPaths, active_theme: &str) -> Vec<ThemeSummary> {
    let mut by_id: BTreeMap<String, ThemeSummary> = BTreeMap::new();

    // User themes take precedence over bundled themes with the same ID.
    let user_dir = paths.user_themes_dir();
    if user_dir.is_dir() {
        scan_theme_root(&user_dir, "user", active_theme, &mut by_id);
    }

    if let Some(bundled) = bundled_themes_dir() {
        scan_theme_root(&bundled, "bundled", active_theme, &mut by_id);
        let examples = bundled.join(glaze_theme::EXAMPLES_DIR);
        if examples.is_dir() {
            scan_theme_root(&examples, "bundled-example", active_theme, &mut by_id);
        }
    }

    by_id.into_values().collect()
}

fn scan_theme_root(
    root: &Path,
    source: &'static str,
    active_theme: &str,
    out: &mut BTreeMap<String, ThemeSummary>,
) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() || !dir.join(glaze_theme::MANIFEST).is_file() {
            continue;
        }
        let Some(id) = dir.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            continue;
        };
        if out.contains_key(&id) {
            continue;
        }
        if let Ok(loaded) = glaze_theme::LoadedTheme::load(&dir) {
            let wallpaper_kind = match loaded.theme.wallpaper {
                glaze_theme::Wallpaper::Shader(_) => "shader",
                glaze_theme::Wallpaper::Image(_) => "image",
                glaze_theme::Wallpaper::Slideshow(_) => "slideshow",
                glaze_theme::Wallpaper::Video(_) => "video",
                glaze_theme::Wallpaper::Scene(_) => "scene",
                glaze_theme::Wallpaper::Web(_) => "web",
                glaze_theme::Wallpaper::App(_) => "app",
                glaze_theme::Wallpaper::Stack(_) => "stack",
            };
            let active = active_theme.eq_ignore_ascii_case(&id);
            out.insert(
                id.clone(),
                ThemeSummary {
                    id,
                    name: loaded.theme.name,
                    wallpaper_kind,
                    source,
                    hidden: loaded.theme.hidden,
                    active,
                },
            );
        }
    }
}

/// Summary of one built-in widget manifest for agent discovery.
#[derive(Debug, Clone, Serialize)]
pub struct WidgetCatalogEntry {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub default_size: [u32; 2],
    pub min_size: [u32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_size: Option<[u32; 2]>,
    pub resizable: bool,
    pub preset: glaze_widgets::manifest::Preset,
    pub instances: glaze_widgets::manifest::InstanceRule,
    pub setting_keys: Vec<String>,
}

/// Lists built-in widget schemas compiled into `glaze-widgets`.
pub fn inspect_widgets_catalog() -> Vec<WidgetCatalogEntry> {
    let registry = glaze_widgets::registry::builtins();
    registry
        .widgets
        .into_iter()
        .map(|(id, installed)| {
            let m = installed.manifest;
            WidgetCatalogEntry {
                id,
                name: m.name,
                category: m.category,
                default_size: m.size.default,
                min_size: m.size.min,
                max_size: m.size.max,
                resizable: m.resizable,
                preset: m.preset,
                instances: m.instances,
                setting_keys: m.settings.iter().map(|s| s.key().to_owned()).collect(),
            }
        })
        .collect()
}

/// Loads the current `GridSpec` from `widgets.json`, falling back to defaults if missing/invalid.
pub fn current_grid_spec(paths: &AgentPaths) -> GridSpec {
    let path = paths.doc_path(DocId::Widgets);
    Layout::load(&path).map(|l| l.grid).unwrap_or_default()
}
