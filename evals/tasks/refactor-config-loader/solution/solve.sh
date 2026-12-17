#!/usr/bin/env bash
set -euo pipefail

cat > /app/src/merge.rs <<'RS'
use crate::{Environment, OverridePatch, ServiceConfig};

fn patch_matches(svc: &ServiceConfig, patch: &OverridePatch) -> bool {
    let env_ok = patch.target_env.is_none_or(|env| env == svc.env);
    let name_ok = patch
        .target_service
        .as_deref()
        .is_none_or(|name| name == svc.name);
    env_ok && name_ok
}

fn push_unique_non_empty(list: &mut Vec<String>, values: &[String]) {
    for value in values {
        if !value.trim().is_empty() && !list.iter().any(|existing| existing == value) {
            list.push(value.clone());
        }
    }
}

fn apply_scalars(svc: &mut ServiceConfig, patch: &OverridePatch) -> Result<(), String> {
    if let Some(replicas) = patch.replicas {
        if replicas == 0 && svc.env == Environment::Production {
            return Err(format!(
                "cannot scale production service '{}' to 0 replicas",
                svc.name
            ));
        }
        svc.replicas = replicas;
    }
    if let Some(cpu) = patch.cpu_millicores {
        if cpu == 0 {
            return Err(format!("invalid cpu_millicores=0 for '{}'", svc.name));
        }
        svc.cpu_millicores = cpu;
    }
    if let Some(mem) = patch.memory_mb {
        if mem == 0 {
            return Err(format!("invalid memory_mb=0 for '{}'", svc.name));
        }
        svc.memory_mb = mem;
    }
    if let Some(tls) = patch.tls_enabled {
        if !tls && svc.env == Environment::Production {
            return Err(format!(
                "cannot disable TLS in production for '{}'",
                svc.name
            ));
        }
        svc.tls_enabled = tls;
    }
    if let Some(canary) = patch.canary_percent {
        if canary > 100 {
            return Err(format!(
                "invalid canary_percent={} for '{}'",
                canary, svc.name
            ));
        }
        svc.canary_percent = canary;
    }
    if let Some(rb) = patch.auto_rollback {
        svc.auto_rollback = rb;
    }
    Ok(())
}

fn apply_collections(svc: &mut ServiceConfig, patch: &OverridePatch) -> Result<(), String> {
    for region in &patch.remove_regions {
        svc.regions.retain(|r| r != region);
    }
    push_unique_non_empty(&mut svc.regions, &patch.add_regions);

    for key in &patch.unset_env_vars {
        svc.env_vars.remove(key);
    }
    for (k, v) in &patch.set_env_vars {
        if k.trim().is_empty() {
            return Err(format!("empty env var key for '{}'", svc.name));
        }
        svc.env_vars.insert(k.clone(), v.clone());
    }
    push_unique_non_empty(&mut svc.secrets, &patch.add_secrets);
    Ok(())
}

/// Apply matching override patches in order to a list of service configs.
pub fn merge_overrides(
    base: &[ServiceConfig],
    patches: &[OverridePatch],
) -> Result<Vec<ServiceConfig>, String> {
    base.iter()
        .map(|svc| {
            let mut current = svc.clone();
            for patch in patches.iter().filter(|p| patch_matches(svc, p)) {
                apply_scalars(&mut current, patch)?;
                apply_collections(&mut current, patch)?;
            }
            Ok(current)
        })
        .collect()
}
RS

cat > /app/src/policy.rs <<'RS'
use crate::{Environment, PlanReport, ServiceConfig, Severity, ValidationIssue};

const MAX_CLUSTER_CPU_MILLICORES: u64 = 32_000;
const MAX_CLUSTER_MEMORY_MB: u64 = 65_536;

fn issue(
    code: &'static str,
    severity: Severity,
    service: &str,
    message: impl Into<String>,
) -> ValidationIssue {
    ValidationIssue {
        code,
        severity,
        service: service.to_string(),
        message: message.into(),
    }
}

fn check_identity_and_regions(svc: &ServiceConfig, issues: &mut Vec<ValidationIssue>) {
    if svc.name.trim().is_empty() {
        issues.push(issue(
            "EMPTY_NAME",
            Severity::Error,
            &svc.name,
            "service name must not be empty",
        ));
    }
    if svc.regions.is_empty() {
        issues.push(issue(
            "NO_REGIONS",
            Severity::Error,
            &svc.name,
            "service must declare at least one region",
        ));
    } else if svc.env == Environment::Production && svc.regions.len() < 2 {
        issues.push(issue(
            "PROD_SINGLE_REGION",
            Severity::Warning,
            &svc.name,
            "production service should span at least two regions",
        ));
    }
}

