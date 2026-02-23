# NanoClaw Skill Engine → Rust POC: Feasibility Study & Implementation Plan

## Context

Port NanoClaw's unique skill engine to Rust as a standalone CLI tool. The goal is to prove that the deterministic, git-based skill composition system works in a low-level language and can be showcased as a novel architecture. The POC is skill-engine-only — no messaging channel, no orchestrator, no agent layer yet.

**Target environment constraint:** The target system has **no Node.js runtime**. Only shell scripts (bash), Python, and native binaries are available. This means:
- No `npm install`, no `package.json` merging, no JS/TS execution
- Skill test commands must use shell scripts or Python
- Structured operations are retargeted: Cargo.toml deps, pip requirements, env vars, docker-compose
- Skill packages contain Rust/Python/shell files, never JavaScript

Future phases (out of scope for POC): Rust orchestrator with CLI stdin/stdout channel, direct Anthropic API calls for agent layer.

---

## Feasibility Verdict: YES — Near-Perfect Fit

The skill engine is **the most portable component** of NanoClaw. It is:
- **99% synchronous** — the async wrappers in TypeScript are vestigial (no actual awaits)
- **Git CLI as the contract** — all merge operations shell out to `git merge-file`, `git rerere`, etc.
- **Text-only I/O** — YAML state files, JSON/TOML packages, plaintext code, conflict markers
- **Single external dependency** — only the `yaml` npm package in original; Rust uses `serde_yaml`
- **No Node.js-specific patterns** — no event emitters, streams, callbacks, or event loop usage
- **No Node.js on target** — structured ops retargeted from npm/package.json to Cargo.toml/pip/shell

Rust's synchronous-by-default model, `serde` for serialization, `std::process::Command` for git invocation, and `Result<T,E>` + RAII for error handling are all **strictly better** fits than the TypeScript equivalents.

---

## What the POC Demonstrates

The **unique value proposition** to showcase:

1. **Deterministic skill composition** — Skills are source-code transformations that compose via git three-way merge, not runtime plugins or config
2. **Three-level conflict resolution** — Git merge → cached resolution (rerere) → manual/AI escalation
3. **Replay from scratch** — Apply N skills, wipe the project, replay from `state.yaml` → identical result
4. **Skill packages are language-agnostic** — the engine merges *any* text files; demo with `.rs` files
5. **Single static binary** — no runtime, no `npx tsx`, just `./nanoclaw-skills apply telegram`

---

## Dependency Mapping

| TypeScript (Current) | Rust Crate | Notes |
|---------------------|-----------|-------|
| `yaml` (npm) | `serde_yaml` 0.9 | YAML parse/serialize |
| `fs` / `path` | `std::fs` / `std::path` | Built-in |
| `child_process.execSync` | `std::process::Command` | Built-in, more explicit |
| `crypto.createHash('sha256')` | `sha2` 0.10 | SHA256 hashing |
| `JSON.parse/stringify` | `serde_json` 1.0 | JSON handling |
| `os.tmpdir()` | `std::env::temp_dir()` | Built-in |
| `crypto.randomUUID()` | `uuid` 1.6 | UUID v4 generation |
| `process.kill(pid, 0)` | `nix` 0.29 | Process liveness check |
| `fs.writeFileSync(f, d, {flag:'wx'})` | `OpenOptions::new().create_new(true)` | Atomic lock creation |
| Vitest test framework | Built-in `#[test]` + `tempfile` | Rust's test framework is sufficient |
| `package.json` merging | `toml` + `toml_edit` | **Retargeted:** merge `Cargo.toml` instead |
| `npm install` post-apply | `cargo check` / `pip install` / `bash` | **Retargeted:** shell/Python hooks only |

**No gaps. Every dependency has a mature Rust equivalent.**

---

## Implementation Plan

### Step 1: Project scaffold and type definitions
**Files to create:**
- `Cargo.toml` (workspace with `skills-engine` lib crate + `cli` bin crate)
- `crates/skills-engine/src/lib.rs` — public API surface
- `crates/skills-engine/src/types.rs` — core data structures

**Port from:** `skills-engine/types.ts`, `skills-engine/constants.ts`

**What this establishes:**
```rust
// Core types (derive Serialize, Deserialize)
struct SkillManifest { skill, version, adds, modifies, structured, ... }
struct SkillState { skills_system_version, core_version, applied_skills, ... }
struct AppliedSkill { name, version, applied_at, file_hashes, structured_outcomes }
struct ApplyResult { success, skill, conflicts, errors }
struct MergeResult { clean, conflicts, content }
```

