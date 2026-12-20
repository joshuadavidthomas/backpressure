//! `bp self check` and `bp self update`: find the latest stable GitHub release of `bp` and
//! replace the running executable with it.
//!
//! A port of the rules in [go-selfupdate](https://github.com/joshuadavidthomas/go-selfupdate),
//! so every CLI built that way behaves the same:
//!
//! - Only GitHub's latest release counts, and only when its tag is an exact `vX.Y.Z`.
//! - Only a stable release build can replace itself; a pre-release or development build can
//!   check but not install.
//! - The platform's archive (`bp_<os>_<arch>.tar.gz`, or `.zip` on Windows) must match the
//!   SHA-256 digest GitHub reports for it, and only the `bp` (`bp.exe`) file at the archive's
//!   root is installed.
//! - The new executable is staged beside the old one and swapped in by a rename.
//!
//! A `bp` another tool installed (cargo, mise, or a packager; see [`InstallOwner`]) is never
//! replaced: `bp self update` compares versions and prints that tool's instructions instead.

use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io;
use std::io::Read;
use std::io::Seek;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use sha2::Digest;
use sha2::Sha256;
use tempfile::NamedTempFile;
use thiserror::Error;
use ureq::http::Response;

mod owner;

pub use owner::CargoInstall;
pub use owner::CargoRoot;
pub use owner::CargoSource;
pub use owner::InstallOwner;
pub use owner::Manager;
pub use owner::MiseInstall;

const REPOSITORY: &str = "joshuadavidthomas/backpressure";
const GITHUB_API: &str = "https://api.github.com";
const GITHUB_API_VERSION: &str = "2026-03-10";
const USER_AGENT: &str = concat!("bp/", env!("CARGO_PKG_VERSION"));

const MAX_METADATA_BYTES: u64 = 2 << 20;
const MAX_ARCHIVE_BYTES: u64 = 256 << 20;
const MAX_BINARY_BYTES: u64 = 256 << 20;
const MAX_EXPANDED_BYTES: u64 = 512 << 20;
const MAX_ZIP_ENTRIES: usize = 4096;
const MAX_REDIRECTS: usize = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that receives nothing for this long has stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Why checking for or installing an update failed.
#[derive(Debug, Error)]
pub enum SelfUpdateError {
    #[error(
        "self-update supports Linux, macOS, and Windows on x86_64 and arm64, not {os} on {arch}"
    )]
    UnsupportedPlatform {
        os: &'static str,
        arch: &'static str,
    },

    #[error("no stable release of bp has been published yet")]
    NoStableRelease,

    #[error("request to {url} failed: {source}")]
    Http {
        url: String,
        #[source]
        source: ureq::Error,
    },

    #[error("request to {url} failed: HTTP {status}")]
    HttpStatus { url: String, status: u16 },

    #[error(
        "GitHub API rate limit exceeded{}; set GITHUB_TOKEN or GH_TOKEN to raise the limit",
        format_rate_limit_reset(reset.as_ref())
    )]
    RateLimited {
        status: u16,
        reset: Option<RateLimitReset>,
    },

    #[error("refusing to fetch {url}: {reason}")]
    UnsafeUrl { url: String, reason: &'static str },

    #[error("too many redirects downloading {url}")]
    // ast-grep-ignore: rust-no-string-error-variant — the URL GitHub's release metadata gave
    TooManyRedirects { url: String },

    #[error("could not read the release metadata from GitHub: {0}")]
    Metadata(#[source] serde_json::Error),

    #[error(
        "the latest release, {tag}, {reason}; only an exact stable vX.Y.Z release can be installed"
    )]
    NotStable {
        tag: String,
        reason: NotStableReason,
    },

    #[error("release {tag} has no {asset}{}", duplicate_hint(*duplicate))]
    MissingAsset {
        tag: String,
        asset: String,
        duplicate: AssetCount,
    },

    #[error("asset {asset} has an invalid {field}: {value}")]
    InvalidAsset {
        asset: String,
        field: &'static str,
        value: String,
    },

    #[error(
        "this bp ({version}) is not a stable release build, so it can't replace itself; install a release from https://github.com/{REPOSITORY}/releases"
    )]
    // ast-grep-ignore: rust-no-string-error-variant — the build's own `bp --version` text
    UnstableBuild { version: String },

    #[error(
        "{}{}",
        latest_release_clause(*latest),
        managed_update_advice(format_args!("bp at {} is managed by {manager}", path.display()), manager)
    )]
    Managed {
        path: PathBuf,
        manager: Manager,
        /// The latest release, when bp checked.
        latest: Option<StableVersion>,
    },

    #[error(
        "could not check for a newer release: {source}\n{}",
        managed_update_advice(format_args!("bp at {} is managed by {manager}", path.display()), manager)
    )]
    ManagedCheckFailed {
        path: PathBuf,
        manager: Manager,
        #[source]
        source: Box<SelfUpdateError>,
    },

    #[error("release {latest} is not newer than this bp ({current})")]
    NotNewer {
        current: StableVersion,
        latest: StableVersion,
    },

    #[error("could not locate the running bp executable: {0}")]
    LocateExecutable(#[source] io::Error),

    #[error(
        "the running executable is named {name}, not {expected}; rename it or install a release by hand"
    )]
    ExecutableName {
        name: String,
        expected: &'static str,
    },

    #[error("the downloaded {asset} does not match the SHA-256 digest GitHub reports for it")]
    // ast-grep-ignore: rust-no-string-error-variant — the asset name from GitHub's release metadata
    DigestMismatch { asset: String },

    #[error("the downloaded {asset} is {actual} bytes; GitHub reports {expected}")]
    SizeMismatch {
        asset: String,
        expected: u64,
        actual: u64,
    },

    #[error("invalid archive {asset}: {source}")]
    InvalidArchive {
        asset: String,
        #[source]
        source: ArchiveError,
    },

    #[error("{} changed while the update was downloading; nothing was replaced", path.display())]
    ExecutableChanged { path: PathBuf },

    #[error(
        "can't write to {}: {source}; if a package manager installed bp, update it with that, then run `bp lang update`",
        path.display()
    )]
    NotWritable {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("{action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// When GitHub says a rate-limited request can be retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateLimitReset {
    /// Wait this long, from a numeric `retry-after` header.
    After(Duration),
    /// Unix timestamp in seconds when the window resets, from `x-ratelimit-reset`.
    AtUnix(u64),
    /// HTTP-date from a non-numeric `retry-after` header.
    HttpDate(String),
}

impl fmt::Display for RateLimitReset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::After(duration) => {
                f.write_str("in ")?;
                write_duration(f, *duration)
            }
            Self::AtUnix(timestamp) => {
                f.write_str("at ")?;
                write_unix_utc(f, *timestamp)
            }
            Self::HttpDate(date) => write!(f, "at {date}"),
        }
    }
}

