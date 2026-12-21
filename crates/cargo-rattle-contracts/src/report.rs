use rattle_ir::ManifestSummary;

use crate::scanner::{Diagnostic, Severity};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
    Github,
}

fn escape_github_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn escape_github_prop(s: &str) -> String {
    escape_github_data(s)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

pub fn render_diagnostics(
    diags: &[Diagnostic],
    summary: &ManifestSummary,
    format: OutputFormat,
) -> Result<String, String> {
    match format {
        OutputFormat::Text => {
            let mut out = String::new();
            for d in diags {
                let sev = match d.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                };
                out.push_str(&format!(
                    "{sev}[{}]: {}:{} — {}\n",
                    d.rule, d.file, d.line, d.message
                ));
            }
            out.push_str(&format!(
                "summary: checked={} contracted={} exempt={} missing={} coverage={:.2}% tautologies={} opaque_violations={}\n",
                summary.total_checked,
                summary.contracted,
                summary.exempt,
                summary.missing,
                summary.coverage_pct,
                summary.tautology_warnings,
                summary.opaque_violations,
            ));
            Ok(out)
        }
        OutputFormat::Github => {
            let mut out = String::new();
            for d in diags {
                let sev = match d.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                };
                out.push_str(&format!(
                    "::{sev} file={},line={},title={}::{}\n",
                    escape_github_prop(&d.file),
                    d.line,
                    escape_github_prop(&d.rule),
                    escape_github_data(&d.message),
                ));
            }
            out.push_str(&format!(
                "::notice title=rattle-summary::checked={} contracted={} exempt={} missing={} coverage={:.2}%\n",
                summary.total_checked,
                summary.contracted,
                summary.exempt,
                summary.missing,
                summary.coverage_pct,
            ));
            Ok(out)
        }
        OutputFormat::Json => {
            let entries: Vec<serde_json::Value> = diags
                .iter()
                .map(|d| {
                    serde_json::json!({
                        "severity": match d.severity { Severity::Error => "error", Severity::Warning => "warning" },
                        "rule": d.rule,
                        "item_id": d.item_id,
                        "file": d.file,
                        "line": d.line,
                        "message": d.message,
                    })
                })
                .collect();
            let payload = serde_json::json!({
                "diagnostics": entries,
                "summary": summary,
            });
            serde_json::to_string_pretty(&payload).map_err(|e| format!("json error: {e}"))
        }
    }
}
