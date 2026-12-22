use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_cargo-rattle-contracts")
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("failed to execute cargo-rattle-contracts")
}

fn run_git(repo: &Path, args: &[&str]) -> Output {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .output()
        .expect("failed to execute git");
    assert!(
        out.status.success(),
        "git {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

#[test]
fn workspace_multicrate_custom_lib_mod_tree_and_cfg_test() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/core_pkg\", \"crates/app_pkg\"]\nresolver = \"2\"\n",
    )
    .expect("write workspace Cargo.toml");

    let core_dir = root.join("crates/core_pkg");
    let app_dir = root.join("crates/app_pkg");
    fs::create_dir_all(core_dir.join("src/sub")).expect("mkdir core sub");
    fs::create_dir_all(app_dir.join("src")).expect("mkdir app src");

    fs::write(
        core_dir.join("Cargo.toml"),
        "[package]\nname = \"core-pkg\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\nname = \"custom_core\"\n",
    )
    .expect("write core Cargo.toml");

    fs::write(
        core_dir.join("src/lib.rs"),
        r#"
pub mod sub;

#[requires(x > 0)]
#[ensures(ret >= x)]
pub fn checked_inc(x: u16) -> u16 {
    x.saturating_add(1)
}

#[requires(x > 0)]
#[ensures(ret >= x)]
pub async fn fetch_async(x: u16) -> u16 {
    x
}

#[requires(x > 0)]
#[ensures(ret >= x)]
pub unsafe fn read_unsafe(x: u16) -> u16 {
    x
}

#[requires(n > 0)]
#[ensures(ret.into_iter().count() <= n as usize)]
pub fn gen_items(n: u16) -> impl IntoIterator<Item = u16> {
    0..n
}

#[invariant(self.valid)]
pub struct Labeler<T>
where
    T: Clone,
{
    valid: bool,
    tag: T,
}

impl<T> Labeler<T>
where
    T: Clone,
{
    #[requires(tag.clone() == tag)]
    #[ensures(ret.valid)]
    pub fn new(tag: T) -> Self {
        Self { valid: true, tag }
    }

    #[ensures(!ret.is_empty())]
    pub fn label(&self) -> &str {
        "ok"
    }
}

#[requires(a > 0)]
#[ensures(ret >= a)]
pub fn generic_where<T>(a: u16, _t: T) -> u16
where
    T: Copy + PartialOrd,
{
    a
}

#[cfg(test)]
mod tests {
    fn helper_uncontracted(x: u16) -> u16 {
        x
    }

    #[test]
    fn unit_smoke() {
        assert_eq!(helper_uncontracted(1), 1);
    }
}
"#,
    )
    .expect("write core lib.rs");

    fs::write(
        core_dir.join("src/sub/mod.rs"),
        r#"
#[requires(v < 100)]
#[ensures(ret == v + 1)]
pub fn sub_step(v: u16) -> u16 {
    v + 1
}

pub fn sub_uncontracted(v: u16) -> u16 {
    v
}
"#,
    )
    .expect("write sub/mod.rs");

    fs::write(
        app_dir.join("Cargo.toml"),
        "[package]\nname = \"app-pkg\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write app Cargo.toml");

    fs::write(
        app_dir.join("src/lib.rs"),
        "#[requires(n > 0)]\npub fn app_ok(n: u32) -> u32 { n }\n",
    )
    .expect("write app lib.rs");

    // 1) Default include at workspace root emits checked=0 and stderr [workspace] hint.
    let ws_default = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(ws_default.status.success());
    let default_json: serde_json::Value =
        serde_json::from_slice(&ws_default.stdout).expect("valid default json");
    assert_eq!(default_json["summary"]["total_checked"], 0);
    let stderr = String::from_utf8_lossy(&ws_default.stderr);
    assert!(
        stderr.contains("[workspace]") || stderr.contains("Cargo workspace root"),
        "expected workspace hint on stderr, got: {stderr}"
    );
    assert!(stderr.contains("crates/*/src/**/*.rs"), "{stderr}");

    // 2) Explicit workspace include scans crates, skips #[cfg(test)], flags uncontracted pub fn.
    fs::write(
        root.join("rattle.toml"),
        "[paths]\ninclude = [\"crates/*/src/**/*.rs\"]\n",
    )
    .expect("write workspace rattle.toml");

    let ws_explicit = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(ws_explicit.status.code(), Some(1));
    let explicit_json: serde_json::Value =
        serde_json::from_slice(&ws_explicit.stdout).expect("valid explicit json");
    let diags = explicit_json["diagnostics"].as_array().expect("diags");
    assert!(
        diags.iter().any(|d| d["rule"] == "missing_contract"
            && d["item_id"].as_str().unwrap().contains("sub_uncontracted")),
        "expected sub_uncontracted missing_contract: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| {
            let id = d["item_id"].as_str().unwrap_or("");
            id.contains("helper_uncontracted") || id.contains("unit_smoke")
        }),
        "#[cfg(test)] items must be skipped: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| {
            d["rule"] == "missing_contract"
                && [
                    "checked_inc",
                    "fetch_async",
                    "read_unsafe",
                    "gen_items",
                    "label",
                    "generic_where",
                    "sub_step",
                    "app_ok",
                ]
                .iter()
                .any(|name| d["item_id"].as_str().unwrap_or("").ends_with(name))
        }),
        "contracted items should not be flagged missing: {diags:?}"
    );

    // 3) proptest and kani against crates/core_pkg emit syn::parse_file-valid Rust using custom_core::.
    let pt_out = core_dir.join("tests/rattle_proptest.rs");
    let pt = run_cli(&[
        "proptest",
        "--root",
        core_dir.to_str().unwrap(),
        "--type-binding",
        "T=u16",
        "-o",
        pt_out.to_str().unwrap(),
    ]);
    assert!(
        pt.status.success(),
        "{}",
        String::from_utf8_lossy(&pt.stderr)
    );
    let pt_code = fs::read_to_string(&pt_out).expect("read pt_out");
    syn::parse_file(&pt_code).expect("proptest output must parse with syn");
    assert!(pt_code.contains("custom_core::checked_inc"), "{pt_code}");
    assert!(pt_code.contains("custom_core::sub::sub_step"), "{pt_code}");
    assert!(!pt_code.contains("::mod::"), "{pt_code}");
    assert!(
        pt_code.contains("SKIPPED") && pt_code.contains("async fn requires an executor runtime"),
        "{pt_code}"
    );
    assert!(
        pt_code.contains("SKIPPED")
            && pt_code.contains("unsafe fn requires explicit safety preconditions"),
        "{pt_code}"
    );

    let kani_out = core_dir.join("tests/rattle_kani.rs");
    let kani = run_cli(&[
        "kani",
        "--root",
        core_dir.to_str().unwrap(),
        "--type-binding",
        "T=u16",
        "-o",
        kani_out.to_str().unwrap(),
    ]);
    assert!(
        kani.status.success(),
        "{}",
        String::from_utf8_lossy(&kani.stderr)
    );
    let kani_code = fs::read_to_string(&kani_out).expect("read kani_out");
    syn::parse_file(&kani_code).expect("kani output must parse with syn");
    assert!(
        kani_code.contains("custom_core::checked_inc"),
        "{kani_code}"
    );
    assert!(
        kani_code.contains("custom_core::sub::sub_step"),
        "{kani_code}"
    );
    assert!(!kani_code.contains("::mod::"), "{kani_code}");
    assert!(
        kani_code.contains("SKIPPED")
            && kani_code.contains("async fn requires an executor runtime"),
        "{kani_code}"
    );
    assert!(
        kani_code.contains("SKIPPED")
            && kani_code.contains("unsafe fn requires explicit safety preconditions"),
        "{kani_code}"
    );
}

