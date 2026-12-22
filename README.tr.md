[English](https://github.com/Veba-n/rattle-contracts/blob/main/README.md) · **Türkçe**

# `rattle-contracts`

[![CI](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml/badge.svg)](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rattle-contracts.svg)](https://crates.io/crates/rattle-contracts)
[![docs.rs](https://docs.rs/rattle-contracts/badge.svg)](https://docs.rs/rattle-contracts)
[![MSRV libs 1.71+ | CLI 1.88+](https://img.shields.io/badge/MSRV-libs%201.71%2B%20%7C%20CLI%201.88%2B-blue.svg)](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#lisans)

> **Bağımsız Topluluk Projesi:** Anthropic'in Rattle (`anthropics/rattle`) projesinden esinlenilmiştir. Anthropic ile herhangi bir bağı yoktur ve Anthropic tarafından onaylanmış resmi bir proje değildir.
>
> **Türkçe Dokümantasyon:** [Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md) · [DSL ve CLI Rehberi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md) · [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) · [Mimari Rehber](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/mimari.md)
>
> **English Docs:** [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) · [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) · [Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) · [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) · [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md)

Stabil Rust için tasarlanmış **Design-by-Contract (Sözleşmeye Dayalı Tasarım)** çalışma alanı (`v0.4.1`, kütüphaneler için **`1.71+`** Edition 2021, CLI için **`1.88+`** Edition 2024):

- **`rattle-core` (`#![no_std]`)**: Zorunlu `alloc` bağımlılığı olmadan `ContractViolation` telemetrisi, `custom-handler`, `audit-only` ve isteğe bağlı `log` / `tracing` / `defmt` / `portable-atomic` arka uçları.
- **`rattle-macros`**: `#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, `#[exempt]` ve `loop_check!` makroları.
- **`rattle-ir` ve `cargo-rattle-contracts`**: Deterministik `contracts-manifest.json` (`schema_version = 1`), `ImplOnlyChanged` PR fark analizi, aşamalı geçiş için `rattle-baseline.json` (ratchet), SARIF `v2.1.0`, sınır haritaları (boundary map) ve `proptest` / `kani` kod üretimi.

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

Projede yapılandırma ve denetim başlatmak için:

```bash
cargo rattle-contracts init
cargo rattle-contracts check --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps
```

## Çalışma Alanı Crate'leri

| Crate | Amaç | Yayın Durumu |
| :--- | :--- | :---: |
| [`rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-contracts) | Genel arayüz (`prelude::*`, feature flag'ler, `loop_check!`) | Yayında |
| [`rattle-core`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-core) | `#![no_std]` çalışma zamanı ilkelleri ve ihlal yöneticileri | Yayında |
| [`rattle-macros`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-macros) | Proc-macro DSL (`#[contract]`, `#[requires]`, `#[ensures]`, ...) | Yayında |
| [`rattle-ir`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-ir) | Kanonik manifest IR, FNV-1a özetleme, sınır haritası, PR diff | Yayında |
| [`cargo-rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/cargo-rattle-contracts) | Stabil `syn` denetimi, ratchet, harita, `proptest`/`kani` CLI | Yayında |
| [`rattle-lint`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-lint) | İzole nightly `rustc_private` HIR/Ty tamamlayıcı aracı | Yalnızca repo |

## CLI Alt Komutları

| Alt Komut | Amaç | Öne Çıkan Bayraklar |
| :--- | :--- | :--- |
| `init` | `rattle.toml`, `AGENTS.md` ve isteğe bağlı CI dosyası oluşturur | `--root`, `--with-ci`, `--force` |
| `check` | Kapsam, istisna hijyeni, saflık, totoloji ve `#![opaque]` kurallarını denetler | `--strict`, `--baseline`, `--changed-since`, `--format text\|json\|github\|sarif`, `--manifest`, `--deny-unchecked-calls`, `--warn-io-gaps`, `--warn-opaque-entries` |
| `map` | Girdi/çıktı/sınır çağrı grafiğini üretir | `--format text\|mermaid\|dot\|json`, `-o/--output` |
| `baseline` | Aşamalı geçiş (ratchet) için `rattle-baseline.json` üretir veya daraltır | `--output`, `--update`, `--allow-growth` |
| `manifest` | Deterministik sıralanmış `contracts-manifest.json` üretir | `--strict`, `-o/--output` |
| `diff` | İki manifesti karşılaştırır (`ContractChanged` vs `ImplOnlyChanged`) | `<old> <new>`, `--format md\|json`, `--fail-on-removed` |
| `proptest` | Sözleşmelerden çalıştırılabilir `proptest` testleri üretir | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `kani` | Sözleşmelerden `#[cfg(kani)]` kanıt koşumları (harness) üretir | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `doctor` | `rustc`, nightly/`rustc-dev`, `cargo-kani`, yapılandırma ve `proptest` durumunu yoklar | `--root` |

Çıkış kodları: `0` başarılı · `1` politika/kapsam hatası veya `diff --fail-on-removed` bulgusu · `2` yapılandırma/ayrıştırma/çalışma zamanı veya baseline büyüme hatası. Tüm bayraklar için [DSL ve CLI Rehberi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md) belgesine bakın.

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
```

## Kullanım Kalıpları

- **`#![no_std]` gömülü sistemler:** `default-features = false` ile `custom-handler` + `audit-only` kullanın. Yerel pointer atomiklerine (`target_has_atomic = "ptr"`) sahip olmayan `thumbv6m-none-eabi` gibi hedeflerde `portable-atomic` ekleyip `log` veya `defmt` (`1.81+`) seçin; `tracing` yerel pointer atomik gerektirir (ör. `thumbv7em-none-eabihf`).
- **`async fn` ve `unsafe fn`:** Kısaltılmış yaşam süreleri (`&str`, `Option<&T>`) ve genel `where` kısıtlarıyla birlikte `#[contract]` / `#[requires]` / `#[ensures]` içinde doğrudan desteklenir.
- **Workspace ratchet:** `include = ["crates/*/src/**/*.rs"]` ayarlayın, `cargo rattle-contracts baseline` çalıştırın ve PR'ları `check --baseline rattle-baseline.json --changed-since origin/main` ile kapılayın.
- **`contracts` crate geçişi:** Mevcut sözleşmeleri bozmadan aşamalı geçmek için `policy.external_contract_attrs` listesine `"contracts::requires"`, `"contracts::ensures"` ve `"contracts::invariant"` ekleyin.

Tüm senaryolar için kopyalanabilir reçeteler [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) ve [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) belgelerindedir.

### PR Sözleşme Farkı (`ImplOnlyChanged`) ve `proptest`

`cargo rattle-contracts diff`, yalnızca gövde değişikliklerini (`ImplOnlyChanged`) sözleşme değişikliklerinden ayırır:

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
- **İhlal yönetimi ve loglama:** `custom-handler`, `audit-only` (yalnızca üst seviye ikili dosyalarda/binary'lerde kullanın), `log`, `tracing`, `defmt` (`1.81+`), `portable-atomic`.
- **Nightly köprüsü:** `core-contracts` (`#![feature(contracts)]`).
- **MSRV:** Kütüphaneler (`rattle-core`, `rattle-ir`, `rattle-macros`, `rattle-contracts`) **`1.71+`** (Edition 2021; `defmt` `1.81+` ister). `cargo-rattle-contracts` CLI aracı **`1.88+`** (Edition 2024) ister. `core-contracts` ve `rattle-lint` **nightly** gerektirir.
- **`docs.rs`:** `["std", "runtime-checks-debug", "custom-handler", "log", "tracing", "defmt", "portable-atomic"]` feature'ları ile derlenir (`core-contracts` ve `runtime-checks-off` hariç tutulur).
- **Doğrulama kapsamı (`v0.4.1`):** 97 workspace testi + 17 UI derleme-hatası (`compile-fail`) senaryosu + 13 çalıştırılabilir doctest + `real_world_compat` (6/6) + `example-bank-account` `proptest` (3/3); Linux, macOS ve Windows; `rustc` `1.71` / `1.81` / `1.88`; `thumbv6m-none-eabi`, `thumbv7em-none-eabihf` ve `wasm32` hedeflerinde doğrulanmıştır.

## Türkçe ve İngilizce Dokümantasyon

| Türkçe Belge | İngilizce Karşılığı | İçerik |
| :--- | :--- | :--- |
| [Türkçe Ana Sayfa](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md) | [README.md](https://github.com/Veba-n/rattle-contracts/blob/main/README.md) | Kurulum, 30 saniyelik örnek, CLI özeti, feature/MSRV |
| [Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md) | [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) | Okuma sırası, rol bazlı rehber haritası |
| [DSL ve CLI Rehberi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md) | [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) | Öznitelikler, operatörler, saflık kuralları, `rattle.toml`, CLI |
| [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) | [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) | Greenfield, ratchet, `#![no_std]`, CI/SARIF, SSS |
| [Mimari Rehber](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/mimari.md) | [Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) | Crate katmanları, macro lowering, `rattle-ir`, güvenlik sınırları |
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

`MIT OR Apache-2.0` çift lisansı ile lisanslanmıştır.
