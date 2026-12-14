use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::BufRead;
use std::io::BufReader;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::Mutex;

use super::*;

const HEX: &[u8; 16] = b"0123456789abcdef";
const NEW_BINARY: &[u8] = b"#!/bin/sh\necho 'bp 0.2.0'\n";

/// A canned HTTP response.
#[derive(Clone)]
struct Route {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Route {
    fn ok(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body,
        }
    }

    fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn redirect(location: &str) -> Self {
        Self {
            status: 302,
            headers: vec![("Location".to_owned(), location.to_owned())],
            body: Vec::new(),
        }
    }
}

/// A local HTTP server standing in for the GitHub API and release downloads.
struct Fixture {
    base: String,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test fixture");
        let base = format!("http://{}", listener.local_addr().expect("test fixture"));
        let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
        let served = Arc::clone(&routes);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().expect("test fixture"));
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                    header.clear();
                }
                let path = request_line.split(' ').nth(1).unwrap_or("/").to_owned();
                let route = served
                    .lock()
                    .expect("test fixture")
                    .get(&path)
                    .cloned()
                    .unwrap_or_else(|| Route::status(404));
                let mut head = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    route.status,
                    route.body.len()
                );
                for (name, value) in &route.headers {
                    write!(head, "{name}: {value}\r\n").expect("write to a String");
                }
                head.push_str("\r\n");
                // The client may hang up early, as after a failed check; nothing to do then.
                let mut response = head.into_bytes();
                response.extend_from_slice(&route.body);
                stream.write_all(&response).unwrap_or_default();
            }
        });
        Self {
            base,
            routes,
            dir: tempfile::tempdir().expect("test fixture"),
        }
    }

    fn route(&self, path: &str, route: Route) {
        self.routes
            .lock()
            .expect("test fixture")
            .insert(path.to_owned(), route);
    }

    fn updater(&self, platform: Platform, current: CurrentBuild) -> Updater {
        Updater::new(
            self.base.clone(),
            UrlPolicy::Loopback,
            platform,
            current,
            Swap::Rename,
        )
    }

    /// Publish `tag` as the latest release, with `archive` as `platform`'s asset under `digest`.
    fn release(&self, tag: &str, platform: Platform, archive: &[u8], digest: &str) {
        let asset = platform.asset_name();
        let download = format!("/download/{tag}/{asset}");
        self.route(&download, Route::ok(archive.to_vec()));
        self.release_json(
            tag,
            &serde_json::json!([{
                "name": asset,
                "browser_download_url": format!("{}{download}", self.base),
                "size": archive.len(),
                "digest": digest,
            }]),
            false,
        );
    }

    fn release_json(&self, tag: &str, assets: &serde_json::Value, prerelease: bool) {
        let release = serde_json::json!({
            "tag_name": tag,
            "html_url": format!("{}/releases/tag/{tag}", self.base),
            "draft": false,
            "prerelease": prerelease,
            "assets": assets,
        });
        self.route(
            &format!("/repos/{REPOSITORY}/releases/latest"),
            Route::ok(serde_json::to_vec(&release).expect("test fixture")),
        );
    }

    /// A temporary copy of a real binary (this test executable), named as `platform` installs it.
    fn installed_binary(&self, platform: Platform) -> Executable {
        let path = self.dir.path().join(platform.executable_name());
        std::fs::copy(std::env::current_exe().expect("test fixture"), &path).expect("test fixture");
        Executable {
            path: std::fs::canonicalize(path).expect("test fixture"),
            owner: InstallOwner::Standalone,
        }
    }

    fn leftovers(&self) -> Vec<String> {
        std::fs::read_dir(self.dir.path())
            .expect("test fixture")
            .map(|entry| {
                entry
                    .expect("test fixture")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.starts_with(".bp-"))
            .collect()
    }
}

const LINUX: Platform = Platform {
    os: Os::Linux,
    arch: Arch::Amd64,
};
const WINDOWS: Platform = Platform {
    os: Os::Windows,
    arch: Arch::Arm64,
};

fn release(tag: &str) -> CurrentBuild {
    CurrentBuild::Stable(StableVersion::parse_tag(tag).expect("test fixture"))
}

