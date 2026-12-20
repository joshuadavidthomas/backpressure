use std::fs;

use tempfile::TempDir;

use super::*;

const CRATES_IO_ID: &str =
    "backpressure 0.2.0 (registry+https://github.com/rust-lang/crates.io-index)";
const SPARSE_ID: &str = "backpressure 0.2.0 (sparse+https://index.crates.io/)";
const GIT_ID: &str =
    "backpressure 0.2.0 (git+https://github.com/joshuadavidthomas/backpressure#95f68c3)";

/// A temporary directory, canonicalized so paths match a canonical executable (macOS `/var` is a
/// symlink to `/private/var`).
struct Sandbox {
    _dir: TempDir,
    path: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("create temp dir");
        let path = fs::canonicalize(dir.path()).expect("canonicalize temp dir");
        Self { _dir: dir, path }
    }

    /// Write `contents` to `relative`, creating its parent directories, and return its path.
    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.path.join(relative);
        fs::create_dir_all(path.parent().expect("file has a parent")).expect("create parent");
        fs::write(&path, contents).expect("write file");
        path
    }

    /// Write `<root>/.crates.toml`, recording one package ID and the binaries it installed.
    fn crates_toml(&self, root: &str, id: &str, binaries: &str) {
        self.write(
            &format!("{root}/.crates.toml"),
            &format!("[v1]\n\"{id}\" = {binaries}\n"),
        );
    }
}

fn cargo(root: CargoRoot, source: CargoSource) -> InstallOwner {
    InstallOwner::Managed(Manager::Cargo(CargoInstall::new(root, source)))
}

fn mise(tool: Option<&str>) -> InstallOwner {
    InstallOwner::Managed(Manager::Mise(MiseInstall::new(tool.map(str::to_owned))))
}

#[test]
fn crates_io_install_at_default_root_is_cargo_default() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, cargo(CargoRoot::Default, CargoSource::CratesIo));
}

#[test]
fn default_root_is_canonicalized_before_comparing() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo/bin/..")));

    assert_eq!(owner, cargo(CargoRoot::Default, CargoSource::CratesIo));
}

#[test]
fn sparse_index_install_is_crates_io() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml("cargo", SPARSE_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, cargo(CargoRoot::Default, CargoSource::CratesIo));
}

#[test]
fn crates_io_install_at_other_root_is_cargo_custom() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("tools/bin/bp", "");
    sandbox.crates_toml("tools", CRATES_IO_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(
        owner,
        cargo(
            CargoRoot::Custom(sandbox.path.join("tools")),
            CargoSource::CratesIo
        )
    );
}

#[test]
fn no_default_root_makes_every_root_custom() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, None);

    assert_eq!(
        owner,
        cargo(
            CargoRoot::Custom(sandbox.path.join("cargo")),
            CargoSource::CratesIo
        )
    );
}

#[test]
fn git_install_is_cargo_other() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml("cargo", GIT_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, cargo(CargoRoot::Default, CargoSource::Other));
}

#[test]
fn record_matches_the_executable_file_name() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp.exe", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, r#"["bp.exe"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, cargo(CargoRoot::Default, CargoSource::CratesIo));
}

#[test]
fn record_for_another_file_name_is_standalone() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp.exe", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, InstallOwner::Standalone);
}

#[test]
fn record_without_backpressure_is_standalone() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml(
        "cargo",
        "ripgrep 14.1.1 (registry+https://github.com/rust-lang/crates.io-index)",
        r#"["rg"]"#,
    );

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, InstallOwner::Standalone);
}

#[test]
fn record_of_another_package_owning_bp_is_standalone() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml(
        "cargo",
        "backpressure-other 1.0.0 (registry+https://github.com/rust-lang/crates.io-index)",
        r#"["bp"]"#,
    );

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, InstallOwner::Standalone);
}

#[test]
fn backpressure_record_without_bp_is_standalone() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, "[]");

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, InstallOwner::Standalone);
}

#[test]
fn unparseable_record_is_cargo_unknown() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.write("cargo/.crates.toml", "[v1\nnot toml");

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, cargo(CargoRoot::Default, CargoSource::Unknown));
}

#[test]
fn record_without_v1_table_is_cargo_unknown() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.write("cargo/.crates.toml", "[v2]\n");

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, cargo(CargoRoot::Default, CargoSource::Unknown));
}

#[test]
fn bin_without_record_is_standalone() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, InstallOwner::Standalone);
}

#[test]
fn executable_outside_a_bin_directory_is_standalone() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/tools/bp", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, r#"["bp"]"#);
    sandbox.crates_toml("cargo/tools", CRATES_IO_ID, r#"["bp"]"#);

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, InstallOwner::Standalone);
}

