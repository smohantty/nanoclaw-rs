use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::constants::{NANOCLAW_DIR, SKILLS_SCHEMA_VERSION, STATE_FILE};
use crate::error::{Result, SkillsError};
use crate::types::{AppliedSkill, CustomModification, SkillState};

/// Get the path to state.yaml relative to the given project root.
pub fn state_path(project_root: &Path) -> PathBuf {
    project_root.join(NANOCLAW_DIR).join(STATE_FILE)
}

/// Read and parse state.yaml. Returns error if not found or version is too new.
pub fn read_state(project_root: &Path) -> Result<SkillState> {
    let path = state_path(project_root);
    if !path.exists() {
        return Err(SkillsError::StateNotFound(path.display().to_string()));
    }

    let content = fs::read_to_string(&path)?;
    let state: SkillState = serde_yaml::from_str(&content)?;

    if compare_semver(&state.skills_system_version, SKILLS_SCHEMA_VERSION) > 0 {
        return Err(SkillsError::StateVersionTooNew {
            state: state.skills_system_version.clone(),
            tooling: SKILLS_SCHEMA_VERSION.to_string(),
        });
    }

    Ok(state)
}

/// Write state.yaml atomically (write to .tmp then rename).
pub fn write_state(project_root: &Path, state: &SkillState) -> Result<()> {
    let path = state_path(project_root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let content = serde_yaml::to_string(state)?;
    let tmp_path = path.with_extension("yaml.tmp");
    fs::write(&tmp_path, &content)?;
    fs::rename(&tmp_path, &path)?;
    Ok(())
}

/// Record that a skill was applied. Replaces existing entry for the same skill.
pub fn record_skill_application(
    project_root: &Path,
    skill_name: &str,
    version: &str,
    file_hashes: BTreeMap<String, String>,
    structured_outcomes: Option<serde_yaml::Value>,
) -> Result<()> {
    let mut state = read_state(project_root)?;

    // Remove previous application of same skill
    state.applied_skills.retain(|s| s.name != skill_name);

    state.applied_skills.push(AppliedSkill {
        name: skill_name.to_string(),
        version: version.to_string(),
        applied_at: chrono::Utc::now().to_rfc3339(),
        file_hashes,
        structured_outcomes,
        custom_patch: None,
        custom_patch_description: None,
    });

    write_state(project_root, &state)
}

/// Get list of currently applied skills.
pub fn get_applied_skills(project_root: &Path) -> Result<Vec<AppliedSkill>> {
    let state = read_state(project_root)?;
    Ok(state.applied_skills)
}

/// Record a custom modification.
pub fn record_custom_modification(
    project_root: &Path,
    description: &str,
    files_modified: Vec<String>,
    patch_file: &str,
) -> Result<()> {
    let mut state = read_state(project_root)?;

    let modifications = state.custom_modifications.get_or_insert_with(Vec::new);
    modifications.push(CustomModification {
        description: description.to_string(),
        applied_at: chrono::Utc::now().to_rfc3339(),
        files_modified,
        patch_file: patch_file.to_string(),
    });

    write_state(project_root, &state)
}

/// Get custom modifications.
pub fn get_custom_modifications(project_root: &Path) -> Result<Vec<CustomModification>> {
    let state = read_state(project_root)?;
    Ok(state.custom_modifications.unwrap_or_default())
}

/// Compute SHA-256 hash of a file's contents.
pub fn compute_file_hash(file_path: &Path) -> Result<String> {
    let content = fs::read(file_path)?;
    let mut hasher = Sha256::new();
    hasher.update(&content);
    Ok(format!("{:x}", hasher.finalize()))
}

/// Compare two semver strings. Returns negative if a < b, 0 if equal, positive if a > b.
pub fn compare_semver(a: &str, b: &str) -> i32 {
    let parts_a: Vec<i32> = a.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let parts_b: Vec<i32> = b.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let len = parts_a.len().max(parts_b.len());

    for i in 0..len {
        let va = parts_a.get(i).copied().unwrap_or(0);
        let vb = parts_b.get(i).copied().unwrap_or(0);
        let diff = va - vb;
        if diff != 0 {
            return diff;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compare_semver() {
        assert_eq!(compare_semver("0.1.0", "0.1.0"), 0);
        assert!(compare_semver("0.2.0", "0.1.0") > 0);
        assert!(compare_semver("0.1.0", "0.2.0") < 0);
        assert!(compare_semver("1.0.0", "0.9.9") > 0);
        assert!(compare_semver("0.1", "0.1.0") == 0);
    }

    #[test]
    fn test_compute_file_hash() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.txt");
        fs::write(&file, "hello world").unwrap();
        let hash = compute_file_hash(&file).unwrap();
        // SHA-256 of "hello world"
        assert_eq!(
            hash,
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
    }
}
