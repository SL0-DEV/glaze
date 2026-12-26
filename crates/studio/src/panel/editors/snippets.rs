//! The launcher's snippets: texts to paste, and to unfold while typing (docs/launcher.md, "Links
//! and snippets").

use glaze_bars::config::Snippet;
use glaze_bars::flyouts::unfold::LONGEST;
use serde_json::json;

use super::*;
use crate::docs::Op;
use crate::panel::SortList;

const PATH: &str = "/launcher/snippets";
/// The last snippet's place on the page.
const NEWEST: &str = "snippets-newest";

fn snippets(app: &App) -> Vec<Snippet> {
    app.get(DocId::Bars, PATH).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
}

/// Whether the snippet at `index` shows its fields.
pub fn open_key(index: usize) -> glaze_ui::controls::Key {
    key(("panel-snippet", index))
}

/// A snippet's text, the one setting with several lines.
pub fn is_text(id: &FieldId) -> bool {
    matches!(id, FieldId::Text(DocId::Bars, path) if path.starts_with(PATH) && path.ends_with("/text"))
}

/// Adds an empty one and opens it, with its name ready to be typed over.
pub fn add(app: &mut App) {
    let mut list = snippets(app);
    let name = (1..)
        .map(|n| if n == 1 { "New snippet".to_owned() } else { format!("New snippet {n}") })
        .find(|name| list.iter().all(|s| s.name != *name))
        .unwrap_or_default();
    let at = list.len();
    list.push(Snippet { name, text: String::new(), short: String::new() });
    let Ok(value) = serde_json::to_value(list) else { return };
    app.set(&Edit::new(DocId::Bars, PATH, "Add snippet"), value);
    app.nav.more.insert(open_key(at));
    app.focus_field(FieldId::Text(DocId::Bars, format!("{PATH}/{at}/name").into()));
    if let Some(name) = &app.field {
        name.field.select_all();
    }
    app.pending_reveal = Some(NEWEST);
}

pub fn intercept_set(app: &mut App, edit: &Edit, value: &Value) -> bool {
    let Some((at, field)) = (edit.doc == DocId::Bars)
        .then(|| edit.path.strip_prefix(PATH)?.strip_prefix('/')?.split_once('/'))
        .flatten()
        .and_then(|(at, field)| Some((at.parse::<usize>().ok()?, field)))
    else {
        return false;
    };
    let mut typed = value.as_str().unwrap_or_default().to_owned();
    if field == "short" {
        typed = typed.split_whitespace().flat_map(str::chars).take(LONGEST).collect();
    }
    let list = snippets(app);
    let mut others = list.iter().enumerate().filter(|(i, _)| *i != at).map(|(_, s)| s);
    let taken = !typed.is_empty()
        && others.any(|s| match field {
            "name" => s.name.eq_ignore_ascii_case(&typed),
            "short" => s.short.eq_ignore_ascii_case(&typed),
            _ => false,
        });
    if taken {
        app.toast("Another snippet has this already", None);
        return true;
    }
    if field == "name" && typed.is_empty() {
        return true;
    }
    let value = (field != "short" || !typed.is_empty()).then(|| json!(typed));
    app.apply("Snippet", vec![Op { doc: edit.doc, path: edit.path.to_string(), value }]);
    true
}

pub fn section(app: &App, b: &mut B, c: &mut Col) {
    let list = snippets(app);
    crate::ui::anchor(app, "start_snippets", c.view, c.y);
    group_action(b, c, "Snippets", "Add", Action::Panel(Command::AddSnippet), |b, c| {
        if list.is_empty() {
            notice(b, c, "Texts you use often. Pick one in the launcher, or type its short form in any program and it unfolds there.");
        }
        for (i, snippet) in list.iter().enumerate() {
            crate::ui::anchor(app, NEWEST, c.view, c.y);
            let line = snippet.text.lines().next().unwrap_or_default();
            let detail = [snippet.short.as_str(), line].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ");
            crate::panel::lists::row_detail(app, b, c, &SortList::Snippets, i, &snippet.name, &detail, false, None, None);
            if !app.is_open(open_key(i)) {
                continue;
            }
            let id = |field: &str| FieldId::Text(DocId::Bars, format!("{PATH}/{i}/{field}").into());
            super::field(app, b, c, id("name"), "Name", "Address", &snippet.name);
            super::field(app, b, c, id("short"), "Unfolds from", ";addr", &snippet.short);
            text_area(app, b, c, id("text"), "Text", "What it turns into", &snippet.text);
            notice(b, c, "{date}, {time} and {clipboard} are filled in. {cursor} is where typing goes on.");
        }
    });
}

/// A labelled field of a few lines; Enter starts a new one.
fn text_area(app: &App, b: &mut B, c: &mut Col, id: FieldId, label: &str, placeholder: &str, value: &str) {
    use glaze_ui::controls::Font;
    let caption = crate::panel::controls::font(b, 13.0, 400);
    let h = b.paragraph(c.x, c.y, c.w, label, &caption, height(b, 22.0), b.p.ink1);
    let r = Rect::new(c.x, c.y + h, c.w, height(b, 96.0));
    let live = app.field.as_ref().filter(|f| f.id == id);
    let k = crate::app::field_key(&id);
    b.field(k, r, None, "", value.is_empty() && live.is_none(), live.is_some(), label, Action::Field(id));
    b.stroke(r, b.control_radius(r), b.px(1.0), b.p.edge);
    let shown = live.and_then(|f| f.field.text().ok()).unwrap_or_else(|| value.to_owned());
    b.semantics(k, glaze_ui::Semantics::Text(shown.into()));
    let inner = Rect::new(r.left + b.px(12.0), r.top + b.px(7.0), r.width() - b.px(20.0), r.height() - b.px(14.0));
    if let Some(f) = live {
        f.field.set_rect(inner);
        b.list.ops.push(glaze_ui::Op::TextField { rect: inner, field: f.field.clone(), revision: f.field.revision() });
    } else {
        let style = b.font(Font::Body);
        b.list.ops.push(glaze_ui::Op::Clip { rect: inner });
        let (text, color) = if value.is_empty() { (placeholder, b.p.hint()) } else { (value, b.p.ink1) };
        b.paragraph(inner.left, inner.top, inner.width(), text, &style, height(b, 18.0), color);
        b.list.ops.push(glaze_ui::Op::Unclip);
    }
    c.y = r.bottom + b.px(10.0);
}
