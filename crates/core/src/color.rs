//! The color of main buttons and selections, stored as `#RRGGBB`.
use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Color(u32);

impl Color {
    pub const WHITE: Self = Self(0xf4f4f4);

    pub const fn new(rgb: u32) -> Self {
        Self(rgb & 0xff_ffff)
    }

    pub const fn rgb(self) -> u32 {
        self.0
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::WHITE
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:06X}", self.0)
    }
}

impl FromStr for Color {
    type Err = &'static str;

    /// Accept `#2F80ED`, `2f80ed` and the short form `#28e`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "Enter a color such as #2F80ED";
        let text = text.trim();
        let digits = text.strip_prefix('#').unwrap_or(text);
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(INVALID);
        }
        let value = u32::from_str_radix(digits, 16).map_err(|_| INVALID)?;
        match digits.len() {
            6 => Ok(Self(value)),
            3 => Ok(Self(
                [value >> 8, (value >> 4) & 0xf, value & 0xf]
                    .into_iter()
                    .fold(0, |all, digit| (all << 8) | (digit * 0x11)),
            )),
            _ => Err(INVALID),
        }
    }
}

/// A typo in this one setting shouldn't make the rest unreadable.
impl From<String> for Color {
    fn from(text: String) -> Self {
        text.parse().unwrap_or_default()
    }
}

impl From<Color> for String {
    fn from(color: Color) -> Self {
        color.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_readable_text_and_a_typo_falls_back_to_white() {
        for text in ["#2F80ED", "2f80ed", " #2f80Ed "] {
            assert_eq!(text.parse(), Ok(Color::new(0x2f80ed)));
        }
        assert_eq!("#28e".parse(), Ok(Color::new(0x2288ee)));
        assert_eq!(Color::new(0x00000a).to_string(), "#00000A");
        for text in [
            "", "#", "blue", "#12345", "#1234567", "+12345", "##123456", "é1234",
        ] {
            assert!(text.parse::<Color>().is_err(), "{text:?} was accepted");
        }
        let settings: crate::Settings = serde_json::from_str(r#"{"accent":"oops"}"#).unwrap();
        assert_eq!(settings.accent, Color::WHITE);
        let old: crate::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.accent, Color::WHITE);
        let json = serde_json::to_string(&Color::new(0x2f80ed)).unwrap();
        assert_eq!(json, "\"#2F80ED\"");
        assert_eq!(
            serde_json::from_str::<Color>(&json).unwrap(),
            Color::new(0x2f80ed)
        );
    }
}
