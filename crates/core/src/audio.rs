//! Audio preferences are captured along with the replay at the instant of a save.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicrophoneDevice {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputList {
    pub devices: Vec<MicrophoneDevice>,
    pub loading: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub test_error: Option<String>,
}

/// Each app is a separate capture with its own unsaved history.
pub const MAX_APPS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSound {
    /// The program's filename, such as Discord.exe.
    pub exe: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default = "full_level")]
    pub level: u8,
}

fn enabled() -> bool {
    true
}

fn full_level() -> u8 {
    100
}

impl AppSound {
    pub fn new(exe: impl Into<String>) -> Self {
        Self {
            exe: exe.into(),
            enabled: enabled(),
            level: full_level(),
        }
    }

    pub fn clamped(self) -> Self {
        Self {
            level: self.level.min(RecordingMix::MAX_LEVEL),
            ..self
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppStatus {
    /// Nothing is being recorded, or this app is turned off.
    #[default]
    Idle,
    NotRunning,
    Live,
    /// The game started this app, so the game's own sound includes it.
    InGame,
    /// This app started the game. Recording it would add the game twice.
    HoldsGame,
    /// Another chosen app started this one and records it.
    InApp(String),
    /// This app started a listed app that is turned off.
    HoldsApp(String),
    Unavailable(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppList {
    /// Program filenames, with the ones playing sound first.
    pub apps: Vec<String>,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingMix {
    pub game_level: u8,
    pub mic_level: u8,
    pub suppression: bool,
    /// RMS threshold in dBFS. None leaves quiet voices alone.
    pub gate_db: Option<i8>,
    pub separate_tracks: bool,
}

impl RecordingMix {
    pub const MAX_LEVEL: u8 = 150;
    pub const MIN_GATE: i8 = -70;
    pub const MAX_GATE: i8 = -20;
    pub const DEFAULT_GATE: i8 = -45;

    pub fn clamped(self) -> Self {
        Self {
            game_level: self.game_level.min(Self::MAX_LEVEL),
            mic_level: self.mic_level.min(Self::MAX_LEVEL),
            gate_db: self
                .gate_db
                .map(|level| level.clamp(Self::MIN_GATE, Self::MAX_GATE)),
            ..self
        }
    }
}

impl Default for RecordingMix {
    fn default() -> Self {
        Self {
            game_level: 100,
            mic_level: 100,
            suppression: true,
            gate_db: None,
            separate_tracks: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SaveFeedback {
    Off,
    #[default]
    Notification,
    Sound,
    Both,
}

impl SaveFeedback {
    pub fn sound(self) -> bool {
        matches!(self, Self::Sound | Self::Both)
    }
    pub fn notification(self) -> bool {
        matches!(self, Self::Notification | Self::Both)
    }
}

/// Raw input RMS in dBFS. Separate short messages keep the settings and game
/// library off the meter's fast path. No sample data leaves the recorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioLevels {
    pub game_db: i8,
    pub mic_db: i8,
    /// In the order of the settings' apps.
    #[serde(default = "silence")]
    pub apps_db: [i8; MAX_APPS],
}

fn silence() -> [i8; MAX_APPS] {
    [-96; MAX_APPS]
}

impl Default for AudioLevels {
    fn default() -> Self {
        Self {
            game_db: -96,
            mic_db: -96,
            apps_db: silence(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_settings_validate_ranges_without_changing_defaults() {
        let mix = RecordingMix::default();
        assert_eq!(mix.clamped(), mix);
        assert!(mix.suppression && mix.gate_db.is_none() && !mix.separate_tracks);
        let custom = RecordingMix {
            game_level: 250,
            mic_level: 0,
            gate_db: Some(5),
            ..mix
        }
        .clamped();
        assert_eq!(
            (custom.game_level, custom.mic_level, custom.gate_db),
            (150, 0, Some(-20))
        );
        assert_eq!(
            RecordingMix {
                gate_db: Some(-127),
                ..mix
            }
            .clamped()
            .gate_db,
            Some(-70)
        );
        assert!(SaveFeedback::Both.sound() && SaveFeedback::Both.notification());
        assert!(SaveFeedback::default().notification() && !SaveFeedback::default().sound());
        assert!(!SaveFeedback::Off.notification() && !SaveFeedback::Off.sound());
    }
}
