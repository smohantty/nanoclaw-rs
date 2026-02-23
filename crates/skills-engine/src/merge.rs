use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::error::{Result, SkillsError};
use crate::types::MergeResult;

/// Check if the current directory is inside a git repository.
pub fn is_git_repo(project_root: &Path) -> bool {
    Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(project_root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Run `git merge-file` for three-way merge. Modifies current_path in-place.
/// Returns clean=true on success, clean=false with exit_code=N conflicts on conflict.
pub fn merge_file(current_path: &Path, base_path: &Path, skill_path: &Path) -> Result<MergeResult> {
    let status = Command::new("git")
        .args([
            "merge-file",
            &current_path.to_string_lossy(),
            &base_path.to_string_lossy(),
            &skill_path.to_string_lossy(),
        ])
        .status()?;

    let code = status.code().unwrap_or(-1);
    if code == 0 {
        Ok(MergeResult {
            clean: true,
            exit_code: 0,
        })
    } else if code > 0 {
        // Positive = number of conflicts
        Ok(MergeResult {
            clean: false,
            exit_code: code,
        })
    } else {
        Err(SkillsError::MergeFailed(format!(
            "git merge-file exited with code {}",
            code
        )))
    }
}

/// Get the .git directory path for a project.
fn git_dir(project_root: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(project_root)
        .output()
        .ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        None
    }
}

/// Set up unmerged index entries for git rerere adapter.
/// Creates stages 1/2/3 so rerere can record/resolve conflicts.
pub fn setup_rerere_adapter(
    project_root: &Path,
    file_path: &str,
    base_content: &str,
    ours_content: &str,
    theirs_content: &str,
) -> Result<()> {
    if !is_git_repo(project_root) {
        return Ok(());
    }

    let git_d = match git_dir(project_root) {
        Some(d) => {
            if Path::new(&d).is_absolute() {
                d
            } else {
                project_root.join(&d).to_string_lossy().to_string()
            }
        }
        None => return Ok(()),
    };

    // Clean up stale MERGE_HEAD from a previous crash
    let merge_head_path = Path::new(&git_d).join("MERGE_HEAD");
    if merge_head_path.exists() {
        cleanup_merge_state(project_root, Some(file_path))?;
    }

    // Hash objects into git object store
    let base_hash = git_hash_object(project_root, base_content)?;
    let ours_hash = git_hash_object(project_root, ours_content)?;
    let theirs_hash = git_hash_object(project_root, theirs_content)?;

    // Create unmerged index entries (stages 1/2/3)
    let index_info = format!(
        "100644 {} 1\t{}\n100644 {} 2\t{}\n100644 {} 3\t{}",
        base_hash, file_path, ours_hash, file_path, theirs_hash, file_path
    );

    let mut child = Command::new("git")
        .args(["update-index", "--index-info"])
        .current_dir(project_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    if let Some(ref mut stdin) = child.stdin {
        stdin.write_all(index_info.as_bytes())?;
    }
    child.wait()?;

    // Set MERGE_HEAD and MERGE_MSG (required for rerere)
    let head_hash = git_rev_parse_head(project_root)?;
    fs::write(
        Path::new(&git_d).join("MERGE_HEAD"),
        format!("{}\n", head_hash),
    )?;
    fs::write(
        Path::new(&git_d).join("MERGE_MSG"),
        format!("Skill merge: {}\n", file_path),
    )?;

    Ok(())
}

/// Run `git rerere` and check if the conflict was auto-resolved.
pub fn run_rerere(project_root: &Path, file_path: &Path) -> bool {
    if !is_git_repo(project_root) {
        return false;
    }

    let status = Command::new("git")
        .args(["rerere"])
        .current_dir(project_root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if status.is_err() {
        return false;
    }

    // Check if working tree file still has conflict markers
    match fs::read_to_string(file_path) {
        Ok(content) => !content.contains("<<<<<<<"),
        Err(_) => false,
    }
}

/// Clean up merge state after rerere operations.
pub fn cleanup_merge_state(project_root: &Path, file_path: Option<&str>) -> Result<()> {
    if !is_git_repo(project_root) {
        return Ok(());
    }

    let git_d = match git_dir(project_root) {
        Some(d) => {
            if Path::new(&d).is_absolute() {
                d
            } else {
                project_root.join(&d).to_string_lossy().to_string()
            }
        }
        None => return Ok(()),
    };

    // Remove merge markers
    let merge_head = Path::new(&git_d).join("MERGE_HEAD");
    let merge_msg = Path::new(&git_d).join("MERGE_MSG");
    if merge_head.exists() {
        fs::remove_file(&merge_head)?;
    }
    if merge_msg.exists() {
        fs::remove_file(&merge_msg)?;
    }

    // Reset index entries
    let result = if let Some(fp) = file_path {
        Command::new("git")
            .args(["reset", "--", fp])
            .current_dir(project_root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    } else {
        Command::new("git")
            .arg("reset")
            .current_dir(project_root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    let _ = result; // May fail if nothing staged

    Ok(())
}

/// Hash content into the git object store, returning the object hash.
fn git_hash_object(project_root: &Path, content: &str) -> Result<String> {
    let mut child = Command::new("git")
        .args(["hash-object", "-w", "--stdin"])
        .current_dir(project_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;

    if let Some(ref mut stdin) = child.stdin {
        stdin.write_all(content.as_bytes())?;
    }

    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(SkillsError::MergeFailed(
            "git hash-object failed".to_string(),
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Get HEAD commit hash.
fn git_rev_parse_head(project_root: &Path) -> Result<String> {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(project_root)
        .output()?;

    if !output.status.success() {
        return Err(SkillsError::MergeFailed(
            "git rev-parse HEAD failed".to_string(),
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
