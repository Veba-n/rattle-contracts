[English Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) · [Türkçe Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md)

# İç Mimari ve Teknik Tasarım (`v0.6.2`)

Bu belge, `rattle-contracts` çalışma alanının 6 crate'li katmanlı mimarisini, proc-macro ve Mod A `#[cfg(kani)]` kod indirgeme (lowering) mekanizmasını, çalışma zamanı ihlal hattını, `rattle-ir` deterministik ara gösterimini (`ProofStatus`, FNV-1a, `diff`, `BoundaryMap`), `proptest`/`kani` kod üretimini, geçişli kanıt önbellekli `verify` boru hattını, güvenlik sınırlarını ve nightly `rattle-lint` HIR/Ty tamamlayıcısını ayrıntılandırır.

---

## 1. 6 Crate Katmanı ve Bağımlılık Topolojisi

```mermaid
flowchart TD
    User["Kullanici Kodu (#![no_std] veya std)"] --> Facade["rattle-contracts (Ed.2021, 1.71+)"]
    Facade --> Core["rattle-core (#![no_std], Ed.2021, 1.71+)"]
    Facade --> Macros["rattle-macros (proc-macro, Ed.2021, 1.71+)"]
    Macros -. "uretilen kod cagirir" .-> Core

    CLI["cargo-rattle-contracts (CLI, Ed.2024, 1.88+)"] --> IR["rattle-ir (Kanonik IR, Ed.2021, 1.71+)"]
    CLI -->|"syn AST tarama"| User
    CLI -->|"manifest / diff / map"| IR
    CLI -->|"proptest / kani uretimi"| Tests["Uretilen Test ve Proof Dosyalari"]

    Lint["rattle-lint (nightly rustc_private, repo-only)"] -->|"HIR/Ty + __RATTLE_MARKER_*"| User
```

| Crate | Edition & MSRV | Sorumluluk |
| :--- | :---: | :--- |
| `rattle-core` | `2021` / `1.71+` | `#![no_std]` çalışma zamanı ilkelleri: `CHECKS_ENABLED`, `ContractViolation<'_>`, `handle_violation`, `OldCapture`, `__rattle_call_once`, `Invariant`, `MaybeInvariantCheck`, `implies`. |
| `rattle-macros` | `2021` / `1.71+` | DSL ayrıştırma ve AST dönüştürme: `#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, `#[exempt]`. |
| `rattle-contracts` | `2021` / `1.71+` | Genel API ve feature yönlendirme cephesi (`prelude::*`, `loop_check!`, `docs.rs` varsayılan feature matrisi). |
| `rattle-ir` | `2021` / `1.71+` | `ContractManifest`, `ManifestDiff`, `BoundaryMap` (`schema_version = 1`), deterministik sıralama ve `fnv1a_hex` özetleme. |
| `cargo-rattle-contracts` | `2024` / `1.88+` | Stabil `syn` kaynak taraması, `rattle-baseline.json`, sınır haritası, PR diff, SARIF `2.1.0` raporlama, `proptest`/`kani` kod üretimi ve `doctor`. |
| `rattle-lint` | `2024` / Nightly | İsteğe bağlı `RUSTC_WORKSPACE_WRAPPER`; `rustc_hir` ve `TyCtxt` üzerinden makro-sonrası saflık ve kapsam doğrulaması. |

---

## 2. Proc-Macro İndirgeme (Lowering) Mekanizması

### Öznitelik Birleştirme (`coalesce_fn_attrs`)

Bir işlev üzerinde birden fazla `#[requires]`, `#[ensures]`, `#[invariant]` veya `#[contract]` özniteliği bulunduğunda, `lower.rs` içindeki `coalesce_fn_attrs` bunları tek bir `ParsedContracts` yapısında toplar. `rattle_attr_name` yalnızca yalın adları değil, `rattle_contracts::*`, `rattle_macros::*` ve `rattle_contracts::prelude::*` nitelikli yollarını da tanır. `#[exempt]` özniteliği ise statik tarayıcı ve `rattle-lint` tarafından görülebilmesi için korunur.

### `OldCapture` ile `Copy` / `Clone` Autoref Uzmanlaşması

`old(expr)` ifadesi `rattle-core` içindeki `OldCapture<'a, T>` sarmalayıcısına ve iki özelliğe (`CopyCapture` ve `CloneCapture`) indirgenir:

- `impl<T: Copy> CopyCapture<T> for &OldCapture<'_, T>` — `&OldCapture(&expr)` üzerinde metot çözümleme önceliği sayesinde `T: Copy` türlerde `.clone()` çağrısı olmadan doğrudan `*self.0` ile bit düzeyinde kopya alır.
- `impl<T: Clone> CloneCapture<T> for OldCapture<'_, T>` — `Copy` olmayan ancak `Clone` olan türlerde Rust autoref geri dönüşüyle bu impl seçilir ve `self.0.clone()` çağrılır.
- **Sıfır maliyetli devre dışı bırakma:** `old(...)` içeren işlevlerde yakalama bloğu `if CHECKS_ENABLED { ... Some(...) } else { (None, ...) }` şeklinde sarılır; `runtime-checks-off` etkinse derleyici `CHECKS_ENABLED = false` sabiti üzerinden `old(...)` değerlendirmesini ve `.clone()` çağrılarını tamamen eler.

### `__rattle_call_once` ve Kısaltılmış Yaşam Süreleri (`'_`)

Sözleşmeli senkron işlevlerin gövdesi şu yardımcı üzerinden çağrılır:

```rust
pub fn __rattle_call_once<R, F: FnOnce() -> R>(f: F) -> R {
    f()
}
```

Gövdeyi doğrudan bir closure içinde çağırmak yerine `__rattle_call_once(|| -> ReturnType { ... })` kullanılmasının iki temel nedeni vardır:

1. **Erken `return` yakalama:** İşlev gövdesi içindeki erken `return` ifadeleri yalnızca closure'dan döner; böylece çıkış `#[ensures]` ve `#[invariant]` kontrolleri her çıkış yolunda garanti altına alınır.
2. **`&mut self -> &mut T` ve kısaltılmış yaşam süreleri:** `fill_elided_lifetimes`, dönüş tipindeki açık olmayan referans yaşam sürelerini (`&str`, `Option<&T>`) `'_` ile doldurarak Edition 2021 closure dönüş tipi çıkarsamasının ödünç alma (reborrow) bağlamını korumasını sağlar (`impl Trait` dönüşlerinde ise closure dönüş tipi açıklaması atlanır).

### `async fn`, `unsafe fn` ve `core-contracts` İstisnası

- **`async fn`:** Closure sarmalayıcısı yerine `async { ... }.await` bloğu kullanılır; böylece `ret` bağlaması `impl Future` yerine `.await` edilmiş somut `Output` değerini tutar.
- **`unsafe fn`:** `sig.unsafety.is_some()` olduğunda closure veya `async` bloğu içinde `#[allow(unused_unsafe)] unsafe { ... }` korunur; böylece Edition 2021'de `E0133` hatası oluşmaz.
- **`core-contracts` ve Mod A `kani` köprüleri:**
  - `core-contracts` feature'ı etkinken `#[::core::contracts::requires]` ve `#[::core::contracts::ensures]` kancaları üretilir (`async fn` durumlarında `ret` `impl Future` olacağı için `#[::core::contracts::ensures]` üretilmez).
  - `kani` feature'ı etkinken `lower.rs` Mod A `#[cfg(kani)]` enstrümantasyonunu yayar (`#[cfg(not(kani))]` çalışma zamanı yolunu korur): `requires` ve giriş `invariant` kontrolleri `::kani::assume(...)` olur; `ensures`, `*_ensures`, çıkış `invariant` ve `#[loop_invariant]` kontrolleri `::kani::assert(...)` olur; çıkışta ise boşuna kanıtı (`ProofStatus::Vacuous`) yakalamak için `::kani::cover!(true, "rattle_post_reachable")` erişilebilirlik sondası eklenir.

### `impl` Bloğunda `#[invariant]` ve Yapıcı Desteği

- `struct`/`enum` üzerindeki `#[invariant(expr)]` öznitelikleri birleşerek `impl Invariant for Type` üretir.
- `impl` bloğundaki argümansız `#[invariant]` her metodu inceler:
  - `const fn` ve `#[exempt(...)]` metotlar atlanır.
  - `&self` ve `&mut self` metotlarında girişte ve çıkışta `Invariant::check_invariant(self)` denetlenir.
  - Sahipli `self` alan metotlarda girişte `Invariant::check_invariant(&self)` denetlenir.
  - `Self`, `Option<Self>` ve `Result<Self, _>` döndüren ilişkili yapıcılarda dönüş değeri çıkışta (`Some`/`Ok` dalları üzerinden) denetlenir.

