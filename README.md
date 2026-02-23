# NanoClaw Skill Engine (Rust)

A deterministic, git-based skill composition engine ported from TypeScript to Rust. Single static binary, no runtime dependencies.

This is the **skill engine only** — the component that applies, composes, replays, and uninstalls skills using git three-way merge. The orchestrator, messaging channels, and agent layer are out of scope for this POC.

## What It Does

Skills are source-code transformations that compose via git three-way merge, not runtime plugins or config files. The engine:

1. **Applies skills** — copies new files, three-way merges modified files against a shared base
2. **Resolves conflicts** — git merge → cached resolution (rerere) → manual escalation
3. **Replays deterministically** — apply N skills, wipe the project, replay from `state.yaml` → identical result
4. **Uninstalls cleanly** — remove a skill and replay the remaining ones
5. **Tracks drift** — detects manual edits via SHA-256 file hashing

## Quick Start

### Build

```bash
cargo build --release
```

The binary is at `target/release/nanoclaw-skills` (~4 MB, statically linked for the target platform).

### Run Tests

```bash
cargo test
```

24 tests (5 unit + 19 integration) covering merge, backup/restore, locking, structured ops, full apply flow, and two-skill composition.

### Demo: Apply Two Skills to the Same File

```bash
# Set up a demo project
mkdir /tmp/demo && cd /tmp/demo
git init && git config user.email "you@example.com" && git config user.name "You"

# Create the base project
mkdir src
cat > src/main.rs << 'EOF'
fn main() {
    println!("Hello from NanoClaw demo!");

    let config = load_config();
    println!("Config loaded: {}", config);

    run_server(&config);
}

fn load_config() -> String {
    let value = "default".to_string();
    value
}

fn run_server(config: &str) {
    println!("Server running with config: {}", config);
    loop_forever(config);
}

fn loop_forever(config: &str) {
    println!("Entering main loop with: {}", config);
}
EOF

cat > package.json << 'EOF'
{"name": "demo", "version": "0.1.0"}
EOF

git add -A && git commit -m "initial"

# Initialize the skill engine
nanoclaw-skills init

git add -A && git commit -m "init nanoclaw"

# Apply two skills that both modify src/main.rs
nanoclaw-skills apply /path/to/demo-skills/add-logging
nanoclaw-skills apply /path/to/demo-skills/add-metrics

# Check status — both skills applied, drift reconciled
nanoclaw-skills status

# View the merged result
cat src/main.rs
```

The merged `main.rs` contains changes from both skills — logging in `load_config()` and metrics in `loop_forever()` — automatically composed via three-way merge.

## CLI Commands

```
nanoclaw-skills init            Initialize .nanoclaw/ and snapshot the base
nanoclaw-skills apply <dir>     Apply a skill from a package directory
nanoclaw-skills status          Show applied skills, detect drift
nanoclaw-skills uninstall <name> Remove a skill, replay remaining
nanoclaw-skills replay          Deterministic replay from state.yaml
```

## Project Structure

```
nanoclaw-rs/
├── Cargo.toml                          # Workspace
├── crates/
│   ├── skills-engine/                  # Library crate
│   │   ├── src/
│   │   │   ├── types.rs               # Core data structures
│   │   │   ├── constants.rs           # Paths, schema version
│   │   │   ├── error.rs              # Error types (thiserror)
│   │   │   ├── state.rs              # state.yaml read/write, SHA-256, semver
│   │   │   ├── manifest.rs           # manifest.yaml validation
│   │   │   ├── lock.rs               # RAII LockGuard (auto-release on drop)
│   │   │   ├── backup.rs             # RAII BackupGuard (auto-restore on drop)
│   │   │   ├── merge.rs              # git merge-file, rerere adapter
│   │   │   ├── structured.rs         # npm deps, env vars, docker-compose
│   │   │   ├── cache.rs              # Resolution cache load/save
│   │   │   ├── file_ops.rs           # rename/delete/move with path safety
│   │   │   ├── apply.rs              # Full apply flow
│   │   │   ├── replay.rs             # Deterministic replay
│   │   │   ├── uninstall.rs          # Uninstall via replay-without
│   │   │   └── init.rs               # Initialize .nanoclaw/
│   │   └── tests/
│   │       └── integration_test.rs    # 19 integration tests
│   └── cli/                            # Binary crate
│       └── src/main.rs                # clap CLI
├── demo-project/                       # Sample project for demos
├── demo-skills/                        # Two demo skills targeting .rs files
│   ├── add-logging/
│   └── add-metrics/
└── docs/                               # Architecture and design docs
```

## Skill Package Format

A skill is a directory with:

```
my-skill/
├── manifest.yaml          # Metadata, file lists, dependencies
├── SKILL.md               # Human-readable description
├── add/                   # New files to copy into the project
│   └── src/module.rs
└── modify/                # Full modified files for three-way merge
    └── src/main.rs
```

### manifest.yaml

```yaml
skill: my-skill
version: "1.0.0"
description: What this skill does
core_version: "0.1.0"
adds:
  - src/module.rs
modifies:
  - src/main.rs
conflicts: []              # Skills that can't coexist
depends: []                # Skills that must be applied first
structured:                # Optional deterministic operations
  npm_dependencies:
    axios: "^1.6.0"
  env_additions:
    - API_KEY
  docker_compose_services:
    redis:
      image: redis:alpine
      ports: ["6379:6379"]
test: "cargo test"         # Optional test command
post_apply: []             # Optional post-apply shell commands
```

## What Gets Better in Rust

| Aspect | TypeScript | Rust |
|--------|-----------|------|
| Deployment | Needs Node.js + `npx tsx` | Single static binary |
| Backup cleanup | Manual `finally` blocks | RAII `Drop` — auto-restores on panic |
| Lock safety | Can leak on crash | `Drop` trait releases lock |
| Type safety | Runtime YAML validation | Compile-time `serde` derives |
| Error handling | try/catch, easy to miss | `Result<T,E>` forced at every call site |
| Cross-compile | N/A | ARM (Jetson), x86, macOS from one source |

## Dependencies

| Crate | Purpose |
|-------|---------|
| `serde` + `serde_yaml` + `serde_json` | Serialization |
| `sha2` | SHA-256 file hashing |
| `clap` | CLI argument parsing |
| `chrono` | Timestamps |
| `uuid` | UUID v4 generation |
| `nix` | Process liveness checks |
| `regex` | Env var pattern matching |
| `thiserror` + `anyhow` | Error handling |

External: `git` (for `merge-file`, `rerere`, `hash-object`).

## License

MIT
