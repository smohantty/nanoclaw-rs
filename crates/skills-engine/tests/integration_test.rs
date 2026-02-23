use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use nanoclaw_skills_engine::apply::apply_skill;
use nanoclaw_skills_engine::backup::{clear_backup, create_backup, restore_backup};
use nanoclaw_skills_engine::constants::*;
use nanoclaw_skills_engine::init::init_nanoclaw_dir;
use nanoclaw_skills_engine::lock::{acquire_lock, is_locked};
use nanoclaw_skills_engine::manifest::read_manifest;
use nanoclaw_skills_engine::merge::merge_file;
use nanoclaw_skills_engine::state::{compute_file_hash, read_state, write_state};
use nanoclaw_skills_engine::structured::{are_ranges_compatible, merge_env_additions, merge_npm_dependencies};

/// Helper to create a minimal git repo for testing
fn setup_git_repo(dir: &Path) {
    Command::new("git")
        .args(["init"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@test.com"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test"])
        .current_dir(dir)
        .output()
        .unwrap();
}

fn git_add_and_commit(dir: &Path, message: &str) {
    Command::new("git")
        .args(["add", "-A"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", message, "--allow-empty"])
        .current_dir(dir)
        .output()
        .unwrap();
}

/// Create a minimal skill package for testing
fn create_test_skill(
    skill_dir: &Path,
    skill_name: &str,
    adds: &[&str],
    modifies: &[&str],
    add_contents: &[(&str, &str)],
    modify_contents: &[(&str, &str)],
) {
    fs::create_dir_all(skill_dir).unwrap();

    // manifest.yaml
    let manifest = format!(
        r#"skill: {}
version: "1.0.0"
description: Test skill
core_version: "0.1.0"
adds: [{}]
modifies: [{}]
conflicts: []
depends: []
"#,
        skill_name,
        adds.iter()
            .map(|a| format!("\"{}\"", a))
            .collect::<Vec<_>>()
            .join(", "),
        modifies
            .iter()
            .map(|m| format!("\"{}\"", m))
            .collect::<Vec<_>>()
            .join(", "),
    );
    fs::write(skill_dir.join("manifest.yaml"), manifest).unwrap();

    // add/ directory
    for (rel_path, content) in add_contents {
        let path = skill_dir.join("add").join(rel_path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
    }

    // modify/ directory
    for (rel_path, content) in modify_contents {
        let path = skill_dir.join("modify").join(rel_path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
    }
}

// ============================================================
// Test: Init and state management
// ============================================================

#[test]
fn test_init_creates_structure() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Create a minimal project
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "test", "version": "0.1.0"}"#,
    )
    .unwrap();

    init_nanoclaw_dir(root).unwrap();

    // Verify structure
    assert!(root.join(NANOCLAW_DIR).exists());
    assert!(root.join(BASE_DIR).exists());
    assert!(root.join(NANOCLAW_DIR).join(STATE_FILE).exists());

    // Verify state
    let state = read_state(root).unwrap();
    assert_eq!(state.skills_system_version, "0.1.0");
    assert_eq!(state.core_version, "0.1.0");
    assert!(state.applied_skills.is_empty());

    // Verify base snapshot
    assert!(root.join(BASE_DIR).join("src/main.rs").exists());
    assert!(root.join(BASE_DIR).join("package.json").exists());
}

// ============================================================
// Test: Three-way merge
// ============================================================

#[test]
fn test_clean_three_way_merge() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Base file
    let base = root.join("base.rs");
    fs::write(
        &base,
        "fn main() {\n    println!(\"hello\");\n}\n",
    )
    .unwrap();

    // Current: added a line at the top
    let current = root.join("current.rs");
    fs::write(
        &current,
        "// current change\nfn main() {\n    println!(\"hello\");\n}\n",
    )
    .unwrap();

    // Skill: added a line at the bottom
    let skill = root.join("skill.rs");
    fs::write(
        &skill,
        "fn main() {\n    println!(\"hello\");\n}\n// skill addition\n",
    )
    .unwrap();

    let result = merge_file(&current, &base, &skill).unwrap();
    assert!(result.clean);
    assert_eq!(result.exit_code, 0);

    // Verify merged content has both changes
    let merged = fs::read_to_string(&current).unwrap();
    assert!(merged.contains("// current change"));
    assert!(merged.contains("// skill addition"));
}

