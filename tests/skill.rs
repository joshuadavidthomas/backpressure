use camino::Utf8Path;
use camino::Utf8PathBuf;

const SKILL_MD: &str = include_str!("../skills/backpressure/SKILL.md");

#[expect(clippy::expect_used, reason = "Integration test helper")]
fn bp_skill(home: &Utf8Path, action: &str) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_bp"))
        .args(["skill", action])
        .env("HOME", home)
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .expect("run bp")
}

#[test]
fn skill_install_and_remove_cover_both_agent_dirs_and_spare_a_foreign_skill() {
    let dir = tempfile::tempdir().expect("tempdir");
    let home = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
    std::fs::create_dir_all(home.join(".claude")).expect("create .claude");
    let agents = home.join(".agents/skills/backpressure/SKILL.md");
    let claude = home.join(".claude/skills/backpressure/SKILL.md");

    assert!(bp_skill(&home, "install").status.success());
    assert_eq!(
        std::fs::read_to_string(&agents).expect("agents skill"),
        SKILL_MD
    );
    assert_eq!(
        std::fs::read_to_string(&claude).expect("claude skill"),
        SKILL_MD
    );

    assert!(bp_skill(&home, "remove").status.success());
    assert!(!home.join(".agents/skills/backpressure").exists());
    assert!(!home.join(".claude/skills/backpressure").exists());

    let foreign = "---\nname: someone-else\n---\nkeep me\n";
    std::fs::create_dir_all(agents.parent().expect("parent")).expect("create dir");
    std::fs::write(&agents, foreign).expect("write foreign skill");
    assert!(!bp_skill(&home, "install").status.success());
    assert!(!bp_skill(&home, "remove").status.success());
    assert_eq!(
        std::fs::read_to_string(&agents).expect("foreign skill"),
        foreign
    );
}
