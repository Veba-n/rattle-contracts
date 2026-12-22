use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use rattle_ir::{ContractManifest, ProofStatus};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_cargo-rattle-contracts")
}

struct MockKani {
    _dir: tempfile::TempDir,
    bin_path: PathBuf,
}

fn mock_kani_bin() -> &'static Path {
    static MOCK: OnceLock<MockKani> = OnceLock::new();
    MOCK.get_or_init(|| {
        let dir = tempfile::tempdir().expect("tempdir for mock kani");
        let src_path = dir.path().join("mock_kani.rs");
        let bin_path = dir.path().join(if cfg!(windows) {
            "mock-kani.exe"
        } else {
            "mock-kani"
        });

        fs::write(
            &src_path,
            r#"
use std::env;
use std::fs::OpenOptions;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("cargo-kani 0.58.0-mock");
        return ExitCode::SUCCESS;
    }

    let mut harness = String::new();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--harness" && i + 1 < args.len() {
            harness = args[i + 1].clone();
            i += 2;
            continue;
        }
        i += 1;
    }

    if let Ok(log_path) = env::var("MOCK_KANI_LOG") {
        if !log_path.is_empty() {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
                let _ = writeln!(f, "{harness}");
            }
        }
    }

    let mode = env::var("MOCK_KANI_MODE").unwrap_or_else(|_| "proved".to_owned());
    match mode.as_str() {
        "proved" => {
            println!("Check 1: {harness}.assertion.1 - rattle ensures failed");
            println!("\t - Status: SUCCESS");
            println!("Check 2: {harness}.cover.1 - rattle_post_reachable");
            println!("\t - Status: SATISFIED");
            println!("VERIFICATION:- SUCCESSFUL");
            ExitCode::SUCCESS
        }
        "vacuous_unreachable" => {
            println!("Check 1: {harness}.assertion.1 - rattle ensures failed");
            println!("\t - Status: UNREACHABLE");
            println!("Check 2: {harness}.cover.1 - rattle_post_reachable");
            println!("\t - Status: UNSATISFIABLE");
            println!("VERIFICATION:- SUCCESSFUL");
            ExitCode::SUCCESS
        }
        "vacuous_unsatisfiable" => {
            println!("Check 1: {harness}.assertion.1 - rattle ensures failed");
            println!("\t - Status: SUCCESS");
            println!("Check 2: {harness}.cover.1 - rattle_post_reachable");
            println!("\t - Status: UNSATISFIABLE");
            println!("VERIFICATION:- SUCCESSFUL");
            ExitCode::SUCCESS
        }
        "counterexample" => {
            println!("Check 1: {harness}.assertion.1 - rattle ensures failed");
            println!("\t - Status: FAILURE");
            println!("VERIFICATION:- FAILED");
            ExitCode::from(1)
        }
        "inconclusive" => {
            println!("Check 1: {harness}.unwind.1 - loop");
            println!("\t - Status: UNDETERMINED");
            println!("VERIFICATION:- INCONCLUSIVE");
            ExitCode::from(1)
        }
        "malformed" => {
            println!("VERIFICATION:- SUCCESSFUL");
            ExitCode::SUCCESS
        }
        "sleep" => {
            std::thread::sleep(std::time::Duration::from_secs(5));
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown MOCK_KANI_MODE: {other}");
            ExitCode::from(2)
        }
    }
}
"#,
        )
        .expect("write mock_kani.rs");

        let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let out = Command::new(rustc)
            .arg("--edition=2021")
            .arg(&src_path)
            .arg("-o")
            .arg(&bin_path)
            .output()
            .expect("compile mock_kani.rs");
        assert!(
            out.status.success(),
            "failed compiling mock_kani.rs: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        MockKani {
            _dir: dir,
            bin_path,
        }
    })
    .bin_path
    .as_path()
}

fn setup_crate(root: &Path, lib_rs: &str) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"verify-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");
    fs::write(root.join("src/lib.rs"), lib_rs).expect("write lib.rs");
}

fn run_verify(root: &Path, mode: &str, log_path: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "verify",
        "--root",
        root.to_str().unwrap(),
        "--kani-bin",
        mock_kani_bin().to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    Command::new(bin())
        .args(&args)
        .env("MOCK_KANI_MODE", mode)
        .env("MOCK_KANI_LOG", log_path)
        .output()
        .expect("run verify")
}

