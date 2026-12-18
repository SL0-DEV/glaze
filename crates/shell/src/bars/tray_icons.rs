//! Monochrome kit icons for well-known Windows system tray icons, shared by the bars and the
//! tray overflow flyout. Icons are matched strictly by notify-icon GUID, owning executable name,
//! or Explorer icon ID — never by localized tooltip text — and state-bearing icons (Windows
//! Security, OneDrive, Windows Update) inspect their original bitmap for amber/red alert badges.

use glaze_bars::tray_data::TrayItem;
use glaze_ui::icons::{Icon, IconPath};
use glaze_ui::{Image, Rgba, Theme};

/// Lucide `shield` outline on its 24-unit grid (Windows Security, healthy).
static SHIELD: IconPath = IconPath {
    name: "glaze-tray-shield",
    d: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z",
};

/// Lucide `shield-alert` outline on its 24-unit grid (Windows Security, warning/error).
static SHIELD_ALERT: IconPath = IconPath {
    name: "glaze-tray-shield-alert",
    d: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1zM12 8v4M12 16h.01",
};

/// Eject mark on Lucide's 24-unit grid (Safely Remove Hardware / `hotplug.dll`).
static USB_EJECT: IconPath = IconPath {
    name: "glaze-tray-eject",
    d: "M5 18h14M12 5l7 9H5z",
};

/// Lucide `printer` outline on its 24-unit grid (Windows print queue).
static PRINTER: IconPath = IconPath {
    name: "glaze-tray-printer",
    d: "M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2M6 9V3a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v6M6 14h12v8H6z",
};

// Well-known Windows shell notification-area GUIDs (big-endian u128 matching `tray_data`).
const GUID_BLUETOOTH: u128 = 0x6da6_8f06_00f1_4e6e_8158_7f1f_fd4f_9db9;
const GUID_SECURITY: u128 = 0xba82_e2dc_f405_47ad_b032_cf0f_aa0e_3933;
const GUID_SAFELY_REMOVE: u128 = 0x7820_ae78_23e3_4229_82c1_e41c_b67d_5b9c;
const GUID_VOLUME: u128 = 0x7820_ae73_23e3_4229_82c1_e41c_b67d_5b9c;
const GUID_NETWORK: u128 = 0x7820_ae74_23e3_4229_82c1_e41c_b67d_5b9c;
const GUID_POWER: u128 = 0x7820_ae75_23e3_4229_82c1_e41c_b67d_5b9c;
const GUID_NOTIFICATIONS: u128 = 0x7820_ae76_23e3_4229_82c1_e41c_b67d_5b9c;
const GUID_INPUT_INDICATOR: u128 = 0xa59b_00b9_f6cd_4fed_a1dc_0f40_64a1_2831;

/// Visual state inferred from a state-bearing system icon's original bitmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Normal,
    Warning,
    Error,
}

/// A matched system tray icon and its tint state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Themed {
    pub icon: Icon,
    pub state: State,
}

