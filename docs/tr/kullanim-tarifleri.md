[English Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) · [English Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) · [Türkçe Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md)

# Gerçek Dünya Kullanım Tarifleri

`rattle-contracts` (`v0.5.0`) sürümünü sıfırdan başlatılan kütüphanelerde, çoklu crate çalışma alanlarında, 50.000 satırlık eski kod tabanlarında, `#![no_std]` gömülü hedeflerde, `async`/`unsafe` kodlarda, `proptest` / `kani` / `verify` biçimsel doğrulamalarında ve GitHub Actions CI hatlarında doğrudan kopyalayıp uygulayabileceğiniz tarifler.

---

## 1. Sıfırdan (Greenfield) Edition 2021 Kütüphane Crate'i (`rustc 1.71+`)

Kütüphane crate'leri Edition 2021 ve `rustc 1.71+` MSRV hedefiyle sorunsuz çalışır:

```toml
# Cargo.toml
[package]
name = "bounded-ledger"
version = "0.1.0"
edition = "2021"
rust-version = "1.71"

[dependencies]
rattle-contracts = "0.5.0"
```

```rust
// src/lib.rs
use rattle_contracts::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
#[invariant(self.balance <= self.credit_limit)]
pub struct Account {
    balance: u64,
    credit_limit: u64,
}

#[invariant] // `impl` bloğunda argümansız `#[invariant]` kullanılır; `Account::check_invariant` çağrılır
impl Account {
    #[contract(
        requires(credit_limit > 0, "credit limit must be positive"),
        ok_ensures(ret.as_ref().unwrap().balance() == initial),
        err_ensures(initial > credit_limit),
    )]
    pub fn new(initial: u64, credit_limit: u64) -> Result<Self, &'static str> {
        if initial > credit_limit {
            return Err("initial balance exceeds credit limit");
        }
        Ok(Self { balance: initial, credit_limit })
    }

    #[contract(
        requires(amount > 0, "withdraw amount must be positive"),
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

---

## 2. Çoklu Crate Cargo Workspace'inde Ratchet Kurulumu

Workspace köklerinde genellikle kök `src/` dizini bulunmadığı için `rattle.toml` içinde `[paths].include` desenini güncellemeniz gerekir:

```toml
# Workspace kökündeki rattle.toml
[policy]
default_scope = "pub"
require_exempt_reason_min_len = 10

[ratchet]
baseline = "rattle-baseline.json"
allow_growth = false

[paths]
include = ["crates/*/src/**/*.rs"]
exclude = ["target/**", "**/tests/**", "**/benches/**", "**/examples/**"]
```

Ratchet iş akışı:

```bash
# 1. Mevcut sözleşmesiz public öğelerin anlık görüntüsünü bir kez alın
cargo rattle-contracts baseline

# 2. Denetim: baseline'dakiler uyarı verir; YENİ sözleşmesiz öğeler derhal hata (exit 1) üretir
cargo rattle-contracts check --baseline rattle-baseline.json

# 3. PR'larda yalnızca değişen Rust dosyalarını hızlıca denetleyin
cargo rattle-contracts check --baseline rattle-baseline.json --changed-since origin/main

# 4. PR incelemesinde manifest farkını çıkarın (sözleşme değişimi vs ImplOnlyChanged ayrımı)
cargo rattle-contracts manifest -o target/head-manifest.json
cargo rattle-contracts diff target/base-manifest.json target/head-manifest.json --format md --fail-on-removed

# 5. Ekip sözleşme ekledikçe baseline'ı küçültün (--allow-growth olmadan büyümeyi reddeder)
cargo rattle-contracts baseline --update
```

---

## 3. 50.000 Satırlık Eski Kod Tabanında Aşamalı Geçiş (Faz 0..4)

Büyük bir repoda tek seferde yüzlerce fonksiyona sözleşme eklemek PR'ları tıkar. Aşağıdaki 5 fazlı strateji ile mevcut kodu kırmadan ilerleyebilirsiniz:

- **Faz 0 — Envanter ve Sadece Gözlem:**
  1. `cargo rattle-contracts init` ile başlangıç `rattle.toml` dosyasını oluşturun (`default_scope = "pub"`).
  2. Çoklu crate varsa `include = ["crates/*/src/**/*.rs"]` ayarlayın.
  3. `cargo rattle-contracts map --format mermaid -o docs/boundary-map.mmd` ile mevcut modül sınırlarını görünür kılın.
  4. `cargo rattle-contracts baseline` çalıştırarak başlangıç `rattle-baseline.json` dosyasını repoya kaydedin.