#[test]
fn external_contract_attrs_migration_and_sarif() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    // Depends ONLY on `contracts` (NOT `rattle-contracts`).
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"ext-contracts-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\ncontracts = \"0.6\"\n",
    )
    .expect("write Cargo.toml");

    fs::write(
        root.join("rattle.toml"),
        r#"[policy]
external_contract_attrs = [
  "contracts::requires",
  "contracts::ensures",
  "contracts::invariant",
  "contracts::contract_trait",
  "kani::requires",
  "core::contracts::ensures",
]
"#,
    )
    .expect("write rattle.toml");

    let base_src = r#"
#[contracts::contract_trait]
pub trait ContractedTrait {
    #[contracts::requires(x > 0, "positive")]
    #[contracts::ensures(ret >= x)]
    fn step(&self, x: u32) -> u32;
}

#[contracts::requires(x > 0, "positive")]
#[core::contracts::ensures(|ret| ret >= x)]
pub fn add_pos(x: u32) -> u32 {
    x + 1
}

#[cfg_attr(kani, kani::requires(x > 0))]
#[core::contracts::ensures(|ret| ret >= x)]
pub fn kani_guarded(x: u32) -> u32 {
    x
}

#[contracts::invariant(self.n > 0)]
pub struct PositiveBox {
    n: u32,
}

