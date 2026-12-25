//! Desktop name chips describe the module's actual left-click action.
use glaze_bars::{
    BarsConfig, Module, ModuleRef,
    config::{Action, BuiltinAction},
};

fn title(value: &str) -> String {
    let value = value.replace(['-', '_'], " ");
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars.take(63)).collect()
    })
}

fn target(value: &str) -> String {
    std::path::Path::new(value)
        .file_name()
        .map_or(value, |s| s.to_str().unwrap_or(value))
        .chars()
        .take(64)
        .collect()
}

pub(super) fn label(module: &ModuleRef, config: &BarsConfig, fluent: bool) -> String {
    let id = serde_json::to_value(module)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let name = match module {
        ModuleRef::Custom(id) => title(id.split("--").next().unwrap_or(id)),
        _ => title(&id),
    };
    let own = config
        .modules
        .get(module)
        .and_then(|o| o.click.left.as_ref());
    let action = match own {
        Some(Action::Exec { exec, .. }) => format!("Run {}", target(exec)),
        Some(Action::Open { open }) => format!("Open {}", target(open)),
        Some(Action::Run { run }) => title(run),
        Some(Action::Builtin(action)) if *action != BuiltinAction::Default => {
            serde_json::to_value(action)
                .ok()
                .and_then(|v| v.as_str().map(title))
                .unwrap_or_default()
        }
        _ => match module {
            ModuleRef::Builtin(module) => match module {
                Module::Start => "Launcher",
                Module::Search => "Search",
                Module::Clock => "Calendar",
                Module::Notifications => "Notifications",
                Module::Quick => "Quick settings",
                Module::Network | Module::NetworkSpeed if fluent => "Quick settings",
                Module::Network | Module::NetworkSpeed => "Wi-Fi",
                Module::Volume if fluent => "Quick settings",
                Module::Volume => "Volume mixer",
                Module::Battery if fluent => "Quick settings",
                Module::Battery => "Power and battery",
                Module::Power => "Power menu",
                Module::Language => "Keyboard language",
                Module::Stats => "Task Manager",
                Module::Media => "Play or pause",
                Module::Workspaces => "Switch workspace",
                Module::Tray => "Tray icon's action",
                Module::Cpu | Module::Memory | Module::Gpu | Module::Uptime => "Task Manager",
                Module::Disk => "Storage",
                Module::Weather => "Forecast",
                Module::Limits => "Every limit",
                Module::Timer => "Start or pause a timer",
                Module::Microphone => "Mute or unmute",
                Module::Brightness if fluent => "Quick settings",
                Module::Brightness => "Control Center",
                Module::Bluetooth => "Bluetooth devices",
                Module::Dnd | Module::Awake | Module::Theme => "Turn on or off",
                Module::Privacy => "Privacy settings",
                Module::Trash => "Open the Recycle Bin",
                Module::Shelf => "What is on the shelf",
                Module::Desktop => "Show desktop",
                Module::Windows => "Switch to the app",
                Module::Fold => "Show or hide items",
                Module::Visualizer => "Play or pause",
                Module::Live => "Today",
                Module::App | Module::Window | Module::Keys => "No action",
            }
            .into(),
            ModuleRef::Custom(id) => super::plugin_modules::panel_of(id)
                .map(|p| format!("Open {}", title(p.rsplit("--").next().unwrap_or(&p))))
                .or_else(|| super::plugin_modules::action_name(id).map(|a| title(&a)))
                .unwrap_or_else(|| "No action".into()),
            ModuleRef::Break => "No action".into(),
        },
    };
    format!("{name} · Bar click: {action}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chips_name_configured_actions_and_the_actual_family_default() {
        let config = BarsConfig::parse(r#"{"modules":{"clock":{"click":{"left":"calendar"}},"volume":{"click":{"left":{"exec":"C:\\Tools\\mixer.exe"}}}}}"#).unwrap();
        assert_eq!(
            label(&ModuleRef::Builtin(Module::Clock), &config, false),
            "Clock · Bar click: Calendar"
        );
        assert_eq!(
            label(&ModuleRef::Builtin(Module::Volume), &config, false),
            "Volume · Bar click: Run mixer.exe"
        );
        assert_eq!(
            label(&ModuleRef::Builtin(Module::Network), &config, true),
            "Network · Bar click: Quick settings"
        );
        assert_eq!(
            label(&ModuleRef::Custom("status".into()), &config, false),
            "Status · Bar click: No action"
        );
    }
}
