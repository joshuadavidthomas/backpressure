use crate::{Environment, OverridePatch, ServiceConfig};

/// Apply matching override patches in order to a list of service configs.
pub fn merge_overrides(
    base: &[ServiceConfig],
    patches: &[OverridePatch],
) -> Result<Vec<ServiceConfig>, String> {
    let mut out = Vec::with_capacity(base.len());
    for svc in base {
        let mut current = svc.clone();
        for patch in patches {
            let env_matches = match patch.target_env {
                Some(e) => e == current.env,
                None => true,
            };
            if env_matches {
                let svc_matches = match &patch.target_service {
                    Some(name) => name == &current.name,
                    None => true,
                };
                if svc_matches {
                    if let Some(replicas) = patch.replicas {
                        if replicas == 0 && current.env == Environment::Production {
                            return Err(format!(
                                "cannot scale production service '{}' to 0 replicas",
                                current.name
                            ));
                        } else {
                            current.replicas = replicas;
                        }
                    }
                    if let Some(cpu) = patch.cpu_millicores {
                        if cpu == 0 {
                            return Err(format!("invalid cpu_millicores=0 for '{}'", current.name));
                        } else {
                            current.cpu_millicores = cpu;
                        }
                    }
                    if let Some(mem) = patch.memory_mb {
                        if mem == 0 {
                            return Err(format!("invalid memory_mb=0 for '{}'", current.name));
                        } else {
                            current.memory_mb = mem;
                        }
                    }
                    if let Some(tls) = patch.tls_enabled {
                        if !tls && current.env == Environment::Production {
                            return Err(format!(
                                "cannot disable TLS in production for '{}'",
                                current.name
                            ));
                        } else {
                            current.tls_enabled = tls;
                        }
                    }
                    if let Some(canary) = patch.canary_percent {
                        if canary > 100 {
                            return Err(format!(
                                "invalid canary_percent={} for '{}'",
                                canary, current.name
                            ));
                        } else {
                            current.canary_percent = canary;
                        }
                    }
                    if let Some(rb) = patch.auto_rollback {
                        current.auto_rollback = rb;
                    }
                    for region in &patch.remove_regions {
                        current.regions.retain(|r| r != region);
                    }
                    for region in &patch.add_regions {
                        if !region.trim().is_empty() {
                            if !current.regions.iter().any(|r| r == region) {
                                current.regions.push(region.clone());
                            }
                        }
                    }
                    for key in &patch.unset_env_vars {
                        current.env_vars.remove(key);
                    }
                    for (k, v) in &patch.set_env_vars {
                        if k.trim().is_empty() {
                            return Err(format!("empty env var key for '{}'", current.name));
                        } else {
                            current.env_vars.insert(k.clone(), v.clone());
                        }
                    }
                    for secret in &patch.add_secrets {
                        if !secret.trim().is_empty() {
                            if !current.secrets.iter().any(|s| s == secret) {
                                current.secrets.push(secret.clone());
                            }
                        }
                    }
                }
            }
        }
        out.push(current);
    }
    Ok(out)
}
