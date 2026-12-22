use std::collections::BTreeMap;

use rattle_ir::ManifestSummary;

use crate::scanner::{Diagnostic, Severity};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
    Github,
    Sarif,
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

fn has_proof_counts(summary: &ManifestSummary) -> bool {
    summary.proved > 0
        || summary.bounded_proved > 0
        || summary.counterexamples > 0
        || summary.vacuous > 0
        || summary.proof_skipped > 0
}

fn format_proof_suffix(summary: &ManifestSummary) -> String {
    if has_proof_counts(summary) {
        format!(
            " proved={} bounded={} counterexamples={} vacuous={} skipped={}",
            summary.proved,
            summary.bounded_proved,
            summary.counterexamples,
            summary.vacuous,
            summary.proof_skipped,
        )
    } else {
        String::new()
    }
}

pub fn render_diagnostics(
    diags: &[Diagnostic],
    summary: &ManifestSummary,
    format: OutputFormat,
) -> Result<String, String> {
    let proof_suffix = format_proof_suffix(summary);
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
                "summary: checked={} contracted={} exempt={} missing={} coverage={:.2}% tautologies={} opaque_violations={}{proof_suffix}\n",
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
                "::notice title=rattle-summary::checked={} contracted={} exempt={} missing={} coverage={:.2}%{proof_suffix}\n",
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
        OutputFormat::Sarif => render_sarif(diags),
    }
}

fn sarif_level(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    }
}

