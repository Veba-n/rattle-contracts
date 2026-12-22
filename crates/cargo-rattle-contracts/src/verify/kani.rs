use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rattle_ir::{ContractManifest, ProofStatus};

use crate::codegen::{
    CodegenOptions, GeneratedHarness, GeneratedSuite, detect_crate_name,
    generate_kani_harnesses_with_options,
};

use super::{
    VerifierBackend, VerifyOptions, has_word, probe_command_version, run_command_with_timeout,
    write_harness_file_confined,
};

const KANI_INSTALL_HINT: &str =
    "install with `cargo install --locked kani-verifier && cargo kani setup`";

pub struct KaniBackend;

impl VerifierBackend for KaniBackend {
    fn name(&self) -> &'static str {
        "kani"
    }

    fn probe_version(&self, root: &Path, bin_override: Option<&Path>) -> Result<String, String> {
        probe_kani_version(root, bin_override)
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
        let suite = generate_kani_harnesses_with_options(
            manifest,
            &crate_name,
            opts.include_private,
            &codegen_opts,
        )?;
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
        let Some(harness_name) = harness.harness_name.as_deref() else {
            return (ProofStatus::Skipped, harness.skip_reason.clone());
        };

        let run_res = run_kani_harness_with_timeout(
            root,
            opts.resolved_verifier_bin(),
            harness_name,
            opts.timeout_secs,
        );
        let (stdout, stderr, exit_ok, timed_out) = match run_res {
            Ok(v) => v,
            Err(e) => return (ProofStatus::Inconclusive, Some(e)),
        };

        if timed_out {
            return (
                ProofStatus::Inconclusive,
                Some(format!(
                    "Kani timed out after {}s for harness `{harness_name}`",
                    opts.timeout_secs
                )),
            );
        }

        parse_kani_output(
            &stdout,
            &stderr,
            exit_ok,
            opts.unwind,
            harness.invariant_checked,
            false,
        )
    }

    fn run_batch(
        &self,
        root: &Path,
        _manifest: &ContractManifest,
        suite: &GeneratedSuite,
        version: &str,
        opts: &VerifyOptions,
    ) -> Option<Result<BTreeMap<String, (ProofStatus, Option<String>)>, String>> {
        let eligible: Vec<&GeneratedHarness> = suite
            .harnesses
            .iter()
            .filter(|h| h.skip_reason.is_none() && h.harness_name.is_some())
            .collect();
        if opts.jobs <= 1 || eligible.len() <= 1 {
            return None;
        }

        let worker_count = opts.jobs.min(eligible.len());
        let next_idx = AtomicUsize::new(0);
        let results: Mutex<BTreeMap<String, (ProofStatus, Option<String>)>> =
            Mutex::new(BTreeMap::new());

        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                scope.spawn(|| {
                    loop {
                        let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        let Some(harness) = eligible.get(idx) else {
                            break;
                        };
                        let res = self.verify_item(root, harness, version, opts);
                        if let Ok(mut map) = results.lock() {
                            map.insert(harness.item_id.clone(), res);
                        }
                    }
                });
            }
        });

        Some(
            results
                .into_inner()
                .map_err(|_| "Kani parallel worker mutex poisoned".to_owned()),
        )
    }
}

