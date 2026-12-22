mod baseline;
mod codegen;
mod config;
mod report;
mod scanner;
mod templates;
mod verify;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::{Parser, Subcommand, ValueEnum};
use rattle_ir::{
    BoundaryFindingKind, ContractManifest, ContractStatus, ItemKind, ProofInfo, ProofStatus,
    build_boundary_map, diff_manifests,
};

use crate::baseline::BaselineFile;
use crate::config::{
    MAX_JSON_BYTES, MAX_SOURCE_BYTES, RattleConfig, Scope, read_to_string_bounded,
};
use crate::report::{OutputFormat, render_diagnostics};
use crate::scanner::{Diagnostic, Severity, scan_workspace};

#[derive(Parser)]
#[command(name = "cargo-rattle-contracts", bin_name = "cargo rattle-contracts")]
#[command(about = "Stable-Rust contract enforcement, ratchet baseline, manifest, and PR diff CLI")]
#[command(after_help = concat!("Repository: ", env!("CARGO_PKG_REPOSITORY")))]
struct Cli {
    /// Handles `cargo rattle-contracts <subcommand>` invocation where cargo injects `rattle-contracts` as `argv[1]`.
    #[command(subcommand)]
    cmd: RootCmd,
}

#[derive(Subcommand)]
enum RootCmd {
    /// Invoked automatically when executed via `cargo rattle-contracts`.
    RattleContracts(InnerArgs),
    #[command(flatten)]
    Direct(InnerCmd),
}

#[derive(Parser)]
struct InnerArgs {
    #[command(subcommand)]
    cmd: InnerCmd,
}

