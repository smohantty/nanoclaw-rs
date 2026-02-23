# Skill Engine Architecture

## Overview

The skill engine is a deterministic source-code transformation system. Skills are not plugins, not configuration files, and not runtime hooks — they are **versioned patches** that compose via git three-way merge against a shared base snapshot.

The engine has one job: given a project and a set of skill packages, produce the correctly merged result. Everything is synchronous, text-based, and shells out to `git` for merge operations.

```
Skill Package A ──┐
                   ├──→ [Skill Engine] ──→ Merged Project
Skill Package B ──┘         ↑
                        shared base
                      (.nanoclaw/base/)
```

## Core Concepts

### Shared Base

`.nanoclaw/base/` holds a clean copy of the project before any skills were applied. This is the single common ancestor for all three-way merges. It is created during `init` and only changes during core updates or rebase.

When skill A modifies `src/main.rs`, the engine runs:
```
git merge-file <current> <base> <skill_modified>
```

Where:
- `current` = the project's `src/main.rs` (may already have skill B's changes)
- `base` = `.nanoclaw/base/src/main.rs` (the original, unmodified version)
- `skill_modified` = the skill package's `modify/src/main.rs` (base + skill A's changes)

Git's three-way merge algorithm finds the diff between base and skill, then applies that diff to current. If current also changed the same lines, it's a conflict.

### Two Types of Changes

**Code files (three-way merge):** Source code where skills weave in logic. Skills carry the **full modified file** (base + their changes), not a patch or diff. This makes `git merge-file` straightforward and the skill auditable — you can read exactly what the file will look like.

**Structured data (deterministic operations):** Files like `package.json`, `.env.example`, `docker-compose.yml`. Instead of merging text, the engine parses the format and applies changes programmatically:
- npm dependencies: semver-aware merge (same major → take higher)
- env vars: append if not already present
- docker-compose services: add new services, check port collisions

### State Tracking

`.nanoclaw/state.yaml` is the source of truth:

```yaml
skills_system_version: "0.1.0"
core_version: "0.1.0"
applied_skills:
  - name: add-logging
    version: "1.0.0"
    applied_at: "2024-01-15T10:30:00Z"
    file_hashes:
      src/main.rs: "a1b2c3..."
      src/logging.rs: "d4e5f6..."
  - name: add-metrics
    version: "1.0.0"
    applied_at: "2024-01-15T10:31:00Z"
    file_hashes:
      src/main.rs: "g7h8i9..."
      src/metrics.rs: "j0k1l2..."
```

File hashes enable:
- **Drift detection**: compare current file hash to recorded hash → instant detection of manual edits
- **Deterministic replay**: given state.yaml + skill packages, reproduce the exact installation
- **Resolution cache validation**: cached resolutions only apply if input hashes match exactly

## The Three-Level Conflict Resolution Model

Every merge operation follows this escalation:

```
Level 1: Git merge-file
    ↓ (conflict)
Level 2: Resolution cache + git rerere
    ↓ (no cached resolution)
Level 3: Manual/AI escalation
```

### Level 1: Git merge-file

`git merge-file` is a standalone three-way merge that doesn't require a git repository. It takes three files (current, base, skill), computes the diffs, and produces the merged result. Exit code 0 = clean merge, positive N = N conflict regions.

Most skill combinations merge cleanly because skills typically modify different functions, different files, or different sections of the same file.

### Level 2: Resolution cache + git rerere

When a conflict occurs, the engine checks two caches:

1. **Shipped resolutions** (`.claude/resolutions/`): Pre-computed, tested resolutions distributed with skill packages. If skill A + skill B conflict on `src/main.rs`, the maintainer resolves it once and ships the resolution. All users get automatic resolution.

2. **Project resolutions** (`.nanoclaw/resolutions/`): Resolutions recorded locally from previous conflict resolutions.

Both caches use **hash enforcement**: a cached resolution only applies if the SHA-256 hashes of all three inputs (base, current, skill) match exactly. This prevents false-positive resolutions when files have changed.

