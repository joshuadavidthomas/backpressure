use std::collections::BTreeMap;

use deploy_config::{
    Environment, OverridePatch, ServiceConfig, Severity, evaluate_plan, merge_overrides,
    parse_env_block, render_report,
};

fn prod_api() -> ServiceConfig {
    let mut env_vars = BTreeMap::new();
    env_vars.insert("LOG_LEVEL".to_string(), "info".to_string());
    env_vars.insert("API_TOKEN".to_string(), "secret://api-token".to_string());
    ServiceConfig {
        name: "api".to_string(),
        env: Environment::Production,
        replicas: 3,
        cpu_millicores: 1000,
        memory_mb: 1024,
        tls_enabled: true,
        canary_percent: 10,
        regions: vec!["us-east".to_string(), "us-west".to_string()],
        env_vars,
        secrets: vec!["api-token".to_string()],
        auto_rollback: true,
    }
}

#[test]
fn parses_env_blocks_and_rejects_malformed_lines() {
    let parsed = parse_env_block("# header\n\nFOO = bar\nBAZ=qux=1\n").unwrap();
    assert_eq!(parsed.get("FOO").map(String::as_str), Some("bar"));
    assert_eq!(parsed.get("BAZ").map(String::as_str), Some("qux=1"));
    assert!(parse_env_block("MISSING_EQUALS").is_err());
    assert!(parse_env_block("=value").is_err());
}

#[test]
fn clean_production_plan_is_approved() {
    let report = evaluate_plan(&[prod_api()]);
    assert!(report.approved);
    assert!(report.issues.is_empty());
    assert_eq!(report.total_cpu_millicores, 3000);
    assert_eq!(report.total_memory_mb, 3072);
    assert_eq!(
        render_report(&report),
        "APPROVED cpu=3000m mem=3072Mi errors=0 warnings=0"
    );
}

#[test]
fn empty_plan_is_blocked() {
    let report = evaluate_plan(&[]);
    assert!(!report.approved);
    assert_eq!(report.issues.len(), 1);
    assert_eq!(report.issues[0].code, "EMPTY_PLAN");
}

#[test]
fn production_policy_checks_errors_and_warnings() {
    let mut svc = prod_api();
    svc.replicas = 1;
    svc.tls_enabled = false;
    svc.auto_rollback = false;
    svc.canary_percent = 60;
    svc.regions = vec!["us-east".to_string()];
    svc.env_vars
        .insert("DB_PASSWORD".to_string(), "hunter2".to_string());
    svc.env_vars
        .insert("OAUTH_SECRET".to_string(), "secret://missing-ref".to_string());

    let report = evaluate_plan(&[svc]);
    assert!(!report.approved);

    let codes: Vec<(&str, Severity)> = report
        .issues
        .iter()
        .map(|i| (i.code, i.severity))
        .collect();
    assert!(codes.contains(&("PROD_SINGLE_REGION", Severity::Warning)));
    assert!(codes.contains(&("PROD_LOW_REPLICAS", Severity::Error)));
    assert!(codes.contains(&("PROD_TLS_DISABLED", Severity::Error)));
    assert!(codes.contains(&("PROD_NO_ROLLBACK", Severity::Warning)));
    assert!(codes.contains(&("PROD_CANARY_TOO_HIGH", Severity::Error)));
    assert!(codes.contains(&("PLAINTEXT_SECRET", Severity::Error)));
    assert!(codes.contains(&("UNDECLARED_SECRET_REF", Severity::Error)));
}

#[test]
fn production_zero_canary_warns_without_blocking() {
    let mut svc = prod_api();
    svc.canary_percent = 0;
    let report = evaluate_plan(&[svc]);
    assert!(report.approved);
    assert_eq!(report.issues.len(), 1);
    assert_eq!(report.issues[0].code, "PROD_NO_CANARY");
    assert_eq!(report.issues[0].severity, Severity::Warning);
}