fn digest_of(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    let hex: String = digest
        .iter()
        .flat_map(|b| [HEX[usize::from(b >> 4)], HEX[usize::from(b & 0xf)]])
        .map(char::from)
        .collect();
    format!("sha256:{hex}")
}

fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (name, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder
            .append_data(&mut header, name, *contents)
            .expect("test fixture");
    }
    builder
        .into_inner()
        .expect("test fixture")
        .finish()
        .expect("test fixture")
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, contents) in entries {
        writer.start_file(*name, options).expect("test fixture");
        writer.write_all(contents).expect("test fixture");
    }
    writer.finish().expect("test fixture").into_inner()
}

fn archive_for(platform: Platform, binary: &[u8]) -> Vec<u8> {
    let readme: &[u8] = b"# bp\n";
    match platform.archive() {
        ArchiveKind::TarGz => tar_gz(&[("bp", binary), ("README.md", readme)]),
        ArchiveKind::Zip => zip(&[("bp.exe", binary), ("README.md", readme)]),
    }
}

#[test]
fn up_to_date() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    fixture.release("v0.2.0", LINUX, &archive, &digest_of(&archive));

    let check = fixture
        .updater(LINUX, release("v0.2.0"))
        .check()
        .expect("test fixture");
    assert_eq!(check.status(), UpdateStatus::UpToDate);
    assert_eq!(check.latest().to_string(), "0.2.0");

    // A release newer than the latest one, such as during the release run, is up to date too.
    let check = fixture
        .updater(LINUX, release("v0.3.0"))
        .check()
        .expect("test fixture");
    assert_eq!(check.status(), UpdateStatus::UpToDate);
}

#[test]
fn update_available_installs_into_a_copy_of_a_binary() {
    for platform in [LINUX, WINDOWS] {
        let fixture = Fixture::new();
        let archive = archive_for(platform, NEW_BINARY);
        fixture.release("v0.2.0", platform, &archive, &digest_of(&archive));
        let executable = fixture.installed_binary(platform);
        let mode_before = std::fs::metadata(executable.path())
            .expect("test fixture")
            .permissions();

        let updater = fixture.updater(platform, release("v0.1.9"));
        let check = updater.check().expect("test fixture");
        assert_eq!(check.status(), UpdateStatus::Available);

        let Applied::Installed(installed) =
            updater.apply(&check, &executable).expect("test fixture")
        else {
            panic!("the update reported an error after installing");
        };
        assert_eq!(installed.previous().to_string(), "0.1.9");
        assert_eq!(installed.version().to_string(), "0.2.0");
        assert_eq!(installed.executable(), executable.path());
        assert_eq!(
            std::fs::read(executable.path()).expect("test fixture"),
            NEW_BINARY
        );
        assert_eq!(
            std::fs::metadata(executable.path())
                .expect("test fixture")
                .permissions(),
            mode_before
        );
        assert_eq!(fixture.leftovers(), Vec::<String>::new());
    }
}

#[test]
fn download_follows_redirects() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    fixture.route("/storage/bp_linux_amd64.tar.gz", Route::ok(archive.clone()));
    fixture.route(
        "/download/v0.2.0/bp_linux_amd64.tar.gz",
        Route::redirect(&format!("{}/storage/bp_linux_amd64.tar.gz", fixture.base)),
    );
    fixture.release_json(
        "v0.2.0",
        &serde_json::json!([{
            "name": "bp_linux_amd64.tar.gz",
            "browser_download_url": format!("{}/download/v0.2.0/bp_linux_amd64.tar.gz", fixture.base),
            "size": archive.len(),
            "digest": digest_of(&archive),
        }]),
        false,
    );
    let executable = fixture.installed_binary(LINUX);
    let updater = fixture.updater(LINUX, release("v0.1.0"));
    let check = updater.check().expect("test fixture");
    assert!(matches!(
        updater.apply(&check, &executable).expect("test fixture"),
        Applied::Installed(_)
    ));
    assert_eq!(
        std::fs::read(executable.path()).expect("test fixture"),
        NEW_BINARY
    );
}