#[test]
fn verify_proved_and_bounded_proved_emit_cover_and_manifest_proof_info() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x.saturating_add(1)
}
"#,
    );
    let log = root.join("invocations.log");
    let manifest_out = root.join("manifest.json");
    let harness_out = root.join("tests/rattle_kani.rs");

    let out = run_verify(
        root,
        "proved",
        &log,
        &[
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--output",
            harness_out.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("proved=1"), "{stdout}");

    let harness_code = fs::read_to_string(&harness_out).expect("read harness");
    assert!(
        harness_code.contains("kani::cover!(true, \"rattle_post_reachable\");"),
        "{harness_code}"
    );

    let manifest =
        ContractManifest::from_json(&fs::read_to_string(&manifest_out).expect("read manifest"))
            .expect("parse manifest");
    assert_eq!(manifest.summary.proved, 1);
    assert_eq!(manifest.items[0].proof.status, ProofStatus::Proved);
    assert_eq!(manifest.items[0].proof.backend.as_deref(), Some("kani"));

    // Now verify with --unwind 4 -> BoundedProved + #[kani::unwind(4)]
    let out_bounded = run_verify(
        root,
        "proved",
        &log,
        &[
            "--unwind",
            "4",
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--output",
            harness_out.to_str().unwrap(),
        ],
    );
    assert!(out_bounded.status.success());
    let bounded_stdout = String::from_utf8_lossy(&out_bounded.stdout);
    assert!(bounded_stdout.contains("bounded=1"), "{bounded_stdout}");

    let harness_bounded = fs::read_to_string(&harness_out).expect("read harness");
    assert!(
        harness_bounded.contains("#[kani::unwind(4)]"),
        "{harness_bounded}"
    );

    let manifest_bounded =
        ContractManifest::from_json(&fs::read_to_string(&manifest_out).expect("read manifest"))
            .expect("parse bounded manifest");
    assert_eq!(manifest_bounded.summary.bounded_proved, 1);
    assert_eq!(
        manifest_bounded.items[0].proof.status,
        ProofStatus::BoundedProved
    );
    assert_eq!(manifest_bounded.items[0].proof.unwind, Some(4));
}

#[test]
fn verify_detects_vacuous_counterexample_and_inconclusive_with_exit_1() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x > 0), ensures(ret > 0))]
pub fn check_me(x: u32) -> u32 {
    x
}
"#,
    );
    let log = root.join("invocations.log");
    let manifest_out = root.join("manifest.json");

    // 1) Vacuous via UNREACHABLE + UNSATISFIABLE cover even with VERIFICATION:- SUCCESSFUL
    for mode in ["vacuous_unreachable", "vacuous_unsatisfiable"] {
        let out = run_verify(
            root,
            mode,
            &log,
            &["--no-cache", "--manifest", manifest_out.to_str().unwrap()],
        );
        assert_eq!(out.status.code(), Some(1), "mode={mode}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("proof_vacuous"), "{stdout}");
        assert!(stdout.contains("vacuous=1"), "{stdout}");
        let manifest =
            ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
        assert_eq!(manifest.items[0].proof.status, ProofStatus::Vacuous);
    }

    // 2) Counterexample via FAILURE
    let cex = run_verify(
        root,
        "counterexample",
        &log,
        &["--no-cache", "--manifest", manifest_out.to_str().unwrap()],
    );
    assert_eq!(cex.status.code(), Some(1));
    let cex_out = String::from_utf8_lossy(&cex.stdout);
    assert!(cex_out.contains("proof_counterexample"), "{cex_out}");
    assert!(cex_out.contains("counterexamples=1"), "{cex_out}");

    // 3) Inconclusive via UNDETERMINED and via malformed output missing cover SATISFIED
    for mode in ["inconclusive", "malformed"] {
        let inc = run_verify(
            root,
            mode,
            &log,
            &["--no-cache", "--manifest", manifest_out.to_str().unwrap()],
        );
        assert_eq!(inc.status.code(), Some(1), "mode={mode}");
        let inc_out = String::from_utf8_lossy(&inc.stdout);
        assert!(
            inc_out.contains("proof_inconclusive"),
            "mode={mode}: {inc_out}"
        );
        let manifest =
            ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
        assert_eq!(manifest.items[0].proof.status, ProofStatus::Inconclusive);
    }
}

