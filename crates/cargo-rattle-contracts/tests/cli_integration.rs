use std::fs;
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_cargo-rattle-contracts")
}

#[test]
fn init_check_ratchet_manifest_diff_and_hygiene() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");

    // Initial code with missing contract, bad exempt, tautology, impure spec_fn, and opaque leak.
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
pub fn ok_fn(x: i32) -> i32 { x }

pub fn missing_fn(x: i32) -> i32 { x }

#[exempt(reason = "todo", expires = "2020-01-01")]
pub fn bad_exempt() {}

#[requires(true)]
pub fn taut(x: i32) -> i32 { x }

#[spec_fn]
pub fn impure_spec(v: &Vec<i32>) -> usize {
    println!("oops");
    v.len()
}

#[opaque]
pub struct Leaky {
    pub raw: u32,
}
"#,
    )
    .expect("write lib.rs");

    // `init` scaffolds rattle.toml & AGENTS.md.
    let init = Command::new(bin())
        .args(["init", "--root", root.to_str().unwrap()])
        .output()
        .expect("run init");
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(root.join("rattle.toml").exists());
    assert!(root.join("AGENTS.md").exists());

    // `check` must fail and report hygiene, tautology, purity, opaque, and missing rules.
    let chk = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run check");
    assert!(!chk.status.success());
    let stdout = String::from_utf8_lossy(&chk.stdout);
    assert!(stdout.contains("missing_contract"), "{stdout}");
    assert!(stdout.contains("exempt_reason_too_short"), "{stdout}");
    assert!(stdout.contains("exempt_reason_generic"), "{stdout}");
    assert!(stdout.contains("exempt_expired"), "{stdout}");
    assert!(stdout.contains("tautology"), "{stdout}");
    assert!(stdout.contains("impure_spec_fn"), "{stdout}");
    assert!(stdout.contains("opaque_field_leak"), "{stdout}");

    // Fix everything except `missing_fn` to test ratchet baseline cleanly.
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
pub fn ok_fn(x: i32) -> i32 { x }

pub fn legacy_missing(x: i32) -> i32 { x }