impl PositiveBox {
    #[contracts::requires(n > 0, "positive")]
    #[contracts::ensures(ret.n == n)]
    pub fn new(n: u32) -> Self {
        Self { n }
    }

    #[contracts::ensures(ret > 0)]
    pub fn value(&self) -> u32 {
        self.n
    }
}

#[cfg_attr(feature = "enc", opaque)]
pub mod secret_mod {
    pub struct Vault {
        secret: u64,
    }
}
"#;
    fs::write(root.join("src/lib.rs"), base_src).expect("write lib.rs");

    // 1) check --warn-io-gaps produces zero false unconstrained_inputs warnings & ignores contract_trait.
    let chk_io = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--warn-io-gaps",
        "--format",
        "json",
    ]);
    assert!(
        chk_io.status.success(),
        "expected clean pass on external contract attrs, got stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&chk_io.stdout),
        String::from_utf8_lossy(&chk_io.stderr)
    );
    let io_json: serde_json::Value =
        serde_json::from_slice(&chk_io.stdout).expect("valid json output");
    let io_diags = io_json["diagnostics"].as_array().expect("diagnostics");
    assert!(
        !io_diags.iter().any(|d| d["rule"] == "unconstrained_input"),
        "expected zero false unconstrained_input warnings: {io_diags:?}"
    );

    // 2) proptest emits valid Rust and skips Invariant::check_invariant cleanly when rattle-contracts is absent.
    let pt_out = root.join("tests/ext_proptest.rs");
    let pt = run_cli(&[
        "proptest",
        "--root",
        root.to_str().unwrap(),
        "-o",
        pt_out.to_str().unwrap(),
    ]);
    assert!(
        pt.status.success(),
        "{}",
        String::from_utf8_lossy(&pt.stderr)
    );
    let pt_code = fs::read_to_string(&pt_out).expect("read proptest");
    syn::parse_file(&pt_code).expect("proptest code must parse with syn");
    assert!(
        pt_code.contains("NOTE: skipped ::rattle_contracts::Invariant::check_invariant"),
        "expected Invariant::check_invariant skip note: {pt_code}"
    );
    assert!(pt_code.contains("ext_contracts_demo::add_pos"), "{pt_code}");

    // 3) check --format sarif validates version == "2.1.0" and uriBaseId == "%SRCROOT%".
    fs::write(
        root.join("src/lib.rs"),
        format!("{base_src}\npub fn missing_for_sarif(x: u32) -> u32 {{ x }}\n"),
    )
    .expect("append missing fn for sarif");
    let sarif_out = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "sarif",
    ]);
    assert_eq!(sarif_out.status.code(), Some(1));
    let sarif: serde_json::Value =
        serde_json::from_slice(&sarif_out.stdout).expect("valid sarif json");
    assert_eq!(sarif["version"], "2.1.0");
    let loc =
        &sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"];
    assert_eq!(loc["uriBaseId"], "%SRCROOT%");
    assert_eq!(loc["uri"], "src/lib.rs");
}

#[test]
fn full_pr_lifecycle_ratchet_diff_map_and_doctor() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"pr-lifecycle\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");

    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
#[ensures(ret >= x)]
pub fn guarded(x: u32) -> u32 {
    x
}

