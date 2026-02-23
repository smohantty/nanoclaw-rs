# The Apply Flow: Step by Step

This document walks through exactly what happens when you run `nanoclaw-skills apply <skill-dir>`, from the first line to the last.

## Overview

```
User runs: nanoclaw-skills apply ./skills/add-logging

  1. Parse manifest.yaml
  2. Pre-flight checks (versions, deps, conflicts, drift)
  3. Acquire lock
  4. Create backup (RAII guard)
  5. Execute file operations
  6. Copy new files from add/
  7. Three-way merge modified files
  8. Apply structured operations
  9. Run post-apply commands
  10. Update state.yaml
  11. Run test command
  12. Commit backup (or auto-restore on error)
  13. Release lock (automatic via Drop)
```

## Step 1: Parse Manifest

The engine reads `manifest.yaml` from the skill directory and validates:

```yaml
skill: add-logging        # Required: unique skill identifier
version: "1.0.0"          # Required: semver version
core_version: "0.1.0"     # Required: minimum core version
adds:                      # Files this skill adds (new files)
  - src/logging.rs
modifies:                  # Files this skill modifies (three-way merge)
  - src/main.rs
depends: []                # Skills that must be applied first
conflicts: []              # Skills that can't coexist
```

Validation checks:
- Required fields present (`skill`, `version`, `core_version`, `adds`, `modifies`)
- All paths are relative and don't contain `..`
- No absolute paths

If validation fails, the engine returns an error immediately without modifying anything.

## Step 2: Pre-flight Checks

**System version check:** If the manifest specifies `min_skills_system_version`, verify the engine is new enough. Prevents old engines from mangling new skill formats.

**Core version check:** Compare `manifest.core_version` against `state.yaml`'s `core_version`. If the skill targets a newer core, warn but don't block — the merge might still work.

**Dependency check:** For each skill in `manifest.depends`, verify it exists in `state.yaml.applied_skills`. If any dependency is missing, return an error listing what's needed.

**Conflict check:** For each skill in `manifest.conflicts`, check if it's in `state.yaml.applied_skills`. If a conflicting skill is applied, return an error.

**Drift detection:** For each file in `manifest.modifies`, compute the SHA-256 hash of the current project file and compare it to the hash in `.nanoclaw/base/`. If they differ, the file has been modified outside the skill engine (manual edits, another tool, etc.). The engine warns but proceeds — three-way merge handles this correctly.

## Step 3: Acquire Lock

```rust
let _lock = acquire_lock(project_root)?;
```

Creates `.nanoclaw/lock` atomically using `OpenOptions::create_new(true)`. The lock file contains:

```json
{"pid": 12345, "timestamp": 1706000000000}
```

If the lock file already exists:
1. Read the existing lock
2. Check if the process is still alive (`kill(pid, 0)`)
3. Check if it's stale (>5 minutes old)
4. If dead or stale, remove and re-acquire
5. If alive and fresh, return `LockHeld` error

The `LockGuard` auto-releases on drop — even on panic.

## Step 4: Create Backup

```rust
let mut backup = BackupGuard::new(project_root, &files_to_backup)?;
```

Backs up every file that could be affected:
- All files in `manifest.modifies`
- All files in `manifest.adds`
- Source files of any `file_ops`
- `package.json`, `package-lock.json`, `.env.example`, `docker-compose.yml`

For each file:
- If it exists → copy to `.nanoclaw/backup/<relative-path>`
- If it doesn't exist → create `.nanoclaw/backup/<relative-path>.tombstone`

The `BackupGuard` auto-restores on drop if not committed.

## Step 5: Execute File Operations

If the manifest declares `file_ops`, execute them in order:

```yaml
file_ops:
  - type: rename
    from: src/old_name.rs
    to: src/new_name.rs
  - type: delete
    path: src/deprecated.rs
  - type: move
    from: src/module.rs
    to: src/modules/module.rs
```

Each operation:
1. Resolves the path against the project root
2. Validates the path doesn't escape the project (no `..` traversal)
3. Checks source exists (for rename/move) and target doesn't exist
4. Executes the operation

File ops run **before** merges so that renamed files can be found at their new locations.

## Step 6: Copy New Files

For each file in `manifest.adds`:

```
skill_dir/add/src/logging.rs  →  project_root/src/logging.rs
```

If the destination already exists, it's overwritten (the backup from step 4 preserves the original). Parent directories are created as needed.

## Step 7: Three-Way Merge

This is the core of the engine. For each file in `manifest.modifies`:

### 7a. Load pre-computed resolutions

Before merging, load any cached resolutions into git's `rr-cache/`:

```rust
load_resolutions(&all_skill_names, project_root, skill_dir);
```

This checks `.claude/resolutions/` (shipped) and `.nanoclaw/resolutions/` (project) for a resolution matching the current skill combination. Resolutions are only loaded if their input hashes match exactly.

