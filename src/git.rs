use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;

use camino::Utf8Path;
use camino::Utf8PathBuf;

use crate::error::Error;

/// Canonicalize `path` when possible, preserving valid UTF-8 or falling back to the original path.
pub(crate) fn canonical_utf8(path: &Utf8Path) -> Utf8PathBuf {
    std::fs::canonicalize(path.as_std_path())
        .ok()
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
        .unwrap_or_else(|| path.to_owned())
}

/// Resolve the repository root and repo-relative git pathspecs for `paths`.
pub(crate) fn resolve_repo_context(
    paths: &[Utf8PathBuf],
) -> Result<(Utf8PathBuf, Vec<String>), Error> {
    let probe = paths
        .first()
        .map_or_else(|| Utf8Path::new("."), Utf8PathBuf::as_path);
    let repo_root = resolve_repo_root(probe)?;
    let pathspecs = build_pathspecs(&repo_root, paths)?;
    Ok((repo_root, pathspecs))
}

/// Resolve the git repository root containing `probe`.
pub(crate) fn resolve_repo_root(probe: &Utf8Path) -> Result<Utf8PathBuf, Error> {
    let dir = if probe.is_file() {
        probe.parent().unwrap_or_else(|| Utf8Path::new("."))
    } else {
        probe
    };
    let output = run_git(dir, &["rev-parse", "--show-toplevel"])?;
    Ok(Utf8PathBuf::from(output.trim()))
}

/// Convert user-supplied paths into repo-relative git pathspecs.
///
/// Returns an empty list when `paths` is empty or any path resolves to `repo_root` itself.
pub(crate) fn build_pathspecs(
    repo_root: &Utf8Path,
    paths: &[Utf8PathBuf],
) -> Result<Vec<String>, Error> {
    let cwd = std::env::current_dir().map_err(Error::GitIo)?;
    let cwd_utf8 = Utf8PathBuf::from_path_buf(cwd).unwrap_or_else(|_| Utf8PathBuf::from("."));
    let canonical_root = canonical_utf8(repo_root);

    let mut specs = Vec::new();
    for path in paths {
        let abs = if path.is_absolute() {
            path.clone()
        } else {
            cwd_utf8.join(path)
        };
        let canonical = canonical_utf8(&abs);
        let rel = canonical
            .strip_prefix(&canonical_root)
            .ok()
            .or_else(|| canonical.strip_prefix(repo_root).ok());

        if let Some(rel) = rel {
            if rel.as_str().is_empty() {
                return Ok(Vec::new());
            }
            specs.push(rel.to_string());
        }
    }
    Ok(specs)
}

/// Run `git -C <dir> <args...>` and return raw stdout bytes.
pub(crate) fn run_git_bytes(dir: &Utf8Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir.as_std_path())
        .args(args)
        .output()
        .map_err(Error::GitIo)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(Error::GitCommand {
            command: format!("git {}", args.join(" ")),
            detail: stderr,
        });
    }

    Ok(output.stdout)
}

/// Run `git -C <dir> <args...>` and return lossy UTF-8 stdout.
pub(crate) fn run_git(dir: &Utf8Path, args: &[&str]) -> Result<String, Error> {
    let stdout = run_git_bytes(dir, args)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Load a batch of blob objects at `rev` using a single `git cat-file --batch` invocation.
///
/// Missing entries or non-blob objects (such as git submodules) return `None` in the corresponding
/// slot so callers can skip them cleanly.
pub(crate) fn load_blobs_at_ref(
    repo_root: &Utf8Path,
    rev: &str,
    rel_paths: &[&Utf8Path],
) -> Result<Vec<Option<Vec<u8>>>, Error> {
    if rel_paths.is_empty() {
        return Ok(Vec::new());
    }

    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo_root.as_std_path())
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::GitIo)?;

    let Some(mut stdin) = child.stdin.take() else {
        return Err(Error::GitCommand {
            command: String::from("git cat-file --batch"),
            detail: String::from("failed to open stdin pipe"),
        });
    };
    let Some(stdout) = child.stdout.take() else {
        return Err(Error::GitCommand {
            command: String::from("git cat-file --batch"),
            detail: String::from("failed to open stdout pipe"),
        });
    };
    let stderr_pipe = child.stderr.take();

    let (write_res, read_res) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || -> std::io::Result<()> {
            for rel_path in rel_paths {
                writeln!(stdin, "{rev}:{rel_path}")?;
            }
            stdin.flush()
        });

        let read_result = read_cat_file_batch_responses(stdout, rel_paths.len());
        let write_result = match writer.join() {
            Ok(res) => res,
            Err(_) => Err(std::io::Error::other("git cat-file writer thread panicked")),
        };
        (write_result, read_result)
    });

    let mut stderr_bytes = Vec::new();
    if let Some(mut stderr) = stderr_pipe
        && stderr.read_to_end(&mut stderr_bytes).is_err()
    {
        stderr_bytes.clear();
    }
    let status = child.wait().map_err(Error::GitIo)?;
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
        return Err(Error::GitCommand {
            command: String::from("git cat-file --batch"),
            detail,
        });
    }

    write_res.map_err(Error::GitIo)?;
    read_res
}

fn read_cat_file_batch_responses<R: Read>(
    stdout: R,
    expected_count: usize,
) -> Result<Vec<Option<Vec<u8>>>, Error> {
    let mut reader = BufReader::new(stdout);
    let mut results = Vec::with_capacity(expected_count);
    let mut header = String::new();

    for _ in 0..expected_count {
        header.clear();
        let read = reader.read_line(&mut header).map_err(Error::GitIo)?;
        if read == 0 {
            return Err(Error::GitCommand {
                command: String::from("git cat-file --batch"),
                detail: String::from("unexpected EOF from git cat-file --batch"),
            });
        }
        let line = header.trim_end_matches(['\r', '\n']);
        if line.ends_with(" missing") || line.ends_with(" ambiguous") {
            results.push(None);
            continue;
        }

        let mut parts = line.split_whitespace();
        let (Some(_oid), Some(kind), Some(size_str)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::GitCommand {
                command: String::from("git cat-file --batch"),
                detail: format!("unexpected batch header: {line}"),
            });
        };
        let size: usize = size_str
            .parse()
            .map_err(|source| Error::GitBatchObjectSize {
                size: size_str.to_owned(),
                source,
            })?;

        let mut content = vec![0u8; size];
        reader.read_exact(&mut content).map_err(Error::GitIo)?;
        let mut newline = [0u8; 1];
        reader.read_exact(&mut newline).map_err(Error::GitIo)?;

        if kind == "blob" {
            results.push(Some(content));
        } else {
            results.push(None);
        }
    }

    Ok(results)
}