- **Faz 1 — Ratchet ve PR Kapısı (Sıfır Geriye Gidiş):**
  1. CI'da `cargo rattle-contracts check --baseline rattle-baseline.json --changed-since origin/main` çalıştırın.
  2. Bu aşamada eski kodunuz derhal geçer; ancak yeni eklenen veya değiştirilen her `pub` fonksiyon sözleşme (veya gerekçeli `#[exempt]`) taşımak zorundadır.
  3. Üretim ortamında panik riski istemiyorsanız, yalnızca en üst ikili (`bin`) crate'in üretim profilinde `custom-handler` + `audit-only` + `log`/`tracing` ile gözlem modunda başlayın.

- **Faz 2 — `external_contract_attrs` ve Süreli `#[exempt]` Hijyeni:**
  1. Eski kodda `contracts` veya `kani` öznitelikleri varsa `policy.external_contract_attrs` listesine ekleyin.
  2. Geçici olarak muaf tutulan kritik olmayan fonksiyonlara `expires = "YYYY-MM-DD"` ve `owner = "ekip-adi"` içeren `#[exempt(...)]` ekleyin; `enforce_exempt_expiry = true` sayesinde borçlar unutulmaz.

- **Faz 3 — Güvenlik ve Alan Sınırlarının Sertleştirilmesi:**
  1. Kritik domain sınırlarını (ör. kripto, yetki, muhasebe) `#[opaque]` ile işaretleyin ve açık alan sızıntılarını (`opaque_field_leak`, `opaque_leak`) kapatın.
  2. CI'ya `--deny-unchecked-calls`, `--warn-io-gaps` ve `--warn-opaque-entries` bayraklarını ekleyin.
  3. Sözleşmeli çekirdek modüller için `proptest` (`cargo rattle-contracts proptest`) ve Kani sınırlı model denetimi (`cargo rattle-contracts verify --require-proved`) çalıştırın.

- **Faz 4 — Daraltma ve Sıkılaştırma:**
  1. Her sprint sonunda `cargo rattle-contracts baseline --update` ile çözülen eski borçları baseline'dan silin (`allow_growth = false`).
  2. Olgunlaşan crate'lerde `--strict` bayrağıyla `private` fonksiyonları da kapsama dahil edin veya `[policy].default_scope = "pub_crate"` düzeyine yükseltin.

---

## 4. Gömülü `#![no_std]` Hedefler (ve `wasm32`)

### Cortex-M0 / M0+ (`thumbv6m-none-eabi` — yerel pointer atomiği yok)

`thumbv6m-none-eabi` hedefinde yerel `target_has_atomic = "ptr"` desteği yoktur. Bu nedenle `custom-handler` ile birlikte mutlaka `portable-atomic` etkinleştirilmeli ve loglama için `log` veya `defmt` (`rustc 1.81+`) seçilmelidir (`tracing` burada derlenmez):

```toml
[dependencies]
rattle-contracts = { version = "0.5.0", default-features = false, features = [
  "runtime-checks",
  "audit-only",
  "custom-handler",
  "portable-atomic",
  "defmt", # veya "log"
] }
```

```rust
#![no_std]

use portable_atomic::{AtomicUsize, Ordering};
use rattle_contracts::prelude::*;
use rattle_contracts::{set_violation_handler, ContractViolation};

static VIOLATIONS: AtomicUsize = AtomicUsize::new(0);

#[exempt(reason = "global violation telemetry callback required by custom-handler")]
pub fn on_violation(_v: &ContractViolation<'_>) {
    VIOLATIONS.fetch_add(1, Ordering::Relaxed);
}

#[exempt(reason = "firmware startup hook registering contract violation handler")]
pub fn init_contracts() {
    set_violation_handler(on_violation);
}

#[contract(
    requires(raw <= 4095, "12-bit ADC sample out of range"),
    ensures(ret <= 3300),
)]
pub fn adc_to_millivolts(raw: u16) -> u16 {
    ((u32::from(raw) * 3300) / 4095) as u16
}
```

### Cortex-M4F / M7 (`thumbv7em-none-eabihf` — yerel pointer atomiği var)

Yerel `target_has_atomic = "ptr"` desteğine sahip hedeflerde `custom-handler` için `portable-atomic` gerekmez ve istenirse `tracing` kullanılabilir:

```toml
[dependencies]
rattle-contracts = { version = "0.5.0", default-features = false, features = [
  "runtime-checks-debug",
  "custom-handler",
  "tracing",
] }
```

### `wasm32` Hedefleri