#[derive(Subcommand)]
enum InnerCmd {
    /// Scaffold `rattle.toml`, `AGENTS.md`, and optional GitHub Actions workflow.
    Init {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        with_ci: bool,
        #[arg(long)]
        force: bool,
    },
    /// Enforce contract coverage, exemption hygiene, tautology, purity, and opaque rules.
    Check {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        /// Require contracts or exemptions on all functions (including private).
        #[arg(long)]
        strict: bool,
        /// Ratchet baseline JSON path (existing items warn; new items fail).
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Restrict check to Rust files changed relative to `<git-ref>` (plus working tree).
        #[arg(long)]
        changed_since: Option<String>,
        #[arg(long, value_enum, default_value = "text")]
        format: CliFormat,
        /// Also write deterministic `contracts-manifest.json` to this path.
        #[arg(long)]
        manifest: Option<PathBuf>,
        /// Fail if a contracted function calls an uncontracted (`missing`) function.
        #[arg(long)]
        deny_unchecked_calls: bool,
        /// Emit warnings for inputs/outputs lacking `requires`/`ensures` constraints.
        #[arg(long)]
        warn_io_gaps: bool,
        /// Emit warnings when non-opaque functions call into `#[opaque]` boundaries.
        #[arg(long)]
        warn_opaque_entries: bool,
        /// Require all contracted functions/methods to have `proved` status.
        #[arg(long)]
        require_proved: bool,
        /// Accept `bounded_proved` status when `--require-proved` is active.
        #[arg(long)]
        allow_bounded: bool,
        /// Load proof statuses from an existing `contracts-manifest.json` emitted by `verify`.
        #[arg(long)]
        manifest_in: Option<PathBuf>,
    },
    /// Run formal verification harnesses (Kani) and record proof status & cache.
    Verify {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        /// Verification backend (defaults to `[verify].backend` or `"kani"`).
        #[arg(long)]
        backend: Option<String>,
        /// Write updated `contracts-manifest.json` with proof results to this path.
        #[arg(long)]
        manifest: Option<PathBuf>,
        /// Kani loop unwind bound (marks proofs as `bounded_proved`).
        #[arg(long)]
        unwind: Option<u32>,
        /// Per-harness execution timeout in seconds.
        #[arg(long)]
        timeout_secs: Option<u64>,
        /// Ignore cached proof results and force re-verification.
        #[arg(long)]
        no_cache: bool,
        /// Fail if any contracted function/method is not proved.
        #[arg(long)]
        require_proved: bool,
        /// Accept `bounded_proved` status when `--require-proved` is active.
        #[arg(long)]
        allow_bounded: bool,
        /// Include private functions/methods when generating and running harnesses.
        #[arg(long)]
        include_private: bool,
        /// Fall back to `kani::any::<T>()` for unknown parameter types.
        #[arg(long)]
        arbitrary: bool,
        /// Bind generic type parameter to a concrete type (`T=u32`), repeatable.
        #[arg(long = "type-binding", value_name = "PARAM=TYPE")]
        type_binding: Vec<String>,
        #[arg(long, value_enum, default_value = "text")]
        format: CliFormat,
        /// Output path for generated Kani harness file.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Override Kani driver binary (e.g., `/path/to/cargo-kani` or mock shim).
        #[arg(long)]
        kani_bin: Option<PathBuf>,
        /// Override verifier binary (e.g., `cargo-creusot`, `cargo-flux`, `verus`, or mock shim).
        #[arg(long)]
        verifier_bin: Option<PathBuf>,
        /// Allow executing `verifier_bin`/`kani_bin` configured in `rattle.toml`.
        #[arg(long)]
        trust_config_bins: bool,
        /// Number of parallel verification jobs (defaults to `[verify].jobs` or `1`).
        #[arg(long)]
        jobs: Option<usize>,
    },
    /// Map inputs, outputs, contracts, and caller->callee boundaries across the workspace.
    Map {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        strict: bool,
        #[arg(long, value_enum, default_value = "text")]
        format: MapFormat,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Generate or shrink `rattle-baseline.json` for gradual ratchet adoption.
    Baseline {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        output: Option<PathBuf>,
        /// Shrink existing baseline by removing resolved items (refuses growth unless `--allow-growth`).
        #[arg(long)]
        update: bool,
        #[arg(long)]
        allow_growth: bool,
    },
    /// Emit deterministic sorted `contracts-manifest.json`.
    Manifest {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        strict: bool,
        #[arg(short, long, default_value = "contracts-manifest.json")]
        output: PathBuf,
    },
    /// Compare two `contracts-manifest.json` snapshots for PR review.
    Diff {
        old: PathBuf,
        new: PathBuf,
        #[arg(long, value_enum, default_value = "md")]
        format: DiffFormat,
        #[arg(long)]
        fail_on_removed: bool,
    },
    /// Generate runnable `proptest` property tests from contracts (Phase 2).
    Proptest {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long)]
        crate_name: Option<String>,
        #[arg(long)]
        include_private: bool,
        /// Generate `arbitrary::Arbitrary` fallback strategies for unknown parameter types.
        #[arg(long)]
        arbitrary: bool,
        /// Bind generic type parameter to a concrete type (`T=u32`), repeatable.
        #[arg(long = "type-binding", value_name = "PARAM=TYPE")]
        type_binding: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Probe local toolchain, optional nightly/Kani/proptest readiness, and config status.
    Doctor {
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Generate `#[cfg(kani)]` proof harnesses & lowered contract comments from contracts (Phase 2).
    Kani {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long)]
        crate_name: Option<String>,
        #[arg(long)]
        include_private: bool,
        /// Fall back to `kani::any::<T>()` for unknown parameter types.
        #[arg(long)]
        arbitrary: bool,
        /// Bind generic type parameter to a concrete type (`T=u32`), repeatable.
        #[arg(long = "type-binding", value_name = "PARAM=TYPE")]
        type_binding: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Generate standalone Verus `verus! { ... }` proof module from contracts.
    Verus {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long)]
        crate_name: Option<String>,
        #[arg(long)]
        include_private: bool,
        /// Fall back to arbitrary values when supported.
        #[arg(long)]
        arbitrary: bool,
        /// Bind generic type parameter to a concrete type (`T=u32`), repeatable.
        #[arg(long = "type-binding", value_name = "PARAM=TYPE")]
        type_binding: Vec<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliFormat {
    Text,
    Json,
    Github,
    Sarif,
}

#[derive(Clone, Copy, ValueEnum)]
enum DiffFormat {
    Md,
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
enum MapFormat {
    Text,
    Mermaid,
    Dot,
    Json,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cmd = match cli.cmd {
        RootCmd::RattleContracts(args) => args.cmd,
        RootCmd::Direct(cmd) => cmd,
    };
    match run(cmd) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("cargo-rattle-contracts error: {err}");
            ExitCode::from(2)
        }
    }
}

