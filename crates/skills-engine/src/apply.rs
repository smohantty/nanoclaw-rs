use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::backup::BackupGuard;
use crate::cache::load_resolutions;
use crate::constants::NANOCLAW_DIR;
use crate::error::Result;
use crate::file_ops::execute_file_ops;
use crate::lock::acquire_lock;
use crate::manifest::{check_conflicts, check_core_version, check_dependencies, check_system_version, read_manifest};
use crate::merge::{cleanup_merge_state, is_git_repo, merge_file, run_rerere, setup_rerere_adapter};
use crate::state::{compute_file_hash, read_state, record_skill_application, write_state};
use crate::structured::{merge_docker_compose_services, merge_env_additions, merge_npm_dependencies};
use crate::types::ApplyResult;

/// Apply a skill from a skill package directory.
pub fn apply_skill(skill_dir: &Path, project_root: &Path) -> Result<ApplyResult> {
    let manifest = read_manifest(skill_dir)?;

    // --- Pre-flight checks ---
    let current_state = read_state(project_root)?;

    // Check skills system version
    if let Err(error) = check_system_version(&manifest) {
        return Ok(ApplyResult {
            success: false,
            skill: manifest.skill,
            version: manifest.version,
            error: Some(error),
            merge_conflicts: None,
            backup_pending: None,
            untracked_changes: None,
        });
    }

    // Check core version
    if let Some(warning) = check_core_version(project_root, &manifest)? {
        eprintln!("Warning: {}", warning);
    }

    // Check dependencies
    let missing = check_dependencies(project_root, &manifest)?;
    if !missing.is_empty() {
        return Ok(ApplyResult {
            success: false,
            skill: manifest.skill.clone(),
            version: manifest.version.clone(),
            error: Some(format!("Missing dependencies: {}", missing.join(", "))),
            merge_conflicts: None,
            backup_pending: None,
            untracked_changes: None,
        });
    }

    // Check conflicts
    let conflicting = check_conflicts(project_root, &manifest)?;
    if !conflicting.is_empty() {
        return Ok(ApplyResult {
            success: false,
            skill: manifest.skill.clone(),
            version: manifest.version.clone(),
            error: Some(format!("Conflicting skills: {}", conflicting.join(", "))),
            merge_conflicts: None,
            backup_pending: None,
            untracked_changes: None,
        });
    }

    // Detect drift for modified files
    let mut drift_files = Vec::new();
    for rel_path in &manifest.modifies {
        let current_path = project_root.join(rel_path);
        let base_path = project_root.join(NANOCLAW_DIR).join("base").join(rel_path);

        if current_path.exists() && base_path.exists() {
            let current_hash = compute_file_hash(&current_path)?;
            let base_hash = compute_file_hash(&base_path)?;
            if current_hash != base_hash {
                drift_files.push(rel_path.clone());
            }
        }
    }

    if !drift_files.is_empty() {
        eprintln!("Drift detected in: {}", drift_files.join(", "));
        eprintln!("Three-way merge will be used to reconcile changes.");
    }

    // --- Acquire lock ---
    let _lock = acquire_lock(project_root)?;

    // Track added files for rollback
    let mut added_files: Vec<PathBuf> = Vec::new();

    // --- Backup ---
    let mut files_to_backup: Vec<PathBuf> = Vec::new();
    for f in &manifest.modifies {
        files_to_backup.push(project_root.join(f));
    }
    for f in &manifest.adds {
        files_to_backup.push(project_root.join(f));
    }
    for op in &manifest.file_ops {
        if let Some(ref from) = op.from {
            files_to_backup.push(project_root.join(from));
        }
    }
    files_to_backup.push(project_root.join("package.json"));
    files_to_backup.push(project_root.join("package-lock.json"));
    files_to_backup.push(project_root.join(".env.example"));
    files_to_backup.push(project_root.join("docker-compose.yml"));

    let mut backup = BackupGuard::new(project_root, &files_to_backup)?;

    // --- File operations ---
    if !manifest.file_ops.is_empty() {
        let file_ops_result = execute_file_ops(&manifest.file_ops, project_root);
        if !file_ops_result.success {
            // backup auto-restores on drop
            return Ok(ApplyResult {
                success: false,
                skill: manifest.skill,
                version: manifest.version,
                error: Some(format!(
                    "File operations failed: {}",
                    file_ops_result.errors.join("; ")
                )),
                merge_conflicts: None,
                backup_pending: None,
                untracked_changes: None,
            });
        }
    }

    // --- Copy new files from add/ ---
    let add_dir = skill_dir.join("add");
    if add_dir.exists() {
        for rel_path in &manifest.adds {
            let dest_path = project_root.join(rel_path);
            if !dest_path.exists() {
                added_files.push(dest_path.clone());
            }
            let src_path = add_dir.join(rel_path);
            if src_path.exists() {
                if let Some(parent) = dest_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&src_path, &dest_path)?;
            }
        }
    }

    // --- Merge modified files ---
    let mut merge_conflicts: Vec<String> = Vec::new();

    // Load pre-computed resolutions
    let applied_skill_names: Vec<String> = current_state
        .applied_skills
        .iter()
        .map(|s| s.name.clone())
        .collect();
    let mut all_skills = applied_skill_names.clone();
    all_skills.push(manifest.skill.clone());
    load_resolutions(&all_skills, project_root, skill_dir);

    for rel_path in &manifest.modifies {
        let current_path = project_root.join(rel_path);
        let base_path = project_root.join(NANOCLAW_DIR).join("base").join(rel_path);
        let skill_path = skill_dir.join("modify").join(rel_path);

        if !skill_path.exists() {
            return Err(crate::error::SkillsError::Other(format!(
                "Skill modified file not found: {}",
                skill_path.display()
            )));
        }

        if !current_path.exists() {
            // File doesn't exist yet — just copy from skill
            if let Some(parent) = current_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&skill_path, &current_path)?;
            continue;
        }

        if !base_path.exists() {
            // No base — use current as base (first-time apply)
            if let Some(parent) = base_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&current_path, &base_path)?;
        }

        // Three-way merge: current ← base → skill
        let ours_content = fs::read_to_string(&current_path)?;

        // git merge-file modifies the first argument in-place, so use a temp copy
        let tmp_dir = std::env::temp_dir();
        let tmp_name = format!(
            "nanoclaw-merge-{}-{}",
            uuid::Uuid::new_v4(),
            current_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );
        let tmp_current = tmp_dir.join(&tmp_name);
        fs::copy(&current_path, &tmp_current)?;

        let result = merge_file(&tmp_current, &base_path, &skill_path)?;

        if result.clean {
            fs::copy(&tmp_current, &current_path)?;
            let _ = fs::remove_file(&tmp_current);
        } else {
            // Copy conflict markers to working tree BEFORE rerere
            fs::copy(&tmp_current, &current_path)?;
            let _ = fs::remove_file(&tmp_current);

            if is_git_repo(project_root) {
                let base_content = fs::read_to_string(&base_path)?;
                let theirs_content = fs::read_to_string(&skill_path)?;

                setup_rerere_adapter(
                    project_root,
                    rel_path,
                    &base_content,
                    &ours_content,
                    &theirs_content,
                )?;
                let auto_resolved = run_rerere(project_root, &current_path);

                if auto_resolved {
                    // Record the resolution
                    let _ = Command::new("git")
                        .args(["add", rel_path])
                        .current_dir(project_root)
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    let _ = Command::new("git")
                        .arg("rerere")
                        .current_dir(project_root)
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    cleanup_merge_state(project_root, Some(rel_path))?;
                    // Unstage
                    let _ = Command::new("git")
                        .args(["restore", "--staged", rel_path])
                        .current_dir(project_root)
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    continue;
                }

                cleanup_merge_state(project_root, Some(rel_path))?;
            }

            merge_conflicts.push(rel_path.clone());
        }
    }

    if !merge_conflicts.is_empty() {
        // Preserve backup when returning with conflicts (don't auto-restore)
        std::mem::forget(backup);
        return Ok(ApplyResult {
            success: false,
            skill: manifest.skill,
            version: manifest.version,
            merge_conflicts: Some(merge_conflicts.clone()),
            backup_pending: Some(true),
            untracked_changes: if drift_files.is_empty() {
                None
            } else {
                Some(drift_files)
            },
            error: Some(format!(
                "Merge conflicts in: {}. Resolve manually then run recordSkillApplication().",
                merge_conflicts.join(", ")
            )),
        });
    }

    // --- Structured operations ---
    if let Some(ref structured) = manifest.structured {
        if let Some(ref npm_deps) = structured.npm_dependencies {
            let pkg_path = project_root.join("package.json");
            if pkg_path.exists() {
                merge_npm_dependencies(&pkg_path, npm_deps)?;
            }
        }

        if let Some(ref env_additions) = structured.env_additions {
            let env_path = project_root.join(".env.example");
            merge_env_additions(&env_path, env_additions)?;
        }

        if let Some(ref docker_services) = structured.docker_compose_services {
            let compose_path = project_root.join("docker-compose.yml");
            merge_docker_compose_services(&compose_path, docker_services)?;
        }
    }

    // --- Post-apply commands ---
    for cmd in &manifest.post_apply {
        let status = Command::new("sh")
            .args(["-c", cmd])
            .current_dir(project_root)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status();

        match status {
            Ok(s) if !s.success() => {
                // Rollback on post_apply failure
                for f in &added_files {
                    let _ = fs::remove_file(f);
                }
                // backup will auto-restore on drop (not committed)
                return Ok(ApplyResult {
                    success: false,
                    skill: manifest.skill,
                    version: manifest.version,
                    error: Some(format!("post_apply command failed: {}", cmd)),
                    merge_conflicts: None,
                    backup_pending: None,
                    untracked_changes: None,
                });
            }
            Err(e) => {
                for f in &added_files {
                    let _ = fs::remove_file(f);
                }
                return Ok(ApplyResult {
                    success: false,
                    skill: manifest.skill,
                    version: manifest.version,
                    error: Some(format!("post_apply command failed: {} — {}", cmd, e)),
                    merge_conflicts: None,
                    backup_pending: None,
                    untracked_changes: None,
                });
            }
            _ => {}
        }
    }

    // --- Update state ---
    let mut file_hashes = BTreeMap::new();
    for rel_path in manifest.adds.iter().chain(manifest.modifies.iter()) {
        let abs_path = project_root.join(rel_path);
        if abs_path.exists() {
            file_hashes.insert(rel_path.clone(), compute_file_hash(&abs_path)?);
        }
    }

    // Build structured outcomes
    let outcomes: Option<serde_yaml::Value> = {
        let mut map = serde_yaml::Mapping::new();
        if let Some(ref structured) = manifest.structured {
            if let Ok(val) = serde_yaml::to_value(structured) {
                if let serde_yaml::Value::Mapping(m) = val {
                    for (k, v) in m {
                        map.insert(k, v);
                    }
                }
            }
        }
        if let Some(ref test_cmd) = manifest.test {
            map.insert(
                serde_yaml::Value::String("test".into()),
                serde_yaml::Value::String(test_cmd.clone()),
            );
        }
        if map.is_empty() {
            None
        } else {
            Some(serde_yaml::Value::Mapping(map))
        }
    };

    record_skill_application(
        project_root,
        &manifest.skill,
        &manifest.version,
        file_hashes,
        outcomes,
    )?;

    // --- Run test command if defined ---
    if let Some(ref test_cmd) = manifest.test {
        let status = Command::new("sh")
            .args(["-c", test_cmd])
            .current_dir(project_root)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status();

        let test_failed = match status {
            Ok(s) => !s.success(),
            Err(_) => true,
        };

        if test_failed {
            // Rollback
            for f in &added_files {
                let _ = fs::remove_file(f);
            }
            // Re-read state and remove the skill we just recorded
            let mut state = read_state(project_root)?;
            state.applied_skills.retain(|s| s.name != manifest.skill);
            write_state(project_root, &state)?;
            // backup will auto-restore on drop
            return Ok(ApplyResult {
                success: false,
                skill: manifest.skill,
                version: manifest.version,
                error: Some(format!("Tests failed: {}", test_cmd)),
                merge_conflicts: None,
                backup_pending: None,
                untracked_changes: None,
            });
        }
    }

    // --- Success ---
    backup.commit();

    Ok(ApplyResult {
        success: true,
        skill: manifest.skill,
        version: manifest.version,
        untracked_changes: if drift_files.is_empty() {
            None
        } else {
            Some(drift_files)
        },
        merge_conflicts: None,
        backup_pending: None,
        error: None,
    })
}
