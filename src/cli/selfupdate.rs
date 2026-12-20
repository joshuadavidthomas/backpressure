//! `bp self`: check for and install new releases of `bp`.

use std::io::Write;
use std::process::ExitCode;

use clap::Subcommand;

use super::Failure;
use crate::selfupdate::Applied;
use crate::selfupdate::Executable;
use crate::selfupdate::InstallOwner;
use crate::selfupdate::Installed;
use crate::selfupdate::Plan;
use crate::selfupdate::UpdateStatus;
use crate::selfupdate::Updater;
use crate::selfupdate::managed_update_advice;

pub(super) const AFTER_LONG_HELP: &str = "\
bp never checks for updates on its own: only these commands go online. Pre-releases are never offered.

Examples:
  bp self check
  bp self update";

const CHECK_AFTER_LONG_HELP: &str = "\
Asks GitHub for the latest stable release of bp and compares its version with this one. A pre-release, or a development build such as one built from a git checkout (`bp --version` names its commit), has no stable version to compare.

When a newer release is available, bp says to run `bp self update`. A bp that cargo, mise, or a package manager manages (detection is best effort) updates with that tool instead, so bp prints the command that updates it, followed by `bp lang update`.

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

bp leaves alone a bp that cargo, mise, or a package manager manages (detection is best effort), and instead prints the command that updates it with that tool, followed by `bp lang update`. For cargo and mise, it first asks GitHub for the latest release and exits 0 if this bp is already that release or newer. A package manager's build of bp is refused without going online. A standalone pre-release or development build can't update itself.

If GITHUB_TOKEN or GH_TOKEN is set (GITHUB_TOKEN takes precedence), bp sends it to api.github.com (never to asset download redirects) to raise GitHub's API rate limit on shared runners, CI fleets, and VPNs.

Exit status:
  0  bp was updated, or is already the latest release (whether bp or another tool manages it).
  1  The update or the pack update failed, or another tool manages this bp and must update it.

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
    // Without the executable's location, report as for a standalone bp.
    let owner = Executable::current().map_or(InstallOwner::Standalone, |exe| exe.owner().clone());
    let comparison = match Updater::for_this_build().compare_for(&owner) {
        Ok(comparison) => comparison,
        Err(err) => {
            eprintln!("error: {err}");
            return Ok(ExitCode::from(CHECK_FAILED));
        }
    };
    let current = comparison.current();
    let latest = comparison.latest();
    let code = match comparison.status() {
        UpdateStatus::UpToDate => {
            writeln!(
                writer,
                "bp {current} is up to date (latest release: {latest})."
            )?;
            0
        }
        UpdateStatus::Available => {
            let available = format_args!("bp {latest} is available (this is {current})");
            match owner.manager() {
                Some(manager) => {
                    writeln!(writer, "{}.", managed_update_advice(available, manager))?;
                }
                None => writeln!(writer, "{available}: run `bp self update`.")?,
            }
            writeln!(writer, "Release notes: {}", comparison.release_url())?;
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

/// `bp self update`: replace this executable with the latest release, then update packs.
fn update<W: Write>(writer: &mut W) -> Result<ExitCode, Failure> {
    let updater = Updater::for_this_build();
    let executable = Executable::current()?;
    let check = match updater.plan(&executable)? {
        Plan::UpToDate(current) => {
            writeln!(writer, "bp {current} is already the latest release.")?;
            return Ok(ExitCode::SUCCESS);
        }
        Plan::Install(check) => check,
    };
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
