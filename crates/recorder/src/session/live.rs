//! Record real sound from separate processes. Each one plays its own note, so
//! a capture that takes in too much is easy to hear in the result.
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use reclip_core::{AppSound, AppStatus, CustomQuality, Quality, RecordingMix};
use reclip_media::{ExportOptions, TrackMix};

use super::*;
use crate::{mux, platform, replay::Sound};

const NOTE: &str = "RECLIP_TEST_NOTE";
const GAME: (u32, f32) = (1300, 0.06);
const CHOSEN: (u32, f32) = (500, 0.02);
const VOICE: f32 = 0.10;
const OTHER: (u32, f32) = (900, 0.06);

/// Quietly repeat the note in this process's environment.
pub fn play_note(length: Duration) {
    let Ok(note) = std::env::var(NOTE) else {
        return;
    };
    let (hz, level) = note.split_once(' ').unwrap();
    let (hz, level): (f32, f32) = (hz.parse().unwrap(), level.parse().unwrap());
    let start = Instant::now();
    while start.elapsed() < length {
        platform::play_tone((0..48_000).map(|n| {
            let phase = std::f32::consts::TAU * hz * n as f32 / 48_000.;
            (phase.sin() * level * 32767.) as i16
        }));
    }
}

#[test]
#[ignore = "helper process for chosen_apps_are_the_only_other_sound"]
fn note() {
    play_note(Duration::from_secs(40));
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn helper(exe: &Path, test: &str, (hz, level): (u32, f32)) -> Process {
    Process(
        Command::new(exe)
            .args(["--exact", test, "--ignored", "--nocapture"])
            .env(NOTE, format!("{hz} {level}"))
            .env("RECLIP_TEST_FREEZE", exe.with_extension("never"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

/// The strength of one frequency, on the same scale as a note's level.
fn strength(sounds: &[Arc<Sound>], hz: u32) -> f32 {
    let samples: Vec<f32> = sounds
        .iter()
        .flat_map(|sound| sound.pcm.as_chunks::<4>().0)
        .map(|frame| f32::from(i16::from_le_bytes([frame[0], frame[1]])) / 32768.)
        .collect();
    // Look at the loudest tenth of a second. Notes repeat with short gaps.
    samples
        .as_chunks::<4800>()
        .0
        .iter()
        .map(|block| {
            let (mut x, mut y) = (0., 0.);
            for (n, sample) in block.iter().enumerate() {
                let phase = std::f32::consts::TAU * hz as f32 * n as f32 / 48_000.;
                x += sample * phase.cos();
                y += sample * phase.sin();
            }
            2. * x.hypot(y) / block.len() as f32
        })
        .fold(0., f32::max)
}

/// What the editor's player sends to the speakers for one clip. This process
/// must have no helpers left, because their notes would count as well.
fn played(path: &Path, mix: Option<TrackMix>) -> Vec<Arc<Sound>> {
    let player = reclip_media::Player::open_with_mix(path.to_owned(), 160, mix);
    player.set_volume(1.);
    player.set_playing(true);
    let stop = AtomicBool::new(false);
    let mut heard = Vec::new();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(2_500));
            stop.store(true, Ordering::Release);
        });
        let source = AudioSource::App(std::process::id());
        platform::capture_audio(source, None, &stop, || (), |s| heard.push(Arc::new(s))).unwrap();
    });
    heard
}