#[test]
fn mise_backend_marker_names_the_tool() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("mise/installs/bp/0.2.0/bin/bp", "");
    sandbox.write(
        "mise/installs/bp/.mise.backend.toml",
        "backend = \"github:joshuadavidthomas/backpressure\"\nshort = \"bp\"\n",
    );

    let owner = detect(&exe, None, None);

    assert_eq!(owner, mise(Some("bp")));
}

#[test]
fn mise_install_marker_names_the_tool() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("mise/installs/backpressure/bp", "");
    sandbox.write(
        "mise/installs/backpressure/.mise-install.toml",
        "requested_as = \"backpressure\"\n",
    );

    let owner = detect(&exe, None, None);

    assert_eq!(owner, mise(Some("backpressure")));
}

#[test]
fn unparseable_mise_marker_is_mise_without_tool() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("mise/installs/bp/0.2.0/bp", "");
    sandbox.write("mise/installs/bp/.mise.backend.toml", "short = [unclosed");

    let owner = detect(&exe, None, None);

    assert_eq!(owner, mise(None));
}

#[test]
fn mise_marker_without_tool_key_is_mise_without_tool() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("mise/installs/bp/0.2.0/bp", "");
    sandbox.write("mise/installs/bp/.mise-install.toml", "requested_as = 3\n");

    let owner = detect(&exe, None, None);

    assert_eq!(owner, mise(None));
}

#[test]
fn mise_cargo_backend_is_mise_not_cargo() {
    let sandbox = Sandbox::new();
    let install = "mise/installs/cargo-backpressure/0.2.0";
    let exe = sandbox.write(&format!("{install}/bin/bp"), "");
    sandbox.crates_toml(install, CRATES_IO_ID, r#"["bp"]"#);
    sandbox.write(
        "mise/installs/cargo-backpressure/.mise.backend.toml",
        "backend = \"cargo:backpressure\"\nshort = \"cargo:backpressure\"\n",
    );

    let owner = detect(&exe, None, Some(&sandbox.path.join("cargo")));

    assert_eq!(owner, mise(Some("cargo:backpressure")));
}

#[test]
fn packager_message_wins_over_cargo() {
    let sandbox = Sandbox::new();
    let exe = sandbox.write("cargo/bin/bp", "");
    sandbox.crates_toml("cargo", CRATES_IO_ID, r#"["bp"]"#);

    let owner = detect(
        &exe,
        Some("update it with `brew upgrade bp`"),
        Some(&sandbox.path.join("cargo")),
    );

    assert_eq!(
        owner,
        InstallOwner::Managed(Manager::Packager("update it with `brew upgrade bp`"))
    );
}

#[test]
fn standalone_has_no_manager() {
    assert_eq!(InstallOwner::Standalone.manager(), None);
    let packager = Manager::Packager("x");
    assert_eq!(
        InstallOwner::Managed(packager.clone()).manager(),
        Some(&packager)
    );
}

#[test]
fn cargo_instructions() {
    let instruction = |root, source| Manager::Cargo(CargoInstall::new(root, source)).instruction();

    assert_eq!(
        instruction(CargoRoot::Default, CargoSource::CratesIo),
        "update it with `cargo install backpressure`"
    );
    assert_eq!(
        instruction(
            CargoRoot::Custom(PathBuf::from("/opt/tools")),
            CargoSource::CratesIo
        ),
        "update it with `cargo install backpressure --root /opt/tools`"
    );
    assert_eq!(
        instruction(
            CargoRoot::Custom(PathBuf::from("/opt/my tools")),
            CargoSource::CratesIo
        ),
        "update it with `cargo install backpressure --root \"/opt/my tools\"`"
    );
    assert_eq!(
        instruction(CargoRoot::Default, CargoSource::Other),
        "update it by rerunning the `cargo install` command that installed it"
    );
    assert_eq!(
        instruction(CargoRoot::Default, CargoSource::Unknown),
        "update it with cargo the way you installed it (its install records could not be read)"
    );
}

#[test]
fn mise_instructions() {
    assert_eq!(
        Manager::Mise(MiseInstall::new(Some("bp".to_owned()))).instruction(),
        "update it with `mise upgrade --global bp`"
    );
    assert_eq!(
        Manager::Mise(MiseInstall::new(None)).instruction(),
        "update it with `mise upgrade --global` and the name mise knows it by"
    );
}

#[test]
fn packager_instruction_is_the_trimmed_message() {
    assert_eq!(
        Manager::Packager("  update it with `brew upgrade bp`\n").instruction(),
        "update it with `brew upgrade bp`"
    );
}

#[test]
fn managers_display_their_names() {
    assert_eq!(
        Manager::Cargo(CargoInstall::new(CargoRoot::Default, CargoSource::CratesIo)).to_string(),
        "cargo"
    );
    assert_eq!(Manager::Mise(MiseInstall::new(None)).to_string(), "mise");
    assert_eq!(Manager::Packager("x").to_string(), "its packager");
}
