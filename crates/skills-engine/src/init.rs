use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::constants::{BACKUP_DIR, BASE_DIR, BASE_EXCLUDES, BASE_INCLUDES};
use crate::error::Result;
use crate::merge::is_git_repo;
use crate::state::write_state;
use crate::types::SkillState;

/// Initialize the .nanoclaw/ directory structure and snapshot the base.
pub fn init_nanoclaw_dir(project_root: &Path) -> Result<()> {
    let base_dir = project_root.join(BASE_DIR);

    // Create structure
    fs::create_dir_all(project_root.join(BACKUP_DIR))?;

    // Clean existing base
    if base_dir.exists() {
        fs::remove_dir_all(&base_dir)?;
    }
    fs::create_dir_all(&base_dir)?;

    // Snapshot all included paths
    for include in BASE_INCLUDES {
        let src_path = project_root.join(include);
        if !src_path.exists() {
            continue;
        }

        let dest_path = base_dir.join(include);
        if src_path.is_dir() {
            copy_dir_filtered(&src_path, &dest_path, BASE_EXCLUDES)?;
        } else {
            if let Some(parent) = dest_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src_path, &dest_path)?;
        }
    }

    // Create initial state
    let core_version = get_core_version(project_root);
    let initial_state = SkillState {
        skills_system_version: "0.1.0".to_string(),
        core_version,
        applied_skills: Vec::new(),
        custom_modifications: None,
        path_remap: None,
        rebased_at: None,
    };
    write_state(project_root, &initial_state)?;

    // Enable git rerere if in a git repo
    if is_git_repo(project_root) {
        let _ = Command::new("git")
            .args(["config", "--local", "rerere.enabled", "true"])
            .current_dir(project_root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    Ok(())
}

fn copy_dir_filtered(src: &Path, dest: &Path, excludes: &[&str]) -> Result<()> {
    fs::create_dir_all(dest)?;

    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();

        if excludes.contains(&name_str.as_ref()) {
            continue;
        }

        let src_path = entry.path();
        let dest_path = dest.join(&name);

        if src_path.is_dir() {
            copy_dir_filtered(&src_path, &dest_path, excludes)?;
        } else {
            fs::copy(&src_path, &dest_path)?;
        }
    }
    Ok(())
}

fn get_core_version(project_root: &Path) -> String {
    let pkg_path = project_root.join("package.json");
    if let Ok(content) = fs::read_to_string(&pkg_path) {
        if let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&content) {
            if let Some(ver) = pkg.get("version").and_then(|v| v.as_str()) {
                return ver.to_string();
            }
        }
    }
    "0.0.0".to_string()
}

/// Recursively copy a directory tree.
pub fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dest_path = dest.join(entry.file_name());

        if src_path.is_dir() {
            fs::create_dir_all(&dest_path)?;
            copy_dir(&src_path, &dest_path)?;
        } else {
            if let Some(parent) = dest_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src_path, &dest_path)?;
        }
    }
    Ok(())
}