#[test]
#[ignore = "captures a temporary window and plays three quiet notes"]
fn chosen_apps_are_the_only_other_sound() {
    let temp = tempfile::tempdir().unwrap();
    let this = std::env::current_exe().unwrap();
    let copy = |name: &str| -> PathBuf {
        let path = temp.path().join(name);
        std::fs::copy(&this, &path).unwrap();
        path
    };
    let (chosen, other) = (copy("Chosen App.exe"), copy("Other.exe"));
    let mut game = helper(&this, "controller::tests::capture_target", GAME);
    let hwnd: u64 = BufReader::new(game.0.stdout.take().unwrap())
        .lines()
        .find_map(|line| line.unwrap().split_once("hwnd=")?.1.trim().parse().ok())
        .unwrap();
    let app = helper(&chosen, "session::live::note", CHOSEN);
    let other = helper(&other, "session::live::note", OTHER);
    let window = GameWindow {
        hwnd,
        pid: game.0.id(),
        title: "Target".into(),
        exe: this.file_name().unwrap().to_string_lossy().into_owned(),
    };
    let settings = Settings {
        folder: temp.path().to_owned(),
        microphone: false,
        quality: Quality::Custom,
        custom_quality: CustomQuality {
            height: 720,
            fps: 60,
            mbps: 7,
        },
        // This test process started the game, like a launcher.
        apps: vec![
            AppSound::new("chosen app.exe"),
            AppSound::new(window.exe.clone()),
        ],
        mix: RecordingMix {
            separate_tracks: true,
            suppression: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let pid = window.pid;
    let (tx, rx) = mpsc::channel();
    let border = CaptureBorder::default();
    let mut session = Session::start(
        1,
        window,
        &settings,
        border,
        Default::default(),
        None,
        tx.clone(),
    )
    .unwrap();
    let plan = || crate::apps::plan(&platform::processes().unwrap(), &settings, pid);
    let wait = |session: &mut Session, ready: &dyn Fn(&Session) -> bool| {
        let start = Instant::now();
        while !ready(session) {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out");
            for input in rx.try_iter() {
                match input {
                    Input::Started(_, State::Recording { width, fps, .. }) => {
                        println!("recording {width} wide at {fps} fps");
                        session.sync_apps(plan(), &tx);
                    }
                    Input::AppAudio(_, pid, issue) => {
                        assert_eq!(issue, None);
                        session.app_result(pid, issue);
                    }
                    Input::Audio(_, Some(error)) => panic!("{error}"),
                    Input::Ended(_, result) => panic!("capture ended: {result:?}"),
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
    };
    let heard = |session: &Session| {
        let clip = session.replay.lock().recent(None);
        clip.is_some_and(|c| c.apps.iter().any(|a| strength(&a.sounds, CHOSEN.0) > 0.01))
    };
    wait(&mut session, &heard);
    let from = session.replay.lock().buffered_ms();
    wait(&mut session, &|s| {
        s.replay.lock().buffered_ms() > from + 4_000
    });
    assert_eq!(
        session.app_status(&settings.apps),
        [AppStatus::Live, AppStatus::HoldsGame]
    );

    let clip = session.replay.lock().recent(None).unwrap();
    assert_eq!(clip.apps.len(), 1);
    let (game_sound, app_sound) = (&clip.sounds, &clip.apps[0].sounds);
    for (name, sounds, own) in [("game", game_sound, GAME), ("app", app_sound, CHOSEN)] {
        for note in [GAME, CHOSEN, OTHER] {
            let level = strength(sounds, note.0);
            println!("{name} capture, {} Hz: {level:.4}", note.0);
            if note == own {
                assert!((level / note.1 - 1.).abs() < 0.2, "{name} level {level}");
            } else {
                assert!(level < 0.001, "{name} capture has {} Hz", note.0);
            }
        }
    }

    // Add a voice, because no test may open the real microphone.
    let mut clip = clip;
    let start = clip.pictures[0].pts;
    clip.mic = (0..40)
        .map(|block| {
            let first = block * 4800;
            let samples = (first..first + 4800).flat_map(|n| {
                let phase = std::f32::consts::TAU * 700. * n as f32 / 48_000.;
                ((phase.sin() * VOICE * 32767.) as i16).to_le_bytes()
            });
            Arc::new(Sound {
                pts: start + block as u64 * crate::replay::SECOND / 10,
                pcm: samples.collect(),
            })
        })
        .collect();
    let mut plain = clip.clone();
    plain.apps.clear();

    // The saved clip keeps the app on a track of its own.
    let saved = mux::save_recording(
        clip,
        temp.path(),
        "Test",
        chrono::Local::now(),
        settings.mix,
    );
    let path = saved.unwrap().path;
    let info = reclip_media::probe(&path).unwrap();
    println!("{info:?}");
    assert_eq!(info.audio_tracks, 4);
    assert!(info.app_audio() && info.height <= 720);
    let peak = |path: &Path, mix: TrackMix| {
        let info = reclip_media::probe(path).unwrap();
        let peaks = reclip_media::waveform(path, &info, mix, || false);
        let mut peaks = peaks.unwrap().unwrap();
        peaks.sort_unstable();
        // Ignore short overshoots that AAC adds where a note starts or ends.
        f32::from(peaks[peaks.len() * 98 / 100]) / 255.
    };
    let only = |game, mic, apps| TrackMix {
        game,
        mic,
        apps: Some(apps),
    };
    let near = |value: f32, level: f32| (value - level).abs() < 0.012;
    let whole = peak(&path, info.recorded_mix());
    assert!(near(whole, GAME.1 + VOICE + CHOSEN.1), "{whole}");
    // Windows plays and exports the same track that the waveform reads.
    for (mix, level) in [
        (only(100, 0, 0), GAME.1),
        (only(0, 100, 0), VOICE),
        (only(0, 0, 100), CHOSEN.1),
        (only(50, 0, 100), GAME.1 / 2. + CHOSEN.1),
        (only(50, 100, 100), GAME.1 / 2. + VOICE + CHOSEN.1),
    ] {
        let read = peak(&path, mix);
        assert!(near(read, level), "{mix:?} reads {read}");
        let options = ExportOptions {
            mix: Some(mix),
            ..reclip_media::Quality::Compact.into()
        };
        let share = reclip_media::export(&path, temp.path(), 0, u64::MAX, options, |_| {});
        let share = share.unwrap();
        let shared = reclip_media::probe(&share).unwrap();
        assert!(shared.audio_tracks == 1 && !shared.split_audio);
        let heard = peak(&share, TrackMix::default());
        println!("{mix:?} exports at {heard:.3}, expected {level:.3}");
        assert!(near(heard, level));
    }

    let four = path;

    // A recording without apps still has the original three tracks.
    let when = chrono::Local::now();
    let saved = mux::save_recording(plain, temp.path(), "Plain", when, settings.mix);
    let path = saved.unwrap().path;
    // Version 0.1 gave the mix and game tracks the same bitrate.
    let old = temp.path().join("Old.mp4");
    let mut bytes = std::fs::read(&path).unwrap();
    let [alike, distinct] = [160_000u32, 144_000].map(|rate| [rate.to_be_bytes(); 2].concat());
    let found: Vec<_> = (0..bytes.len() - 8)
        .filter(|&at| bytes[at..at + 8] == distinct)
        .collect();
    assert_eq!(found.len(), 1);
    bytes[found[0]..found[0] + 8].copy_from_slice(&alike);
    std::fs::write(&old, bytes).unwrap();
    for path in [&path, &old] {
        let info = reclip_media::probe(path).unwrap();
        assert!(info.audio_tracks == 3 && info.split_audio && !info.app_audio());
        assert!(near(peak(path, info.recorded_mix()), GAME.1 + VOICE));
        for (mix, level) in [
            (TrackMix::new(100, 0), GAME.1),
            (TrackMix::new(0, 100), VOICE),
            (TrackMix::new(50, 100), GAME.1 / 2. + VOICE),
        ] {
            let read = peak(path, mix);
            assert!(near(read, level), "{mix:?} reads {read}");
            let options = ExportOptions {
                mix: Some(mix),
                ..reclip_media::Quality::Compact.into()
            };
            let share = reclip_media::export(path, temp.path(), 0, u64::MAX, options, |_| {});
            let heard = peak(&share.unwrap(), TrackMix::default());
            println!("three tracks, {mix:?} exports at {heard:.3}, expected {level:.3}");
            assert!(near(heard, level));
        }
    }

    // Closing the app keeps what it said. Turning it off does not.
    drop(app);
    session.sync_apps(plan(), &tx);
    assert_eq!(session.app_status(&settings.apps)[0], AppStatus::NotRunning);
    assert!(session.apps.is_empty() && heard(&session));
    session.stop_app("CHOSEN APP.exe");
    let clip = session.replay.lock().recent(None).unwrap();
    assert!(clip.apps.is_empty() && !clip.sounds.is_empty());
    session.join();

    // The player uses the mix by default, never whichever track is first.
    drop((game, other));
    for (path, apps) in [(&four, CHOSEN.1), (&path, 0.), (&old, 0.)] {
        let quiet_game = TrackMix {
            game: 0,
            ..reclip_media::probe(path).unwrap().recorded_mix()
        };
        for (mix, game) in [(None, GAME.1), (Some(quiet_game), 0.)] {
            let sounds = played(path, mix);
            for (hz, level) in [(GAME.0, game), (CHOSEN.0, apps), (700, VOICE)] {
                let heard = strength(&sounds, hz);
                println!("player with {mix:?}, {hz} Hz: {heard:.3}, expected {level:.3}");
                assert!((heard - level).abs() < 0.005 + level * 0.1);
            }
        }
    }
}
