use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use rattle_ir::{ContractManifest, ProofStatus};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_cargo-rattle-contracts")
}

struct MockVerifier {
    _dir: tempfile::TempDir,
    bin_path: PathBuf,
}

fn mock_verifier_bin() -> &'static Path {
    static MOCK: OnceLock<MockVerifier> = OnceLock::new();
    MOCK.get_or_init(|| {
        let dir = tempfile::tempdir().expect("tempdir for mock verifier");
        let src_path = dir.path().join("mock_verifier.rs");
        let bin_path = dir.path().join(if cfg!(windows) {
            "mock-verifier.exe"
        } else {
            "mock-verifier"
        });

        fs::write(
            &src_path,
            r#"
use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let backend = env::var("MOCK_BACKEND").unwrap_or_else(|_| "verus".to_owned());
    let mode = env::var("MOCK_MODE").unwrap_or_else(|_| "proved".to_owned());

    if args.iter().any(|a| a == "--version") {
        match backend.as_str() {
            "creusot" => println!("cargo-creusot 0.4.0-mock"),
            "flux" => println!("cargo-flux 0.1.0-mock"),
            _ => println!("Verus 0.2025.0-mock"),
        }
        return ExitCode::SUCCESS;
    }

    match (backend.as_str(), mode.as_str()) {
        ("creusot", "proved") => {
            println!("why3find: goal inc: valid");
            ExitCode::SUCCESS
        }
        ("creusot", "unknown") => {
            println!("why3find: goal inc: unknown (timeout)");
            ExitCode::from(1)
        }
        ("creusot", "counterexample") => {
            println!("why3find: goal inc: counterexample x = 0");
            ExitCode::from(1)
        }
        ("creusot", "unparseable") => {
            println!("creusot completed with opaque summary");
            ExitCode::SUCCESS
        }
        ("flux", "proved") => {
            println!("flux: 0 refinement errors");
            ExitCode::SUCCESS
        }
        ("flux", "empty") => ExitCode::SUCCESS,
        ("flux", "counterexample") => {
            eprintln!("error[E0999]: refinement type error");
            ExitCode::from(1)
        }
        ("verus", "proved") => {
            println!("verification results:: 1 verified, 0 errors");
            ExitCode::SUCCESS
        }
        ("verus", "counterexample") => {
            eprintln!("error: postcondition not satisfied");
            println!("verification results:: 0 verified, 1 errors");
            ExitCode::from(1)
        }
        ("verus", "unparseable") => {
            println!("verus finished with unrecognized output");
            ExitCode::SUCCESS
        }
        (b, m) => {
            eprintln!("unknown mock combination: backend={b} mode={m}");
            ExitCode::from(2)
        }
    }
}
"#,
        )
        .expect("write mock_verifier.rs");

        let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let out = Command::new(rustc)
            .arg("--edition=2021")
            .arg(&src_path)
            .arg("-o")
            .arg(&bin_path)
            .output()
            .expect("compile mock_verifier.rs");
        assert!(
            out.status.success(),
            "failed compiling mock_verifier.rs: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        MockVerifier {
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
        "[package]\nname = \"verify-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[package.metadata.flux]\nenabled = true\n",
    )
    .expect("write Cargo.toml");
    fs::write(root.join("src/lib.rs"), lib_rs).expect("write lib.rs");
}

fn run_backend_verify(root: &Path, backend: &str, mode: &str, extra: &[&str]) -> Output {
    let mut args = vec![
        "verify",
        "--root",
        root.to_str().unwrap(),
        "--backend",
        backend,
        "--verifier-bin",
        mock_verifier_bin().to_str().unwrap(),
        "--no-cache",
    ];
    args.extend_from_slice(extra);
    Command::new(bin())
        .args(&args)
        .env("MOCK_BACKEND", backend)
        .env("MOCK_MODE", mode)
        .output()
        .expect("run verify")
}

