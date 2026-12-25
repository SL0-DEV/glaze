//! The network page's VPN rows (`glaze_bars::flyouts::vpn`).
use crate::{app::App, ui};
pub use glaze_bars::flyouts::vpn::{Profile, change, read};
use serde_json::{Value, json};
use windows::Win32::Foundation::HWND;

/// A connection as the person's own agents see it.
pub fn setting(profile: &Profile) -> Value {
    json!({"id":profile.id, "name":profile.label(), "page":"Network", "value":profile.connected,
        "choices":if profile.can_change { vec![true, false] } else { vec![] }})
}

pub fn group(app: &App, profiles: Option<&[Profile]>) -> Option<ui::V> {
    let mut rows = Vec::new();
    if let Some(profiles) = profiles {
        for profile in profiles {
            let shown = profile.clone();
            let row = ui::Row::new(shown.label()).key(shown.id.clone())
                .detail(if shown.connected { "Connected" } else { "Not connected" });
            rows.push(if !shown.can_change {
                row.button(app, "Open in Windows", |app| app.windows_page("network-vpn"))
            } else if shown.connected {
                row.button(app, "Disconnect", move |app| {
                    let profile = shown.clone();
                    app.change(profile.id.clone(), move || change(&profile, false, HWND::default()));
                })
            } else {
                row.button(app, "Connect", move |app| {
                    let (profile, handle) = (shown.clone(), app.handle.clone());
                    app.window.modal(move |owner| {
                        let result = change(&profile, true, owner);
                        handle.send(Box::new(move |app| {
                            if let Err(e) = result { app.fail(&e); }
                            app.load();
                        }));
                    });
                })
            });
        }
    }
    rows.push(ui::Row::new("Add or manage a VPN").key("VPN")
        .link(app, glaze_app::glaze_ui::icons::Icon::External, |app| app.windows_page("network-vpn")));
    ui::group("VPN", rows)
}
