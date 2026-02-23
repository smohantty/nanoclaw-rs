use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::constants::SKILLS_SCHEMA_VERSION;
use crate::error::{Result, SkillsError};
use crate::state::{compare_semver, get_applied_skills, read_state};
use crate::types::SkillManifest;

/// Read and validate a manifest.yaml from a skill directory.
pub fn read_manifest(skill_dir: &Path) -> Result<SkillManifest> {
    let manifest_path = skill_dir.join("manifest.yaml");
    if !manifest_path.exists() {
        return Err(SkillsError::ManifestNotFound(
            manifest_path.display().to_string(),
        ));
    }

    let content = fs::read_to_string(&manifest_path)?;
    let manifest: SkillManifest = serde_yaml::from_str(&content)?;

    // Validate required fields
    if manifest.skill.is_empty() {
        return Err(SkillsError::ManifestMissingField("skill".into()));
    }
    if manifest.version.is_empty() {
        return Err(SkillsError::ManifestMissingField("version".into()));
    }
    if manifest.core_version.is_empty() {
        return Err(SkillsError::ManifestMissingField("core_version".into()));
    }

    // Validate paths don't escape project root
    let all_paths = manifest.adds.iter().chain(manifest.modifies.iter());
    for p in all_paths {
        if p.contains("..") || Path::new(p).is_absolute() {
            return Err(SkillsError::ManifestInvalidPath(p.clone()));
        }
    }

    Ok(manifest)
}

/// Check core version compatibility.
pub fn check_core_version(
    project_root: &Path,
    manifest: &SkillManifest,
) -> Result<Option<String>> {
    let state = read_state(project_root)?;
    let cmp = compare_semver(&manifest.core_version, &state.core_version);
    if cmp > 0 {
        Ok(Some(format!(
            "Skill targets core {} but current core is {}. The merge might still work but there's a compatibility risk.",
            manifest.core_version, state.core_version
        )))
    } else {
        Ok(None)
    }
}

/// Check that all dependencies are satisfied.
pub fn check_dependencies(
    project_root: &Path,
    manifest: &SkillManifest,
) -> Result<Vec<String>> {
    let applied = get_applied_skills(project_root)?;
    let applied_names: BTreeSet<_> = applied.iter().map(|s| s.name.as_str()).collect();
    let missing: Vec<String> = manifest
        .depends
        .iter()
        .filter(|dep| !applied_names.contains(dep.as_str()))
        .cloned()
        .collect();
    Ok(missing)
}

/// Check skills system version compatibility.
pub fn check_system_version(manifest: &SkillManifest) -> std::result::Result<(), String> {
    if let Some(ref min_version) = manifest.min_skills_system_version {
        if compare_semver(min_version, SKILLS_SCHEMA_VERSION) > 0 {
            return Err(format!(
                "Skill requires skills system version {} but current is {}. Update your skills engine.",
                min_version, SKILLS_SCHEMA_VERSION
            ));
        }
    }
    Ok(())
}

/// Check for conflicting skills.
pub fn check_conflicts(
    project_root: &Path,
    manifest: &SkillManifest,
) -> Result<Vec<String>> {
    let applied = get_applied_skills(project_root)?;
    let applied_names: BTreeSet<_> = applied.iter().map(|s| s.name.as_str()).collect();
    let conflicting: Vec<String> = manifest
        .conflicts
        .iter()
        .filter(|c| applied_names.contains(c.as_str()))
        .cloned()
        .collect();
    Ok(conflicting)
}
