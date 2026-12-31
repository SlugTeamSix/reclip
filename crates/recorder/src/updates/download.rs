//! Fetch a release's setup program in a helper process, like the release
//! check. It talks to the recorder in short JSON lines on a private pipe.
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::Path,
    time::Duration,
};

use reclip_core::updates::Release;
use serde::{Deserialize, Serialize};

use super::{
    Failure,
    package::{self, MANIFEST, MAX_MANIFEST, Package, Problem, SETUP, Sha256},
    transport::{Request, fetch},
};

pub const FLAG: &str = "--download-update";

const HOST: &str = "github.com";
const PATH: &str = "/ihyajb/reclip/releases/download";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    Percent(u8),
    Done(Result<(), Problem>),
}

impl From<Failure> for Problem {
    fn from(_: Failure) -> Self {
        Problem::Offline
    }
}

pub fn serve(args: &[OsString]) {
    let result = match args {
        [tag, folder] => match tag.to_str().and_then(Release::parse) {
            Some(release) => run(&release, Path::new(folder)),
            None => Err(Problem::Missing),
        },
        _ => Err(Problem::Missing),
    };
    send(&Message::Done(result));
}

fn send(message: &Message) {
    let mut output = io::stdout().lock();
    let _ = serde_json::to_writer(&mut output, message);
    let _ = output.write_all(b"\n");
    let _ = output.flush();
}

/// Whether an earlier run already stored this release, ready to install.
fn ready(release: &Release, folder: &Path) -> bool {
    package::stored(folder, release)
        .and_then(|package| package.open(&folder.join(SETUP)))
        .is_ok()
}

fn run(release: &Release, folder: &Path) -> Result<(), Problem> {
    if ready(release, folder) {
        return Ok(());
    }
    fs::create_dir_all(folder)?;
    let mut manifest = Vec::new();
    get(release, MANIFEST, MAX_MANIFEST, 20, |bytes| {
        manifest.extend_from_slice(bytes);
        Ok(())
    })?;
    let package = Package::read(&manifest, release)?;

    let partial = folder.join("download.part");
    let mut file = File::create(&partial)?;
    let mut hash = Sha256::new();
    let (mut size, mut shown) = (0, 0);
    send(&Message::Percent(0));
    get(release, SETUP, package.size, 15 * 60, |bytes| {
        file.write_all(bytes)?;
        hash.update(bytes);
        size += bytes.len() as u64;
        let percent = (size * 100 / package.size) as u8;
        if percent > shown {
            shown = percent;
            send(&Message::Percent(percent));
        }
        Ok(())
    })?;
    if !package.matches(size, hash.finish()) {
        drop(file);
        let _ = fs::remove_file(&partial);
        return Err(Problem::Untrusted);
    }
    file.sync_all()?;
    drop(file);
    fs::rename(&partial, folder.join(SETUP))?;
    fs::write(folder.join(MANIFEST), &manifest)?;
    Ok(())
}

fn get(
    release: &Release,
    name: &str,
    limit: u64,
    seconds: u64,
    body: impl FnMut(&[u8]) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let request = Request {
        host: HOST,
        path: &format!("{PATH}/{}/{name}", release.tag()),
        headers: "",
        redirects: true,
        limit,
        time: Duration::from_secs(seconds),
    };
    match fetch(&request, body)?.0 {
        200 => Ok(()),
        404 => Err(Problem::Missing),
        _ => Err(Problem::Offline),
    }
}
