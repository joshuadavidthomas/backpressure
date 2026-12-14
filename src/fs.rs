use std::fmt;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::ErrorKind;
use std::path::Path;
#[cfg(windows)]
use std::time::Duration;

use camino::Utf8Path;
use camino::Utf8PathBuf;
use tempfile::NamedTempFile;

use crate::error::Error;

const CACHEDIR_TAG_CONTENT: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by backpressure (bp).\n";
const GITIGNORE_CONTENT: &str = "*\n";

/// Advisory file lock mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    Shared,
    Exclusive,
}

impl fmt::Display for LockMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Shared => "shared",
            Self::Exclusive => "exclusive",
        })
    }
}

impl LockMode {
    fn try_lock(self, file: &File) -> Result<(), std::fs::TryLockError> {
        match self {
            Self::Shared => file.try_lock_shared(),
            Self::Exclusive => file.try_lock(),
        }
    }

    fn lock_blocking(self, file: &File) -> std::io::Result<()> {
        match self {
            Self::Shared => file.lock_shared(),
            Self::Exclusive => file.lock(),
        }
    }
}

/// Cross-process advisory lock guard modeled on `uv-fs::LockedFile`.
///
/// Lock files are created without clobbering existing inodes and are intentionally
/// never unlinked on drop so waiting processes serialize on the same inode.
#[must_use]
pub struct LockedFile(File);

impl LockedFile {
    /// Acquire a shared or exclusive lock at `path`, creating parent directories as needed.
    ///
    /// Fast-paths with a non-blocking `try_lock`, logging a single contention message to
    /// `stderr` only if another process holds the lock before blocking.
    pub fn acquire(path: &Utf8Path, mode: LockMode, resource: &str) -> Result<Self, Error> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| Error::Fs {
                path: parent.to_owned(),
                source: err,
            })?;
        }

        let file = create_lock_file(path).map_err(|err| Error::LockFailed {
            mode,
            resource: resource.to_owned(),
            path: path.to_owned(),
            source: err,
        })?;

        match mode.try_lock(&file) {
            Ok(()) => Ok(Self(file)),
            Err(try_err) => {
                if is_already_locked(&try_err) {
                    eprintln!("Waiting to acquire {mode} lock for `{resource}` at {path}...");
                }
                mode.lock_blocking(&file).map_err(|err| Error::LockFailed {
                    mode,
                    resource: resource.to_owned(),
                    path: path.to_owned(),
                    source: err,
                })?;
                Ok(Self(file))
            }
        }
    }
}

impl Drop for LockedFile {
    fn drop(&mut self) {
        let _unlock_result = self.0.unlock();
    }
}

#[cfg(unix)]
fn create_lock_file(path: &Utf8Path) -> std::io::Result<File> {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(file) = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path.as_std_path())
    {
        return Ok(file);
    }

    let parent = path.parent().unwrap_or_else(|| Utf8Path::new("."));
    let tmp = NamedTempFile::new_in(parent.as_std_path())?;
    let _chmod = std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o666));

    match tmp.persist_noclobber(path.as_std_path()) {
        Ok(file) => Ok(file),
        Err(err) if err.error.kind() == ErrorKind::AlreadyExists => OpenOptions::new()
            .read(true)
            .write(true)
            .open(path.as_std_path()),
        Err(err) if is_noclobber_unsupported(&err.error) => OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.as_std_path()),
        Err(err) => Err(err.error),
    }
}

#[cfg(not(unix))]
fn create_lock_file(path: &Utf8Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.as_std_path())
}

#[cfg(unix)]
fn is_noclobber_unsupported(err: &std::io::Error) -> bool {
    // Linux returns EINVAL (22) and macOS returns ENOTSUP (45) on filesystems
    // that do not implement renameat2/renameatx_np.
    matches!(err.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput)
        || matches!(err.raw_os_error(), Some(22 | 45 | 95))
}

fn is_already_locked(err: &std::fs::TryLockError) -> bool {
    match err {
        std::fs::TryLockError::WouldBlock => true,
        std::fs::TryLockError::Error(io_err) => {
            // Windows returns ERROR_LOCK_VIOLATION (33) instead of WouldBlock.
            cfg!(windows) && io_err.raw_os_error() == Some(33)
        }
    }
}