### 7b. Prepare the merge

```
current = project_root/src/main.rs       (may have other skills' changes)
base    = .nanoclaw/base/src/main.rs      (original, unmodified)
skill   = skill_dir/modify/src/main.rs    (base + this skill's changes)
```

Special cases:
- If `current` doesn't exist → just copy from `skill` (no merge needed)
- If `base` doesn't exist → use `current` as base (first-time apply)

### 7c. Run git merge-file

```rust
// Copy current to a temp file (merge-file modifies in-place)
let tmp = temp_dir/nanoclaw-merge-{uuid}-{filename}
fs::copy(current, tmp);

let result = merge_file(tmp, base, skill);
```

`git merge-file` exit codes:
- `0` → clean merge, no conflicts
- `N > 0` → N conflict regions (file contains `<<<<<<<` markers)
- Negative → error

### 7d. Handle clean merge

```rust
if result.clean {
    fs::copy(tmp, current);  // Replace project file with merged result
    fs::remove_file(tmp);
    continue;  // Next file
}
```

### 7e. Handle conflict

```rust
// Copy conflict markers to working tree
fs::copy(tmp, current);
fs::remove_file(tmp);

if is_git_repo {
    // Set up rerere adapter
    setup_rerere_adapter(project_root, rel_path, base_content, ours_content, theirs_content);

    // Try auto-resolution via cached rerere
    let resolved = run_rerere(project_root, current_path);

    if resolved {
        // Record the resolution for future use
        git add + git rerere + cleanup_merge_state
        continue;  // Resolved!
    }

    cleanup_merge_state(project_root, rel_path);
}

// Unresolved — add to conflict list
merge_conflicts.push(rel_path);
```

### 7f. If any conflicts remain

```rust
if !merge_conflicts.is_empty() {
    // DON'T restore backup — user needs to resolve conflicts
    // The BackupGuard is intentionally leaked (std::mem::forget)
    return ApplyResult {
        success: false,
        merge_conflicts: Some(merge_conflicts),
        backup_pending: Some(true),
        error: Some("Merge conflicts in: ... Resolve manually"),
    };
}
```

The backup is preserved so the user can either:
- Resolve conflicts manually → call `recordSkillApplication()`
- Abort → call `restoreBackup()` + `clearBackup()`

## Step 8: Structured Operations

If the manifest declares structured operations, apply them:

### npm dependencies

```rust
if let Some(ref npm_deps) = structured.npm_dependencies {
    merge_npm_dependencies(&pkg_path, npm_deps)?;
}
```

For each dependency:
1. Check if it already exists in `dependencies` or `devDependencies`
2. If same version → skip
3. If both use `^` with same major → take the higher version
4. If both use `~` with same major.minor → take the higher version
5. Otherwise → return `DependencyConflict` error

After merging, sort all keys for deterministic output.

### env additions

```rust
merge_env_additions(&env_path, env_additions)?;
```

Parse existing `.env.example`, extract variable names (`^[A-Za-z_][A-Za-z0-9_]*=`), append any new variables that don't already exist under a `# Added by skill` comment.

### docker-compose services

```rust
merge_docker_compose_services(&compose_path, docker_services)?;
```

Parse existing `docker-compose.yml`, check for service name collisions (skip existing), check for host port collisions (error on collision), add new services.

## Step 9: Post-Apply Commands

If `manifest.post_apply` contains shell commands, execute them in order:

```rust
for cmd in &manifest.post_apply {
    Command::new("sh").args(["-c", cmd]).current_dir(project_root).status();
}
```

If any command fails, rollback: delete added files, auto-restore backup, return error.

## Step 10: Update State

Compute SHA-256 hashes for all added and modified files, then record the skill application:

```rust
record_skill_application(
    project_root,
    &manifest.skill,      // "add-logging"
    &manifest.version,    // "1.0.0"
    file_hashes,          // { "src/main.rs": "a1b2c3...", "src/logging.rs": "d4e5f6..." }
    structured_outcomes,  // { npm_dependencies: {...}, test: "cargo test" }
)?;
```

This updates `state.yaml` atomically (write to `.tmp` → `fs::rename`). If the skill was previously applied, it replaces the old entry.

## Step 11: Run Tests

If `manifest.test` is defined, execute it:

```rust
Command::new("sh").args(["-c", test_cmd]).current_dir(project_root).status();
```

If tests fail:
1. Delete added files
2. Remove the skill from `state.yaml`
3. Auto-restore backup (BackupGuard drops without commit)
4. Return error

This ensures a skill is never recorded as applied if its tests don't pass.

## Step 12: Commit and Release

```rust
backup.commit();  // Mark backup as successful → cleanup on drop
// _lock drops here → lock file deleted
```

Return success:

```rust
ApplyResult {
    success: true,
    skill: "add-logging",
    version: "1.0.0",
    untracked_changes: Some(drift_files),  // if any drift was detected
}
```
