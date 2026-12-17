use crate::{Environment, PlanReport, ServiceConfig, Severity, ValidationIssue};

const MAX_CLUSTER_CPU_MILLICORES: u64 = 32_000;
const MAX_CLUSTER_MEMORY_MB: u64 = 65_536;

/// Evaluate a deployment plan against release safety and capacity policies.
pub fn evaluate_plan(services: &[ServiceConfig]) -> PlanReport {
    let mut issues: Vec<ValidationIssue> = Vec::new();
    let mut total_cpu: u64 = 0;
    let mut total_mem: u64 = 0;

    if services.is_empty() {
        issues.push(ValidationIssue {
            code: "EMPTY_PLAN",
            severity: Severity::Error,
            service: String::new(),
            message: "deployment plan contains no services".to_string(),
        });
    } else {
        for svc in services {
            let svc_cpu = u64::from(svc.replicas) * u64::from(svc.cpu_millicores);
            let svc_mem = u64::from(svc.replicas) * u64::from(svc.memory_mb);
            total_cpu += svc_cpu;
            total_mem += svc_mem;

            if svc.name.trim().is_empty() {
                issues.push(ValidationIssue {
                    code: "EMPTY_NAME",
                    severity: Severity::Error,
                    service: svc.name.clone(),
                    message: "service name must not be empty".to_string(),
                });
            }

            if svc.regions.is_empty() {
                issues.push(ValidationIssue {
                    code: "NO_REGIONS",
                    severity: Severity::Error,
                    service: svc.name.clone(),
                    message: "service must declare at least one region".to_string(),
                });
            } else {
                if svc.env == Environment::Production {
                    if svc.regions.len() < 2 {
                        issues.push(ValidationIssue {
                            code: "PROD_SINGLE_REGION",
                            severity: Severity::Warning,
                            service: svc.name.clone(),
                            message: "production service should span at least two regions"
                                .to_string(),
                        });
                    }
                }
            }

            if svc.env == Environment::Production {
                if svc.replicas < 2 {
                    issues.push(ValidationIssue {
                        code: "PROD_LOW_REPLICAS",
                        severity: Severity::Error,
                        service: svc.name.clone(),
                        message: "production service requires at least 2 replicas".to_string(),
                    });
                }
                if !svc.tls_enabled {
                    issues.push(ValidationIssue {
                        code: "PROD_TLS_DISABLED",
                        severity: Severity::Error,
                        service: svc.name.clone(),
                        message: "production service must enable TLS".to_string(),
                    });
                }
                if !svc.auto_rollback {
                    issues.push(ValidationIssue {
                        code: "PROD_NO_ROLLBACK",
                        severity: Severity::Warning,
                        service: svc.name.clone(),
                        message: "production service should enable auto_rollback".to_string(),
                    });
                }
                if svc.canary_percent == 0 {
                    issues.push(ValidationIssue {
                        code: "PROD_NO_CANARY",
                        severity: Severity::Warning,
                        service: svc.name.clone(),
                        message: "production service should define a canary percentage".to_string(),
                    });
                } else {
                    if svc.canary_percent > 50 {
                        issues.push(ValidationIssue {
                            code: "PROD_CANARY_TOO_HIGH",
                            severity: Severity::Error,
                            service: svc.name.clone(),
                            message: "production canary_percent must not exceed 50".to_string(),
                        });
                    }
                }
            } else {
                if svc.env == Environment::Staging {
                    if svc.replicas == 0 {
                        issues.push(ValidationIssue {
                            code: "STAGING_ZERO_REPLICAS",
                            severity: Severity::Warning,
                            service: svc.name.clone(),
                            message: "staging service has 0 replicas".to_string(),
                        });
                    }
                    if !svc.tls_enabled {
                        issues.push(ValidationIssue {
                            code: "STAGING_TLS_DISABLED",
                            severity: Severity::Warning,
                            service: svc.name.clone(),
                            message: "staging service should enable TLS".to_string(),
                        });
                    }
                }
            }

            for (key, val) in &svc.env_vars {
                let upper = key.to_ascii_uppercase();
                if upper.contains("SECRET")
                    || upper.contains("PASSWORD")
                    || upper.contains("TOKEN")
                {
                    if !val.starts_with("secret://") {
                        if svc.env == Environment::Production {
                            issues.push(ValidationIssue {
                                code: "PLAINTEXT_SECRET",
                                severity: Severity::Error,
                                service: svc.name.clone(),
                                message: format!(
                                    "env var '{key}' looks like a plaintext secret in production"
                                ),
                            });
                        } else {
                            issues.push(ValidationIssue {
                                code: "PLAINTEXT_SECRET",
                                severity: Severity::Warning,
                                service: svc.name.clone(),
                                message: format!("env var '{key}' looks like a plaintext secret"),
                            });
                        }
                    } else {
                        let ref_name = val.trim_start_matches("secret://");
                        if !svc.secrets.iter().any(|s| s == ref_name) {
                            issues.push(ValidationIssue {
                                code: "UNDECLARED_SECRET_REF",
                                severity: Severity::Error,
                                service: svc.name.clone(),
                                message: format!(
                                    "env var '{key}' references undeclared secret '{ref_name}'"
                                ),
                            });
                        }
                    }
                }
            }

            if svc.cpu_millicores > 8_000 || svc.memory_mb > 16_384 {
                if svc.env == Environment::Dev {
                    issues.push(ValidationIssue {
                        code: "DEV_OVERSIZED",
                        severity: Severity::Warning,
                        service: svc.name.clone(),
                        message: "dev service exceeds recommended per-replica resource bounds"
                            .to_string(),
                    });
                }
            }
        }

        if total_cpu > MAX_CLUSTER_CPU_MILLICORES {
            issues.push(ValidationIssue {
                code: "CLUSTER_CPU_EXCEEDED",
                severity: Severity::Error,
                service: String::new(),
                message: format!(
                    "total CPU {}m exceeds limit {}m",
                    total_cpu, MAX_CLUSTER_CPU_MILLICORES
                ),
            });
        }
        if total_mem > MAX_CLUSTER_MEMORY_MB {
            issues.push(ValidationIssue {
                code: "CLUSTER_MEM_EXCEEDED",
                severity: Severity::Error,
                service: String::new(),
                message: format!(
                    "total memory {}Mi exceeds limit {}Mi",
                    total_mem, MAX_CLUSTER_MEMORY_MB
                ),
            });
        }
    }

    let approved = !issues.iter().any(|i| i.severity == Severity::Error);
    PlanReport {
        approved,
        total_cpu_millicores: total_cpu,
        total_memory_mb: total_mem,
        issues,
    }
}
