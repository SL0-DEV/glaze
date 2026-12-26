//! Miller column view: ancestor columns on the left, the active folder in focus, and either
//! a child-folder column or a file preview in the rightmost column.
use crate::{
    app::{App, ITEM, LOOK_OPEN},
    model::{self, Entry},
    preview::Content,
    shell, tabs,
};
use anyhow::Result;
use glaze_ui::{icons::Icon, theme::Motion, *};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
    time::Instant,
};

pub const HIT_BASE: u32 = 3_000_000;

#[derive(Clone, Debug)]
pub struct ColumnData {
    pub entries: Arc<Vec<Entry>>,
    pub scroll: Scroll,
}

#[derive(Clone, Debug)]
pub enum ColumnAction {
    /// Clicked an item in an ancestor column: navigate into it (folder) or select in ancestor.
    Ancestor {
        folder_path: String,
        entry_path: String,
        directory: bool,
    },
    /// Clicked an item inside the right-hand child-folder preview column.
    Child {
        folder_path: String,
        entry_path: String,
        directory: bool,
    },
}

#[derive(Default)]
pub struct ColumnTrail {
    /// Cached folder listings by normalized lowercase path (bounded to 12 folders).
    pub cache: HashMap<String, ColumnData>,
    pub order: Vec<String>,
    pub requested: HashSet<String>,
    pub actions: Vec<ColumnAction>,
    pub column_rects: Vec<(String, Rect)>,
    /// When navigating Up (Left arrow) in Column view, re-select the folder we came from.
    pub pending_select: Option<String>,
}

fn norm(path: &str) -> String {
    let s = path.replace('/', "\\");
    if shell::drive_root(&s) {
        s.to_ascii_lowercase()
    } else {
        s.trim_end_matches('\\').to_ascii_lowercase()
    }
}

/// Ancestor directory chain from oldest visible ancestor up to (excluding) `path`.
pub fn ancestor_paths(path: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let mut cur = Path::new(path);
    while let Some(parent) = cur.parent() {
        let s = parent.to_string_lossy().into_owned();
        if s.is_empty() || s.eq_ignore_ascii_case(path) {
            break;
        }
        chain.push(s);
        cur = parent;
        if chain.len() >= 4 {
            break;
        }
    }
    chain.reverse();
    chain
}

impl ColumnTrail {
    /// Lists every folder again when it is next shown.
    pub fn forget(&mut self) {
        self.cache.clear();
        self.order.clear();
        self.requested.clear();
    }

    pub fn store(&mut self, path: &str, entries: Arc<Vec<Entry>>, motion: &Motion) {
        let key = norm(path);
        self.requested.remove(&key);
        if let Some(existing) = self.cache.get_mut(&key) {
            existing.entries = entries;
            return;
        }
        self.cache.insert(
            key.clone(),
            ColumnData {
                entries,
                scroll: Scroll::new(motion),
            },
        );
        self.order.retain(|k| k != &key);
        self.order.push(key);
        while self.order.len() > 12 {
            let old = self.order.remove(0);
            self.cache.remove(&old);
        }
    }

    pub fn get(&self, path: &str) -> Option<&ColumnData> {
        self.cache.get(&norm(path))
    }

    pub fn get_mut(&mut self, path: &str) -> Option<&mut ColumnData> {
        self.cache.get_mut(&norm(path))
    }

    pub fn action(&self, id: u32) -> Option<&ColumnAction> {
        self.actions.get(id.checked_sub(HIT_BASE)? as usize)
    }

    pub fn scroll_at(&mut self, point: Point, delta: i16, scale: f32) -> bool {
        let target = self
            .column_rects
            .iter()
            .find(|(_, r)| r.contains(point))
            .map(|(p, _)| p.clone());
        if let Some(path) = target
            && let Some(col) = self.get_mut(&path)
        {
            col.scroll.wheel(delta, scale, Instant::now());
            return true;
        }
        false
    }