fn run(cmd: InnerCmd) -> Result<ExitCode, String> {
    match cmd {
        InnerCmd::Init {
            root,
            with_ci,
            force,
        } => cmd_init(&root, with_ci, force),
        InnerCmd::Check {
            root,
            config,
            strict,
            baseline,
            changed_since,
            format,
            manifest,
            deny_unchecked_calls,
            warn_io_gaps,
            warn_opaque_entries,
            require_proved,
            allow_bounded,
            manifest_in,
        } => cmd_check(
            &root,
            config.as_deref(),
            strict,
            baseline.as_deref(),
            changed_since.as_deref(),
            match format {
                CliFormat::Text => OutputFormat::Text,
                CliFormat::Json => OutputFormat::Json,
                CliFormat::Github => OutputFormat::Github,
                CliFormat::Sarif => OutputFormat::Sarif,
            },
            manifest.as_deref(),
            deny_unchecked_calls,
            warn_io_gaps,
            warn_opaque_entries,
            require_proved,
            allow_bounded,
            manifest_in.as_deref(),
        ),
        InnerCmd::Verify {
            root,
            config,
            backend,
            manifest,
            unwind,
            timeout_secs,
            no_cache,
            require_proved,
            allow_bounded,
            include_private,
            arbitrary,
            type_binding,
            format,
            output,
            kani_bin,
            verifier_bin,
            trust_config_bins,
            jobs,
        } => cmd_verify(
            &root,
            config.as_deref(),
            backend.as_deref(),
            manifest.as_deref(),
            unwind,
            timeout_secs,
            no_cache,
            require_proved,
            allow_bounded,
            include_private,
            arbitrary,
            &type_binding,
            match format {
                CliFormat::Text => OutputFormat::Text,
                CliFormat::Json => OutputFormat::Json,
                CliFormat::Github => OutputFormat::Github,
                CliFormat::Sarif => OutputFormat::Sarif,
            },
            output.as_deref(),
            kani_bin.as_deref(),
            verifier_bin.as_deref(),
            trust_config_bins,
            jobs,
        ),
        InnerCmd::Map {
            root,
            config,
            strict,
            format,
            output,
        } => cmd_map(&root, config.as_deref(), strict, format, output.as_deref()),
        InnerCmd::Baseline {
            root,
            config,
            strict,
            output,
            update,
            allow_growth,
        } => cmd_baseline(
            &root,
            config.as_deref(),
            strict,
            output.as_deref(),
            update,
            allow_growth,
        ),
        InnerCmd::Manifest {
            root,
            config,
            strict,
            output,
        } => cmd_manifest(&root, config.as_deref(), strict, &output),
        InnerCmd::Diff {
            old,
            new,
            format,
            fail_on_removed,
        } => cmd_diff(&old, &new, format, fail_on_removed),
        InnerCmd::Proptest {
            root,
            config,
            manifest,
            crate_name,
            include_private,
            arbitrary,
            type_binding,
            output,
        } => cmd_codegen(
            CodegenTarget::Proptest,
            &root,
            config.as_deref(),
            manifest.as_deref(),
            crate_name.as_deref(),
            include_private,
            arbitrary,
            &type_binding,
            output.as_deref(),
        ),
        InnerCmd::Kani {
            root,
            config,
            manifest,
            crate_name,
            include_private,
            arbitrary,
            type_binding,
            output,
        } => cmd_codegen(
            CodegenTarget::Kani,
            &root,
            config.as_deref(),
            manifest.as_deref(),
            crate_name.as_deref(),
            include_private,
            arbitrary,
            &type_binding,
            output.as_deref(),
        ),
        InnerCmd::Verus {
            root,
            config,
            manifest,
            crate_name,
            include_private,
            arbitrary,
            type_binding,
            output,
        } => cmd_codegen(
            CodegenTarget::Verus,
            &root,
            config.as_deref(),
            manifest.as_deref(),
            crate_name.as_deref(),
            include_private,
            arbitrary,
            &type_binding,
            output.as_deref(),
        ),
        InnerCmd::Doctor { root } => cmd_doctor(&root),
    }
}

fn write_scaffold(path: &Path, content: &str, force: bool) -> Result<(), String> {
    if path.exists() && !force {
        println!("skipped existing {}", path.display());
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
    }
    std::fs::write(path, content).map_err(|e| format!("failed writing {}: {e}", path.display()))?;
    println!("wrote {}", path.display());
    Ok(())
}

fn cmd_init(root: &Path, with_ci: bool, force: bool) -> Result<ExitCode, String> {
    write_scaffold(&root.join("rattle.toml"), templates::RATTLE_TOML_TPL, force)?;
    write_scaffold(&root.join("AGENTS.md"), templates::AGENTS_MD_TPL, force)?;
    if with_ci {
        write_scaffold(
            &root.join(".github/workflows/contracts.yml"),
            templates::GITHUB_WORKFLOW_TPL,
            force,
        )?;
    }
    let cfg = RattleConfig::load_or_default(root, None)?;
    let scan = scan_workspace(root, &cfg, None, None)?;
    let s = &scan.manifest.summary;
    println!(
        "initial dry-run: checked={} contracted={} exempt={} missing={} coverage={:.2}%",
        s.total_checked, s.contracted, s.exempt, s.missing, s.coverage_pct
    );
    Ok(ExitCode::SUCCESS)
}

