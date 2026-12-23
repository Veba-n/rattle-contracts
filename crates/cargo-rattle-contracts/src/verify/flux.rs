use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use rattle_ir::{ContractItem, ContractManifest, ContractStatus, ItemKind, ProofStatus};

use crate::codegen::{GeneratedHarness, GeneratedSuite};

use super::{
    VerifierBackend, VerifyOptions, contains_ident_pattern, has_word, normalize_tokens,
    probe_command_version, run_command_with_timeout, sanitize_item_harness_name,
    scan_crate_src_for_escapes,
};

const FLUX_INSTALL_HINT: &str =
    "install Flux (`cargo-flux` / `rustc-flux`) per https://flux-rs.github.io/flux/";

pub struct FluxBackend;

impl VerifierBackend for FluxBackend {
    fn name(&self) -> &'static str {
        "flux"
    }

    fn probe_version(&self, root: &Path, bin_override: Option<&Path>) -> Result<String, String> {
        let cmd = build_flux_probe_command(bin_override);
        let label = bin_override.map_or_else(
            || "`cargo flux`".to_owned(),
            |p| format!("`{}`", p.display()),
        );
        probe_command_version(cmd, root, &label, "flux", FLUX_INSTALL_HINT)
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

            if let Err(reason) = is_flux_refinement_eligible(item) {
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
        if !has_flux_metadata_enabled(root) {
            return (
                ProofStatus::Inconclusive,
                Some("missing [package.metadata.flux] enabled = true".to_owned()),
            );
        }
        let cmd = build_flux_command(root, opts.resolved_verifier_bin());
        let Ok((stdout, stderr, exit_ok, timed_out)) =
            run_command_with_timeout(cmd, root, "Flux", opts.timeout_secs)
        else {
            return (
                ProofStatus::Inconclusive,
                Some("failed executing Flux".to_owned()),
            );
        };
        if timed_out {
            return (
                ProofStatus::Inconclusive,
                Some(format!("Flux timed out after {}s", opts.timeout_secs)),
            );
        }
        let combined = format!("{stdout}\n{stderr}");
        let lower = combined.to_ascii_lowercase();
        if combined.contains("error[E0999]")
            || combined.contains("error[FLUX]")
            || lower.contains("refinement type error")
            || lower.contains("postcondition might not hold")
        {
            return (
                ProofStatus::Counterexample,
                Some("Flux reported refinement type error".to_owned()),
            );
        }
        if exit_ok && !has_flux_errors(&combined) {
            if has_flux_verification_evidence(&combined) {
                return (ProofStatus::Proved, None);
            }
            return (
                ProofStatus::Inconclusive,
                Some("Flux exited 0 without explicit verification output (fail-closed)".to_owned()),
            );
        }
        (
            ProofStatus::Inconclusive,
            Some("Flux exited with non-zero status".to_owned()),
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

        if eligible_items.is_empty() {
            return Some(Ok(BTreeMap::new()));
        }

        let escape_findings = scan_crate_src_for_escapes(root, "flux");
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

        if !has_flux_metadata_enabled(root) {
            let detail = "missing [package.metadata.flux] enabled = true".to_owned();
            for item in &eligible_items {
                results.insert(
                    item.id.clone(),
                    (ProofStatus::Inconclusive, Some(detail.clone())),
                );
            }
            return Some(Ok(results));
        }

        let cmd = build_flux_command(root, opts.resolved_verifier_bin());
        let (stdout, stderr, exit_ok, timed_out) =
            match run_command_with_timeout(cmd, root, "Flux", opts.timeout_secs) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };

        if timed_out {
            for item in eligible_items {
                results.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Inconclusive,
                        Some(format!("Flux timed out after {}s", opts.timeout_secs)),
                    ),
                );
            }
            return Some(Ok(results));
        }

        let parsed = parse_flux_output(&stdout, &stderr, exit_ok, &eligible_items);
        results.extend(parsed);
        Some(Ok(results))
    }
}

fn has_flux_feature(root: &Path) -> bool {
    let cargo_toml = root.join("Cargo.toml");
    let Ok(content) =
        crate::config::read_to_string_bounded(&cargo_toml, crate::config::MAX_SOURCE_BYTES)
    else {
        return false;
    };
    let Ok(val) = content.parse::<toml::Value>() else {
        return false;
    };
    val.get("features").and_then(|f| f.get("flux")).is_some()
}

