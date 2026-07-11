use anyhow::{Context, Result};
use std::path::Path;

/// The agent skill document, embedded at build time from `skill/SKILL.md`.
pub const SKILL_MD: &str = include_str!("../skill/SKILL.md");

/// Write the skill document to `dest`, creating parent directories as needed.
/// Overwrites any existing file so re-running installs the current version.
pub fn install(dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create skill dir: {}", parent.display()))?;
    }
    std::fs::write(dest, SKILL_MD)
        .with_context(|| format!("failed to write skill: {}", dest.display()))?;
    Ok(())
}

/// Remove the installed skill file. Returns `true` if a file was removed,
/// `false` if there was nothing to remove. Best-effort cleans up the now-empty
/// `rsstock` directory afterwards.
pub fn uninstall(dest: &Path) -> Result<bool> {
    if !dest.exists() {
        return Ok(false);
    }
    std::fs::remove_file(dest)
        .with_context(|| format!("failed to remove skill: {}", dest.display()))?;
    if let Some(parent) = dest.parent() {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(true)
}
