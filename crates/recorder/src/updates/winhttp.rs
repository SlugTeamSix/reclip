//! Synchronous HTTPS GET requests on a short-lived helper process. Use the
//! Windows proxy configuration and certificate store. No browser session.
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

/// Builds for testing updates ask a local server over plain HTTP instead of
/// GitHub, such as `127.0.0.1:8765`. Release.ps1 never makes one of those.
const TEST_SERVER: Option<&str> = option_env!("RECLIP_TEST_SERVER");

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

pub(super) struct Request<'a> {
    pub host: &'a str,
    pub path: &'a str,
    pub headers: &'a str,
    /// Release files live on another host. WinHTTP never follows a redirect
    /// from HTTPS to plain HTTP.
    pub redirects: bool,
    pub limit: u64,
    pub time: Duration,
}

/// Return the status code and entity tag. Only a 200 response has its body
/// read, in pieces. The body's reader can stop the transfer with its own error.
pub(super) fn fetch<E: From<Failure>>(
    ask: &Request,
    mut body: impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<(u32, Option<String>), E> {
    if !*AVAILABLE {
        return Err(Failure::Unavailable.into());
    }
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (host, port, secure) = match TEST_SERVER.and_then(|server| server.split_once(':')) {
        Some((host, port)) => (host, port.parse().map_err(|_| Failure::Unavailable)?, 0),
        None => (ask.host, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_FLAG_SECURE),
    };
    let (host, path, headers) = (wide(host), wide(ask.path), wide(ask.headers));
    let deadline = Instant::now() + ask.time;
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
        let connection = Handle::new(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            path.as_ptr(),
            null(),
            null(),
            null(),
            secure,
        ))?;
        let mut disabled = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        if !ask.redirects {
            disabled |= WINHTTP_DISABLE_REDIRECTS;
        }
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
            return Ok((code, None));
        }
        let mut total = 0;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            if Instant::now() >= deadline {
                return Err(Failure::Unavailable.into());
            }
            let mut read = 0;
            check(WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            ))?;
            if read == 0 {
                return Ok((code, entity_tag(&request)));
            }
            total += u64::from(read);
            if total > ask.limit {
                return Err(Failure::Unavailable.into());
            }
            body(&buffer[..read as usize])?;
        }
    }
}

pub(super) fn get(etag: Option<&str>) -> Outcome {
    let mut headers = String::from("Accept: application/vnd.github+json\r\n");
    if let Some(tag) = etag {
        headers.push_str(&format!("If-None-Match: {tag}\r\n"));
    }
    let mut body = Vec::new();
    let request = Request {
        host: HOST,
        path: PATH,
        headers: &headers,
        redirects: false,
        limit: MAX_BODY as u64,
        time: Duration::from_secs(20),
    };
    let (code, tag) = fetch(&request, |bytes| {
        body.extend_from_slice(bytes);
        Ok::<_, Failure>(())
    })?;
    response(code, &body, tag, etag.is_some())
}
