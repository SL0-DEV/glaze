//! Top/dock designs and preset pairings, layered as typed configuration for the native shell.
//! Layout, metrics, modules, look and motion are data; there is no companion CSS.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One catalog drives deserialization, embedded assets, Studio labels and agent schemas.
macro_rules! catalog {
    ($name:ident, $dir:literal, $( $variant:ident => ($id:literal, $label:literal) ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $id)] $variant,)+
        }

        impl Default for $name {
            fn default() -> Self { Self::Monochrome }
        }

        impl $name {
            pub const CHOICES: &'static [(&'static str, &'static str)] = &[$(($id, $label),)+];
            pub const ALL: [Self; Self::CHOICES.len()] = [$(Self::$variant,)+];

            pub fn bundle(self) -> Value {
                self.parts().0
            }

            /// Whether the design is mainly its modules: choosing it means choosing them too.
            pub fn brings_modules(self) -> bool {
                self.parts().1.is_some()
            }

            /// The bar or pairing itself, and how its design sets up the modules on it.
            fn parts(self) -> (Value, Option<Value>) {
                let source = match self {
                    $(Self::$variant => include_str!(concat!("../presets/", $dir, $id, ".json")),)+
                };
                let mut bundle = parse_bundle(source, &self);
                let modules = bundle.as_object_mut().and_then(|b| b.remove("modules"));
                (bundle, modules)
            }
        }
    };
}

catalog! {
    Preset, "",
    Monochrome => ("monochrome", "Monochrome"),
    Macos => ("macos", "macOS"),
    Windows11 => ("windows11", "Windows 11"),
    Windows10 => ("windows10", "Windows 10"),
    Chromeos => ("chromeos", "ChromeOS"),
    Islands => ("islands", "Islands"),
    NeonGlass => ("neon-glass", "Neon glass"),
    Floating => ("floating", "Floating"),
    Pill => ("pill", "Floating pill"),
    Edge => ("edge", "Full-width edge"),
    Graphite => ("graphite", "Graphite"),
    Paper => ("paper", "Paper"),
    Midnight => ("midnight", "Midnight"),
    Nord => ("nord", "Nord"),
    Mocha => ("mocha", "Mocha"),
    Terminal => ("terminal", "Terminal"),
    Ember => ("ember", "Ember"),
    Porcelain => ("porcelain", "Porcelain"),
    Monitor => ("monitor", "System monitor"),
    Now => ("now", "Now playing"),
    Quiet => ("quiet", "Quiet"),
    Row => ("row", "One row"),
}

catalog! {
    TopDesign, "top/",
    Monochrome => ("monochrome", "Monochrome"),
    Macos => ("macos", "macOS"),
    Fluent => ("fluent", "Fluent"),
    Capsule => ("capsule", "Capsule"),
    Minimal => ("minimal", "Minimal"),
    Islands => ("islands", "Islands"),
    Neon => ("neon", "Neon"),
    Floating => ("floating", "Floating"),
    Graphite => ("graphite", "Graphite"),
    Paper => ("paper", "Paper"),
    Midnight => ("midnight", "Midnight"),
    Nord => ("nord", "Nord"),
    Mocha => ("mocha", "Mocha"),
    Terminal => ("terminal", "Terminal"),
    Ember => ("ember", "Ember"),
    Porcelain => ("porcelain", "Porcelain"),
    Monitor => ("monitor", "System monitor"),
    Tasks => ("tasks", "Running apps"),
    Now => ("now", "Now playing"),
    Quiet => ("quiet", "Quiet"),
}