fn private_helper(x: i32) -> i32 { x }
"#,
    )
    .expect("rewrite lib.rs");

    // Also test cargo subcommand style (`cargo-rattle-contracts rattle-contracts baseline ...`).
    let base_path = root.join("rattle-baseline.json");
    let base = Command::new(bin())
        .args([
            "rattle-contracts",
            "baseline",
            "--root",
            root.to_str().unwrap(),
            "--output",
            base_path.to_str().unwrap(),
        ])
        .output()
        .expect("run baseline");
    assert!(
        base.status.success(),
        "{}",
        String::from_utf8_lossy(&base.stderr)
    );

    // Check with baseline passes (legacy_missing becomes warning).
    let chk_ok = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--baseline",
            base_path.to_str().unwrap(),
        ])
        .output()
        .expect("run check baseline");
    assert!(
        chk_ok.status.success(),
        "{}",
        String::from_utf8_lossy(&chk_ok.stdout)
    );
    assert!(String::from_utf8_lossy(&chk_ok.stdout).contains("(baselined)"));

    // `--strict` catches private_helper even with baseline.
    let chk_strict = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--strict",
            "--baseline",
            base_path.to_str().unwrap(),
        ])
        .output()
        .expect("run strict");
    assert!(!chk_strict.status.success());

    // Manifest determinism check across two runs.
    let m1 = root.join("m1.json");
    let m2 = root.join("m2.json");
    assert!(
        Command::new(bin())
            .args([
                "manifest",
                "--root",
                root.to_str().unwrap(),
                "-o",
                m1.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(bin())
            .args([
                "manifest",
                "--root",
                root.to_str().unwrap(),
                "-o",
                m2.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success()
    );
    let j1 = fs::read_to_string(&m1).unwrap();
    let j2 = fs::read_to_string(&m2).unwrap();
    assert_eq!(j1, j2, "manifest must be byte-identical");

    // Mutate implementation only and add new uncontracted fn -> baseline --update refuses growth.
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
pub fn ok_fn(x: i32) -> i32 { x + 0 }

pub fn legacy_missing(x: i32) -> i32 { x }
pub fn brand_new_missing() {}
"#,
    )
    .unwrap();
    let grow = Command::new(bin())
        .args([
            "baseline",
            "--root",
            root.to_str().unwrap(),
            "--output",
            base_path.to_str().unwrap(),
            "--update",
        ])
        .output()
        .unwrap();
    assert!(!grow.status.success(), "baseline growth must be denied");

    // Generate m3 and diff m1 -> m3 (should report ImplOnlyChanged for ok_fn).
    let m3 = root.join("m3.json");
    assert!(
        Command::new(bin())
            .args([
                "manifest",
                "--root",
                root.to_str().unwrap(),
                "-o",
                m3.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success()
    );
    let diff = Command::new(bin())
        .args([
            "diff",
            m1.to_str().unwrap(),
            m3.to_str().unwrap(),
            "--format",
            "md",
        ])
        .output()
        .unwrap();
    assert!(diff.status.success());
    let md = String::from_utf8_lossy(&diff.stdout);
    assert!(md.contains("ImplOnlyChanged"), "{md}");
}

#[test]
fn boundary_map_unchecked_calls_io_gaps_and_duplicate_clauses() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");

    fs::write(
        root.join("src/lib.rs"),
        r#"
#[contract(
    requires(a > 0),
    requires(a > 0),
    ok_ensures(ret.unwrap() >= a),
    err_ensures(a > 100),
)]
pub fn caller(a: u32, passthrough: &str) -> Result<u32, &'static str> {
    let _ = passthrough;
    Ok(unchecked_callee(a))
}

pub fn unchecked_callee(x: u32) -> u32 {
    x + 1
}

#[requires(x > 0)]
pub fn req_only(x: u32) -> u32 {
    x
}

#[opaque]
pub mod vault {
    #[ensures(ret > 0)]
    pub fn read_key() -> u32 { 7 }
}

#[ensures(ret > 0)]
pub fn uses_vault() -> u32 {
    vault::read_key()
}
"#,
    )
    .expect("write lib.rs");

    // `map --format mermaid` emits flowchart edges including UNCHECKED and OPAQUE.
    let map_mm = Command::new(bin())
        .args([
            "map",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "mermaid",
        ])
        .output()
        .expect("run map mermaid");
    assert!(
        map_mm.status.success(),
        "{}",
        String::from_utf8_lossy(&map_mm.stderr)
    );
    let mm = String::from_utf8_lossy(&map_mm.stdout);
    assert!(mm.contains("flowchart LR"), "{mm}");
    assert!(mm.contains("UNCHECKED"), "{mm}");
    assert!(mm.contains("OPAQUE"), "{mm}");

    // `map --format dot` emits Graphviz DOT.
    let map_dot = Command::new(bin())
        .args(["map", "--root", root.to_str().unwrap(), "--format", "dot"])
        .output()
        .expect("run map dot");
    assert!(map_dot.status.success());
    assert!(String::from_utf8_lossy(&map_dot.stdout).contains("digraph rattle_boundaries"));

    // `map --format json` reports findings for unchecked callee, unconstrained input, and output.
    let map_json = Command::new(bin())
        .args(["map", "--root", root.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("run map json");
    assert!(map_json.status.success());
    let json_s = String::from_utf8_lossy(&map_json.stdout);
    assert!(json_s.contains("uncontracted_callee"), "{json_s}");
    assert!(json_s.contains("unconstrained_input"), "{json_s}");
    assert!(json_s.contains("unconstrained_output"), "{json_s}");
    assert!(json_s.contains("passthrough"), "{json_s}");

    // `check --deny-unchecked-calls --warn-io-gaps` fails and reports duplicate + boundary rules.
    let chk = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--deny-unchecked-calls",
            "--warn-io-gaps",
            "--format",
            "json",
        ])
        .output()
        .expect("run check boundary");
    assert!(!chk.status.success());
    let out = String::from_utf8_lossy(&chk.stdout);
    assert!(out.contains("unchecked_call_boundary"), "{out}");
    assert!(out.contains("duplicate_clause"), "{out}");
    assert!(out.contains("unconstrained_input"), "{out}");
    assert!(out.contains("unconstrained_output"), "{out}");
}

