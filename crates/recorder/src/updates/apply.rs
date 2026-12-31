//! Replace an installed Reclip. This runs as a copy of the old recorder in
//! another folder. It waits for Reclip to close, keeps both old programs, runs
//! the setup program and starts the new version. If that version doesn't
//! report back, the old programs return and start again.
//!
//! The old version runs this against programs it has never seen. Every later
//! release has to keep answering `--version` and `--after-update` this way.
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use reclip_core::{log, updates::Release};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use super::package::{self, SETUP};

pub const FLAG: &str = "--apply-update";
/// Passed to the new version, which prints READY once it can record.
pub const AFTER: &str = "--after-update";
/// Passed to the old version with the release that didn't work.
pub const FAILED: &str = "--update-failed";
pub const READY: &str = "ready";

const RECORDER: &str = "reclip.exe";
const PROGRAMS: [&str; 2] = [RECORDER, "reclip-gallery.exe"];

/// An export or a save on a slow drive can hold up closing.
const CLOSING: Duration = Duration::from_secs(10 * 60);
const SETTING_UP: Duration = Duration::from_secs(5 * 60);
/// A virus scanner may read the new programs before they can start.
const STARTING: Duration = Duration::from_secs(60);

pub fn announce() {
    let mut output = io::stdout().lock();
    let _ = writeln!(output, "{READY}");
    let _ = output.flush();
}

pub fn serve(args: &[OsString]) {
    log::start("updater");
    if let Err(error) = run(args) {
        log::write(format_args!("The update can't start. {error:#}"));
    }
}

fn run(args: &[OsString]) -> Result<()> {
    let [tag, target] = args else {
        bail!("Missing arguments");
    };
    let release = tag.to_str().and_then(Release::parse).context("Bad tag")?;
    let target = Path::new(target);
    let exe = std::env::current_exe()?;
    let folder = exe.parent().context("No folder")?;
    let package = package::stored(folder, &release)?;
    // Hold the checked file so nothing can swap it before it runs.
    let _held = package.open(&folder.join(SETUP))?;
    announce();
    let mut line = String::new();
    io::stdin().lock().take(64).read_line(&mut line)?;
    let gallery = match line.trim_end() {
        "gallery" => true,
        "tray" => false,
        // Reclip kept running after all.
        _ => return Ok(()),
    };
    log::write(format_args!(
        "Updating {} to {}",
        reclip_core::VERSION,
        release.version()
    ));
    match replace(&release, folder, target, gallery) {
        Ok(()) => log::write("The new version is running"),
        Err(error) => {
            log::write(format_args!("The update failed. {error:#}"));
            open(target, gallery)
                .args([FAILED, &release.tag()])
                .spawn()
                .context("The earlier version can't start")?;
        }
    }
    Ok(())
}

fn replace(release: &Release, folder: &Path, target: &Path, gallery: bool) -> Result<()> {
    wait_until_closed(target, CLOSING)?;
    let previous = folder.join("previous");
    fs::create_dir_all(&previous)?;
    for name in PROGRAMS {
        fs::copy(target.join(name), previous.join(name))
            .with_context(|| format!("Can't keep a copy of {name}"))?;
    }
    let result = set_up(folder, target)
        .and_then(|()| check_versions(release, target))
        .and_then(|()| start(target, gallery));
    if result.is_err() {
        restore(&previous, target)?;
    }
    result
}

/// Windows refuses to open a program for writing while any copy of it runs.
fn wait_until_closed(target: &Path, limit: Duration) -> Result<()> {
    let start = Instant::now();
    for name in PROGRAMS {
        loop {
            let error = match File::options()
                .write(true)
                .share_mode(0)
                .open(target.join(name))
            {
                Ok(_) => break,
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => error,
            };
            if start.elapsed() >= limit {
                return Err(error).with_context(|| format!("{name} is still in use"));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

fn set_up(folder: &Path, target: &Path) -> Result<()> {
    let option = |name: &str, path: &Path| {
        let mut text = OsString::from(name);
        text.push(path);
        text
    };
    let mut setup = Command::new(folder.join(SETUP))
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/NOCANCEL",
            "/SP-",
        ])
        .arg(option("/DIR=", target))
        .arg(option("/LOG=", &log::folder().join("setup.log")))
        .spawn()
        .context("Can't run the setup program")?;
    let status = finish(&mut setup, SETTING_UP)?;
    ensure!(status.success(), "The setup program stopped with {status}");
    Ok(())
}

fn finish(child: &mut Child, limit: Duration) -> Result<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Took longer than {} seconds", limit.as_secs());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn check_versions(release: &Release, target: &Path) -> Result<()> {
    for name in PROGRAMS {
        let mut child = Command::new(target.join(name))
            .arg("--version")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("{name} can't start"))?;
        finish(&mut child, STARTING)?;
        let mut text = String::new();
        if let Some(output) = child.stdout.take() {
            output.take(256).read_to_string(&mut text)?;
        }
        let version = text.trim_end().rsplit(' ').next();
        ensure!(
            version == Some(release.version().to_string().as_str()),
            "{name} reports {text:?}"
        );
    }
    Ok(())
}

fn open(target: &Path, gallery: bool) -> Command {
    let mut command = Command::new(target.join(RECORDER));
    command.current_dir(target).stdin(Stdio::null());
    if !gallery {
        command.arg("--tray");
    }
    command
}

fn start(target: &Path, gallery: bool) -> Result<()> {
    let mut child = open(target, gallery)
        .arg(AFTER)
        .stdout(Stdio::piped())
        .spawn()
        .context("The new version can't start")?;
    let output = child.stdout.take().context("No output")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(output.take(64)).read_line(&mut line);
        let _ = tx.send(line.trim_end() == READY);
    });
    if rx.recv_timeout(STARTING) == Ok(true) {
        return Ok(());
    }
    let _ = child.kill();
    let status = child.wait()?;
    bail!("The new version didn't finish starting ({status})")
}

fn restore(previous: &Path, target: &Path) -> Result<()> {
    // The new gallery closes by itself once its recorder is gone.
    wait_until_closed(target, Duration::from_secs(30))?;
    for name in PROGRAMS {
        fs::copy(previous.join(name), target.join(name))
            .with_context(|| format!("Can't restore {name}"))?;
    }
    log::write("Restored the earlier version");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_in_use_holds_up_the_update_and_is_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let (previous, target) = (temp.path().join("previous"), temp.path().join("app"));
        for folder in [&previous, &target] {
            fs::create_dir(folder).unwrap();
        }
        for name in PROGRAMS {
            fs::write(previous.join(name), b"old").unwrap();
            fs::write(target.join(name), b"new").unwrap();
        }
        let running = File::open(target.join(PROGRAMS[1])).unwrap();
        assert!(wait_until_closed(&target, Duration::from_millis(200)).is_err());
        drop(running);
        restore(&previous, &target).unwrap();
        for name in PROGRAMS {
            assert_eq!(fs::read(target.join(name)).unwrap(), b"old");
        }
        // A missing program doesn't block the setup that brings it back.
        fs::remove_file(target.join(RECORDER)).unwrap();
        assert!(wait_until_closed(&target, Duration::ZERO).is_ok());
    }
}
