use std::fs;
use std::path::{Path, PathBuf};

use crate::constants::BACKUP_DIR;
use crate::error::Result;

const TOMBSTONE_SUFFIX: &str = ".tombstone";

fn backup_dir(project_root: &Path) -> PathBuf {
    project_root.join(BACKUP_DIR)
}

/// Create a backup of the given file paths.
/// Files that don't exist get a tombstone so restore can delete them.
pub fn create_backup(project_root: &Path, file_paths: &[PathBuf]) -> Result<()> {
    let bdir = backup_dir(project_root);
    fs::create_dir_all(&bdir)?;

    for file_path in file_paths {
        let abs_path = if file_path.is_absolute() {
            file_path.clone()
        } else {
            project_root.join(file_path)
        };
        let rel_path = abs_path
            .strip_prefix(project_root)
            .unwrap_or(file_path.as_path());
        let backup_path = bdir.join(rel_path);

        if let Some(parent) = backup_path.parent() {
            fs::create_dir_all(parent)?;
        }

        if abs_path.exists() {
            fs::copy(&abs_path, &backup_path)?;
        } else {
            // Write tombstone so restore can delete the file
            let tombstone = format!("{}{}", backup_path.display(), TOMBSTONE_SUFFIX);
            fs::write(tombstone, "")?;
        }
    }
    Ok(())
}

/// Restore all files from backup to their original locations.
pub fn restore_backup(project_root: &Path) -> Result<()> {
    let bdir = backup_dir(project_root);
    if !bdir.exists() {
        return Ok(());
    }
    walk_restore(&bdir, &bdir, project_root)?;
    Ok(())
}

fn walk_restore(dir: &Path, base_dir: &Path, project_root: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let full_path = entry.path();

        if full_path.is_dir() {
            walk_restore(&full_path, base_dir, project_root)?;
        } else if let Some(name) = full_path.file_name().and_then(|n| n.to_str()) {
            if name.ends_with(TOMBSTONE_SUFFIX) {
                // Tombstone: delete the corresponding project file
                let tomb_rel = full_path
                    .strip_prefix(base_dir)
                    .unwrap_or(full_path.as_path());
                let tomb_str = tomb_rel.to_string_lossy();
                let original_rel = &tomb_str[..tomb_str.len() - TOMBSTONE_SUFFIX.len()];
                let original_path = project_root.join(original_rel);
                if original_path.exists() {
                    fs::remove_file(&original_path)?;
                }
            } else {
                let rel_path = full_path
                    .strip_prefix(base_dir)
                    .unwrap_or(full_path.as_path());
                let original_path = project_root.join(rel_path);
                if let Some(parent) = original_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&full_path, &original_path)?;
            }
        }
    }
    Ok(())
}

/// Remove the backup directory.
pub fn clear_backup(project_root: &Path) -> Result<()> {
    let bdir = backup_dir(project_root);
    if bdir.exists() {
        fs::remove_dir_all(&bdir)?;
    }
    Ok(())
}

/// RAII backup guard. If not explicitly committed, auto-restores on drop.
pub struct BackupGuard {
    project_root: PathBuf,
    committed: bool,
}

impl BackupGuard {
    /// Create a new backup guard after creating a backup.
    pub fn new(project_root: &Path, files: &[PathBuf]) -> Result<Self> {
        create_backup(project_root, files)?;
        Ok(Self {
            project_root: project_root.to_path_buf(),
            committed: false,
        })
    }

    /// Mark the operation as successful — backup will be cleared on drop.
    pub fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for BackupGuard {
    fn drop(&mut self) {
        if self.committed {
            let _ = clear_backup(&self.project_root);
        } else {
            // Auto-restore on failure/panic
            let _ = restore_backup(&self.project_root);
            let _ = clear_backup(&self.project_root);
        }
    }
}