#[test]
fn verify_cache_hits_on_unchanged_repo_and_invalidates_on_transitive_callee_edit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x < 100), ensures(ret > x))]
pub fn caller(x: u32) -> u32 {
    helper(x)
}

#[contract(requires(v < 100), ensures(ret > v))]
pub fn helper(v: u32) -> u32 {
    v + 1
}
"#,
    );

    let log1 = root.join("run1.log");
    let m1 = root.join("m1.json");
    let out1 = run_verify(root, "proved", &log1, &["--manifest", m1.to_str().unwrap()]);
    assert!(out1.status.success());
    let calls1: Vec<String> = fs::read_to_string(&log1)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        calls1.len(),
        2,
        "initial run must invoke kani twice: {calls1:?}"
    );

    // Second run with no changes -> 0 invocations!
    let log2 = root.join("run2.log");
    let out2 = run_verify(root, "proved", &log2, &[]);
    assert!(out2.status.success());
    let calls2 = fs::read_to_string(&log2).unwrap_or_default();
    assert!(
        calls2.trim().is_empty(),
        "unchanged repo must hit cache with 0 invocations, got: {calls2}"
    );

    // Edit ONLY helper's body -> both helper AND caller must invalidate and re-run!
    setup_crate(
        root,
        r#"
#[contract(requires(x < 100), ensures(ret > x))]
pub fn caller(x: u32) -> u32 {
    helper(x)
}

#[contract(requires(v < 100), ensures(ret > v))]
pub fn helper(v: u32) -> u32 {
    v + 2
}
"#,
    );
    let log3 = root.join("run3.log");
    let m3 = root.join("m3.json");
    let out3 = run_verify(root, "proved", &log3, &["--manifest", m3.to_str().unwrap()]);
    assert!(out3.status.success());
    let calls3: Vec<String> = fs::read_to_string(&log3)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        calls3.len(),
        2,
        "editing callee helper must invalidate caller cache too: {calls3:?}"
    );

    let man1 = ContractManifest::from_json(&fs::read_to_string(&m1).unwrap()).unwrap();
    let man3 = ContractManifest::from_json(&fs::read_to_string(&m3).unwrap()).unwrap();
    let caller_k1 = man1
        .items
        .iter()
        .find(|i| i.id.ends_with("::caller"))
        .unwrap()
        .proof
        .cache_key
        .clone();
    let caller_k3 = man3
        .items
        .iter()
        .find(|i| i.id.ends_with("::caller"))
        .unwrap()
        .proof
        .cache_key
        .clone();
    assert_ne!(caller_k1, caller_k3, "caller cache_key must change");

    // Corrupt cache fails closed and forces re-run.
    fs::write(root.join("target/rattle-proof-cache.json"), "{broken").unwrap();
    let log4 = root.join("run4.log");
    let out4 = run_verify(root, "proved", &log4, &[]);
    assert!(out4.status.success());
    let calls4: Vec<String> = fs::read_to_string(&log4)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(calls4.len(), 2, "corrupt cache must fail closed");
}

#[test]
fn verify_missing_kani_exits_2_with_install_hint_and_sarif_is_valid() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x > 0), ensures(ret > 0))]
pub fn f(x: u32) -> u32 { x }
"#,
    );

    let missing = Command::new(bin())
        .args([
            "verify",
            "--root",
            root.to_str().unwrap(),
            "--kani-bin",
            "/nonexistent/kani-binary-does-not-exist",
        ])
        .output()
        .expect("run verify missing kani");
    assert_eq!(missing.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("kani-verifier"), "{stderr}");

    let log = root.join("sarif.log");
    let sarif_out = run_verify(root, "counterexample", &log, &["--format", "sarif"]);
    assert_eq!(sarif_out.status.code(), Some(1));
    let sarif_val: serde_json::Value =
        serde_json::from_slice(&sarif_out.stdout).expect("valid sarif json");
    assert_eq!(sarif_val["version"], "2.1.0");
    let loc =
        &sarif_val["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"];
    assert_eq!(loc["uriBaseId"], "%SRCROOT%");
    assert_eq!(loc["uri"], "src/lib.rs");
}