/// Resolves a well-known Windows system tray icon to Glaze's monochrome kit icon, or `None` for
/// unidentified third-party apps (which keep their own bitmap).
pub fn resolve(item: &TrayItem, bitmap: Option<&Image>) -> Option<Themed> {
    let state = || bitmap.map_or(State::Normal, bitmap_state);
    if let Some(guid) = effective_guid(item) {
        let matched = match guid {
            GUID_BLUETOOTH => Some(Themed {
                icon: Icon::Bluetooth,
                state: State::Normal,
            }),
            GUID_SECURITY => Some(security_icon(state())),
            GUID_SAFELY_REMOVE => Some(Themed {
                icon: Icon::Path(&USB_EJECT),
                state: State::Normal,
            }),
            GUID_VOLUME => Some(Themed {
                icon: Icon::Volume(3),
                state: State::Normal,
            }),
            GUID_NETWORK => Some(Themed {
                icon: Icon::Wifi(3),
                state: State::Normal,
            }),
            GUID_POWER => Some(Themed {
                icon: Icon::Battery(3),
                state: State::Normal,
            }),
            GUID_NOTIFICATIONS => Some(Themed {
                icon: Icon::Bell,
                state: State::Normal,
            }),
            GUID_INPUT_INDICATOR => Some(Themed {
                icon: Icon::Keyboard,
                state: State::Normal,
            }),
            _ => None,
        };
        if matched.is_some() {
            return matched;
        }
    }

    let exe = item.exe_name()?.to_ascii_lowercase();
    match exe.as_str() {
        "securityhealthsystray.exe" | "microsoftsecurityapp.exe" => Some(security_icon(state())),
        "fsquirt.exe" => Some(Themed {
            icon: Icon::Bluetooth,
            state: State::Normal,
        }),
        "onedrive.exe" => Some(Themed {
            icon: Icon::Cloud,
            state: state(),
        }),
        "locationnotificationwindows.exe" => Some(Themed {
            icon: Icon::Location,
            state: State::Normal,
        }),
        "voiceaccess.exe" => Some(Themed {
            icon: Icon::Mic,
            state: State::Normal,
        }),
        "musnotifyicon.exe" | "wuauclt.exe" => Some(Themed {
            icon: Icon::Refresh,
            state: state(),
        }),
        "tabtip.exe" => Some(Themed {
            icon: Icon::Keyboard,
            state: State::Normal,
        }),
        "sndvol.exe" => Some(Themed {
            icon: Icon::Volume(3),
            state: State::Normal,
        }),
        "taskmgr.exe" => Some(Themed {
            icon: Icon::Gauge,
            state: State::Normal,
        }),
        "spoolsv.exe" | "printui.exe" => Some(Themed {
            icon: Icon::Path(&PRINTER),
            state: State::Normal,
        }),
        // Explorer's StickyKeys / MouseKeys / FilterKeys / ToggleKeys tray icons.
        "explorer.exe" if matches!(item.uid, Some(1228..=1231)) => Some(Themed {
            icon: Icon::Accessibility,
            state: State::Normal,
        }),
        _ => None,
    }
}

/// Picks the monochrome ink for `state`: `base` at rest, or the theme's warning/destructive
/// semantic token when the original icon carries an alert badge.
pub fn color(state: State, theme: &Theme, base: Rgba) -> Rgba {
    match state {
        State::Normal => base,
        State::Warning => theme.color.warning,
        State::Error => theme.color.destructive,
    }
}

/// Detects an amber warning or red error badge in a premultiplied-BGRA tray bitmap without
/// inspecting localized tooltip strings.
pub fn bitmap_state(image: &Image) -> State {
    let total = (image.width as usize).saturating_mul(image.height as usize);
    if total == 0 {
        return State::Normal;
    }
    let min_pixels = (total / 50).max(4);
    let mut amber = 0usize;
    let mut red = 0usize;
    for px in image.pixels.chunks_exact(4) {
        let a = px[3];
        if a < 160 {
            continue;
        }
        // Unpremultiply BGRA channels back to straight 8-bit RGB.
        let unpre = |c: u8| ((c as u32 * 255) / a as u32).min(255) as u8;
        let (b, g, r) = (unpre(px[0]), unpre(px[1]), unpre(px[2]));
        if r >= 175 && g <= 95 && b <= 95 && r >= g.saturating_add(95) && r >= b.saturating_add(95)
        {
            red += 1;
        } else if r >= 185
            && g >= 125
            && b <= 95
            && r >= b.saturating_add(100)
            && g >= b.saturating_add(60)
        {
            amber += 1;
        }
    }
    if red >= min_pixels {
        State::Error
    } else if amber >= min_pixels {
        State::Warning
    } else {
        State::Normal
    }
}

fn security_icon(state: State) -> Themed {
    Themed {
        icon: match state {
            State::Normal => Icon::Path(&SHIELD),
            State::Warning | State::Error => Icon::Path(&SHIELD_ALERT),
        },
        state,
    }
}

