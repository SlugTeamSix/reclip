//! Keep Windows HTTP, proxy and TLS allocations out of the resident recorder.
//! The recorder runs itself once with --query-releases at reduced priority.
//! Only the small, typed comparison result comes back on its private pipe.
use std::{
    io::{self, Read},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    ptr::null,
    sync::Arc,
};

use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CreateEventW, SetEvent,
        WaitForMultipleObjects,
    },
};

use super::{Failure, Outcome, transport, valid_etag};

pub(crate) const FLAG: &str = "--query-releases";

/// This path never opens a window or touches capture, the tray or preferences.
pub(crate) fn serve(tag: Option<&str>) {
    let result = transport::get(tag.filter(|value| valid_etag(value)));
    let _ = serde_json::to_writer(io::stdout().lock(), &result);
}

/// Dropping the controller's half interrupts an in-progress wait. The worker
/// retains its own reference to keep the handle open until the wait returns.
pub(super) struct Cancel(Arc<OwnedHandle>);

impl Drop for Cancel {
    fn drop(&mut self) {
        // SAFETY: This owns a live manual-reset event.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

pub(super) fn prepare(
    tag: Option<String>,
) -> io::Result<(Cancel, impl FnOnce() -> Outcome + Send + 'static)> {
    // SAFETY: Default security, initially unsignaled, unnamed, non-inheritable.
    let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateEventW transferred ownership of one non-null handle.
    let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
    Ok((Cancel(stop.clone()), move || {
        let exe = std::env::current_exe().map_err(|_| Failure::Unavailable)?;
        let child = Command::new(exe)
            .arg(FLAG)
            .args(tag.as_deref().filter(|s| valid_etag(s)))
            .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Failure::Unavailable)?;
        wait_for_result(child, &stop)
    }))
}

fn wait_for_result(mut child: Child, stop: &OwnedHandle) -> Outcome {
    // The reply contains at most one short release tag and one entity tag,
    // well under the pipe capacity. Bound the wait even on a broken proxy.
    let handles = [child.as_raw_handle(), stop.as_raw_handle()];
    // SAFETY: Both handles stay live for this non-alertable wait.
    let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 25_000) };
    if result != WAIT_OBJECT_0 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Failure::Unavailable);
    }
    if !child.wait().is_ok_and(|status| status.success()) {
        return Err(Failure::Unavailable);
    }
    let reply = child.stdout.take().ok_or(Failure::Unavailable)?;
    read_reply(reply)
}

fn read_reply(reply: impl Read) -> Outcome {
    // Accept a single complete message. Never read an unbounded stream from
    // a child or accept a valid prefix of an oversized response.
    let mut bytes = Vec::new();
    reply
        .take(1025)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Unavailable)?;
    if bytes.len() > 1024 {
        return Err(Failure::Unavailable);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::Unavailable)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::Feed;

    #[test]
    fn helper_pipe_rejects_invalid_and_oversized_replies() {
        for message in [
            r#""#,
            r#"{"Ok":{"Checked":{"available":"https://example.org","etag":null}}}"#,
            r#"{"Ok":"Unchanged"}{}"#,
        ] {
            assert_eq!(read_reply(message.as_bytes()), Err(Failure::Unavailable));
        }
        let mut bytes = serde_json::to_vec(&Outcome::Ok(Feed::Unchanged)).unwrap();
        assert_eq!(read_reply(bytes.as_slice()), Ok(Feed::Unchanged));
        bytes.resize(1025, b' ');
        assert_eq!(read_reply(bytes.as_slice()), Err(Failure::Unavailable));
    }
}
