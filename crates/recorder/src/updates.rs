//! GitHub release checks and updates of an installed copy. The controller
//! already wakes for window detection, so there is no resident updater, new
//! timer or network runtime.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::Sender,
    thread,
    time::{Duration, Instant},
};

use chrono::{DateTime, Local, Utc};
use reclip_core::{
    VERSION,
    updates::{CheckStatus, Release, UpdateInfo},
};
use serde::{Deserialize, Serialize};

use crate::{Input, config};

#[cfg_attr(windows, path = "updates/winhttp.rs")]
#[cfg_attr(not(windows), path = "updates/development.rs")]
mod transport;

#[cfg_attr(not(windows), path = "updates/portable.rs")]
pub(crate) mod install;

#[cfg(windows)]
pub(crate) mod apply;
#[cfg(windows)]
pub(crate) mod download;
#[cfg(windows)]
pub(crate) mod package;
#[cfg(windows)]
pub(crate) mod query;

const HOST: &str = "api.github.com";
const PATH: &str = "/repos/ihyajb/reclip/releases?per_page=100";
const MAX_BODY: usize = 2 * 1024 * 1024;
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const STARTUP_DELAY: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Failure {
    Unavailable,
    RateLimited,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Feed {
    Unchanged,
    Checked {
        available: Option<Release>,
        etag: Option<String>,
    },
}

pub type Outcome = Result<Feed, Failure>;

// GitHub sends quoted hexadecimal entity tags. Discard unrecognized values
// on both input paths (HTTPS and the cache) before constructing a header.
fn valid_etag(value: &str) -> bool {
    let tag = value.strip_prefix("W/").unwrap_or(value);
    tag.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .is_some_and(|digest| {
            (1..=96).contains(&digest.len()) && digest.bytes().all(|c| c.is_ascii_hexdigit())
        })
}

fn response(code: u32, body: &[u8], etag: Option<String>, conditional: bool) -> Outcome {
    if code == 304 && conditional {
        return Ok(Feed::Unchanged);
    }
    check_status(code)?;
    Ok(Feed::Checked {
        available: newest(body, &Release::installed())?,
        etag: etag.filter(|tag| valid_etag(tag)),
    })
}

fn check_status(code: u32) -> Result<(), Failure> {
    match code {
        200 => Ok(()),
        403 | 429 => Err(Failure::RateLimited),
        _ => Err(Failure::Unavailable),
    }
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

/// /releases/latest excludes previews. GitHub's publication order also need
/// not match version precedence, particularly for backports.
fn newest(body: &[u8], installed: &Release) -> Result<Option<Release>, Failure> {
    if body.len() > MAX_BODY {
        return Err(Failure::Unavailable);
    }
    let releases: Vec<Published> =
        serde_json::from_slice(body).map_err(|_| Failure::Unavailable)?;
    Ok(releases
        .into_iter()
        .filter(|r| !r.draft && (!r.prerelease || installed.preview()))
        .filter_map(|r| Release::parse(&r.tag_name))
        .filter(|r| (installed.preview() || !r.preview()) && r.newer_than(installed))
        .max_by(|a, b| a.version().cmp_precedence(b.version())))
}

/// Kept apart from settings so polling never rewrites the user's preferences.
/// A new installation version invalidates old comparisons and dismissals.
#[derive(Serialize, Deserialize)]
struct Cache {
    installed: String,
    attempted: i64,
    checked: Option<i64>,
    etag: Option<String>,
    available: Option<Release>,
    dismissed_through: Option<Release>,
    /// A release that was installed but didn't start. Never retry it unasked.
    #[serde(default)]
    broken: Option<Release>,
    status: CheckStatus,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            installed: VERSION.into(),
            attempted: 0,
            checked: None,
            etag: None,
            available: None,
            dismissed_through: None,
            broken: None,
            status: CheckStatus::Idle,
        }
    }
}

impl Cache {
    fn load(path: &Path, now: i64) -> Self {
        use std::io::Read;
        let Some(cache) = fs::File::open(path).ok().and_then(|file| {
            serde_json::from_reader::<_, Self>(std::io::BufReader::new(file.take(4096))).ok()
        }) else {
            return Self::default();
        };
        let current = Release::installed();
        if cache.installed != VERSION
            || !(0..=now).contains(&cache.attempted)
            || cache
                .checked
                .is_some_and(|time| !(0..=cache.attempted).contains(&time))
            || (cache.checked.is_none() && cache.available.is_some())
            || cache.status == CheckStatus::Checking
            || cache.available.as_ref().is_some_and(|candidate| {
                !candidate.newer_than(&current) || (!current.preview() && candidate.preview())
            })
        {
            return Self::default();
        }
        cache
    }

    // A release can be withdrawn or republished under another equivalent
    // tag. Only a higher version should make the banner reappear.
    fn dismissed(&self) -> bool {
        self.available
            .as_ref()
            .zip(self.dismissed_through.as_ref())
            .is_some_and(|(candidate, skipped)| !candidate.newer_than(skipped))
    }

    fn etag(&self) -> Option<&str> {
        self.checked?;
        self.etag.as_deref().filter(|s| valid_etag(s))
    }