#[test]
fn security_regressions_git_ref_and_github_escaping() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[exempt(reason = "todo\n::stop-commands::evil")]
pub fn bad_exempt() {}
"#,
    )
    .expect("write");

    // Argument-injection style git ref must be rejected before invoking git.
    let inj = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--changed-since=--output=/tmp/should_not_exist",
        ])
        .output()
        .expect("run changed-since");
    assert!(!inj.status.success());
    let stderr = String::from_utf8_lossy(&inj.stderr);
    assert!(stderr.contains("invalid git ref"), "{stderr}");
    assert!(!std::path::Path::new("/tmp/should_not_exist").exists());

    // GitHub Actions annotations must percent-encode newlines so workflow commands cannot break out.
    let gh = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "github",
        ])
        .output()
        .expect("run github format");
    assert!(!gh.status.success());
    let stdout = String::from_utf8_lossy(&gh.stdout);
    assert!(stdout.contains("%0A::stop-commands::evil"), "{stdout}");
    assert!(!stdout.lines().any(|l| l.starts_with("::stop-commands::")));
}

#[test]
fn phase2_proptest_and_kani_codegen_cli() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"demo-math\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[contract(
    requires(raw <= 4095),
    ensures(ret <= 3300),
    ensures(raw == 0 => ret == 0),
)]
pub fn scale_adc(raw: u16) -> u16 {
    ((u32::from(raw) * 3300) / 4095) as u16
}

#[requires(s.len() > 0)]
#[ensures(ret >= s[0])]
pub fn first_or_zero(s: &[u32]) -> u32 {
    s[0]
}
"#,
    )
    .expect("write lib.rs");

    let pt_out = root.join("tests/rattle_proptest.rs");
    let pt = Command::new(bin())
        .args([
            "proptest",
            "--root",
            root.to_str().unwrap(),
            "-o",
            pt_out.to_str().unwrap(),
        ])
        .output()
        .expect("run proptest");
    assert!(
        pt.status.success(),
        "{}",
        String::from_utf8_lossy(&pt.stderr)
    );
    let pt_summary = String::from_utf8_lossy(&pt.stdout);
    assert!(pt_summary.contains("generated=2"), "{pt_summary}");
    let pt_code = fs::read_to_string(&pt_out).unwrap();
    assert!(pt_code.contains("demo_math::scale_adc(raw)"), "{pt_code}");
    assert!(
        pt_code.contains("demo_math::first_or_zero(&s)"),
        "{pt_code}"
    );
    assert!(
        pt_code.contains("!(raw == 0) || (ret == 0)")
            || pt_code.contains("! (raw == 0) || (ret == 0)"),
        "{pt_code}"
    );

    let kani_out = root.join("tests/rattle_kani.rs");
    let kani = Command::new(bin())
        .args([
            "kani",
            "--root",
            root.to_str().unwrap(),
            "-o",
            kani_out.to_str().unwrap(),
        ])
        .output()
        .expect("run kani");
    assert!(
        kani.status.success(),
        "{}",
        String::from_utf8_lossy(&kani.stderr)
    );
    let kani_summary = String::from_utf8_lossy(&kani.stdout);
    assert!(kani_summary.contains("generated=2"), "{kani_summary}");
    let kani_code = fs::read_to_string(&kani_out).unwrap();
    assert!(kani_code.contains("#[kani::proof]"), "{kani_code}");
    assert!(
        kani_code.contains("#[kani::ensures(|result| result <= 3300)]"),
        "{kani_code}"
    );
    assert!(
        kani_code.contains("kani::assume(__len_s <= 8);"),
        "{kani_code}"
    );
}

#[test]
fn phase3_trait_lsp_interior_mutability_and_doctor() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");
    fs::write(
        root.join("src/lib.rs"),
        r#"
use std::cell::RefCell;

pub trait Bounded {
    #[requires(x > 0)]
    #[ensures(ret >= x)]
    fn bump(&self, x: u32) -> u32;
}

pub struct WeakImpl;

impl Bounded for WeakImpl {
    #[requires(x > 0)]
    #[requires(x < 10)]
    fn bump(&self, x: u32) -> u32 {
        x
    }
}

#[spec_fn]
pub fn bad_interior_mut(c: &RefCell<u32>) -> u32 {
    *c.borrow()
}
"#,
    )
    .expect("write lib.rs");

    let chk = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run check");
    assert!(!chk.status.success());
    let out = String::from_utf8_lossy(&chk.stdout);
    assert!(out.contains("trait_contract_weakened"), "{out}");
    assert!(out.contains("trait_precondition_strengthened"), "{out}");
    assert!(out.contains("impure_spec_fn"), "{out}");
    assert!(out.contains("RefCell"), "{out}");

    let doc = Command::new(bin())
        .args(["doctor", "--root", root.to_str().unwrap()])
        .output()
        .expect("run doctor");
    assert!(
        doc.status.success(),
        "{}",
        String::from_utf8_lossy(&doc.stderr)
    );
    let doc_out = String::from_utf8_lossy(&doc.stdout);
    assert!(
        doc_out.contains(&format!(
            "rattle-contracts doctor (v{})",
            env!("CARGO_PKG_VERSION")
        )),
        "{doc_out}"
    );
    assert!(doc_out.contains("rustc:"), "{doc_out}");
}

