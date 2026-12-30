//! Types shared across Reclip's two processes. Only the gallery needs a renderer.
pub mod library;
pub mod updates;

use std::path::PathBuf;

use directories::UserDirs;
use serde::{Deserialize, Serialize};

/// The installed version used in Settings, the command line and update checks.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MIN_SECONDS: u32 = 20;
pub const MAX_SECONDS: u32 = 120;
pub const SAMPLE_RATE: u32 = 48_000;
pub const PCM_FRAME: usize = 4; // interleaved stereo, signed 16-bit little endian
pub const MIC_FRAME: usize = 2; // mono, signed 16-bit little endian

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub folder: PathBuf,
    pub buffer_seconds: u32,
    pub auto: bool,
    pub games: Vec<String>,
    pub quality: Quality,
    pub audio: Audio,
    pub microphone: bool,
    pub save_key: SaveKey,
    pub hide_capture_border: bool,
    pub update_reminders: bool,
}

impl Settings {
    /// Preserve the promise of silent recording for existing Audio Off profiles.
    pub fn mic_enabled(&self) -> bool {
        self.microphone && self.audio != Audio::Off
    }

    /// Nominal payload of the unsaved replay. The extra keyframe and any GPU
    /// surfaces, encoder allocations and saves in progress are separate.
    pub fn replay_bytes(&self, seconds: u32) -> u64 {
        let (_, _, video_bps) = self.quality.parameters();
        let pcm = match self.audio {
            Audio::Off => 0,
            _ => {
                u64::from(SAMPLE_RATE)
                    * (PCM_FRAME + usize::from(self.microphone) * MIC_FRAME) as u64
            }
        };
        (u64::from(video_bps / 8) + pcm) * u64::from(seconds)
    }
}

impl Default for Settings {
    fn default() -> Self {
        let folder = UserDirs::new()
            .map(|dirs| {
                dirs.video_dir()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| dirs.home_dir().join("Videos"))
            })
            .unwrap_or_else(|| PathBuf::from("Videos"))
            .join("Reclip");
        Self {
            folder,
            buffer_seconds: 30,
            auto: true,
            games: DEFAULT_GAMES
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            quality: Quality::Balanced,
            audio: Audio::Game,
            microphone: true,
            save_key: SaveKey::F8,
            hide_capture_border: false,
            update_reminders: true,
        }
    }
}

// Exact process image names. Avoid launchers, browsers and shared runtimes.
pub const DEFAULT_GAMES: &[(&str, &str)] = &[
    ("bg3.exe", "Baldur's Gate 3"),
    ("bg3_dx11.exe", "Baldur's Gate 3"),
    ("BlackOps3.exe", "Black Ops III"),
    ("BlackOpsColdWar.exe", "Black Ops Cold War"),
    ("cod.exe", "Call of Duty"),
    ("cs2.exe", "Counter-Strike 2"),
    ("Cyberpunk2077.exe", "Cyberpunk 2077"),
    ("DeadByDaylight-Win64-Shipping.exe", "Dead by Daylight"),
    ("Destiny2.exe", "Destiny 2"),
    ("dota2.exe", "Dota 2"),
    ("eldenring.exe", "Elden Ring"),
    ("EscapeFromTarkov.exe", "Escape from Tarkov"),
    ("FortniteClient-Win64-Shipping.exe", "Fortnite"),
    ("GTA5.exe", "GTA V"),
    ("GTA5_Enhanced.exe", "GTA V Enhanced"),
    ("helldivers2.exe", "Helldivers 2"),
    ("League of Legends.exe", "League of Legends"),
    ("Marvel-Win64-Shipping.exe", "Marvel Rivals"),
    ("Minecraft.Windows.exe", "Minecraft"),
    ("Overwatch.exe", "Overwatch"),
    ("r5apex.exe", "Apex Legends"),
    ("r5apex_dx12.exe", "Apex Legends"),
    ("RainbowSix.exe", "Rainbow Six Siege"),
    ("RDR2.exe", "Red Dead Redemption 2"),
    ("RobloxPlayerBeta.exe", "Roblox"),
    ("RocketLeague.exe", "Rocket League"),
    ("RustClient.exe", "Rust"),
    ("SoTGame.exe", "Sea of Thieves"),
    ("Stardew Valley.exe", "Stardew Valley"),
    ("Terraria.exe", "Terraria"),
    ("TslGame.exe", "PUBG"),
    ("VALORANT-Win64-Shipping.exe", "VALORANT"),
    ("Warframe.x64.exe", "Warframe"),
    ("Wow.exe", "World of Warcraft"),
];