#[must_use]
pub fn parse_kani_output(
    stdout: &str,
    stderr: &str,
    exit_ok: bool,
    unwind: Option<u32>,
    invariant_checked: bool,
    had_struct_invariant: bool,
) -> (ProofStatus, Option<String>) {
    let mut has_failure = false;
    let mut unwinding_failure = false;
    let mut rattle_unreachable = false;
    let mut cover_satisfied = false;
    let mut cover_unsatisfiable = false;
    let mut has_undetermined = false;
    let mut verification_failed = false;
    let mut verification_successful = false;
    let mut current_block = String::new();

    let flush_block = |block: &str,
                       has_failure: &mut bool,
                       unwinding_failure: &mut bool,
                       rattle_unreachable: &mut bool,
                       cover_satisfied: &mut bool,
                       cover_unsatisfiable: &mut bool,
                       has_undetermined: &mut bool| {
        if block.is_empty() {
            return;
        }
        let lower = block.to_ascii_lowercase();
        let is_unwinding = lower.contains("unwinding") || lower.contains(".unwind.");
        let is_rattle_check = lower.contains("rattle");
        let is_cover_check = block.contains("rattle_post_reachable");

        if is_cover_check {
            if has_word(block, "SATISFIED") {
                *cover_satisfied = true;
            }
            if has_word(block, "UNSATISFIABLE") || has_word(block, "UNREACHABLE") {
                *cover_unsatisfiable = true;
            }
        }

        if has_word(block, "UNREACHABLE") && is_rattle_check {
            *rattle_unreachable = true;
        }

        if has_word(block, "FAILURE") {
            if is_unwinding {
                *unwinding_failure = true;
            } else {
                *has_failure = true;
            }
        }

        if has_word(block, "UNDETERMINED") {
            *has_undetermined = true;
        }
    };

    for raw_line in stdout.lines().chain(stderr.lines()) {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("SUMMARY:") || line.starts_with("VERIFICATION:-") {
            flush_block(
                &current_block,
                &mut has_failure,
                &mut unwinding_failure,
                &mut rattle_unreachable,
                &mut cover_satisfied,
                &mut cover_unsatisfiable,
                &mut has_undetermined,
            );
            current_block.clear();
            if line.contains("VERIFICATION:- FAILED") {
                verification_failed = true;
            } else if line.contains("VERIFICATION:- SUCCESSFUL") {
                verification_successful = true;
            }
            continue;
        }

        if line.starts_with("Check ") {
            flush_block(
                &current_block,
                &mut has_failure,
                &mut unwinding_failure,
                &mut rattle_unreachable,
                &mut cover_satisfied,
                &mut cover_unsatisfiable,
                &mut has_undetermined,
            );
            current_block.clear();
        }

        if line.contains("VERIFICATION:- FAILED") {
            verification_failed = true;
        }
        if line.contains("VERIFICATION:- SUCCESSFUL") {
            verification_successful = true;
        }

        if !current_block.is_empty() {
            current_block.push('\n');
        }
        current_block.push_str(line);
    }
    flush_block(
        &current_block,
        &mut has_failure,
        &mut unwinding_failure,
        &mut rattle_unreachable,
        &mut cover_satisfied,
        &mut cover_unsatisfiable,
        &mut has_undetermined,
    );

    if has_failure
        || (verification_failed
            && !unwinding_failure
            && !has_undetermined
            && !rattle_unreachable
            && !cover_unsatisfiable)
    {
        return (
            ProofStatus::Counterexample,
            Some("Kani reported assertion failure / counterexample".to_owned()),
        );
    }

    if rattle_unreachable || cover_unsatisfiable {
        return (
            ProofStatus::Vacuous,
            Some("vacuous proof: `rattle_post_reachable` unreachable or unsatisfiable".to_owned()),
        );
    }

    if unwinding_failure || has_undetermined {
        return (
            ProofStatus::Inconclusive,
            Some("Kani proof inconclusive (UNDETERMINED or unwinding bound exceeded)".to_owned()),
        );
    }

    if exit_ok && verification_successful && cover_satisfied {
        if had_struct_invariant && !invariant_checked {
            return (
                ProofStatus::Skipped,
                Some("struct invariant omitted (no rattle-contracts dep)".to_owned()),
            );
        }
        if let Some(u) = unwind {
            return (
                ProofStatus::BoundedProved,
                Some(format!("bounded proof succeeded (unwind={u})")),
            );
        }
        return (ProofStatus::Proved, None);
    }

    let detail = if !exit_ok {
        let hint = stdout
            .lines()
            .chain(stderr.lines())
            .map(str::trim)
            .rfind(|l| {
                let low = l.to_ascii_lowercase();
                low.contains("error") || low.contains("failed") || low.contains("no harness")
            })
            .or_else(|| {
                stderr
                    .lines()
                    .chain(stdout.lines())
                    .map(str::trim)
                    .rfind(|l| !l.is_empty())
            })
            .map(|l| l.chars().take(240).collect::<String>());
        let tail: String = {
            let all = format!("{stdout}\n{stderr}");
            let flat = all.split_whitespace().collect::<Vec<_>>().join(" ");
            let skip = flat.chars().count().saturating_sub(500);
            flat.chars().skip(skip).collect()
        };
        let hint = hint.map(|h| format!("{h} | tail: {tail}"));
        match hint {
            Some(line) => {
                format!("Kani exited with non-zero status without clean proof summary: {line}")
            }
            None => "Kani exited with non-zero status without clean proof summary".to_owned(),
        }
    } else if !verification_successful {
        "missing `VERIFICATION:- SUCCESSFUL` in Kani output".to_owned()
    } else {
        "missing `rattle_post_reachable` SATISFIED cover check in Kani output".to_owned()
    };
    (ProofStatus::Inconclusive, Some(detail))
}