#[test]
fn audit_regressions_opaque_withdraw_invalid_date_trait_collision_and_cfg_attr() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[opaque]
pub mod bank {
    pub use super::helpers::withdraw;
}

pub mod helpers {
    #[ensures(ret > 0)]
    pub fn withdraw() -> u32 { 1 }
}

#[exempt(reason = "valid long reason here", expires = "2026-02-31")]
pub fn bad_date() {}

pub mod a {
    pub trait Service {
        #[ensures(ret > 0)]
        fn run(&self) -> u32;
    }
}

pub mod b {
    pub trait Service {
        #[requires(x > 0)]
        fn run(&self, x: u32) -> u32;
    }
}

pub struct SvcImpl;
impl a::Service for SvcImpl {
    #[ensures(ret > 0)]
    fn run(&self) -> u32 { 1 }
}

#[cfg_attr(feature = "contracts", ok_ensures(ret.is_ok()))]
pub fn gated_ok() -> Result<u32, &'static str> {
    Ok(1)
}
"#,
    )
    .expect("write lib.rs");

    let chk = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .expect("run check");
    assert!(!chk.status.success());
    let out = String::from_utf8_lossy(&chk.stdout);
    assert!(
        !out.contains("opaque_leak"),
        "false positive on withdraw: {out}"
    );
    assert!(out.contains("exempt_invalid_date"), "{out}");
    assert!(
        !out.contains("trait_contract_weakened"),
        "ambiguous trait names should not collide: {out}"
    );
    assert!(
        !out.contains("gated_ok"),
        "cfg_attr ok_ensures missed: {out}"
    );
}

#[test]
fn check_format_sarif_and_stderr_notes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");
    fs::write(
        root.join("src/my mod.rs"),
        "pub fn uncontracted(x: u32) -> u32 { x }\n",
    )
    .expect("write src/my mod.rs");

    // Also create a baseline file on disk without passing --baseline to verify the stderr reminder.
    fs::write(
        root.join("rattle-baseline.json"),
        "{\"schema_version\":1,\"entries\":[]}\n",
    )
    .expect("write baseline");

    let chk = Command::new(bin())
        .args([
            "check",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "sarif",
        ])
        .output()
        .expect("run check sarif");
    assert_eq!(chk.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&chk.stderr);
    assert!(
        stderr.contains("note:") && stderr.contains("--baseline"),
        "{stderr}"
    );

    let stdout = String::from_utf8_lossy(&chk.stdout);
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid sarif json");
    assert_eq!(v["version"], "2.1.0");
    let loc = &v["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"];
    assert_eq!(loc["uri"], "src/my%20mod.rs");
    assert_eq!(loc["uriBaseId"], "%SRCROOT%");

    // Workspace root with checked=0 prints include hint on stderr.
    let ws = tempfile::tempdir().expect("tempdir");
    fs::write(
        ws.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/a\"]\nresolver = \"2\"\n",
    )
    .expect("write workspace Cargo.toml");
    let ws_chk = Command::new(bin())
        .args(["check", "--root", ws.path().to_str().unwrap()])
        .output()
        .expect("run check on workspace");
    assert!(ws_chk.status.success());
    let ws_err = String::from_utf8_lossy(&ws_chk.stderr);
    assert!(
        ws_err.contains("note:") && ws_err.contains("crates/*/src/**/*.rs"),
        "{ws_err}"
    );
}

#[test]
fn diff_fail_on_removed_and_baseline_update_and_init_force() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir");
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
pub fn guarded(x: u32) -> u32 { x }