Constants: paths (`.nanoclaw/`, `state.yaml`, `base/`, `resolutions/`, `backup/`), schema version.

### Step 2: State and manifest management
**Files to create:**
- `crates/skills-engine/src/state.rs` — read/write `state.yaml` with atomic rename
- `crates/skills-engine/src/manifest.rs` — parse and validate `manifest.yaml`

**Port from:** `skills-engine/state.ts`, `skills-engine/manifest.ts`

**Key behaviors:**
- Atomic state writes: write to `.tmp` → `fs::rename()` (POSIX atomic)
- SHA256 file hashing for drift detection
- Manifest validation: required fields, version format, file existence checks
- `serde_yaml` for all YAML operations

### Step 3: File-based locking
**File to create:**
- `crates/skills-engine/src/lock.rs`

**Port from:** `skills-engine/lock.ts`

**Key behaviors:**
- `OpenOptions::create_new(true)` for atomic lock file creation
- PID + timestamp in JSON lock file
- Staleness detection (5-minute timeout)
- Process liveness via `nix::sys::signal::kill(pid, Signal(0))`
- RAII: implement `Drop` trait on `LockGuard` to auto-release

### Step 4: Backup and restore
**File to create:**
- `crates/skills-engine/src/backup.rs`

**Port from:** `skills-engine/backup.ts`

**Key behaviors:**
- Copy affected files to `.nanoclaw/backup/` before operations
- RAII pattern: `BackupGuard` that auto-restores on `Drop` if not explicitly committed
- This is where Rust shines over TypeScript — no forgotten `finally` blocks

### Step 5: Git merge operations (core engine)
**File to create:**
- `crates/skills-engine/src/merge.rs`

**Port from:** `skills-engine/merge.ts` (~150 lines)

**Key behaviors — exact git commands to invoke:**
```rust
// Check if git repo
Command::new("git").args(["rev-parse", "--git-dir"]).output()?;

// Three-way merge (core operation)
let status = Command::new("git")
    .args(["merge-file", current_path, base_path, skill_path])
    .status()?;
// exit 0 = clean, N > 0 = N conflicts, negative = error

// Rerere adapter: create index stages 1/2/3
let base_hash = Command::new("git")
    .args(["hash-object", "-w", "--stdin"])
    .stdin(Stdio::piped()).output()?;
// Repeat for ours_hash, theirs_hash

let index_info = format!(
    "100644 {} 1\t{}\n100644 {} 2\t{}\n100644 {} 3\t{}",
    base_hash, path, ours_hash, path, theirs_hash, path
);
Command::new("git").args(["update-index", "--index-info"])
    .stdin(index_info).status()?;

// Write MERGE_HEAD and MERGE_MSG to .git/
fs::write(git_dir.join("MERGE_HEAD"), format!("{}\n", head_hash))?;
fs::write(git_dir.join("MERGE_MSG"), format!("Skill merge: {}\n", path))?;

// Run rerere auto-resolution
Command::new("git").args(["rerere"]).status()?;

// Check if resolved (no conflict markers remain)
let content = fs::read_to_string(path)?;
let resolved = !content.contains("<<<<<<<");
```

**Conflict marker detection** is simple string search — no regex needed.

### Step 6: Structured operations (no Node.js — retargeted)
**File to create:**
- `crates/skills-engine/src/structured.rs`

**Adapted from:** `skills-engine/structured.ts` (~400 lines) — but retargeted for a no-Node.js environment.

Since the target system only supports **shell scripts, Python, and native binaries**, the structured operations are redesigned:

**Four deterministic operations:**

1. **Cargo.toml dependency merging** (replaces `package.json`):
   - Parse `Cargo.toml` via `toml` crate (serde-compatible)
   - Semver-aware: same major version → take higher
   - Handle `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`
   - Sort keys for determinism
   - Write back preserving TOML formatting

2. **pip requirements merging** (new — for Python skill components):
   - Parse `requirements.txt` line by line
   - Handle version specifiers (`package>=1.0`, `package==1.2.3`)
   - Deduplicate, append new packages
   - Post-merge: shell out to `pip install -r requirements.txt` (if pip available)

3. **Env var additions** (unchanged):
   - Parse `.env.example` line by line
   - Regex `^([A-Za-z_][A-Za-z0-9_]*)=` to find existing vars
   - Append new vars if not present

4. **Docker-compose service merging** (unchanged):
   - Parse `docker-compose.yml` via `serde_yaml`
   - Check for service name collisions
   - Check for host port collisions (parse `"host:container"` format)
   - Add new services

