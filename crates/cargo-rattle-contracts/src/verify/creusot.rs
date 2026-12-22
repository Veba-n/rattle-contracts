use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use rattle_ir::{ContractItem, ContractManifest, ContractStatus, ItemKind, ProofStatus};

use crate::codegen::{GeneratedHarness, GeneratedSuite};

use super::{
    VerifierBackend, VerifyOptions, has_word, probe_command_version, run_command_with_timeout,
    sanitize_item_harness_name, scan_item_files_for_escapes,
};

const CREUSOT_INSTALL_HINT: &str =
    "install Creusot (`cargo-creusot`) and Why3 solvers per https://github.com/creusot-rs/creusot";

pub struct CreusotBackend;

impl VerifierBackend for CreusotBackend {
    fn name(&self) -> &'static str {
        "creusot"
    }

    fn probe_version(&self, root: &Path, bin_override: Option<&Path>) -> Result<String, String> {
        let cmd = build_creusot_command(bin_override);
        let label = bin_override.map_or_else(
            || "`cargo creusot`".to_owned(),
            |p| format!("`{}`", p.display()),
        );
        probe_command_version(cmd, root, &label, "creusot", CREUSOT_INSTALL_HINT)
    }

    fn prepare(
        &self,
        _root: &Path,
        manifest: &ContractManifest,
        opts: &VerifyOptions,
    ) -> Result<GeneratedSuite, String> {
        let mut harnesses = Vec::new();
        let mut generated = 0usize;
        let mut skipped = 0usize;

        for item in &manifest.items {
            if !matches!(item.kind, ItemKind::Fn | ItemKind::Method) {
                continue;
            }
            if !opts.include_private && item.visibility != rattle_ir::Visibility::Pub {
                continue;
            }

            if let Some(reason) = creusot_skip_reason(item) {
                skipped += 1;
                harnesses.push(GeneratedHarness {
                    item_id: item.id.clone(),
                    harness_name: None,
                    skip_reason: Some(reason.to_owned()),
                    invariant_checked: false,
                    ctor_item_id: None,
                });
            } else {
                generated += 1;
                harnesses.push(GeneratedHarness {
                    item_id: item.id.clone(),
                    harness_name: Some(sanitize_item_harness_name(&item.id)),
                    skip_reason: None,
                    invariant_checked: !item.invariants.is_empty(),
                    ctor_item_id: None,
                });
            }
        }

        Ok(GeneratedSuite {
            code: String::new(),
            generated,
            skipped,
            harnesses,
        })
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
        let mut cmd = build_creusot_command(opts.resolved_verifier_bin());
        cmd.arg("prove");
        let Ok((stdout, stderr, exit_ok, timed_out)) =
            run_command_with_timeout(cmd, root, "Creusot", opts.timeout_secs)
        else {
            return (
                ProofStatus::Inconclusive,
                Some("failed executing Creusot".to_owned()),
            );
        };
        if timed_out {
            return (
                ProofStatus::Inconclusive,
                Some(format!("Creusot timed out after {}s", opts.timeout_secs)),
            );
        }
        let lower = format!("{stdout}\n{stderr}").to_ascii_lowercase();
        if has_word(&lower, "counterexample")
            || has_word(&lower, "failed")
            || has_word(&lower, "failure")
        {
            return (
                ProofStatus::Counterexample,
                Some("Creusot reported counterexample / failed proof".to_owned()),
            );
        }
        if has_word(&lower, "unknown") || has_word(&lower, "timeout") {
            return (
                ProofStatus::Inconclusive,
                Some("Creusot proof inconclusive (unknown/timeout)".to_owned()),
            );
        }
        if exit_ok && (has_word(&lower, "valid") || has_word(&lower, "proved")) {
            return (ProofStatus::Proved, None);
        }
        (
            ProofStatus::Inconclusive,
            Some("Creusot output missing valid proof goal (fail-closed)".to_owned()),
        )
    }

    fn run_batch(
        &self,
        root: &Path,
        manifest: &ContractManifest,
        suite: &GeneratedSuite,
        _version: &str,
        opts: &VerifyOptions,
    ) -> Option<Result<BTreeMap<String, (ProofStatus, Option<String>)>, String>> {
        let eligible_ids: std::collections::BTreeSet<&str> = suite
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

        if eligible_items.is_empty() {
            return Some(Ok(BTreeMap::new()));
        }

        let escape_findings = scan_item_files_for_escapes(root, &eligible_items, "creusot");
        let clean_items: Vec<&ContractItem> = eligible_items
            .iter()
            .copied()
            .filter(|i| !escape_findings.contains_key(&i.file))
            .collect();

        let mut results: BTreeMap<String, (ProofStatus, Option<String>)> = BTreeMap::new();

        for item in &eligible_items {
            if let Some(findings) = escape_findings.get(&item.file) {
                results.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Inconclusive,
                        Some(format!(
                            "proof escape detected in {}: {}",
                            item.file,
                            findings.join(", ")
                        )),
                    ),
                );
            }
        }

        if clean_items.is_empty() {
            return Some(Ok(results));
        }

        let mut cmd = build_creusot_command(opts.resolved_verifier_bin());
        cmd.arg("prove");
        let (stdout, stderr, exit_ok, timed_out) =
            match run_command_with_timeout(cmd, root, "Creusot (`prove`)", opts.timeout_secs) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };

        if timed_out {
            for item in clean_items {
                results.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Inconclusive,
                        Some(format!("Creusot timed out after {}s", opts.timeout_secs)),
                    ),
                );
            }
            return Some(Ok(results));
        }

        let parsed = parse_creusot_output(&stdout, &stderr, exit_ok, &clean_items);
        results.extend(parsed);
        Some(Ok(results))
    }
}

