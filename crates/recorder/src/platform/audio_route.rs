//! Only All apps may try a second output during startup. Once a stream has
//! started, capture errors go through the session's normal reconnect policy.
use anyhow::{Context, Result};
use reclip_core::Audio;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Route {
    Game(u32),
    FollowDefault,
    FixedDefault,
}

pub(super) fn start<T>(
    pid: u32,
    scope: Audio,
    stop: &AtomicBool,
    mut open: impl FnMut(Route) -> Result<Option<T>>,
) -> Result<Option<T>> {
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    match scope {
        Audio::Off => Ok(None),
        Audio::Game => open(Route::Game(pid)),
        Audio::System => match open(Route::FollowDefault) {
            Ok(stream) => Ok(stream),
            Err(_) if stop.load(Ordering::Acquire) => Ok(None),
            Err(error) => open(Route::FixedDefault).with_context(|| {
                format!("Automatic audio routing failed ({error}). Cannot start the current output")
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    #[test]
    fn only_system_audio_can_fall_back_to_the_current_device() {
        let stop = AtomicBool::new(false);
        let mut attempts = vec![];
        let mut open = |route| {
            attempts.push(route);
            if route == Route::FixedDefault {
                return Ok(Some(route));
            }
            bail!("stream could not start")
        };
        assert_eq!(start(17, Audio::Off, &stop, &mut open).unwrap(), None);
        assert!(start(17, Audio::Game, &stop, &mut open).is_err());
        assert_eq!(
            start(17, Audio::System, &stop, &mut open).unwrap(),
            Some(Route::FixedDefault)
        );
        assert_eq!(
            attempts,
            [Route::Game(17), Route::FollowDefault, Route::FixedDefault]
        );
    }

    #[test]
    fn a_started_or_cancelled_stream_never_opens_a_second_device() {
        let stop = AtomicBool::new(false);
        for result in [Some(Route::FollowDefault), None] {
            let stream = start(7, Audio::System, &stop, |route| {
                assert_eq!(route, Route::FollowDefault);
                Ok(result)
            });
            assert_eq!(stream.unwrap(), result);
        }
        let cancelled = start::<()>(7, Audio::System, &stop, |route| {
            assert_eq!(route, Route::FollowDefault);
            stop.store(true, Ordering::Release);
            bail!("device disappeared during activation")
        });
        assert!(cancelled.unwrap().is_none());
        assert!(
            start::<()>(7, Audio::Game, &stop, |_| panic!("already stopped"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn both_startup_failures_reach_the_session() {
        let error = start::<()>(9, Audio::System, &AtomicBool::new(false), |route| {
            bail!("{route:?} unavailable")
        })
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("FollowDefault unavailable"));
        assert!(message.contains("FixedDefault unavailable"));
    }
}