/// Atomically write `contents` to `path` via a same-directory temp file + rename.
///
/// Retries transient `PermissionDenied` on Windows where antivirus software briefly locks files.
pub fn write_atomic(path: &Utf8Path, contents: &[u8]) -> Result<(), Error> {
    use std::io::Write;

    let parent = path.parent().unwrap_or_else(|| Utf8Path::new("."));
    std::fs::create_dir_all(parent).map_err(|err| Error::Fs {
        path: parent.to_owned(),
        source: err,
    })?;

    let mut tmp = NamedTempFile::new_in(parent.as_std_path()).map_err(|err| Error::Fs {
        path: parent.to_owned(),
        source: err,
    })?;
    tmp.write_all(contents).map_err(|err| Error::Fs {
        path: path.to_owned(),
        source: err,
    })?;
    tmp.as_file().sync_all().map_err(|err| Error::Fs {
        path: path.to_owned(),
        source: err,
    })?;

    persist_with_retry(tmp, path)
}

/// Rename `from` to `to`, retrying transient `PermissionDenied` on Windows (AV / DLL locks).
pub fn rename_with_retry(from: &Utf8Path, to: &Utf8Path) -> Result<(), Error> {
    #[cfg(windows)]
    {
        let mut delay = Duration::from_millis(10);
        for attempt in 0..10u8 {
            match std::fs::rename(from.as_std_path(), to.as_std_path()) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == ErrorKind::PermissionDenied && attempt < 9 => {
                    std::thread::sleep(delay);
                    delay = delay.saturating_mul(2);
                }
                Err(err) => {
                    return Err(Error::Fs {
                        path: to.to_owned(),
                        source: err,
                    });
                }
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from.as_std_path(), to.as_std_path()).map_err(|err| Error::Fs {
            path: to.to_owned(),
            source: err,
        })
    }
}

#[cfg(windows)]
fn persist_with_retry(mut tmp: NamedTempFile, target: &Utf8Path) -> Result<(), Error> {
    let mut delay = Duration::from_millis(10);
    for attempt in 0..10u8 {
        match tmp.persist(target.as_std_path()) {
            Ok(_) => return Ok(()),
            Err(err) if err.error.kind() == ErrorKind::PermissionDenied && attempt < 9 => {
                tmp = err.file;
                std::thread::sleep(delay);
                delay = delay.saturating_mul(2);
            }
            Err(err) => {
                return Err(Error::Fs {
                    path: target.to_owned(),
                    source: err.error,
                });
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn persist_with_retry(tmp: NamedTempFile, target: &Utf8Path) -> Result<(), Error> {
    tmp.persist(target.as_std_path())
        .map(|_| ())
        .map_err(|err| Error::Fs {
            path: target.to_owned(),
            source: err.error,
        })
}

/// Recursively remove `path` without following symlinks, clearing read-only bits on retry.
///
/// Treats missing paths as already removed. Safe against read-only git packfiles and Windows
/// read-only file unlink failures.
pub fn rm_rf(path: &Utf8Path) -> Result<(), Error> {
    rm_rf_inner(path.as_std_path(), None).map_err(|err| Error::Fs {
        path: path.to_owned(),
        source: err,
    })
}

/// Remove a pack directory while deferring `marker_file` deletion until last,
/// so an interrupted removal leaves a recognizable directory for retry.
pub(crate) fn rm_pack_dir(dir: &Utf8Path, marker_file: &str) -> Result<(), Error> {
    let fs_err = |source| Error::Fs {
        path: dir.to_owned(),
        source,
    };
    let std_dir = dir.as_std_path();
    let Some(meta) = ignore_not_found(std::fs::symlink_metadata(std_dir)).map_err(fs_err)? else {
        return Ok(());
    };
    if !meta.is_dir() {
        return rm_rf(dir);
    }

    let marker_path = std_dir.join(marker_file);
    rm_rf_inner(std_dir, Some(marker_path.as_path())).map_err(fs_err)?;
    if marker_path.exists() {
        remove_file_with_readonly_retry(&marker_path).map_err(|source| Error::Fs {
            path: dir.join(marker_file),
            source,
        })?;
    }

    ignore_not_found(std::fs::remove_dir_all(std_dir)).map_err(fs_err)?;
    Ok(())
}

/// Remove `path` (file, symlink, or directory tree), leaving `skip_file` in place.
fn rm_rf_inner(path: &Path, skip_file: Option<&Path>) -> io::Result<()> {
    let Some(meta) = ignore_not_found(std::fs::symlink_metadata(path))? else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        return remove_symlink_entry(path, &meta);
    }
    if meta.is_dir() {
        return remove_dir_tree(path, skip_file);
    }
    if skip_file == Some(path) {
        return Ok(());
    }
    remove_file_with_readonly_retry(path)
}

/// Remove the directory `path` and its contents. When `skip_file` is a direct child of
/// `path`, both `skip_file` and `path` survive.
fn remove_dir_tree(path: &Path, skip_file: Option<&Path>) -> io::Result<()> {
    let make_readable = || make_dir_readable(path);
    let Some(entries) = retry_after_permission_fix(|| std::fs::read_dir(path), make_readable)?
    else {
        return Ok(());
    };
    for entry in entries {
        let child = entry?.path();
        if skip_file != Some(child.as_path()) {
            rm_rf_inner(&child, skip_file)?;
        }
    }

    if skip_file.and_then(Path::parent) == Some(path) {
        return Ok(());
    }
    retry_after_permission_fix(|| std::fs::remove_dir_all(path), make_readable)?;
    Ok(())
}

fn remove_file_with_readonly_retry(path: &Path) -> io::Result<()> {
    retry_after_permission_fix(|| std::fs::remove_file(path), || clear_readonly(path))?;
    Ok(())
}

/// Treat a missing path as already handled: `NotFound` becomes `Ok(None)`.
fn ignore_not_found<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Run `op`, treating `NotFound` as `Ok(None)`. On `PermissionDenied`, run `fix` and retry
/// `op` once, returning the retry's result as-is (a `NotFound` on the retry is an error).
fn retry_after_permission_fix<T>(
    op: impl Fn() -> io::Result<T>,
    fix: impl FnOnce(),
) -> io::Result<Option<T>> {
    match ignore_not_found(op()) {
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            fix();
            op().map(Some)
        }
        result => result,
    }
}

#[cfg(windows)]
fn remove_symlink_entry(path: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    use std::os::windows::fs::FileTypeExt;
    if meta.file_type().is_symlink_dir() {
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn remove_symlink_entry(path: &Path, _meta: &std::fs::Metadata) -> io::Result<()> {
    std::fs::remove_file(path)
}

#[expect(
    clippy::permissions_set_readonly_false,
    reason = "Clearing readonly is required to unlink read-only git packfiles and Windows files."
)]
fn clear_readonly(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        perms.set_readonly(false);
        let _ignore = std::fs::set_permissions(path, perms);
    }
}

#[cfg(unix)]
fn make_dir_readable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let mode = meta.permissions().mode() | 0o700;
        let _ignore = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
}