    /// The scroll views of the folders beside the open one.
    pub fn scrolls(&mut self) -> impl Iterator<Item = &mut Scroll> {
        let shown: Vec<String> = self.column_rects.iter().map(|(path, _)| norm(path)).collect();
        self.cache
            .iter_mut()
            .filter(move |(path, _)| shown.contains(path))
            .map(|(_, column)| &mut column.scroll)
    }

    pub fn tick(&mut self) -> (bool, Option<Instant>) {
        let now = Instant::now();
        let mut moving = false;
        let mut next: Option<Instant> = None;
        for col in self.cache.values_mut() {
            let (m, n) = col.scroll.tick(now);
            moving |= m;
            if let Some(t) = n {
                next = Some(next.map_or(t, |cur| cur.min(t)));
            }
        }
        (moving, next)
    }
}

pub struct ColumnDrawOutput {
    pub viewport: Rect,
    pub rows: Vec<(usize, Rect)>,
    pub row_height: f32,
    pub edit: Option<Rect>,
    pub name: Option<(usize, Rect)>,
}

pub struct ColumnDrawInput<'a> {
    pub current_path: &'a str,
    pub filesystem: bool,
    pub shown: &'a [Entry],
    pub selection: &'a model::Selection,
    pub scroll: &'a mut Scroll,
    pub bring_focus: bool,
    pub sizes: &'a HashMap<String, model::Size>,
    pub sidebar: &'a [(String, String, Icon)],
    pub preview_content: Option<&'a Content>,
    pub indexed: bool,
    pub loading: bool,
    pub focus_visible: bool,
    pub renaming: Option<crate::view::Renaming<'a>>,
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    f: &mut Frame<'_>,
    trail: &mut ColumnTrail,
    p: ColumnDrawInput<'_>,
    area: Rect,
    now: Instant,
) -> ColumnDrawOutput {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let row_h = px(32.0);
    let current_path = p.current_path;

    let ancestors = if p.filesystem {
        ancestor_paths(current_path)
    } else {
        Vec::new()
    };

    // Fit ancestor columns + active column + right preview/child column cleanly.
    let min_col = px(200.0);
    let preview_min = px(250.0);
    let avail = area.width();
    let max_ancestors = if avail >= min_col * 3.0 + preview_min {
        2
    } else if avail >= min_col * 2.0 + preview_min {
        1
    } else {
        0
    };
    let visible_ancestors: Vec<String> = ancestors
        .iter()
        .rev()
        .take(max_ancestors)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    let dir_col_count = visible_ancestors.len() + 1;
    let col_w = if avail < px(520.0) {
        (avail * 0.52).floor()
    } else {
        px(230.0)
            .min(((avail - preview_min) / dir_col_count as f32).floor())
            .max(px(170.0))
    };

    trail.actions.clear();
    trail.column_rects.clear();
    let mut x = area.left;

    // 1. Ancestor columns on the left.
    for (anc_idx, anc_path) in visible_ancestors.iter().enumerate() {
        let col_rect = Rect::new(x, area.top, col_w, area.height());
        let child_target = visible_ancestors
            .get(anc_idx + 1)
            .map(String::as_str)
            .unwrap_or(current_path);
        let list_r = col_rect.inset(Insets::xy(px(6.0), px(6.0)));
        trail.column_rects.push((anc_path.clone(), list_r));

        let entries = trail.get(anc_path).map(|d| d.entries.clone());
        let scroll_ref = trail.get(anc_path).map(|d| d.scroll.clone());
        if let (Some(entries), Some(scroll)) = (entries, scroll_ref) {
            let offset = scroll.offset(now);
            f.scroll(list_r, &scroll, now, |f, origin| {
                for idx in model::visible_range(entries.len(), offset, list_r.height(), row_h) {
                    let entry = &entries[idx];
                    let r = Rect::new(
                        origin.x,
                        origin.y + idx as f32 * row_h,
                        list_r.width(),
                        row_h - px(2.0),
                    );
                    let selected = entry.path.eq_ignore_ascii_case(child_target);
                    let id = HIT_BASE + trail.actions.len() as u32;
                    trail.actions.push(ColumnAction::Ancestor {
                        folder_path: anc_path.clone(),
                        entry_path: entry.path.clone(),
                        directory: entry.directory,
                    });
                    if selected {
                        f.fill(r, px(6.0), c.fill);
                    }
                    f.wash(id, r, px(6.0), true);
                    draw_column_row(f, r, entry, p.sidebar, selected, false, true);
                    f.hit(
                        id,
                        r,
                        Role::ListBoxOption,
                        &entry.name,
                        true,
                        Some(selected),
                    );
                }
                entries.len() as f32 * row_h
            });
            if let Some(data) = trail.get_mut(anc_path) {
                // Where its bar lies is known only now.
                data.scroll = scroll;
            }
        } else {
            let center = list_r.place(list_r.width(), px(64.0), Align::Center, Align::Center);
            f.empty(center, None, "Loading…", None);
        }
        x += col_w;
        f.separator_v(area.top, area.bottom, x);
        x += px(1.0);
    }

    // 2. Active column (uses app.shown, app.selection, app.scroll, and ITEM + index hits).
    let active_col = Rect::new(x, area.top, col_w, area.height());
    let viewport = active_col.inset(Insets::xy(px(6.0), px(6.0)));
    let mut rows = Vec::new();
    let (mut edit, mut chosen) = (None, None);
    let count = p.shown.len();
    p.scroll.set_extent(count as f32 * row_h, viewport.height());
    if p.bring_focus
        && let Some(index) = p.selection.focus
    {
        let top = index as f32 * row_h;
        crate::view::bring(p.scroll, (top, top + row_h), viewport.height(), now);
    }
    let offset = p.scroll.offset(now);
    if p.shown.is_empty() {
        let center = viewport.place(viewport.width(), px(96.0), Align::Center, Align::Center);
        f.empty(
            center,
            Some(Icon::Folder),
            if p.loading {
                "Opening…"
            } else {
                "Empty folder"
            },
            None,
        );
    }
    f.scroll(viewport, p.scroll, now, |f, origin| {
        for idx in model::visible_range(count, offset, viewport.height(), row_h) {
            let entry = &p.shown[idx];
            let r = Rect::new(
                origin.x,
                origin.y + idx as f32 * row_h,
                viewport.width(),
                row_h - px(2.0),
            );
            rows.push((idx, r.intersect(viewport)));
            let id = ITEM + idx as u32;
            let selected = p.selection.items.contains(&idx);
            if selected {
                f.fill(r, px(6.0), c.accent_wash);
            }
            f.wash(id, r, px(6.0), true);
            if p.selection.focus == Some(idx) && p.focus_visible {
                f.focus_ring(id, r.inflate(-px(3.0)), px(4.0));
            }
            let renaming = p.renaming.as_ref().filter(|naming| naming.path == entry.path);
            draw_column_row(f, r, entry, p.sidebar, selected, true, renaming.is_none());
            f.hit(
                id,
                r,
                Role::ListBoxOption,
                &entry.name,
                true,
                Some(selected),
            );
            let mut name = r.inset(Insets::xy(px(8.0), 0.0));
            name.left += px(28.0);
            if selected && p.selection.items.len() == 1 {
                let width = f.text.measure(&entry.name, &f.font(TextRole::Headline)).0;
                chosen = Some((idx, Rect { right: name.right.min(name.left + width), ..name }));
            }
            if let Some(naming) = renaming {
                edit = Some(crate::view::rename_field(f, naming.field, name, false, r.inset(Insets::xy(px(3.0), 0.0))));
            }
        }
        count as f32 * row_h
    });
    x += col_w;
    f.separator_v(area.top, area.bottom, x);
    x += px(1.0);

    // 3. Last column: either selected folder's children or selected file's rich preview.
    let last_col = Rect::new(x, area.top, (area.right - x).max(0.0), area.height());
    let focused = p
        .selection
        .focus
        .or_else(|| p.selection.items.first().copied())
        .and_then(|i| p.shown.get(i))
        .cloned();
    if let Some(entry) = focused {
        if entry.directory {
            let list_r = last_col.inset(Insets::xy(px(6.0), px(6.0)));
            trail.column_rects.push((entry.path.clone(), list_r));
            let entries = trail.get(&entry.path).map(|d| d.entries.clone());
            let scroll_ref = trail.get(&entry.path).map(|d| d.scroll.clone());
            if let (Some(entries), Some(scroll)) = (entries, scroll_ref) {
                if entries.is_empty() {
                    let center =
                        list_r.place(list_r.width(), px(96.0), Align::Center, Align::Center);
                    f.empty(center, Some(Icon::Folder), "This folder is empty", None);
                } else {
                    let offset = scroll.offset(now);
                    f.scroll(list_r, &scroll, now, |f, origin| {
                        for idx in
                            model::visible_range(entries.len(), offset, list_r.height(), row_h)
                        {
                            let child = &entries[idx];
                            let r = Rect::new(
                                origin.x,
                                origin.y + idx as f32 * row_h,
                                list_r.width(),
                                row_h - px(2.0),
                            );
                            let id = HIT_BASE + trail.actions.len() as u32;
                            trail.actions.push(ColumnAction::Child {
                                folder_path: entry.path.clone(),
                                entry_path: child.path.clone(),
                                directory: child.directory,
                            });
                            f.wash(id, r, px(6.0), true);
                            draw_column_row(f, r, child, p.sidebar, false, false, true);
                            f.hit(id, r, Role::ListBoxOption, &child.name, true, Some(false));
                        }
                        entries.len() as f32 * row_h
                    });
                    if let Some(data) = trail.get_mut(&entry.path) {
                        data.scroll = scroll;
                    }
                }
            } else {
                let center = list_r.place(list_r.width(), px(84.0), Align::Center, Align::Center);
                f.empty(center, Some(Icon::Folder), "Loading folder…", None);
            }
        } else {
            draw_file_preview_column(f, &p, &entry, last_col);
        }
    } else {
        let center = last_col.place(last_col.width(), px(96.0), Align::Center, Align::Center);
        f.empty(
            center,
            Some(Icon::Folder),
            &format!(
                "{} item{}",
                glaze_app::parts::count(p.shown.len()),
                if p.shown.len() == 1 { "" } else { "s" }
            ),
            Some("Select a file to preview or a folder to browse inside."),
        );
    }

    ColumnDrawOutput {
        viewport,
        rows,
        row_height: row_h,
        edit,
        name: chosen,
    }
}