#[test]
fn test_conflict_detection() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Base file
    let base = root.join("base.rs");
    fs::write(&base, "fn main() {\n    println!(\"hello\");\n}\n").unwrap();

    // Current: changed the println
    let current = root.join("current.rs");
    fs::write(
        &current,
        "fn main() {\n    println!(\"current version\");\n}\n",
    )
    .unwrap();

    // Skill: also changed the println
    let skill = root.join("skill.rs");
    fs::write(
        &skill,
        "fn main() {\n    println!(\"skill version\");\n}\n",
    )
    .unwrap();

    let result = merge_file(&current, &base, &skill).unwrap();
    assert!(!result.clean);
    assert!(result.exit_code > 0);

    // Verify conflict markers
    let content = fs::read_to_string(&current).unwrap();
    assert!(content.contains("<<<<<<<"));
    assert!(content.contains(">>>>>>>"));
}

// ============================================================
// Test: Locking
// ============================================================

#[test]
fn test_lock_acquire_release() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join(NANOCLAW_DIR)).unwrap();

    assert!(!is_locked(root));

    {
        let _lock = acquire_lock(root).unwrap();
        assert!(is_locked(root));
    }
    // Lock released on drop
    assert!(!is_locked(root));
}

#[test]
fn test_lock_prevents_double_acquire() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join(NANOCLAW_DIR)).unwrap();

    let _lock = acquire_lock(root).unwrap();

    // Second acquire should fail
    let result = acquire_lock(root);
    assert!(result.is_err());
}

// ============================================================
// Test: Backup and restore
// ============================================================

#[test]
fn test_backup_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Create a file
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/test.rs"), "original content").unwrap();

    // Backup
    create_backup(root, &[root.join("src/test.rs")]).unwrap();

    // Modify the file
    fs::write(root.join("src/test.rs"), "modified content").unwrap();
    assert_eq!(
        fs::read_to_string(root.join("src/test.rs")).unwrap(),
        "modified content"
    );

    // Restore
    restore_backup(root).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("src/test.rs")).unwrap(),
        "original content"
    );

    clear_backup(root).unwrap();
}

#[test]
fn test_backup_tombstone() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Backup a non-existent file (creates tombstone)
    create_backup(root, &[root.join("new_file.rs")]).unwrap();

    // Create the file
    fs::write(root.join("new_file.rs"), "new content").unwrap();
    assert!(root.join("new_file.rs").exists());

    // Restore should delete the file (tombstone)
    restore_backup(root).unwrap();
    assert!(!root.join("new_file.rs").exists());

    clear_backup(root).unwrap();
}

// ============================================================
// Test: Manifest validation
// ============================================================

#[test]
fn test_manifest_read_valid() {
    let tmp = tempfile::tempdir().unwrap();
    let skill_dir = tmp.path();

    fs::write(
        skill_dir.join("manifest.yaml"),
        r#"
skill: test-skill
version: "1.0.0"
core_version: "0.1.0"
adds: ["src/new.rs"]
modifies: ["src/main.rs"]
"#,
    )
    .unwrap();

    let manifest = read_manifest(skill_dir).unwrap();
    assert_eq!(manifest.skill, "test-skill");
    assert_eq!(manifest.version, "1.0.0");
    assert_eq!(manifest.adds, vec!["src/new.rs"]);
    assert_eq!(manifest.modifies, vec!["src/main.rs"]);
}

#[test]
fn test_manifest_rejects_path_traversal() {
    let tmp = tempfile::tempdir().unwrap();
    let skill_dir = tmp.path();

    fs::write(
        skill_dir.join("manifest.yaml"),
        r#"
skill: evil-skill
version: "1.0.0"
core_version: "0.1.0"
adds: ["../../../etc/passwd"]
modifies: []
"#,
    )
    .unwrap();

    let result = read_manifest(skill_dir);
    assert!(result.is_err());
}

// ============================================================
// Test: Structured operations
// ============================================================

#[test]
fn test_npm_dependency_merge() {
    let tmp = tempfile::tempdir().unwrap();
    let pkg_path = tmp.path().join("package.json");

    fs::write(
        &pkg_path,
        r#"{
  "name": "test",
  "dependencies": {
    "express": "^4.18.0"
  }
}"#,
    )
    .unwrap();

    let mut new_deps = BTreeMap::new();
    new_deps.insert("axios".to_string(), "^1.6.0".to_string());
    new_deps.insert("express".to_string(), "^4.19.0".to_string());

    merge_npm_dependencies(&pkg_path, &new_deps).unwrap();

    let content: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&pkg_path).unwrap()).unwrap();
    let deps = content["dependencies"].as_object().unwrap();

    assert_eq!(deps["axios"].as_str().unwrap(), "^1.6.0");
    // Should take higher version
    assert_eq!(deps["express"].as_str().unwrap(), "^4.19.0");
}

