use regex::Regex;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::error::{Result, SkillsError};

/// Compare version parts for semver-aware dependency resolution.
fn compare_version_parts(a: &[i64], b: &[i64]) -> i64 {
    let len = a.len().max(b.len());
    for i in 0..len {
        let va = a.get(i).copied().unwrap_or(0);
        let vb = b.get(i).copied().unwrap_or(0);
        if va != vb {
            return va - vb;
        }
    }
    0
}

/// Check if two version ranges are compatible and resolve to the higher one.
pub fn are_ranges_compatible(existing: &str, requested: &str) -> (bool, String) {
    if existing == requested {
        return (true, existing.to_string());
    }

    // Both start with ^
    if existing.starts_with('^') && requested.starts_with('^') {
        let e_parts: Vec<i64> = existing[1..]
            .split('.')
            .map(|s| s.parse().unwrap_or(0))
            .collect();
        let r_parts: Vec<i64> = requested[1..]
            .split('.')
            .map(|s| s.parse().unwrap_or(0))
            .collect();

        if e_parts.first() != r_parts.first() {
            return (false, existing.to_string());
        }
        // Same major — take the higher version
        let resolved = if compare_version_parts(&e_parts, &r_parts) >= 0 {
            existing
        } else {
            requested
        };
        return (true, resolved.to_string());
    }

    // Both start with ~
    if existing.starts_with('~') && requested.starts_with('~') {
        let e_parts: Vec<i64> = existing[1..]
            .split('.')
            .map(|s| s.parse().unwrap_or(0))
            .collect();
        let r_parts: Vec<i64> = requested[1..]
            .split('.')
            .map(|s| s.parse().unwrap_or(0))
            .collect();

        if e_parts.first() != r_parts.first() || e_parts.get(1) != r_parts.get(1) {
            return (false, existing.to_string());
        }
        let resolved = if compare_version_parts(&e_parts, &r_parts) >= 0 {
            existing
        } else {
            requested
        };
        return (true, resolved.to_string());
    }

    // Mismatched prefixes or anything else
    (false, existing.to_string())
}

/// Merge npm dependencies into package.json.
pub fn merge_npm_dependencies(
    package_json_path: &Path,
    new_deps: &BTreeMap<String, String>,
) -> Result<()> {
    let content = fs::read_to_string(package_json_path)?;
    let mut pkg: serde_json::Map<String, JsonValue> = serde_json::from_str(&content)?;

    // Read devDependencies before taking mutable borrow on dependencies
    let dev_deps: BTreeMap<String, String> = pkg
        .get("devDependencies")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let deps = pkg
        .entry("dependencies")
        .or_insert_with(|| JsonValue::Object(serde_json::Map::new()));

    let deps_obj = deps
        .as_object_mut()
        .ok_or_else(|| SkillsError::Other("dependencies is not an object".into()))?;

    for (name, version) in new_deps {
        let existing = deps_obj
            .get(name)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| dev_deps.get(name).cloned());

        if let Some(existing_ver) = existing {
            if existing_ver != *version {
                let (compatible, resolved) = are_ranges_compatible(&existing_ver, version);
                if !compatible {
                    return Err(SkillsError::DependencyConflict {
                        name: name.clone(),
                        existing: existing_ver,
                        requested: version.clone(),
                    });
                }
                deps_obj.insert(name.clone(), JsonValue::String(resolved));
            }
        } else {
            deps_obj.insert(name.clone(), JsonValue::String(version.clone()));
        }
    }

    // Sort dependencies for deterministic output
    let sorted: BTreeMap<String, String> = deps_obj
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect();
    *deps_obj = sorted
        .into_iter()
        .map(|(k, v)| (k, JsonValue::String(v)))
        .collect();

    // Sort devDependencies too if present
    if let Some(dev) = pkg.get_mut("devDependencies") {
        if let Some(dev_obj) = dev.as_object() {
            let sorted_dev: BTreeMap<String, String> = dev_obj
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
            *dev = JsonValue::Object(
                sorted_dev
                    .into_iter()
                    .map(|(k, v)| (k, JsonValue::String(v)))
                    .collect(),
            );
        }
    }

    let output = serde_json::to_string_pretty(&pkg)? + "\n";
    fs::write(package_json_path, output)?;
    Ok(())
}

