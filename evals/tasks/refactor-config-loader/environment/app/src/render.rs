use crate::{PlanReport, Severity};

/// Render a human-readable summary of a deployment plan report.
pub fn render_report(report: &PlanReport) -> String {
    let status = if report.approved { "APPROVED" } else { "BLOCKED" };
    let errors = report
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .count();
    let warnings = report
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Warning)
        .count();
    format!(
        "{status} cpu={}m mem={}Mi errors={} warnings={}",
        report.total_cpu_millicores, report.total_memory_mb, errors, warnings
    )
}