fn build_creusot_command(bin_override: Option<&Path>) -> Command {
    match bin_override {
        Some(bin) => Command::new(bin),
        None => {
            let mut cmd = Command::new("cargo");
            cmd.arg("creusot");
            cmd
        }
    }
}

fn creusot_skip_reason(item: &ContractItem) -> Option<&'static str> {
    if item.exempt.is_some() {
        return Some("item is marked exempt");
    }
    if item.status != ContractStatus::Contracted {
        return Some("item has no contracts");
    }
    let sig = item.signature.as_str();
    if sig.contains("async fn ") || sig.starts_with("async ") {
        return Some("unsupported in Creusot (async fn)");
    }
    if sig.contains("unsafe fn ") || sig.starts_with("unsafe ") {
        return Some("unsupported in Creusot (unsafe fn)");
    }
    if sig.contains("*const ")
        || sig.contains("*mut ")
        || item.output_ty.contains("*const ")
        || item.output_ty.contains("*mut ")
        || item
            .inputs
            .iter()
            .any(|p| p.ty.contains("*const ") || p.ty.contains("*mut "))
    {
        return Some("unsupported in Creusot (raw pointer)");
    }
    None
}

fn item_short_name(id: &str) -> &str {
    id.rsplit("::").next().unwrap_or(id)
}