#[test]
fn check_require_proved_with_manifest_in_and_baseline_non_suppressible() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x > 0), ensures(ret > 0))]
pub fn f(x: u32) -> u32 { x }
"#,
    );

    // Without --manifest-in, items are NotChecked -> check --require-proved exits 1.
    let unproved = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--require-proved",
            "--format",
            "json",
        ])
        .output()
        .expect("check unproved");
    assert_eq!(unproved.status.code(), Some(1));
    let unproved_s = String::from_utf8_lossy(&unproved.stdout);
    assert!(unproved_s.contains("proof_required"), "{unproved_s}");

    // Even if someone crafts a baseline entry for `proof_required`, `--baseline` CANNOT suppress it!
    let baseline_path = root.join("rattle-baseline.json");
    let manifest_scan = root.join("scan-manifest.json");
    assert!(
        Command::new(bin())
            .args([
                "manifest",
                "--root",
                root.to_str().unwrap(),
                "-o",
                manifest_scan.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success()
    );
    let scan_m = ContractManifest::from_json(&fs::read_to_string(&manifest_scan).unwrap()).unwrap();
    let item_id = &scan_m.items[0].id;
    fs::write(
        &baseline_path,
        serde_json::json!({
            "schema_version": 1,
            "entries": [{
                "id": item_id,
                "file": "src/lib.rs",
                "rule": "proof_required"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let baselined = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--require-proved",
            "--baseline",
            baseline_path.to_str().unwrap(),
        ])
        .output()
        .expect("check baselined proof_required");
    assert_eq!(
        baselined.status.code(),
        Some(1),
        "baseline must NOT suppress proof_required"
    );

    // Run `verify` to produce a proved manifest, then `check --require-proved --manifest-in` passes!
    let log = root.join("verify.log");
    let proved_manifest = root.join("proved-manifest.json");
    let ver = run_verify(
        root,
        "proved",
        &log,
        &["--manifest", proved_manifest.to_str().unwrap()],
    );
    assert!(ver.status.success());

    let ok_check = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--require-proved",
            "--manifest-in",
            proved_manifest.to_str().unwrap(),
        ])
        .output()
        .expect("check proved");
    assert!(
        ok_check.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&ok_check.stdout),
        String::from_utf8_lossy(&ok_check.stderr)
    );
    let ok_stdout = String::from_utf8_lossy(&ok_check.stdout);
    assert!(ok_stdout.contains("proved=1"), "{ok_stdout}");

    // BoundedProved fails `--require-proved` unless `--allow-bounded` is passed.
    let bounded_manifest = root.join("bounded-manifest.json");
    let ver_b = run_verify(
        root,
        "proved",
        &log,
        &[
            "--unwind",
            "4",
            "--manifest",
            bounded_manifest.to_str().unwrap(),
        ],
    );
    assert!(ver_b.status.success());

    let deny_bounded = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--require-proved",
            "--manifest-in",
            bounded_manifest.to_str().unwrap(),
        ])
        .output()
        .expect("check bounded without allow-bounded");
    assert_eq!(deny_bounded.status.code(), Some(1));

    let allow_bounded = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--require-proved",
            "--allow-bounded",
            "--manifest-in",
            bounded_manifest.to_str().unwrap(),
        ])
        .output()
        .expect("check bounded with allow-bounded");
    assert!(allow_bounded.status.success());
}

#[test]
fn verify_timeout_kills_process_and_reports_inconclusive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x > 0), ensures(ret > 0))]
pub fn slow(x: u32) -> u32 { x }
"#,
    );
    let log = root.join("timeout.log");
    let out = run_verify(root, "sleep", &log, &["--timeout-secs", "1"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("proof_inconclusive"), "{stdout}");
    assert!(stdout.contains("timed out"), "{stdout}");
}

#[test]
fn verify_kani_jobs_flag_succeeds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x.saturating_add(1)
}
"#,
    );
    let log = root.join("jobs.log");
    let out = run_verify(root, "proved", &log, &["--backend", "kani", "--jobs", "2"]);
    assert!(
        out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