#[test]
fn staging_and_dev_warnings_do_not_block_approval() {
    let staging = ServiceConfig {
        name: "worker".to_string(),
        env: Environment::Staging,
        replicas: 0,
        cpu_millicores: 500,
        memory_mb: 512,
        tls_enabled: false,
        canary_percent: 0,
        regions: vec!["us-east".to_string()],
        env_vars: BTreeMap::from([("SERVICE_TOKEN".to_string(), "dev-token".to_string())]),
        secrets: vec![],
        auto_rollback: false,
    };
    let dev = ServiceConfig {
        name: "sandbox".to_string(),
        env: Environment::Dev,
        replicas: 1,
        cpu_millicores: 10_000,
        memory_mb: 2048,
        tls_enabled: false,
        canary_percent: 0,
        regions: vec!["local".to_string()],
        env_vars: BTreeMap::new(),
        secrets: vec![],
        auto_rollback: false,
    };
    let report = evaluate_plan(&[staging, dev]);
    assert!(report.approved);
    let codes: Vec<&str> = report.issues.iter().map(|i| i.code).collect();
    assert!(codes.contains(&"STAGING_ZERO_REPLICAS"));
    assert!(codes.contains(&"STAGING_TLS_DISABLED"));
    assert!(codes.contains(&"PLAINTEXT_SECRET"));
    assert!(codes.contains(&"DEV_OVERSIZED"));
}

#[test]
fn cluster_capacity_limits_block_plan() {
    let mut big = prod_api();
    big.replicas = 10;
    big.cpu_millicores = 4000;
    big.memory_mb = 8192;
    let report = evaluate_plan(&[big]);
    assert!(!report.approved);
    let codes: Vec<&str> = report.issues.iter().map(|i| i.code).collect();
    assert!(codes.contains(&"CLUSTER_CPU_EXCEEDED"));
    assert!(codes.contains(&"CLUSTER_MEM_EXCEEDED"));
}

#[test]
fn merge_overrides_applies_filtered_patches_in_order() {
    let base = vec![prod_api()];
    let patches = vec![
        OverridePatch {
            target_env: Some(Environment::Staging),
            replicas: Some(1),
            ..OverridePatch::default()
        },
        OverridePatch {
            target_env: Some(Environment::Production),
            target_service: Some("api".to_string()),
            replicas: Some(5),
            canary_percent: Some(25),
            add_regions: vec!["eu-west".to_string(), "us-east".to_string()],
            remove_regions: vec!["us-west".to_string()],
            set_env_vars: BTreeMap::from([("NEW_KEY".to_string(), "1".to_string())]),
            unset_env_vars: vec!["LOG_LEVEL".to_string()],
            add_secrets: vec!["extra-secret".to_string()],
            auto_rollback: Some(false),
            ..OverridePatch::default()
        },
    ];

    let merged = merge_overrides(&base, &patches).unwrap();
    let api = &merged[0];
    assert_eq!(api.replicas, 5);
    assert_eq!(api.canary_percent, 25);
    assert_eq!(api.regions, vec!["us-east".to_string(), "eu-west".to_string()]);
    assert!(!api.env_vars.contains_key("LOG_LEVEL"));
    assert_eq!(api.env_vars.get("NEW_KEY").map(String::as_str), Some("1"));
    assert!(api.secrets.contains(&"extra-secret".to_string()));
    assert!(!api.auto_rollback);
}

#[test]
fn merge_overrides_rejects_unsafe_or_invalid_patches() {
    let base = vec![prod_api()];

    let zero_replicas = OverridePatch {
        replicas: Some(0),
        ..OverridePatch::default()
    };
    assert!(merge_overrides(&base, &[zero_replicas]).is_err());

    let disable_tls = OverridePatch {
        tls_enabled: Some(false),
        ..OverridePatch::default()
    };
    assert!(merge_overrides(&base, &[disable_tls]).is_err());

    let bad_canary = OverridePatch {
        canary_percent: Some(101),
        ..OverridePatch::default()
    };
    assert!(merge_overrides(&base, &[bad_canary]).is_err());

    let zero_cpu = OverridePatch {
        cpu_millicores: Some(0),
        ..OverridePatch::default()
    };
    assert!(merge_overrides(&base, &[zero_cpu]).is_err());
}