fn format_rate_limit_reset(reset: Option<&RateLimitReset>) -> String {
    match reset {
        Some(reset) => format!(" (resets {reset})"),
        None => String::new(),
    }
}

fn write_duration(f: &mut fmt::Formatter<'_>, duration: Duration) -> fmt::Result {
    let total = duration.as_secs();
    if total == 0 {
        return f.write_str("0s");
    }
    let parts = [
        (total / 3600, 'h'),
        ((total % 3600) / 60, 'm'),
        (total % 60, 's'),
    ];
    let mut sep = "";
    for (value, unit) in parts.into_iter().filter(|(value, _)| *value > 0) {
        write!(f, "{sep}{value}{unit}")?;
        sep = " ";
    }
    Ok(())
}

/// 9999-12-31 23:59:59 UTC: upper bound for 4-digit civil year formatting.
const MAX_CIVIL_UNIX_SECS: u64 = 253_402_300_799;

/// Format a Unix timestamp in seconds as `YYYY-MM-DD HH:MM:SS UTC`.
fn write_unix_utc(f: &mut fmt::Formatter<'_>, timestamp: u64) -> fmt::Result {
    if timestamp > MAX_CIVIL_UNIX_SECS {
        return write!(f, "unix timestamp {timestamp}");
    }
    let days = timestamp / 86_400;
    let rem = timestamp % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm, shifted so epoch 1970-01-01 is day 719_468.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);

    write!(
        f,
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC"
    )
}

/// A GitHub API token, kept out of `Debug` output so it is never logged.
#[derive(Clone, PartialEq, Eq)]
struct GitHubToken(String);

impl GitHubToken {
    fn from_env() -> Option<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup(mut lookup: impl FnMut(&str) -> Option<String>) -> Option<Self> {
        ["GITHUB_TOKEN", "GH_TOKEN"]
            .into_iter()
            .find_map(|name| lookup(name).as_deref().and_then(Self::new))
    }

    fn new(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let header = format!("Bearer {trimmed}");
        ureq::http::HeaderValue::from_str(&header).ok()?;
        Some(Self(trimmed.to_owned()))
    }

    fn bearer_header(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl fmt::Debug for GitHubToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GitHubToken(<redacted>)")
    }
}

/// Why GitHub's latest release can't be installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotStableReason {
    Draft,
    Prerelease,
    Tag,
}

impl fmt::Display for NotStableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Draft => "is a draft",
            Self::Prerelease => "is a pre-release",
            Self::Tag => "is not tagged vX.Y.Z",
        })
    }
}

/// Whether a release has none of the expected asset, or more than one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetCount {
    None,
    Duplicate,
}

fn duplicate_hint(count: AssetCount) -> &'static str {
    match count {
        AssetCount::None => "",
        AssetCount::Duplicate => " (it lists the asset more than once)",
    }
}