`wasm32-unknown-unknown` ve benzeri WebAssembly hedeflerinde `default-features = false` ile `#![no_std]` veya `std` yapılandırması kullanılabilir; ihlalleri JS/host tarafına yönlendirmek için `custom-handler` + `audit-only` birleşimi idealdir.

---

## 5. `async fn`, `unsafe fn`, Kısaltılmış Yaşam Süreleri, `where` ve `#[opaque]`

Aşağıdaki kalıpların tamamı Edition 2021 (`1.71+`) ve Edition 2024 üzerinde doğrudan derlenir:

```rust
use rattle_contracts::prelude::*;

#[derive(Debug)]
#[invariant(self.items.len() <= self.cap)]
pub struct BoundedVec<T>
where
    T: Clone,
{
    items: Vec<T>,
    cap: usize,
}

#[invariant]
impl<T> BoundedVec<T>
where
    T: Clone,
{
    #[requires(cap > 0)]
    #[ensures(ret.cap == cap)]
    pub fn with_capacity(cap: usize) -> Self {
        Self { items: Vec::with_capacity(cap), cap }
    }

    // Kısaltılmış referans yaşam süreleri (`&str`, `Option<&T>`) makro sarmalayıcısı tarafından korunur.
    #[requires(idx < self.items.len())]
    #[ensures(ret.is_some())]
    pub fn get_checked(&self, idx: usize) -> Option<&T> {
        self.items.get(idx)
    }
}

#[contract(
    requires(!input.is_empty()),
    ensures(ret.len() == input.len()),
)]
pub async fn normalize_async(input: &str) -> String {
    input.to_ascii_lowercase()
}

/// # Safety
/// `ptr` must be non-null and aligned for reads of `u32`.
#[contract(
    requires(!ptr.is_null(), "raw pointer must be non-null"),
    ensures(ret >= 0),
)]
pub unsafe fn read_nonnull_u32(ptr: *const u32) -> u64 {
    u64::from(unsafe { *ptr })
}

#[opaque]
pub mod vault_boundary {
    use rattle_contracts::prelude::*;

    #[opaque]
    pub struct SealedKey {
        bytes: [u8; 32], // private: `#[opaque] pub struct` üzerindeki `pub` alanlar `check` hatası verir
    }

    #[requires(seed != 0)]
    #[ensures(ret.bytes[0] == seed)]
    pub fn derive(seed: u8) -> SealedKey {
        let mut bytes = [0u8; 32];
        bytes[0] = seed;
        SealedKey { bytes }
    }
}
```

---

## 6. `proptest` ve `kani` İş Akışları

`Cargo.toml` dosyanıza `proptest` (ve `--arbitrary` kullanacaksanız `arbitrary`) ekleyin:

```toml
[dev-dependencies]
proptest = "1"
arbitrary = { version = "1", features = ["derive"] } # yalnızca `--arbitrary` ile gereklidir
```

```bash
# Çalıştırılabilir özellik testleri üretir (yapıcı destekli &self / &mut self metotlar dahil)
cargo rattle-contracts proptest -o tests/rattle_proptest.rs
cargo test --tests

# Genel (generic) işlevler ve `arbitrary::Arbitrary` uygulayan özel türler için
cargo rattle-contracts proptest --arbitrary --type-binding T=u32 -o tests/rattle_proptest_generic.rs

# #[cfg(kani)] kanıt koşumları üretir
cargo rattle-contracts kani --arbitrary --type-binding T=u32 -o tests/rattle_kani.rs
cargo kani

# Uçtan uca önbellekli biçimsel doğrulama + kanıt kapısı (v0.5.0)
cargo rattle-contracts verify \
  --root examples/bank_account \
  --require-proved \
  --manifest target/bank-account-proved.json \
  --format text

# Mevcut manifesti check içinde kapılayın (--unwind gerekiyorsa --allow-bounded ekleyin)
cargo rattle-contracts check \
  --root examples/bank_account \
  --manifest-in target/bank-account-proved.json \
  --require-proved
```

Sözleşmeli işlevlerin içinde Mod A `#[cfg(kani)]` indirgemesini (`requires` için `kani::assume`, `ensures`/`invariant` için `kani::assert` ve `kani::cover!("rattle_post_reachable")`) açmak için `Cargo.toml` içinde `kani` feature'ını tanımlayın:

```toml
[features]
kani = ["rattle-contracts/kani"]
```

Varsayılan doğrulama ayarlarını `rattle.toml` içinde sabitleyin:

```toml
[verify]
backend = "kani"
harness_path = "tests/rattle_kani.rs"
cache_path = "target/rattle-proof-cache.json"
unwind = 16
timeout_secs = 120
require_proved = false
```

