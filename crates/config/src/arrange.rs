//! Moving other programs' windows (`arrange` in `config.json`): the Windows key with the arrows
//! and with the pointer, the room between windows, and zones of one's own.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArrangeConfig {
    /// Win and an arrow show where the window goes, and put it there when Win is let go. Off,
    /// they are Windows' own.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keys: bool,
    /// With Win held a window is moved from anywhere in it, and resized with the right button.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub drag: bool,
    /// Room left around a window that is put somewhere, in px at 100 %.
    #[serde(skip_serializing_if = "is_zero")]
    pub gap: u8,
    /// Parts of the screen a window drops into when it is dragged with Shift held: left, top,
    /// width and height in fractions of the work area. Empty: none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<[f32; 4]>,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl ArrangeConfig {
    pub const MAX_GAP: u8 = 48;
    const MAX_ZONES: usize = 24;

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.gap <= Self::MAX_GAP, "arrange.gap is at most {}", Self::MAX_GAP);
        ensure!(self.zones.len() <= Self::MAX_ZONES, "arrange.zones has at most {} zones", Self::MAX_ZONES);
        for zone in &self.zones {
            let [left, top, width, height] = *zone;
            let inside = left >= 0.0 && top >= 0.0 && width >= 0.05 && height >= 0.05;
            ensure!(
                inside && left + width <= 1.001 && top + height <= 1.001,
                "arrange.zones: {zone:?} is not left, top, width and height in fractions of the screen"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::Config;

    #[test]
    fn zones_are_parts_of_the_screen() {
        let config = Config::parse(r#"{"arrange":{"keys":true,"gap":8,"zones":[[0,0,0.25,1],[0.25,0,0.75,1]]}}"#).unwrap();
        assert_eq!(config, Config::parse(&serde_json::to_string(&config).unwrap()).unwrap());
        assert!(Config::parse(r#"{"arrange":{"zones":[[0.5,0,0.75,1]]}}"#).is_err());
        assert!(Config::parse(r#"{"arrange":{"zones":[[0,0,0,1]]}}"#).is_err());
        assert!(Config::parse(r#"{"arrange":{"gap":200}}"#).is_err());
        // An older version refuses keys it doesn't know, so only a change is written.
        assert!(!serde_json::to_string(&Config::default()).unwrap().contains("arrange"));
    }
}
