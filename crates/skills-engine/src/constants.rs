/// Root directory for skill engine state.
pub const NANOCLAW_DIR: &str = ".nanoclaw";

/// State file name (relative to NANOCLAW_DIR).
pub const STATE_FILE: &str = "state.yaml";

/// Base snapshot directory.
pub const BASE_DIR: &str = ".nanoclaw/base";

/// Backup directory for rollback.
pub const BACKUP_DIR: &str = ".nanoclaw/backup";

/// Lock file path.
pub const LOCK_FILE: &str = ".nanoclaw/lock";

/// Custom modifications directory.
pub const CUSTOM_DIR: &str = ".nanoclaw/custom";

/// Project-level resolution cache.
pub const RESOLUTIONS_DIR: &str = ".nanoclaw/resolutions";

/// Shipped (pre-computed) resolution cache.
pub const SHIPPED_RESOLUTIONS_DIR: &str = ".claude/resolutions";

/// Current skills schema version.
pub const SKILLS_SCHEMA_VERSION: &str = "0.1.0";

/// Top-level paths included in base snapshot.
pub const BASE_INCLUDES: &[&str] = &["src/", "package.json", ".env.example", "container/"];

/// Directories excluded from base snapshot.
pub const BASE_EXCLUDES: &[&str] = &[
    "node_modules",
    ".nanoclaw",
    ".git",
    "dist",
    "data",
    "groups",
    "store",
    "logs",
];
