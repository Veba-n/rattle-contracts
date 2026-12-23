[English](https://github.com/Veba-n/rattle-contracts/blob/main/README.md) · **Türkçe**

# `rattle-contracts`

[![CI](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml/badge.svg)](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml)
[![Kani Verification](https://github.com/Veba-n/rattle-contracts/actions/workflows/kani.yml/badge.svg)](https://github.com/Veba-n/rattle-contracts/actions/workflows/kani.yml)
[![crates.io](https://img.shields.io/crates/v/rattle-contracts.svg)](https://crates.io/crates/rattle-contracts)
[![docs.rs](https://docs.rs/rattle-contracts/badge.svg)](https://docs.rs/rattle-contracts)
[![MSRV libs 1.71+ | CLI 1.88+](https://img.shields.io/badge/MSRV-libs%201.71%2B%20%7C%20CLI%201.88%2B-blue.svg)](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md#lisans)

> **Bağımsız Topluluk Projesi:** Anthropic'in Rattle (`anthropics/rattle`) projesinden esinlenilmiştir. Anthropic ile herhangi bir bağı yoktur ve Anthropic tarafından onaylanmış resmi bir proje değildir.
>
> **Türkçe Dokümantasyon:** [Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md) · [DSL ve CLI Rehberi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md) · [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) · [Mimari Rehber](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/mimari.md)
>
> **English Docs:** [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) · [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) · [Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) · [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) · [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md)

Stabil Rust için tasarlanmış **Hibrit Design-by-Contract ve Biçimsel Doğrulama Köprüsü (Hybrid Design-by-Contract & Formal Verification Bridge)** (`v0.6.1`, kütüphaneler için **`1.71+`** Edition 2021, CLI için **`1.88+`** Edition 2024):

- **`rattle-core` (`#![no_std]`)**: Zorunlu `alloc` bağımlılığı olmadan `ContractViolation` telemetrisi, `custom-handler`, `audit-only` ve isteğe bağlı `log` / `tracing` / `defmt` / `portable-atomic` arka uçları.
- **`rattle-macros`**: `#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, `#[exempt]`, `loop_check!` makroları ve `kani` feature'ı ile Mod A `#[cfg(kani)]` indirgemesi (`kani::assume`, `kani::assert`, `kani::cover!("rattle_post_reachable")`).
- **`rattle-ir` ve `cargo-rattle-contracts`**: `ProofStatus` / `ProofInfo` içeren deterministik `contracts-manifest.json` (`schema_version = 1`), `ImplOnlyChanged` + `ProofStatusChanged` PR fark analizi, aşamalı geçiş için `rattle-baseline.json` (ratchet), SARIF `v2.1.0`, sınır haritaları, `proptest` / `kani` kod üretimi ve önbellekli `verify` çalıştırıcısı (`--require-proved`).

## Neyi Kanıtlar vs. Neyi Kanıtlamaz?

`rattle-contracts`, çalışma zamanı sözleşmelerini, statik politika denetimini ve sınırlı (bounded) biçimsel doğrulamayı birleştirir — gerçekte sunulmayan sınırsız bir statik kanıt iddiasında bulunmaz:

| Katman / Arka Uç | Durum | Neyi Kanıtlar / Denetler? | Neyi **Kanıtlamaz**? |
| :--- | :---: | :--- | :--- |
| **`debug` çalışma zamanı** (`runtime-checks-debug`) | `v0.3+` | Testlerde/geliştirme koşularında tetiklenen girdiler için `requires`, `ensures`, `invariant` ve `loop_invariant` denetler (`cfg!(debug_assertions)`). | Test edilmemiş girdiler için tam güvenliği; `--release` derlemelerinde devreden çıkar. |
| **`release` `runtime-checks`** | `v0.3+` | Üretim derlemelerinde sözleşmeleri zorunlu kılar (`custom-handler` / `audit-only` ile loglayabilir). | İhlallerin derleme zamanında imkansız olduğunu; çalışma zamanında ilgili yolun çalışmasına bağlıdır. |
| **`Kani` CBMC sınırlı model denetimi** (`kani` Mod A / `kani-contracts` Mod B + `verify`) | **`v0.5.0+`** | Açma sınırı (`--unwind`) içindeki **tüm** sembolik girdi ve yolları inceler (`proved` vs `bounded_proved`), `counterexample` bulur ve `kani::cover!` ile `vacuous` sözleşmeleri yakalar. Mod B (`kani-contracts`) `-Zfunction-contracts` (`(*result)`, `#[kani::modifies]` notuyla) üretir. | `--unwind` sınırını aşan sınırsız döngüleri (`bounded_proved` olarak ayrılır, `proved` sayılmaz), harici FFI/opak gövdeleri veya doğrulanmamış bağımlılıkları. |
| **`Creusot`** (`creusot` feature + `verify --backend creusot`) | **`v0.6.1+` (`examples/formal_core` üzerinde engelleyici CI ile doğrulandı: pozitif `proved=3`, mutant `counterexamples=1`)** | `#[cfg_attr(..., creusot::...)]` (`creusot-std` `v0.16.0`), struct'larda `impl Invariant` trait'i ve `result` / `old(...)` ile tümdengelimli Pearlite/Why3 kanıtları (`ProofStatus::Proved`, `backend: "creusot"`). | Desteklenen Pearlite alt kümesi dışındaki öğeleri (`skipped` işaretlenir). |
| **`Flux`** (`flux` feature + `verify --backend flux`) | **`v0.6.1+` (`examples/formal_core` üzerinde engelleyici CI ile doğrulandı: pozitif `proved=3`, mutant `counterexamples=1`)** | `old(...)` içermeyen skaler/dilim (scalar/slice) alt kümesi üzerinde `#[cfg_attr(..., flux::sig(...))]` inceltme tipi doğrulaması (sabit `nightly-2026-11-23`; `ProofStatus::Proved`, `backend: "flux"`). | `old(...)` kullanan veya desteklenmeyen tipli sözleşmeleri (`skipped` işaretlenir). |
| **`Verus`** (`verus` kod üretimi + `verify --backend verus`) | **`v0.6.1+` (`examples/formal_core` üzerinde engelleyici CI ile doğrulandı: pozitif `proved=3`, mutant `counterexamples=1`)** | `old(self).field` ile bağımsız `verus! { ... }` modülleri üretir ve sınırsız SMT kanıtı çalıştırır (`ProofStatus::Proved`, `backend: "verus"`, sabit `release/0.2026.12.20.7c69201`). | Desteklenmeyen/erişilemeyen gövdeleri `external_body` veya `admit()` eklemeden `skipped` işaretler. |
| **`rattle-lint` MIR→Z3** | `v0.7` (planlı) | Nightly `rattle-lint` içinde derleyiciyle bütünleşik MIR→Z3 statik çözücü geçişi. | Henüz mevcut değildir (mevcut `rattle-lint` yalnızca HIR işaretçilerini ve `#[spec_fn]` tip saflığını denetler). |

## Kurulum

```bash
cargo add rattle-contracts
cargo binstall cargo-rattle-contracts   # veya: cargo install cargo-rattle-contracts --locked
```

## 30 Saniyede Çalışan Örnek

`struct` veya `enum` üzerinde `#[invariant(expr)]` ile tip değişmezi tanımlanır; `impl` bloğu üzerine ise **argümansız** `#[invariant]` konur:

```rust
use rattle_contracts::prelude::*;

#[derive(Debug)]
#[invariant(self.balance <= self.credit_limit)]
pub struct Account {
    balance: u64,
    credit_limit: u64,
}

#[invariant]
impl Account {
    #[contract(
        requires(amount > 0, "amount must be positive"),
        ok_ensures(self.balance() == old(self.balance()) - amount),
        err_ensures(self.balance() == old(self.balance())),
    )]
    pub fn withdraw(&mut self, amount: u64) -> Result<(), &'static str> {
        if self.balance < amount {
            return Err("insufficient balance");
        }
        self.balance -= amount;
        Ok(())
    }

    #[exempt(reason = "pure field accessor guaranteed by type invariant")]
    pub fn balance(&self) -> u64 {
        self.balance
    }
}
```

Projede yapılandırma, denetim ve Kani kanıt kapısını çalıştırmak için:

```bash
cargo rattle-contracts init
cargo rattle-contracts check --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps
cargo rattle-contracts verify --root examples/bank_account --require-proved
```

## Çalışma Alanı Crate'leri

| Crate | Amaç | Yayın Durumu |
| :--- | :--- | :---: |
| [`rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-contracts) | Genel arayüz (`prelude::*`, feature flag'ler, `loop_check!`) | Yayında |
| [`rattle-core`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-core) | `#![no_std]` çalışma zamanı ilkelleri ve ihlal yöneticileri | Yayında |
| [`rattle-macros`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-macros) | Proc-macro DSL (`#[contract]`, `#[requires]`, `#[ensures]`, `kani` indirgemesi) | Yayında |
| [`rattle-ir`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-ir) | Kanonik manifest IR, `ProofStatus`, FNV-1a özetleme, sınır haritası, PR diff | Yayında |
| [`cargo-rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/cargo-rattle-contracts) | Stabil `syn` denetimi, ratchet, harita, `proptest`/`kani` üretimi ve `verify` | Yayında |
| [`rattle-lint`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-lint) | İzole nightly `rustc_private` HIR/Ty tamamlayıcı aracı | Yalnızca repo |

## CLI Alt Komutları

| Alt Komut | Amaç | Öne Çıkan Bayraklar |
| :--- | :--- | :--- |
| `init` | `rattle.toml`, `AGENTS.md` ve isteğe bağlı CI dosyası oluşturur | `--root`, `--with-ci`, `--force` |
| `check` | Kapsam, istisna hijyeni, saflık, totoloji, `#![opaque]` ve kanıt kapısı denetler | `--strict`, `--baseline`, `--changed-since`, `--format text\|json\|github\|sarif`, `--manifest`, `--manifest-in`, `--deny-unchecked-calls`, `--warn-io-gaps`, `--warn-opaque-entries`, `--require-proved`, `--allow-bounded` |
| `verify` | Sözleşmeler üzerinde Kani / Creusot / Flux / Verus çalıştırır, önbellekler ve manifest `ProofStatus` alanını günceller | `--backend kani\|creusot\|flux\|verus`, `--manifest`, `--unwind`, `--timeout-secs`, `--no-cache`, `--require-proved`, `--allow-bounded`, `--include-private`, `--arbitrary`, `--type-binding`, `--format text\|json\|github\|sarif`, `-o/--output` |
| `map` | Girdi/çıktı/sınır çağrı grafiğini üretir (`proof_status` & `proved_nodes` dahil) | `--format text\|mermaid\|dot\|json`, `-o/--output` |
| `baseline` | Aşamalı geçiş (ratchet) için `rattle-baseline.json` üretir veya daraltır | `--output`, `--update`, `--allow-growth` |
| `manifest` | Deterministik sıralanmış `contracts-manifest.json` üretir | `--strict`, `-o/--output` |
| `diff` | İki manifesti karşılaştırır (`ContractChanged` vs `ImplOnlyChanged` vs `ProofStatusChanged`) | `<old> <new>`, `--format md\|json`, `--fail-on-removed` |
| `proptest` | Sözleşmelerden çalıştırılabilir `proptest` testleri üretir | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `kani` | Sözleşmelerden `#[cfg(kani)]` kanıt koşumları (harness) üretir | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `verus` | Sözleşmelerden bağımsız `verus! { ... }` kanıt modülleri üretir | `--manifest`, `--crate-name`, `--include-private`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `doctor` | `rustc`, nightly/`rustc-dev`, `cargo-kani`, yapılandırma ve `proptest` durumunu yoklar | `--root` |

Çıkış kodları: `0` başarılı · `1` politika/kapsam/kanıt kapısı hatası veya `diff --fail-on-removed` bulgusu · `2` yapılandırma/ayrıştırma/çalışma zamanı veya baseline büyüme hatası. Tüm bayraklar için [DSL ve CLI Rehberi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md) belgesine bakın.

## Minimal `rattle.toml`

```toml
[policy]
default_scope = "pub" # "pub" | "pub_crate" | "all"
require_exempt_reason_min_len = 10
enforce_exempt_expiry = true
warn_tautology = true
deny_tautology = false
external_contract_attrs = [] # örn. ["contracts::requires", "kani::ensures"]

[ratchet]
baseline = "rattle-baseline.json"
allow_growth = false

[paths]
include = ["src/**/*.rs"] # çoklu crate workspace kökü için: ["crates/*/src/**/*.rs"]
exclude = ["target/**", "**/tests/**", "**/benches/**", "**/examples/**"]

[verify]
backend = "kani"
harness_path = "tests/rattle_kani.rs"
cache_path = "target/rattle-proof-cache.json"
timeout_secs = 120
require_proved = false
arbitrary = false
type_bindings = {} # örn. { T = "u32" }
```

## Biçimsel Doğrulama Köprüsü (`kani`, `verify`, `ProofStatus`)

`Cargo.toml` içinde `kani` feature'ını etkinleştirdiğinizde `rattle-macros` sözleşmeleri `#[cfg(kani)]` altında Mod A biçiminde indirger: `requires(...)` ifadeleri `kani::assume(...)` olur; `ensures(...)`, `invariant(...)` ve `loop_invariant(...)` ifadeleri `kani::assert(...)` olur; çıkışta ise ön koşulların erişilemez (vacuous) kalıp kalmadığını denetlemek için `kani::cover!(..., "rattle_post_reachable")` yayılır.

`cargo rattle-contracts verify` Kani koşumlarını çalıştırır, geçişli FNV-1a önbellek anahtarıyla kanıtları saklar, her öğenin `ProofStatus` değerini (`not_checked`, `proved`, `bounded_proved`, `counterexample`, `inconclusive`, `vacuous`, `skipped`) `contracts-manifest.json` içine yazar ve `--require-proved` kapısını uygular (CI'da [`.github/workflows/kani.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/kani.yml) ile zorunlu koşulur). Önceden üretilmiş bir manifesti `cargo rattle-contracts check --manifest-in target/proved.json --require-proved` ile doğrudan kapılayabilirsiniz (`bounded_proved` için `--allow-bounded` ekleyin).

## Kullanım Kalıpları

- **`#![no_std]` gömülü sistemler:** `default-features = false` ile `custom-handler` + `audit-only` kullanın. Yerel pointer atomiklerine (`target_has_atomic = "ptr"`) sahip olmayan `thumbv6m-none-eabi` gibi hedeflerde `portable-atomic` ekleyip `log` veya `defmt` (`1.81+`) seçin; `tracing` yerel pointer atomik gerektirir (ör. `thumbv7em-none-eabihf`).
- **`async fn` ve `unsafe fn`:** Kısaltılmış yaşam süreleri (`&str`, `Option<&T>`) ve genel `where` kısıtlarıyla birlikte `#[contract]` / `#[requires]` / `#[ensures]` içinde doğrudan desteklenir.
- **Workspace ratchet:** `include = ["crates/*/src/**/*.rs"]` ayarlayın, `cargo rattle-contracts baseline` çalıştırın ve PR'ları `check --baseline rattle-baseline.json --changed-since origin/main` ile kapılayın.
- **`contracts` crate geçişi:** Mevcut sözleşmeleri bozmadan aşamalı geçmek için `policy.external_contract_attrs` listesine `"contracts::requires"`, `"contracts::ensures"` ve `"contracts::invariant"` ekleyin.

Tüm senaryolar için kopyalanabilir reçeteler [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) ve [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) belgelerindedir.

### PR Sözleşme Farkı (`ImplOnlyChanged`, `ProofStatusChanged`) ve `proptest`

`cargo rattle-contracts diff`, yalnızca gövde değişikliklerini (`ImplOnlyChanged`) ve kanıt durumu geçişlerini (`ProofStatusChanged`) sözleşme değişikliklerinden ayırır:

```markdown
## Rattle Contract Diff

| Item | Location | Changes |
| :--- | :--- | :--- |
| `crate::Account::withdraw` | `src/lib.rs:19` | ImplOnlyChanged |
```

Çalıştırılabilir özellik tabanlı (property-based) testler üretmek için ([`examples/bank_account`](https://github.com/Veba-n/rattle-contracts/tree/main/examples/bank_account) örneğindeki gibi yapıcı destekli `&self` / `&mut self` metotlar dahil):

```bash
cargo rattle-contracts proptest --root examples/bank_account -o examples/bank_account/tests/rattle_proptests.rs
cargo test -p example-bank-account --tests
```

## Feature Flag'ler, MSRV, `docs.rs` ve Doğrulama Kapsamı

- **Varsayılanlar:** `default = ["std", "runtime-checks-debug"]`.
- **Kontrol anahtarları (öncelik sırasıyla):** `runtime-checks-off` (her zaman kapalı, en yüksek öncelik) > `runtime-checks` (her zaman açık) > `runtime-checks-debug` (`cfg!(debug_assertions)`).
- **Release derleme profilleri:**

| Profil / Feature | `cargo test` / Debug | `cargo build --release` | Önerilen Kullanım |
| :--- | :---: | :---: | :--- |
| `runtime-checks-debug` *(varsayılan)* | Etkin | Devre dışı | Release'te sıfır ek yük istenen genel kütüphane ve uygulamalar |
| `runtime-checks` | Etkin | **Etkin** | Üretimde sözleşme zorunluluğu gereken güvenlik-kritik sınırlar |
| `runtime-checks-off` | Devre dışı | Devre dışı | Sözleşmelerin yalnızca biçimsel kanıtlarla doğrulandığı durumlar |

- **`v0.6.1` güvenlik ve doğrulayıcı sıkılaştırmaları:** Config üzerinden gelen doğrulayıcı ikilileri için `--trust-config-bins` kapısı, çalışma alanı sınırlı yollar, `audit_no_proof_escapes` AST geçişi, zaman aşımında süreç-grubu sonlandırma, SHA-256 kanıt önbellek anahtarları ve `--jobs` paralel doğrulama.
- **İhlal yönetimi ve loglama:** `custom-handler`, `audit-only` (yalnızca üst seviye ikili dosyalarda/binary'lerde kullanın), `log`, `tracing`, `defmt` (`1.81+`), `portable-atomic`.
- **Biçimsel ve nightly köprüler:** `kani` (Mod A `#[cfg(kani)]` `kani::assume` / `kani::assert` / `kani::cover!` indirgemesi), `kani-contracts` (Mod B `-Zfunction-contracts`, `(*result)` ve `#[kani::modifies]`), `creusot`, `flux` (`#[allow(unknown_lints, unexpected_cfgs)]` ile `#[cfg_attr(...)]` yayar) ve `core-contracts` (`#![feature(contracts)]`, nightly).
- **MSRV ve hedefler:** Kütüphaneler (`rattle-core`, `rattle-ir`, `rattle-macros`, `rattle-contracts`) **`1.71+`** (Edition 2021; `defmt` `1.81+` ister). `cargo-rattle-contracts` CLI aracı **`1.88+`** (Edition 2024) ister. `core-contracts` ve `rattle-lint` **nightly** gerektirir. Linux, macOS ve Windows; `rustc` `1.71` / `1.81` / `1.88`; `thumbv6m-none-eabi`, `thumbv7em-none-eabihf` ve `wasm32-unknown-unknown` hedeflerinde doğrulanmıştır; **5 engelleyici CI / biçimsel doğrulama akışı** çalıştırılır: [`ci.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/ci.yml) (7/7), [`kani.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/kani.yml), [`creusot.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/creusot.yml), [`flux.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/flux.yml) ve [`verus.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/verus.yml).
- **`docs.rs`:** `["std", "runtime-checks-debug", "custom-handler", "log", "tracing", "defmt", "portable-atomic"]` feature'ları ile derlenir (`core-contracts` ve `runtime-checks-off` hariç tutulur).

## Türkçe ve İngilizce Dokümantasyon

| Türkçe Belge | İngilizce Karşılığı | İçerik |
| :--- | :--- | :--- |
| [Türkçe Ana Sayfa](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md) | [README.md](https://github.com/Veba-n/rattle-contracts/blob/main/README.md) | Kurulum, hibrit doğrulama tablosu, CLI özeti, `verify`/`ProofStatus`, feature/MSRV |
| [Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md) | [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) | Okuma sırası, rol bazlı rehber haritası |
| [DSL ve CLI Rehberi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md) | [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) | Öznitelikler, `kani` Mod A, `rattle.toml` (`[verify]`), `ProofStatus`, CLI bayrakları |
| [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) | [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) | Greenfield, ratchet, `#![no_std]`, `proptest`/`kani`/`verify`, CI/SARIF, SSS |
| [Mimari Rehber](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/mimari.md) | [Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) | Crate katmanları, macro & `#[cfg(kani)]` lowering, `rattle-ir`, kanıt önbelleği |
| — | [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) | `contracts 0.6.11` geçişi, `proptest`/`kani`, SARIF |

## Yapay Zeka Ajan Eklentisi (Antigravity & Claude Code)

Depo içinde hazır gelen [`rattle-contracts` eklentisini/skill'ini](https://github.com/Veba-n/rattle-contracts/tree/main/plugins/rattle-contracts) kurabilirsiniz:

```text
# Claude Code
/plugin marketplace add Veba-n/rattle-contracts
/plugin install rattle-contracts@rattle-contracts
```

```sh
# Antigravity (veya bağımsız Claude Code skill'i)
sh plugins/rattle-contracts/install.sh both
```

## Lisans

`MIT OR Apache-2.0` çift lisansı ile lisanslanmıştır. Bkz. [LICENSE-MIT](https://github.com/Veba-n/rattle-contracts/blob/main/LICENSE-MIT) ve [LICENSE-APACHE](https://github.com/Veba-n/rattle-contracts/blob/main/LICENSE-APACHE).
