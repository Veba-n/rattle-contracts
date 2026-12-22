use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use rattle_ir::{ContractItem, ContractManifest, ProofStatus};

use crate::codegen::{
    CodegenOptions, GeneratedHarness, GeneratedSuite, detect_crate_name,
    generate_verus_module_with_options,
};

use super::{
    VerifierBackend, VerifyOptions, audit_no_proof_escapes, has_word, probe_command_version,
    run_command_with_timeout, scan_crate_src_for_escapes, write_harness_file_confined,
};

const VERUS_INSTALL_HINT: &str =
    "install Verus from https://github.com/verus-lang/verus/releases and add `verus` to PATH";

pub struct VerusBackend;

impl VerifierBackend for VerusBackend {
    fn name(&self) -> &'static str {
        "verus"
    }

    fn probe_version(&self, root: &Path, bin_override: Option<&Path>) -> Result<String, String> {
        let cmd = build_verus_command(bin_override);
        let label =
            bin_override.map_or_else(|| "`verus`".to_owned(), |p| format!("`{}`", p.display()));
        probe_command_version(cmd, root, &label, "verus", VERUS_INSTALL_HINT)
    }

    fn prepare(
        &self,
        root: &Path,
        manifest: &ContractManifest,
        opts: &VerifyOptions,
    ) -> Result<GeneratedSuite, String> {
        let crate_name = detect_crate_name(root);
        let codegen_opts = CodegenOptions {
            arbitrary: opts.arbitrary,
            type_bindings: opts.type_bindings.clone(),
            unwind: opts.unwind,
        };
        let suite = generate_verus_module_with_options(
            manifest,
            &crate_name,
            opts.include_private,
            &codegen_opts,
        )?;
        let src_escapes = scan_crate_src_for_escapes(root, "verus");
        let code_escapes = audit_no_proof_escapes(&suite.code, "verus");
        if !src_escapes.is_empty() || !code_escapes.is_empty() {
            let mut parts = code_escapes;
            for (file, findings) in src_escapes {
                parts.push(format!("{file}: {}", findings.join(", ")));
            }
            return Err(format!(
                "proof escape detected in Verus verification input: {}",
                parts.join("; ")
            ));
        }
        write_harness_file_confined(root, &opts.harness_path, &suite.code)?;
        Ok(suite)
    }

    fn verify_item(
        &self,
        root: &Path,
        harness: &GeneratedHarness,
        _version: &str,
        opts: &VerifyOptions,
    ) -> (ProofStatus, Option<String>) {
        let Some(_) = harness.harness_name.as_deref() else {
            return (ProofStatus::Skipped, harness.skip_reason.clone());
        };
        let mut cmd = build_verus_command(opts.resolved_verifier_bin());
        cmd.arg("--crate-type=lib");
        cmd.arg(
            std::fs::canonicalize(&opts.harness_path).unwrap_or_else(|_| opts.harness_path.clone()),
        );
        let Ok((stdout, stderr, exit_ok, timed_out)) =
            run_command_with_timeout(cmd, root, "Verus", opts.timeout_secs)
        else {
            return (
                ProofStatus::Inconclusive,
                Some("failed executing Verus".to_owned()),
            );
        };
        if timed_out {
            return (
                ProofStatus::Inconclusive,
                Some(format!("Verus timed out after {}s", opts.timeout_secs)),
            );
        }
        let combined = format!("{stdout}\n{stderr}");
        let tail: String = {
            let flat = combined.split_whitespace().collect::<Vec<_>>().join(" ");
            let skip = flat.chars().count().saturating_sub(500);
            flat.chars().skip(skip).collect()
        };
        match parse_verus_summary(&combined) {
            Some((verified, 0)) if exit_ok && verified > 0 => (ProofStatus::Proved, None),
            Some((_, errors)) if errors > 0 => (
                ProofStatus::Counterexample,
                Some("Verus reported verification error / counterexample".to_owned()),
            ),
            _ => (
                ProofStatus::Inconclusive,
                Some(format!(
                    "Verus output unparseable or verified == 0 (fail-closed): {tail}"
                )),
            ),
        }
    }

    fn run_batch(
        &self,
        root: &Path,
        manifest: &ContractManifest,
        suite: &GeneratedSuite,
        _version: &str,
        opts: &VerifyOptions,
    ) -> Option<Result<BTreeMap<String, (ProofStatus, Option<String>)>, String>> {
        let eligible_ids: BTreeSet<&str> = suite
            .harnesses
            .iter()
            .filter(|h| h.skip_reason.is_none() && h.harness_name.is_some())
            .map(|h| h.item_id.as_str())
            .collect();

        let eligible_items: Vec<&ContractItem> = manifest
            .items
            .iter()
            .filter(|i| eligible_ids.contains(i.id.as_str()))
            .collect();

        let src_escapes = scan_crate_src_for_escapes(root, "verus");
        let code_escapes = audit_no_proof_escapes(&suite.code, "verus");
        if !src_escapes.is_empty() || !code_escapes.is_empty() {
            let mut parts = code_escapes;
            for (file, findings) in src_escapes {
                parts.push(format!("{file}: {}", findings.join(", ")));
            }
            let detail = format!(
                "proof escape detected in Verus verification input: {}",
                parts.join("; ")
            );
            if eligible_items.is_empty() {
                return Some(Err(detail));
            }
            let mut results = BTreeMap::new();
            for item in eligible_items {
                results.insert(
                    item.id.clone(),
                    (ProofStatus::Inconclusive, Some(detail.clone())),
                );
            }
            return Some(Ok(results));
        }

        if eligible_items.is_empty() {
            return Some(Ok(BTreeMap::new()));
        }

        let mut cmd = build_verus_command(opts.resolved_verifier_bin());
        cmd.arg("--crate-type=lib");
        cmd.arg(
            std::fs::canonicalize(&opts.harness_path).unwrap_or_else(|_| opts.harness_path.clone()),
        );
        let (stdout, stderr, exit_ok, timed_out) =
            match run_command_with_timeout(cmd, root, "Verus", opts.timeout_secs) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };

        if timed_out {
            let mut results = BTreeMap::new();
            for item in eligible_items {
                results.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Inconclusive,
                        Some(format!("Verus timed out after {}s", opts.timeout_secs)),
                    ),
                );
            }
            return Some(Ok(results));
        }

        Some(Ok(parse_verus_output(
            &stdout,
            &stderr,
            exit_ok,
            &eligible_items,
        )))
    }
}

