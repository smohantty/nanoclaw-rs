use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::constants::{NANOCLAW_DIR, RESOLUTIONS_DIR, SHIPPED_RESOLUTIONS_DIR};
use crate::error::Result;
use crate::state::compute_file_hash;
use crate::types::{FileInputHashes, ResolutionMeta};

/// Build the resolution directory key from skill names (sorted, joined with "+").
fn resolution_key(skills: &[String]) -> String {
    let mut sorted = skills.to_vec();
    sorted.sort();
    sorted.join("+")
}

/// Find the resolution directory for a given skill combination.
pub fn find_resolution_dir(skills: &[String], project_root: &Path) -> Option<PathBuf> {
    let key = resolution_key(skills);

    // Check shipped resolutions first, then project-level
    for base_dir in &[SHIPPED_RESOLUTIONS_DIR, RESOLUTIONS_DIR] {
        let dir = project_root.join(base_dir).join(&key);
        if dir.exists() {
            return Some(dir);
        }
    }
    None
}

/// Load cached resolutions into the local git rerere cache.
/// Verifies file_hashes from meta.yaml match before loading each pair.
pub fn load_resolutions(
    skills: &[String],
    project_root: &Path,
    skill_dir: &Path,
) -> bool {
    let res_dir = match find_resolution_dir(skills, project_root) {
        Some(d) => d,
        None => return false,
    };

    let meta_path = res_dir.join("meta.yaml");
    if !meta_path.exists() {
        return false;
    }

    let meta: ResolutionMeta = match fs::read_to_string(&meta_path)
        .ok()
        .and_then(|c| serde_yaml::from_str(&c).ok())
    {
        Some(m) => m,
        None => return false,
    };

    if meta.input_hashes.is_empty() && meta.file_hashes.is_empty() {
        return false;
    }

    let pairs = find_preimage_pairs(&res_dir, &res_dir);
    if pairs.is_empty() {
        return false;
    }

    // Get git directory
    let git_d = match get_git_dir(project_root) {
        Some(d) => d,
        None => return false,
    };

    let rr_cache_dir = Path::new(&git_d).join("rr-cache");
    let mut loaded_any = false;

    for pair in &pairs {
        // Verify file_hashes
        let expected = match meta.file_hashes.get(&pair.rel_path) {
            Some(h) => h,
            None => continue,
        };

        let base_path = project_root
            .join(NANOCLAW_DIR)
            .join("base")
            .join(&pair.rel_path);
        let current_path = project_root.join(&pair.rel_path);
        let skill_modify_path = skill_dir.join("modify").join(&pair.rel_path);

        if !base_path.exists() || !current_path.exists() || !skill_modify_path.exists() {
            continue;
        }

        let base_hash = match compute_file_hash(&base_path) {
            Ok(h) => h,
            Err(_) => continue,
        };
        if base_hash != expected.base {
            continue;
        }

        let current_hash = match compute_file_hash(&current_path) {
            Ok(h) => h,
            Err(_) => continue,
        };
        if current_hash != expected.current {
            continue;
        }

        let skill_hash = match compute_file_hash(&skill_modify_path) {
            Ok(h) => h,
            Err(_) => continue,
        };
        if skill_hash != expected.skill {
            continue;
        }

        // Read preimage/resolution content
        let preimage_content = match fs::read_to_string(&pair.preimage) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let resolution_content = match fs::read_to_string(&pair.resolution) {
            Ok(c) => c,
            Err(_) => continue,
        };

        // Check for rerere hash sidecar
        let hash_sidecar = format!("{}.hash", pair.preimage.display());
        let hash_path = PathBuf::from(&hash_sidecar);
        if !hash_path.exists() {
            continue;
        }
        let hash = match fs::read_to_string(&hash_path) {
            Ok(h) if !h.trim().is_empty() => h.trim().to_string(),
            _ => continue,
        };

        // Create rr-cache entry
        let cache_dir = rr_cache_dir.join(&hash);
        if fs::create_dir_all(&cache_dir).is_err() {
            continue;
        }
        let _ = fs::write(cache_dir.join("preimage"), &preimage_content);
        let _ = fs::write(cache_dir.join("postimage"), &resolution_content);
        loaded_any = true;
    }

    loaded_any
}