fn io_error(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> SelfUpdateError {
    let path = path.to_path_buf();
    move |source| SelfUpdateError::Io {
        action,
        path,
        source,
    }
}

/// Like [`io_error`], for a write beside the executable: a permission or read-only failure there
/// means bp can't replace itself, which [`SelfUpdateError::NotWritable`] explains.
fn write_error(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> SelfUpdateError {
    let path = path.to_path_buf();
    move |source| {
        let kind = source.kind();
        if kind == io::ErrorKind::PermissionDenied || kind == io::ErrorKind::ReadOnlyFilesystem {
            SelfUpdateError::NotWritable { path, source }
        } else {
            SelfUpdateError::Io {
                action,
                path,
                source,
            }
        }
    }
}

/// Refuse to touch `executable`, which `manager` updates.
fn managed(
    executable: &Executable,
    manager: &Manager,
    latest: Option<StableVersion>,
) -> SelfUpdateError {
    SelfUpdateError::Managed {
        path: executable.path.clone(),
        manager: manager.clone(),
        latest,
    }
}

fn latest_release_clause(latest: Option<StableVersion>) -> String {
    latest.map_or_else(String::new, |latest| {
        format!("the latest release is bp {latest}; ")
    })
}

/// How to update a `bp` that `manager` manages, then refresh its packs, following `lead`, a
/// clause such as "bp at /usr/bin/bp is managed by mise". The result has no final period.
#[must_use]
pub fn managed_update_advice(lead: fmt::Arguments<'_>, manager: &Manager) -> String {
    let instruction = manager.instruction();
    match manager {
        // The packager's message is its own sentence or more.
        Manager::Packager(_) => format!("{lead}: {instruction}\nThen run `bp lang update`"),
        Manager::Cargo(_) | Manager::Mise(_) => {
            format!("{lead}, so {instruction}, then run `bp lang update`")
        }
    }
}

/// An exact stable release version, `vMAJOR.MINOR.PATCH` with no leading zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct StableVersion {
    major: u64,
    minor: u64,
    patch: u64,
}

impl StableVersion {
    /// Parse an exact `vX.Y.Z` tag; anything else, such as `v1.2.3-rc1`, is `None`.
    #[must_use]
    pub fn parse_tag(tag: &str) -> Option<Self> {
        let mut parts = tag.strip_prefix('v')?.split('.');
        let version = Self {
            major: component(parts.next()?)?,
            minor: component(parts.next()?)?,
            patch: component(parts.next()?)?,
        };
        parts.next().is_none().then_some(version)
    }

    /// The release tag, `vX.Y.Z`.
    #[must_use]
    pub fn tag(self) -> String {
        format!("v{self}")
    }
}

fn component(raw: &str) -> Option<u64> {
    let digits = !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit());
    let leading_zero = raw.len() > 1 && raw.starts_with('0');
    if digits && !leading_zero {
        raw.parse().ok()
    } else {
        None
    }
}

impl fmt::Display for StableVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// What the running `bp` is: a stable release, which can be compared and replaced, or anything
/// else, which can only check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurrentBuild {
    /// A stable release build.
    Stable(StableVersion),
    /// A pre-release, or a development build such as one from a git checkout.
    Unstable(String),
}

impl CurrentBuild {
    /// The build this binary was compiled as (see `build.rs`).
    #[must_use]
    pub fn this_build() -> Self {
        match StableVersion::parse_tag(env!("BP_RELEASE_TAG")) {
            Some(version) => Self::Stable(version),
            None => Self::Unstable(env!("BP_LONG_VERSION").to_owned()),
        }
    }
}

impl fmt::Display for CurrentBuild {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stable(version) => version.fmt(f),
            Self::Unstable(version) => f.write_str(version),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Os {
    Linux,
    Darwin,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arch {
    Amd64,
    Arm64,
}

/// The release asset a platform installs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Platform {
    os: Os,
    arch: Arch,
}

impl Platform {
    /// The platform bp runs on, when releases include an archive for it.
    fn this_platform() -> Option<Self> {
        let os = match std::env::consts::OS {
            "linux" => Some(Os::Linux),
            "macos" => Some(Os::Darwin),
            "windows" => Some(Os::Windows),
            _ => None,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => Some(Arch::Amd64),
            "aarch64" => Some(Arch::Arm64),
            _ => None,
        };
        Some(Self {
            os: os?,
            arch: arch?,
        })
    }

    fn asset_name(self) -> String {
        let os = match self.os {
            Os::Linux => "linux",
            Os::Darwin => "darwin",
            Os::Windows => "windows",
        };
        let arch = match self.arch {
            Arch::Amd64 => "amd64",
            Arch::Arm64 => "arm64",
        };
        let ext = match self.archive() {
            ArchiveKind::TarGz => "tar.gz",
            ArchiveKind::Zip => "zip",
        };
        format!("bp_{os}_{arch}.{ext}")
    }

    fn archive(self) -> ArchiveKind {
        match self.os {
            Os::Linux | Os::Darwin => ArchiveKind::TarGz,
            Os::Windows => ArchiveKind::Zip,
        }
    }

    /// The executable's name, both inside the archive and on disk.
    fn executable_name(self) -> &'static str {
        match self.os {
            Os::Linux | Os::Darwin => "bp",
            Os::Windows => "bp.exe",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    TarGz,
    Zip,
}

/// Which URLs requests may go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UrlPolicy {
    /// HTTPS to `github.com` and `*.githubusercontent.com`, where release assets are served.
    GitHub,
    /// Plain HTTP to 127.0.0.1, for tests.
    #[cfg(test)]
    Loopback,
}

struct ParsedUrl<'a> {
    scheme: &'a str,
    #[cfg(test)]
    authority: &'a str,
    host: String,
}

fn parse_url(url: &str) -> Result<ParsedUrl<'_>, SelfUpdateError> {
    let unsafe_url = |reason| SelfUpdateError::UnsafeUrl {
        url: url.to_owned(),
        reason,
    };
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| unsafe_url("not an absolute URL"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err(unsafe_url("it has credentials"));
    }
    if url.contains('#') {
        return Err(unsafe_url("it has a fragment"));
    }
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _port)| host)
        .to_ascii_lowercase();
    Ok(ParsedUrl {
        scheme,
        #[cfg(test)]
        authority,
        host,
    })
}

