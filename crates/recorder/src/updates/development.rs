//! Non-Windows development only. The portable Windows app uses WinHTTP.
use std::process::{Command, Stdio};

use super::{Failure, HOST, MAX_BODY, Outcome, PATH, response};

pub(super) fn get(etag: Option<&str>) -> Outcome {
    let mut command = Command::new("curl");
    command.args([
        "-q", // Ignore user configuration, including credentials and redirects.
        "--silent",
        "--proto",
        "=https",
        "--connect-timeout",
        "5",
        "--max-time",
        "20",
        "--max-filesize",
        &MAX_BODY.to_string(),
        "--user-agent",
        "Reclip",
        "--header",
        "Accept: application/vnd.github+json",
        "--write-out",
        "\n%{http_code}:%header{etag}",
    ]);
    if let Some(tag) = etag {
        command.args(["--header", &format!("If-None-Match: {tag}")]);
    }
    let output = command
        .arg(format!("https://{HOST}{PATH}"))
        .stdin(Stdio::null())
        .output()
        .map_err(|_| Failure::Unavailable)?;
    if !output.status.success() {
        return Err(Failure::Unavailable);
    }
    let (body, footer) = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|s| s.rsplit_once('\n'))
        .ok_or(Failure::Unavailable)?;
    let (code, returned) = footer.split_once(':').ok_or(Failure::Unavailable)?;
    let code = code.parse().map_err(|_| Failure::Unavailable)?;
    response(
        code,
        body.as_bytes(),
        Some(returned.to_owned()),
        etag.is_some(),
    )
}
