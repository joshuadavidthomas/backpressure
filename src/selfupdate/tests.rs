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

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    path: String,
    headers: HashMap<String, String>,
}

fn read_request(stream: &std::net::TcpStream) -> Option<RecordedRequest> {
    let mut reader = BufReader::new(stream.try_clone().expect("test fixture"));
    let mut request_line = String::new();
    reader.read_line(&mut request_line).ok()?;
    let mut headers = HashMap::new();
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
        header.clear();
    }
    let path = request_line.split(' ').nth(1).unwrap_or("/").to_owned();
    Some(RecordedRequest { path, headers })
}

/// A local HTTP server standing in for the GitHub API and release downloads.
struct Fixture {
    base: String,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("test fixture");
        let base = format!("http://{}", listener.local_addr().expect("test fixture"));
        let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
        let requests: Arc<Mutex<Vec<RecordedRequest>>> = Arc::default();
        let served = Arc::clone(&routes);
        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Some(req) = read_request(&stream) else {
                    continue;
                };
                let path = req.path.clone();
                recorded.lock().expect("test fixture").push(req);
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
            requests,
            dir: tempfile::tempdir().expect("test fixture"),
        }
    }

    fn route(&self, path: &str, route: Route) {
        self.routes
            .lock()
            .expect("test fixture")
            .insert(path.to_owned(), route);
    }

    fn route_latest(&self, route: Route) {
        self.route(&format!("/repos/{REPOSITORY}/releases/latest"), route);
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("test fixture").clone()
    }

    /// The paths requested so far, in order.
    fn request_paths(&self) -> Vec<String> {
        self.requests().into_iter().map(|req| req.path).collect()
    }

    fn updater(&self, platform: Platform, current: CurrentBuild) -> Updater {
        self.updater_with_token(platform, current, None)
    }

    fn updater_with_token(
        &self,
        platform: Platform,
        current: CurrentBuild,
        token: Option<&str>,
    ) -> Updater {
        self.updater_on(Some(platform), current, token)
    }

    /// An updater on a platform without release archives.
    fn unsupported_updater(&self, current: CurrentBuild) -> Updater {
        self.updater_on(None, current, None)
    }

    fn updater_on(
        &self,
        platform: Option<Platform>,
        current: CurrentBuild,
        token: Option<&str>,
    ) -> Updater {
        Updater::new(
            self.base.clone(),
            UrlPolicy::Loopback,
            platform,
            current,
            Swap::Rename,
            token.and_then(GitHubToken::new),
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

    /// Publish `tag` with a well-formed `platform` archive of [`NEW_BINARY`], returning the archive.
    fn publish(&self, tag: &str, platform: Platform) -> Vec<u8> {
        let archive = archive_for(platform, NEW_BINARY);
        self.release(tag, platform, &archive, &digest_of(&archive));
        archive
    }

    /// Check for an update from a v0.1.0 Linux build, which the test expects to fail.
    fn failed_check(&self) -> SelfUpdateError {
        self.updater(LINUX, release("v0.1.0"))
            .check()
            .expect_err("should fail")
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

    /// Like [`Fixture::installed_binary`], for a `bp` that `manager` manages.
    fn managed_binary(&self, platform: Platform, manager: Manager) -> Executable {
        Executable {
            owner: InstallOwner::Managed(manager),
            ..self.installed_binary(platform)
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

const PACKAGER_MESSAGE: &str = "Update bp with `apt upgrade bp`.";

fn cargo() -> Manager {
    Manager::Cargo(CargoInstall::new(CargoRoot::Default, CargoSource::CratesIo))
}

fn mise() -> Manager {
    Manager::Mise(MiseInstall::new(Some("backpressure".to_owned())))
}

fn packager() -> Manager {
    Manager::Packager(PACKAGER_MESSAGE)
}

/// Every kind of manager, with each variant that changes its instruction.
fn every_manager() -> Vec<Manager> {
    vec![
        cargo(),
        Manager::Cargo(CargoInstall::new(
            CargoRoot::Custom(PathBuf::from("/opt/cargo")),
            CargoSource::Other,
        )),
        Manager::Cargo(CargoInstall::new(CargoRoot::Default, CargoSource::Unknown)),
        mise(),
        Manager::Mise(MiseInstall::new(None)),
        packager(),
    ]
}

fn metadata_path() -> String {
    format!("/repos/{REPOSITORY}/releases/latest")
}

fn release(tag: &str) -> CurrentBuild {
    CurrentBuild::Stable(StableVersion::parse_tag(tag).expect("test fixture"))
}

/// The bytes currently installed at `executable`.
fn contents(executable: &Executable) -> Vec<u8> {
    std::fs::read(executable.path()).expect("test fixture")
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
    fixture.publish("v0.2.0", LINUX);

    let check = fixture
        .updater(LINUX, release("v0.2.0"))
        .check()
        .expect("test fixture");
    assert_eq!(check.comparison().status(), UpdateStatus::UpToDate);
    assert_eq!(check.comparison().latest().to_string(), "0.2.0");

    // A release newer than the latest one, such as during the release run, is up to date too.
    let check = fixture
        .updater(LINUX, release("v0.3.0"))
        .check()
        .expect("test fixture");
    assert_eq!(check.comparison().status(), UpdateStatus::UpToDate);
}

#[test]
fn update_available_installs_into_a_copy_of_a_binary() {
    for platform in [LINUX, WINDOWS] {
        let fixture = Fixture::new();
        fixture.publish("v0.2.0", platform);
        let executable = fixture.installed_binary(platform);
        let mode_before = std::fs::metadata(executable.path())
            .expect("test fixture")
            .permissions();

        let updater = fixture.updater(platform, release("v0.1.9"));
        let check = updater.check().expect("test fixture");
        assert_eq!(check.comparison().status(), UpdateStatus::Available);

        let Applied::Installed(installed) =
            updater.apply(&check, &executable).expect("test fixture")
        else {
            panic!("the update reported an error after installing");
        };
        assert_eq!(installed.previous().to_string(), "0.1.9");
        assert_eq!(installed.version().to_string(), "0.2.0");
        assert_eq!(installed.executable(), executable.path());
        assert_eq!(contents(&executable), NEW_BINARY);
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
    assert_eq!(contents(&executable), NEW_BINARY);
}

#[test]
fn development_build_can_check_but_not_install() {
    let fixture = Fixture::new();
    fixture.publish("v0.2.0", LINUX);
    let executable = fixture.installed_binary(LINUX);
    let before = contents(&executable);

    let updater = fixture.updater(
        LINUX,
        CurrentBuild::Unstable("0.1.0 (packs from abc)".into()),
    );
    let check = updater.check().expect("test fixture");
    assert_eq!(check.comparison().status(), UpdateStatus::NotComparable);
    let err = updater.apply(&check, &executable).expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::UnstableBuild { .. }),
        "{err}"
    );
    assert_eq!(contents(&executable), before);
}

#[test]
fn digest_mismatch_changes_nothing() {
    let fixture = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    fixture.release("v0.2.0", LINUX, &archive, &digest_of(b"something else"));
    let executable = fixture.installed_binary(LINUX);
    let before = contents(&executable);

    let updater = fixture.updater(LINUX, release("v0.1.0"));
    let check = updater.check().expect("test fixture");
    let err = updater.apply(&check, &executable).expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::DigestMismatch { .. }),
        "{err}"
    );
    assert_eq!(contents(&executable), before);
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
        let err = fixture.failed_check();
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
    fixture.publish("v0.2.0", WINDOWS);

    let err = fixture.failed_check();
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
        let err = fixture.failed_check();
        assert!(
            matches!(err, SelfUpdateError::NotStable { .. }),
            "{tag}: {err}"
        );
    }
}

#[test]
fn no_release_yet() {
    let fixture = Fixture::new();
    let err = fixture.failed_check();
    assert!(matches!(err, SelfUpdateError::NoStableRelease), "{err}");
}

#[test]
fn standalone_plan_installs_only_a_newer_release() {
    let fixture = Fixture::new();
    fixture.publish("v0.2.0", LINUX);
    let executable = fixture.installed_binary(LINUX);

    let plan = fixture
        .updater(LINUX, release("v0.1.0"))
        .plan(&executable)
        .expect("test fixture");
    assert!(
        matches!(&plan, Plan::Install(check) if check.comparison().latest().to_string() == "0.2.0"),
        "{plan:?}"
    );
    for current in ["v0.2.0", "v0.3.0"] {
        let plan = fixture
            .updater(LINUX, release(current))
            .plan(&executable)
            .expect("test fixture");
        assert!(
            matches!(plan, Plan::UpToDate(version) if version.tag() == current),
            "{current}: {plan:?}"
        );
    }
}

#[test]
fn standalone_refusals_need_no_network() {
    let fixture = Fixture::new();
    fixture.publish("v0.2.0", LINUX);
    let executable = fixture.installed_binary(LINUX);
    let renamed = Executable {
        path: fixture.dir.path().join("backpressure"),
        owner: InstallOwner::Standalone,
    };

    let err = fixture
        .updater(
            LINUX,
            CurrentBuild::Unstable("0.1.0 (packs from abc)".into()),
        )
        .plan(&executable)
        .expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::UnstableBuild { .. }),
        "{err}"
    );
    let err = fixture
        .updater(LINUX, release("v0.1.0"))
        .plan(&renamed)
        .expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::ExecutableName { .. }),
        "{err}"
    );
    let err = fixture
        .unsupported_updater(release("v0.1.0"))
        .plan(&executable)
        .expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::UnsupportedPlatform { .. }),
        "{err}"
    );
    assert_eq!(fixture.request_paths(), Vec::<String>::new());
}

