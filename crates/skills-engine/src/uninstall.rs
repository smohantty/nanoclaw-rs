use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::backup::{clear_backup, create_backup, restore_backup};
use crate::constants::BASE_DIR;
use crate::error::Result;
use crate::lock::acquire_lock;
use crate::replay::{find_skill_dir, replay_skills, ReplayOptions};
use crate::state::{compute_file_hash, read_state, write_state};
use crate::types::UninstallResult;

/// Uninstall a skill by replaying the remaining skills on clean base.
pub fn uninstall_skill(skill_name: &str, project_root: &Path) -> Result<UninstallResult> {
    let state = read_state(project_root)?;

    // 1. Block after rebase
    if state.rebased_at.is_some() {
        return Ok(UninstallResult {
            success: false,
            skill: skill_name.to_string(),
            custom_patch_warning: None,
            replay_results: None,
            error: Some(
                "Cannot uninstall individual skills after rebase. The base includes all skill modifications.".to_string(),
            ),
        });
    }

    // 2. Verify skill exists
    let skill_entry = match state.applied_skills.iter().find(|s| s.name == skill_name) {
        Some(e) => e.clone(),
        None => {
            return Ok(UninstallResult {
                success: false,
                skill: skill_name.to_string(),
                custom_patch_warning: None,
                replay_results: None,
                error: Some(format!("Skill \"{}\" is not applied.", skill_name)),
            });
        }
    };

    // 3. Check for custom patch
    if skill_entry.custom_patch.is_some() {
        return Ok(UninstallResult {
            success: false,
            skill: skill_name.to_string(),
            custom_patch_warning: Some(format!(
                "Skill \"{}\" has a custom patch ({}). Uninstalling will lose these customizations.",
                skill_name,
                skill_entry
                    .custom_patch_description
                    .as_deref()
                    .unwrap_or("no description")
            )),
            replay_results: None,
            error: None,
        });
    }

    // 4. Acquire lock
    let _lock = acquire_lock(project_root)?;

    // 5. Backup all files touched by any applied skill
    let mut all_touched_files = BTreeSet::new();
    for skill in &state.applied_skills {
        for file_path in skill.file_hashes.keys() {
            all_touched_files.insert(file_path.clone());
        }
    }
    if let Some(ref custom_mods) = state.custom_modifications {
        for m in custom_mods {
            for f in &m.files_modified {
                all_touched_files.insert(f.clone());
            }
        }
    }

    let files_to_backup: Vec<_> = all_touched_files
        .iter()
        .map(|f| project_root.join(f))
        .collect();
    create_backup(project_root, &files_to_backup)?;

    // 6. Build remaining skill list
    let remaining_skills: Vec<String> = state
        .applied_skills
        .iter()
        .filter(|s| s.name != skill_name)
        .map(|s| s.name.clone())
        .collect();

    // 7. Locate all skill dirs
    let mut skill_dirs = BTreeMap::new();
    for name in &remaining_skills {
        match find_skill_dir(name, project_root) {
            Some(dir) => {
                skill_dirs.insert(name.clone(), dir);
            }
            None => {
                restore_backup(project_root)?;
                clear_backup(project_root)?;
                return Ok(UninstallResult {
                    success: false,
                    skill: skill_name.to_string(),
                    custom_patch_warning: None,
                    replay_results: None,
                    error: Some(format!(
                        "Cannot find skill package for \"{}\" in .claude/skills/.",
                        name
                    )),
                });
            }
        }
    }

    // 8. Reset files exclusive to the removed skill
    let base_dir = project_root.join(BASE_DIR);
    let remaining_skill_files: BTreeSet<String> = state
        .applied_skills
        .iter()
        .filter(|s| s.name != skill_name)
        .flat_map(|s| s.file_hashes.keys().cloned())
        .collect();

    for file_path in skill_entry.file_hashes.keys() {
        if remaining_skill_files.contains(file_path) {
            continue;
        }
        let current_path = project_root.join(file_path);
        let base_path = base_dir.join(file_path);

        if base_path.exists() {
            if let Some(parent) = current_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(&base_path, &current_path);
        } else if current_path.exists() {
            let _ = fs::remove_file(&current_path);
        }
    }

    // 9. Replay remaining skills
    let replay_result = replay_skills(&ReplayOptions {
        skills: remaining_skills.clone(),
        skill_dirs,
        project_root: project_root.to_path_buf(),
    })?;

    if !replay_result.success {
        restore_backup(project_root)?;
        clear_backup(project_root)?;
        return Ok(UninstallResult {
            success: false,
            skill: skill_name.to_string(),
            custom_patch_warning: None,
            replay_results: None,
            error: Some(format!("Replay failed: {}", replay_result.error.unwrap_or_default())),
        });
    }

    // 10. Re-apply custom patches
    if let Some(ref custom_mods) = state.custom_modifications {
        for m in custom_mods {
            let patch_path = project_root.join(&m.patch_file);
            if patch_path.exists() {
                let _ = Command::new("git")
                    .args(["apply", "--3way", &patch_path.to_string_lossy()])
                    .current_dir(project_root)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    // 11. Run skill tests
    let mut replay_results: BTreeMap<String, bool> = BTreeMap::new();
    for skill in &state.applied_skills {
        if skill.name == skill_name {
            continue;
        }
        if let Some(ref outcomes) = skill.structured_outcomes {
            if let Some(test_cmd) = outcomes.get("test").and_then(|v| v.as_str()) {
                let passed = Command::new("sh")
                    .args(["-c", test_cmd])
                    .current_dir(project_root)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                replay_results.insert(skill.name.clone(), passed);
            }
        }
    }

    let test_failures: Vec<String> = replay_results
        .iter()
        .filter(|(_, passed)| !**passed)
        .map(|(name, _)| name.clone())
        .collect();

    if !test_failures.is_empty() {
        restore_backup(project_root)?;
        clear_backup(project_root)?;
        return Ok(UninstallResult {
            success: false,
            skill: skill_name.to_string(),
            custom_patch_warning: None,
            replay_results: Some(replay_results),
            error: Some(format!(
                "Tests failed after uninstall: {}",
                test_failures.join(", ")
            )),
        });
    }

    // 12. Update state
    let mut new_state = state.clone();
    new_state
        .applied_skills
        .retain(|s| s.name != skill_name);

    // Update file hashes for remaining skills
    for skill in &mut new_state.applied_skills {
        let mut new_hashes = BTreeMap::new();
        for file_path in skill.file_hashes.keys() {
            let abs_path = project_root.join(file_path);
            if abs_path.exists() {
                if let Ok(hash) = compute_file_hash(&abs_path) {
                    new_hashes.insert(file_path.clone(), hash);
                }
            }
        }
        skill.file_hashes = new_hashes;
    }

    write_state(project_root, &new_state)?;

    // 13. Cleanup
    clear_backup(project_root)?;

    Ok(UninstallResult {
        success: true,
        skill: skill_name.to_string(),
        custom_patch_warning: None,
        replay_results: if replay_results.is_empty() {
            None
        } else {
            Some(replay_results)
        },
        error: None,
    })
}