fn build_verus_command(bin_override: Option<&Path>) -> Command {
    match bin_override {
        Some(bin) => Command::new(bin),
        None => Command::new("verus"),
    }
}

fn parse_verus_summary(text: &str) -> Option<(usize, usize)> {
    for raw_line in text.lines() {
        let line = raw_line.trim();
        let Some(rest) = line.split("verification results::").nth(1) else {
            continue;
        };
        let parts: Vec<&str> = rest.split(',').collect();
        if parts.len() < 2 {
            continue;
        }
        let verified = parts[0]
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<usize>().ok());
        let errors = parts[1]
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<usize>().ok());
        if let (Some(v), Some(e)) = (verified, errors) {
            return Some((v, e));
        }
    }
    None
}

fn item_short_name(id: &str) -> &str {
    id.rsplit("::").next().unwrap_or(id)
}

#[must_use]
pub fn parse_verus_output(
    stdout: &str,
    stderr: &str,
    exit_ok: bool,
    items: &[&ContractItem],
) -> BTreeMap<String, (ProofStatus, Option<String>)> {
    let combined = format!("{stdout}\n{stderr}");
    let summary = parse_verus_summary(&combined);

    let mut failing_items: BTreeSet<String> = BTreeSet::new();
    let mut in_error_block = false;
    let mut has_error_diag = false;
    let mut has_proof_failure_diag = false;

    for raw_line in stdout.lines().chain(stderr.lines()) {
        let line = raw_line.trim();
        if line.is_empty() {
            in_error_block = false;
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if line.starts_with("error:") || line.starts_with("error[") {
            in_error_block = true;
            has_error_diag = true;
        }
        if lower.contains("postcondition not satisfied")
            || lower.contains("precondition not satisfied")
            || lower.contains("assertion failed")
        {
            in_error_block = true;
            has_error_diag = true;
            has_proof_failure_diag = true;
        }

        if in_error_block {
            for item in items {
                let short = item_short_name(&item.id);
                if line.contains(&item.id) || has_word(line, short) {
                    failing_items.insert(item.id.clone());
                }
            }
        }
    }

    let mut out = BTreeMap::new();
    let tail: String = {
        let flat = combined.split_whitespace().collect::<Vec<_>>().join(" ");
        let skip = flat.chars().count().saturating_sub(500);
        flat.chars().skip(skip).collect()
    };
    let has_errors = summary.is_some_and(|(_, e)| e > 0) || has_proof_failure_diag;

    // Plain compiler/environment errors (missing vstd, toolchain, syntax) are NOT counterexamples.
    if !has_errors && has_error_diag {
        for item in items {
            out.insert(
                item.id.clone(),
                (
                    ProofStatus::Inconclusive,
                    Some(format!(
                        "Verus compile/environment error (not a proof failure): {tail}"
                    )),
                ),
            );
        }
        return out;
    }

    if has_errors {
        for item in items {
            if failing_items.is_empty() || failing_items.contains(&item.id) {
                out.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Counterexample,
                        Some("Verus verification error / counterexample".to_owned()),
                    ),
                );
            } else {
                out.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Inconclusive,
                        Some("Verus reported verification errors in module".to_owned()),
                    ),
                );
            }
        }
        return out;
    }

    if let Some((verified, 0)) = summary
        && exit_ok
        && verified > 0
    {
        for item in items {
            out.insert(item.id.clone(), (ProofStatus::Proved, None));
        }
        return out;
    }

    for item in items {
        out.insert(
            item.id.clone(),
            (
                ProofStatus::Inconclusive,
                Some(format!(
                    "Verus output unparseable or verified == 0 (fail-closed): {tail}"
                )),
            ),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattle_ir::{ContractStatus, ItemKind, ProofInfo, Visibility};

    fn mk_item(id: &str) -> ContractItem {
        ContractItem {
            id: id.to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 1,
            signature: format!("pub fn {}()", item_short_name(id)),
            generics: Vec::new(),
            status: ContractStatus::Contracted,
            opaque: false,
            inputs: Vec::new(),
            output_ty: "u32".to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: true,
            exit_points: 1,
            requires: vec!["x > 0".to_owned()],
            ensures: vec!["ret > 0".to_owned()],
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "h".to_owned(),
            proof: ProofInfo::default(),
        }
    }

    #[test]
    fn parses_verus_outputs_strictly() {
        let a = mk_item("src::lib::add");
        let b = mk_item("src::lib::sub");

        let ok = "verification results:: 2 verified, 0 errors\n";
        let res_ok = parse_verus_output(ok, "", true, &[&a, &b]);
        assert_eq!(res_ok[&a.id].0, ProofStatus::Proved);
        assert_eq!(res_ok[&b.id].0, ProofStatus::Proved);

        let err = "error: postcondition not satisfied\n  --> src/verus.rs:12:5 in fn sub\nverification results:: 1 verified, 1 errors\n";
        let res_err = parse_verus_output("", err, false, &[&a, &b]);
        assert_eq!(res_err[&a.id].0, ProofStatus::Inconclusive);
        assert_eq!(res_err[&b.id].0, ProofStatus::Counterexample);

        let zero_verified = "verification results:: 0 verified, 0 errors\n";
        let res_zero = parse_verus_output(zero_verified, "", true, &[&a]);
        assert_eq!(res_zero[&a.id].0, ProofStatus::Inconclusive);

        let garbage = "all good\n";
        let res_garbage = parse_verus_output(garbage, "", true, &[&a]);
        assert_eq!(res_garbage[&a.id].0, ProofStatus::Inconclusive);
    }
}