#[test]
fn packager_is_refused_before_anything_else_without_network() {
    let fixture = Fixture::new();
    fixture.publish("v0.2.0", LINUX);
    // A distro's source build is a development build, often on a platform without release
    // archives, and need not be named `bp`; the packager's refusal still comes first.
    let executable = Executable {
        path: fixture.dir.path().join("backpressure"),
        owner: InstallOwner::Managed(packager()),
    };
    let updater =
        fixture.unsupported_updater(CurrentBuild::Unstable("0.2.0 (packs from abc)".into()));

    let err = updater.plan(&executable).expect_err("should fail");
    assert!(
        matches!(
            &err,
            SelfUpdateError::Managed {
                manager: Manager::Packager(_),
                latest: None,
                ..
            }
        ),
        "{err}"
    );
    let message = err.to_string();
    assert!(message.contains(PACKAGER_MESSAGE), "{message}");
    assert!(message.contains("`bp lang update`"), "{message}");
    assert_eq!(fixture.request_paths(), Vec::<String>::new());
}

#[test]
fn managed_and_up_to_date_asks_only_for_release_metadata() {
    for manager in [cargo(), mise()] {
        let fixture = Fixture::new();
        fixture.publish("v0.2.0", LINUX);
        let executable = fixture.managed_binary(LINUX, manager.clone());
        let before = contents(&executable);

        // The latest release, or one newer, as during the release run.
        for current in ["v0.2.0", "v0.3.0"] {
            let plan = fixture
                .updater(LINUX, release(current))
                .plan(&executable)
                .expect("test fixture");
            assert!(
                matches!(plan, Plan::UpToDate(version) if version.tag() == current),
                "{manager}, {current}: {plan:?}"
            );
        }
        assert_eq!(
            fixture.request_paths(),
            vec![metadata_path(); 2],
            "{manager}"
        );
        assert_eq!(contents(&executable), before, "{manager}");
    }
}