fn check_production_rules(svc: &ServiceConfig, issues: &mut Vec<ValidationIssue>) {
    if svc.replicas < 2 {
        issues.push(issue(
            "PROD_LOW_REPLICAS",
            Severity::Error,
            &svc.name,
            "production service requires at least 2 replicas",
        ));
    }
    if !svc.tls_enabled {
        issues.push(issue(
            "PROD_TLS_DISABLED",
            Severity::Error,
            &svc.name,
            "production service must enable TLS",
        ));
    }
    if !svc.auto_rollback {
        issues.push(issue(
            "PROD_NO_ROLLBACK",
            Severity::Warning,
            &svc.name,
            "production service should enable auto_rollback",
        ));
    }
    if svc.canary_percent == 0 {
        issues.push(issue(
            "PROD_NO_CANARY",
            Severity::Warning,
            &svc.name,
            "production service should define a canary percentage",
        ));
    } else if svc.canary_percent > 50 {
        issues.push(issue(
            "PROD_CANARY_TOO_HIGH",
            Severity::Error,
            &svc.name,
            "production canary_percent must not exceed 50",
        ));
    }
}

fn check_environment_rules(svc: &ServiceConfig, issues: &mut Vec<ValidationIssue>) {
    match svc.env {
        Environment::Production => check_production_rules(svc, issues),
        Environment::Staging => {
            if svc.replicas == 0 {
                issues.push(issue(
                    "STAGING_ZERO_REPLICAS",
                    Severity::Warning,
                    &svc.name,
                    "staging service has 0 replicas",
                ));
            }
            if !svc.tls_enabled {
                issues.push(issue(
                    "STAGING_TLS_DISABLED",
                    Severity::Warning,
                    &svc.name,
                    "staging service should enable TLS",
                ));
            }
        }
        Environment::Dev => {
            if svc.cpu_millicores > 8_000 || svc.memory_mb > 16_384 {
                issues.push(issue(
                    "DEV_OVERSIZED",
                    Severity::Warning,
                    &svc.name,
                    "dev service exceeds recommended per-replica resource bounds",
                ));
            }
        }
    }
}

fn looks_like_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.contains("SECRET") || upper.contains("PASSWORD") || upper.contains("TOKEN")
}

fn check_secret_env_vars(svc: &ServiceConfig, issues: &mut Vec<ValidationIssue>) {
    for (key, val) in &svc.env_vars {
        if !looks_like_secret_key(key) {
            continue;
        }
        let Some(ref_name) = val.strip_prefix("secret://") else {
            let (severity, msg) = if svc.env == Environment::Production {
                (
                    Severity::Error,
                    format!("env var '{key}' looks like a plaintext secret in production"),
                )
            } else {
                (
                    Severity::Warning,
                    format!("env var '{key}' looks like a plaintext secret"),
                )
            };
            issues.push(issue("PLAINTEXT_SECRET", severity, &svc.name, msg));
            continue;
        };
        if !svc.secrets.iter().any(|s| s == ref_name) {
            issues.push(issue(
                "UNDECLARED_SECRET_REF",
                Severity::Error,
                &svc.name,
                format!("env var '{key}' references undeclared secret '{ref_name}'"),
            ));
        }
    }
}

fn check_cluster_capacity(
    total_cpu: u64,
    total_mem: u64,
    issues: &mut Vec<ValidationIssue>,
) {
    if total_cpu > MAX_CLUSTER_CPU_MILLICORES {
        issues.push(issue(
            "CLUSTER_CPU_EXCEEDED",
            Severity::Error,
            "",
            format!("total CPU {total_cpu}m exceeds limit {MAX_CLUSTER_CPU_MILLICORES}m"),
        ));
    }
    if total_mem > MAX_CLUSTER_MEMORY_MB {
        issues.push(issue(
            "CLUSTER_MEM_EXCEEDED",
            Severity::Error,
            "",
            format!("total memory {total_mem}Mi exceeds limit {MAX_CLUSTER_MEMORY_MB}Mi"),
        ));
    }
}

/// Evaluate a deployment plan against release safety and capacity policies.
pub fn evaluate_plan(services: &[ServiceConfig]) -> PlanReport {
    let mut issues = Vec::new();
    if services.is_empty() {
        issues.push(issue(
            "EMPTY_PLAN",
            Severity::Error,
            "",
            "deployment plan contains no services",
        ));
        return PlanReport {
            approved: false,
            total_cpu_millicores: 0,
            total_memory_mb: 0,
            issues,
        };
    }

    let mut total_cpu = 0_u64;
    let mut total_mem = 0_u64;
    for svc in services {
        total_cpu += u64::from(svc.replicas) * u64::from(svc.cpu_millicores);
        total_mem += u64::from(svc.replicas) * u64::from(svc.memory_mb);
        check_identity_and_regions(svc, &mut issues);
        check_environment_rules(svc, &mut issues);
        check_secret_env_vars(svc, &mut issues);
    }
    check_cluster_capacity(total_cpu, total_mem, &mut issues);

    let approved = !issues.iter().any(|i| i.severity == Severity::Error);
    PlanReport {
        approved,
        total_cpu_millicores: total_cpu,
        total_memory_mb: total_mem,
        issues,
    }
}
RS