**Üretilen testler için kritik ipuçları:**
- **`usize` bellek taşması (OOM) uyarısı:** Bir yapıcı veya fonksiyon `Vec::with_capacity(cap)` gibi bir bellek ayırmada `cap: usize` / `len: usize` alıyorsa, sözleşmede mutlaka üst sınır verin (`#[requires(cap > 0 && cap <= 4096)]`). Aksi halde `proptest` veya `kani` `usize::MAX` üretebilir ve süreç OOM ile sonlanabilir.
- **Özel alanlar için erişimci (accessor) kalıbı:** `tests/` altında üretilen dış entegrasyon testlerinin derlenebilmesi için `ensures(...)` içinde özel alan (`self.balance`) yerine `#[exempt(reason = "pure field accessor guaranteed by type invariant")] pub fn balance(&self) -> u64` metodunu kullanın.
- **Atlanan öğeler (`// SKIPPED ...`):** `async fn`, `unsafe fn` ve ilgili türünde `new` / `with_capacity` / `default` gibi açık bir yapıcı bulunamayan `&self`/`&mut self` metotları bozuk kod üretmek yerine açıklayıcı `// SKIPPED ...` yorumuyla atlanır.

---

## 7. GitHub Actions CI + SARIF `v2.1.0` Code Scanning

```yaml
name: Rattle Contracts

on:
  pull_request:
  push:
    branches: [main]

permissions:
  security-events: write
  contents: read

jobs:
  contracts:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo install cargo-rattle-contracts --locked
      - name: Enforce contracts & emit SARIF 2.1.0 (%SRCROOT%)
        run: |
          cargo rattle-contracts check \
            --baseline rattle-baseline.json \
            --deny-unchecked-calls \
            --warn-opaque-entries \
            --warn-io-gaps \
            --format sarif > target/rattle.sarif
        continue-on-error: true
      - uses: github/codeql-action/upload-sarif@v3
        with:
          sarif_file: target/rattle.sarif
      - name: Enforce hard exit gate
        run: cargo rattle-contracts check --baseline rattle-baseline.json --format github
```

---

## 8. `contracts` (`0.6.11`) Crate'inden Geçiş

`rattle-contracts`, `contracts` crate'ine yakın ergonomi sunarken stabil statik denetim, ratchet baseline ve `#![no_std]` desteği ekler:

| `contracts` (`0.6.11`) | `rattle-contracts` (`0.5.0`) | Notlar |
| :--- | :--- | :--- |
| `#[requires(x > 0)]` | `#[requires(x > 0)]` | İsteğe bağlı mesaj destekli: `#[requires(x > 0, "positive")]` |
| `#[ensures(ret > x)]` | `#[ensures(ret > x)]` | Dönüş değeri `ret` olarak bağlanır |
| `#[invariant(self.n > 0)]` | `#[invariant(self.n > 0)]` | `struct`/`enum` üstüne ifade, `impl` üstüne argümansız `#[invariant]` konur |
| `#[debug_requires(...)]` | `runtime-checks-debug` feature'ı | Varsayılan feature'dır; işlev bazlı için `#[cfg_attr(debug_assertions, requires(...))]` |
| `#[test_requires(...)]` | `#[cfg_attr(test, requires(...))]` | `cargo-rattle-contracts` `cfg_attr` iç yan tümcelerini tarar |
| `a -> b` / `implies` | `a => b` veya `implies(a, b)` | Kısa devre `(!(a) \|\| (b))` indirgemesi |
| Yok | `ok_ensures`, `err_ensures`, `some_ensures`, `none_ensures` | `#[contract(...)]` içinde `Result`/`Option` varyant şekeri |
| Yok | `rattle-baseline.json` + `external_contract_attrs` | Dosyaları tek seferde değiştirmeden aşamalı geçiş |

Kademeli geçiş sırasında `rattle.toml` dosyanıza ekleyin:

```toml
[policy]
external_contract_attrs = [
  "contracts::requires",
  "contracts::ensures",
  "contracts::invariant",
]
```

---

## 9. Özel `ViolationHandler` Tasarımı

Kütüphanelerde `audit-only` etkinleştirmek yerine `custom-handler` ile süreç genelinde lock-free bir ihlal geri çağrısı kaydetmek daha güvenlidir:

