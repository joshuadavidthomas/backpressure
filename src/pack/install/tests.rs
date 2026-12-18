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