fn resolve_under_root(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_check(
    root: &Path,
    config_path: Option<&Path>,
    strict: bool,
    baseline_path: Option<&Path>,
    changed_since: Option<&str>,
    format: OutputFormat,
    manifest_out: Option<&Path>,
    deny_unchecked_calls: bool,
    warn_io_gaps: bool,
    warn_opaque_entries: bool,
    require_proved: bool,
    allow_bounded: bool,
    manifest_in: Option<&Path>,
) -> Result<ExitCode, String> {
    let cfg = RattleConfig::load_or_default(root, config_path)?;
    let scope = if strict { Some(Scope::All) } else { None };
    let changed = match changed_since {
        Some(git_ref) => Some(git_changed_rs_files(root, git_ref)?),
        None => None,
    };

    let mut scan = scan_workspace(root, &cfg, scope, changed.as_ref())?;

    if let Some(m_in) = manifest_in {
        let raw = read_to_string_bounded(m_in, MAX_JSON_BYTES)?;
        let prior = ContractManifest::from_json(&raw)
            .map_err(|e| format!("invalid manifest JSON {}: {e}", m_in.display()))?;
        let proof_by_id: BTreeMap<String, ProofInfo> = prior
            .items
            .into_iter()
            .map(|item| (item.id, item.proof))
            .collect();
        let mut merged_items = scan.manifest.items;
        for item in &mut merged_items {
            if let Some(proof) = proof_by_id.get(&item.id) {
                item.proof = proof.clone();
            }
        }
        scan.manifest = ContractManifest::new(
            scan.manifest.workspace_root,
            merged_items,
            scan.manifest.summary.tautology_warnings,
            scan.manifest.summary.opaque_violations,
        );
    }

    if require_proved || cfg.verify.require_proved {
        for item in &scan.manifest.items {
            if item.status != ContractStatus::Contracted
                || !matches!(item.kind, ItemKind::Fn | ItemKind::Method)
            {
                continue;
            }
            let ok = item.proof.status == ProofStatus::Proved
                || (allow_bounded && item.proof.status == ProofStatus::BoundedProved);
            if !ok {
                scan.diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    rule: "proof_required".to_owned(),
                    item_id: item.id.clone(),
                    file: item.file.clone(),
                    line: item.line,
                    message: format!(
                        "contracted item `{}` has proof status `{}` (expected `proved`{})",
                        item.id,
                        item.proof.status.as_str(),
                        if allow_bounded {
                            " or `bounded_proved`"
                        } else {
                            ""
                        }
                    ),
                    baseline_eligible: false,
                });
            }
        }
    }

    if deny_unchecked_calls || warn_io_gaps || warn_opaque_entries {
        let map = build_boundary_map(&scan.manifest);
        for f in map.findings {
            match f.kind {
                BoundaryFindingKind::UncontractedCallee if deny_unchecked_calls => {
                    scan.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        rule: "unchecked_call_boundary".to_owned(),
                        item_id: f.item_id,
                        file: f.file,
                        line: f.line,
                        message: f.message,
                        baseline_eligible: false,
                    });
                }
                BoundaryFindingKind::UnconstrainedInput
                | BoundaryFindingKind::UnconstrainedOutput
                    if warn_io_gaps =>
                {
                    scan.diagnostics.push(Diagnostic {
                        severity: Severity::Warning,
                        rule: f.kind.as_str().to_owned(),
                        item_id: f.item_id,
                        file: f.file,
                        line: f.line,
                        message: f.message,
                        baseline_eligible: false,
                    });
                }
                BoundaryFindingKind::OpaqueBoundaryEntry if warn_opaque_entries => {
                    scan.diagnostics.push(Diagnostic {
                        severity: Severity::Warning,
                        rule: "opaque_boundary_entry".to_owned(),
                        item_id: f.item_id,
                        file: f.file,
                        line: f.line,
                        message: f.message,
                        baseline_eligible: false,
                    });
                }
                _ => {}
            }
        }
    }

    if let Some(b_path) = baseline_path {
        let base = BaselineFile::load(b_path)?;
        let keys = base.key_set();
        for d in &mut scan.diagnostics {
            if d.baseline_eligible
                && d.severity == Severity::Error
                && keys.contains(&(d.item_id.clone(), d.file.clone(), d.rule.clone()))
            {
                d.severity = Severity::Warning;
                d.message.push_str(" (baselined)");
            }
        }
    } else {
        let candidate = if cfg.ratchet.baseline.is_absolute() {
            cfg.ratchet.baseline.clone()
        } else {
            root.join(&cfg.ratchet.baseline)
        };
        if candidate.is_file() {
            eprintln!(
                "note: baseline file exists at `{}`; pass `--baseline {}` to enable ratchet mode",
                candidate.display(),
                candidate.display()
            );
        }
    }

    if scan.manifest.summary.total_checked == 0 {
        let cargo_toml = root.join("Cargo.toml");
        if cargo_toml.is_file()
            && let Ok(raw) = read_to_string_bounded(&cargo_toml, MAX_SOURCE_BYTES)
            && raw.contains("[workspace]")
        {
            eprintln!(
                "note: 0 items checked in Cargo workspace root; consider setting `include = [\"crates/*/src/**/*.rs\"]` in `rattle.toml`"
            );
        }
    }

    if let Some(m_path) = manifest_out {
        write_manifest(&scan.manifest, m_path)?;
    }

    let rendered = render_diagnostics(&scan.diagnostics, &scan.manifest.summary, format)?;
    print!("{rendered}");

    let has_errors = scan
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error);
    if has_errors {
        Ok(ExitCode::from(1))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn cmd_baseline(
    root: &Path,
    config_path: Option<&Path>,
    strict: bool,
    output: Option<&Path>,
    update: bool,
    allow_growth: bool,
) -> Result<ExitCode, String> {
    let cfg = RattleConfig::load_or_default(root, config_path)?;
    let scope = if strict { Some(Scope::All) } else { None };
    let out_path = output
        .map(Path::to_path_buf)
        .unwrap_or_else(|| root.join(&cfg.ratchet.baseline));

    let scan = scan_workspace(root, &cfg, scope, None)?;
    let candidate = BaselineFile::from_diagnostics(&scan.diagnostics);

    if update && out_path.exists() {
        let existing = BaselineFile::load(&out_path)?;
        let added = existing.new_entries_in(&candidate);
        let resolved = existing.resolved_entries_in(&candidate);
        if !added.is_empty() && !allow_growth && !cfg.ratchet.allow_growth {
            for e in &added {
                eprintln!(
                    "baseline growth rejected: {} ({}:{}) [new]",
                    e.id, e.file, e.rule
                );
            }
            return Err(format!(
                "refusing to add {} new baseline entries without `--allow-growth`",
                added.len()
            ));
        }
        candidate.save(&out_path)?;
        println!(
            "updated baseline {}: resolved={} added={} remaining={}",
            out_path.display(),
            resolved.len(),
            added.len(),
            candidate.entries.len()
        );
    } else {
        candidate.save(&out_path)?;
        println!(
            "wrote baseline {} with {} entries",
            out_path.display(),
            candidate.entries.len()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_manifest(
    root: &Path,
    config_path: Option<&Path>,
    strict: bool,
    output: &Path,
) -> Result<ExitCode, String> {
    let cfg = RattleConfig::load_or_default(root, config_path)?;
    let scope = if strict { Some(Scope::All) } else { None };
    let scan = scan_workspace(root, &cfg, scope, None)?;
    write_manifest(&scan.manifest, output)?;
    println!("wrote manifest {}", output.display());
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn write_manifest(manifest: &ContractManifest, path: &Path) -> Result<(), String> {
    let json = manifest
        .to_json_pretty()
        .map_err(|e| format!("failed serializing manifest: {e}"))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
    }
    std::fs::write(path, format!("{json}\n"))
        .map_err(|e| format!("failed writing manifest {}: {e}", path.display()))
}

fn cmd_map(
    root: &Path,
    config_path: Option<&Path>,
    strict: bool,
    format: MapFormat,
    output: Option<&Path>,
) -> Result<ExitCode, String> {
    let cfg = RattleConfig::load_or_default(root, config_path)?;
    let scope = if strict { Some(Scope::All) } else { None };
    let scan = scan_workspace(root, &cfg, scope, None)?;
    let map = build_boundary_map(&scan.manifest);
    let rendered = match format {
        MapFormat::Text => map.to_text(),
        MapFormat::Mermaid => map.to_mermaid(),
        MapFormat::Dot => map.to_dot(),
        MapFormat::Json => format!(
            "{}\n",
            map.to_json_pretty()
                .map_err(|e| format!("failed serializing boundary map: {e}"))?
        ),
    };
    if let Some(path) = output {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
        std::fs::write(path, &rendered)
            .map_err(|e| format!("failed writing {}: {e}", path.display()))?;
        println!("wrote boundary map {}", path.display());
    } else {
        print!("{rendered}");
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(Clone, Copy)]
enum CodegenTarget {
    Proptest,
    Kani,
    Verus,
}

#[allow(clippy::too_many_arguments)]
fn cmd_codegen(
    target: CodegenTarget,
    root: &Path,
    config_path: Option<&Path>,
    manifest_path: Option<&Path>,
    crate_name: Option<&str>,
    include_private: bool,
    arbitrary: bool,
    type_binding: &[String],
    output: Option<&Path>,
) -> Result<ExitCode, String> {
    let opts = codegen::CodegenOptions {
        arbitrary,
        type_bindings: parse_type_bindings(type_binding)?,
        unwind: None,
    };
    let mut manifest = match manifest_path {
        Some(mp) => {
            let raw = read_to_string_bounded(mp, MAX_JSON_BYTES)?;
            ContractManifest::from_json(&raw)
                .map_err(|e| format!("invalid manifest JSON {}: {e}", mp.display()))?
        }
        None => {
            let cfg = RattleConfig::load_or_default(root, config_path)?;
            let scope = if include_private {
                Some(Scope::All)
            } else {
                None
            };
            scan_workspace(root, &cfg, scope, None)?.manifest
        }
    };
    if manifest.workspace_root == "." {
        manifest.workspace_root = root.to_string_lossy().into_owned();
    }

    let resolved_crate = crate_name
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| codegen::detect_crate_name(root));

    let suite = match target {
        CodegenTarget::Proptest => codegen::generate_proptest_suite_with_options(
            &manifest,
            &resolved_crate,
            include_private,
            &opts,
        )?,
        CodegenTarget::Kani => codegen::generate_kani_harnesses_with_options(
            &manifest,
            &resolved_crate,
            include_private,
            &opts,
        )?,
        CodegenTarget::Verus => codegen::generate_verus_module_with_options(
            &manifest,
            &resolved_crate,
            include_private,
            &opts,
        )?,
    };

    if let Some(path) = output {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
        std::fs::write(path, &suite.code)
            .map_err(|e| format!("failed writing {}: {e}", path.display()))?;
        println!(
            "wrote {} (generated={}, skipped={})",
            path.display(),
            suite.generated,
            suite.skipped
        );
    } else {
        print!("{}", suite.code);
    }
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn cmd_verify(
    root: &Path,
    config_path: Option<&Path>,
    backend: Option<&str>,
    manifest_out: Option<&Path>,
    unwind: Option<u32>,
    timeout_secs: Option<u64>,
    no_cache: bool,
    require_proved: bool,
    allow_bounded: bool,
    include_private: bool,
    arbitrary: bool,
    type_binding: &[String],
    format: OutputFormat,
    output: Option<&Path>,
    kani_bin: Option<&Path>,
    verifier_bin: Option<&Path>,
    trust_config_bins: bool,
    jobs: Option<usize>,
) -> Result<ExitCode, String> {
    let cfg = RattleConfig::load_or_default(root, config_path)?;
    if verifier_bin.is_none()
        && kani_bin.is_none()
        && cfg.verify.resolved_verifier_bin().is_some()
        && !trust_config_bins
        && std::env::var("RATTLE_TRUST_CONFIG_BINS").ok().as_deref() != Some("1")
    {
        return Err(
            "refusing to execute verifier_bin/kani_bin from untrusted rattle.toml; pass --trust-config-bins or --verifier-bin/--kani-bin".to_owned(),
        );
    }
    let mut merged_bindings = cfg.verify.type_bindings.clone();
    merged_bindings.extend(parse_type_bindings(type_binding)?);

    let resolved_backend = backend
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| cfg.verify.backend.clone());
    let harness_path = output.map(Path::to_path_buf).unwrap_or_else(|| {
        if resolved_backend == "verus"
            && cfg.verify.harness_path == Path::new("tests/rattle_kani.rs")
        {
            resolve_under_root(root, Path::new("tests/rattle_verus.rs"))
        } else {
            resolve_under_root(root, &cfg.verify.harness_path)
        }
    });
    let cache_path = resolve_under_root(root, &cfg.verify.cache_path);
    let opts = verify::VerifyOptions {
        backend: resolved_backend,
        harness_path,
        cache_path,
        manifest_out: manifest_out.map(Path::to_path_buf),
        unwind: unwind.or(cfg.verify.unwind),
        timeout_secs: timeout_secs.unwrap_or(cfg.verify.timeout_secs),
        jobs: jobs.unwrap_or(cfg.verify.jobs).max(1),
        no_cache,
        require_proved: require_proved || cfg.verify.require_proved,
        allow_bounded,
        include_private,
        arbitrary: arbitrary || cfg.verify.arbitrary,
        type_bindings: merged_bindings,
        kani_bin: kani_bin.map(Path::to_path_buf),
        verifier_bin: verifier_bin
            .or(kani_bin)
            .map(Path::to_path_buf)
            .or_else(|| cfg.verify.resolved_verifier_bin().map(Path::to_path_buf)),
    };

    let result = verify::run_verify(root, &cfg, &opts)?;
    let rendered = render_diagnostics(&result.diagnostics, &result.manifest.summary, format)?;
    print!("{rendered}");

    let has_errors = result
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error);
    if has_errors {
        Ok(ExitCode::from(1))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn cmd_doctor(root: &Path) -> Result<ExitCode, String> {
    println!(
        "rattle-contracts doctor (v{}) — {}",
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_REPOSITORY")
    );
    let probe = |cmd: &str, args: &[&str]| -> Option<String> {
        let out = Command::new(cmd).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };

    match probe("rustc", &["--version"]) {
        Some(v) => println!("[ok] rustc: {v}"),
        None => println!("[missing] rustc not found in PATH"),
    }
    match probe("rustup", &["toolchain", "list"]) {
        Some(list) => {
            let has_nightly = list.lines().any(|l| l.contains("nightly"));
            println!(
                "[{}] nightly toolchain (rattle-lint / core-contracts): {}",
                if has_nightly { "ok" } else { "optional" },
                if has_nightly {
                    "installed"
                } else {
                    "not installed (run `rustup toolchain install nightly --component rustc-dev` for Phase 3 nightly features)"
                }
            );
        }
        None => println!("[optional] rustup not found"),
    }
    match probe("cargo-kani", &["--version"]) {
        Some(v) => println!("[ok] cargo-kani: {v}"),
        None => println!(
            "[optional] cargo-kani: not installed (optional for `cargo rattle-contracts kani`)"
        ),
    }
    match probe("cargo-creusot", &["--version"]) {
        Some(v) => println!("[ok] cargo-creusot: {v}"),
        None => println!(
            "[optional] cargo-creusot: not installed (optional for `cargo rattle-contracts verify --backend creusot`)"
        ),
    }
    match probe("cargo-flux", &["--version"]) {
        Some(v) => println!("[ok] cargo-flux: {v}"),
        None => println!(
            "[optional] cargo-flux: not installed (optional for `cargo rattle-contracts verify --backend flux`)"
        ),
    }
    match probe("rustc-flux", &["--version"]) {
        Some(v) => println!("[ok] rustc-flux: {v}"),
        None => println!(
            "[optional] rustc-flux: not installed (optional for `cargo rattle-contracts verify --backend flux`)"
        ),
    }
    match probe("verus", &["--version"]) {
        Some(v) => println!("[ok] verus: {v}"),
        None => println!(
            "[optional] verus: not installed (optional for `cargo rattle-contracts verify --backend verus` and `verus`)"
        ),
    }
    let cfg_exists = root.join("rattle.toml").exists();
    println!(
        "[{}] rattle.toml: {}",
        if cfg_exists { "ok" } else { "info" },
        if cfg_exists {
            "present"
        } else {
            "not found (defaults active; run `cargo rattle-contracts init`)"
        }
    );
    match RattleConfig::load_or_default(root, None) {
        Ok(cfg) => println!(
            "[info] [verify]: backend={} harness_path={} cache_path={} timeout_secs={} require_proved={}",
            cfg.verify.backend,
            cfg.verify.harness_path.display(),
            cfg.verify.cache_path.display(),
            cfg.verify.timeout_secs,
            cfg.verify.require_proved,
        ),
        Err(e) => println!("[warn] [verify]: config error ({e})"),
    }
    let baseline_exists = root.join("rattle-baseline.json").exists();
    println!(
        "[info] rattle-baseline.json: {}",
        if baseline_exists { "present" } else { "none" }
    );
    let has_proptest = root
        .join("Cargo.toml")
        .exists()
        .then(|| read_to_string_bounded(&root.join("Cargo.toml"), MAX_SOURCE_BYTES).ok())
        .flatten()
        .is_some_and(|raw| raw.contains("proptest"));
    println!(
        "[{}] proptest dev-dependency: {}",
        if has_proptest { "ok" } else { "optional" },
        if has_proptest {
            "detected in Cargo.toml"
        } else {
            "not detected (run `cargo add --dev proptest` to execute generated suites)"
        }
    );
    Ok(ExitCode::SUCCESS)
}

fn cmd_diff(
    old_path: &Path,
    new_path: &Path,
    format: DiffFormat,
    fail_on_removed: bool,
) -> Result<ExitCode, String> {
    let old_raw = read_to_string_bounded(old_path, MAX_JSON_BYTES)?;
    let new_raw = read_to_string_bounded(new_path, MAX_JSON_BYTES)?;
    let old = ContractManifest::from_json(&old_raw)
        .map_err(|e| format!("invalid manifest JSON {}: {e}", old_path.display()))?;
    let new = ContractManifest::from_json(&new_raw)
        .map_err(|e| format!("invalid manifest JSON {}: {e}", new_path.display()))?;
    let diff = diff_manifests(&old, &new);
    match format {
        DiffFormat::Md => print!("{}", diff.to_markdown()),
        DiffFormat::Json => {
            let s = diff
                .to_json_pretty()
                .map_err(|e| format!("failed serializing diff: {e}"))?;
            println!("{s}");
        }
    }
    if fail_on_removed && diff.has_removed_contracts {
        Ok(ExitCode::from(1))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn validate_git_ref(git_ref: &str) -> Result<(), String> {
    if git_ref.is_empty() || git_ref.starts_with('-') {
        return Err(format!(
            "invalid git ref `{git_ref}`: must be non-empty and must not start with `-`"
        ));
    }
    if git_ref.contains("..") && !git_ref.contains("...") {
        return Err(format!(
            "invalid git ref `{git_ref}`: range operator `..` is not allowed"
        ));
    }
    if !git_ref.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '~' | '^' | '@' | '+' | '-')
    }) {
        return Err(format!(
            "invalid git ref `{git_ref}`: contains disallowed characters"
        ));
    }
    Ok(())
}

fn git_changed_rs_files(root: &Path, git_ref: &str) -> Result<BTreeSet<String>, String> {
    validate_git_ref(git_ref)?;
    let mut files = BTreeSet::new();
    let diff_out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--name-only",
            "--relative",
            "--end-of-options",
            &format!("{git_ref}...HEAD"),
            "--",
        ])
        .output()
        .map_err(|e| format!("failed running git diff: {e}"))?;
    if !diff_out.status.success() {
        return Err(format!(
            "git diff against `{git_ref}` failed: {}",
            String::from_utf8_lossy(&diff_out.stderr).trim()
        ));
    }
    for line in String::from_utf8_lossy(&diff_out.stdout).lines() {
        let p = line.trim().replace('\\', "/");
        if p.ends_with(".rs") {
            files.insert(p);
        }
    }

    let prefix_out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=false", "rev-parse", "--show-prefix"])
        .output()
        .map_err(|e| format!("failed running git rev-parse: {e}"))?;
    let show_prefix = if prefix_out.status.success() {
        String::from_utf8_lossy(&prefix_out.stdout)
            .trim_end_matches(['\r', '\n'])
            .replace('\\', "/")
    } else {
        String::new()
    };

    let status_out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain",
            "--untracked-files=all",
        ])
        .output()
        .map_err(|e| format!("failed running git status: {e}"))?;
    if status_out.status.success() {
        for line in String::from_utf8_lossy(&status_out.stdout).lines() {
            if line.len() > 3 {
                let raw_path = line[3..].trim();
                let dest = raw_path
                    .rsplit_once(" -> ")
                    .map_or(raw_path, |(_, dst)| dst)
                    .trim_matches('"')
                    .replace('\\', "/");
                let rel = if show_prefix.is_empty() {
                    dest
                } else if let Some(stripped) = dest.strip_prefix(&show_prefix) {
                    stripped.to_owned()
                } else {
                    continue;
                };
                if rel.ends_with(".rs") {
                    files.insert(rel);
                }
            }
        }
    }
    Ok(files)
}