fn draw_column_row(
    f: &mut Frame<'_>,
    r: Rect,
    entry: &Entry,
    sidebar: &[(String, String, Icon)],
    selected: bool,
    active_col: bool,
    named: bool,
) {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let inner = r.inset(Insets::xy(px(8.0), 0.0));
    let (icon_r, rest) = inner.take_left(px(20.0), px(8.0));
    let (chev_r, label_r) = if entry.directory {
        rest.take_right(px(14.0), px(4.0))
    } else {
        (Rect::default(), rest)
    };
    if entry.directory {
        let icon = tabs::identity(&entry.path, sidebar).0;
        let tint = if selected && active_col {
            c.accent
        } else if icon == Icon::Folder {
            Rgba::rgb8(
                if f.theme.dark() {
                    [255, 200, 87]
                } else {
                    [182, 108, 0]
                },
                1.0,
            )
        } else {
            c.secondary
        };
        f.icon(icon_r, icon, 16.0, tint);
        f.icon(chev_r, Icon::ChevronRight, 12.0, c.tertiary);
    } else {
        f.icon(icon_r, Icon::File, 16.0, c.secondary);
    }
    let ink = if entry.hidden { c.secondary } else { c.label };
    if !named {
        return;
    }
    f.text_in(
        label_r,
        &entry.name,
        if selected && active_col {
            TextRole::Headline
        } else {
            TextRole::Callout
        },
        ink,
        Align::Start,
    );
}