#[test]
fn test_env_additions() {
    let tmp = tempfile::tempdir().unwrap();
    let env_path = tmp.path().join(".env.example");

    fs::write(&env_path, "PORT=3000\nDATABASE_URL=\n").unwrap();

    merge_env_additions(
        &env_path,
        &["API_KEY".to_string(), "PORT".to_string()],
    )
    .unwrap();

    let content = fs::read_to_string(&env_path).unwrap();
    // PORT already exists, should not be added again
    assert_eq!(content.matches("PORT").count(), 1);
    // API_KEY should be added
    assert!(content.contains("API_KEY="));
}

// ============================================================
// Test: File hash
// ============================================================

#[test]
fn test_file_hash_deterministic() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("test.txt");

    fs::write(&file, "deterministic content").unwrap();
    let hash1 = compute_file_hash(&file).unwrap();
    let hash2 = compute_file_hash(&file).unwrap();

    assert_eq!(hash1, hash2);
    assert_eq!(hash1.len(), 64); // SHA-256 hex length
}

// ============================================================
// Test: Semver range compatibility
// ============================================================

#[test]
fn test_semver_ranges() {
    let (ok, resolved) = are_ranges_compatible("^1.2.3", "^1.5.0");
    assert!(ok);
    assert_eq!(resolved, "^1.5.0");

    let (ok, _) = are_ranges_compatible("^1.2.3", "^2.0.0");
    assert!(!ok);

    let (ok, resolved) = are_ranges_compatible("~1.2.3", "~1.2.5");
    assert!(ok);
    assert_eq!(resolved, "~1.2.5");

    let (ok, _) = are_ranges_compatible("~1.2.3", "~1.3.0");
    assert!(!ok);
}

// ============================================================
// Test: Full apply flow
// ============================================================

#[test]
fn test_apply_skill_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Set up project
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {\n    println!(\"hello\");\n}\n").unwrap();
    fs::write(root.join("package.json"), r#"{"name":"test","version":"0.1.0"}"#).unwrap();

    // Init git repo (needed for merge operations)
    setup_git_repo(root);
    git_add_and_commit(root, "initial");

    // Init nanoclaw
    init_nanoclaw_dir(root).unwrap();
    git_add_and_commit(root, "init nanoclaw");

    // Create a skill that adds a file and modifies main.rs
    let skill_dir = tmp.path().join("skill-pkg");
    create_test_skill(
        &skill_dir,
        "test-skill",
        &["src/helper.rs"],
        &["src/main.rs"],
        &[("src/helper.rs", "pub fn helper() -> i32 { 42 }\n")],
        &[(
            "src/main.rs",
            "mod helper;\n\nfn main() {\n    println!(\"hello\");\n    println!(\"helper: {}\", helper::helper());\n}\n",
        )],
    );

    let result = apply_skill(&skill_dir, root).unwrap();
    assert!(result.success, "Apply failed: {:?}", result.error);
    assert_eq!(result.skill, "test-skill");

    // Verify files
    assert!(root.join("src/helper.rs").exists());
    let main_content = fs::read_to_string(root.join("src/main.rs")).unwrap();
    assert!(main_content.contains("mod helper"));
    assert!(main_content.contains("helper::helper()"));

    // Verify state
    let state = read_state(root).unwrap();
    assert_eq!(state.applied_skills.len(), 1);
    assert_eq!(state.applied_skills[0].name, "test-skill");
}

// ============================================================
// Test: Apply two skills to the same file (clean merge)
// ============================================================

#[test]
fn test_apply_two_skills_clean_merge() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // Base main.rs with enough spacing for non-conflicting edits
    let base_main = "fn main() {\n    // start\n    println!(\"hello\");\n    // middle\n    println!(\"world\");\n    // end\n}\n";

    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), base_main).unwrap();
    fs::write(root.join("package.json"), r#"{"name":"test","version":"0.1.0"}"#).unwrap();

    setup_git_repo(root);
    git_add_and_commit(root, "initial");
    init_nanoclaw_dir(root).unwrap();
    git_add_and_commit(root, "init nanoclaw");

    // Skill A: modifies the start section
    let skill_a = tmp.path().join("skill-a");
    create_test_skill(
        &skill_a,
        "skill-a",
        &[],
        &["src/main.rs"],
        &[],
        &[(
            "src/main.rs",
            "fn main() {\n    // start — skill A was here\n    println!(\"hello\");\n    // middle\n    println!(\"world\");\n    // end\n}\n",
        )],
    );

    // Skill B: modifies the end section
    let skill_b = tmp.path().join("skill-b");
    create_test_skill(
        &skill_b,
        "skill-b",
        &[],
        &["src/main.rs"],
        &[],
        &[(
            "src/main.rs",
            "fn main() {\n    // start\n    println!(\"hello\");\n    // middle\n    println!(\"world\");\n    // end — skill B was here\n}\n",
        )],
    );

    // Apply A
    let result_a = apply_skill(&skill_a, root).unwrap();
    assert!(result_a.success, "Skill A failed: {:?}", result_a.error);

    // Apply B — should cleanly merge with A's changes
    let result_b = apply_skill(&skill_b, root).unwrap();
    assert!(result_b.success, "Skill B failed: {:?}", result_b.error);

    // Verify merged content has both changes
    let merged = fs::read_to_string(root.join("src/main.rs")).unwrap();
    assert!(
        merged.contains("skill A was here"),
        "Missing skill A changes"
    );
    assert!(
        merged.contains("skill B was here"),
        "Missing skill B changes"
    );

    // Verify state
    let state = read_state(root).unwrap();
    assert_eq!(state.applied_skills.len(), 2);
}