#[test]
fn managed_with_a_newer_release_is_refused_with_its_instructions() {
    for manager in [cargo(), mise()] {
        // A stable build behind the latest release, and a development build such as
        // `cargo install --git`, which can't be compared.
        for current in [
            release("v0.1.0"),
            CurrentBuild::Unstable("0.1.0 (packs from abc)".into()),
        ] {
            let fixture = Fixture::new();
            fixture.publish("v0.2.0", LINUX);
            let executable = fixture.managed_binary(LINUX, manager.clone());
            let before = contents(&executable);

            let err = fixture
                .updater(LINUX, current.clone())
                .plan(&executable)
                .expect_err("should fail");
            assert!(
                matches!(
                    &err,
                    SelfUpdateError::Managed { manager: refused, latest: Some(latest), .. }
                        if *refused == manager && latest.to_string() == "0.2.0"
                ),
                "{manager}, {current}: {err}"
            );
            let message = err.to_string();
            assert!(message.contains("bp 0.2.0"), "{message}");
            assert!(message.contains(&manager.instruction()), "{message}");
            assert!(message.contains("`bp lang update`"), "{message}");
            assert_eq!(fixture.request_paths(), vec![metadata_path()], "{manager}");
            assert_eq!(contents(&executable), before, "{manager}");
            assert_eq!(fixture.leftovers(), Vec::<String>::new(), "{manager}");
        }
    }
}

