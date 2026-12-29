//! Types shared across Reclip's two processes. Only the gallery needs a renderer.
pub mod library;

use std::path::PathBuf;

use directories::UserDirs;
use serde::{Deserialize, Serialize};

pub const MIN_SECONDS: u32 = 20;
pub const MAX_SECONDS: u32 = 120;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub folder: PathBuf,
    pub buffer_seconds: u32,
    pub auto: bool,
    pub games: Vec<String>,
    pub quality: Quality,
    pub audio: Audio,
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub settings: Settings,
    pub windows: Vec<GameWindow>,
    pub state: State,
    pub buffered_ms: u64,
    pub manual: bool,
    pub saving: bool,
    pub notice: Option<String>,
    #[serde(default)]
    pub notice_is_error: bool,
    pub warning: Option<String>,
    pub saved: Option<PathBuf>,
    pub hotkey_registered: bool,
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
    SetQuality(Quality),
    SetFolder(PathBuf),
    AddGame(String),
    RemoveGame(String),
    Refresh,
}
