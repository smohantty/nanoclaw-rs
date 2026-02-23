use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::constants::LOCK_FILE;
use crate::error::{Result, SkillsError};

const STALE_TIMEOUT_MS: u128 = 5 * 60 * 1000; // 5 minutes

#[derive(Serialize, Deserialize)]
struct LockInfo {
    pid: i32,
    timestamp: u128,
}

/// RAII lock guard — automatically releases the lock when dropped.
pub struct LockGuard {
    lock_path: PathBuf,
    pid: i32,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        release_lock_at(&self.lock_path, self.pid);
    }
}

fn current_pid() -> i32 {
    std::process::id() as i32
}

fn current_timestamp_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn is_stale(lock: &LockInfo) -> bool {
    current_timestamp_ms() - lock.timestamp > STALE_TIMEOUT_MS
}

fn is_process_alive(pid: i32) -> bool {
    use nix::sys::signal;
    use nix::unistd::Pid;
    signal::kill(Pid::from_raw(pid), None).is_ok()
}

fn release_lock_at(lock_path: &Path, our_pid: i32) {
    if lock_path.exists() {
        if let Ok(content) = fs::read_to_string(lock_path) {
            if let Ok(lock) = serde_json::from_str::<LockInfo>(&content) {
                if lock.pid == our_pid {
                    let _ = fs::remove_file(lock_path);
                    return;
                }
            }
        }
        // Corrupt or unreadable — safe to remove
        let _ = fs::remove_file(lock_path);
    }
}

/// Acquire the skill engine lock. Returns a `LockGuard` that releases on drop.
pub fn acquire_lock(project_root: &Path) -> Result<LockGuard> {
    let lock_path = project_root.join(LOCK_FILE);
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let pid = current_pid();
    let lock_info = LockInfo {
        pid,
        timestamp: current_timestamp_ms(),
    };
    let lock_json = serde_json::to_string(&lock_info).unwrap();

    // Try atomic creation
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
    {
        Ok(mut f) => {
            f.write_all(lock_json.as_bytes())?;
            return Ok(LockGuard {
                lock_path,
                pid,
            });
        }
        Err(_) => {
            // Lock file exists — check if stale or dead process
            if let Ok(content) = fs::read_to_string(&lock_path) {
                if let Ok(existing) = serde_json::from_str::<LockInfo>(&content) {
                    if !is_stale(&existing) && is_process_alive(existing.pid) {
                        let started = chrono::DateTime::from_timestamp_millis(
                            existing.timestamp as i64,
                        )
                        .map(|dt| dt.to_rfc3339())
                        .unwrap_or_else(|| "unknown".to_string());

                        return Err(SkillsError::LockHeld {
                            pid: existing.pid,
                            started,
                        });
                    }
                }
            }

            // Stale/dead/corrupt — overwrite
            let _ = fs::remove_file(&lock_path);

            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    f.write_all(lock_json.as_bytes())?;
                    Ok(LockGuard {
                        lock_path,
                        pid,
                    })
                }
                Err(_) => Err(SkillsError::LockContention(
                    "Another process acquired the lock. Retry.".into(),
                )),
            }
        }
    }
}

/// Check if the lock is currently held by an active process.
pub fn is_locked(project_root: &Path) -> bool {
    let lock_path = project_root.join(LOCK_FILE);
    if !lock_path.exists() {
        return false;
    }

    if let Ok(content) = fs::read_to_string(&lock_path) {
        if let Ok(lock) = serde_json::from_str::<LockInfo>(&content) {
            return !is_stale(&lock) && is_process_alive(lock.pid);
        }
    }
    false
}