impl UrlPolicy {
    fn check(self, url: &str) -> Result<(), SelfUpdateError> {
        let unsafe_url = |reason| SelfUpdateError::UnsafeUrl {
            url: url.to_owned(),
            reason,
        };
        let parsed = parse_url(url)?;
        match self {
            Self::GitHub => {
                if parsed.scheme != "https" {
                    return Err(unsafe_url("it is not HTTPS"));
                }
                let github = parsed.host == "github.com"
                    || parsed.host == "api.github.com"
                    || parsed.host.ends_with(".githubusercontent.com");
                if github {
                    Ok(())
                } else {
                    Err(unsafe_url("it is not a GitHub host"))
                }
            }
            #[cfg(test)]
            Self::Loopback => {
                if parsed.scheme == "http" && parsed.host == "127.0.0.1" {
                    Ok(())
                } else {
                    Err(unsafe_url("it is not the loopback test server"))
                }
            }
        }
    }

    /// Whether `url` may receive the `GITHUB_TOKEN`/`GH_TOKEN` bearer header.
    fn allows_github_token(self, url: &str, api_base: &str) -> bool {
        let Ok(parsed) = parse_url(url) else {
            return false;
        };
        match self {
            Self::GitHub => {
                let _ = api_base;
                parsed.scheme == "https" && parsed.host == "api.github.com"
            }
            #[cfg(test)]
            Self::Loopback => {
                let Ok(base) = parse_url(api_base) else {
                    return false;
                };
                parsed.scheme == "http"
                    && parsed.host == "127.0.0.1"
                    && parsed.authority.eq_ignore_ascii_case(base.authority)
            }
        }
    }
}

/// How the staged executable replaces the old one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Swap {
    /// Rename the staged file over the target. Unix allows this while the old executable runs.
    Rename,
    /// `self-replace`, for Windows, where a running `.exe` can't be overwritten or deleted: it
    /// moves the old executable aside and removes it once `bp` exits.
    SelfReplace,
}

/// The running executable and who owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Executable {
    path: PathBuf,
    owner: InstallOwner,
}

impl Executable {
    /// The running `bp`, with symlinks resolved.
    ///
    /// # Errors
    /// When the operating system can't say where the executable is.
    pub fn current() -> Result<Self, SelfUpdateError> {
        let path = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .map_err(SelfUpdateError::LocateExecutable)?;
        let owner = InstallOwner::of(&path);
        Ok(Self { path, owner })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn owner(&self) -> &InstallOwner {
        &self.owner
    }
}

/// Whether the latest release is newer than the running `bp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateStatus {
    /// This release is the latest, or newer.
    UpToDate,
    /// The latest release is newer.
    Available,
    /// This is a pre-release or development build, which isn't ordered against releases.
    NotComparable,
}

/// The latest release and how the running `bp` compares to it.
#[derive(Debug, Clone)]
pub struct Comparison {
    current: CurrentBuild,
    latest: StableVersion,
    release_url: String,
    status: UpdateStatus,
}

impl Comparison {
    #[must_use]
    pub fn current(&self) -> &CurrentBuild {
        &self.current
    }

    #[must_use]
    pub fn latest(&self) -> StableVersion {
        self.latest
    }

    /// The release's GitHub page.
    #[must_use]
    pub fn release_url(&self) -> &str {
        &self.release_url
    }

    #[must_use]
    pub fn status(&self) -> UpdateStatus {
        self.status
    }
}

/// A [`Comparison`] plus the verified archive for this platform, which [`Updater::apply`]
/// installs.
#[derive(Debug, Clone)]
pub struct Check {
    comparison: Comparison,
    asset: Asset,
}

impl Check {
    #[must_use]
    pub fn comparison(&self) -> &Comparison {
        &self.comparison
    }
}

/// What `bp self update` should do, decided by [`Updater::plan`].
#[derive(Debug, Clone)]
pub enum Plan {
    /// The running `bp` is the latest release, or newer.
    UpToDate(StableVersion),
    /// A newer release for [`Updater::apply`] to install.
    Install(Check),
}

#[derive(Debug, Clone)]
struct Asset {
    name: String,
    url: String,
    size: u64,
    digest: [u8; 32],
}

/// A newer `bp` that replaced the old one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    previous: StableVersion,
    version: StableVersion,
    executable: PathBuf,
}

impl Installed {
    #[must_use]
    pub fn previous(&self) -> StableVersion {
        self.previous
    }

    #[must_use]
    pub fn version(&self) -> StableVersion {
        self.version
    }

    #[must_use]
    pub fn executable(&self) -> &Path {
        &self.executable
    }
}

/// What `apply` did once it replaced the executable. A step after the swap can still fail, and
/// then the new executable is in place even though there is an error to report.
#[derive(Debug)]
pub enum Applied {
    Installed(Installed),
    InstalledWithError(Installed, SelfUpdateError),
}

/// Checks GitHub for the latest release and installs it.
#[derive(Debug)]
pub struct Updater {
    api_base: String,
    urls: UrlPolicy,
    /// `None` when releases have no archive for this platform.
    platform: Option<Platform>,
    current: CurrentBuild,
    swap: Swap,
    token: Option<GitHubToken>,
    agent: ureq::Agent,
}

