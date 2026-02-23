use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::cache::load_resolutions;
use crate::constants::BASE_DIR;
use crate::error::Result;
use crate::file_ops::execute_file_ops;
use crate::manifest::read_manifest;
use crate::merge::{cleanup_merge_state, is_git_repo, merge_file, run_rerere, setup_rerere_adapter};
use crate::structured::{merge_docker_compose_services, merge_env_additions, merge_npm_dependencies};
use crate::types::{PerSkillResult, ReplayResult};

/// Options for replaying skills.
pub struct ReplayOptions {
    pub skills: Vec<String>,
    pub skill_dirs: BTreeMap<String, PathBuf>,
    pub project_root: PathBuf,
}

/// Scan .claude/skills/ for a directory whose manifest.yaml has the given skill name.
pub fn find_skill_dir(skill_name: &str, project_root: &Path) -> Option<PathBuf> {
    let skills_root = project_root.join(".claude").join("skills");
    if !skills_root.exists() {
        return None;
    }

    let entries = match fs::read_dir(&skills_root) {
        Ok(e) => e,
        Err(_) => return None,
    };

    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let dir = entry.path();
        let manifest_path = dir.join("manifest.yaml");
        if !manifest_path.exists() {
            continue;
        }

        if let Ok(manifest) = read_manifest(&dir) {
            if manifest.skill == skill_name {
                return Some(dir);
            }
        }
    }

    None
}

