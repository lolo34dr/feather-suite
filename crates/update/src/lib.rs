use semver::Version;
use serde_json::Value;
use std::io::{self, Read};
use std::time::Duration;

const RELEASE_URL: &str = "https://api.github.com/repos/lolo34dr/feather-suite/releases/latest";

#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    Current,
    Available(Version),
}

fn release_status(body: &[u8], installed: &Version) -> io::Result<Check> {
    let release: Value = serde_json::from_slice(body).map_err(io::Error::other)?;
    if release["draft"] != false || release["prerelease"] != false {
        return Err(io::Error::other(
            "GitHub did not return a stable public release.",
        ));
    }
    let tag = release["tag_name"]
        .as_str()
        .ok_or_else(|| io::Error::other("The release has no version tag."))?;
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map_err(|error| io::Error::other(format!("Invalid release version: {error}")))?;
    if !version.pre.is_empty() {
        return Err(io::Error::other("The release is a prerelease."));
    }
    Ok(if version > *installed {
        Check::Available(version)
    } else {
        Check::Current
    })
}

pub fn check_latest(installed: &Version) -> io::Result<Check> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(10))
        .build();
    let response = agent
        .get(RELEASE_URL)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", "Feather-Updater")
        .call()
        .map_err(io::Error::other)?;
    let mut body = Vec::new();
    response
        .into_reader()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut body)?;
    if body.len() > 1024 * 1024 {
        return Err(io::Error::other("The release response is too large."));
    }
    release_status(&body, installed)
}

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version is valid semver")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_stable_versions_without_downgrading() {
        let installed = Version::parse("0.0.2").unwrap();
        for (tag, expected) in [
            ("v0.0.1", Check::Current),
            ("v0.0.2", Check::Current),
            (
                "v0.0.10",
                Check::Available(Version::parse("0.0.10").unwrap()),
            ),
        ] {
            let body = format!(r#"{{"tag_name":"{tag}","draft":false,"prerelease":false}}"#);
            assert_eq!(
                release_status(body.as_bytes(), &installed).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn rejects_drafts_and_prereleases() {
        let installed = Version::parse("0.0.2").unwrap();
        for body in [
            br#"{"tag_name":"v0.0.3","draft":true,"prerelease":false}"#.as_slice(),
            br#"{"tag_name":"v0.0.3-rc.1","draft":false,"prerelease":true}"#.as_slice(),
        ] {
            assert!(release_status(body, &installed).is_err());
        }
    }
}