fn draw_file_preview_column(f: &mut Frame<'_>, p: &ColumnDrawInput<'_>, entry: &Entry, area: Rect) {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let inner = area.inset(Insets::all(px(18.0)));
    let stage_h = (inner.height() * 0.44).clamp(px(120.0), px(260.0));
    let (stage, meta) = inner.take_top(stage_h, px(14.0));
    f.fill(stage, px(10.0), c.well);
    let stage_in = stage.inset(Insets::all(px(12.0)));
    match p.preview_content {
        Some(Content::Image(image)) => {
            let scale = (stage_in.width() / image.width as f32)
                .min(stage_in.height() / image.height as f32)
                .min(1.0);
            let rect = stage_in.place(
                (image.width as f32 * scale).round().max(1.0),
                (image.height as f32 * scale).round().max(1.0),
                Align::Center,
                Align::Center,
            );
            f.push(Op::Image {
                rect,
                image: image.clone(),
                opacity: 1.0,
                source: None,
            });
        }
        Some(Content::Text { lines, .. }) => {
            let style = TextStyle::new("Cascadia Mono", px(11.0));
            let lh = px(17.0);
            let max_lines = (stage_in.height() / lh).floor() as usize;
            for (i, line) in lines.iter().take(max_lines).enumerate() {
                let r = Rect::new(
                    stage_in.left,
                    stage_in.top + i as f32 * lh,
                    stage_in.width(),
                    lh,
                );
                let fit = f.text.fit(line, &style, r.width());
                f.push(Op::Text {
                    rect: r,
                    text: fit,
                    style: style.clone(),
                    color: c.label,
                });
            }
        }
        _ => {
            f.icon(stage_in, Icon::File, 44.0, c.tertiary);
        }
    }

    let (title_r, meta) = meta.take_top(px(26.0), px(4.0));
    f.text_in(
        title_r,
        &entry.name,
        TextRole::Headline,
        c.label,
        Align::Start,
    );
    let size = model::Size::resolve(entry.size, p.sizes.get(&entry.path).copied(), p.indexed);
    let sub = match size {
        Some(sz) => format!("{}  ·  {}", entry.kind, sz.label()),
        None => entry.kind.clone(),
    };
    let (sub_r, meta) = meta.take_top(px(22.0), px(12.0));
    f.text_in(sub_r, &sub, TextRole::Callout, c.secondary, Align::Start);

    let (_, meta) = meta.take_top(px(4.0), 0.0);
    let modified = shell::modified_label(entry.modified);
    let size_text = size.map(model::Size::label).unwrap_or_else(|| "—".into());
    let mut y = meta.top;
    for (k, v) in [
        ("Kind", entry.kind.as_str()),
        ("Size", size_text.as_str()),
        (
            "Modified",
            if modified.is_empty() {
                "—"
            } else {
                modified.as_str()
            },
        ),
    ] {
        let row = Rect::new(meta.left, y, meta.width(), px(24.0));
        if row.bottom > meta.bottom - px(40.0) {
            break;
        }
        f.text_in(row, k, TextRole::Footnote, c.tertiary, Align::Start);
        f.text_in(row, v, TextRole::Footnote, c.secondary, Align::End);
        y += px(24.0);
    }
    if meta.bottom - y >= px(40.0) {
        let btn = Rect::new(
            meta.left,
            y + px(12.0),
            px(124.0).min(meta.width()),
            px(32.0),
        );
        f.button(LOOK_OPEN, btn, "Quick look", None, ButtonKind::Gray, true);
    }
}