catalog! {
    DockDesign, "dock/",
    Monochrome => ("monochrome", "Monochrome"),
    Macos => ("macos", "macOS"),
    Windows11 => ("windows11", "Windows 11"),
    Windows10 => ("windows10", "Windows 10"),
    Chromeos => ("chromeos", "ChromeOS"),
    Fluent => ("fluent", "Fluent"),
    Islands => ("islands", "Islands"),
    Neon => ("neon", "Neon"),
    Floating => ("floating", "Floating"),
    Minimal => ("minimal", "Minimal"),
    Edge => ("edge", "Full-width edge"),
    Graphite => ("graphite", "Graphite"),
    Paper => ("paper", "Paper"),
    Midnight => ("midnight", "Midnight"),
    Nord => ("nord", "Nord"),
    Mocha => ("mocha", "Mocha"),
    Terminal => ("terminal", "Terminal"),
    Ember => ("ember", "Ember"),
    Porcelain => ("porcelain", "Porcelain"),
    Lines => ("lines", "Lines"),
    Tiles => ("tiles", "Tiles"),
    Row => ("row", "One row"),
}

fn parse_bundle(source: &str, name: &dyn std::fmt::Debug) -> Value {
    serde_json::from_str(source).unwrap_or_else(|e| {
        log::error!("bundle {name:?} is broken: {e}");
        Value::Object(Default::default())
    })
}

/// The JSON a user's file resolves from, before parsing: each bar's design, then the preset,
/// then the file with its shared `look` and `animation` folded under each bar's own. A design
/// named in the file (`top.design`) beats the preset's; an unknown name is an error.
/// A `floating` dock starts without modules, but for a design that is mainly its modules: only
/// the file's own lists count there, so what Studio lists is what the dock draws.
pub fn layered(raw: &Map<String, Value>) -> Result<Value, serde_json::Error> {
    let preset = match raw.get("preset") {
        Some(name) => Preset::deserialize(name)?,
        None => Preset::default(),
    };
    let pairing = preset.bundle();
    let named = |bar: &str| {
        raw.get(bar)
            .and_then(|b| b.get("design"))
            .or_else(|| pairing.get(bar).and_then(|b| b.get("design")))
    };
    let top = named("top").map_or(Ok(TopDesign::default()), TopDesign::deserialize)?;
    let dock = named("dock").map_or(Ok(DockDesign::default()), DockDesign::deserialize)?;
    let ((top, top_modules), (dock, dock_modules)) = (top.parts(), dock.parts());
    let bare = dock_modules.is_none();
    let mut value = serde_json::json!({ "top": top, "dock": dock });
    for modules in [dock_modules, top_modules].into_iter().flatten() {
        merge(&mut value, &serde_json::json!({ "modules": modules }));
    }
    merge(&mut value, &pairing);
    merge(&mut value, &Value::Object(fold_shared(raw)));
    if bare
        && let Some(dock) = value["dock"].as_object_mut()
        && dock.get("style").is_none_or(|style| style == "floating")
    {
        for zone in ["left", "right"] {
            if raw.get("dock").and_then(|own| own.get(zone)).is_none() {
                dock.insert(zone.to_owned(), Value::Array(Vec::new()));
            }
        }
    }
    Ok(value)
}

/// `raw` with its shared `look` and `animation` also under each bar, beneath the bar's own:
/// `top.look` becomes `look` merged with `top.look`.
fn fold_shared(raw: &Map<String, Value>) -> Map<String, Value> {
    let mut out = raw.clone();
    for field in ["look", "animation"] {
        let Some(shared) = raw.get(field) else {
            continue;
        };
        for bar in ["top", "dock"] {
            let mut layered = shared.clone();
            if let Some(own) = raw.get(bar).and_then(|b| b.get(field)) {
                merge(&mut layered, own);
            }
            // A bar that isn't an object is the strict parse's to report.
            if let Value::Object(section) =
                out.entry(bar).or_insert_with(|| Value::Object(Map::new()))
            {
                section.insert(field.to_owned(), layered);
            }
        }
    }
    out
}