fn effective_guid(item: &TrayItem) -> Option<u128> {
    item.guid.or_else(|| {
        let hex = item.id.strip_prefix('g')?;
        (hex.len() == 32).then(|| u128::from_str_radix(hex, 16).ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_badge(base: [u8; 3], badge: Option<[u8; 3]>) -> Image {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 2..14 {
            for x in 2..14 {
                let rgb = if let Some(b) = badge
                    && x >= 9
                    && y >= 9
                {
                    b
                } else {
                    base
                };
                let i = (y * 16 + x) * 4;
                pixels[i] = rgb[2];
                pixels[i + 1] = rgb[1];
                pixels[i + 2] = rgb[0];
                pixels[i + 3] = 255;
            }
        }
        Image {
            width: 16,
            height: 16,
            pixels,
        }
    }

    #[test]
    fn matches_system_icons_by_guid_exe_and_explorer_uid() {
        let bt = TrayItem {
            id: format!("g{GUID_BLUETOOTH:032x}"),
            name: "Bluetooth-Geräte".into(), // localized tooltip must not matter
            guid: Some(GUID_BLUETOOTH),
            exe: Some(r"C:\Windows\explorer.exe".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve(&bt, None),
            Some(Themed {
                icon: Icon::Bluetooth,
                state: State::Normal
            })
        );

        let eject = TrayItem {
            id: format!("g{GUID_SAFELY_REMOVE:032x}"),
            guid: Some(GUID_SAFELY_REMOVE),
            ..Default::default()
        };
        assert_eq!(resolve(&eject, None).map(|t| t.icon), Some(Icon::Path(&USB_EJECT)));

        let onedrive = TrayItem {
            id: "1:1".into(),
            exe: Some(r"C:\Program Files\Microsoft OneDrive\OneDrive.exe".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve(&onedrive, None),
            Some(Themed {
                icon: Icon::Cloud,
                state: State::Normal
            })
        );

        let location = TrayItem {
            id: "2:1".into(),
            exe: Some(r"C:\Windows\System32\LocationNotificationWindows.exe".into()),
            ..Default::default()
        };
        assert_eq!(resolve(&location, None).map(|t| t.icon), Some(Icon::Location));

        let mic = TrayItem {
            id: "3:1".into(),
            exe: Some(r"C:\Windows\System32\voiceaccess.exe".into()),
            ..Default::default()
        };
        assert_eq!(resolve(&mic, None).map(|t| t.icon), Some(Icon::Mic));

        let update = TrayItem {
            id: "4:1".into(),
            exe: Some(r"C:\Windows\System32\MusNotifyIcon.exe".into()),
            ..Default::default()
        };
        assert_eq!(resolve(&update, None).map(|t| t.icon), Some(Icon::Refresh));

        let a11y = TrayItem {
            id: "5:1229".into(),
            exe: Some(r"C:\Windows\explorer.exe".into()),
            uid: Some(1229),
            ..Default::default()
        };
        assert_eq!(resolve(&a11y, None).map(|t| t.icon), Some(Icon::Accessibility));

        // Unknown third-party app keeps its own bitmap.
        let discord = TrayItem {
            id: "9:1".into(),
            name: "Bluetooth Security".into(), // misleading tooltip must never spoof a match
            exe: Some(r"C:\Users\me\AppData\Local\Discord\Discord.exe".into()),
            ..Default::default()
        };
        assert_eq!(resolve(&discord, None), None);
    }

    #[test]
    fn detects_warning_and_error_badges_for_state_bearing_icons() {
        let sec = TrayItem {
            id: format!("g{GUID_SECURITY:032x}"),
            guid: Some(GUID_SECURITY),
            exe: Some(r"C:\Windows\System32\SecurityHealthSystray.exe".into()),
            ..Default::default()
        };
        let ok_img = solid_badge([40, 140, 240], Some([16, 170, 60]));
        let warn_img = solid_badge([40, 140, 240], Some([255, 185, 0]));
        let err_img = solid_badge([40, 140, 240], Some([232, 17, 35]));

        assert_eq!(
            resolve(&sec, Some(&ok_img)),
            Some(Themed {
                icon: Icon::Path(&SHIELD),
                state: State::Normal
            })
        );
        assert_eq!(
            resolve(&sec, Some(&warn_img)),
            Some(Themed {
                icon: Icon::Path(&SHIELD_ALERT),
                state: State::Warning
            })
        );
        assert_eq!(
            resolve(&sec, Some(&err_img)),
            Some(Themed {
                icon: Icon::Path(&SHIELD_ALERT),
                state: State::Error
            })
        );
    }
}