pub fn legacy_gap(x: u32) -> u32 {
    x
}
"#,
    )
    .expect("write initial lib.rs");

    // 1) init --with-ci
    let init = run_cli(&["init", "--root", root.to_str().unwrap(), "--with-ci"]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(root.join("rattle.toml").exists());
    assert!(root.join("AGENTS.md").exists());
    assert!(root.join(".github/workflows/contracts.yml").exists());

    // 2) baseline
    let baseline = run_cli(&["baseline", "--root", root.to_str().unwrap()]);
    assert!(
        baseline.status.success(),
        "{}",
        String::from_utf8_lossy(&baseline.stderr)
    );
    let baseline_path = root.join("rattle-baseline.json");
    assert!(baseline_path.exists());

    // 3) Add new contracted + uncontracted fns -> check --baseline
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
#[ensures(ret >= x)]
pub fn guarded(x: u32) -> u32 {
    guarded_helper(x)
}

#[requires(x > 0)]
#[ensures(ret >= x)]
fn guarded_helper(x: u32) -> u32 {
    x
}

pub fn legacy_gap(x: u32) -> u32 {
    x
}

#[requires(y < 100)]
#[ensures(ret == y + 1)]
pub fn new_contracted(y: u32) -> u32 {
    y + 1
}

pub fn new_uncontracted(z: u32) -> u32 {
    z
}
"#,
    )
    .expect("write pr1 lib.rs");

    let chk_base = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--baseline",
        baseline_path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(chk_base.status.code(), Some(1));
    let base_json: serde_json::Value =
        serde_json::from_slice(&chk_base.stdout).expect("valid baseline check json");
    let diags = base_json["diagnostics"].as_array().expect("diags");
    assert!(
        diags.iter().any(|d| {
            d["severity"] == "warning"
                && d["item_id"].as_str().unwrap().contains("legacy_gap")
                && d["message"].as_str().unwrap().contains("(baselined)")
        }),
        "legacy_gap must be downgraded to warning: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| {
            d["severity"] == "error" && d["item_id"].as_str().unwrap().contains("new_uncontracted")
        }),
        "new_uncontracted must fail as error: {diags:?}"
    );

    // 4) manifest m1 -> body-only edit -> manifest m2 -> diff --format md --fail-on-removed
    let m1 = root.join("m1.json");
    let m2 = root.join("m2.json");
    let m3 = root.join("m3.json");

    let man1 = run_cli(&[
        "manifest",
        "--root",
        root.to_str().unwrap(),
        "-o",
        m1.to_str().unwrap(),
    ]);
    assert!(
        man1.status.success(),
        "{}",
        String::from_utf8_lossy(&man1.stderr)
    );

    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
#[ensures(ret >= x)]
pub fn guarded(x: u32) -> u32 {
    guarded_helper(x)
}

#[requires(x > 0)]
#[ensures(ret >= x)]
fn guarded_helper(x: u32) -> u32 {
    x.saturating_add(0)
}

pub fn legacy_gap(x: u32) -> u32 {
    x
}

#[requires(y < 100)]
#[ensures(ret == y + 1)]
pub fn new_contracted(y: u32) -> u32 {
    y.wrapping_add(1)
}

pub fn new_uncontracted(z: u32) -> u32 {
    z
}
"#,
    )
    .expect("write body-only edit");

    let man2 = run_cli(&[
        "manifest",
        "--root",
        root.to_str().unwrap(),
        "-o",
        m2.to_str().unwrap(),
    ]);
    assert!(man2.status.success());

    let diff_md = run_cli(&[
        "diff",
        m1.to_str().unwrap(),
        m2.to_str().unwrap(),
        "--format",
        "md",
        "--fail-on-removed",
    ]);
    assert!(
        diff_md.status.success(),
        "body-only edit should pass --fail-on-removed"
    );
    let diff_md_out = String::from_utf8_lossy(&diff_md.stdout);
    assert!(diff_md_out.contains("ImplOnlyChanged"), "{diff_md_out}");

    // 5) Remove contract -> manifest m3 -> diff --format json --fail-on-removed exits 1
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
#[ensures(ret >= x)]
pub fn guarded(x: u32) -> u32 {
    guarded_helper(x)
}

