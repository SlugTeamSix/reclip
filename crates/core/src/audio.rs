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
}

impl Default for AudioLevels {
    fn default() -> Self {
        Self {
            game_db: -96,
            mic_db: -96,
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