5. **Post-merge hooks** (shell/Python only):
   - Manifest declares `post_apply` as a shell command (e.g., `bash scripts/setup.sh`)
   - No `npm install` — use `cargo build --check` or `pip install` instead
   - Engine validates the command doesn't reference `node`, `npm`, `npx`, etc.

**Updated manifest `structured` section:**
```yaml
structured:
  cargo_dependencies:           # Replaces npm_dependencies
    tracing: "0.1"
    serde: { version = "1.0", features = ["derive"] }
  pip_requirements:             # New: Python deps
    - "requests>=2.28"
  env_additions:
    - MY_API_KEY
  docker_compose_services:
    redis:
      image: redis:alpine
      ports: ["6379:6379"]

test: "bash tests/run.sh"       # Shell script, not npx vitest
post_apply: "cargo check"       # Or "pip install -r requirements.txt"
```

### Step 7: Resolution cache
**File to create:**
- `crates/skills-engine/src/cache.rs`

**Port from:** `skills-engine/resolution-cache.ts` (~300 lines)

**Key behaviors:**
- Store resolutions at `.nanoclaw/resolutions/{skill1}+{skill2}/`
- `meta.yaml` with input hashes (base, current, skill) + output hash
- Load preimage/postimage into `.git/rr-cache/{hash}/` before merge
- **Only apply cached resolution if ALL input hashes match exactly**
- Hash verification prevents false positive resolutions

### Step 8: Full apply flow
**File to create:**
- `crates/skills-engine/src/apply.rs`

**Port from:** `skills-engine/apply.ts` (~500 lines)

**The complete flow:**
```
1. Acquire lock
2. Pre-flight: read manifest, check versions, check deps, check conflicts, detect drift
3. Create backup (BackupGuard with RAII)
4. Execute file operations (renames/deletes/moves from manifest)
5. Copy new files (manifest.adds → project root)
6. For each modified file:
   a. Copy current to temp file
   b. git merge-file temp base skill_modified
   c. If clean → copy result back
   d. If conflict → try resolution cache → try rerere → mark unresolved
7. Run structured operations (batched npm deps, env vars, compose services)
8. Run test command (shell out to manifest.test)
9. Update state.yaml (applied_skills, file_hashes, structured_outcomes)
10. Commit backup (delete backup dir)
11. Release lock
// On any error: BackupGuard::drop() auto-restores
```

### Step 9: Replay and uninstall
**Files to create:**
- `crates/skills-engine/src/replay.rs`
- `crates/skills-engine/src/uninstall.rs`

**Port from:** `skills-engine/replay.ts` (~300 lines), `skills-engine/uninstall.ts` (~200 lines)

**Replay:** Start from clean base → re-apply each skill in recorded order using cached resolutions. Fully deterministic, no AI.

**Uninstall:** Remove skill from `state.yaml` applied list → replay without it → all remaining skills re-applied.

### Step 10: CLI binary
**File to create:**
- `crates/cli/src/main.rs`

**Using `clap` derive macros:**
```rust
#[derive(Parser)]
enum Command {
    /// Initialize .nanoclaw/ directory structure
    Init,
    /// Apply a skill from a skill package directory
    Apply { skill_dir: PathBuf },
    /// Show applied skills, detect drift
    Status,
    /// Remove a skill and replay remaining
    Uninstall { skill_name: String },
    /// Deterministic replay from state.yaml
    Replay,
    /// Flatten all skill layers
    Rebase,
}
```

### Step 11: Demo skill packages (Rust + shell + Python — no JS)
**Files to create:**

**Skill 1 — add-logging:**
- `demo-skills/add-logging/manifest.yaml` — declares Cargo deps (`tracing`, `tracing-subscriber`), modifies `src/main.rs`
- `demo-skills/add-logging/SKILL.md`
- `demo-skills/add-logging/add/src/logging.rs` — new Rust module
- `demo-skills/add-logging/modify/src/main.rs` — full file with logging init added
- `demo-skills/add-logging/tests/run.sh` — shell script: `cargo check && cargo test`

**Skill 2 — add-metrics (conflicts with same file):**
- `demo-skills/add-metrics/manifest.yaml` — declares Cargo deps (`prometheus`), also modifies `src/main.rs`
- `demo-skills/add-metrics/add/src/metrics.rs` — new Rust module
- `demo-skills/add-metrics/modify/src/main.rs` — full file with metrics init added
- `demo-skills/add-metrics/tests/run.sh` — shell script test

