//! Optional per-user Windows preferences. Absent/null means leave Windows alone.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SystemConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_extensions: Option<bool>,
    /// Hidden files, without changing protected operating-system file visibility.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_hidden: Option<bool>,
    /// Explorer folder windows in a separate process; not a speed guarantee.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub separate_process: Option<bool>,
    /// Windows' user power mode for both AC and battery, preserving each original.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_mode: Option<PowerMode>,
    /// Publish the conservative fullscreen/presentation signal (default on). False removes
    /// the watcher; absent/null inherits the default without managing any Windows preference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_activity: Option<bool>,
    /// While the processor is full, the app in front goes first (default on). False changes no
    /// program's priority.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground_first: Option<bool>,
    /// Program names (`handbrake.exe`) that never wait for the app in front, with everything
    /// they start.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub foreground_first_exempt: Vec<String>,
}

impl SystemConfig {
    /// Is `program` on the list of those that never wait?
    pub fn never_waits(&self, program: &str) -> bool {
        self.foreground_first_exempt.iter().any(|name| name.eq_ignore_ascii_case(program))
    }

    pub fn set_never_waits(&mut self, program: &str, never: bool) {
        self.foreground_first_exempt.retain(|name| !name.eq_ignore_ascii_case(program));
        if never {
            self.foreground_first_exempt.push(program.to_lowercase());
        }
    }

    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PowerMode {
    Efficiency,
    Balanced,
    Performance,
}

#[cfg(test)]
mod tests {
    use crate::Config;

    #[test]
    fn system_is_opt_in_checked_and_round_trips() {
        let empty = Config::parse("{}").unwrap();
        assert!(empty.system.is_empty());
        assert!(
            !serde_json::to_string(&empty)
                .unwrap()
                .contains("\"system\"")
        );
        let config = Config::parse(r#"{"system":{"game_mode":false,"show_hidden":true,"power_mode":"efficiency","game_activity":true,"foreground_first":false,"foreground_first_exempt":["a.exe"]}}"#).unwrap();
        assert_eq!(
            Config::parse(&serde_json::to_string(&config).unwrap()).unwrap(),
            config
        );
        let mut system = config.system.clone();
        system.set_never_waits("B.exe", true);
        system.set_never_waits("b.exe", true);
        system.set_never_waits("A.EXE", false);
        assert_eq!(system.foreground_first_exempt, ["b.exe"]);
        assert!(system.never_waits("B.EXE") && !system.never_waits("a.exe"));
        assert!(Config::parse(r#"{"system":{"game_mdoe":true}}"#).is_err());
        assert!(Config::parse(r#"{"system":{"power_mode":"ultimate"}}"#).is_err());
        assert!(Config::parse(r#"{"system":{"background_capture":false}}"#).is_err());
        assert!(
            Config::parse(r#"{"system":{"show_hidden":null}}"#)
                .unwrap()
                .system
                .is_empty()
        );
    }
}