/// Save conflict resolutions to the resolution cache.
pub fn save_resolution(
    skills: &[String],
    files: &[ResolutionFile],
    meta_partial: &PartialResolutionMeta,
    project_root: &Path,
) -> Result<()> {
    let key = resolution_key(skills);
    let res_dir = project_root.join(RESOLUTIONS_DIR).join(&key);

    // Get rr-cache directory
    let rr_cache_dir = get_git_dir(project_root).map(|d| Path::new(&d).join("rr-cache").to_path_buf());

    for file in files {
        let preimage_path = res_dir.join(format!("{}.preimage", file.rel_path));
        let resolution_path = res_dir.join(format!("{}.resolution", file.rel_path));

        if let Some(parent) = preimage_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&preimage_path, &file.preimage)?;
        fs::write(&resolution_path, &file.resolution)?;

        // Capture rerere hash
        if let Some(ref rr_dir) = rr_cache_dir {
            if rr_dir.exists() {
                if let Some(hash) = find_rerere_hash(rr_dir, &file.preimage) {
                    fs::write(format!("{}.hash", preimage_path.display()), hash)?;
                }
            }
        }
    }

    // Build file_hashes
    let mut file_hashes: BTreeMap<String, FileInputHashes> = BTreeMap::new();
    for file in files {
        file_hashes.insert(file.rel_path.clone(), file.input_hashes.clone());
    }

    let mut sorted_skills = skills.to_vec();
    sorted_skills.sort();

    let full_meta = ResolutionMeta {
        skills: sorted_skills,
        apply_order: meta_partial
            .apply_order
            .clone()
            .unwrap_or_else(|| skills.to_vec()),
        core_version: meta_partial.core_version.clone().unwrap_or_default(),
        resolved_at: meta_partial
            .resolved_at
            .clone()
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
        tested: meta_partial.tested.unwrap_or(false),
        test_passed: meta_partial.test_passed.unwrap_or(false),
        resolution_source: meta_partial
            .resolution_source
            .clone()
            .unwrap_or_else(|| "user".to_string()),
        input_hashes: meta_partial.input_hashes.clone().unwrap_or_default(),
        output_hash: meta_partial.output_hash.clone().unwrap_or_default(),
        file_hashes,
    };

    let meta_content = serde_yaml::to_string(&full_meta)?;
    fs::write(res_dir.join("meta.yaml"), meta_content)?;

    Ok(())
}

/// Remove all resolution cache entries.
pub fn clear_all_resolutions(project_root: &Path) -> Result<()> {
    let res_dir = project_root.join(RESOLUTIONS_DIR);
    if res_dir.exists() {
        fs::remove_dir_all(&res_dir)?;
        fs::create_dir_all(&res_dir)?;
    }
    Ok(())
}

// --- Helper types ---

pub struct ResolutionFile {
    pub rel_path: String,
    pub preimage: String,
    pub resolution: String,
    pub input_hashes: FileInputHashes,
}

pub struct PartialResolutionMeta {
    pub apply_order: Option<Vec<String>>,
    pub core_version: Option<String>,
    pub resolved_at: Option<String>,
    pub tested: Option<bool>,
    pub test_passed: Option<bool>,
    pub resolution_source: Option<String>,
    pub input_hashes: Option<BTreeMap<String, String>>,
    pub output_hash: Option<String>,
}

// --- Internal helpers ---

struct PreimagePair {
    rel_path: String,
    preimage: PathBuf,
    resolution: PathBuf,
}

fn find_preimage_pairs(dir: &Path, base_dir: &Path) -> Vec<PreimagePair> {
    let mut pairs = Vec::new();

    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return pairs,
    };

    for entry in entries.flatten() {
        let full_path = entry.path();

        if full_path.is_dir() {
            pairs.extend(find_preimage_pairs(&full_path, base_dir));
        } else if let Some(name) = full_path.file_name().and_then(|n| n.to_str()) {
            if name.ends_with(".preimage") && !name.ends_with(".preimage.hash") {
                let resolution_path = full_path
                    .to_string_lossy()
                    .replace(".preimage", ".resolution");
                let resolution = PathBuf::from(&resolution_path);
                if resolution.exists() {
                    let rel = full_path
                        .strip_prefix(base_dir)
                        .unwrap_or(&full_path)
                        .to_string_lossy()
                        .replace(".preimage", "");
                    pairs.push(PreimagePair {
                        rel_path: rel,
                        preimage: full_path,
                        resolution,
                    });
                }
            }
        }
    }

    pairs
}

fn find_rerere_hash(rr_cache_dir: &Path, preimage_content: &str) -> Option<String> {
    let entries = fs::read_dir(rr_cache_dir).ok()?;

    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let preimage_path = entry.path().join("preimage");
        if preimage_path.exists() {
            if let Ok(content) = fs::read_to_string(&preimage_path) {
                if content == preimage_content {
                    return entry.file_name().to_str().map(|s| s.to_string());
                }
            }
        }
    }
    None
}

fn get_git_dir(project_root: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(project_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let dir = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if Path::new(&dir).is_absolute() {
        Some(dir)
    } else {
        Some(project_root.join(&dir).to_string_lossy().to_string())
    }
}
