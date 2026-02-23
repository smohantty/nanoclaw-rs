# NanoClaw Skill Engine (Rust)

Rust port of NanoClaw's skill engine. Standalone CLI tool for deterministic, git-based skill composition.

## Quick Context

This is the **skill engine only** — applies, composes, replays, and uninstalls skills using git three-way merge. No messaging channel, no orchestrator, no agent layer. The TypeScript original is at `../nanoclaw/skills-engine/`.

## Key Files

| File | Purpose |
|------|---------|
| `crates/skills-engine/src/apply.rs` | Full apply flow: pre-flight → backup → merge → structured → test → state |
| `crates/skills-engine/src/merge.rs` | git merge-file, rerere adapter, merge state cleanup |
| `crates/skills-engine/src/replay.rs` | Deterministic replay from state.yaml, find_skill_dir |
| `crates/skills-engine/src/uninstall.rs` | Uninstall via replay-without |
| `crates/skills-engine/src/state.rs` | state.yaml read/write, SHA-256 hashing, semver comparison |
| `crates/skills-engine/src/manifest.rs` | manifest.yaml parsing and validation |
| `crates/skills-engine/src/lock.rs` | RAII LockGuard with auto-release on Drop |
| `crates/skills-engine/src/backup.rs` | RAII BackupGuard with auto-restore on Drop |
| `crates/skills-engine/src/structured.rs` | npm deps, env vars, docker-compose merging |
| `crates/skills-engine/src/cache.rs` | Resolution cache: load/save/clear, rerere hash management |
| `crates/skills-engine/src/file_ops.rs` | File operations (rename/delete/move) with path safety |
| `crates/skills-engine/src/init.rs` | Initialize .nanoclaw/ directory and base snapshot |
| `crates/skills-engine/src/types.rs` | All data structures (serde derives) |
| `crates/skills-engine/src/constants.rs` | Paths, schema version, base includes/excludes |
| `crates/skills-engine/src/error.rs` | Error types (thiserror) |
| `crates/cli/src/main.rs` | CLI binary: init, apply, status, uninstall, replay |
| `crates/skills-engine/tests/integration_test.rs` | 19 integration tests |

## Development

```bash
cargo build                 # Debug build
cargo build --release       # Release build (output: target/release/nanoclaw-skills)
cargo test                  # Run all 24 tests
cargo test -- --nocapture   # With stdout output
```

## Architecture

The apply flow (the core operation):

1. Read manifest, validate, check dependencies/conflicts
2. Acquire lock (RAII — auto-releases on drop)
3. Create backup (RAII — auto-restores if not committed)
4. Execute file operations (rename/delete/move)
5. Copy new files from skill's `add/` directory
6. Three-way merge modified files: `git merge-file current base skill`
7. On conflict: try resolution cache → try git rerere → mark unresolved
8. Apply structured operations (npm deps, env vars, docker-compose)
9. Run post-apply commands and test command
10. Update state.yaml with file hashes
11. Commit backup (or auto-restore on error)
12. Release lock

## TypeScript Parity

Ported from these TypeScript files (in `../nanoclaw/skills-engine/`):
- `types.ts` → `types.rs`
- `constants.ts` → `constants.rs`
- `state.ts` → `state.rs`
- `manifest.ts` → `manifest.rs`
- `lock.ts` → `lock.rs`
- `backup.ts` → `backup.rs`
- `merge.ts` → `merge.rs`
- `structured.ts` → `structured.rs`
- `resolution-cache.ts` → `cache.rs`
- `apply.ts` → `apply.rs`
- `replay.ts` → `replay.rs`
- `uninstall.ts` → `uninstall.rs`
- `init.ts` → `init.rs`
- `file-ops.ts` → `file_ops.rs`

Not ported (out of scope for POC): `update.ts`, `rebase.ts`, `customize.ts`, `path-remap.ts`, `migrate.ts`.
