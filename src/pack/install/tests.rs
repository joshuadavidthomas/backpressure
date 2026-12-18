use super::*;

#[test]
fn targets_arch_matches_the_triples_compilers_print() {
    assert!(targets_arch("x86_64-pc-linux-gnu", "x86_64"));
    assert!(targets_arch("x86_64-w64-mingw32", "x86_64"));
    assert!(targets_arch("aarch64-pc-windows-msvc", "aarch64"));
    assert!(targets_arch("aarch64-linux-gnu", "aarch64"));
    assert!(targets_arch("arm64-apple-darwin24.0.0", "aarch64"));
}

#[test]
fn targets_arch_rejects_another_architecture() {
    assert!(!targets_arch("x86_64-w64-mingw32", "aarch64"));
    assert!(!targets_arch("aarch64-linux-gnu", "x86_64"));
    assert!(!targets_arch("", "x86_64"));
}

#[test]
fn compiler_command_splits_a_program_from_its_arguments() {
    let cmd = compiler_command("zig cc");
    assert_eq!(cmd.get_program(), "zig");
    assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["cc"]);
}

#[test]
fn compiler_command_keeps_an_existing_path_with_spaces_whole() {
    let dir = tempfile::tempdir().expect("test fixture");
    let path = dir.path().join("my cc");
    std::fs::write(&path, "").expect("test fixture");
    let path = path.to_str().expect("test fixture");
    let cmd = compiler_command(path);
    assert_eq!(cmd.get_program(), path);
    assert_eq!(cmd.get_args().count(), 0);
}