#[test]
fn creusot_backend_statuses_and_trusted_rejection() {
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
    let manifest_out = root.join("manifest.json");

    // valid -> Proved
    let out = run_backend_verify(
        root,
        "creusot",
        "proved",
        &["--manifest", manifest_out.to_str().unwrap()],
    );
    assert!(
        out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Proved);

    // unknown/timeout -> Inconclusive
    let _out_unk = run_backend_verify(
        root,
        "creusot",
        "unknown",
        &["--manifest", manifest_out.to_str().unwrap()],
    );
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Inconclusive);

    // counterexample -> Counterexample
    let out_ce = run_backend_verify(
        root,
        "creusot",
        "counterexample",
        &["--manifest", manifest_out.to_str().unwrap()],
    );
    assert!(!out_ce.status.success());
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Counterexample);

    // exit 0 unparseable -> Inconclusive
    let _out_unp = run_backend_verify(
        root,
        "creusot",
        "unparseable",
        &["--manifest", manifest_out.to_str().unwrap()],
    );
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Inconclusive);

    // #[trusted] -> rejected (not Proved)
    let dir_trusted = tempfile::tempdir().expect("tempdir");
    setup_crate(
        dir_trusted.path(),
        r#"
#[trusted]
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x.saturating_add(1)
}
"#,
    );
    let m_trusted = dir_trusted.path().join("manifest.json");
    let out_trusted = run_backend_verify(
        dir_trusted.path(),
        "creusot",
        "proved",
        &["--manifest", m_trusted.to_str().unwrap()],
    );
    assert!(!out_trusted.status.success(), "#[trusted] must be rejected");
    if m_trusted.exists() {
        let m = ContractManifest::from_json(&fs::read_to_string(&m_trusted).unwrap()).unwrap();
        assert_ne!(m.items[0].proof.status, ProofStatus::Proved);
    }
}

#[test]
fn flux_backend_statuses_old_skip_and_trusted_rejection() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x.saturating_add(1)
}

#[contract(requires(x > 0), ensures(ret >= old(x)))]
pub fn with_old(x: u32) -> u32 {
    x
}
"#,
    );
    let manifest_out = root.join("manifest.json");

    // clean refinement check -> Proved for scalar fn, Skipped for old(...) fn
    let out = run_backend_verify(
        root,
        "flux",
        "proved",
        &["--manifest", manifest_out.to_str().unwrap()],
    );
    assert!(
        out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    let inc = m.items.iter().find(|i| i.id.ends_with("::inc")).unwrap();
    let with_old = m
        .items
        .iter()
        .find(|i| i.id.ends_with("::with_old"))
        .unwrap();
    assert_eq!(inc.proof.status, ProofStatus::Proved);
    assert_eq!(with_old.proof.status, ProofStatus::Skipped);

    // error[E0999] -> Counterexample
    let out_ce = run_backend_verify(
        root,
        "flux",
        "counterexample",
        &["--manifest", manifest_out.to_str().unwrap()],
    );
    assert!(!out_ce.status.success());
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    let inc = m.items.iter().find(|i| i.id.ends_with("::inc")).unwrap();
    assert_eq!(inc.proof.status, ProofStatus::Counterexample);

    // #[flux_rs::trusted] -> rejected
    let dir_trusted = tempfile::tempdir().expect("tempdir");
    setup_crate(
        dir_trusted.path(),
        r#"
#[flux_rs::trusted]
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x.saturating_add(1)
}
"#,
    );
    let m_trusted = dir_trusted.path().join("manifest.json");
    let out_trusted = run_backend_verify(
        dir_trusted.path(),
        "flux",
        "proved",
        &["--manifest", m_trusted.to_str().unwrap()],
    );
    assert!(
        !out_trusted.status.success(),
        "#[flux_rs::trusted] must be rejected"
    );
    if m_trusted.exists() {
        let m = ContractManifest::from_json(&fs::read_to_string(&m_trusted).unwrap()).unwrap();
        assert_ne!(m.items[0].proof.status, ProofStatus::Proved);
    }
}

#[test]
fn verus_backend_statuses_and_escape_hatch_rejection() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x < 100), ensures(ret > x))]
pub fn inc(x: u32) -> u32 {
    x + 1
}
"#,
    );
    let manifest_out = root.join("manifest.json");
    let verus_out = root.join("tests/rattle_verus.rs");

    // 1 verified, 0 errors -> Proved
    let out = run_backend_verify(
        root,
        "verus",
        "proved",
        &[
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--output",
            verus_out.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Proved);

    // error output -> Counterexample
    let out_ce = run_backend_verify(
        root,
        "verus",
        "counterexample",
        &[
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--output",
            verus_out.to_str().unwrap(),
        ],
    );
    assert!(!out_ce.status.success());
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Counterexample);

    // exit 0 unparseable -> Inconclusive
    let _out_unp = run_backend_verify(
        root,
        "verus",
        "unparseable",
        &[
            "--manifest",
            manifest_out.to_str().unwrap(),
            "--output",
            verus_out.to_str().unwrap(),
        ],
    );
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_out).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Inconclusive);

    // admit() / #[verifier::external_body] -> rejected
    for escape_src in [
        r#"
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    admit();
    x
}
"#,
        r#"