/// Merge env variable additions into .env.example.
pub fn merge_env_additions(env_path: &Path, additions: &[String]) -> Result<()> {
    let mut content = if env_path.exists() {
        fs::read_to_string(env_path)?
    } else {
        String::new()
    };

    let re = Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)=").unwrap();
    let existing_vars: BTreeSet<String> = content
        .lines()
        .filter_map(|line| re.captures(line).map(|c| c[1].to_string()))
        .collect();

    let new_vars: Vec<&String> = additions
        .iter()
        .filter(|v| !existing_vars.contains(v.as_str()))
        .collect();

    if new_vars.is_empty() {
        return Ok(());
    }

    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str("\n# Added by skill\n");
    for v in new_vars {
        content.push_str(&format!("{}=\n", v));
    }

    fs::write(env_path, content)?;
    Ok(())
}

/// Extract host port from a port mapping string like "8080:80".
fn extract_host_port(mapping: &str) -> Option<String> {
    let parts: Vec<&str> = mapping.split(':').collect();
    if parts.len() >= 2 {
        Some(parts[0].to_string())
    } else {
        None
    }
}

/// Merge docker-compose services into a compose file.
pub fn merge_docker_compose_services(
    compose_path: &Path,
    services: &BTreeMap<String, serde_yaml::Value>,
) -> Result<()> {
    let mut compose: serde_yaml::Value = if compose_path.exists() {
        let content = fs::read_to_string(compose_path)?;
        serde_yaml::from_str(&content).unwrap_or(serde_yaml::Value::Mapping(Default::default()))
    } else {
        let mut map = serde_yaml::Mapping::new();
        map.insert(
            serde_yaml::Value::String("version".into()),
            serde_yaml::Value::String("3".into()),
        );
        serde_yaml::Value::Mapping(map)
    };

    let compose_map = compose
        .as_mapping_mut()
        .ok_or_else(|| SkillsError::Other("compose file is not a mapping".into()))?;

    // Ensure services key exists
    if !compose_map.contains_key(&serde_yaml::Value::String("services".into())) {
        compose_map.insert(
            serde_yaml::Value::String("services".into()),
            serde_yaml::Value::Mapping(Default::default()),
        );
    }

    let services_val = compose_map
        .get_mut(&serde_yaml::Value::String("services".into()))
        .unwrap();
    let existing_services = services_val
        .as_mapping_mut()
        .ok_or_else(|| SkillsError::Other("services is not a mapping".into()))?;

    // Collect used host ports
    let mut used_ports = BTreeSet::new();
    for (_, svc) in existing_services.iter() {
        if let Some(ports) = svc.get("ports").and_then(|p| p.as_sequence()) {
            for p in ports {
                let port_str = match p {
                    serde_yaml::Value::String(s) => s.clone(),
                    serde_yaml::Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                if let Some(host) = extract_host_port(&port_str) {
                    used_ports.insert(host);
                }
            }
        }
    }

    // Add new services with port collision check
    for (name, definition) in services {
        let key = serde_yaml::Value::String(name.clone());
        if existing_services.contains_key(&key) {
            continue; // skip existing
        }

        if let Some(ports) = definition.get("ports").and_then(|p| p.as_sequence()) {
            for p in ports {
                let port_str = match p {
                    serde_yaml::Value::String(s) => s.clone(),
                    serde_yaml::Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                if let Some(host) = extract_host_port(&port_str) {
                    if used_ports.contains(&host) {
                        return Err(SkillsError::PortCollision {
                            port: host,
                            service: name.clone(),
                        });
                    }
                    used_ports.insert(host);
                }
            }
        }

        existing_services.insert(key, definition.clone());
    }

    let output = serde_yaml::to_string(&compose)?;
    fs::write(compose_path, output)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compatible_caret_ranges() {
        let (ok, resolved) = are_ranges_compatible("^1.2.3", "^1.5.0");
        assert!(ok);
        assert_eq!(resolved, "^1.5.0");
    }

    #[test]
    fn test_incompatible_caret_ranges() {
        let (ok, _) = are_ranges_compatible("^1.2.3", "^2.0.0");
        assert!(!ok);
    }

    #[test]
    fn test_exact_match() {
        let (ok, resolved) = are_ranges_compatible("^1.2.3", "^1.2.3");
        assert!(ok);
        assert_eq!(resolved, "^1.2.3");
    }
}
