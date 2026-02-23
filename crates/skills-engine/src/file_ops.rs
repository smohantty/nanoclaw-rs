use std::fs;
use std::path::{Path, PathBuf};

use crate::types::{FileOpType, FileOperation, FileOpsResult};

/// Resolve a relative path against the project root, ensuring it doesn't escape.
fn safe_path(project_root: &Path, relative_path: &str) -> std::result::Result<PathBuf, String> {
    if relative_path.trim().is_empty() {
        return Err("empty path".into());
    }

    let root = project_root.canonicalize().unwrap_or_else(|_| project_root.to_path_buf());
    let resolved = root.join(relative_path);

    // Check the resolved path doesn't escape root via ..
    let normalized = normalize_path(&resolved);
    let root_str = root.to_string_lossy();
    let norm_str = normalized.to_string_lossy();

    if !norm_str.starts_with(root_str.as_ref()) || norm_str == root_str.as_ref() {
        return Err(format!("path escapes project root: {}", relative_path));
    }

    Ok(resolved)
}

/// Simple path normalization (resolve . and ..)
fn normalize_path(path: &Path) -> PathBuf {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                components.pop();
            }
            std::path::Component::CurDir => {}
            other => components.push(other),
        }
    }
    components.iter().collect()
}

/// Execute file operations (rename, delete, move) from a manifest.
pub fn execute_file_ops(ops: &[FileOperation], project_root: &Path) -> FileOpsResult {
    let mut result = FileOpsResult {
        success: true,
        executed: Vec::new(),
        warnings: Vec::new(),
        errors: Vec::new(),
    };

    for op in ops {
        match op.op_type {
            FileOpType::Rename => {
                let (from, to) = match (op.from.as_deref(), op.to.as_deref()) {
                    (Some(f), Some(t)) => (f, t),
                    _ => {
                        result.errors.push("rename: requires 'from' and 'to'".into());
                        result.success = false;
                        return result;
                    }
                };

                let from_path = match safe_path(project_root, from) {
                    Ok(p) => p,
                    Err(e) => {
                        result.errors.push(format!("rename: {}", e));
                        result.success = false;
                        return result;
                    }
                };
                let to_path = match safe_path(project_root, to) {
                    Ok(p) => p,
                    Err(e) => {
                        result.errors.push(format!("rename: {}", e));
                        result.success = false;
                        return result;
                    }
                };

                if !from_path.exists() {
                    result.errors.push(format!("rename: source does not exist: {}", from));
                    result.success = false;
                    return result;
                }
                if to_path.exists() {
                    result.errors.push(format!("rename: target already exists: {}", to));
                    result.success = false;
                    return result;
                }

                if let Err(e) = fs::rename(&from_path, &to_path) {
                    result.errors.push(format!("rename failed: {}", e));
                    result.success = false;
                    return result;
                }
                result.executed.push(op.clone());
            }

            FileOpType::Delete => {
                let path_str = match op.path.as_deref() {
                    Some(p) => p,
                    None => {
                        result.errors.push("delete: requires 'path'".into());
                        result.success = false;
                        return result;
                    }
                };

                let del_path = match safe_path(project_root, path_str) {
                    Ok(p) => p,
                    Err(e) => {
                        result.errors.push(format!("delete: {}", e));
                        result.success = false;
                        return result;
                    }
                };

                if !del_path.exists() {
                    result.warnings.push(format!(
                        "delete: file does not exist (skipped): {}",
                        path_str
                    ));
                    result.executed.push(op.clone());
                    continue;
                }

                if let Err(e) = fs::remove_file(&del_path) {
                    result.errors.push(format!("delete failed: {}", e));
                    result.success = false;
                    return result;
                }
                result.executed.push(op.clone());
            }

            FileOpType::Move => {
                let (from, to) = match (op.from.as_deref(), op.to.as_deref()) {
                    (Some(f), Some(t)) => (f, t),
                    _ => {
                        result.errors.push("move: requires 'from' and 'to'".into());
                        result.success = false;
                        return result;
                    }
                };

                let src_path = match safe_path(project_root, from) {
                    Ok(p) => p,
                    Err(e) => {
                        result.errors.push(format!("move: {}", e));
                        result.success = false;
                        return result;
                    }
                };
                let dst_path = match safe_path(project_root, to) {
                    Ok(p) => p,
                    Err(e) => {
                        result.errors.push(format!("move: {}", e));
                        result.success = false;
                        return result;
                    }
                };

                if !src_path.exists() {
                    result.errors.push(format!("move: source does not exist: {}", from));
                    result.success = false;
                    return result;
                }
                if dst_path.exists() {
                    result.errors.push(format!("move: target already exists: {}", to));
                    result.success = false;
                    return result;
                }

                if let Some(parent) = dst_path.parent() {
                    if !parent.exists() {
                        if let Err(e) = fs::create_dir_all(parent) {
                            result.errors.push(format!("move: mkdir failed: {}", e));
                            result.success = false;
                            return result;
                        }
                    }
                }

                if let Err(e) = fs::rename(&src_path, &dst_path) {
                    result.errors.push(format!("move failed: {}", e));
                    result.success = false;
                    return result;
                }
                result.executed.push(op.clone());
            }
        }
    }

    result
}