#[verifier::external_body]
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x
}
"#,
        r#"
#[::verifier::external_body]
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x
}
"#,
        r#"
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    include!("secret.rs");
    x
}
"#,
    ] {
        let dir_esc = tempfile::tempdir().expect("tempdir");
        setup_crate(dir_esc.path(), escape_src);
        let m_esc = dir_esc.path().join("manifest.json");
        let out_esc = run_backend_verify(
            dir_esc.path(),
            "verus",
            "proved",
            &["--manifest", m_esc.to_str().unwrap()],
        );
        assert!(
            !out_esc.status.success(),
            "escape hatch must be rejected: {escape_src}"
        );
        if m_esc.exists() {
            let m = ContractManifest::from_json(&fs::read_to_string(&m_esc).unwrap()).unwrap();
            assert_ne!(m.items[0].proof.status, ProofStatus::Proved);
        }
    }
}

#[test]
fn verus_subcommand_cli_smoke_test() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    setup_crate(
        root,
        r#"
#[contract(requires(x < 100), ensures(ret > x))]
pub fn inc(x: u32) -> u32 {
    x + 1
}
"#,
    );
    let out_file = root.join("tests/rattle_verus.rs");
    let out = Command::new(bin())
        .args([
            "verus",
            "--root",
            root.to_str().unwrap(),
            "--output",
            out_file.to_str().unwrap(),
        ])
        .output()
        .expect("run verus subcommand");
    assert!(
        out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let code = fs::read_to_string(&out_file).expect("read generated verus file");
    assert!(code.contains("use vstd::prelude::*;"), "{code}");
    assert!(code.contains("verus! {"), "{code}");
    assert!(!code.contains("external_body"), "{code}");
    assert!(!code.contains("admit("), "{code}");
}

#[test]
fn rattle_toml_verifier_bin_requires_trust_config_bins() {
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
    fs::write(
        root.join("rattle.toml"),
        format!(
            "[verify]\nbackend = \"verus\"\nverifier_bin = \"{}\"\n",
            mock_verifier_bin()
                .display()
                .to_string()
                .replace('\\', "\\\\")
        ),
    )
    .expect("write rattle.toml");

    let rejected = Command::new(bin())
        .args(["verify", "--root", root.to_str().unwrap(), "--no-cache"])
        .env("MOCK_BACKEND", "verus")
        .env("MOCK_MODE", "proved")
        .output()
        .expect("run verify without trust");
    assert!(!rejected.status.success());
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        stderr.contains("refusing to execute verifier_bin/kani_bin from untrusted rattle.toml"),
        "stderr={stderr}"
    );

    let trusted = Command::new(bin())
        .args([
            "verify",
            "--root",
            root.to_str().unwrap(),
            "--no-cache",
            "--trust-config-bins",
        ])
        .env("MOCK_BACKEND", "verus")
        .env("MOCK_MODE", "proved")
        .output()
        .expect("run verify with trust");
    assert!(
        trusted.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&trusted.stdout),
        String::from_utf8_lossy(&trusted.stderr)
    );
}

#[test]
fn flux_empty_output_and_missing_metadata_are_inconclusive() {
    // (b) Flux exit-0 empty output -> Inconclusive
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
    let manifest_empty = root.join("manifest_empty.json");
    let out_empty = run_backend_verify(
        root,
        "flux",
        "empty",
        &["--manifest", manifest_empty.to_str().unwrap()],
    );
    assert!(!out_empty.status.success());
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_empty).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Inconclusive);

    // (c) Flux missing [package.metadata.flux] enabled = true -> Inconclusive
    let dir_no_meta = tempfile::tempdir().expect("tempdir");
    let root_no_meta = dir_no_meta.path();
    setup_crate(
        root_no_meta,
        r#"
#[contract(requires(x > 0), ensures(ret >= x))]
pub fn inc(x: u32) -> u32 {
    x.saturating_add(1)
}
"#,
    );
    fs::write(
        root_no_meta.join("Cargo.toml"),
        "[package]\nname = \"verify-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("overwrite Cargo.toml without flux metadata");
    let manifest_no_meta = root_no_meta.join("manifest_no_meta.json");
    let out_no_meta = run_backend_verify(
        root_no_meta,
        "flux",
        "proved",
        &["--manifest", manifest_no_meta.to_str().unwrap()],
    );
    assert!(!out_no_meta.status.success());
    let m = ContractManifest::from_json(&fs::read_to_string(&manifest_no_meta).unwrap()).unwrap();
    assert_eq!(m.items[0].proof.status, ProofStatus::Inconclusive);
}