**Skill 3 — add-health-check (Python helper script):**
- `demo-skills/add-health-check/manifest.yaml` — declares pip requirement (`requests`), adds Python script
- `demo-skills/add-health-check/add/scripts/health_check.py` — Python health checker
- `demo-skills/add-health-check/modify/src/main.rs` — adds health endpoint
- `demo-skills/add-health-check/tests/run.sh` — `cargo check && python3 scripts/health_check.py --test`

**Purpose:** Prove three-way merge works on `.rs` files with no JS anywhere. Skills 1+2 both modify `src/main.rs` → clean merge or cached conflict resolution. Skill 3 shows Python integration.

### Step 12: Integration tests
**Files to create:**
- `crates/skills-engine/tests/apply_test.rs`
- `crates/skills-engine/tests/merge_test.rs`
- `crates/skills-engine/tests/replay_test.rs`

**Port from:** `skills-engine/__tests__/apply.test.ts`, `merge.test.ts`, `replay.test.ts`

**Key test scenarios:**
1. Clean three-way merge of two skills modifying the same file
2. Conflict detection when skills make incompatible changes
3. Resolution cache: resolve once, apply same combo on fresh project → auto-resolves
4. Replay: apply 3 skills, capture state, wipe, replay → diff is empty
5. Uninstall: apply A+B+C, uninstall B, verify A+C still work
6. Drift detection: manually edit a file → status shows drift
7. Backup/restore: force error mid-apply → verify rollback to clean state

---

## Rust Cargo.toml

```toml
[workspace]
members = ["crates/skills-engine", "crates/cli"]

[workspace.dependencies]
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
serde_yaml = "0.9"
toml = "0.8"              # NEW: for Cargo.toml merging (replaces package.json)
toml_edit = "0.22"        # NEW: preserves formatting when editing Cargo.toml
sha2 = "0.10"
regex = "1.10"
uuid = { version = "1.6", features = ["v4"] }
anyhow = "1.0"
thiserror = "2.0"
tempfile = "3.8"
clap = { version = "4.0", features = ["derive"] }
nix = { version = "0.29", features = ["process", "signal"] }
chrono = { version = "0.4", features = ["serde"] }
```

---

## What Gets Better in Rust

| Aspect | TypeScript | Rust |
|--------|-----------|------|
| **Deployment** | Needs Node.js + `npx tsx` | Single static binary |
| **Backup cleanup** | Manual `finally` blocks | RAII `Drop` — auto-restores on panic |
| **Lock safety** | Can leak on crash | `Drop` trait releases lock |
| **Type safety** | Runtime YAML validation | Compile-time `serde` derives |
| **Performance** | ~OK for this workload | 3-5x faster hashing, faster file I/O |
| **Cross-compile** | N/A | ARM (Jetson), x86, macOS from one source |
| **Error handling** | try/catch, easy to miss | `Result<T,E>` forced at every call site |

---

## Risks

| Risk | Severity | Mitigation |
|------|----------|------------|
| Existing skill packages are all TypeScript | Medium | Not reusable — create new Rust/shell/Python demo skills |
| No backward compatibility with original NanoClaw skills | Medium | Expected for POC. Document migration path for skill authors |
| `Cargo.toml` merging is more complex than `package.json` | Medium | Use `toml_edit` crate to preserve formatting + comments |
| Resolution cache entries are hash-dependent | Low | Cache rebuilds naturally on first use |
| `git merge-file` behavior differences across git versions | Low | Test on target git version; pin minimum version |
| `serde_yaml` output formatting differs from Node `yaml` | Low | Doesn't affect correctness; only cosmetic |
| ARM cross-compilation for Jetson | Low | Rust ARM support is mature; test on device |
| No `npm`/`npx` for post-apply hooks | Low | All hooks are shell/Python — validated at manifest parse time |

---

## Verification Plan

1. **Unit tests**: Each module (merge, state, manifest, structured, cache) has isolated tests using `tempfile` crate for temp directories
2. **Three-way merge test**: Create a base `.rs` file, two skill modifications, verify `git merge-file` produces correct result
3. **Conflict + resolution test**: Create conflicting skills, resolve once, verify rerere caches and auto-resolves on replay
4. **Replay test**: Apply skills A, B, C → record `state.yaml` → `rm -rf` project → `replay` → `diff` is empty
5. **Uninstall test**: Apply A+B+C → uninstall B → verify only A+C changes remain
6. **Rollback test**: Inject error mid-apply → verify backup restores cleanly
7. **Benchmark**: Compare apply/replay times between TypeScript and Rust versions on the same skill set
8. **Jetson build**: Cross-compile and run on the target ARM device