impl Updater {
    /// An updater for this build of `bp` on this platform. On a platform without release
    /// archives it can still compare versions, but [`Updater::check`] fails.
    #[must_use]
    pub fn for_this_build() -> Self {
        let swap = if cfg!(windows) {
            Swap::SelfReplace
        } else {
            Swap::Rename
        };
        Self::new(
            GITHUB_API.to_owned(),
            UrlPolicy::GitHub,
            Platform::this_platform(),
            CurrentBuild::this_build(),
            swap,
            GitHubToken::from_env(),
        )
    }

    fn new(
        api_base: String,
        urls: UrlPolicy,
        platform: Option<Platform>,
        current: CurrentBuild,
        swap: Swap,
        token: Option<GitHubToken>,
    ) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(ring_provider()))
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .user_agent(USER_AGENT)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_per_read(Some(READ_TIMEOUT))
            .build()
            .new_agent();
        Self {
            api_base,
            urls,
            platform,
            current,
            swap,
            token,
            agent,
        }
    }

    #[must_use]
    pub fn current(&self) -> &CurrentBuild {
        &self.current
    }

    /// The platform whose release archive this updater installs.
    fn platform(&self) -> Result<Platform, SelfUpdateError> {
        self.platform.ok_or(SelfUpdateError::UnsupportedPlatform {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        })
    }

    /// Fetch the latest stable release and compare its version with the running `bp`. Unlike
    /// [`Updater::check`], this ignores the release's archives, so it works on any platform.
    ///
    /// # Errors
    /// When GitHub can't be reached or no stable release exists.
    pub fn compare(&self) -> Result<Comparison, SelfUpdateError> {
        self.compare_release(&self.latest_release()?)
    }

    /// Fetch the latest stable release, compare it with the running `bp`, and select the
    /// release's archive for this platform.
    ///
    /// # Errors
    /// When this platform has no release archives, GitHub can't be reached, no stable release
    /// exists, or the release lacks a valid archive for this platform.
    pub fn check(&self) -> Result<Check, SelfUpdateError> {
        let platform = self.platform()?;
        let release = self.latest_release()?;
        let comparison = self.compare_release(&release)?;
        let asset = self.select_asset(platform, &release)?;
        Ok(Check { comparison, asset })
    }

    /// What `bp self check` reports for an executable `owner` manages: a managed `bp` never
    /// installs a release archive, so only versions are compared; a standalone one also needs a
    /// valid archive for this platform, as [`Updater::check`] requires.
    ///
    /// # Errors
    /// As [`Updater::compare`] for a managed `bp` and [`Updater::check`] for a standalone one.
    pub fn compare_for(&self, owner: &InstallOwner) -> Result<Comparison, SelfUpdateError> {
        match owner {
            InstallOwner::Managed(_) => self.compare(),
            InstallOwner::Standalone => self.check().map(|check| check.comparison),
        }
    }

    /// Decide what `bp self update` does for `executable`.
    ///
    /// A `bp` a packager built is refused without asking GitHub. One cargo or mise manages is
    /// compared with the latest release and is [`Plan::UpToDate`] or refused with that tool's
    /// instructions. A standalone `bp` is refused without asking GitHub when it is not a stable
    /// release build or not named `bp` (`bp.exe`); otherwise it is checked like
    /// [`Updater::check`].
    ///
    /// # Errors
    /// When another tool manages `executable` and it is not up to date (or the comparison
    /// failed), the standalone `executable` can't replace itself, or the check fails.
    pub fn plan(&self, executable: &Executable) -> Result<Plan, SelfUpdateError> {
        let Some(manager) = executable.owner.manager() else {
            let current = self.installable(executable)?;
            let check = self.check()?;
            return Ok(match check.comparison.status {
                UpdateStatus::Available => Plan::Install(check),
                UpdateStatus::UpToDate | UpdateStatus::NotComparable => Plan::UpToDate(current),
            });
        };
        if matches!(manager, Manager::Packager(_)) {
            return Err(managed(executable, manager, None));
        }
        let comparison = self
            .compare()
            .map_err(|source| SelfUpdateError::ManagedCheckFailed {
                path: executable.path.clone(),
                manager: manager.clone(),
                source: Box::new(source),
            })?;
        match (comparison.status, &comparison.current) {
            (UpdateStatus::UpToDate, CurrentBuild::Stable(current)) => Ok(Plan::UpToDate(*current)),
            _ => Err(managed(executable, manager, Some(comparison.latest))),
        }
    }

    /// GitHub's latest release, as its API reports it.
    fn latest_release(&self) -> Result<GitHubRelease, SelfUpdateError> {
        let url = format!("{}/repos/{REPOSITORY}/releases/latest", self.api_base);
        self.urls.check(&url)?;
        let mut request = self
            .agent
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", GITHUB_API_VERSION);
        if let Some(token) = &self.token
            && self.urls.allows_github_token(&url, &self.api_base)
        {
            request = request.header("Authorization", token.bearer_header());
        }
        let mut response = request.call().map_err(|source| SelfUpdateError::Http {
            url: url.clone(),
            source,
        })?;
        match response.status().as_u16() {
            200 => {}
            404 => return Err(SelfUpdateError::NoStableRelease),
            status => return Err(api_status_error(url, status, response.headers())),
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_METADATA_BYTES)
            .read_to_vec()
            .map_err(|source| SelfUpdateError::Http {
                url: url.clone(),
                source,
            })?;
        serde_json::from_slice(&body).map_err(SelfUpdateError::Metadata)
    }

    fn compare_release(&self, release: &GitHubRelease) -> Result<Comparison, SelfUpdateError> {
        let not_stable = |reason| SelfUpdateError::NotStable {
            tag: release.tag_name.clone(),
            reason,
        };
        if release.draft {
            return Err(not_stable(NotStableReason::Draft));
        }
        if release.prerelease {
            return Err(not_stable(NotStableReason::Prerelease));
        }
        let latest = StableVersion::parse_tag(&release.tag_name)
            .ok_or_else(|| not_stable(NotStableReason::Tag))?;
        self.urls.check(&release.html_url)?;
        let status = match &self.current {
            CurrentBuild::Stable(current) if *current < latest => UpdateStatus::Available,
            CurrentBuild::Stable(_) => UpdateStatus::UpToDate,
            CurrentBuild::Unstable(_) => UpdateStatus::NotComparable,
        };
        Ok(Comparison {
            current: self.current.clone(),
            latest,
            release_url: release.html_url.clone(),
            status,
        })
    }

    fn select_asset(
        &self,
        platform: Platform,
        release: &GitHubRelease,
    ) -> Result<Asset, SelfUpdateError> {
        let name = platform.asset_name();
        let mut matching = release.assets.iter().filter(|asset| asset.name == name);
        let missing = |duplicate| SelfUpdateError::MissingAsset {
            tag: release.tag_name.clone(),
            asset: name.clone(),
            duplicate,
        };
        let asset = matching.next().ok_or_else(|| missing(AssetCount::None))?;
        if matching.next().is_some() {
            return Err(missing(AssetCount::Duplicate));
        }
        let invalid = |field, value: String| SelfUpdateError::InvalidAsset {
            asset: name.clone(),
            field,
            value,
        };
        if asset.size == 0 || asset.size > MAX_ARCHIVE_BYTES {
            return Err(invalid("size", asset.size.to_string()));
        }
        self.urls.check(&asset.browser_download_url)?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(parse_digest)
            .ok_or_else(|| invalid("digest", asset.digest.clone().unwrap_or_default()))?;
        Ok(Asset {
            name: asset.name.clone(),
            url: asset.browser_download_url.clone(),
            size: asset.size,
            digest,
        })
    }

    /// The running release's version, when the standalone `executable` is one `bp self update`
    /// may replace: this platform has release archives, this is a stable release build, and the
    /// executable is named `bp` (`bp.exe`). Needs no network, so `bp self update` can refuse
    /// before asking GitHub.
    fn installable(&self, executable: &Executable) -> Result<StableVersion, SelfUpdateError> {
        let platform = self.platform()?;
        let current = match &self.current {
            CurrentBuild::Stable(version) => *version,
            CurrentBuild::Unstable(version) => {
                return Err(SelfUpdateError::UnstableBuild {
                    version: version.clone(),
                });
            }
        };
        let expected = platform.executable_name();
        let name = executable
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name != expected {
            return Err(SelfUpdateError::ExecutableName { name, expected });
        }
        Ok(current)
    }

    /// Download the checked release and swap it in for `executable`.
    ///
    /// `Err` means nothing was replaced. Once the swap happens the result is `Ok`, with any error
    /// from a later step in [`Applied::InstalledWithError`].
    ///
    /// # Errors
    /// When another tool manages the executable, it can't replace itself (see [`Updater::plan`]),
    /// the release is not newer, or downloading, verifying, extracting, or staging the new
    /// executable fails.
    pub fn apply(
        &self,
        check: &Check,
        executable: &Executable,
    ) -> Result<Applied, SelfUpdateError> {
        let latest = check.comparison.latest;
        if let Some(manager) = executable.owner.manager() {
            return Err(managed(executable, manager, Some(latest)));
        }
        let target = executable.path();
        let current = self.installable(executable)?;
        if latest <= current {
            return Err(SelfUpdateError::NotNewer { current, latest });
        }
        let platform = self.platform()?;
        let expected = platform.executable_name();
        let dir = target
            .parent()
            .ok_or_else(|| SelfUpdateError::LocateExecutable(io::ErrorKind::NotFound.into()))?;
        let fingerprint = hash_file(target)?;
        let permissions = std::fs::metadata(target)
            .map_err(io_error("read", target))?
            .permissions();

        // Fails before any download when bp can't write beside the executable.
        let mut archive = tempfile::Builder::new()
            .prefix(".bp-download-")
            .tempfile_in(dir)
            .map_err(write_error("create a temporary file in", dir))?;
        self.download(&check.asset, archive.as_file_mut())?;

        let mut stage = tempfile::Builder::new()
            .prefix(".bp-update-")
            .tempfile_in(dir)
            .map_err(write_error("create a temporary file in", dir))?;
        extract(
            &check.asset.name,
            platform.archive(),
            archive.as_file_mut(),
            expected,
            stage.as_file_mut(),
        )?;
        drop(archive);
        let stage_path = stage.path().to_path_buf();
        stage
            .as_file()
            .set_permissions(permissions)
            .map_err(io_error("set permissions on", &stage_path))?;
        stage
            .as_file()
            .sync_all()
            .map_err(io_error("write", &stage_path))?;

        if hash_file(target)? != fingerprint {
            return Err(SelfUpdateError::ExecutableChanged {
                path: target.to_path_buf(),
            });
        }
        let installed = Installed {
            previous: current,
            version: latest,
            executable: target.to_path_buf(),
        };
        let after_swap = self.swap(stage, target)?;
        Ok(match after_swap {
            Ok(()) => Applied::Installed(installed),
            Err(err) => Applied::InstalledWithError(installed, err),
        })
    }

    /// Replace `target` with `stage`. The outer error means nothing was replaced; the inner one
    /// is a failure after the swap.
    fn swap(
        &self,
        stage: NamedTempFile,
        target: &Path,
    ) -> Result<Result<(), SelfUpdateError>, SelfUpdateError> {
        match self.swap {
            Swap::Rename => {
                stage
                    .persist(target)
                    .map_err(|err| write_error("replace", target)(err.error))?;
                Ok(sync_parent(target))
            }
            Swap::SelfReplace => {
                self_replace::self_replace(stage.path()).map_err(write_error("replace", target))?;
                Ok(stage.close().map_err(io_error("remove", target)))
            }
        }
    }

    /// Stream `asset` into `file`, checking its size and SHA-256 digest.
    fn download(&self, asset: &Asset, file: &mut File) -> Result<(), SelfUpdateError> {
        let response = self.get_following_redirects(&asset.url)?;
        let mut body = response
            .into_body()
            .into_with_config()
            .reader()
            .take(asset.size + 1);
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; 64 * 1024];
        let mut received = 0_u64;
        loop {
            let read = body
                .read(&mut buffer)
                .map_err(|source| SelfUpdateError::Io {
                    action: "download",
                    path: PathBuf::from(&asset.url),
                    source,
                })?;
            if read == 0 {
                break;
            }
            let chunk = &buffer[..read];
            hasher.update(chunk);
            file.write_all(chunk)
                .map_err(|source| SelfUpdateError::Io {
                    action: "write the download of",
                    path: PathBuf::from(&asset.name),
                    source,
                })?;
            received += read as u64;
        }
        if received != asset.size {
            return Err(SelfUpdateError::SizeMismatch {
                asset: asset.name.clone(),
                expected: asset.size,
                actual: received,
            });
        }
        if hasher.finalize().as_slice() != asset.digest {
            return Err(SelfUpdateError::DigestMismatch {
                asset: asset.name.clone(),
            });
        }
        file.rewind().map_err(|source| SelfUpdateError::Io {
            action: "read the download of",
            path: PathBuf::from(&asset.name),
            source,
        })
    }

    /// GET `url`, following redirects only to URLs the policy allows.
    fn get_following_redirects(&self, url: &str) -> Result<Response<ureq::Body>, SelfUpdateError> {
        let mut current = url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            self.urls.check(&current)?;
            let response =
                self.agent
                    .get(&current)
                    .call()
                    .map_err(|source| SelfUpdateError::Http {
                        url: current.clone(),
                        source,
                    })?;
            let status = response.status();
            if status.is_redirection() {
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| SelfUpdateError::HttpStatus {
                        url: current.clone(),
                        status: status.as_u16(),
                    })?;
                location.clone_into(&mut current);
                continue;
            }
            if !status.is_success() {
                return Err(SelfUpdateError::HttpStatus {
                    url: current,
                    status: status.as_u16(),
                });
            }
            return Ok(response);
        }
        Err(SelfUpdateError::TooManyRedirects {
            url: url.to_owned(),
        })
    }
}