---

## 3. Çalışma Zamanı Kapısı (`CHECKS_ENABLED`) ve İhlal Yönlendirme

### `CHECKS_ENABLED` Öncelik Sırası

`rattle-core` içindeki derleme zamanı sabiti şu katı öncelik sırasıyla çözülür:

1. `runtime-checks-off` → `false` (en yüksek öncelik; `runtime-checks` açık olsa bile baskındır)
2. `runtime-checks` → `true`
3. `runtime-checks-debug` → `cfg!(debug_assertions)`

### `handle_violation` Akışı

Bir ön koşul, son koşul, değişmez veya döngü değişmezi başarısız olduğunda `handle_violation(violation: ContractViolation<'_>)` sırasıyla şu adımları izler:

1. **Özel handler kontrolü (`custom-handler`):** Atomik `CUSTOM_HANDLER` işaretçisi (`portable-atomic` etkinse `portable_atomic::AtomicPtr`, aksi halde `core::sync::atomic::AtomicPtr`) `Acquire` ile yüklenir. Null değilse `ViolationHandler` çağrılır ve **hemen geri dönülür** (varsayılan log/panic atlanır).
2. **Telemetri logları:** Etkin feature'lara göre sırasıyla `tracing::error!`, `log::error!` ve `defmt::error!` yayılır.
3. **`audit-only` kapısı:** `cfg!(feature = "audit-only")` doğruysa panik atılmadan geri dönülür.
4. **Varsayılan davranış:** `panic!` ile ayrıntılı ihlal mesajı (`kind`, `function`, `file:line:column`, `expression`, `message`) üretilir. Hiçbir dalda `unreachable_unchecked` kullanılmaz.

---

## 4. `rattle-ir`: Kanonik Manifest, FNV-1a ve `schema_version = 1`

### Determinizm ve `fnv1a_hex`

`rattle-ir`, çıktıların makineden makineye ve çalışmadan çalışmaya birebir aynı kalması için:
- Öğeleri `(id, file, line, kind)` anahtarına göre sıralar.
- Her işlevin gövdesini boşluklardan normalize ederek (`normalize_ws`) 64-bit **FNV-1a** özetini (`fnv1a_hex`, 16 onaltılık karakter) `body_hash` olarak kaydeder.

### `schema_version = 1` Sözleşmesi

Dört JSON/IR yapısı sürüm `1` sözleşmesine tabidir:
- `ContractManifest` (`schema_version = 1`): `ContractManifest::from_json` sırasında `validate_schema_version` sürüm `1` dışındaki değerleri reddeder; yeni eklenen alanlar `#[serde(default)]` ile geriye dönük uyumlu okunur.
- `ManifestDiff` (`schema_version = 1`): `schema_version` alanı olmayan eski diff JSON'ları `1` varsayılanına düşer.
- `BoundaryMap` (`schema_version = 1`): `BoundaryNode`, `BoundaryEdge` ve `BoundaryFinding` listeleri deterministik sıralıdır.
- `BaselineFile` (`schema_version = 1`): `rattle-baseline.json` yüklenirken `schema_version == 1` zorunludur.

### `diff_manifests` ve `ImplOnlyChanged`

`diff_manifests(old, new)`, iki manifesti öğe kimliğine göre karşılaştırır ve `DiffKind` sınıflandırması üretir:
- Sözleşme ekleme/çıkarma: `ContractAdded`, `ContractRemoved` (`has_removed_contracts = true`)
- Yan tümce değişimleri: `PreconditionChanged`, `PostconditionChanged`, `InvariantChanged`, `LoopInvariantChanged`, `SpecRefChanged`
- İstisna ve sınır değişimleri: `ExemptionAdded`, `ExemptionRemoved`, `ExemptionReasonChanged`, `OpaqueBoundaryChanged`
- Kanıt durumu geçişi: `proof.status` (`not_checked`, `proved`, `bounded_proved`, `counterexample`, `inconclusive`, `vacuous`, `skipped`) değiştiğinde `ProofStatusChanged` üretilir (yeni eklenen `not_checked` öğeler hariç).
- Yalnızca gövde değişimi: Sözleşme yan tümceleri özdeş olup yalnızca `body_hash` değiştiğinde `ImplOnlyChanged` üretilir; böylece PR incelemecileri gerçek sözleşme değişikliklerine odaklanabilir.