#[test]
fn managed_compares_versions_without_a_release_archive_for_this_platform() {
    let fixture = Fixture::new();
    fixture.publish("v0.2.0", WINDOWS);
    let executable = fixture.managed_binary(LINUX, cargo());

    for updater in [
        fixture.updater(LINUX, release("v0.2.0")),
        fixture.unsupported_updater(release("v0.2.0")),
    ] {
        let plan = updater.plan(&executable).expect("test fixture");
        assert!(matches!(plan, Plan::UpToDate(_)), "{plan:?}");
        let comparison = updater
            .compare_for(executable.owner())
            .expect("test fixture");
        assert_eq!(comparison.status(), UpdateStatus::UpToDate);
    }

    // A standalone bp still needs the archive it would install.
    let err = fixture
        .updater(LINUX, release("v0.2.0"))
        .compare_for(&InstallOwner::Standalone)
        .expect_err("should fail");
    assert!(matches!(err, SelfUpdateError::MissingAsset { .. }), "{err}");
    let err = fixture
        .unsupported_updater(release("v0.2.0"))
        .compare_for(&InstallOwner::Standalone)
        .expect_err("should fail");
    assert!(
        matches!(err, SelfUpdateError::UnsupportedPlatform { .. }),
        "{err}"
    );
}

#[test]
fn managed_check_failure_still_gives_its_instructions() {
    let fixture = Fixture::new();
    fixture.route_latest(Route::status(500));
    let executable = fixture.managed_binary(LINUX, cargo());

    let err = fixture
        .updater(LINUX, release("v0.1.0"))
        .plan(&executable)
        .expect_err("should fail");
    assert!(
        matches!(
            &err,
            SelfUpdateError::ManagedCheckFailed { source, .. }
                if matches!(**source, SelfUpdateError::HttpStatus { status: 500, .. })
        ),
        "{err}"
    );
    let message = err.to_string();
    assert!(message.contains("HTTP 500"), "{message}");
    assert!(message.contains(&cargo().instruction()), "{message}");
    assert!(message.contains("`bp lang update`"), "{message}");
}

#[test]
fn apply_refuses_every_managed_executable_before_downloading() {
    for manager in every_manager() {
        let fixture = Fixture::new();
        fixture.publish("v0.2.0", LINUX);
        let executable = fixture.managed_binary(LINUX, manager.clone());
        let before = contents(&executable);

        let updater = fixture.updater(LINUX, release("v0.1.0"));
        let check = updater.check().expect("test fixture");
        let err = updater.apply(&check, &executable).expect_err("should fail");
        assert!(
            matches!(&err, SelfUpdateError::Managed { manager: refused, latest: Some(_), .. } if *refused == manager),
            "{manager}: {err}"
        );
        assert_eq!(fixture.request_paths(), vec![metadata_path()], "{manager}");
        assert_eq!(contents(&executable), before, "{manager}");
        assert_eq!(fixture.leftovers(), Vec::<String>::new(), "{manager}");
    }
}

#[test]
fn every_managed_message_says_to_update_packs() {
    let path = PathBuf::from("/opt/bin/bp");
    for manager in every_manager() {
        let errors = [
            SelfUpdateError::Managed {
                path: path.clone(),
                manager: manager.clone(),
                latest: None,
            },
            SelfUpdateError::Managed {
                path: path.clone(),
                manager: manager.clone(),
                latest: StableVersion::parse_tag("v0.2.0"),
            },
            SelfUpdateError::ManagedCheckFailed {
                path: path.clone(),
                manager: manager.clone(),
                source: Box::new(SelfUpdateError::NoStableRelease),
            },
        ];
        for err in errors {
            let message = err.to_string();
            assert!(message.contains("/opt/bin/bp"), "{message}");
            assert!(message.contains(&manager.instruction()), "{message}");
            assert!(message.contains("`bp lang update`"), "{message}");
        }
    }
}

#[cfg(unix)]
#[test]
fn unwritable_directory_is_refused_before_downloading() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::new();
    fixture.publish("v0.2.0", LINUX);
    let executable = fixture.installed_binary(LINUX);
    let before = contents(&executable);
    let updater = fixture.updater(LINUX, release("v0.1.0"));
    let check = updater.check().expect("test fixture");

    let dir = fixture.dir.path();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).expect("test fixture");
    // A process that can write anyway, such as one running as root, can't test this.
    let writable = tempfile::tempfile_in(dir).is_ok();
    let result = (!writable).then(|| updater.apply(&check, &executable));
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).expect("test fixture");
    let Some(result) = result else {
        return;
    };

    let err = result.expect_err("should fail");
    assert!(
        matches!(&err, SelfUpdateError::NotWritable { path, source } if Some(path.as_path()) == executable.path().parent() && source.kind() == io::ErrorKind::PermissionDenied),
        "{err}"
    );
    assert!(err.to_string().contains("`bp lang update`"), "{err}");
    assert_eq!(fixture.request_paths(), vec![metadata_path()]);
    assert_eq!(contents(&executable), before);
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
    fixture.publish("v0.2.0", LINUX);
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

