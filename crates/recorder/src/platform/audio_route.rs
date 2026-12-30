//! Select the allowed endpoint before opening any devices. A failed input
//! must never fall back to playback, or game capture to an unrelated process.
use reclip_core::Audio;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSource {
    Game(u32),
    /// Another chosen app. It has the same limits as the game.
    App(u32),
    System,
    Microphone,
}

impl AudioSource {
    pub fn playback(scope: Audio, pid: u32) -> Option<Self> {
        match scope {
            Audio::Game => Some(Self::Game(pid)),
            Audio::System => Some(Self::System),
            Audio::Off => None,
        }
    }
}

#[cfg(any(windows, test))]
pub(super) use routing::*;

#[cfg(any(windows, test))]
mod routing {
    use super::AudioSource;
    use anyhow::{Context, Result};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Device {
        Input,
        Output,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Route {
        /// One process and everything it started.
        Process(u32),
        FollowDefault(Device),
        FixedDefault(Device),
    }

    pub fn start<T>(
        source: AudioSource,
        stop: &AtomicBool,
        mut open: impl FnMut(Route) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        if stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        let device = match source {
            AudioSource::Game(pid) | AudioSource::App(pid) => return open(Route::Process(pid)),
            AudioSource::System => Device::Output,
            AudioSource::Microphone => Device::Input,
        };
        match open(Route::FollowDefault(device)) {
            Ok(stream) => Ok(stream),
            Err(_) if stop.load(Ordering::Acquire) => Ok(None),
            Err(error) => open(Route::FixedDefault(device)).with_context(|| {
                let name = match device {
                    Device::Input => "microphone",
                    Device::Output => "output",
                };
                format!("Automatic routing failed ({error}). Cannot open the default {name}")
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn playback_and_microphone_cannot_fall_back_to_each_other() {
        let stop = AtomicBool::new(false);
        assert_eq!(AudioSource::playback(Audio::Off, 17), None);
        let mut attempts = vec![];
        let mut open = |route| {
            attempts.push(route);
            if let Route::FixedDefault(_) = route {
                return Ok(Some(route));
            }
            bail!("stream could not start")
        };
        let game = AudioSource::playback(Audio::Game, 17).unwrap();
        let system = AudioSource::playback(Audio::System, 17).unwrap();
        assert!(start(game, &stop, &mut open).is_err());
        assert!(start(AudioSource::App(23), &stop, &mut open).is_err());
        assert_eq!(
            start(system, &stop, &mut open).unwrap(),
            Some(Route::FixedDefault(Device::Output))
        );
        assert_eq!(
            start(AudioSource::Microphone, &stop, &mut open).unwrap(),
            Some(Route::FixedDefault(Device::Input))
        );
        assert_eq!(
            attempts,
            [
                Route::Process(17),
                Route::Process(23),
                Route::FollowDefault(Device::Output),
                Route::FixedDefault(Device::Output),
                Route::FollowDefault(Device::Input),
                Route::FixedDefault(Device::Input)
            ]
        );
    }

    #[test]
    fn a_started_or_cancelled_stream_never_opens_a_second_device() {
        let stop = AtomicBool::new(false);
        let first = Route::FollowDefault(Device::Input);
        for result in [Some(first), None] {
            let stream = start(AudioSource::Microphone, &stop, |route| {
                assert_eq!(route, first);
                Ok(result)
            });
            assert_eq!(stream.unwrap(), result);
        }
        let cancelled = start::<()>(AudioSource::Microphone, &stop, |route| {
            assert_eq!(route, first);
            stop.store(true, Ordering::Release);
            bail!("device disappeared during activation")
        });
        assert!(cancelled.unwrap().is_none());
        assert!(
            start::<()>(AudioSource::Game(7), &stop, |_| panic!("already stopped"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn both_startup_failures_reach_the_session() {
        let error = start::<()>(AudioSource::System, &AtomicBool::new(false), |route| {
            bail!("{route:?} unavailable")
        })
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("FollowDefault(Output) unavailable"));
        assert!(message.contains("FixedDefault(Output) unavailable"));
    }
}