pub fn miss_a() {}
pub fn miss_b() {}
"#,
    )
    .expect("write lib.rs");

    // init --with-ci creates files; re-run without --force preserves edits; --force overwrites.
    let init1 = Command::new(bin())
        .args(["init", "--root", root.to_str().unwrap(), "--with-ci"])
        .output()
        .expect("init1");
    assert!(
        init1.status.success(),
        "{}",
        String::from_utf8_lossy(&init1.stderr)
    );
    assert!(root.join("rattle.toml").exists());
    assert!(root.join("AGENTS.md").exists());
    assert!(root.join(".github/workflows/contracts.yml").exists());

    let base_init = Command::new(bin())
        .args(["baseline", "--root", root.to_str().unwrap()])
        .output()
        .expect("baseline init");
    assert!(
        base_init.status.success(),
        "{}",
        String::from_utf8_lossy(&base_init.stderr)
    );
    assert!(root.join("rattle-baseline.json").exists());

    fs::write(root.join("rattle.toml"), "# custom user comment\n").expect("edit rattle.toml");
    let init2 = Command::new(bin())
        .args(["init", "--root", root.to_str().unwrap(), "--with-ci"])
        .output()
        .expect("init2");
    assert!(init2.status.success());
    assert_eq!(
        fs::read_to_string(root.join("rattle.toml")).unwrap(),
        "# custom user comment\n"
    );

    let init3 = Command::new(bin())
        .args([
            "init",
            "--root",
            root.to_str().unwrap(),
            "--with-ci",
            "--force",
        ])
        .output()
        .expect("init3");
    assert!(init3.status.success());
    assert_ne!(
        fs::read_to_string(root.join("rattle.toml")).unwrap(),
        "# custom user comment\n"
    );

    // Baseline shrinking via --update: resolve miss_a.
    let old_manifest = root.join("old.json");
    let m1 = Command::new(bin())
        .args([
            "manifest",
            "--root",
            root.to_str().unwrap(),
            "-o",
            old_manifest.to_str().unwrap(),
        ])
        .output()
        .expect("manifest old");
    assert!(m1.status.success());

    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
pub fn guarded(x: u32) -> u32 { x }

#[requires(true)]
pub fn miss_a() {}
pub fn miss_b() {}
"#,
    )
    .expect("resolve miss_a");

    let shrink = Command::new(bin())
        .args(["baseline", "--root", root.to_str().unwrap(), "--update"])
        .output()
        .expect("baseline shrink");
    assert!(
        shrink.status.success(),
        "{}",
        String::from_utf8_lossy(&shrink.stderr)
    );
    let shrink_out = String::from_utf8_lossy(&shrink.stdout);
    assert!(
        shrink_out.contains("resolved=1") && shrink_out.contains("remaining=1"),
        "{shrink_out}"
    );

    // Baseline growth rejected without --allow-growth, accepted with --allow-growth.
    fs::write(
        root.join("src/lib.rs"),
        r#"
pub fn guarded(x: u32) -> u32 { x }
pub fn miss_b() {}
pub fn miss_c() {}
"#,
    )
    .expect("remove contract and add miss_c");

    let grow_reject = Command::new(bin())
        .args(["baseline", "--root", root.to_str().unwrap(), "--update"])
        .output()
        .expect("baseline grow reject");
    assert!(!grow_reject.status.success());

    let grow_allow = Command::new(bin())
        .args([
            "baseline",
            "--root",
            root.to_str().unwrap(),
            "--update",
            "--allow-growth",
        ])
        .output()
        .expect("baseline grow allow");
    assert!(
        grow_allow.status.success(),
        "{}",
        String::from_utf8_lossy(&grow_allow.stderr)
    );

    // diff --fail-on-removed returns exit code 1 because `guarded` lost its contract.
    let new_manifest = root.join("new.json");
    let m2 = Command::new(bin())
        .args([
            "manifest",
            "--root",
            root.to_str().unwrap(),
            "-o",
            new_manifest.to_str().unwrap(),
        ])
        .output()
        .expect("manifest new");
    assert!(m2.status.success());

    let diff = Command::new(bin())
        .args([
            "diff",
            old_manifest.to_str().unwrap(),
            new_manifest.to_str().unwrap(),
            "--fail-on-removed",
        ])
        .output()
        .expect("diff fail-on-removed");
    assert_eq!(diff.status.code(), Some(1));
    let diff_out = String::from_utf8_lossy(&diff.stdout);
    assert!(diff_out.contains("ContractRemoved"), "{diff_out}");
}