#[requires(x > 0)]
#[ensures(ret >= x)]
fn guarded_helper(x: u32) -> u32 {
    x.saturating_add(0)
}

pub fn legacy_gap(x: u32) -> u32 {
    x
}

pub fn new_contracted(y: u32) -> u32 {
    y.wrapping_add(1)
}

pub fn new_uncontracted(z: u32) -> u32 {
    z
}
"#,
    )
    .expect("write removed contract");

    let man3 = run_cli(&[
        "manifest",
        "--root",
        root.to_str().unwrap(),
        "-o",
        m3.to_str().unwrap(),
    ]);
    assert!(man3.status.success());

    let diff_removed = run_cli(&[
        "diff",
        m2.to_str().unwrap(),
        m3.to_str().unwrap(),
        "--format",
        "json",
        "--fail-on-removed",
    ]);
    assert_eq!(diff_removed.status.code(), Some(1));
    let diff_json: serde_json::Value =
        serde_json::from_slice(&diff_removed.stdout).expect("valid diff json");
    assert_eq!(diff_json["has_removed_contracts"], true);

    // 6) map --format {text,mermaid,dot,json} all valid & non-empty
    for fmt in ["text", "mermaid", "dot", "json"] {
        let map_out = run_cli(&["map", "--root", root.to_str().unwrap(), "--format", fmt]);
        assert!(
            map_out.status.success(),
            "map --format {fmt} failed: {}",
            String::from_utf8_lossy(&map_out.stderr)
        );
        let stdout = String::from_utf8_lossy(&map_out.stdout);
        assert!(!stdout.trim().is_empty(), "empty map output for {fmt}");
        match fmt {
            "mermaid" => assert!(
                stdout.contains("flowchart") || stdout.contains("graph "),
                "{stdout}"
            ),
            "dot" => assert!(stdout.contains("digraph"), "{stdout}"),
            "json" => {
                let _: serde_json::Value =
                    serde_json::from_str(&stdout).expect("map json must parse");
            }
            _ => assert!(stdout.contains("guarded"), "{stdout}"),
        }
    }

    // 7) Fix missing fns -> baseline --update shrinks -> doctor exits 0
    fs::write(
        root.join("src/lib.rs"),
        r#"
#[requires(x > 0)]
#[ensures(ret >= x)]
pub fn guarded(x: u32) -> u32 {
    x
}

#[requires(x > 0)]
#[ensures(ret >= x)]
pub fn legacy_gap(x: u32) -> u32 {
    x
}
"#,
    )
    .expect("fix all missing fns");

    let update = run_cli(&["baseline", "--root", root.to_str().unwrap(), "--update"]);
    assert!(
        update.status.success(),
        "{}",
        String::from_utf8_lossy(&update.stderr)
    );
    let updated_base: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&baseline_path).expect("read baseline"))
            .expect("valid updated baseline");
    assert_eq!(
        updated_base["entries"].as_array().expect("entries").len(),
        0
    );

    let doctor = run_cli(&["doctor", "--root", root.to_str().unwrap()]);
    assert!(
        doctor.status.success(),
        "{}",
        String::from_utf8_lossy(&doctor.stderr)
    );
    let doc_out = String::from_utf8_lossy(&doctor.stdout);
    assert!(doc_out.contains("rattle.toml: present"), "{doc_out}");
    assert!(
        doc_out.contains("rattle-baseline.json: present"),
        "{doc_out}"
    );
}