fn parse_type_bindings(raw: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for entry in raw {
        let (param, concrete) = entry.split_once('=').ok_or_else(|| {
            format!("invalid --type-binding `{entry}`: expected `PARAM=TYPE` (e.g. `T=u32`)")
        })?;
        let param = param.trim();
        let concrete = concrete.trim();
        if param.is_empty() || concrete.is_empty() {
            return Err(format!(
                "invalid --type-binding `{entry}`: both parameter and concrete type must be non-empty"
            ));
        }
        if !param.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!(
                "invalid --type-binding `{entry}`: parameter name `{param}` must be an identifier"
            ));
        }
        map.insert(param.to_owned(), concrete.to_owned());
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_binding_parser_validates_syntax() {
        let parsed =
            parse_type_bindings(&["T=u32".to_owned(), " K = String ".to_owned()]).expect("valid");
        assert_eq!(parsed.get("T").map(String::as_str), Some("u32"));
        assert_eq!(parsed.get("K").map(String::as_str), Some("String"));

        assert!(parse_type_bindings(&["missing_eq".to_owned()]).is_err());
        assert!(parse_type_bindings(&["=u32".to_owned()]).is_err());
        assert!(parse_type_bindings(&["T=".to_owned()]).is_err());
        assert!(parse_type_bindings(&["bad-name=u32".to_owned()]).is_err());
    }
}