#[cfg(not(unix))]
fn make_dir_readable(path: &Path) {
    clear_readonly(path);
}

/// Write a `.gitignore` (`*`) into `dir` using `create_new(true)` (ignoring `AlreadyExists`).
pub fn ensure_gitignore(dir: &Utf8Path) {
    write_marker_if_missing(&dir.join(".gitignore"), GITIGNORE_CONTENT);
}

/// Write a standard `CACHEDIR.TAG` into `dir` using `create_new(true)` (ignoring `AlreadyExists`).
pub fn ensure_cachedir_tag(dir: &Utf8Path) {
    write_marker_if_missing(&dir.join("CACHEDIR.TAG"), CACHEDIR_TAG_CONTENT);
}

fn write_marker_if_missing(path: &Utf8Path, content: &str) {
    use std::io::Write;
    if let Ok(mut file) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path.as_std_path())
    {
        let _ignore = file.write_all(content.as_bytes());
    }
}

/// Read an XDG directory env var, rejecting relative paths per the XDG Base Directory Spec.
#[must_use]
pub fn parse_xdg_dir(var_name: &str) -> Option<Utf8PathBuf> {
    let raw = std::env::var(var_name).ok()?;
    if raw.is_empty() {
        return None;
    }
    let path = Utf8PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

/// Resolve a path written in a config or manifest file.
///
/// A leading `~/` expands from `$HOME` (when `HOME` is unset, the path is treated as relative),
/// absolute paths are kept, and anything else is joined onto `base_dir`.
#[must_use]
pub fn resolve_path(base_dir: &Utf8Path, raw: &str) -> Utf8PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return Utf8PathBuf::from(home).join(rest);
    }
    let path = Utf8Path::new(raw);
    if path.is_absolute() {
        path.to_owned()
    } else {
        base_dir.join(path)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use camino::Utf8Path;
    use camino::Utf8PathBuf;

    use super::resolve_path;
    use super::rm_pack_dir;
    use super::rm_rf;
    use super::rm_rf_inner;

    fn utf8_root(dir: &tempfile::TempDir) -> Utf8PathBuf {
        Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8 tempdir")
    }

    /// Build `root/{marker, top.txt, nested/{deep.txt, inner/leaf.txt}}`.
    fn populate(root: &Path) {
        std::fs::create_dir_all(root.join("nested/inner")).expect("create nested dirs");
        std::fs::write(root.join("marker"), b"marker").expect("write marker");
        std::fs::write(root.join("top.txt"), b"top").expect("write top");
        std::fs::write(root.join("nested/deep.txt"), b"deep").expect("write deep");
        std::fs::write(root.join("nested/inner/leaf.txt"), b"leaf").expect("write leaf");
    }

    /// Create and populate `<dir>/tree`, returning its path.
    fn populated_tree(dir: &tempfile::TempDir) -> Utf8PathBuf {
        let root = utf8_root(dir).join("tree");
        populate(root.as_std_path());
        root
    }

    #[test]
    fn rm_rf_treats_missing_path_as_removed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = utf8_root(&dir).join("missing");
        rm_rf(&missing).expect("missing path is a no-op");
        rm_pack_dir(&missing, "marker").expect("missing pack dir is a no-op");
        assert!(!missing.exists());
    }

    #[test]
    fn rm_rf_removes_a_single_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = utf8_root(&dir).join("file.txt");
        std::fs::write(&file, b"x").expect("write file");
        rm_rf(&file).expect("remove file");
        assert!(!file.exists());
    }

    #[test]
    fn rm_rf_inner_keeps_skip_file_and_its_parent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("pack");
        populate(&root);
        let marker = root.join("marker");

        rm_rf_inner(&root, Some(marker.as_path())).expect("remove all but marker");

        assert!(marker.is_file());
        let remaining: Vec<_> = std::fs::read_dir(&root)
            .expect("read root")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(remaining, vec![std::ffi::OsString::from("marker")]);
    }

    #[test]
    fn rm_rf_inner_keeps_skip_file_when_it_is_the_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("marker");
        std::fs::write(&file, b"marker").expect("write marker");
        rm_rf_inner(&file, Some(file.as_path())).expect("skip target file");
        assert!(file.is_file());
    }

    #[test]
    fn rm_pack_dir_removes_tree_and_marker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = populated_tree(&dir);
        rm_pack_dir(&root, "marker").expect("remove pack dir");
        assert!(!root.exists());
    }

    #[test]
    fn rm_pack_dir_removes_a_non_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = utf8_root(&dir).join("pack");
        std::fs::write(&file, b"not a dir").expect("write file");
        rm_pack_dir(&file, "marker").expect("remove file in place of pack dir");
        assert!(!file.exists());
    }

    #[test]
    fn rm_rf_clears_readonly_files_in_nested_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = populated_tree(&dir);
        let leaf = root.join("nested/inner/leaf.txt");
        let mut perms = std::fs::metadata(&leaf).expect("meta").permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&leaf, perms).expect("set readonly");

        rm_rf(&root).expect("remove tree with a read-only file");
        assert!(!root.exists());
    }

    #[cfg(unix)]
    #[test]
    fn rm_rf_makes_unreadable_dirs_readable_before_removing() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let root = populated_tree(&dir);
        let locked = root.join("nested/inner");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
            .expect("lock dir");

        rm_rf(&root).expect("remove tree with an unreadable dir");
        assert!(!root.exists());
    }

    #[test]
    fn resolve_path_joins_relative_onto_base() {
        let base = Utf8Path::new("/packs/rust");
        assert_eq!(
            resolve_path(base, "lib/rust.so"),
            Utf8PathBuf::from("/packs/rust/lib/rust.so")
        );
    }

    #[test]
    fn resolve_path_keeps_absolute() {
        let base = Utf8Path::new("/packs/rust");
        let absolute = if cfg!(windows) {
            r"C:\grammars\rust.dll"
        } else {
            "/grammars/rust.so"
        };
        assert_eq!(resolve_path(base, absolute), Utf8PathBuf::from(absolute));
    }

    #[test]
    fn resolve_path_expands_home() {
        let base = Utf8Path::new("/packs/rust");
        let resolved = resolve_path(base, "~/grammars/rust.so");
        match std::env::var("HOME") {
            Ok(home) => assert_eq!(resolved, Utf8PathBuf::from(home).join("grammars/rust.so")),
            Err(_) => assert_eq!(resolved, base.join("~/grammars/rust.so")),
        }
    }
}