#[test]
fn proptest_and_kani_implies_nested_and_identifier_safety() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"implies-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");

    fs::write(
        root.join("src/lib.rs"),
        r#"
#[ensures(ret == (!a || b))]
pub fn my_implies(a: bool, b: bool) -> bool {
    !a || b
}

#[requires(implies(a, b))]
#[ensures(ret == 1)]
pub fn simple_imp(a: bool, b: bool) -> u8 {
    let _ = (a, b);
    1
}

#[requires(implies(a, implies(b, c)))]
#[ensures(implies(a && b, ret == c))]
pub fn nested_imp(a: bool, b: bool, c: bool) -> bool {
    c
}

#[requires(my_implies(a, b))]
#[ensures(ret == my_implies(a, b))]
pub fn helper_imp(a: bool, b: bool) -> bool {
    my_implies(a, b)
}
"#,
    )
    .expect("write lib.rs");

    let pt_out = root.join("tests/implies_pt.rs");
    let pt = run_cli(&[
        "proptest",
        "--root",
        root.to_str().unwrap(),
        "-o",
        pt_out.to_str().unwrap(),
    ]);
    assert!(
        pt.status.success(),
        "{}",
        String::from_utf8_lossy(&pt.stderr)
    );
    let pt_code = fs::read_to_string(&pt_out).expect("read pt");
    syn::parse_file(&pt_code).expect("proptest implies code must parse");
    assert!(
        pt_code.contains("!(a) || (b)") || pt_code.contains("! (a) || (b)"),
        "expected lowered implies in proptest: {pt_code}"
    );
    assert!(
        pt_code.contains("!(b) || (c)") || pt_code.contains("! (b) || (c)"),
        "expected nested implies lowered in proptest: {pt_code}"
    );
    assert!(
        pt_code.contains("my_implies"),
        "my_implies identifier must be preserved in proptest: {pt_code}"
    );

    let kani_out = root.join("tests/implies_kani.rs");
    let kani = run_cli(&[
        "kani",
        "--root",
        root.to_str().unwrap(),
        "-o",
        kani_out.to_str().unwrap(),
    ]);
    assert!(
        kani.status.success(),
        "{}",
        String::from_utf8_lossy(&kani.stderr)
    );
    let kani_code = fs::read_to_string(&kani_out).expect("read kani");
    syn::parse_file(&kani_code).expect("kani implies code must parse");
    assert!(
        kani_code.contains("!(a) || (b)") || kani_code.contains("! (a) || (b)"),
        "expected lowered implies in kani: {kani_code}"
    );
    assert!(
        kani_code.contains("!(b) || (c)") || kani_code.contains("! (b) || (c)"),
        "expected nested implies lowered in kani: {kani_code}"
    );
    assert!(
        kani_code.contains("my_implies"),
        "my_implies identifier must be preserved in kani: {kani_code}"
    );
}

#[test]
fn cli_error_paths_json_github_and_spaced_paths() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let spaced_dir = root.join("src/my dir");
    fs::create_dir_all(&spaced_dir).expect("mkdir spaced");
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"spaced-paths\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");

    fs::write(
        spaced_dir.join("file#1.rs"),
        r#"
pub fn pub_missing(x: u32) -> u32 {
    x
}

fn priv_missing(x: u32) -> u32 {
    x
}
"#,
    )
    .expect("write spaced file");

    // 1) check --format sarif percent-encodes space and '#'
    let sarif_out = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "sarif",
    ]);
    assert_eq!(sarif_out.status.code(), Some(1));
    let sarif: serde_json::Value =
        serde_json::from_slice(&sarif_out.stdout).expect("valid sarif json");
    let uri = sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"]
        ["artifactLocation"]["uri"]
        .as_str()
        .expect("sarif uri");
    assert_eq!(uri, "src/my%20dir/file%231.rs");

    // 2) check --format json parses cleanly
    let json_out = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(json_out.status.code(), Some(1));
    let parsed: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("valid json output");
    assert_eq!(parsed["diagnostics"][0]["file"], "src/my dir/file#1.rs");

    // 3) check --format github emits valid annotation lines without broken newlines
    let gh_out = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "github",
    ]);
    assert_eq!(gh_out.status.code(), Some(1));
    let gh_str = String::from_utf8_lossy(&gh_out.stdout);
    let lines: Vec<&str> = gh_str.lines().collect();
    assert!(lines.len() >= 2, "{gh_str}");
    assert!(
        lines[0].starts_with("::error file=src/my dir/file#1.rs,line="),
        "{gh_str}"
    );
    assert!(
        lines
            .last()
            .unwrap()
            .starts_with("::notice title=rattle-summary::"),
        "{gh_str}"
    );
    for line in &lines {
        assert!(
            line.starts_with("::"),
            "broken multiline annotation: {line}"
        );
    }

    // 4) --strict catches private uncontracted fns
    let strict_out = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--strict",
        "--format",
        "json",
    ]);
    assert_eq!(strict_out.status.code(), Some(1));
    let strict_json: serde_json::Value =
        serde_json::from_slice(&strict_out.stdout).expect("valid strict json");
    let strict_diags = strict_json["diagnostics"].as_array().expect("diags");
    assert!(
        strict_diags
            .iter()
            .any(|d| d["item_id"].as_str().unwrap().contains("priv_missing")),
        "--strict must catch priv_missing: {strict_diags:?}"
    );

    // 5) Error exit code 2 paths: invalid --type-binding, missing --config, corrupt baseline JSON
    let bad_binding = run_cli(&[
        "proptest",
        "--root",
        root.to_str().unwrap(),
        "--type-binding",
        "BAD",
    ]);
    assert_eq!(bad_binding.status.code(), Some(2));

    let missing_cfg = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--config",
        root.join("nonexistent.toml").to_str().unwrap(),
    ]);
    assert_eq!(missing_cfg.status.code(), Some(2));

    let corrupt_base = root.join("corrupt-baseline.json");
    fs::write(&corrupt_base, "{not valid json").expect("write corrupt baseline");
    let bad_base = run_cli(&[
        "check",
        "--root",
        root.to_str().unwrap(),
        "--baseline",
        corrupt_base.to_str().unwrap(),
    ]);
    assert_eq!(bad_base.status.code(), Some(2));
}

