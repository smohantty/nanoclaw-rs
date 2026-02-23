use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process;

use clap::Parser;
use nanoclaw_skills_engine::{
    apply::apply_skill,
    constants::NANOCLAW_DIR,
    init::init_nanoclaw_dir,
    replay::{find_skill_dir, replay_skills, ReplayOptions},
    state::{compute_file_hash, read_state},
    uninstall::uninstall_skill,
};

#[derive(Parser)]
#[command(name = "nanoclaw-skills", version, about = "NanoClaw Skill Engine — deterministic skill composition via git three-way merge")]
enum Cli {
    /// Initialize .nanoclaw/ directory structure and snapshot the base
    Init,

    /// Apply a skill from a skill package directory
    Apply {
        /// Path to the skill package directory
        skill_dir: PathBuf,
    },

    /// Show applied skills and detect drift
    Status,

    /// Remove a skill and replay remaining skills
    Uninstall {
        /// Name of the skill to remove
        skill_name: String,
    },

    /// Deterministic replay of all skills from state.yaml
    Replay,
}

fn main() {
    let cli = Cli::parse();
    let project_root = std::env::current_dir().unwrap_or_else(|e| {
        eprintln!("Error: cannot determine current directory: {}", e);
        process::exit(1);
    });

    let result = match cli {
        Cli::Init => cmd_init(&project_root),
        Cli::Apply { skill_dir } => cmd_apply(&project_root, &skill_dir),
        Cli::Status => cmd_status(&project_root),
        Cli::Uninstall { skill_name } => cmd_uninstall(&project_root, &skill_name),
        Cli::Replay => cmd_replay(&project_root),
    };

    if let Err(e) = result {
        eprintln!("Error: {}", e);
        process::exit(1);
    }
}

fn cmd_init(project_root: &PathBuf) -> anyhow::Result<()> {
    init_nanoclaw_dir(project_root)?;
    println!("Initialized .nanoclaw/ directory");
    println!("  Base snapshot created");

    let state = read_state(project_root)?;
    println!("  Core version: {}", state.core_version);
    println!("  Skills system version: {}", state.skills_system_version);
    Ok(())
}

fn cmd_apply(project_root: &PathBuf, skill_dir: &PathBuf) -> anyhow::Result<()> {
    let abs_skill_dir = if skill_dir.is_absolute() {
        skill_dir.clone()
    } else {
        project_root.join(skill_dir)
    };

    println!("Applying skill from {}...", abs_skill_dir.display());
    let result = apply_skill(&abs_skill_dir, project_root)?;

    if result.success {
        println!("Successfully applied skill: {} v{}", result.skill, result.version);
        if let Some(ref changes) = result.untracked_changes {
            println!("  Drift reconciled in: {}", changes.join(", "));
        }
    } else {
        eprintln!("Failed to apply skill: {} v{}", result.skill, result.version);
        if let Some(ref error) = result.error {
            eprintln!("  {}", error);
        }
        if let Some(ref conflicts) = result.merge_conflicts {
            eprintln!("  Merge conflicts in: {}", conflicts.join(", "));
            if result.backup_pending == Some(true) {
                eprintln!("  Backup is pending — resolve conflicts manually");
            }
        }
        process::exit(1);
    }
    Ok(())
}

fn cmd_status(project_root: &PathBuf) -> anyhow::Result<()> {
    let nanoclaw_dir = project_root.join(NANOCLAW_DIR);
    if !nanoclaw_dir.exists() {
        eprintln!("Not initialized. Run `nanoclaw-skills init` first.");
        process::exit(1);
    }

    let state = read_state(project_root)?;
    println!("NanoClaw Skills Engine Status");
    println!("  Skills system version: {}", state.skills_system_version);
    println!("  Core version: {}", state.core_version);
    println!();

    if state.applied_skills.is_empty() {
        println!("No skills applied.");
    } else {
        println!("Applied skills ({}):", state.applied_skills.len());
        for skill in &state.applied_skills {
            println!(
                "  {} v{} (applied {})",
                skill.name, skill.version, skill.applied_at
            );

            // Detect drift
            let mut drift_count = 0;
            for (file_path, expected_hash) in &skill.file_hashes {
                let abs_path = project_root.join(file_path);
                if abs_path.exists() {
                    if let Ok(current_hash) = compute_file_hash(&abs_path) {
                        if current_hash != *expected_hash {
                            drift_count += 1;
                            println!("    DRIFT: {}", file_path);
                        }
                    }
                } else {
                    println!("    MISSING: {}", file_path);
                }
            }
            if drift_count == 0 {
                println!("    (no drift detected)");
            }
        }
    }

    if let Some(ref rebased_at) = state.rebased_at {
        println!();
        println!("Rebased at: {}", rebased_at);
    }

    Ok(())
}

fn cmd_uninstall(project_root: &PathBuf, skill_name: &str) -> anyhow::Result<()> {
    println!("Uninstalling skill: {}...", skill_name);
    let result = uninstall_skill(skill_name, project_root)?;

    if result.success {
        println!("Successfully uninstalled: {}", skill_name);
        if let Some(ref results) = result.replay_results {
            for (name, passed) in results {
                println!(
                    "  {} tests: {}",
                    name,
                    if *passed { "PASSED" } else { "FAILED" }
                );
            }
        }
    } else {
        if let Some(ref warning) = result.custom_patch_warning {
            eprintln!("Warning: {}", warning);
        }
        if let Some(ref error) = result.error {
            eprintln!("Error: {}", error);
        }
        process::exit(1);
    }
    Ok(())
}

fn cmd_replay(project_root: &PathBuf) -> anyhow::Result<()> {
    let state = read_state(project_root)?;

    if state.applied_skills.is_empty() {
        println!("No skills to replay.");
        return Ok(());
    }

    let skill_names: Vec<String> = state.applied_skills.iter().map(|s| s.name.clone()).collect();
    println!("Replaying {} skills...", skill_names.len());

    // Locate all skill directories
    let mut skill_dirs: BTreeMap<String, PathBuf> = BTreeMap::new();
    for name in &skill_names {
        match find_skill_dir(name, project_root) {
            Some(dir) => {
                skill_dirs.insert(name.clone(), dir);
            }
            None => {
                eprintln!(
                    "Error: Cannot find skill package for \"{}\" in .claude/skills/",
                    name
                );
                process::exit(1);
            }
        }
    }

    let result = replay_skills(&ReplayOptions {
        skills: skill_names,
        skill_dirs,
        project_root: project_root.clone(),
    })?;

    if result.success {
        println!("Replay complete.");
        for (name, r) in &result.per_skill {
            println!(
                "  {}: {}",
                name,
                if r.success { "OK" } else { "FAILED" }
            );
        }
    } else {
        eprintln!("Replay failed.");
        if let Some(ref conflicts) = result.merge_conflicts {
            eprintln!("  Merge conflicts: {}", conflicts.join(", "));
        }
        if let Some(ref error) = result.error {
            eprintln!("  {}", error);
        }
        process::exit(1);
    }

    Ok(())
}
