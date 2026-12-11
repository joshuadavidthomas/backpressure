use std::process::Command;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use sha2::Digest;
use sha2::Sha256;

use crate::error::Error;
use crate::fs::LockMode;
use crate::fs::LockedFile;
use crate::fs::ensure_cachedir_tag;
use crate::fs::ensure_gitignore;
use crate::fs::rm_rf;
use crate::fs::write_atomic;

/// Current versioned bucket name for the two-tier Git grammar cache.
pub const GIT_CACHE_BUCKET: &str = "git-v0";

const STRIPPED_GIT_ENV_VARS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

/// Classified Git revision target (modeled on `uv-git-types::GitReference`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum GitRefKind<'a> {
    DefaultBranch,
    NamedRef(&'a str),
    FullCommit(&'a str),
    AmbiguousHex(&'a str),
    BranchOrTag(&'a str),
}

impl<'a> GitRefKind<'a> {
    fn classify(rev: &'a str) -> Self {
        let trimmed = rev.trim();
        if trimmed.is_empty() || trimmed == "HEAD" {
            Self::DefaultBranch
        } else if trimmed.starts_with("refs/") {
            Self::NamedRef(trimmed)
        } else if trimmed.len() == 40 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            Self::FullCommit(trimmed)
        } else if trimmed.len() >= 7 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            Self::AmbiguousHex(trimmed)
        } else {
            Self::BranchOrTag(trimmed)
        }
    }
}

/// Build a sanitized `git` [`Command`] modeled on `uv-git`:
/// - strips `GIT_DIR` / `GIT_WORK_TREE` / etc. so running inside a git hook never leaks the outer repo
/// - sets `GIT_TERMINAL_PROMPT=0` so auth failures never hang waiting on stdin
#[must_use]
pub fn git_command(cwd: Option<&Utf8Path>) -> Command {
    let mut cmd = Command::new("git");
    if let Some(dir) = cwd {
        cmd.current_dir(dir.as_std_path());
    }
    for var in STRIPPED_GIT_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

/// Run a sanitized git command, capturing stdout on success and scrubbing credentials on error.
pub(crate) fn run_git_capture(
    cwd: Option<&Utf8Path>,
    args: &[&str],
    repo_for_redaction: Option<&str>,
) -> Result<String, Error> {
    let output = git_command(cwd).args(args).output().map_err(Error::GitIo)?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }

    let raw_stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let detail = match repo_for_redaction {
        Some(repo) => scrub_credentials(&raw_stderr, repo),
        None => raw_stderr,
    };
    let safe_args = args
        .iter()
        .map(|arg| match repo_for_redaction {
            Some(repo) => scrub_credentials(arg, repo),
            None => (*arg).to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" ");

    Err(Error::GitCommand {
        command: format!("git {safe_args}"),
        detail,
    })
}

/// Normalize a Git repository URL for stable cache keying (modeled on `uv-cache-key::CanonicalUrl`).
#[must_use]
pub fn canonicalize_repo_url(raw: &str) -> String {
    let without_creds = redact_url(raw);
    let no_frag = without_creds.split('#').next().unwrap_or(&without_creds);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let trimmed = no_query.trim_end_matches('/');
    let stripped = trimmed.strip_suffix(".git").unwrap_or(trimmed);

    if let Some((prefix, rest)) = stripped.split_once("://")
        && let Some((host, path)) = rest.split_once('/')
        && host.eq_ignore_ascii_case("github.com")
    {
        return format!(
            "{}://{}/{}",
            prefix.to_ascii_lowercase(),
            host.to_ascii_lowercase(),
            path.to_ascii_lowercase()
        );
    }
    stripped.to_owned()
}

/// Deterministic 16-hex-char SHA-256 digest for cache directory keys.
#[must_use]
pub(crate) fn short_sha256(input: &[u8]) -> String {
    let full = sha256_hex(input);
    full[..16].to_owned()
}

/// Full lowercase hex SHA-256 digest.
#[must_use]
pub fn sha256_hex(input: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

/// Fetch and check out `(repo, rev)` through the two-tier `git-v0` cache, returning the
/// ready working-tree directory and resolved 40-char commit OID.
pub fn fetch_and_checkout_cached(
    cache_root: &Utf8Path,
    repo: &str,
    rev: &str,
) -> Result<(Utf8PathBuf, String), Error> {
    std::fs::create_dir_all(cache_root).map_err(|err| Error::Fs {
        path: cache_root.to_owned(),
        source: err,
    })?;
    ensure_cachedir_tag(cache_root);
    ensure_gitignore(cache_root);

    let git_root = cache_root.join(GIT_CACHE_BUCKET);
    let canonical = canonicalize_repo_url(repo);
    let digest = short_sha256(canonical.as_bytes());

    // Acquire per-repository exclusive lock so parallel pack installs serialize cleanly.
    let lock_path = git_root.join("locks").join(format!("{digest}.lock"));
    let _repo_lock = LockedFile::acquire(&lock_path, LockMode::Exclusive, &canonical)?;

    let db_dir = git_root.join("db").join(&digest);
    let oid = fetch_into_db(&db_dir, repo, rev)?;
    let short_oid = rev_parse_short(&db_dir, &oid)?;

    let checkout_dir = git_root.join("checkouts").join(&digest).join(&short_oid);
    let ok_marker = git_root
        .join("checkouts")
        .join(&digest)
        .join(format!("{short_oid}.ok"));

    ensure_checkout(&db_dir, &digest, &checkout_dir, &ok_marker, &oid)?;

    Ok((checkout_dir, oid))
}

/// Fetch only `<subdir>/<name>` from `repo` at `rev` into `<scratch>/registry` and return its path.
///
/// `rev` is a full commit SHA (fetched directly, which GitHub allows for any commit reachable
/// from a branch or tag), a tag or branch name, or empty / `HEAD` for the default branch.
pub fn sparse_fetch_pack(
    repo: &str,
    subdir: &str,
    name: &str,
    rev: &str,
    scratch: &Utf8Path,
) -> Result<Utf8PathBuf, Error> {
    let checkout_dir = scratch.join("registry");
    let rel_pack = if subdir.is_empty() {
        name.to_owned()
    } else {
        format!("{subdir}/{name}")
    };

    let branch = match GitRefKind::classify(rev) {
        GitRefKind::FullCommit(sha) => {
            run_git_capture(None, &["init", "-q", checkout_dir.as_str()], None)?;
            run_git_capture(
                Some(&checkout_dir),
                &[
                    "fetch",
                    "-q",
                    "--depth",
                    "1",
                    "--filter=blob:none",
                    repo,
                    sha,
                ],
                Some(repo),
            )?;
            None
        }
        GitRefKind::DefaultBranch => Some(None),
        GitRefKind::NamedRef(named) => Some(Some(
            named
                .strip_prefix("refs/tags/")
                .or_else(|| named.strip_prefix("refs/heads/"))
                .unwrap_or(named),
        )),
        GitRefKind::AmbiguousHex(named) | GitRefKind::BranchOrTag(named) => Some(Some(named)),
    };
    // `None`: a commit was fetched into a fresh repository; `Some(branch)`: clone instead.
    let checkout_target = if let Some(branch) = branch {
        let mut args = vec![
            "clone",
            "-q",
            "--depth",
            "1",
            "--filter=blob:none",
            "--no-checkout",
        ];
        if let Some(branch) = branch {
            args.extend(["--branch", branch]);
        }
        args.extend([repo, checkout_dir.as_str()]);
        run_git_capture(None, &args, Some(repo))?;
        None
    } else {
        Some("FETCH_HEAD")
    };
    run_git_capture(
        Some(&checkout_dir),
        &["sparse-checkout", "set", "--cone", rel_pack.as_str()],
        Some(repo),
    )?;
    let mut checkout = vec!["checkout", "-q"];
    checkout.extend(checkout_target);
    run_git_capture(Some(&checkout_dir), &checkout, Some(repo))?;

    Ok(checkout_dir.join(&rel_pack))
}

fn fetch_into_db(db_dir: &Utf8Path, repo: &str, rev: &str) -> Result<String, Error> {
    let ref_kind = GitRefKind::classify(rev);

    // Try existing DB first; short-circuit network fetch if a pinned 40-hex commit is already present.
    if is_valid_git_repo(db_dir) {
        if let GitRefKind::FullCommit(sha) = ref_kind
            && db_contains_commit(db_dir, sha)
        {
            return Ok(sha.to_ascii_lowercase());
        }
        if let Ok(oid) = fetch_and_resolve(db_dir, repo, &ref_kind) {
            return Ok(oid);
        }
        // Self-heal corrupt or diverged DB by wiping and re-initializing cleanly.
        rm_rf(db_dir)?;
    }

    init_db_dir(db_dir)?;
    fetch_and_resolve(db_dir, repo, &ref_kind)
}

fn init_db_dir(db_dir: &Utf8Path) -> Result<(), Error> {
    std::fs::create_dir_all(db_dir).map_err(|err| Error::Fs {
        path: db_dir.to_owned(),
        source: err,
    })?;
    let _ = run_git_capture(Some(db_dir), &["init", "-q"], None)?;
    Ok(())
}

/// Probe `dir` explicitly with `--git-dir=.git` so an empty/corrupt cache dir never walks
/// up into an outer workspace's `.git` repository (modeled on `uv-git::GitRepository::open`).
fn is_valid_git_repo(dir: &Utf8Path) -> bool {
    if !dir.join(".git").exists() {
        return false;
    }
    git_command(Some(dir))
        .args(["--git-dir=.git", "rev-parse", "--git-dir"])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn db_contains_commit(db_dir: &Utf8Path, sha: &str) -> bool {
    let peeled = format!("{sha}^0");
    run_git_capture(
        Some(db_dir),
        &["--git-dir=.git", "rev-parse", "--verify", &peeled],
        None,
    )
    .is_ok_and(|resolved| resolved.eq_ignore_ascii_case(sha))
}

fn fetch_and_resolve(
    db_dir: &Utf8Path,
    repo: &str,
    ref_kind: &GitRefKind<'_>,
) -> Result<String, Error> {
    match *ref_kind {
        GitRefKind::DefaultBranch => {
            fetch_refspec(db_dir, repo, "+HEAD:refs/remotes/origin/HEAD")?;
            rev_parse_commit(db_dir, "refs/remotes/origin/HEAD")
        }
        GitRefKind::NamedRef(r) => {
            let spec = format!("+{r}:{r}");
            fetch_refspec(db_dir, repo, &spec)?;
            rev_parse_commit(db_dir, r)
        }
        GitRefKind::FullCommit(sha) => {
            let spec = format!("+{sha}:refs/commit/{sha}");
            if fetch_refspec(db_dir, repo, &spec).is_err() {
                // Fallback for servers that disallow fetching unadvertised OIDs directly.
                fetch_all_refs(db_dir, repo)?;
            }
            rev_parse_commit(db_dir, sha)
        }
        GitRefKind::BranchOrTag(name) => {
            let tag_spec = format!("+refs/tags/{name}:refs/remotes/origin/tags/{name}");
            let branch_spec = format!("+refs/heads/{name}:refs/remotes/origin/{name}");
            if fetch_refspec(db_dir, repo, &tag_spec).is_ok() {
                rev_parse_commit(db_dir, &format!("refs/remotes/origin/tags/{name}"))
            } else {
                fetch_refspec(db_dir, repo, &branch_spec)?;
                rev_parse_commit(db_dir, &format!("refs/remotes/origin/{name}"))
            }
        }
        GitRefKind::AmbiguousHex(short) => {
            fetch_all_refs(db_dir, repo)?;
            rev_parse_commit(db_dir, &format!("refs/remotes/origin/{short}"))
                .or_else(|_| rev_parse_commit(db_dir, &format!("refs/remotes/origin/tags/{short}")))
                .or_else(|_| rev_parse_commit(db_dir, short))
        }
    }
}

fn fetch_refspec(db_dir: &Utf8Path, repo: &str, refspec: &str) -> Result<(), Error> {
    let shallow = run_git_capture(
        Some(db_dir),
        &[
            "fetch",
            "--depth=1",
            "--force",
            "--update-head-ok",
            "--no-tags",
            repo,
            refspec,
        ],
        Some(repo),
    );
    if shallow.is_ok() {
        return Ok(());
    }
    let _ = run_git_capture(
        Some(db_dir),
        &[
            "fetch",
            "--force",
            "--update-head-ok",
            "--no-tags",
            repo,
            refspec,
        ],
        Some(repo),
    )?;
    Ok(())
}

fn fetch_all_refs(db_dir: &Utf8Path, repo: &str) -> Result<(), Error> {
    let _ = run_git_capture(
        Some(db_dir),
        &[
            "fetch",
            "--force",
            "--update-head-ok",
            "--tags",
            repo,
            "+refs/heads/*:refs/remotes/origin/*",
            "+HEAD:refs/remotes/origin/HEAD",
        ],
        Some(repo),
    )?;
    Ok(())
}

/// Resolve `rev^0` so annotated tags peel cleanly to their target commit OID.
fn rev_parse_commit(db_dir: &Utf8Path, rev: &str) -> Result<String, Error> {
    let peeled = format!("{rev}^0");
    run_git_capture(
        Some(db_dir),
        &["--git-dir=.git", "rev-parse", "--verify", &peeled],
        None,
    )
}

fn rev_parse_short(db_dir: &Utf8Path, oid: &str) -> Result<String, Error> {
    run_git_capture(
        Some(db_dir),
        &["--git-dir=.git", "rev-parse", "--short=12", oid],
        None,
    )
}

fn ensure_checkout(
    db_dir: &Utf8Path,
    digest: &str,
    checkout_dir: &Utf8Path,
    ok_marker: &Utf8Path,
    oid: &str,
) -> Result<(), Error> {
    if ok_marker.is_file() && checkout_head_matches(checkout_dir, oid) {
        return Ok(());
    }

    // Remove readiness marker BEFORE wiping/recloning so interrupted checkouts are never trusted.
    rm_rf(ok_marker)?;
    rm_rf(checkout_dir)?;

    std::fs::create_dir_all(checkout_dir).map_err(|err| Error::Fs {
        path: checkout_dir.to_owned(),
        source: err,
    })?;
    let _ = run_git_capture(Some(checkout_dir), &["init", "-q"], None)?;

    // Point the checkout at `db_dir`'s object store via a relative forward-slash Git alternates
    // path (resolved from `<git_root>/checkouts/<digest>/<short_oid>/.git/objects`), so checkouts
    // stay relocatable across CI cache restores and portable on Windows.
    let alternates_path = checkout_dir
        .join(".git")
        .join("objects")
        .join("info")
        .join("alternates");
    let alternates_line = format!("../../../../../db/{digest}/.git/objects\n");
    write_atomic(&alternates_path, alternates_line.as_bytes())?;

    let db_shallow = db_dir.join(".git").join("shallow");
    if db_shallow.is_file() {
        let checkout_shallow = checkout_dir.join(".git").join("shallow");
        std::fs::copy(&db_shallow, &checkout_shallow).map_err(|err| Error::Fs {
            path: checkout_shallow,
            source: err,
        })?;
    }

    let _ = run_git_capture(Some(checkout_dir), &["reset", "--hard", "-q", oid], None)?;

    write_atomic(ok_marker, oid.as_bytes())
}

fn checkout_head_matches(checkout_dir: &Utf8Path, expected_oid: &str) -> bool {
    if !is_valid_git_repo(checkout_dir) {
        return false;
    }
    run_git_capture(
        Some(checkout_dir),
        &["--git-dir=.git", "rev-parse", "--verify", "HEAD^{commit}"],
        None,
    )
    .is_ok_and(|head| head.eq_ignore_ascii_case(expected_oid))
}

fn redact_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    if let Some((_, host)) = authority.rsplit_once('@') {
        format!("{scheme}://{host}{tail}")
    } else {
        url.to_owned()
    }
}

fn scrub_credentials(text: &str, repo: &str) -> String {
    let redacted = redact_url(repo);
    if redacted == repo {
        text.to_owned()
    } else {
        text.replace(repo, &redacted)
    }
}