### Sınır Haritası (`BoundaryMap`)

`build_boundary_map`, çağrı grafiği üzerinden `proof_status` düğüm alanlarını ve `proved_nodes` özet sayacını taşır ve 4 tür bulgu üretir:
- `uncontracted_callee`: Sözleşmeli bir işlevden sözleşmesiz (`missing`) bir işlevi çağıran kenar (`--deny-unchecked-calls`).
- `unconstrained_input` / `unconstrained_output`: `requires` veya `ensures` içinde adı geçmeyen parametre veya `()` dışı dönüş tipi (`--warn-io-gaps`).
- `opaque_boundary_entry`: Opak olmayan bir öğeden `#[opaque]` bir öğeye giren çağrı (`--warn-opaque-entries`).

---

## 5. `proptest` ve `kani` Kod Üretimi Boru Hattı

`crates/cargo-rattle-contracts/src/codegen.rs`, manifestteki sözleşmeli öğelerden çalıştırılabilir test ve kanıt kodu üretir:

1. **Özel tip ve jenerik çözümleme:** `--type-binding PARAM=TYPE` ile genel tipler somutlaştırılır; bilinen primitif/dilim/demet/dizi/`Option`/`Result`/koleksiyon stratejileri dışındaki tipler için `--arbitrary` verilmişse `arbitrary::Arbitrary` (`proptest`) veya `kani::any::<T>()` (`kani`) üretilir.
2. **Yapıcı destekli metotlar (`&self` / `&mut self`):** Türün `new`, `with_capacity`, `default` gibi açık yapıcıları indekslenir; önce yapıcının `requires` koşulları varsayılır, `Option`/`Result` dönüşlerinde `None`/`Err` dalları filtrelenir, metot çağrılır ve türde `#[invariant]` varsa `::rattle_contracts::Invariant::check_invariant(&__self)` doğrulanır (hedef crate bağımlılıklarında `rattle-contracts` yoksa invariant assertion'ı güvenli biçimde atlanır).
3. **Derinlik ve tanımlayıcı korumaları:** AST ifade yürüyüşü `MAX_DEPTH = 64`, tip çözümlemesi `MAX_TYPE_DEPTH = 16` sınırına tabidir; üretilen fonksiyon isimleri `sanitize_ident` ile Rust anahtar kelimelerinden ve geçersiz karakterlerden arındırılır.
4. **Güvenli atlama:** `async fn`, `unsafe fn` veya uygun yapıcısı bulunamayan metotlar `// SKIPPED ...` yorumuyla atlanır.

### `verify` Çalıştırıcısı, Tümdengelimli Arka Uçlar ve Geçişli FNV-1a Kanıt Önbelleği

`cargo rattle-contracts verify`, `VerifierBackend` (`kani`, `creusot`, `flux`, `verus`) üzerinden dört aşamalı bir doğrulama boru hattı işletir:
1. **Koşum / modül üretimi ve kapsam:** Crate'i tarar, `#[cfg(kani)]` koşumlarını `[verify].harness_path` dosyasına (veya `verus` kod üretimiyle bağımsız `verus! { ... }` modüllerine) yazar; desteklenmeyen alt küme öğelerini (`flux` için `old(...)` dışı skaler/dilim alt kümesi, `verus` için `external_body`/`admit()` eklemeden atlanan gövdeler) `skipped` olarak kaydeder.
2. **Makro feature kapısı ve kaçış denetimi:** `rattle-macros`, `#[cfg(feature = "creusot"|"flux"|"kani-contracts")]` için `#[allow(unknown_lints, unexpected_cfgs)]` ile `#[cfg_attr(...)]` üretir (`creusot`: struct'larda `impl Invariant` + `result`/`old(...)`; `kani-contracts` Mod B: `-Zfunction-contracts`, `(*result)` ve `#[kani::modifies]` notu). `audit_no_proof_escapes` ise `trusted`, `admit()`, `external_body`, `assume(false)` ve `ensures(true)` kaçışlarını engeller.
3. **Geçişli FNV-1a önbellek anahtarı:** Öğenin kendi sözleşmeleri ile `body_hash` değerini, çözümlenen çağrılan işlevlerin (transitive callees) sözleşme/gövde özetlerini ve etkin doğrulama ayarlarını (`backend`, `unwind`, `arbitrary`, `type_bindings`) birleştiren 64-bit FNV-1a önbellek anahtarı hesaplar. `--no-cache` verilmedikçe `[verify].cache_path` içindeki eşleşmeler arka ucu tekrar çalıştırmadan önbellekten okunur.
4. **Yürütme, sınıflandırma ve kapı zorunluluğu:** Seçilen arka ucu çalıştırır ve sonucu `ProofStatus` değerine eşler (`proved`: `kani` sınırsız veya `creusot`/`flux`/`verus` `backend` etiketiyle; `bounded_proved`: açık `--unwind` ile Kani; `counterexample`, `vacuous`, `inconclusive`, `skipped`). Güncel `ProofInfo` / özet sayaçlarını `--manifest` dosyasına yazar ve `--require-proved` kapısını uygular.

---

## 6. Güvenlik Sınırları ve Sertleştirme

`cargo-rattle-contracts`, güvenilmeyen veya büyük kod tabanlarında güvenli çalışmak için şu sertleştirmeleri uygular:

| Sınır / Mekanizma | Değer / Davranış | Nerede Uygulanır? |
| :--- | :--- | :--- |
| `MAX_SOURCE_BYTES` | `16 MiB` (`16 * 1024 * 1024` bayt) | `config.rs` (`read_to_string_bounded`), `.rs` ve `Cargo.toml` okumaları |
| `MAX_JSON_BYTES` | `64 MiB` (`64 * 1024 * 1024` bayt) | `config.rs` (`read_to_string_bounded`), manifest ve `rattle-baseline.json` okumaları |
| Düzenli dosya denetimi | `meta.is_file()` kontrolü | FIFO, aygıt veya dizinlerin okunup sürecin kilitlenmesini önler |
| Git ref doğrulaması (`validate_git_ref`) | `-` başlangıcı, `..` aralık operatörü ve izin verilmeyen karakterler reddedilir; `git` çağrısında `--end-of-options` kullanılır | `--changed-since <GIT_REF>` argüman enjeksiyonunu önler |
| Çıktı kaçışları | GitHub komutlarında `escape_github_data` / `escape_github_prop` (`%`, `\r`, `\n`, `:`, `,`); SARIF URI'lerinde `percent_encode_sarif_uri` | Workflow komut enjeksiyonunu ve geçersiz SARIF URI'lerini önler |

---

## 7. `rattle-lint`: Nightly `rustc_private` HIR/Ty Tamamlayıcısı

`crates/rattle-lint`, stabil `syn` tarayıcısının göremediği makro genişlemesi sonrası HIR ve tip (`TyCtxt`) bilgilerini denetleyen repo-içi bir tamamlayıcıdır:

- **Çalıştırma:** `RUSTC_WORKSPACE_WRAPPER=target/debug/rattle-lint` olarak çalışır; bağımlılık crate'lerini atlamak için `RATTLE_LINT_SKIP_CRATES=crate1,crate2`, bulgularda derlemeyi durdurmak için `RATTLE_LINT_DENY=1` destekler.
- **HIR İşaretçileri:** `rattle-macros`, genişlettiği gövdelere sıfır maliyetli `const` işaretçileri enjekte eder: `__RATTLE_MARKER_CONTRACT`, `__RATTLE_MARKER_SPEC_FN` ve `__RATTLE_MARKER_EXEMPT`. `rattle-lint`, `scan_expr_markers` ile bu işaretçileri (ve öznitelikleri) okuyarak trait impl olmayan açık (`pub`) öğelerde `missing_contract_hir` bildirir.
- **İçsel Değişkenlik Denetimi (`IMPURE_TYPE_FRAGMENTS`):** `#[spec_fn]` işaretli işlevlerin parametrelerinde, dönüş tipinde ve `tcx.typeck(def_id)` gövde ifade tiplerinde `core::cell::Cell`, `core::cell::RefCell`, `core::cell::UnsafeCell`, `std::sync::Mutex`, `std::sync::RwLock` ve `core::sync::atomic::Atomic*` türlerinin kullanımını yakalayıp `impure_spec_fn` hatası üretir.