impl App {
    /// Ensure ancestor and selected child folders needed by Column view are loaded asynchronously.
    pub fn sync_columns(&mut self) {
        if !self.columns_open() {
            return;
        }
        let Some(loc) = self.location.as_ref().filter(|l| l.filesystem) else {
            return;
        };
        let sort = self.sort;
        let current_path = loc.path.clone();
        // Always keep current folder cached in the trail so drilling down is instant.
        if !self.loading && !self.shown.is_empty() {
            self.columns
                .store(&current_path, self.shown.clone(), &self.theme.motion);
        }
        let mut wanted = ancestor_paths(&current_path);
        if let Some(entry) = self
            .selection
            .focus
            .or_else(|| self.selection.items.first().copied())
            .and_then(|i| self.shown.get(i))
            .filter(|e| e.directory && Path::new(&e.path).is_absolute())
        {
            wanted.push(entry.path.clone());
        }
        for path in wanted {
            let key = norm(&path);
            if !self.columns.cache.contains_key(&key) && !self.columns.requested.contains(&key) {
                self.backend.column_folder(path, sort);
                self.columns.requested.insert(key);
            }
        }
    }

    pub fn column_hit(&mut self, id: u32) -> Result<bool> {
        let Some(action) = self.columns.action(id).cloned() else {
            return Ok(false);
        };
        match action {
            ColumnAction::Ancestor {
                folder_path,
                entry_path,
                directory,
            } => {
                if directory {
                    self.navigate(entry_path, true)?;
                } else {
                    self.columns.pending_select = Some(entry_path);
                    self.navigate(folder_path, true)?;
                }
            }
            ColumnAction::Child {
                folder_path,
                entry_path,
                directory,
            } => {
                if directory {
                    self.navigate(entry_path, true)?;
                } else {
                    self.columns.pending_select = Some(entry_path);
                    self.navigate(folder_path, true)?;
                }
            }
        }
        Ok(true)
    }

