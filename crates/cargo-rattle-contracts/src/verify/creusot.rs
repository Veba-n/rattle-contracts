use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use rattle_ir::{ContractItem, ContractManifest, ContractStatus, ItemKind, ProofStatus};

use crate::codegen::{GeneratedHarness, GeneratedSuite};

use super::{
    VerifierBackend, VerifyOptions, has_word, probe_command_version, run_command_with_timeout,
    sanitize_item_harness_name, scan_crate_src_for_escapes,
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
        match probe_command_version(cmd, root, &label, "creusot", CREUSOT_INSTALL_HINT) {
            Ok(v) => Ok(v),
            Err(orig_err) if bin_override.is_none() => {
                // Creusot v0.16+ passes `--version` to `creusot-rustc` and rejects it; probe `--help`.
                let mut help_cmd = build_creusot_command(None);
                help_cmd.arg("--help");
                let (stdout, stderr, exit_ok, timed_out) =
                    run_command_with_timeout(help_cmd, root, &label, 15)?;
                if exit_ok && !timed_out {
                    let combined = format!("{stdout}\n{stderr}");
                    let line = combined
                        .lines()
                        .map(str::trim)
                        .find(|l| l.to_ascii_lowercase().contains("creusot"))
                        .unwrap_or("creusot (cli verified via --help)");
                    Ok(line.to_owned())
                } else {
                    Err(orig_err)
                }
            }
            Err(e) => Err(e),
        }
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
        let cmd = build_creusot_command(opts.resolved_verifier_bin());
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

        let escape_findings = scan_crate_src_for_escapes(root, "creusot");
        let mut results: BTreeMap<String, (ProofStatus, Option<String>)> = BTreeMap::new();

        if !escape_findings.is_empty() {
            let summary: Vec<String> = escape_findings
                .iter()
                .map(|(file, findings)| format!("{file}: {}", findings.join(", ")))
                .collect();
            let detail = format!(
                "proof escape detected in crate src/: {}",
                summary.join("; ")
            );
            for item in &eligible_items {
                results.insert(
                    item.id.clone(),
                    (ProofStatus::Inconclusive, Some(detail.clone())),
                );
            }
            return Some(Ok(results));
        }

        let cmd = build_creusot_command(opts.resolved_verifier_bin());
        let (stdout, stderr, exit_ok, timed_out) =
            match run_command_with_timeout(cmd, root, "Creusot", opts.timeout_secs) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };

        if timed_out {
            for item in eligible_items {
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

        let parsed = parse_creusot_output(&stdout, &stderr, exit_ok, &eligible_items);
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

fn owner_fn_suffix(id: &str) -> Option<String> {
    let mut parts = id.rsplitn(3, "::");
    let fn_name = parts.next()?;
    let owner = parts.next()?;
    Some(format!("{owner}::{fn_name}"))
}

fn status_rank(status: ProofStatus) -> u8 {
    match status {
        ProofStatus::Counterexample => 3,
        ProofStatus::Inconclusive => 2,
        ProofStatus::Proved => 1,
        _ => 0,
    }
}

fn merge_status(prev: ProofStatus, next: ProofStatus) -> ProofStatus {
    if status_rank(prev) >= status_rank(next) {
        prev
    } else {
        next
    }
}

enum LineItemMatch<'a> {
    Unique(&'a str),
    Ambiguous,
    None,
}

fn match_line_to_item<'a>(
    line: &str,
    items: &'a [&ContractItem],
    owner_fn_counts: &BTreeMap<String, usize>,
    short_counts: &BTreeMap<&str, usize>,
) -> LineItemMatch<'a> {
    for item in items {
        if line.contains(&item.id) {
            return LineItemMatch::Unique(item.id.as_str());
        }
    }
    for item in items {
        if let Some(suffix) = owner_fn_suffix(&item.id)
            && line.contains(&suffix)
        {
            return if owner_fn_counts.get(&suffix).copied().unwrap_or(0) > 1 {
                LineItemMatch::Ambiguous
            } else {
                LineItemMatch::Unique(item.id.as_str())
            };
        }
    }
    for item in items {
        let short = item_short_name(&item.id);
        if has_word(line, short) {
            return if short_counts.get(short).copied().unwrap_or(0) > 1 {
                LineItemMatch::Ambiguous
            } else {
                LineItemMatch::Unique(item.id.as_str())
            };
        }
    }
    LineItemMatch::None
}

/// Parses the Creusot v0.16 summary line: `Proved (3 files) ✔`.
fn parse_creusot_proved_files(text: &str) -> Option<usize> {
    for raw in text.lines() {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix("Proved (") else {
            continue;
        };
        let mut it = rest.split_whitespace();
        let Some(num_s) = it.next() else {
            continue;
        };
        let Some(unit) = it.next() else {
            continue;
        };
        if (unit.starts_with("file)") || unit.starts_with("files)"))
            && let Ok(n) = num_s.parse::<usize>()
            && n > 0
        {
            return Some(n);
        }
    }
    None
}