#[test]
fn git_changed_since_works_at_repo_root_and_subdir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&["init"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Rattle Test"]);

    fs::create_dir_all(repo.join("crates/sub_a/src")).expect("mkdir a");
    fs::create_dir_all(repo.join("crates/sub_b/src")).expect("mkdir b");
    fs::write(
        repo.join("rattle.toml"),
        "[paths]\ninclude = [\"crates/*/src/**/*.rs\"]\n",
    )
    .expect("write root rattle.toml");
    fs::write(
        repo.join("crates/sub_a/src/lib.rs"),
        "pub fn old_missing_a() {}\n",
    )
    .expect("write a/lib.rs");
    fs::write(
        repo.join("crates/sub_b/src/lib.rs"),
        "pub fn old_missing_b() {}\n",
    )
    .expect("write b/lib.rs");

    run_git(&["add", "."]);
    run_git(&["commit", "-m", "base"]);

    fs::write(
        repo.join("crates/sub_a/src/added.rs"),
        "#[requires(x > 0)]\npub fn ok_added(x: u32) -> u32 { x }\n",
    )
    .expect("write added.rs");
    run_git(&["add", "crates/sub_a/src/added.rs"]);
    run_git(&["commit", "-m", "add contracted file"]);

    // Untracked dirty file in sub_a and clean/dirty noise in sub_b.
    fs::write(
        repo.join("crates/sub_a/src/dirty.rs"),
        "pub fn dirty_missing_a() {}\n",
    )
    .expect("write dirty.rs");

    // 1. Subdirectory --root crates/sub_a --changed-since HEAD~1
    let sub_chk = Command::new(bin())
        .args([
            "check",
            "--root",
            repo.join("crates/sub_a").to_str().unwrap(),
            "--changed-since",
            "HEAD~1",
            "--format",
            "json",
        ])
        .output()
        .expect("check subdir changed-since");
    assert_eq!(sub_chk.status.code(), Some(1));
    let sub_json: serde_json::Value =
        serde_json::from_slice(&sub_chk.stdout).expect("valid json subdir");
    assert_eq!(sub_json["summary"]["total_checked"], 2);
    assert_eq!(sub_json["summary"]["contracted"], 1);
    assert_eq!(sub_json["summary"]["missing"], 1);
    let sub_diags = sub_json["diagnostics"].as_array().unwrap();
    assert_eq!(sub_diags.len(), 1);
    assert_eq!(sub_diags[0]["file"], "src/dirty.rs");

    // 2. Repo root --root <repo> --changed-since HEAD~1
    let root_chk = Command::new(bin())
        .args([
            "check",
            "--root",
            repo.to_str().unwrap(),
            "--changed-since",
            "HEAD~1",
            "--format",
            "json",
        ])
        .output()
        .expect("check repo root changed-since");
    assert_eq!(root_chk.status.code(), Some(1));
    let root_json: serde_json::Value =
        serde_json::from_slice(&root_chk.stdout).expect("valid json root");
    assert_eq!(root_json["summary"]["total_checked"], 2);
    assert_eq!(root_json["summary"]["contracted"], 1);
    assert_eq!(root_json["summary"]["missing"], 1);
    assert_eq!(
        root_json["diagnostics"][0]["file"],
        "crates/sub_a/src/dirty.rs"
    );
}

#[test]
fn check_against_examples_no_std_sensor_passes() {
    let example_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples/no_std_sensor");
    let chk = Command::new(bin())
        .args([
            "check",
            "--root",
            example_root.to_str().unwrap(),
            "--deny-unchecked-calls",
            "--warn-opaque-entries",
        ])
        .output()
        .expect("check no_std_sensor");
    assert!(
        chk.status.success(),
        "stderr={}\nstdout={}",
        String::from_utf8_lossy(&chk.stderr),
        String::from_utf8_lossy(&chk.stdout)
    );
    let out = String::from_utf8_lossy(&chk.stdout);
    assert!(out.contains("missing=0"), "{out}");
}