#[test]
fn development_build_can_check_but_not_install() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    fixture.release("v0.2.0", LINUX, &archive, &digest_of(&archive));
    let executable = fixture.installed_binary(LINUX);
    let before = std::fs::read(executable.path()).expect("test fixture");

    let updater = fixture.updater(
        LINUX,
        CurrentBuild::Unstable("0.1.0 (packs from abc)".into()),
    );
    let check = updater.check().expect("test fixture");
    assert_eq!(check.status(), UpdateStatus::NotComparable);
    let err = updater.apply(&check, &executable).expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::UnstableBuild { .. }),
        "{err}"
    );
    assert_eq!(
        std::fs::read(executable.path()).expect("test fixture"),
        before
    );
}

#[test]
fn digest_mismatch_changes_nothing() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    fixture.release("v0.2.0", LINUX, &archive, &digest_of(b"something else"));
    let executable = fixture.installed_binary(LINUX);
    let before = std::fs::read(executable.path()).expect("test fixture");

    let updater = fixture.updater(LINUX, release("v0.1.0"));
    let check = updater.check().expect("test fixture");
    let err = updater.apply(&check, &executable).expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::DigestMismatch { .. }),
        "{err}"
    );
    assert_eq!(
        std::fs::read(executable.path()).expect("test fixture"),
        before
    );
    assert_eq!(fixture.leftovers(), Vec::<String>::new());
}

#[test]
fn digest_must_be_lowercase_sha256() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    let digest = digest_of(&archive);
    for bad in [
        digest.to_uppercase(),
        digest.replace("sha256:", "sha512:"),
        digest[..digest.len() - 1].to_owned(),
        String::new(),
    ] {
        fixture.release("v0.2.0", LINUX, &archive, &bad);
        let err = fixture
            .updater(LINUX, release("v0.1.0"))
            .check()
            .expect_err("should fail");
        assert!(
            matches!(
                err,
                SelfUpdateError::InvalidAsset {
                    field: "digest",
                    ..
                }
            ),
            "{err}"
        );
    }
}

#[test]
fn missing_asset() {
    let fixture = Fixture::new();
    let archive = archive_for(WINDOWS, NEW_BINARY);
    fixture.release("v0.2.0", WINDOWS, &archive, &digest_of(&archive));

    let err = fixture
        .updater(LINUX, release("v0.1.0"))
        .check()
        .expect_err("should fail");
    assert!(
        matches!(&err, SelfUpdateError::MissingAsset { asset, duplicate: AssetCount::None, .. } if asset == "bp_linux_amd64.tar.gz"),
        "{err}"
    );
}

#[test]
fn prerelease_is_never_offered() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    let assets = serde_json::json!([{
        "name": "bp_linux_amd64.tar.gz",
        "browser_download_url": format!("{}/download/bp_linux_amd64.tar.gz", fixture.base),
        "size": archive.len(),
        "digest": digest_of(&archive),
    }]);
    for (tag, prerelease) in [
        ("v0.2.0", true),
        ("v0.2.0-rc1", false),
        ("0.2.0", false),
        ("v0.2", false),
        ("v0.02.0", false),
    ] {
        fixture.release_json(tag, &assets, prerelease);
        let err = fixture
            .updater(LINUX, release("v0.1.0"))
            .check()
            .expect_err("should fail");
        assert!(
            matches!(err, SelfUpdateError::NotStable { .. }),
            "{tag}: {err}"
        );
    }
}

#[test]
fn no_release_yet() {
    let fixture = Fixture::new();
    let err = fixture
        .updater(LINUX, release("v0.1.0"))
        .check()
        .expect_err("should fail");
    assert!(matches!(err, SelfUpdateError::NoStableRelease), "{err}");
}

