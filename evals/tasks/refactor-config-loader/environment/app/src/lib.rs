pub mod merge;
pub mod parser;
pub mod policy;
pub mod render;

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Dev,
    Staging,
    Production,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    pub name: String,
    pub env: Environment,
    pub replicas: u32,
    pub cpu_millicores: u32,
    pub memory_mb: u32,
    pub tls_enabled: bool,
    pub canary_percent: u8,
    pub regions: Vec<String>,
    pub env_vars: BTreeMap<String, String>,
    pub secrets: Vec<String>,
    pub auto_rollback: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverridePatch {
    pub target_env: Option<Environment>,
    pub target_service: Option<String>,
    pub replicas: Option<u32>,
    pub cpu_millicores: Option<u32>,
    pub memory_mb: Option<u32>,
    pub tls_enabled: Option<bool>,
    pub canary_percent: Option<u8>,
    pub add_regions: Vec<String>,
    pub remove_regions: Vec<String>,
    pub set_env_vars: BTreeMap<String, String>,
    pub unset_env_vars: Vec<String>,
    pub add_secrets: Vec<String>,
    pub auto_rollback: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    pub code: &'static str,
    pub severity: Severity,
    pub service: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanReport {
    pub approved: bool,
    pub total_cpu_millicores: u64,
    pub total_memory_mb: u64,
    pub issues: Vec<ValidationIssue>,
}

pub use merge::merge_overrides;
pub use parser::parse_env_block;
pub use policy::evaluate_plan;
pub use render::render_report;