/// Map a non-200 GitHub API status to either a rate-limit error or a plain HTTP status error.
fn api_status_error(url: String, status: u16, headers: &ureq::http::HeaderMap) -> SelfUpdateError {
    if matches!(status, 403 | 429) {
        let remaining_zero = header_str(headers, "x-ratelimit-remaining") == Some("0");
        let retry_after = header_str(headers, "retry-after").map(parse_retry_after);
        if remaining_zero || retry_after.is_some() {
            let reset = retry_after.or_else(|| {
                header_str(headers, "x-ratelimit-reset")
                    .and_then(|value| value.parse::<u64>().ok())
                    .map(RateLimitReset::AtUnix)
            });
            return SelfUpdateError::RateLimited { status, reset };
        }
    }
    SelfUpdateError::HttpStatus { url, status }
}

fn header_str<'a>(headers: &'a ureq::http::HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn parse_retry_after(raw: &str) -> RateLimitReset {
    raw.parse::<u64>().map_or_else(
        |_| RateLimitReset::HttpDate(raw.to_owned()),
        |secs| RateLimitReset::After(Duration::from_secs(secs)),
    )
}

/// rustls with *ring*, which builds with only a C compiler on every release target. rustls
/// deprecates it for lacking post-quantum key exchange; that matters little here, where every
/// download is also checked against GitHub's digest.
#[expect(
    deprecated,
    reason = "ring is deprecated only for lacking post-quantum key exchange"
)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// GitHub's release metadata, as much as the update needs.
#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    // ast-grep-ignore: rust-no-bool-field — mirrors GitHub's release JSON; `check_release` refuses true
    draft: bool,
    #[serde(default)]
    // ast-grep-ignore: rust-no-bool-field — mirrors GitHub's release JSON; `check_release` refuses true
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

