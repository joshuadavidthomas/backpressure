//! Chooses the git ref of the backpressure repository that official packs are fetched from.
//!
//! `build.rs` includes this file to embed the choice as `BP_PACK_REF`; the library compiles it
//! only for its tests.

/// The ref official packs come from for a build, in order of preference:
///
/// 1. `override_ref`: the `BP_PACK_REF` environment variable (the release workflow sets the tag).
/// 2. `vcs_info`: `.cargo_vcs_info.json`, which `cargo publish` writes with the commit it
///    packaged, so a crates.io build uses that commit.
/// 3. `git_head`: the commit checked out, for a git checkout or `cargo install --git`.
/// 4. The version's tag, `v{version}`.
pub fn choose(
    override_ref: Option<&str>,
    vcs_info: Option<&str>,
    git_head: Option<&str>,
    version: &str,
) -> String {
    if let Some(explicit) = override_ref.map(str::trim).filter(|r| !r.is_empty()) {
        return explicit.to_owned();
    }
    if let Some(sha) = vcs_info.and_then(vcs_info_commit) {
        return sha;
    }
    if let Some(head) = git_head.map(str::trim).filter(|head| is_full_commit(head)) {
        return head.to_owned();
    }
    format!("v{version}")
}

/// The `bp --version` line: the version, plus where packs come from when that isn't its tag.
pub fn long_version(version: &str, pack_ref: &str) -> String {
    if pack_ref == format!("v{version}") {
        version.to_owned()
    } else {
        format!("{version} (packs from {pack_ref})")
    }
}

fn vcs_info_commit(raw: &str) -> Option<String> {
    let info: serde_json::Value = serde_json::from_str(raw).ok()?;
    let sha = info.get("git")?.get("sha1")?.as_str()?;
    is_full_commit(sha).then(|| sha.to_owned())
}

fn is_full_commit(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";

    #[test]
    fn override_wins_over_everything() {
        let vcs = format!(r#"{{"git":{{"sha1":"{SHA}"}}}}"#);
        assert_eq!(
            choose(Some("v1.2.3"), Some(&vcs), Some(OTHER), "0.1.0"),
            "v1.2.3"
        );
    }

    #[test]
    fn empty_override_is_ignored() {
        assert_eq!(choose(Some("  "), None, Some(SHA), "0.1.0"), SHA);
    }

    #[test]
    fn crates_io_commit_wins_over_git_head() {
        let vcs = format!(r#"{{"git":{{"sha1":"{SHA}","dirty":true}},"path_in_vcs":""}}"#);
        assert_eq!(choose(None, Some(&vcs), Some(OTHER), "0.1.0"), SHA);
    }

    #[test]
    fn unusable_vcs_info_falls_through() {
        for raw in ["not json", r#"{"git":{}}"#, r#"{"git":{"sha1":"abc"}}"#] {
            assert_eq!(choose(None, Some(raw), Some(SHA), "0.1.0"), SHA, "{raw}");
        }
    }

    #[test]
    fn git_head_must_be_a_full_commit() {
        assert_eq!(choose(None, None, Some(&format!("{SHA}\n")), "0.1.0"), SHA);
        assert_eq!(choose(None, None, Some("abc123"), "0.1.0"), "v0.1.0");
    }

    #[test]
    fn falls_back_to_the_version_tag() {
        assert_eq!(choose(None, None, None, "0.1.0-rc1"), "v0.1.0-rc1");
    }

    #[test]
    fn long_version_names_the_ref_only_when_it_is_not_the_tag() {
        assert_eq!(long_version("0.1.0", "v0.1.0"), "0.1.0");
        assert_eq!(
            long_version("0.1.0", SHA),
            format!("0.1.0 (packs from {SHA})")
        );
    }
}