#[must_use]
pub fn parse_creusot_output(
    stdout: &str,
    stderr: &str,
    exit_ok: bool,
    items: &[&ContractItem],
) -> BTreeMap<String, (ProofStatus, Option<String>)> {
    let mut per_item: BTreeMap<String, ProofStatus> = BTreeMap::new();
    let mut global_failure = false;
    let mut global_unknown = false;
    let mut current_item: Option<&str> = None;

    for raw_line in stdout.lines().chain(stderr.lines()) {
        let line = raw_line.trim();
        if line.is_empty() {
            current_item = None;
            continue;
        }
        let lower = line.to_ascii_lowercase();

        let mut matched_on_line: Option<&str> = None;
        for item in items {
            let short = item_short_name(&item.id);
            if line.contains(&item.id) || has_word(line, short) {
                matched_on_line = Some(item.id.as_str());
                current_item = Some(item.id.as_str());
                break;
            }
        }

        let target = matched_on_line.or(current_item);

        let is_cex = has_word(&lower, "counterexample")
            || has_word(&lower, "failed")
            || has_word(&lower, "failure");
        let is_unknown = has_word(&lower, "unknown")
            || has_word(&lower, "timeout")
            || has_word(&lower, "highfailure");
        let is_valid = has_word(&lower, "valid") || has_word(&lower, "proved");

        if is_cex {
            if let Some(id) = target {
                per_item.insert(id.to_owned(), ProofStatus::Counterexample);
            } else {
                global_failure = true;
            }
        } else if is_unknown {
            if let Some(id) = target {
                per_item
                    .entry(id.to_owned())
                    .or_insert(ProofStatus::Inconclusive);
            } else {
                global_unknown = true;
            }
        } else if is_valid && let Some(id) = target {
            per_item.entry(id.to_owned()).or_insert(ProofStatus::Proved);
        }
    }

    let mut out = BTreeMap::new();
    for item in items {
        let res = match per_item.get(&item.id).copied() {
            Some(ProofStatus::Counterexample) => (
                ProofStatus::Counterexample,
                Some(format!(
                    "Creusot reported counterexample / failure for `{}`",
                    item.id
                )),
            ),
            Some(ProofStatus::Inconclusive) => (
                ProofStatus::Inconclusive,
                Some(format!(
                    "Creusot returned unknown/timeout for `{}`",
                    item.id
                )),
            ),
            Some(ProofStatus::Proved) if exit_ok && !global_failure => (ProofStatus::Proved, None),
            Some(ProofStatus::Proved) => (
                ProofStatus::Inconclusive,
                Some("Creusot exited with failure despite valid goal line".to_owned()),
            ),
            _ if global_failure => (
                ProofStatus::Counterexample,
                Some("Creusot reported counterexample / failed proof".to_owned()),
            ),
            _ if global_unknown => (
                ProofStatus::Inconclusive,
                Some("Creusot proof inconclusive (unknown/timeout)".to_owned()),
            ),
            _ => (
                ProofStatus::Inconclusive,
                Some(format!(
                    "Creusot output missing proof goal result for `{}` (fail-closed)",
                    item.id
                )),
            ),
        };
        out.insert(item.id.clone(), res);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattle_ir::{ProofInfo, Visibility};

    fn mk_contracted(id: &str) -> ContractItem {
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
    fn parses_creusot_goals_strictly() {
        let a = mk_contracted("src::lib::add");
        let b = mk_contracted("src::lib::sub");
        let items = [&a, &b];

        let ok = "Goal add: Valid\nGoal sub: Valid\n";
        let res = parse_creusot_output(ok, "", true, &items);
        assert_eq!(res[&a.id].0, ProofStatus::Proved);
        assert_eq!(res[&b.id].0, ProofStatus::Proved);

        let mixed = "Goal add: Valid\nGoal sub: Counterexample\n";
        let res_mixed = parse_creusot_output(mixed, "", false, &items);
        assert_eq!(res_mixed[&a.id].0, ProofStatus::Inconclusive);
        assert_eq!(res_mixed[&b.id].0, ProofStatus::Counterexample);

        let unk = "Goal add: Unknown (timeout)\n";
        let res_unk = parse_creusot_output(unk, "", false, &[&a]);
        assert_eq!(res_unk[&a.id].0, ProofStatus::Inconclusive);

        let garbage = "all good nothing happened\n";
        let res_garbage = parse_creusot_output(garbage, "", true, &[&a]);
        assert_eq!(res_garbage[&a.id].0, ProofStatus::Inconclusive);
    }
}