/// Parse `sha256:` followed by 64 lowercase hex digits.
fn parse_digest(value: &str) -> Option<[u8; 32]> {
    let hex = value.strip_prefix("sha256:")?.as_bytes();
    if hex.len() != 64 {
        return None;
    }
    let (pairs, []) = hex.as_chunks::<2>() else {
        return None;
    };
    let mut digest = [0_u8; 32];
    for (byte, pair) in digest.iter_mut().zip(pairs) {
        *byte = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
    }
    Some(digest)
}

fn hex_digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

fn hash_file(path: &Path) -> Result<[u8; 32], SelfUpdateError> {
    let mut file = File::open(path).map_err(io_error("read", path))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(io_error("read", path))?;
        if read == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..read]);
    }
}

#[cfg(unix)]
fn sync_parent(target: &Path) -> Result<(), SelfUpdateError> {
    let Some(dir) = target.parent() else {
        return Ok(());
    };
    File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(io_error("sync", dir))
}

#[cfg(not(unix))]
fn sync_parent(_target: &Path) -> Result<(), SelfUpdateError> {
    Ok(())
}

/// Copy the one regular file named `member` at the archive's root into `destination`.
fn extract(
    asset: &str,
    kind: ArchiveKind,
    archive: &mut File,
    member: &'static str,
    destination: &mut File,
) -> Result<(), SelfUpdateError> {
    match kind {
        ArchiveKind::TarGz => extract_tar_gz(archive, member, destination),
        ArchiveKind::Zip => extract_zip(archive, member, destination),
    }
    .map_err(|source| SelfUpdateError::InvalidArchive {
        asset: asset.to_owned(),
        source,
    })
}

