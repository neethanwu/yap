//! Silent updates for yap.app.
//!
//! yap reads `latest.json` from the releases site: no identifiers, no counting. When a
//! newer version is there, it downloads the zip next to the installed app and takes it
//! only if every check passes:
//! - the SHA-256 matches `latest.json`;
//! - `latest.json`'s Ed25519 signature over version and checksum verifies with the
//!   public key built into yap, so only what we published is accepted;
//! - the app inside is signed by Hallidai's team and accepted by Gatekeeper
//!   (notarized), and says it is that version.
//!
//! Once nothing is being said, a small helper swaps the apps in place, starts the new
//! one and waits for it to answer at its new version. If it doesn't, the helper puts
//! the old app back and starts that instead. Keys, settings and agent setup live outside
//! the app, so nothing else changes.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// Where releases are published.
pub const RELEASES: &str = "https://releases.neethanwu.com/yap";
/// How often to look, after a first look shortly after launch.
pub const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Apple's team ID for the Developer ID yap is signed with.
const TEAM: &str = "AV25N53237";
/// The release key's public half (base64, raw 32 bytes).
const PUBLIC_KEY: &str = include_str!("../../../resources/release-key.pub");

/// What `latest.json` says.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub signature: String,
    #[serde(default)]
    pub minimum_macos: Option<String>,
}

/// Where an update stands, for the menu and the settings page.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Status {
    /// Not looked yet, or this copy of yap doesn't update itself (a development build).
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_at: u64,
    },
    /// Downloading and checking a new version.
    Downloading {
        version: String,
    },
    /// Downloaded and checked; installs as soon as nothing is being said.
    Ready {
        version: String,
    },
    Installing {
        version: String,
    },
    /// A newer version is out, but this copy of yap doesn't update itself.
    Available {
        version: String,
    },
    Failed {
        reason: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("couldn't reach the releases site")]
    Offline(#[source] reqwest::Error),
    #[error("{0}")]
    Bad(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

fn bad(why: impl Into<String>) -> Error {
    Error::Bad(why.into())
}

/// The bytes the release key signs: binds the version to the exact zip.
pub fn signed_message(version: &str, sha256: &str) -> String {
    format!("yap\n{version}\n{sha256}\n")
}

/// Whether `release` was signed with the release key.
pub fn verify_signature(release: &Release) -> Result<(), Error> {
    let engine = base64::engine::general_purpose::STANDARD;
    let key: [u8; 32] = engine
        .decode(PUBLIC_KEY.trim())
        .ok()
        .and_then(|k| k.try_into().ok())
        .ok_or_else(|| bad("yap's release key is damaged"))?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| bad("yap's release key is damaged"))?;
    let signature: [u8; 64] = engine
        .decode(release.signature.trim())
        .ok()
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| bad("the release signature is unreadable"))?;
    key.verify(
        signed_message(&release.version, &release.sha256).as_bytes(),
        &Signature::from_bytes(&signature),
    )
    .map_err(|_| bad("the release isn't signed by yap"))
}

/// Compare dotted versions numerically: "0.10.0" is newer than "0.9.3". Anything after
/// a "-" (a pre-release) counts as older than the plain version.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(v: &str) -> (Vec<u64>, bool) {
        let (main, pre) = match v.split_once('-') {
            Some((m, _)) => (m, true),
            None => (v, false),
        };
        let nums = main.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        (nums, pre)
    }
    let (mut a, a_pre) = parts(candidate);
    let (mut b, b_pre) = parts(current);
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    match a.cmp(&b) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => b_pre && !a_pre,
    }
}

/// Read `latest.json` and return the release when it is newer than `current` and
/// this Mac can run it.
pub async fn check(
    client: &reqwest::Client,
    releases: &str,
    current: &str,
    macos: &str,
) -> Result<Option<Release>, Error> {
    let release: Release = client
        .get(format!("{releases}/latest.json"))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(Error::Offline)?
        .json()
        .await
        .map_err(|_| bad("the release information is unreadable"))?;
    verify_signature(&release)?;
    if !is_newer(&release.version, current) {
        return Ok(None);
    }
    if let Some(min) = &release.minimum_macos
        && is_newer(min, macos)
    {
        return Ok(None);
    }
    Ok(Some(release))
}

/// Download `release` and unpack it next to `bundle` (the installed yap.app), checking
/// it all the way. Returns the staged app, ready for [`install`].
pub async fn download(
    client: &reqwest::Client,
    release: &Release,
    bundle: &Path,
) -> Result<PathBuf, Error> {
    verify_signature(release)?;
    let dir = bundle
        .parent()
        .ok_or_else(|| bad("yap.app has no folder"))?;
    let work = dir.join(".yap-update");
    let _ = tokio::fs::remove_dir_all(&work).await;
    tokio::fs::create_dir_all(&work).await?;
    let zip = work.join("yap.zip");

    let response = client
        .get(&release.url)
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(Error::Offline)?;
    let mut file = tokio::fs::File::create(&zip).await?;
    let mut hash = Sha256::new();
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(Error::Offline)?;
        hash.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    drop(file);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != release.sha256 {
        return Err(bad("the download doesn't match the published checksum"));
    }

    let unpacked = work.join("unpacked");
    run(
        "ditto",
        &[os("-x"), os("-k"), zip.as_os_str(), unpacked.as_os_str()],
    )
    .map_err(|_| bad("the download is damaged"))?;
    let app = unpacked.join("yap.app");
    check_app(&app, &release.version)?;

    // Stage it beside the installed app, on the same disk, so the swap is a rename.
    let staged = dir.join(".yap.app.new");
    let _ = tokio::fs::remove_dir_all(&staged).await;
    tokio::fs::rename(&app, &staged).await?;
    let _ = tokio::fs::remove_dir_all(&work).await;
    Ok(staged)
}

