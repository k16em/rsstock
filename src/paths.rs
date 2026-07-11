use anyhow::{Context, Result};
use directories::ProjectDirs;
use std::path::{Path, PathBuf};

/// Resolve the XDG-based project directories for rsstock.
///
/// On Linux this maps to `~/.config/rsstock` (config) and
/// `~/.local/share/rsstock` (data), honoring `XDG_CONFIG_HOME` /
/// `XDG_DATA_HOME` when set.
fn project_dirs() -> Result<ProjectDirs> {
    ProjectDirs::from("", "", "rsstock")
        .context("could not determine a home directory for config/data paths")
}

/// Path to the config location (the config directory by default), honoring an
/// explicit `--config` override (which may be a directory or a single file).
pub fn config_path(override_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = override_path {
        return Ok(p.to_path_buf());
    }
    Ok(project_dirs()?.config_dir().to_path_buf())
}

/// Path to `rsstock.db`, honoring an explicit `--db` override.
pub fn db_path(override_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = override_path {
        return Ok(p.to_path_buf());
    }
    Ok(project_dirs()?.data_dir().join("rsstock.db"))
}

/// The agent-skill install location under a given home directory:
/// `<home>/.agents/skills/rsstock/SKILL.md`.
pub fn skill_install_path(home: &Path) -> PathBuf {
    home.join(".agents")
        .join("skills")
        .join("rsstock")
        .join("SKILL.md")
}

/// The agent-skill install path under the current user's home directory.
pub fn skill_path() -> Result<PathBuf> {
    let base = directories::BaseDirs::new()
        .context("could not determine the home directory for the skill path")?;
    Ok(skill_install_path(base.home_dir()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_install_path_is_under_dot_agents() {
        let p = skill_install_path(Path::new("/home/alice"));
        assert_eq!(p, Path::new("/home/alice/.agents/skills/rsstock/SKILL.md"));
    }
}