The engine also integrates with `git rerere` (reuse recorded resolution), which caches conflict/resolution pairs in `.git/rr-cache/`. The rerere adapter bridges `git merge-file` (which doesn't create index entries) with `git rerere` (which requires them) by:
1. Hashing the three file versions into git object storage
2. Creating unmerged index entries at stages 1/2/3
3. Writing MERGE_HEAD and MERGE_MSG
4. Running `git rerere` to check for a cached resolution

### Level 3: Manual/AI escalation

If neither cache resolves the conflict, the engine leaves conflict markers in the file and returns the conflict to the caller. In the full NanoClaw system, Claude Code reads the skill's intent files and resolves the conflict, then records the resolution for future use.

## Safety Guarantees

### RAII Backup Guard

Before any operation, all affected files are backed up to `.nanoclaw/backup/`. The `BackupGuard` struct implements `Drop`:

```rust
impl Drop for BackupGuard {
    fn drop(&mut self) {
        if self.committed {
            // Success — delete the backup
            clear_backup(&self.project_root);
        } else {
            // Failure or panic — auto-restore
            restore_backup(&self.project_root);
            clear_backup(&self.project_root);
        }
    }
}
```

This means:
- If the apply flow succeeds → `guard.commit()` → backup is deleted
- If the apply flow errors → guard drops without commit → files restored
- If the process panics → guard drops without commit → files restored
- No forgotten `finally` blocks, no cleanup code to forget

### RAII Lock Guard

The `LockGuard` struct uses `OpenOptions::create_new(true)` for atomic lock creation and `Drop` for automatic release:

```rust
impl Drop for LockGuard {
    fn drop(&mut self) {
        // Only releases if we own the lock (PID check)
        release_lock_at(&self.lock_path, self.pid);
    }
}
```

The lock file contains JSON with PID and timestamp for staleness detection (5-minute timeout) and process liveness checking (`kill(pid, 0)`).

### Tombstone Files

When backing up a file that doesn't exist yet (a file that will be created by the skill), the backup system creates a `.tombstone` marker. On restore, tombstone files cause the corresponding project file to be deleted — reverting the "file was added" operation.

## Data Flow

### Skill Package Structure

```
my-skill/
├── manifest.yaml       # Metadata: name, version, file lists, deps, structured ops
├── SKILL.md            # Human-readable description
├── add/                # New files (copied verbatim)
│   └── src/module.rs
└── modify/             # Full modified files (used as "theirs" in merge)
    └── src/main.rs     # = base + this skill's changes
```

The `modify/` directory contains **complete files**, not diffs. This is deliberate:
- Auditable: read the file to see exactly what the skill does
- Predictable: `git merge-file` behavior is well-understood
- No patch format issues: no fuzz factor, no context size problems

### .nanoclaw/ Directory

```
.nanoclaw/
├── state.yaml          # Applied skills, file hashes, metadata
├── base/               # Clean project snapshot (common ancestor)
│   └── src/main.rs
├── backup/             # Pre-operation file copies (deleted on success)
├── resolutions/        # Cached conflict resolutions (per skill combination)
│   └── skill-a+skill-b/
│       ├── meta.yaml
│       ├── src/main.rs.preimage
│       ├── src/main.rs.preimage.hash
│       └── src/main.rs.resolution
└── lock                # Lock file (PID + timestamp JSON)
```

## Module Responsibilities

| Module | Responsibility |
|--------|---------------|
| `apply.rs` | Orchestrates the full apply flow (pre-flight → backup → merge → structured → test → state) |
| `merge.rs` | Wraps `git merge-file`, implements the rerere adapter, cleans up merge state |
| `state.rs` | Reads/writes `state.yaml` atomically, computes SHA-256 hashes, semver comparison |
| `manifest.rs` | Parses and validates `manifest.yaml`, checks dependencies/conflicts/versions |
| `lock.rs` | Atomic lock acquisition with RAII release, staleness detection |
| `backup.rs` | File backup/restore with RAII guard and tombstone support |
| `structured.rs` | Deterministic merge of npm deps, env vars, docker-compose services |
| `cache.rs` | Resolution cache: find, load (with hash verification), save, clear |
| `file_ops.rs` | Safe file operations (rename/delete/move) with path traversal protection |
| `replay.rs` | Reset to base → re-apply skills in order → batch structured ops |
| `uninstall.rs` | Remove skill from state → replay remaining skills |
| `init.rs` | Create `.nanoclaw/` structure, snapshot base, create initial state |