/// Why a release archive can't be installed from.
#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error(transparent)]
    Read(#[from] io::Error),

    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),

    #[error("it has no {member} at its root")]
    MissingMember { member: &'static str },

    #[error("{} is not at the archive's root", path.display())]
    NotAtRoot { path: PathBuf },

    #[error("{member} is not a regular file")]
    NotRegular { member: &'static str },

    #[error("it contains {member} more than once")]
    Duplicate { member: &'static str },

    #[error("{member} is empty")]
    Empty { member: &'static str },

    #[error("{member} is larger than {MAX_BINARY_BYTES} bytes")]
    TooLarge { member: &'static str },

    #[error("{member} does not match the size the archive records for it")]
    Truncated { member: &'static str },

    #[error("it expands to more than {MAX_EXPANDED_BYTES} bytes")]
    ExpandsTooFar,

    #[error("it has more than {MAX_ZIP_ENTRIES} entries")]
    TooManyEntries,
}

/// What kind of archive entry a candidate for the executable is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Regular,
    Other,
}

fn extract_tar_gz(
    archive: &mut File,
    member: &'static str,
    destination: &mut File,
) -> Result<(), ArchiveError> {
    let expanded = flate2::read::GzDecoder::new(archive).take(MAX_EXPANDED_BYTES + 1);
    let mut tar = tar::Archive::new(expanded);
    let mut found = None;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if path.file_name() != Some(OsStr::new(member)) {
            continue;
        }
        let size = entry.header().size()?;
        let kind = if entry.header().entry_type() == tar::EntryType::Regular {
            EntryKind::Regular
        } else {
            EntryKind::Other
        };
        check_member(&path, member, kind, size, found)?;
        let copied = io::copy(&mut entry, destination)?;
        if copied != size {
            return Err(ArchiveError::Truncated { member });
        }
        found = Some(copied);
    }
    let mut rest = tar.into_inner();
    io::copy(&mut rest, &mut io::sink())?;
    if rest.limit() == 0 {
        return Err(ArchiveError::ExpandsTooFar);
    }
    found
        .map(drop)
        .ok_or(ArchiveError::MissingMember { member })
}

fn extract_zip(
    archive: &mut File,
    member: &'static str,
    destination: &mut File,
) -> Result<(), ArchiveError> {
    let mut zip = zip::ZipArchive::new(archive)?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err(ArchiveError::TooManyEntries);
    }
    let mut found = None;
    for index in 0..zip.len() {
        let mut file = zip.by_index(index)?;
        let path = PathBuf::from(file.name()?.replace('\\', "/"));
        if path.file_name() != Some(OsStr::new(member)) {
            continue;
        }
        let size = file.size();
        let kind = if file.is_file() && !file.is_symlink() {
            EntryKind::Regular
        } else {
            EntryKind::Other
        };
        check_member(&path, member, kind, size, found)?;
        let copied = io::copy(&mut (&mut file).take(MAX_BINARY_BYTES + 1), destination)?;
        if copied != size {
            return Err(ArchiveError::Truncated { member });
        }
        found = Some(copied);
    }
    found
        .map(drop)
        .ok_or(ArchiveError::MissingMember { member })
}

fn check_member(
    path: &Path,
    member: &'static str,
    kind: EntryKind,
    size: u64,
    found: Option<u64>,
) -> Result<(), ArchiveError> {
    if path != Path::new(member) {
        return Err(ArchiveError::NotAtRoot {
            path: path.to_path_buf(),
        });
    }
    if kind != EntryKind::Regular {
        return Err(ArchiveError::NotRegular { member });
    }
    if found.is_some() {
        return Err(ArchiveError::Duplicate { member });
    }
    if size == 0 {
        return Err(ArchiveError::Empty { member });
    }
    if size > MAX_BINARY_BYTES {
        return Err(ArchiveError::TooLarge { member });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