#[test]
fn token_sent_to_metadata_only_not_download_or_redirect_host() {
    let api = Fixture::new();
    let storage = Fixture::new();
    let archive = archive_for(LINUX, NEW_BINARY);
    let storage_path = "/storage/bp_linux_amd64.tar.gz";
    let download_path = "/download/v0.2.0/bp_linux_amd64.tar.gz";
    storage.route(storage_path, Route::ok(archive.clone()));
    api.route(
        download_path,
        Route::redirect(&format!("{}{storage_path}", storage.base)),
    );
    api.release_json(
        "v0.2.0",
        &serde_json::json!([{
            "name": "bp_linux_amd64.tar.gz",
            "browser_download_url": format!("{}{download_path}", api.base),
            "size": archive.len(),
            "digest": digest_of(&archive),
        }]),
        false,
    );

    let token = "ghp_secret_test_token";
    let executable = api.installed_binary(LINUX);
    let updater = api.updater_with_token(LINUX, release("v0.1.0"), Some(token));
    assert!(
        !format!("{updater:?}").contains(token),
        "token leaked into Debug output"
    );

    let check = updater.check().expect("test fixture");
    assert!(matches!(
        updater.apply(&check, &executable).expect("test fixture"),
        Applied::Installed(_)
    ));
    assert_eq!(contents(&executable), NEW_BINARY);

    let api_requests = api.requests();
    let metadata_path = format!("/repos/{REPOSITORY}/releases/latest");
    let metadata_req = api_requests
        .iter()
        .find(|req| req.path == metadata_path)
        .expect("metadata request recorded");
    assert_eq!(
        metadata_req
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer ghp_secret_test_token")
    );

    let download_req = api_requests
        .iter()
        .find(|req| req.path == download_path)
        .expect("download request recorded");
    assert_eq!(download_req.headers.get("authorization"), None);

    let storage_requests = storage.requests();
    assert_eq!(storage_requests.len(), 1);
    assert_eq!(storage_requests[0].path, storage_path);
    assert_eq!(storage_requests[0].headers.get("authorization"), None);
}

#[test]
fn no_authorization_header_without_token() {
    let fixture = Fixture::new();
    fixture.publish("v0.2.0", LINUX);
    let executable = fixture.installed_binary(LINUX);

    let updater = fixture.updater(LINUX, release("v0.1.0"));
    let check = updater.check().expect("test fixture");
    assert!(matches!(
        updater.apply(&check, &executable).expect("test fixture"),
        Applied::Installed(_)
    ));

    let requests = fixture.requests();
    assert_eq!(requests.len(), 2);
    for req in &requests {
        assert_eq!(
            req.headers.get("authorization"),
            None,
            "unexpected auth header on {}",
            req.path
        );
    }
}

