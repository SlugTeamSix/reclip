//! Release metadata shared between the recorder and gallery. No executable
//! paths, release bodies, asset URLs or instructions come across this pipe.
//! The recorder downloads and checks an update on its own.
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{Snapshot, VERSION};

pub const RELEASES_PAGE: &str = "https://github.com/ihyajb/reclip/releases";

/// GitHub tags may include a leading v. Only bounded, valid SemVer tags can
/// reach the UI, including when read back from the local cache.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Release {
    version: Version,
    prefixed: bool,
}

impl Release {
    pub fn parse(tag: &str) -> Option<Self> {
        if tag.len() > 80 {
            return None;
        }
        let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
        Some(Self {
            version,
            prefixed: tag.starts_with('v'),
        })
    }

    pub fn installed() -> Self {
        Self::parse(VERSION).expect("workspace release version")
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn preview(&self) -> bool {
        !self.version.pre.is_empty()
    }

    pub fn newer_than(&self, other: &Self) -> bool {
        self.version.cmp_precedence(&other.version).is_gt()
    }

    /// Always take the user to a release page in this repository. Avoid
    /// opening an arbitrary URL from an API response or local settings.
    pub fn page(&self) -> String {
        format!("{RELEASES_PAGE}/tag/{}", self.tag())
    }

    pub fn tag(&self) -> String {
        let prefix = if self.prefixed { "v" } else { "" };
        format!("{prefix}{}", self.version)
    }
}

impl TryFrom<String> for Release {
    type Error = &'static str;

    fn try_from(tag: String) -> Result<Self, Self::Error> {
        Self::parse(&tag).ok_or("invalid release tag")
    }
}

impl From<Release> for String {
    fn from(release: Release) -> String {
        release.tag()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckStatus {
    #[default]
    Idle,
    Checking,
    Failed,
    RateLimited,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub status: CheckStatus,
    pub available: Option<Release>,
    pub last_checked: Option<String>,
    pub dismissed: bool,
    #[serde(default)]
    pub install: Install,
    /// Recording waits for the update check that runs when Reclip opens.
    #[serde(default)]
    pub holding: bool,
}

/// What this copy of Reclip can do about a newer release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Install {
    /// Not installed by the setup program. The user replaces it by hand.
    #[default]
    Portable,
    Ready,
    /// Percent of the setup program that has arrived.
    Downloading(u8),
    Restarting,
    Failed(String),
}

impl UpdateInfo {
    /// An update that is under way or needs attention, even without reminders.
    pub fn active(&self) -> bool {
        self.holding || !matches!(self.install, Install::Portable | Install::Ready)
    }

    pub fn installing(&self) -> bool {
        matches!(self.install, Install::Downloading(_) | Install::Restarting)
    }
}

impl Snapshot {
    pub fn update_reminder(&self) -> Option<&Release> {
        if self.settings.update_reminders && !self.updates.dismissed {
            self.updates.available.as_ref()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_order_handles_double_digits_stable_builds_and_metadata() {
        let parse = |tag| Release::parse(tag).unwrap();
        assert!(parse("v0.1.0-preview.10").newer_than(&parse("v0.1.0-preview.9")));
        assert!(parse("0.1.0").newer_than(&parse("v0.1.0-preview.11")));
        assert!(parse("1.10.0").newer_than(&parse("1.9.99")));
        assert!(!parse("v1.0.0+local.2").newer_than(&parse("1.0.0+local.1")));
        assert_eq!(Release::installed().version().to_string(), VERSION);
    }

    #[test]
    fn only_version_tags_in_this_repository_can_be_opened() {
        for invalid in [
            "",
            "latest",
            "v1.0",
            "v1.0.0-preview.01",
            "v1.2.3/../../elsewhere",
            "1.2.3?download",
            "https://example.org",
            "v1.0.0#fragment",
            "vv1.2.3",
        ] {
            assert!(Release::parse(invalid).is_none(), "{invalid}");
        }
        assert!(Release::parse(&format!("1.0.0-{}", "x".repeat(90))).is_none());
        for tag in ["v1.2.3-preview.7", "1.2.3", "v1.2.3+build.45"] {
            let release = Release::parse(tag).unwrap();
            assert_eq!(release.page(), format!("{RELEASES_PAGE}/tag/{tag}"));
            assert_eq!(String::from(release), tag);
        }
    }

    #[test]
    fn reminders_can_be_silenced_without_losing_manual_results() {
        let mut snapshot = Snapshot::default();
        snapshot.updates.available = Release::parse("v1.2.3");
        assert!(snapshot.update_reminder().is_some());
        snapshot.settings.update_reminders = false;
        assert!(snapshot.update_reminder().is_none());
        snapshot.settings.update_reminders = true;
        snapshot.updates.dismissed = true;
        assert!(snapshot.update_reminder().is_none());
        assert!(snapshot.updates.available.is_some());
    }
}