#[test]
fn cargo_install_is_refused() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    fixture.release("v0.2.0", LINUX, &archive, &digest_of(&archive));

    let cargo_home = tempfile::tempdir().expect("test fixture");
    let bin = cargo_home.path().join("bin");
    std::fs::create_dir(&bin).expect("test fixture");
    std::fs::write(bin.join("bp"), b"old").expect("test fixture");
    let path = std::fs::canonicalize(bin.join("bp")).expect("test fixture");
    let owner = install_owner(&path, Some(cargo_home.path()));
    assert_eq!(owner, InstallOwner::Cargo);
    assert_eq!(
        install_owner(&path, Some(fixture.dir.path())),
        InstallOwner::Standalone
    );
    assert_eq!(install_owner(&path, None), InstallOwner::Standalone);

    let updater = fixture.updater(LINUX, release("v0.1.0"));
    let check = updater.check().expect("test fixture");
    let err = updater
        .apply(
            &check,
            &Executable {
                path: path.clone(),
                owner,
            },
        )
        .expect_err("should fail");
    assert!(matches!(err, SelfUpdateError::CargoInstall { .. }), "{err}");
    assert_eq!(std::fs::read(&path).expect("test fixture"), b"old");
}

#[test]
fn archive_must_hold_the_binary_at_its_root() {
    let cases: [(&str, Vec<u8>, Platform); 4] = [
        ("nested", tar_gz(&[("dist/bp", NEW_BINARY)]), LINUX),
        (
            "duplicate",
            tar_gz(&[("bp", NEW_BINARY), ("bp", NEW_BINARY)]),
            LINUX,
        ),
        ("empty", tar_gz(&[("bp", b"")]), LINUX),
        ("nested zip", zip(&[("dist/bp.exe", NEW_BINARY)]), WINDOWS),
    ];
    for (case, archive, platform) in cases {
        let fixture = Fixture::new();
        fixture.release("v0.2.0", platform, &archive, &digest_of(&archive));
        let executable = fixture.installed_binary(platform);
        let updater = fixture.updater(platform, release("v0.1.0"));
        let check = updater.check().expect("test fixture");
        let err = updater.apply(&check, &executable).expect_err("should fail");
        assert!(
            matches!(err, SelfUpdateError::InvalidArchive { .. }),
            "{case}: {err}"
        );
        assert_eq!(fixture.leftovers(), Vec::<String>::new(), "{case}");
    }
}

#[test]
fn executable_must_be_named_bp() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    fixture.release("v0.2.0", LINUX, &archive, &digest_of(&archive));
    let renamed = fixture.dir.path().join("backpressure");
    std::fs::write(&renamed, b"old").expect("test fixture");

    let updater = fixture.updater(LINUX, release("v0.1.0"));
    let check = updater.check().expect("test fixture");
    let executable = Executable {
        path: renamed,
        owner: InstallOwner::Standalone,
    };
    let err = updater.apply(&check, &executable).expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::ExecutableName { .. }),
        "{err}"
    );
}

#[test]
fn github_policy_allows_only_https_github_hosts() {
    let policy = UrlPolicy::GitHub;
    for allowed in [
        "https://api.github.com/repos/joshuadavidthomas/backpressure/releases/latest",
        "https://github.com/joshuadavidthomas/backpressure/releases/download/v0.1.0/bp_linux_amd64.tar.gz",
        "https://release-assets.githubusercontent.com/github-production-release-asset/1?sig=x",
        "https://objects.githubusercontent.com:443/a",
    ] {
        assert!(policy.check(allowed).is_ok(), "{allowed}");
    }
    for refused in [
        "http://github.com/a",
        "https://example.com/a",
        "https://github.com.example.com/a",
        "https://evilgithubusercontent.com/a",
        "https://user@github.com/a",
        "https://github.com/a#frag",
        "/relative",
    ] {
        assert!(policy.check(refused).is_err(), "{refused}");
    }
}

#[test]
fn stable_versions_order_numerically() {
    let v = |tag| StableVersion::parse_tag(tag).expect("test fixture");
    assert!(v("v0.10.0") > v("v0.9.9"));
    assert!(v("v1.0.0") > v("v0.99.99"));
    assert_eq!(v("v1.2.3").tag(), "v1.2.3");
    for bad in [
        "",
        "v",
        "1.2.3",
        "v1.2",
        "v1.2.3.4",
        "v01.2.3",
        "v1.2.3-rc1",
        "v1.2.x",
    ] {
        assert_eq!(StableVersion::parse_tag(bad), None, "{bad}");
    }
}