// ============================================================
// Test: Drift detection
// ============================================================

#[test]
fn test_drift_detection() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("package.json"), r#"{"name":"test","version":"0.1.0"}"#).unwrap();

    setup_git_repo(root);
    git_add_and_commit(root, "initial");
    init_nanoclaw_dir(root).unwrap();
    git_add_and_commit(root, "init nanoclaw");

    // Apply a skill
    let skill_dir = tmp.path().join("skill-pkg");
    create_test_skill(
        &skill_dir,
        "drift-skill",
        &["src/new.rs"],
        &[],
        &[("src/new.rs", "// new file\n")],
        &[],
    );

    let result = apply_skill(&skill_dir, root).unwrap();
    assert!(result.success);

    // Manually modify a tracked file (simulate drift)
    let state = read_state(root).unwrap();
    let skill = &state.applied_skills[0];
    for (file_path, original_hash) in &skill.file_hashes {
        let abs_path = root.join(file_path);
        if abs_path.exists() {
            // Modify the file
            let mut content = fs::read_to_string(&abs_path).unwrap();
            content.push_str("// user edit\n");
            fs::write(&abs_path, &content).unwrap();

            // Verify hash changed
            let new_hash = compute_file_hash(&abs_path).unwrap();
            assert_ne!(&new_hash, original_hash, "Hash should differ after edit");
        }
    }
}

// ============================================================
// Test: State read/write roundtrip
// ============================================================

#[test]
fn test_state_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join(NANOCLAW_DIR)).unwrap();

    let state = nanoclaw_skills_engine::SkillState {
        skills_system_version: "0.1.0".to_string(),
        core_version: "1.2.3".to_string(),
        applied_skills: vec![nanoclaw_skills_engine::AppliedSkill {
            name: "test-skill".to_string(),
            version: "1.0.0".to_string(),
            applied_at: "2024-01-01T00:00:00Z".to_string(),
            file_hashes: {
                let mut m = BTreeMap::new();
                m.insert("src/main.rs".to_string(), "abc123".to_string());
                m
            },
            structured_outcomes: None,
            custom_patch: None,
            custom_patch_description: None,
        }],
        custom_modifications: None,
        path_remap: None,
        rebased_at: None,
    };

    write_state(root, &state).unwrap();
    let loaded = read_state(root).unwrap();

    assert_eq!(loaded.core_version, "1.2.3");
    assert_eq!(loaded.applied_skills.len(), 1);
    assert_eq!(loaded.applied_skills[0].name, "test-skill");
}

// ============================================================
// Test: BackupGuard RAII
// ============================================================

#[test]
fn test_backup_guard_auto_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/test.rs"), "original").unwrap();

    {
        let _guard = nanoclaw_skills_engine::backup::BackupGuard::new(
            root,
            &[root.join("src/test.rs")],
        )
        .unwrap();

        // Modify file
        fs::write(root.join("src/test.rs"), "modified").unwrap();

        // Guard dropped without commit — should auto-restore
    }

    assert_eq!(
        fs::read_to_string(root.join("src/test.rs")).unwrap(),
        "original"
    );
}

#[test]
fn test_backup_guard_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/test.rs"), "original").unwrap();

    {
        let mut guard = nanoclaw_skills_engine::backup::BackupGuard::new(
            root,
            &[root.join("src/test.rs")],
        )
        .unwrap();

        fs::write(root.join("src/test.rs"), "modified").unwrap();
        guard.commit();
    }

    // Committed — should keep the modification
    assert_eq!(
        fs::read_to_string(root.join("src/test.rs")).unwrap(),
        "modified"
    );
}