```rust
use rattle_contracts::{
    clear_violation_handler, set_violation_handler, ContractViolation,
};

#[rattle_contracts::exempt(reason = "central telemetry sink for contract violations")]
fn telemetry_handler(v: &ContractViolation<'_>) {
    // İhlali metrik/log hattına gönderin (özel handler çağrıldığında varsayılan panic atlanır)
    eprintln!(
        "contract violation [{}] in {} ({}:{}): {}",
        v.kind.as_str(),
        v.function,
        v.file,
        v.line,
        v.expression,
    );
}

#[rattle_contracts::exempt(reason = "process startup hook for violation handler")]
pub fn install_telemetry() {
    set_violation_handler(telemetry_handler);
}

#[rattle_contracts::exempt(reason = "test teardown hook restoring panic behavior")]
pub fn uninstall_telemetry() {
    clear_violation_handler();
}
```

- `set_violation_handler` kaydedildiğinde `handle_violation` önce bu handler'ı çağırır ve doğrudan döner (`panic!` atmaz).
- `clear_violation_handler` çağrıldığında işaretçi sıfırlanır ve varsayılan davranışa (loglama + `audit-only` yoksa `panic!`) dönülür.

---

## 10. Windows ve macOS İpuçları

- **Kurulum hızı:** Windows ve macOS'ta derleme süresi yerine hazır ikili dosya için `cargo binstall cargo-rattle-contracts` kullanabilirsiniz (aksi halde `cargo install cargo-rattle-contracts --locked` Rust `1.88+` gerektirir).
- **Yol ayırıcıları ve SARIF:** Windows ters eğik çizgileri (`\`), `sarif` çıktısında `%SRCROOT%` göreli URI'leri üretilirken otomatik olarak `/` biçimine normalize edilir ve yüzde-kodlanır (`percent_encode_sarif_uri`).
- **`--changed-since` ve boşluklu yollar:** `cargo rattle-contracts check --changed-since origin/main`, `git -C <root> -c core.quotepath=false` ve `--end-of-options` kullanarak boşluk içeren dosya yollarında ve macOS/Windows git yapılandırmalarında tutarlı çalışır.
- **Dosya sınırları:** Tarayıcı en fazla `16 MiB` Rust kaynak dosyası ve `64 MiB` JSON dosyası okur; aygıt/FIFO gibi düzenli olmayan dosyaları reddeder.

---

## 11. Sık Sorulan Sorular ve Sorun Giderme (SSS)

**`impl` bloğundaki `#[invariant]` "takes no arguments" derleme hatası veriyor**
: `#[invariant(expr)]` ifadesini `struct` veya `enum` tanımının üzerine yazın. `impl` bloğu üzerinde yalnızca argümansız `#[invariant]` kullanılmalıdır.

**Bir bağımlılıkta `runtime-checks-off` açınca tüm workspace'te kontroller kapandı**
: Cargo workspace genelinde feature'ları birleştirir (feature unification). `runtime-checks-off` ve `audit-only` feature'larını hiçbir zaman kütüphane `[dependencies]` bölümüne koymayın; yalnızca en üst seviye ikili (`bin`) derleme profillerinde etkinleştirin. Paylaşılan kütüphanelerde `custom-handler` tercih edin.

**`core-contracts` veya `rattle-lint` stabil `rustc` üzerinde hata veriyor**
: Hem `core-contracts` feature'ı (`#![feature(contracts)]`) hem de `crates/rattle-lint` (`rustc_private`) nightly araç zinciri gerektirir (`rustup toolchain install nightly --component rustc-dev`). Ortamınızı kontrol etmek için `cargo rattle-contracts doctor` çalıştırın.

**`tracing` veya `custom-handler`, `thumbv6m-none-eabi` üzerinde derlenmiyor**
: Cortex-M0 (`thumbv6m-none-eabi`) yerel pointer CAS atomiklerine (`target_has_atomic = "ptr"`) sahip değildir. `"custom-handler"` ile birlikte `"portable-atomic"` açın ve `"tracing"` yerine `"log"` veya `"defmt"` (`rustc 1.81+`) kullanın (`"tracing"` yalnızca `thumbv7em-none-eabihf` gibi yerel pointer atomiği olan hedeflerde çalışır).

**`cargo rattle-contracts check` çıktısı `0 items checked` diyor**
: Varsayılan `[paths].include` değeri `["src/**/*.rs"]` şeklindedir. Çoklu crate workspace kökünde `rattle.toml` içine `include = ["crates/*/src/**/*.rs"]` ekleyin veya `--root crates/ilgili-crate` verin.

**`rattle-baseline.json` mevcut olmasına rağmen `check` eski fonksiyonlarda hata veriyor**
: Ratchet modu her çağrıda açıkça seçilir: `cargo rattle-contracts check --baseline rattle-baseline.json` komutunu kullanın. `--baseline` verilmezse CLI `stderr` üzerinden `note:` hatırlatması yazar ve tüm `missing_contract` bulgularını hata sayar.