#[test]
fn github_token_lookup_and_redaction() {
    let from = |pairs: &[(&str, &str)]| {
        GitHubToken::from_lookup(|name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    };

    assert_eq!(
        from(&[("GITHUB_TOKEN", "primary"), ("GH_TOKEN", "fallback")])
            .as_ref()
            .map(GitHubToken::bearer_header),
        Some("Bearer primary".to_owned())
    );
    assert_eq!(
        from(&[("GITHUB_TOKEN", "   "), ("GH_TOKEN", " fallback ")])
            .as_ref()
            .map(GitHubToken::bearer_header),
        Some("Bearer fallback".to_owned())
    );
    assert_eq!(
        from(&[("GH_TOKEN", "only_gh")])
            .as_ref()
            .map(GitHubToken::bearer_header),
        Some("Bearer only_gh".to_owned())
    );
    assert_eq!(from(&[]), None);
    assert_eq!(from(&[("GITHUB_TOKEN", ""), ("GH_TOKEN", "\n")]), None);
    assert_eq!(from(&[("GITHUB_TOKEN", "bad\r\ntoken")]), None);

    let token = GitHubToken::new("super_secret").expect("valid token");
    let debug = format!("{token:?}");
    assert!(!debug.contains("super_secret"), "{debug}");
    assert!(debug.contains("redacted"), "{debug}");
}

#[test]
fn github_policy_allows_token_only_on_api_github_com() {
    let policy = UrlPolicy::GitHub;
    assert!(policy.allows_github_token(
        "https://api.github.com/repos/joshuadavidthomas/backpressure/releases/latest",
        GITHUB_API
    ));
    for disallowed in [
        "https://github.com/joshuadavidthomas/backpressure/releases/download/v0.1.0/bp_linux_amd64.tar.gz",
        "https://release-assets.githubusercontent.com/github-production-release-asset/1",
        "https://objects.githubusercontent.com/a",
        "http://api.github.com/repos/joshuadavidthomas/backpressure/releases/latest",
        "https://api.github.com.example.com/a",
        "https://user@api.github.com/a",
    ] {
        assert!(
            !policy.allows_github_token(disallowed, GITHUB_API),
            "{disallowed}"
        );
    }
}

#[test]
fn rate_limit_responses_report_rate_limited_and_reset_time() {
    let fixture = Fixture::new();
    let cases: [(&str, Route, u16, Option<RateLimitReset>, &str); 5] = [
        (
            "403 primary with reset",
            Route::status(403)
                .with_header("x-ratelimit-remaining", "0")
                .with_header("x-ratelimit-reset", "1700000000"),
            403,
            Some(RateLimitReset::AtUnix(1_700_000_000)),
            "2023-11-14 22:13:20 UTC",
        ),
        (
            "403 primary without reset",
            Route::status(403).with_header("x-ratelimit-remaining", "0"),
            403,
            None,
            "rate limit",
        ),
        (
            "403 secondary with retry-after",
            Route::status(403).with_header("retry-after", "60"),
            403,
            Some(RateLimitReset::After(Duration::from_secs(60))),
            "in 1m",
        ),
        (
            "429 with numeric retry-after",
            Route::status(429).with_header("retry-after", "90"),
            429,
            Some(RateLimitReset::After(Duration::from_secs(90))),
            "1m 30s",
        ),
        (
            "429 with HTTP-date retry-after",
            Route::status(429).with_header("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT"),
            429,
            Some(RateLimitReset::HttpDate(
                "Wed, 21 Oct 2015 07:28:00 GMT".to_owned(),
            )),
            "Wed, 21 Oct 2015 07:28:00 GMT",
        ),
    ];

    for (label, route, expected_status, expected_reset, expected_substring) in cases {
        fixture.route_latest(route);
        let err = fixture.failed_check();
        assert!(
            matches!(
                &err,
                SelfUpdateError::RateLimited { status, reset }
                    if *status == expected_status && *reset == expected_reset
            ),
            "{label}: {err}"
        );
        let message = err.to_string();
        assert!(message.contains("rate limit"), "{label}: {message}");
        assert!(message.contains(expected_substring), "{label}: {message}");
        assert!(message.contains("GITHUB_TOKEN"), "{label}: {message}");
        assert!(message.contains("GH_TOKEN"), "{label}: {message}");
    }
}

#[test]
fn forbidden_403_without_rate_limit_headers_stays_http_status() {
    let fixture = Fixture::new();
    for route in [
        Route::status(403),
        Route::status(403).with_header("x-ratelimit-remaining", "59"),
    ] {
        fixture.route_latest(route);
        let err = fixture.failed_check();
        assert!(
            matches!(err, SelfUpdateError::HttpStatus { status: 403, .. }),
            "{err}"
        );
    }
}

#[test]
fn rate_limit_reset_formatting() {
    assert_eq!(
        RateLimitReset::AtUnix(0).to_string(),
        "at 1970-01-01 00:00:00 UTC"
    );
    assert_eq!(
        RateLimitReset::AtUnix(951_782_400).to_string(),
        "at 2000-02-29 00:00:00 UTC"
    );
    assert_eq!(
        RateLimitReset::AtUnix(1_709_164_800).to_string(),
        "at 2024-02-29 00:00:00 UTC"
    );
    assert_eq!(
        RateLimitReset::After(Duration::from_secs(0)).to_string(),
        "in 0s"
    );
    assert_eq!(
        RateLimitReset::After(Duration::from_secs(45)).to_string(),
        "in 45s"
    );
    assert_eq!(
        RateLimitReset::After(Duration::from_secs(60)).to_string(),
        "in 1m"
    );
    assert_eq!(
        RateLimitReset::After(Duration::from_mins(61)).to_string(),
        "in 1h 1m"
    );
}