#[test]
fn git_changed_since_subdir_and_spaced_filenames() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path();
    let app_dir = repo.join("crates/app");
    fs::create_dir_all(app_dir.join("src")).expect("mkdir app src");

    run_git(repo, &["init"]);

    fs::write(
        app_dir.join("Cargo.toml"),
        "[package]\nname = \"git-app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write Cargo.toml");
    fs::write(
        app_dir.join("src/lib.rs"),
        "#[requires(x > 0)]\npub fn ok_base(x: u32) -> u32 { x }\n\npub fn untouched_missing() {}\n",
    )
    .expect("write lib.rs");
    fs::write(
        app_dir.join("src/space file.rs"),
        "#[requires(x > 0)]\npub fn space_ok(x: u32) -> u32 { x }\n",
    )
    .expect("write space file.rs");
    fs::write(
        repo.join("other.rs"),
        "#[requires(x > 0)]\npub fn root_ok(x: u32) -> u32 { x }\n",
    )
    .expect("write other.rs");

    run_git(repo, &["add", "."]);
    run_git(repo, &["commit", "-m", "initial"]);

    // Modify spaced file, add untracked new_mod.rs inside crates/app, and modify unrelated root other.rs.
    fs::write(
        app_dir.join("src/space file.rs"),
        "#[requires(x > 0)]\npub fn space_ok(x: u32) -> u32 { x }\n\npub fn space_missing() {}\n",
    )
    .expect("modify space file.rs");
    fs::write(
        app_dir.join("src/new_mod.rs"),
        "pub fn new_mod_missing() {}\n",
    )
    .expect("write new_mod.rs");
    fs::write(repo.join("other.rs"), "pub fn root_other_missing() {}\n").expect("modify other.rs");

    let chk = run_cli(&[
        "check",
        "--root",
        app_dir.to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--format",
        "json",
    ]);
    assert_eq!(chk.status.code(), Some(1));
    let out: serde_json::Value =
        serde_json::from_slice(&chk.stdout).expect("valid changed-since json");
    let diags = out["diagnostics"].as_array().expect("diagnostics");

    assert!(
        diags.iter().any(|d| {
            d["file"] == "src/space file.rs"
                && d["item_id"].as_str().unwrap().contains("space_missing")
        }),
        "expected modified spaced file finding: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| {
            d["file"] == "src/new_mod.rs"
                && d["item_id"].as_str().unwrap().contains("new_mod_missing")
        }),
        "expected untracked new_mod.rs finding: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| {
            let file = d["file"].as_str().unwrap_or("");
            let id = d["item_id"].as_str().unwrap_or("");
            file.contains("other.rs")
                || id.contains("root_other_missing")
                || id.contains("untouched_missing")
        }),
        "untouched and out-of-root files must be ignored: {diags:?}"
    );
}