    fn delay(&self, now: i64) -> Duration {
        let elapsed = Duration::from_secs(now.saturating_sub(self.attempted).max(0) as u64);
        INTERVAL.saturating_sub(elapsed).max(STARTUP_DELAY)
    }
}

pub struct Checker {
    cache: Cache,
    path: PathBuf,
    due: Instant,
    // Only results for the active request can change what the user sees.
    generation: u64,
    pending: bool,
    #[cfg(windows)]
    cancel: Option<query::Cancel>,
    #[cfg(windows)]
    worker: Option<thread::JoinHandle<()>>,
}

impl Checker {
    pub fn load(settings: &Path) -> Self {
        let path = settings.with_file_name("updates.json");
        let now = Utc::now().timestamp();
        let cache = Cache::load(&path, now);
        Self {
            due: Instant::now() + cache.delay(now),
            cache,
            path,
            generation: 0,
            pending: false,
            #[cfg(windows)]
            cancel: None,
            #[cfg(windows)]
            worker: None,
        }
    }

    pub fn info(&self) -> UpdateInfo {
        UpdateInfo {
            status: if self.pending {
                CheckStatus::Checking
            } else {
                self.cache.status
            },
            available: self.cache.available.clone(),
            dismissed: self.cache.dismissed(),
            install: Default::default(),
            holding: false,
            last_checked: self
                .cache
                .checked
                .and_then(|t| DateTime::<Utc>::from_timestamp(t, 0))
                .map(|t| {
                    t.with_timezone(&Local)
                        .format("%b %-d, %Y at %H:%M")
                        .to_string()
                }),
        }
    }

    pub fn due(&self) -> bool {
        !self.pending && Instant::now() >= self.due
    }

    fn begin(&mut self) -> Option<u64> {
        if self.pending {
            return None;
        }
        self.generation += 1;
        self.pending = true;
        Some(self.generation)
    }

    pub fn start(&mut self, tx: Sender<Input>) {
        let Some(id) = self.begin() else { return };
        let etag = self.cache.etag().map(str::to_owned);
        #[cfg(windows)]
        let request = {
            let Ok((cancel, request)) = query::prepare(etag) else {
                self.finish(id, Err(Failure::Unavailable));
                return;
            };
            self.cancel = Some(cancel);
            request
        };
        #[cfg(not(windows))]
        let request = move || transport::get(etag.as_deref());
        let worker = thread::Builder::new()
            .name("release-check".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(request).unwrap_or(Err(Failure::Unavailable));
                let _ = tx.send(Input::UpdateChecked(id, result));
            });
        if worker.is_err() {
            self.finish(id, Err(Failure::Unavailable));
        }
        #[cfg(windows)]
        {
            self.worker = worker.ok();
        }
    }

    pub fn disable(&mut self) {
        // Ignore a result already queued before cancellation, even if the
        // user explicitly starts another check in the meantime.
        self.pending = false;
        #[cfg(windows)]
        self.cancel.take();
    }

    /// Returns false for the late result of a cancelled check.
    pub fn finish(&mut self, id: u64, result: Outcome) -> bool {
        if !self.pending || id != self.generation {
            return false;
        }
        self.disable();
        // The completed worker no longer needs a join handle.
        #[cfg(windows)]
        self.worker.take();
        self.due = Instant::now() + INTERVAL;
        self.cache.attempted = Utc::now().timestamp();
        self.cache.status = match result {
            Ok(feed) => {
                if let Feed::Checked { available, etag } = feed {
                    self.cache.available = available;
                    self.cache.etag = etag;
                }
                self.cache.checked = Some(self.cache.attempted);
                CheckStatus::Idle
            }
            Err(Failure::Unavailable) => CheckStatus::Failed,
            Err(Failure::RateLimited) => CheckStatus::RateLimited,
        };
        // A read-only profile can still use checks and dismissals in memory.
        let _ = config::store_json(&self.path, &self.cache);
        true
    }

    /// The newer release to install without asking.
    pub fn installable(&self) -> Option<&Release> {
        let available = self.cache.available.as_ref()?;
        let broken = self.cache.broken.as_ref();
        (broken.is_none_or(|broken| available.newer_than(broken))).then_some(available)
    }

    pub fn available(&self) -> Option<&Release> {
        self.cache.available.as_ref()
    }

    pub fn failed(&self) -> bool {
        self.cache.status != CheckStatus::Idle
    }

    pub fn mark_broken(&mut self, release: Release) {
        self.cache.broken = Some(release);
        let _ = config::store_json(&self.path, &self.cache);
    }

    pub fn dismiss(&mut self, release: &Release) {
        if self.cache.available.as_ref() == Some(release) && !self.cache.dismissed() {
            self.cache.dismissed_through = Some(release.clone());
            let _ = config::store_json(&self.path, &self.cache);
        }
    }
}

#[cfg(windows)]
impl Drop for Checker {
    fn drop(&mut self) {
        self.disable();
        // On shutdown let the worker reap any outstanding child. Toggling
        // reminders in Settings never waits on the network or the child.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests;
