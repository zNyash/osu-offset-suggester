//! Updating on start. Asks GitHub for the newest release and, when it's
//! newer than this build, runs the setup script the installer kept in the
//! data folder, then starts the new version.
//!
//! Installs without a kept script (pacman, a source build) are never touched.
//! Offline, slow or odd answers mean "no update", silently.

use std::{
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result};

use crate::{settings::Settings, storage};

const LATEST_URL: &str = "https://github.com/zNyash/osu-offset-suggester/releases/latest";
/// Set to `1` to skip the check (also set on the restarted process).
const SKIP_ENV: &str = "OSU_OFFSET_SUGGESTER_NO_UPDATE";
const CHECK_TIMEOUT_SECS: &str = "3";

/// Where the newest release's version comes from. `GithubCurl` in the app,
/// a fake in tests.
pub trait ReleaseSource {
    fn latest_version(&self) -> Option<String>;
}

/// Reads the redirect of GitHub's `releases/latest` with the system `curl`
/// (one HEAD request, no API rate limit, no extra Rust dependencies).
pub struct GithubCurl;

impl ReleaseSource for GithubCurl {
    fn latest_version(&self) -> Option<String> {
        let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let output = Command::new("curl")
            .args(["-sI", "-o", null_device, "-w", "%{redirect_url}"])
            .args(["--max-time", CHECK_TIMEOUT_SECS, LATEST_URL])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        version_from_redirect(&String::from_utf8_lossy(&output.stdout))
    }
}

/// Check for an update and install it. Returns to carry on with this
/// version; after a successful update it doesn't return (the new version
/// replaces this process on Linux, and this one exits on Windows).
pub fn update_on_start(settings: &Settings) {
    let Ok(installer) = storage::kept_installer_path() else {
        return;
    };
    let skipped_by_env = std::env::var_os(SKIP_ENV).is_some_and(|value| value == "1");
    if !should_check(settings.auto_update, installer.is_file(), skipped_by_env) {
        return;
    }
    let current = env!("CARGO_PKG_VERSION");
    let Some(latest) = available_update(&GithubCurl, current) else {
        return;
    };
    println!("Updating {current} → {latest}…");
    if let Err(error) = install_and_restart(&installer) {
        eprintln!("Update failed, starting {current}. ({error:#})");
    }
}

fn should_check(auto_update: bool, kept_installer_exists: bool, skipped_by_env: bool) -> bool {
    auto_update && kept_installer_exists && !skipped_by_env
}

/// The newest release's version when it's newer than `current`.
fn available_update(source: &impl ReleaseSource, current: &str) -> Option<String> {
    let latest = source.latest_version()?;
    let is_newer = parse_version(&latest)? > parse_version(current)?;
    is_newer.then_some(latest)
}

/// `…/releases/tag/v1.2.3` → `"1.2.3"`. Anything else (a pre-release, no
/// redirect) is `None`.
fn version_from_redirect(url: &str) -> Option<String> {
    let version = url.trim().rsplit_once("/releases/tag/v")?.1;
    parse_version(version)?;
    Some(version.to_string())
}

/// `"1.10.0"` → `(1, 10, 0)`. Only plain `X.Y.Z`.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.split('.');
    let mut next_number = || -> Option<u64> {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let version = (next_number()?, next_number()?, next_number()?);
    parts.next().is_none().then_some(version)
}

#[cfg(unix)]
fn install_and_restart(installer: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;

    let status = Command::new("sh")
        .arg(installer)
        .arg("--update")
        .status()
        .context("couldn't run the setup script")?;
    if !status.success() {
        anyhow::bail!("the setup script failed");
    }
    // The script renamed the new binary over this one, so this path now
    // holds the new version (the kernel adds " (deleted)" to the old one).
    let exe = std::env::current_exe().context("couldn't find this program")?;
    let exe = exe.to_string_lossy();
    let exe = exe.strip_suffix(" (deleted)").unwrap_or(&exe);
    let error = Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(SKIP_ENV, "1")
        .exec();
    Err(error).context("couldn't start the new version")
}

#[cfg(windows)]
fn install_and_restart(installer: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;

    // A running .exe can't be replaced, so the script waits for this one to
    // exit, swaps it, and opens the new version in its own window.
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(installer)
        .args(["-Update", "-WaitPid", &std::process::id().to_string()])
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .context("couldn't start the setup script")?;
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSource(Option<&'static str>);

    impl ReleaseSource for FakeSource {
        fn latest_version(&self) -> Option<String> {
            self.0.map(str::to_string)
        }
    }

    #[test]
    fn parses_plain_versions() {
        assert_eq!(parse_version("1.10.0"), Some((1, 10, 0)));
        assert!(parse_version("1.10.0") > parse_version("1.9.9"));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("1.2.x"), None);
        assert_eq!(parse_version("1..3"), None);
    }

    #[test]
    fn reads_version_from_redirect() {
        let url = "https://github.com/zNyash/osu-offset-suggester/releases/tag/v1.2.3\r\n";
        assert_eq!(version_from_redirect(url).as_deref(), Some("1.2.3"));
    }

    #[test]
    fn ignores_prerelease_and_odd_tags() {
        let base = "https://github.com/zNyash/osu-offset-suggester/releases";
        assert_eq!(
            version_from_redirect(&format!("{base}/tag/v1.2.0-beta.1")),
            None
        );
        assert_eq!(version_from_redirect(&format!("{base}/tag/latest")), None);
        assert_eq!(version_from_redirect(&format!("{base}/latest")), None);
        assert_eq!(version_from_redirect(""), None);
    }

    #[test]
    fn finds_newer_release() {
        let source = FakeSource(Some("1.2.0"));
        assert_eq!(available_update(&source, "1.1.0").as_deref(), Some("1.2.0"));
    }

    #[test]
    fn never_downgrades() {
        assert_eq!(available_update(&FakeSource(Some("1.0.0")), "1.1.0"), None);
        assert_eq!(available_update(&FakeSource(Some("1.1.0")), "1.1.0"), None);
    }

    #[test]
    fn no_answer_means_no_update() {
        assert_eq!(available_update(&FakeSource(None), "1.1.0"), None);
    }

    #[test]
    fn skips_without_kept_installer_or_when_disabled() {
        assert!(should_check(true, true, false));
        assert!(!should_check(false, true, false), "setting off");
        assert!(!should_check(true, false, false), "pacman or source build");
        assert!(!should_check(true, true, true), "env var");
    }
}