/// Deep-merges `over` into `base`: objects merge key by key, anything else (arrays included) is
/// replaced. An object whose `type` tag differs from the base's (a tagged union switching
/// variants, e.g. a `look.background` going from `wallpaper` to `solid`) replaces it whole: the
/// old variant's fields mean nothing to the new one.
pub fn merge(base: &mut Value, over: &Value) {
    let switches_variant = over
        .get("type")
        .is_some_and(|tag| base.get("type") != Some(tag));
    if switches_variant {
        *base = over.clone();
        return;
    }
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (key, value) in over {
                match base.get_mut(key) {
                    Some(slot) => merge(slot, value),
                    None => {
                        base.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, over) => *base = over.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BarsConfig;
    use crate::config::{DockConfig, TopConfig};
    use serde_json::json;

    #[test]
    fn merging_is_deep_for_objects_and_replaces_the_rest() {
        let mut base =
            json!({ "top": { "height": 28, "left": ["start"] }, "look": { "noise": 0.1 } });
        merge(
            &mut base,
            &json!({ "top": { "left": ["clock"] }, "dock": { "size": 40 } }),
        );
        assert_eq!(
            base,
            json!({ "top": { "height": 28, "left": ["clock"] }, "look": { "noise": 0.1 }, "dock": { "size": 40 } })
        );
    }

    #[test]
    fn a_different_variant_replaces_the_tagged_object_whole() {
        let mut base =
            json!({ "look": { "background": { "type": "wallpaper", "brightness": 0.9 } } });
        merge(
            &mut base,
            &json!({ "look": { "background": { "type": "solid", "color": "#101010" } } }),
        );
        assert_eq!(
            base,
            json!({ "look": { "background": { "type": "solid", "color": "#101010" } } })
        );
        // Same variant: still a deep merge.
        merge(
            &mut base,
            &json!({ "look": { "background": { "type": "solid", "opacity": 0.5 } } }),
        );
        assert_eq!(base["look"]["background"]["color"], "#101010");
        assert_eq!(base["look"]["background"]["opacity"], 0.5);
    }

    #[test]
    fn shared_look_sits_under_each_bars_own() {
        let raw = json!({
            "look": { "tint": 0.3, "noise": 0.1 },
            "top": { "look": { "tint": 0.9 } },
            "animation": { "duration": 100 }
        });
        let folded = fold_shared(raw.as_object().unwrap());
        assert_eq!(folded["top"]["look"], json!({ "tint": 0.9, "noise": 0.1 }));
        assert_eq!(folded["dock"]["look"], json!({ "tint": 0.3, "noise": 0.1 }));
        assert_eq!(folded["dock"]["animation"]["duration"], 100);
        assert_eq!(
            folded["look"], raw["look"],
            "the shared layer stays as written"
        );
    }

    #[test]
    fn every_design_switches_to_any_background_type() {
        let backgrounds = [
            json!({ "type": "solid", "color": "#202020" }),
            json!({ "type": "none" }),
            json!({ "type": "blur" }),
            json!({ "type": "wallpaper" }),
        ];
        for background in &backgrounds {
            for design in TopDesign::ALL {
                let mut bar = design.bundle();
                merge(&mut bar, &json!({ "look": { "background": background } }));
                let parsed = serde_json::from_value::<TopConfig>(bar);
                assert!(
                    parsed.is_ok(),
                    "{design:?} + {background}: {:?}",
                    parsed.err()
                );
            }
            for design in DockDesign::ALL {
                let mut bar = design.bundle();
                merge(&mut bar, &json!({ "look": { "background": background } }));
                let parsed = serde_json::from_value::<DockConfig>(bar);
                assert!(
                    parsed.is_ok(),
                    "{design:?} + {background}: {:?}",
                    parsed.err()
                );
            }
        }
    }

    /// macOS's top bar is transparent, as Tahoe's menu bar; every design of either bar can be
    /// made transparent or given its glass back by the user's own `look.transparent`.
    #[test]
    fn transparency_is_the_macos_top_bars_default_and_every_designs_option() {
        let parse = |raw: Value| BarsConfig::parse(&raw.to_string()).unwrap();
        let macos = parse(json!({ "preset": "macos" }));
        assert!(macos.top.look.is_transparent());
        assert!(!macos.dock.look.is_transparent());
        let glass = parse(json!({ "preset": "macos", "top": { "look": { "transparent": false } } }));
        assert!(!glass.top.look.is_transparent());
        for design in TopDesign::ALL {
            let name = serde_json::to_value(design).unwrap();
            for on in [true, false] {
                let bar = json!({ "design": name, "look": { "transparent": on } });
                assert_eq!(parse(json!({ "top": bar })).top.look.is_transparent(), on, "{design:?}");
            }
        }
        for design in DockDesign::ALL {
            let name = serde_json::to_value(design).unwrap();
            let bar = json!({ "design": name, "look": { "transparent": true } });
            assert!(parse(json!({ "dock": bar })).dock.look.is_transparent(), "{design:?}");
        }
    }

    /// A design can set its modules up; the user's own options win, one by one.
    #[test]
    fn a_designs_modules_lie_under_the_users() {
        let parse = |raw: Value| BarsConfig::parse(&raw.to_string()).unwrap();
        let cpu = |config: &BarsConfig| {
            config.modules[&crate::ModuleRef::Builtin(crate::Module::Cpu)].clone()
        };
        let plain = parse(json!({ "top": { "design": "monitor" } }));
        assert_eq!(cpu(&plain).graph, Some(crate::config::Graph::Line));
        let own = json!({ "top": { "design": "monitor" }, "modules": { "cpu": { "format": "CPU {percent}" } } });
        let own = cpu(&parse(own));
        assert_eq!((own.graph, own.format.as_deref()), (Some(crate::config::Graph::Line), Some("CPU {percent}")));
    }

    /// Designs are looks: which bars show, where and with which pins stays the user's (or the
    /// preset's) choice.
    #[test]
    fn designs_parse_and_leave_placement_alone() {
        let owned = [
            "design", "enabled", "monitors", "position", "pinned", "autohide",
        ];
        let check = |name: String, bundle: Value| {
            let object = bundle
                .as_object()
                .unwrap_or_else(|| panic!("{name} is not an object"));
            assert!(!object.is_empty(), "{name} is empty or broken");
            for key in owned {
                assert!(!object.contains_key(key), "{name} sets {key}");
            }
            assert!(object.contains_key("look"), "{name} has no look");
        };
        for design in TopDesign::ALL {
            check(format!("top {design:?}"), design.bundle());
            let name = serde_json::to_value(design).unwrap();
            let config = BarsConfig::parse(&json!({ "top": { "design": name } }).to_string())
                .unwrap_or_else(|e| panic!("top {design:?}: {e:#}"));
            assert_eq!(config.top.design, design);
        }
        for design in DockDesign::ALL {
            check(format!("dock {design:?}"), design.bundle());
            let name = serde_json::to_value(design).unwrap();
            let config = BarsConfig::parse(&json!({ "dock": { "design": name } }).to_string())
                .unwrap_or_else(|e| panic!("dock {design:?}: {e:#}"));
            assert_eq!(config.dock.design, design);
        }
    }

    #[test]
    fn every_preset_names_designs_and_leaves_the_users_settings_alone() {
        for preset in Preset::ALL {
            let bundle = preset.bundle();
            let object = bundle.as_object().expect("a preset is an object");
            for owned in [
                "version",
                "preset",
                "taskbar",
                "overrides",
                "vars",
                "look",
                "animation",
            ] {
                assert!(!object.contains_key(owned), "{preset:?} sets {owned}");
            }
            assert!(
                bundle.pointer("/dock/pinned").is_none(),
                "{preset:?} sets pins"
            );
            for bar in ["top", "dock"] {
                assert!(
                    bundle.pointer(&format!("/{bar}/design")).is_some(),
                    "{preset:?} names no {bar} design"
                );
            }
            let name = serde_json::to_value(preset).unwrap();
            let config = BarsConfig::parse(&json!({ "preset": name }).to_string())
                .unwrap_or_else(|e| panic!("{preset:?}: {e:#}"));
            assert_eq!(config.preset, preset);
        }
    }
}