fn build_flux_probe_command(bin_override: Option<&Path>) -> Command {
    match bin_override {
        Some(bin) => Command::new(bin),
        None => {
            let mut cmd = Command::new("cargo");
            cmd.arg("flux");
            cmd
        }
    }
}

fn build_flux_command(root: &Path, bin_override: Option<&Path>) -> Command {
    let mut cmd = build_flux_probe_command(bin_override);
    if bin_override.is_none() {
        let flags = match std::env::var("RUSTFLAGS") {
            Ok(existing) if !existing.trim().is_empty() => format!("{existing} --cfg flux"),
            _ => "--cfg flux".to_owned(),
        };
        cmd.env("RUSTFLAGS", flags);
        if has_flux_feature(root) {
            cmd.args(["--features", "flux"]);
        }
    }
    cmd
}

fn has_disallowed_method_call(clause: &str) -> bool {
    let bytes = clause.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'.' {
            let mut j = i + 1;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let ident_start = j;
            if ident_start < len
                && (bytes[ident_start].is_ascii_alphabetic() || bytes[ident_start] == b'_')
            {
                while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                let method = &clause[ident_start..j];
                let mut k = j;
                while k < len && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < len && bytes[k] == b'(' && method != "len" {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Checks whether a manifest item fits within the Flux refinement type subset.
pub fn is_flux_refinement_eligible(item: &ContractItem) -> Result<(), &'static str> {
    if item.exempt.is_some() {
        return Err("item is marked exempt");
    }
    if item.status != ContractStatus::Contracted {
        return Err("item has no contracts");
    }
    let sig = item.signature.as_str();
    if sig.contains("async fn ") || sig.starts_with("async ") {
        return Err("unsupported in flux refinement subset");
    }
    if sig.contains("unsafe fn ") || sig.starts_with("unsafe ") {
        return Err("unsupported in flux refinement subset");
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
        return Err("unsupported in flux refinement subset");
    }
    if sig.contains("impl ")
        || item.output_ty.contains("impl ")
        || item.inputs.iter().any(|p| p.ty.contains("impl "))
    {
        return Err("unsupported in flux refinement subset");
    }
    for clause in item
        .requires
        .iter()
        .chain(item.ensures.iter())
        .chain(item.invariants.iter())
    {
        let norm = normalize_tokens(clause);
        if contains_ident_pattern(&norm, "old(") || has_disallowed_method_call(clause) {
            return Err("unsupported in flux refinement subset");
        }
    }
    if item
        .inputs
        .iter()
        .any(|p| p.name == "self" || p.ty.contains("Self"))
        || !item.invariants.is_empty()
    {
        return Err("unsupported in flux refinement subset");
    }
    Ok(())
}

fn has_flux_metadata_enabled(root: &Path) -> bool {
    let cargo_toml = root.join("Cargo.toml");
    let Ok(content) =
        crate::config::read_to_string_bounded(&cargo_toml, crate::config::MAX_SOURCE_BYTES)
    else {
        return false;
    };
    let Ok(val) = content.parse::<toml::Value>() else {
        return false;
    };
    val.get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("flux"))
        .and_then(|f| f.get("enabled"))
        .and_then(toml::Value::as_bool)
        == Some(true)
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Parses the final real Flux driver summary line:
/// `summary. 3 functions processed: 3 checked; 0 trusted; 0 ignored. 5 constraints solved.`
fn parse_last_flux_summary(text: &str) -> Option<(usize, usize)> {
    let clean = strip_ansi(text);
    let mut last = None;
    for raw in clean.lines() {
        let lower = raw.trim().to_ascii_lowercase();
        if !lower.contains("functions processed:") || !lower.contains("constraints solved") {
            continue;
        }
        let mut checked = None;
        let mut trusted = None;
        for part in lower.split([':', ';', '.']) {
            let mut it = part.split_whitespace();
            if let (Some(num_s), Some(label)) = (it.next(), it.next())
                && let Ok(n) = num_s.parse::<usize>()
            {
                if label == "checked" {
                    checked = Some(n);
                } else if label == "trusted" {
                    trusted = Some(n);
                }
            }
        }
        if let (Some(c), Some(t)) = (checked, trusted) {
            last = Some((c, t));
        }
    }
    last
}

fn has_flux_verification_evidence(text: &str) -> bool {
    if let Some((checked, trusted)) = parse_last_flux_summary(text) {
        return checked > 0 && trusted == 0;
    }
    let lower = strip_ansi(text).to_ascii_lowercase();
    lower.contains("flux: verified")
        || lower.contains("flux checked")
        || lower.contains("0 refinement errors")
        || lower.contains("refinement checks passed")
        || lower.contains("flux-rs")
        || lower.contains("liquid-fixpoint")
}

fn has_flux_errors(text: &str) -> bool {
    text.lines().any(|raw| {
        let line = raw.trim();
        line.starts_with("error[") || line.starts_with("error:")
    })
}

fn item_short_name(id: &str) -> &str {
    id.rsplit("::").next().unwrap_or(id)
}

#[must_use]
pub fn parse_flux_output(
    stdout: &str,
    stderr: &str,
    exit_ok: bool,
    items: &[&ContractItem],
) -> BTreeMap<String, (ProofStatus, Option<String>)> {
    let combined = format!("{stdout}\n{stderr}");
    let lower = combined.to_ascii_lowercase();
    let has_refinement_err = combined.contains("error[E0999]")
        || combined.contains("error[FLUX]")
        || lower.contains("refinement type error")
        || lower.contains("postcondition might not hold");

    let mut cex_items: BTreeSet<String> = BTreeSet::new();
    let mut in_refinement_block = false;

    for raw_line in stdout.lines().chain(stderr.lines()) {
        let line = raw_line.trim();
        if line.is_empty() {
            in_refinement_block = false;
            continue;
        }
        let line_lower = line.to_ascii_lowercase();
        if line.contains("error[E0999]")
            || line.contains("error[FLUX]")
            || line_lower.contains("refinement type error")
            || line_lower.contains("postcondition might not hold")
        {
            in_refinement_block = true;
        } else if line.starts_with("error[") || line.starts_with("error:") {
            in_refinement_block = false;
        }

        if in_refinement_block {
            for item in items {
                let short = item_short_name(&item.id);
                if line.contains(&item.id)
                    || has_word(line, short)
                    || (!item.file.is_empty() && line.contains(&item.file))
                {
                    cex_items.insert(item.id.clone());
                }
            }
        }
    }

    let mut out = BTreeMap::new();
    if has_refinement_err {
        for item in items {
            if cex_items.is_empty() || cex_items.contains(&item.id) {
                out.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Counterexample,
                        Some("Flux reported refinement type error".to_owned()),
                    ),
                );
            } else {
                out.insert(
                    item.id.clone(),
                    (
                        ProofStatus::Inconclusive,
                        Some("Flux reported refinement error in another item".to_owned()),
                    ),
                );
            }
        }
        return out;
    }

    if exit_ok && !has_flux_errors(&combined) {
        if has_flux_verification_evidence(&combined) {
            for item in items {
                out.insert(item.id.clone(), (ProofStatus::Proved, None));
            }
        } else {
            let tail: String = {
                let flat = combined.split_whitespace().collect::<Vec<_>>().join(" ");
                let skip = flat.chars().count().saturating_sub(400);
                flat.chars().skip(skip).collect()
            };
            let detail = if tail.is_empty() {
                "Flux exited 0 without explicit verification output (fail-closed)".to_owned()
            } else {
                format!("Flux exited 0 without explicit verification output (fail-closed): {tail}")
            };
            for item in items {
                out.insert(
                    item.id.clone(),
                    (ProofStatus::Inconclusive, Some(detail.clone())),
                );
            }
        }
        return out;
    }

    let tail: String = {
        let flat = combined.split_whitespace().collect::<Vec<_>>().join(" ");
        let skip = flat.chars().count().saturating_sub(400);
        flat.chars().skip(skip).collect()
    };
    let detail = if tail.is_empty() {
        "Flux exited with non-zero status or compiler error".to_owned()
    } else {
        format!("Flux exited with non-zero status or compiler error: {tail}")
    };
    for item in items {
        out.insert(
            item.id.clone(),
            (ProofStatus::Inconclusive, Some(detail.clone())),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattle_ir::{ProofInfo, Visibility};

    fn mk_item(id: &str, requires: Vec<&str>, ensures: Vec<&str>) -> ContractItem {
        ContractItem {
            id: id.to_owned(),
            kind: ItemKind::Fn,
            visibility: Visibility::Pub,
            file: "src/lib.rs".to_owned(),
            line: 10,
            signature: format!("pub fn {}(x: i32) -> i32", item_short_name(id)),
            generics: Vec::new(),
            status: ContractStatus::Contracted,
            opaque: false,
            inputs: Vec::new(),
            output_ty: "i32".to_owned(),
            calls: Vec::new(),
            unconstrained_inputs: Vec::new(),
            constrains_output: true,
            exit_points: 1,
            requires: requires.into_iter().map(str::to_owned).collect(),
            ensures: ensures.into_iter().map(str::to_owned).collect(),
            invariants: Vec::new(),
            loop_invariants: Vec::new(),
            spec_refs: Vec::new(),
            exempt: None,
            body_hash: "h".to_owned(),
            proof: ProofInfo::default(),
        }
    }

    #[test]
    fn checks_flux_refinement_eligibility() {
        let ok = mk_item("src::lib::inc", vec!["x > 0"], vec!["ret >= x"]);
        assert!(is_flux_refinement_eligible(&ok).is_ok());

        let len_ok = mk_item("src::lib::non_empty", vec!["s.len() > 0"], vec!["ret > 0"]);
        assert!(is_flux_refinement_eligible(&len_ok).is_ok());

        let old_bad = mk_item("src::lib::dep", vec!["x > 0"], vec!["ret == old(x) + 1"]);
        assert_eq!(
            is_flux_refinement_eligible(&old_bad),
            Err("unsupported in flux refinement subset")
        );

        let method_bad = mk_item("src::lib::m", vec!["x.is_positive()"], vec!["ret > 0"]);
        assert_eq!(
            is_flux_refinement_eligible(&method_bad),
            Err("unsupported in flux refinement subset")
        );
    }

    #[test]
    fn parses_flux_outputs() {
        let a = mk_item("src::lib::inc", vec!["x > 0"], vec!["ret >= x"]);
        let res_empty = parse_flux_output("", "", true, &[&a]);
        assert_eq!(res_empty[&a.id].0, ProofStatus::Inconclusive);

        let res_ok = parse_flux_output("flux: 0 refinement errors\n", "", true, &[&a]);
        assert_eq!(res_ok[&a.id].0, ProofStatus::Proved);

        let err_out = "error[E0999]: refinement type error\n --> src/lib.rs:10:5\n";
        let res_err = parse_flux_output("", err_out, false, &[&a]);
        assert_eq!(res_err[&a.id].0, ProofStatus::Counterexample);

        let real_flux_ok = "\x1b[1msummary.\x1b[0m 60 functions processed: 2 checked; 58 trusted; 0 ignored. 0 constraints solved. Finished in 34.97ms\n\
\x1b[1msummary.\x1b[0m 3 functions processed: 3 checked; 0 trusted; 0 ignored. 5 constraints solved. Finished in 103.10ms\n";
        let res_real = parse_flux_output("", real_flux_ok, true, &[&a]);
        assert_eq!(res_real[&a.id].0, ProofStatus::Proved);

        let real_flux_trusted = "summary. 3 functions processed: 0 checked; 3 trusted; 0 ignored. 0 constraints solved.\n";
        let res_trusted = parse_flux_output("", real_flux_trusted, true, &[&a]);
        assert_eq!(res_trusted[&a.id].0, ProofStatus::Inconclusive);
    }

    #[test]
    fn checks_flux_cargo_metadata_enabled() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(!has_flux_metadata_enabled(dir.path()));

        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        )
        .expect("write Cargo.toml");
        assert!(!has_flux_metadata_enabled(dir.path()));

        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[package.metadata.flux]\nenabled = true\n",
        )
        .expect("write Cargo.toml");
        assert!(has_flux_metadata_enabled(dir.path()));
    }
}