/// Show the same title in game detection, live status and clip filenames.
pub fn game_label(exe: &str) -> &str {
    if let Some((_, title)) = DEFAULT_GAMES
        .iter()
        .find(|(file, _)| file.eq_ignore_ascii_case(exe))
    {
        return title;
    }
    match exe.rsplit_once('.') {
        Some((name, extension)) if extension.eq_ignore_ascii_case("exe") => name,
        _ => exe,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Performance,
    Balanced,
    High,
}

impl Quality {
    /// Maximum height, frames per second and target bits per second.
    pub fn parameters(self) -> (u32, u32, u32) {
        match self {
            Self::Performance => (720, 30, 5_000_000),
            Self::Balanced => (1080, 60, 12_000_000),
            Self::High => (1440, 60, 20_000_000),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Audio {
    Game,
    System,
    Off,
}

/// One global shortcut while capturing. F5 is used by the gallery and F12
/// is reserved by Windows. A fixed list keeps ordinary typing keys available.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SaveKey {
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    Off,
}

impl SaveKey {
    pub const ALL: [Self; 7] = [
        Self::F6,
        Self::F7,
        Self::F8,
        Self::F9,
        Self::F10,
        Self::F11,
        Self::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::Off => "Off",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameWindow {
    pub hwnd: u64,
    pub pid: u32,
    pub title: String,
    pub exe: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Paused,
    Suspended {
        game: String,
    },
    #[default]
    Idle,
    Starting {
        game: String,
    },
    Recording {
        game: String,
        encoder: String,
        hardware: bool,
        width: u32,
        height: u32,
        fps: u32,
    },
    Error {
        message: String,
    },
}

/// Status for the settings UI only. Never persist a grant or assume the
/// border is invisible. Another capture session or workplace policy can win.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BorderStatus {
    #[default]
    Normal,
    Requesting,
    Denied,
    Restricted,
    Unavailable,
    ChangeFailed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MicStatus {
    #[default]
    Inactive,
    Starting,
    Live,
    Unavailable(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub microphone: MicStatus,
    #[serde(default)]
    pub updates: updates::UpdateInfo,
    #[serde(default)]
    pub border: BorderStatus,
    pub settings: Settings,
    pub windows: Vec<GameWindow>,
    pub state: State,
    pub buffered_ms: u64,
    pub manual: bool,
    pub saving: bool,
    /// A second snapshot is waiting behind the current write.
    #[serde(default)]
    pub save_queued: bool,
    pub notice: Option<String>,
    #[serde(default)]
    pub notice_is_error: bool,
    pub warning: Option<String>,
    pub saved: Option<PathBuf>,
    pub hotkey_registered: bool,
}

impl Snapshot {
    pub fn can_save(&self) -> bool {
        matches!(self.state, State::Recording { .. }) && self.buffered_ms > 0 && !self.save_queued
    }

    pub fn shortcut_conflict(&self) -> bool {
        self.settings.save_key != SaveKey::Off
            && !self.hotkey_registered
            && matches!(self.state, State::Starting { .. } | State::Recording { .. })
    }

    pub fn visible_key(&self) -> Option<&'static str> {
        let key = self.settings.save_key;
        (key != SaveKey::Off && !self.shortcut_conflict()).then(|| key.label())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    Save,
    Pause,
    Resume,
    Record(GameWindow),
    Stop,
    SetAuto(bool),
    SetBuffer(u32),
    SetAudio(Audio),
    SetMicrophone(bool),
    SetSaveKey(SaveKey),
    SetHideCaptureBorder(bool),
    SetUpdateReminders(bool),
    CheckForUpdates,
    DismissUpdate(updates::Release),
    SetQuality(Quality),
    SetFolder(PathBuf),
    AddGame(String),
    RemoveGame(String),
    /// Send a live list of open windows only while the picker is visible.
    WatchWindows(bool),
    Refresh,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_writer_can_accept_one_more_live_replay() {
        let mut state = Snapshot {
            state: State::Recording {
                game: "Test".into(),
                encoder: "H.264".into(),
                hardware: true,
                width: 1280,
                height: 720,
                fps: 30,
            },
            ..Default::default()
        };
        assert!(!state.can_save());
        state.buffered_ms = 30_000;
        assert!(state.can_save());
        state.saving = true;
        assert!(state.can_save());
        state.save_queued = true;
        assert!(!state.can_save());
        state.save_queued = false;
        assert!(state.can_save());
        state.state = State::Paused;
        assert!(!state.can_save());
    }

    #[test]
    fn shortcut_conflicts_only_apply_when_a_key_is_expected() {
        let mut state = Snapshot::default();
        assert_eq!(state.visible_key(), Some("F8"));
        state.state = State::Starting {
            game: "Test".into(),
        };
        assert!(state.shortcut_conflict());
        assert_eq!(state.visible_key(), None);
        state.hotkey_registered = true;
        state.settings.save_key = SaveKey::F11;
        assert_eq!(state.visible_key(), Some("F11"));
        state.hotkey_registered = false;
        state.settings.save_key = SaveKey::Off;
        assert!(!state.shortcut_conflict());
        assert_eq!(state.visible_key(), None);
    }

    #[test]
    fn replay_estimate_includes_live_length_and_uncompressed_audio() {
        let mut settings = Settings::default();
        assert!(settings.mic_enabled());
        assert_eq!(settings.replay_bytes(settings.buffer_seconds), 53_640_000);
        settings.microphone = false;
        assert!(!settings.mic_enabled());
        assert_eq!(settings.replay_bytes(settings.buffer_seconds), 50_760_000);
        settings.quality = Quality::High;
        settings.audio = Audio::System;
        assert_eq!(settings.replay_bytes(120), 323_040_000);
        settings.microphone = true;
        settings.audio = Audio::Off;
        assert!(!settings.mic_enabled());
        assert_eq!(settings.replay_bytes(120), 300_000_000);
        settings.quality = Quality::Performance;
        assert_eq!(settings.replay_bytes(20), 12_500_000);
    }
}