#[must_use]
pub fn parse_creusot_output(
    stdout: &str,
    stderr: &str,
    exit_ok: bool,
    items: &[&ContractItem],
) -> BTreeMap<String, (ProofStatus, Option<String>)> {
    let mut short_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut owner_fn_counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in items {
        *short_counts.entry(item_short_name(&item.id)).or_insert(0) += 1;
        if let Some(suffix) = owner_fn_suffix(&item.id) {
            *owner_fn_counts.entry(suffix).or_insert(0) += 1;
        }
    }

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

        let matched_on_line = match match_line_to_item(line, items, &owner_fn_counts, &short_counts)
        {
            LineItemMatch::Unique(id) => {
                current_item = Some(id);
                Some(id)
            }
            LineItemMatch::Ambiguous => {
                current_item = None;
                None
            }
            LineItemMatch::None => None,
        };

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
                per_item
                    .entry(id.to_owned())
                    .and_modify(|prev| *prev = merge_status(*prev, ProofStatus::Counterexample))
                    .or_insert(ProofStatus::Counterexample);
            } else {
                global_failure = true;
            }
        } else if is_unknown {
            if let Some(id) = target {
                per_item
                    .entry(id.to_owned())
                    .and_modify(|prev| *prev = merge_status(*prev, ProofStatus::Inconclusive))
                    .or_insert(ProofStatus::Inconclusive);
            } else {
                global_unknown = true;
            }
        } else if is_valid && let Some(id) = target {
            per_item
                .entry(id.to_owned())
                .and_modify(|prev| *prev = merge_status(*prev, ProofStatus::Proved))
                .or_insert(ProofStatus::Proved);
        }
    }

    let combined = format!("{stdout}\n{stderr}");
    let combined_lower = combined.to_ascii_lowercase();
    let has_compile_err = !exit_ok
        && (combined_lower.contains("error: compilation failed")
            || combined_lower.contains("error: could not compile")
            || combined.contains("error[E"));

    let mut out = BTreeMap::new();
    if has_compile_err && !per_item.values().any(|s| *s == ProofStatus::Counterexample) {
        let tail: String = {
            let flat = combined.split_whitespace().collect::<Vec<_>>().join(" ");
            let skip = flat.chars().count().saturating_sub(400);
            flat.chars().skip(skip).collect()
        };
        for item in items {
            out.insert(
                item.id.clone(),
                (
                    ProofStatus::Inconclusive,
                    Some(format!(
                        "Creusot compile/environment error (not a proof failure): {tail}"
                    )),
                ),
            );
        }
        return out;
    }

    if exit_ok
        && !global_failure
        && !global_unknown
        && !per_item
            .values()
            .any(|s| matches!(s, ProofStatus::Counterexample | ProofStatus::Inconclusive))
        && parse_creusot_proved_files(&combined).is_some()
    {
        for item in items {
            out.insert(item.id.clone(), (ProofStatus::Proved, None));
        }
        return out;
    }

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
            _ => {
                let tail: String = {
                    let combined = format!("{stdout}\n{stderr}");
                    let flat = combined.split_whitespace().collect::<Vec<_>>().join(" ");
                    let skip = flat.chars().count().saturating_sub(400);
                    flat.chars().skip(skip).collect()
                };
                let detail = if tail.is_empty() {
                    format!(
                        "Creusot output missing proof goal result for `{}` (fail-closed)",
                        item.id
                    )
                } else {
                    format!(
                        "Creusot output missing proof goal result for `{}` (fail-closed): {tail}",
                        item.id
                    )
                };
                (ProofStatus::Inconclusive, Some(detail))
            }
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

    #[test]
    fn multi_goal_valid_then_unknown_is_inconclusive() {
        let a = mk_contracted("src::lib::add");
        let out = "Goal add: Valid\nGoal add: Unknown (timeout)\n";
        let res = parse_creusot_output(out, "", true, &[&a]);
        assert_eq!(res[&a.id].0, ProofStatus::Inconclusive);

        let out_cex = "Goal add: Valid\nGoal add: Failed\n";
        let res_cex = parse_creusot_output(out_cex, "", true, &[&a]);
        assert_eq!(res_cex[&a.id].0, ProofStatus::Counterexample);
    }

    #[test]
    fn ambiguous_short_name_fails_closed() {
        let a = mk_contracted("src::mod_a::compute");
        let b = mk_contracted("src::mod_b::compute");
        let out = "Goal compute: Valid\n";
        let res = parse_creusot_output(out, "", true, &[&a, &b]);
        assert_eq!(res[&a.id].0, ProofStatus::Inconclusive);
        assert_eq!(res[&b.id].0, ProofStatus::Inconclusive);

        let qualified = "Goal mod_a::compute: Valid\nGoal mod_b::compute: Unknown\n";
        let res_q = parse_creusot_output(qualified, "", true, &[&a, &b]);
        assert_eq!(res_q[&a.id].0, ProofStatus::Proved);
        assert_eq!(res_q[&b.id].0, ProofStatus::Inconclusive);
    }

    #[test]
    fn parses_creusot_v016_proved_files_summary() {
        let a = mk_contracted("src::lib::inc_bounded");
        let b = mk_contracted("src::lib::clamp_u32");
        let real_ok = "Warning: inexistent file in source location\nProved (3 files) ✔\n";
        let res = parse_creusot_output(real_ok, "", true, &[&a, &b]);
        assert_eq!(res[&a.id].0, ProofStatus::Proved);
        assert_eq!(res[&b.id].0, ProofStatus::Proved);

        let fail_exit = parse_creusot_output("Proved (3 files) ✔\n", "", false, &[&a]);
        assert_eq!(fail_exit[&a.id].0, ProofStatus::Inconclusive);
    }
}
