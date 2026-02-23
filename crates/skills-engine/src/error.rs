use thiserror::Error;

#[derive(Error, Debug)]
pub enum SkillsError {
    #[error("State file not found: {0}. Run init first.")]
    StateNotFound(String),

    #[error("State version {state} is newer than tooling version {tooling}. Update your skills engine.")]
    StateVersionTooNew { state: String, tooling: String },

    #[error("Manifest not found: {0}")]
    ManifestNotFound(String),

    #[error("Manifest missing required field: {0}")]
    ManifestMissingField(String),

    #[error("Invalid path in manifest: {0} (must be relative without \"..\")")]
    ManifestInvalidPath(String),

    #[error("Lock contention: {0}")]
    LockContention(String),

    #[error("Operation in progress (pid {pid}, started {started}). If stale, delete .nanoclaw/lock")]
    LockHeld { pid: i32, started: String },

    #[error("Missing dependencies: {0}")]
    MissingDependencies(String),

    #[error("Conflicting skills: {0}")]
    ConflictingSkills(String),

    #[error("System version {required} required but current is {current}")]
    SystemVersionTooOld { required: String, current: String },

    #[error("Git merge-file failed: {0}")]
    MergeFailed(String),

    #[error("File operation failed: {0}")]
    FileOpFailed(String),

    #[error("Dependency conflict: {name} is already at {existing}, skill wants {requested}")]
    DependencyConflict {
        name: String,
        existing: String,
        requested: String,
    },

    #[error("Port collision: host port {port} from service \"{service}\" is already in use")]
    PortCollision { port: String, service: String },

    #[error("Cannot uninstall after rebase")]
    CannotUninstallAfterRebase,

    #[error("Skill \"{0}\" is not applied")]
    SkillNotApplied(String),

    #[error("Skill directory not found for: {0}")]
    SkillDirNotFound(String),

    #[error("Path escapes project root: {0}")]
    PathEscapesRoot(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Yaml(#[from] serde_yaml::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, SkillsError>;