    pub fn column_arrow(&mut self, key: u16) -> Result<bool> {
        if !self.columns_open() {
            return Ok(false);
        }
        match key {
            // Left: go up to parent folder and highlight the folder we came from.
            0x25 => {
                if let Some(loc) = &self.location
                    && let Some(parent) = loc.parent.clone()
                {
                    self.columns.pending_select = Some(loc.path.clone());
                    self.navigate(parent, true)?;
                    return Ok(true);
                }
            }
            // Right: if a directory is selected, enter it and focus its first item.
            0x27 => {
                let target = self
                    .selection
                    .focus
                    .or_else(|| self.selection.items.first().copied())
                    .and_then(|i| self.shown.get(i))
                    .filter(|e| e.directory)
                    .map(|e| e.path.clone());
                if let Some(path) = target {
                    self.navigate(path, true)?;
                    return Ok(true);
                }
            }
            _ => {}
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancestor_paths_orders_outer_to_inner_and_bounds_depth() {
        assert_eq!(
            ancestor_paths(r"C:\Users\Alex\Projects\Studio\Clips"),
            vec![
                r"C:\Users",
                r"C:\Users\Alex",
                r"C:\Users\Alex\Projects",
                r"C:\Users\Alex\Projects\Studio",
            ]
        );
        assert_eq!(ancestor_paths(r"C:\Work"), vec![r"C:\"]);
        assert!(ancestor_paths(r"C:\").is_empty());
    }

    #[test]
    fn column_trail_cache_is_bounded_and_case_insensitive() {
        let motion = Motion::liquid();
        let mut trail = ColumnTrail::default();
        for i in 0..20 {
            trail.store(&format!(r"C:\Dir{i}"), Arc::default(), &motion);
        }
        assert_eq!(trail.cache.len(), 12);
        assert!(trail.get(r"c:\dir19").is_some());
        assert!(trail.get(r"C:\Dir0").is_none());
    }
}