pub fn build_kani_command(kani_bin: Option<&Path>) -> Command {
    match kani_bin {
        Some(bin) => Command::new(bin),
        None => {
            let mut cmd = Command::new("cargo");
            cmd.arg("kani");
            cmd
        }
    }
}

pub fn probe_kani_version(root: &Path, kani_bin: Option<&Path>) -> Result<String, String> {
    let cmd = build_kani_command(kani_bin);
    let label = kani_bin.map_or_else(
        || "`cargo kani`".to_owned(),
        |p| format!("`{}`", p.display()),
    );
    probe_command_version(cmd, root, &label, "kani", KANI_INSTALL_HINT)
}

pub fn run_kani_harness_with_timeout(
    root: &Path,
    kani_bin: Option<&Path>,
    harness_name: &str,
    timeout_secs: u64,
) -> Result<(String, String, bool, bool), String> {
    let mut cmd = build_kani_command(kani_bin);
    cmd.args(["--tests", "--harness", harness_name]);
    run_command_with_timeout(
        cmd,
        root,
        &format!("Kani for harness `{harness_name}`"),
        timeout_secs,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kani_outputs_strictly() {
        let ok_out = "\
Check 1: verify_add.assertion.1 - rattle ensures failed\n\
\t - Status: SUCCESS\n\
Check 2: verify_add.cover.1 - rattle_post_reachable\n\
\t - Status: SATISFIED\n\
VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(ok_out, "", true, None, false, false).0,
            ProofStatus::Proved
        );
        assert_eq!(
            parse_kani_output(ok_out, "", true, Some(4), false, false).0,
            ProofStatus::BoundedProved
        );
        assert_eq!(
            parse_kani_output(ok_out, "", true, None, false, true),
            (
                ProofStatus::Skipped,
                Some("struct invariant omitted (no rattle-contracts dep)".to_owned())
            )
        );

        let vacuous_cover = "\
Check 1: rattle ensures failed\n\
\t - Status: UNREACHABLE\n\
Check 2: rattle_post_reachable\n\
\t - Status: UNSATISFIABLE\n\
VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(vacuous_cover, "", true, None, false, false).0,
            ProofStatus::Vacuous
        );

        let cex = "\
Check 1: rattle ensures failed\n\
\t - Status: FAILURE\n\
VERIFICATION:- FAILED\n";
        assert_eq!(
            parse_kani_output(cex, "", false, None, false, false).0,
            ProofStatus::Counterexample
        );

        let missing_cover = "VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(missing_cover, "", true, None, false, false).0,
            ProofStatus::Inconclusive
        );

        let undet = "\
Check 1: loop\n\
\t - Status: UNDETERMINED\n\
VERIFICATION:- INCONCLUSIVE\n";
        assert_eq!(
            parse_kani_output(undet, "", false, None, false, false).0,
            ProofStatus::Inconclusive
        );

        // Real Kani format puts `- Status:` BEFORE `- Description:` and emits passing unwinding assertions.
        let real_kani_ok = "\
Check 1: foo.unwind.1\n\
\t - Status: SUCCESS\n\
\t - Description: \"unwinding assertion loop 0\"\n\
Check 2: verify_src_lib_account_deposit.cover.1\n\
\t - Status: SATISFIED\n\
\t - Description: \"rattle_post_reachable\"\n\
\t - Location: tests/rattle_kani.rs:14:9 in function verify_src_lib_account_deposit\n\
VERIFICATION:- SUCCESSFUL\n";
        assert_eq!(
            parse_kani_output(real_kani_ok, "", true, None, true, true).0,
            ProofStatus::Proved
        );

        let real_kani_unwind_fail = "\
Check 1: foo.unwind.1\n\
\t - Status: FAILURE\n\
\t - Description: \"unwinding assertion loop 0\"\n\
Check 2: verify_foo.cover.1\n\
\t - Status: SATISFIED\n\
\t - Description: \"rattle_post_reachable\"\n\
VERIFICATION:- FAILED\n";
        assert_eq!(
            parse_kani_output(real_kani_unwind_fail, "", false, Some(2), false, false).0,
            ProofStatus::Inconclusive
        );
    }
}