fn percent_encode_sarif_uri(raw: &str) -> String {
    let slash_norm = raw.replace('\\', "/");
    let mut out = String::with_capacity(slash_norm.len());
    for byte in slash_norm.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn render_sarif(diags: &[Diagnostic]) -> Result<String, String> {
    let mut rule_levels: BTreeMap<&str, &str> = BTreeMap::new();
    for d in diags {
        let lvl = sarif_level(d.severity);
        rule_levels
            .entry(d.rule.as_str())
            .and_modify(|cur| {
                if lvl == "error" {
                    *cur = "error";
                }
            })
            .or_insert(lvl);
    }

    let rules: Vec<serde_json::Value> = rule_levels
        .into_iter()
        .map(|(rule_id, level)| {
            serde_json::json!({
                "id": rule_id,
                "shortDescription": {
                    "text": rule_id
                },
                "defaultConfiguration": {
                    "level": level
                }
            })
        })
        .collect();

    let results: Vec<serde_json::Value> = diags
        .iter()
        .map(|d| {
            serde_json::json!({
                "ruleId": d.rule,
                "level": sarif_level(d.severity),
                "message": {
                    "text": d.message
                },
                "locations": [
                    {
                        "physicalLocation": {
                            "artifactLocation": {
                                "uri": percent_encode_sarif_uri(&d.file),
                                "uriBaseId": "%SRCROOT%"
                            },
                            "region": {
                                "startLine": d.line.max(1)
                            }
                        }
                    }
                ]
            })
        })
        .collect();

    let sarif = serde_json::json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [
            {
                "tool": {
                    "driver": {
                        "name": "cargo-rattle-contracts",
                        "version": env!("CARGO_PKG_VERSION"),
                        "informationUri": env!("CARGO_PKG_REPOSITORY"),
                        "rules": rules,
                    }
                },
                "results": results,
            }
        ]
    });
    serde_json::to_string_pretty(&sarif).map_err(|e| format!("sarif json error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sarif_output_has_valid_v210_schema_and_deduped_rules() {
        let diags = vec![
            Diagnostic {
                severity: Severity::Error,
                rule: "missing_contract".to_owned(),
                item_id: "demo::a".to_owned(),
                file: "src/lib.rs".to_owned(),
                line: 10,
                message: "missing on a".to_owned(),
                baseline_eligible: true,
            },
            Diagnostic {
                severity: Severity::Warning,
                rule: "missing_contract".to_owned(),
                item_id: "demo::b".to_owned(),
                file: "src/lib.rs".to_owned(),
                line: 20,
                message: "missing on b (baselined)".to_owned(),
                baseline_eligible: true,
            },
            Diagnostic {
                severity: Severity::Warning,
                rule: "opaque_boundary_entry".to_owned(),
                item_id: "demo::c".to_owned(),
                file: "src/mod.rs".to_owned(),
                line: 0,
                message: "crosses opaque".to_owned(),
                baseline_eligible: false,
            },
        ];
        let summary = ManifestSummary {
            total_checked: 3,
            contracted: 1,
            exempt: 0,
            missing: 2,
            coverage_pct: 33.33,
            tautology_warnings: 0,
            opaque_violations: 0,
            ..ManifestSummary::default()
        };
        let rendered = render_diagnostics(&diags, &summary, OutputFormat::Sarif).expect("sarif");
        let v: serde_json::Value = serde_json::from_str(&rendered).expect("valid json");
        assert_eq!(
            v["$schema"],
            "https://json.schemastore.org/sarif-2.1.0.json"
        );
        assert_eq!(v["version"], "2.1.0");
        assert_eq!(
            v["runs"][0]["tool"]["driver"]["name"],
            "cargo-rattle-contracts"
        );
        assert_eq!(
            v["runs"][0]["tool"]["driver"]["rules"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(v["runs"][0]["results"].as_array().unwrap().len(), 3);
        assert_eq!(
            v["runs"][0]["results"][2]["locations"][0]["physicalLocation"]["region"]["startLine"],
            1
        );
    }

    #[test]
    fn sarif_empty_diagnostics_produces_valid_empty_runs() {
        let summary = ManifestSummary::default();
        let rendered = render_diagnostics(&[], &summary, OutputFormat::Sarif).expect("empty sarif");
        let v: serde_json::Value = serde_json::from_str(&rendered).expect("valid json");
        assert_eq!(
            v["$schema"],
            "https://json.schemastore.org/sarif-2.1.0.json"
        );
        assert_eq!(v["version"], "2.1.0");
        assert!(
            v["runs"][0]["tool"]["driver"]["rules"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(v["runs"][0]["results"].as_array().unwrap().is_empty());
    }

    #[test]
    fn sarif_normalizes_backslashes_percent_encodes_and_escalates_rule_severity() {
        let diags = vec![
            Diagnostic {
                severity: Severity::Warning,
                rule: "mixed_rule".to_owned(),
                item_id: "demo::a".to_owned(),
                file: r"src\my dir\100% file#1?[a].rs".to_owned(),
                line: 5,
                message: "warn first".to_owned(),
                baseline_eligible: true,
            },
            Diagnostic {
                severity: Severity::Error,
                rule: "mixed_rule".to_owned(),
                item_id: "demo::b".to_owned(),
                file: "src/ok-file_v1~2.rs".to_owned(),
                line: 12,
                message: "error second".to_owned(),
                baseline_eligible: true,
            },
        ];
        let summary = ManifestSummary::default();
        let rendered = render_diagnostics(&diags, &summary, OutputFormat::Sarif).expect("sarif");
        let v: serde_json::Value = serde_json::from_str(&rendered).expect("valid json");

        let loc0 =
            &v["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"];
        assert_eq!(loc0["uri"], "src/my%20dir/100%25%20file%231%3F%5Ba%5D.rs");
        assert_eq!(loc0["uriBaseId"], "%SRCROOT%");

        let loc1 =
            &v["runs"][0]["results"][1]["locations"][0]["physicalLocation"]["artifactLocation"];
        assert_eq!(loc1["uri"], "src/ok-file_v1~2.rs");
        assert_eq!(loc1["uriBaseId"], "%SRCROOT%");

        let rules = v["runs"][0]["tool"]["driver"]["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["id"], "mixed_rule");
        assert_eq!(rules[0]["defaultConfiguration"]["level"], "error");
    }
}
