//! Integration test for `skill::install` writing the skill file to disk.

use rsstock::{paths, skill};

#[test]
fn install_writes_skill_to_dot_agents_path() {
    let dir = tempfile::tempdir().unwrap();
    let dest = paths::skill_install_path(dir.path());

    skill::install(&dest).unwrap();

    assert!(dest.ends_with(".agents/skills/rsstock/SKILL.md"));
    let content = std::fs::read_to_string(&dest).unwrap();
    assert!(content.contains("name: rsstock"), "has skill frontmatter");
    assert!(content.contains("rsstock update"), "documents commands");
}

#[test]
fn install_overwrites_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let dest = paths::skill_install_path(dir.path());

    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::write(&dest, "stale").unwrap();

    skill::install(&dest).unwrap();

    let content = std::fs::read_to_string(&dest).unwrap();
    assert_ne!(content, "stale");
    assert!(content.contains("name: rsstock"));
}

#[test]
fn uninstall_removes_installed_skill() {
    let dir = tempfile::tempdir().unwrap();
    let dest = paths::skill_install_path(dir.path());

    skill::install(&dest).unwrap();
    assert!(dest.exists());

    let removed = skill::uninstall(&dest).unwrap();
    assert!(removed, "reports that it removed the file");
    assert!(!dest.exists(), "file is gone");
    assert!(
        !dest.parent().unwrap().exists(),
        "empty rsstock dir cleaned up"
    );
}

#[test]
fn uninstall_is_noop_when_absent() {
    let dir = tempfile::tempdir().unwrap();
    let dest = paths::skill_install_path(dir.path());

    let removed = skill::uninstall(&dest).unwrap();
    assert!(!removed, "nothing to remove is not an error");
}
