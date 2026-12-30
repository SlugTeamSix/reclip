//! One synchronous HTTPS GET on a short-lived worker. Use the Windows proxy
//! configuration and certificate store. No update binaries or browser session.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::LazyLock,
    time::{Duration, Instant},
};

use windows_sys::{Win32::Networking::WinHttp::*, core::w};

use super::{Failure, HOST, MAX_BODY, Outcome, PATH, response};

// Only check and retain the module on the first request. A PC without
// WinHTTP can still launch the recorder, play clips and save replays.
static AVAILABLE: LazyLock<bool> = LazyLock::new(|| {
    crate::platform::require_system_library(
        "winhttp.dll",
        &[
            c"WinHttpCloseHandle",
            c"WinHttpConnect",
            c"WinHttpOpen",
            c"WinHttpOpenRequest",
            c"WinHttpQueryHeaders",
            c"WinHttpReadData",
            c"WinHttpReceiveResponse",
            c"WinHttpSendRequest",
            c"WinHttpSetOption",
            c"WinHttpSetTimeouts",
        ],
    )
    .is_ok()
});

struct Handle(*mut c_void);

impl Handle {
    fn new(ptr: *mut c_void) -> Result<Self, Failure> {
        if ptr.is_null() {
            Err(Failure::Unavailable)
        } else {
            Ok(Self(ptr))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Each successful WinHTTP open transfers one unique handle.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

fn check(ok: i32) -> Result<(), Failure> {
    if ok == 0 {
        Err(Failure::Unavailable)
    } else {
        Ok(())
    }
}

fn entity_tag(request: &Handle) -> Option<String> {
    let mut text = [0u16; 128];
    let mut len = size_of_val(&text) as u32;
    // SAFETY: WinHTTP takes the buffer length in bytes and returns the
    // length excluding the terminating NUL for a successful string query.
    let ok = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_ETAG,
            null(),
            text.as_mut_ptr().cast(),
            &mut len,
            null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    String::from_utf16(text.get(..len as usize / 2)?).ok()
}

pub(super) fn get(etag: Option<&str>) -> Outcome {
    if !*AVAILABLE {
        return Err(Failure::Unavailable);
    }
    let mut headers = String::from("Accept: application/vnd.github+json\r\n");
    if let Some(tag) = etag {
        headers.push_str(&format!("If-None-Match: {tag}\r\n"));
    }
    let headers: Vec<_> = headers.encode_utf16().chain([0]).collect();
    let host: Vec<_> = HOST.encode_utf16().chain([0]).collect();
    let path: Vec<_> = PATH.encode_utf16().chain([0]).collect();
    let deadline = Instant::now() + Duration::from_secs(20);
    // SAFETY: This is a synchronous session. Strings are NUL-terminated and all
    // buffers live through the call using them. Child handles close first.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Reclip"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        check(WinHttpSetTimeouts(session.0, 4000, 5000, 5000, 6000))?;
        let connection = Handle::new(WinHttpConnect(
            session.0,
            host.as_ptr(),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let disabled =
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_REDIRECTS;
        check(WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const disabled).cast(),
            size_of::<u32>() as u32,
        ))?;
        check(WinHttpSendRequest(
            request.0,
            headers.as_ptr(),
            u32::MAX,
            null(),
            0,
            0,
            0,
        ))?;
        check(WinHttpReceiveResponse(request.0, null_mut()))?;
        let mut code = 0u32;
        let mut size = size_of::<u32>() as u32;
        check(WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut code).cast(),
            &mut size,
            null_mut(),
        ))?;
        if code != 200 {
            return response(code, &[], None, etag.is_some());
        }
        let mut body = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        loop {
            if Instant::now() >= deadline {
                return Err(Failure::Unavailable);
            }
            let mut read = 0;
            check(WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            ))?;
            if read == 0 {
                return response(code, &body, entity_tag(&request), etag.is_some());
            }
            if body.len() + read as usize > MAX_BODY {
                return Err(Failure::Unavailable);
            }
            body.extend_from_slice(&buffer[..read as usize]);
        }
    }
}
