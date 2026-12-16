//! `bp self`: check for and install new releases of `bp`.

use std::io::Write;
use std::process::ExitCode;

use clap::Subcommand;

use super::Failure;
use crate::selfupdate::Applied;
use crate::selfupdate::Executable;
use crate::selfupdate::InstallOwner;
use crate::selfupdate::Installed;
use crate::selfupdate::UpdateStatus;
use crate::selfupdate::Updater;

pub(super) const AFTER_LONG_HELP: &str = "\
bp never checks for updates on its own: only these commands go online. Pre-releases are never offered.

Examples:
  bp self check
  bp self update";

const CHECK_AFTER_LONG_HELP: &str = "\
Asks GitHub for the latest stable release of bp and compares its version with this one. A pre-release, or a development build such as one built from a git checkout (`bp --version` names its commit), has no stable version to compare.

If GITHUB_TOKEN or GH_TOKEN is set (GITHUB_TOKEN takes precedence), bp sends it to api.github.com to raise GitHub's API rate limit on shared runners, CI fleets, and VPNs.

Exit status:
  0  This bp is the latest release, or newer.
  1  A newer release is available.
  2  This bp is a pre-release or development build, so the versions can't be compared.
  3  The check failed, for example because GitHub couldn't be reached or rate-limited the request.

Examples:
  bp self check";

const UPDATE_AFTER_LONG_HELP: &str = "\
Downloads the latest stable release's archive for this platform from GitHub, checks it against the SHA-256 digest GitHub reports for it, and replaces this executable with the `bp` inside. Then it runs the new bp's `bp lang update`, so installed packs match the new version.

Only a bp installed from a release archive replaces itself. A bp installed with `cargo install` is left alone (run `cargo install backpressure` to update it), and a pre-release or development build can't update itself.

If GITHUB_TOKEN or GH_TOKEN is set (GITHUB_TOKEN takes precedence), bp sends it to api.github.com (never to asset download redirects) to raise GitHub's API rate limit on shared runners, CI fleets, and VPNs.

Exits 0 when bp was updated or is already the latest release, and 1 when the update or the pack update failed.

Examples:
  bp self update";

/// Exit status of `bp self check` when the check itself fails.
const CHECK_FAILED: u8 = 3;

/// `bp self` subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum SelfCommand {
    /// Compare this bp with the latest stable release.
    #[command(after_long_help = CHECK_AFTER_LONG_HELP)]
    Check,
    /// Replace this bp with the latest stable release, then update installed language packs.
    #[command(after_long_help = UPDATE_AFTER_LONG_HELP)]
    Update,
}

impl SelfCommand {
    pub(super) fn run<W: Write>(self, writer: &mut W) -> Result<ExitCode, Failure> {
        match self {
            Self::Check => check(writer),
            Self::Update => update(writer),
        }
    }
}

/// `bp self check`: exit 0 when up to date, 1 when an update is available, 2 when this build
/// can't be compared, and 3 when the check fails.
fn check<W: Write>(writer: &mut W) -> Result<ExitCode, Failure> {
    let check = match Updater::for_this_build().and_then(|updater| updater.check()) {
        Ok(check) => check,
        Err(err) => {
            eprintln!("error: {err}");
            return Ok(ExitCode::from(CHECK_FAILED));
        }
    };
    let current = check.current();
    let latest = check.latest();
    let code = match check.status() {
        UpdateStatus::UpToDate => {
            writeln!(
                writer,
                "bp {current} is up to date (latest release: {latest})."
            )?;
            0
        }
        UpdateStatus::Available => {
            writeln!(
                writer,
                "bp {latest} is available (this is {current}): run `{}`.\nRelease notes: {}",
                update_command(),
                check.release_url()
            )?;
            1
        }
        UpdateStatus::NotComparable => {
            writeln!(
                writer,
                "The latest release is bp {latest}. This bp ({current}) is not a stable release build, so it can't be compared."
            )?;
            2
        }
    };
    Ok(ExitCode::from(code))
}

/// How to update this bp: `cargo install` owns a bp it installed.
fn update_command() -> &'static str {
    let cargo = Executable::current().is_ok_and(|exe| exe.owner() == InstallOwner::Cargo);
    if cargo {
        "cargo install backpressure"
    } else {
        "bp self update"
    }
}

/// `bp self update`: replace this executable with the latest release, then update packs.
fn update<W: Write>(writer: &mut W) -> Result<ExitCode, Failure> {
    let updater = Updater::for_this_build()?;
    let executable = Executable::current()?;
    let current = updater.installable(&executable)?;
    let check = updater.check()?;
    if check.status() != UpdateStatus::Available {
        writeln!(writer, "bp {current} is already the latest release.")?;
        return Ok(ExitCode::SUCCESS);
    }
    let (installed, error) = match updater.apply(&check, &executable)? {
        Applied::Installed(installed) => (installed, None),
        Applied::InstalledWithError(installed, err) => (installed, Some(err)),
    };
    writeln!(
        writer,
        "Updated bp {} -> {} at {}",
        installed.previous(),
        installed.version(),
        installed.executable().display()
    )?;
    // The new bp's `lang update` writes to the same stdout: print this first.
    writer.flush()?;
    if let Some(err) = error {
        eprintln!("error: {err}");
        eprintln!("The new bp is installed; run `bp lang update` to update your language packs.");
        return Ok(ExitCode::FAILURE);
    }
    Ok(update_packs_with(&installed))
}

/// Run the new executable's `bp lang update`: it fetches packs from the new release's tag.
fn update_packs_with(installed: &Installed) -> ExitCode {
    let status = std::process::Command::new(installed.executable())
        .args(["lang", "update"])
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => {
            eprintln!(
                "error: bp {} is installed, but `bp lang update` failed; run it again.",
                installed.version()
            );
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!(
                "error: bp {} is installed, but `bp lang update` could not start: {err}",
                installed.version()
            );
            ExitCode::FAILURE
        }
    }
}