/// The app is ours, notarized, intact, and the version it claims.
fn check_app(app: &Path, version: &str) -> Result<(), Error> {
    let path = app.as_os_str();
    run(
        "codesign",
        &[os("--verify"), os("--deep"), os("--strict"), path],
    )
    .map_err(|_| bad("the new yap.app's signature doesn't check out"))?;
    let info = Command::new("codesign").args([os("-dv"), path]).output()?;
    let details = String::from_utf8_lossy(&info.stderr);
    if !details
        .lines()
        .any(|l| l.trim() == format!("TeamIdentifier={TEAM}"))
    {
        return Err(bad("the new yap.app isn't signed by yap's developer"));
    }
    run(
        "spctl",
        &[os("--assess"), os("--type"), os("execute"), path],
    )
    .map_err(|_| bad("macOS doesn't accept the new yap.app"))?;
    let plist = app.join("Contents/Info.plist");
    let out = Command::new("plutil")
        .args([
            os("-extract"),
            os("CFBundleShortVersionString"),
            os("raw"),
            os("-o"),
            os("-"),
            plist.as_os_str(),
        ])
        .output()?;
    if String::from_utf8_lossy(&out.stdout).trim() != version {
        return Err(bad("the new yap.app isn't the version announced"));
    }
    Ok(())
}

fn os(s: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(s)
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), Error> {
    let status = Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(bad(format!("{program} failed")))
    }
}

/// The helper that swaps the apps once this one has quit, then makes sure the new one
/// comes up, and otherwise puts the old one back.
const SWAP: &str = r#"
pid=$1 app=$2 staged=$3 version=$4 port=$5 direct=$6
old="$app.old"
start() {
  if [ "$direct" = 1 ]; then
    nohup "$1/Contents/MacOS/yap" app >/dev/null 2>&1 &
  else
    open -g "$1"
  fi
}
i=0
while kill -0 "$pid" 2>/dev/null && [ $i -lt 100 ]; do sleep 0.1; i=$((i + 1)); done
rm -rf "$old"
mv "$app" "$old" || exit 1
if ! mv "$staged" "$app"; then mv "$old" "$app"; start "$app"; exit 1; fi
start "$app"
i=0
while [ $i -lt 60 ]; do
  if curl -fs "http://127.0.0.1:$port/api/health" | grep -q "\"version\":\"$version\""; then
    rm -rf "$old"
    exit 0
  fi
  sleep 0.5
  i=$((i + 1))
done
# The new version didn't come up: back to the old one.
pkill -f "$app/Contents/MacOS/yap" 2>/dev/null
sleep 0.5
rm -rf "$app"
mv "$old" "$app"
start "$app"
"#;

/// Hand over to the helper, which waits for this process to exit before it swaps.
/// The caller quits right after. `direct` restarts the binary itself instead of
/// asking Launch Services (tests, which need the environment kept).
pub fn install(
    bundle: &Path,
    staged: &Path,
    version: &str,
    port: u16,
    direct: bool,
) -> Result<(), Error> {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(SWAP)
        .arg("yap-update")
        .arg(std::process::id().to_string())
        .arg(bundle)
        .arg(staged)
        .arg(version)
        .arg(port.to_string())
        .arg(if direct { "1" } else { "0" })
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()?;
    Ok(())
}

/// This Mac's macOS version, like "26.2".
pub fn macos_version() -> String {
    Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(is_newer("0.2.0", "0.2.0-dev"));
        assert!(!is_newer("0.2.0-dev", "0.2.0"));
        assert!(is_newer("27.0", "14.4") && !is_newer("14.4", "26.2"));
    }

    // Signed with the release key: version 0.2.0 and the 0.2.0 zip's checksum.
    fn published() -> Release {
        Release {
            version: "0.2.0".into(),
            url: "https://releases.neethanwu.com/yap/yap-0.2.0.zip".into(),
            sha256: "cfa3681f87966e5459665e082467a883411f42d4067695e46f505809756b201a".into(),
            signature: "EadU8N6RxoVZ08kSWqlyVzVHJBrwsecsi2HE6BFuJyBWJXL7yj53L+5MrHNPfhTsgXflxx02rJITmvPKgDXOAA==".into(),
            minimum_macos: Some("14.4".into()),
        }
    }

    #[test]
    fn only_what_we_signed_verifies() {
        assert!(verify_signature(&published()).is_ok());
        let mut newer = published();
        newer.version = "9.9.9".into();
        assert!(verify_signature(&newer).is_err());
        let mut other = published();
        other.sha256 = "0".repeat(64);
        assert!(verify_signature(&other).is_err());
        let mut garbled = published();
        garbled.signature = "not base64".into();
        assert!(verify_signature(&garbled).is_err());
    }
}