/// Replay a list of skills from clean base state.
pub fn replay_skills(options: &ReplayOptions) -> Result<ReplayResult> {
    let project_root = &options.project_root;
    let base_dir = project_root.join(BASE_DIR);

    let mut per_skill: BTreeMap<String, PerSkillResult> = BTreeMap::new();
    let mut all_merge_conflicts: Vec<String> = Vec::new();

    // 1. Collect all files touched by any skill
    let mut all_touched_files = std::collections::BTreeSet::new();
    for skill_name in &options.skills {
        let skill_dir = match options.skill_dirs.get(skill_name) {
            Some(d) => d,
            None => {
                per_skill.insert(
                    skill_name.clone(),
                    PerSkillResult {
                        success: false,
                        error: Some(format!("Skill directory not found for: {}", skill_name)),
                    },
                );
                return Ok(ReplayResult {
                    success: false,
                    per_skill,
                    merge_conflicts: None,
                    error: Some(format!("Missing skill directory for: {}", skill_name)),
                });
            }
        };

        let manifest = read_manifest(skill_dir)?;
        for f in &manifest.adds {
            all_touched_files.insert(f.clone());
        }
        for f in &manifest.modifies {
            all_touched_files.insert(f.clone());
        }
    }

    // 2. Reset touched files to clean base
    for rel_path in &all_touched_files {
        let current_path = project_root.join(rel_path);
        let base_path = base_dir.join(rel_path);

        if base_path.exists() {
            if let Some(parent) = current_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&base_path, &current_path)?;
        } else if current_path.exists() {
            fs::remove_file(&current_path)?;
        }
    }

    // 3. Load pre-computed resolutions
    if let Some(last_skill) = options.skills.last() {
        if let Some(last_dir) = options.skill_dirs.get(last_skill) {
            load_resolutions(&options.skills, project_root, last_dir);
        }
    }

    // Collect structured ops for batch application
    let mut all_npm_deps: BTreeMap<String, String> = BTreeMap::new();
    let mut all_env_additions: Vec<String> = Vec::new();
    let mut all_docker_services: BTreeMap<String, serde_yaml::Value> = BTreeMap::new();
    let mut has_npm_deps = false;

    // 4. Replay each skill in order
    for skill_name in &options.skills {
        let skill_dir = &options.skill_dirs[skill_name];

        let manifest = match read_manifest(skill_dir) {
            Ok(m) => m,
            Err(e) => {
                per_skill.insert(
                    skill_name.clone(),
                    PerSkillResult {
                        success: false,
                        error: Some(e.to_string()),
                    },
                );
                return Ok(ReplayResult {
                    success: false,
                    per_skill,
                    error: Some(format!("Replay failed for {}: {}", skill_name, e)),
                    merge_conflicts: None,
                });
            }
        };

        // Execute file_ops
        if !manifest.file_ops.is_empty() {
            let file_ops_result = execute_file_ops(&manifest.file_ops, project_root);
            if !file_ops_result.success {
                per_skill.insert(
                    skill_name.clone(),
                    PerSkillResult {
                        success: false,
                        error: Some(format!(
                            "File operations failed: {}",
                            file_ops_result.errors.join("; ")
                        )),
                    },
                );
                return Ok(ReplayResult {
                    success: false,
                    per_skill,
                    error: Some(format!("File ops failed for {}", skill_name)),
                    merge_conflicts: None,
                });
            }
        }

        // Copy add/ files
        let add_dir = skill_dir.join("add");
        if add_dir.exists() {
            for rel_path in &manifest.adds {
                let dest_path = project_root.join(rel_path);
                let src_path = add_dir.join(rel_path);
                if src_path.exists() {
                    if let Some(parent) = dest_path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(&src_path, &dest_path)?;
                }
            }
        }

        // Three-way merge modify/ files
        let mut skill_conflicts: Vec<String> = Vec::new();

        for rel_path in &manifest.modifies {
            let current_path = project_root.join(rel_path);
            let base_path = base_dir.join(rel_path);
            let skill_path = skill_dir.join("modify").join(rel_path);

            if !skill_path.exists() {
                skill_conflicts.push(rel_path.clone());
                continue;
            }

            if !current_path.exists() {
                if let Some(parent) = current_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&skill_path, &current_path)?;
                continue;
            }

            if !base_path.exists() {
                if let Some(parent) = base_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&current_path, &base_path)?;
            }

            let ours_content = fs::read_to_string(&current_path)?;
            let tmp_dir = std::env::temp_dir();
            let tmp_name = format!(
                "nanoclaw-replay-{}-{}",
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
                        continue;
                    }

                    cleanup_merge_state(project_root, Some(rel_path))?;
                }

                skill_conflicts.push(rel_path.clone());
            }
        }

        if !skill_conflicts.is_empty() {
            all_merge_conflicts.extend(skill_conflicts.clone());
            per_skill.insert(
                skill_name.clone(),
                PerSkillResult {
                    success: false,
                    error: Some(format!("Merge conflicts: {}", skill_conflicts.join(", "))),
                },
            );
            // Stop on first conflict
            break;
        } else {
            per_skill.insert(
                skill_name.clone(),
                PerSkillResult {
                    success: true,
                    error: None,
                },
            );
        }

        // Collect structured ops
        if let Some(ref structured) = manifest.structured {
            if let Some(ref npm_deps) = structured.npm_dependencies {
                for (k, v) in npm_deps {
                    all_npm_deps.insert(k.clone(), v.clone());
                }
                has_npm_deps = true;
            }
            if let Some(ref env_additions) = structured.env_additions {
                all_env_additions.extend(env_additions.clone());
            }
            if let Some(ref docker_services) = structured.docker_compose_services {
                for (k, v) in docker_services {
                    all_docker_services.insert(k.clone(), v.clone());
                }
            }
        }
    }

    if !all_merge_conflicts.is_empty() {
        return Ok(ReplayResult {
            success: false,
            per_skill,
            merge_conflicts: Some(all_merge_conflicts.clone()),
            error: Some(format!(
                "Unresolved merge conflicts: {}",
                all_merge_conflicts.join(", ")
            )),
        });
    }

    // 5. Apply aggregated structured operations
    if has_npm_deps {
        let pkg_path = project_root.join("package.json");
        if pkg_path.exists() {
            merge_npm_dependencies(&pkg_path, &all_npm_deps)?;
        }
    }

    if !all_env_additions.is_empty() {
        let env_path = project_root.join(".env.example");
        merge_env_additions(&env_path, &all_env_additions)?;
    }

    if !all_docker_services.is_empty() {
        let compose_path = project_root.join("docker-compose.yml");
        merge_docker_compose_services(&compose_path, &all_docker_services)?;
    }

    Ok(ReplayResult {
        success: true,
        per_skill,
        merge_conflicts: None,
        error: None,
    })
}
