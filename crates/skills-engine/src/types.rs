use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Skill manifest parsed from `manifest.yaml` in a skill package.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillManifest {
    pub skill: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub core_version: String,
    pub adds: Vec<String>,
    pub modifies: Vec<String>,
    #[serde(default)]
    pub structured: Option<StructuredOps>,
    #[serde(default)]
    pub file_ops: Vec<FileOperation>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub test: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub min_skills_system_version: Option<String>,
    #[serde(default)]
    pub tested_with: Option<Vec<String>>,
    #[serde(default)]
    pub post_apply: Vec<String>,
}

/// Structured (deterministic) operations that don't use three-way merge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredOps {
    #[serde(default)]
    pub npm_dependencies: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub env_additions: Option<Vec<String>>,
    #[serde(default)]
    pub docker_compose_services: Option<BTreeMap<String, serde_yaml::Value>>,
}

/// Persistent skill-engine state stored in `.nanoclaw/state.yaml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillState {
    pub skills_system_version: String,
    pub core_version: String,
    pub applied_skills: Vec<AppliedSkill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_modifications: Option<Vec<CustomModification>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_remap: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebased_at: Option<String>,
}

/// A skill that has been applied to the project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedSkill {
    pub name: String,
    pub version: String,
    pub applied_at: String,
    pub file_hashes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_outcomes: Option<serde_yaml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_patch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_patch_description: Option<String>,
}

/// Result of applying a skill.
#[derive(Debug, Clone)]
pub struct ApplyResult {
    pub success: bool,
    pub skill: String,
    pub version: String,
    pub merge_conflicts: Option<Vec<String>>,
    pub backup_pending: Option<bool>,
    pub untracked_changes: Option<Vec<String>>,
    pub error: Option<String>,
}

/// Result of a git merge-file operation.
#[derive(Debug, Clone)]
pub struct MergeResult {
    pub clean: bool,
    pub exit_code: i32,
}

/// A file operation from a manifest (rename, delete, move).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileOperation {
    #[serde(rename = "type")]
    pub op_type: FileOpType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum FileOpType {
    Rename,
    Delete,
    Move,
}

/// Result of executing file operations.
#[derive(Debug, Clone)]
pub struct FileOpsResult {
    pub success: bool,
    pub executed: Vec<FileOperation>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

/// A custom modification tracked in state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomModification {
    pub description: String,
    pub applied_at: String,
    pub files_modified: Vec<String>,
    pub patch_file: String,
}

/// Input hashes for resolution cache verification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileInputHashes {
    pub base: String,
    pub current: String,
    pub skill: String,
}

/// Metadata for a cached conflict resolution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolutionMeta {
    pub skills: Vec<String>,
    pub apply_order: Vec<String>,
    pub core_version: String,
    pub resolved_at: String,
    pub tested: bool,
    pub test_passed: bool,
    pub resolution_source: String,
    #[serde(default)]
    pub input_hashes: BTreeMap<String, String>,
    #[serde(default)]
    pub output_hash: String,
    #[serde(default)]
    pub file_hashes: BTreeMap<String, FileInputHashes>,
}

/// Result of uninstalling a skill.
#[derive(Debug, Clone)]
pub struct UninstallResult {
    pub success: bool,
    pub skill: String,
    pub custom_patch_warning: Option<String>,
    pub replay_results: Option<BTreeMap<String, bool>>,
    pub error: Option<String>,
}

/// Result of replaying skills.
#[derive(Debug, Clone)]
pub struct ReplayResult {
    pub success: bool,
    pub per_skill: BTreeMap<String, PerSkillResult>,
    pub merge_conflicts: Option<Vec<String>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PerSkillResult {
    pub success: bool,
    pub error: Option<String>,
}
