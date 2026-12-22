[English DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) · [Türkçe Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md)

# DSL, Yapılandırma (`rattle.toml`) ve CLI Başvuru Rehberi

`rattle-contracts` (`v0.6.1`) için tüm proc-macro özniteliklerinin, ifade operatörlerinin, Mod A `#[cfg(kani)]` biçimsel doğrulama indirgemesinin, saflık/anti-gaming kurallarının, `rattle.toml` (`[policy]`, `[ratchet]`, `[paths]`, `[verify]`) / `ProofStatus` / `rattle-baseline.json` şemalarının ve `cargo rattle-contracts` CLI alt komutlarının eksiksiz başvuru kaynağı.

---

## Öznitelik ve Makro Referansı

Tüm öznitelikler ve makrolar `rattle_contracts::prelude::*` (ve crate kökü `rattle_contracts::*`) üzerinden dışa aktarılır. Hem proc-macro'lar hem de `cargo-rattle-contracts`, tam nitelikli yolları (`#[rattle_contracts::requires(...)]`, `#[rattle_contracts::prelude::ensures(...)]`, `rattle_contracts::loop_check!(...)`) da doğrudan tanır.

| Öznitelik / Makro | Uygulandığı Yer | Argümanlar | Çalışma Zamanı ve Statik Davranış |
| :--- | :--- | :--- | :--- |
| `#[requires(...)]` | `fn`, metot | `expr [, "msg"]` | Gövde çalışmadan önce değerlendirilir. `old(...)` ve `ret` kullanılamaz. |
| `#[ensures(...)]` | `fn`, metot | `expr [, "msg"]` | Gövde çalıştıktan sonra değerlendirilir. Dönüş değerini `ret` olarak bağlar; `old(...)` destekler. |
| `#[contract(...)]` | `fn`, metot | Virgülle ayrılmış yan tümceler | `requires`, `ensures`, `ok_ensures`, `err_ensures`, `some_ensures`, `none_ensures`, `invariant` ve `spec` birleştirir. |
| `#[invariant(...)]` | `struct`, `enum` | `expr [, "msg"]` | `rattle_contracts::Invariant::check_invariant(&self) -> bool` üretir. Birden fazla öznitelik `&&` ile birleşir. |
| `#[invariant]` | `impl` bloğu | **Yok** (argümansız) | `#[exempt]` veya `const` olmayan metotlara ve `Self`/`Option<Self>`/`Result<Self, _>` yapıcılarına giriş/çıkış `check_invariant` denetimi ekler. |
| `#[invariant(...)]` | `fn`, metot | `expr [, "msg"]` | Girişte (`&self`, `&mut self`, `self`) ve çıkışta (`&self`, `&mut self`) `expr` denetler. |
| `#[loop_invariant(...)]` | `loop`, `while`, `for` | `expr [, "msg"]` | Her döngü yinelemesinde denetlenir; `#[contract]`, `#[requires]` veya `#[ensures]` taşıyan bir işlev içinde kullanılmalıdır. |
| `loop_check!(...)` | İfade / Deyim | `expr [, "msg"]` | Sözleşmesiz işlevlerdeki bağımsız döngüler için makro. |
| `#[spec]` | `mod` | **Yok** | Sınır haritalama ve belirtim (spec) ikizleri için saf belirtim modülünü işaretler. |
| `#[spec_fn]` | `fn` | **Yok** | Saf belirtim yardımcısı; `async`, `&mut`, `unsafe` blokları ve içsel değişkenliği reddeder. |
| `#[opaque]` | `mod`, `struct`, `enum`, `fn` | **Yok** | Opak güven sınırını işaretler; açık (`pub`) alanları ve `internal`/`raw` yeniden dışa aktarımlarını kısıtlar. |
| `#[exempt(...)]` | `fn`, metot | `reason = "..." [, owner = "..."] [, expires = "YYYY-MM-DD"]` | Gerekçeli sözleşme istisnası; `cargo-rattle-contracts` tarafından denetlenir. `impl` metotlarında `#[invariant]` enjeksiyonunu atlar. |

### `#[contract(...)]` Yan Tümceleri

`#[contract(...)]` aşağıdaki yan tümcelerin herhangi bir bileşimini kabul eder:

- `requires(expr [, "msg"])` — Girişte kontrol edilen ön koşul.
- `ensures(expr [, "msg"])` — Çıkışta kontrol edilen son koşul (`ret` ve `old(...)` kullanılabilir).
- `ok_ensures(expr [, "msg"])` — `(!ret.is_ok() || (expr))` biçimine indirgenir; yalnızca `Ok(_)` dönüşünde değerlendirilir. `ret` tam `Result<T, E>` değeridir (ör. `ret.as_ref().unwrap()`).
- `err_ensures(expr [, "msg"])` — `(!ret.is_err() || (expr))` biçimine indirgenir; yalnızca `Err(_)` dönüşünde değerlendirilir.
- `some_ensures(expr [, "msg"])` — `(!ret.is_some() || (expr))` biçimine indirgenir; yalnızca `Some(_)` dönüşünde değerlendirilir.
- `none_ensures(expr [, "msg"])` — `(!ret.is_none() || (expr))` biçimine indirgenir; yalnızca `None` dönüşünde değerlendirilir.
- `invariant(expr [, "msg"])` — İşlev düzeyinde giriş/çıkış değişmezi (`old(...)` yasaktır).
- `spec(path::to::spec_item)` — `contracts-manifest.json` içinde bir belirtim ikizi referansı ilişkilendirir.

### `#[invariant]` Yerleştirme Kuralları

1. **`struct` veya `enum` üzerinde:** `#[invariant(self.len <= self.cap)]` ifadesi `impl Invariant for MyType` üretir. Aynı tür üzerindeki birden fazla `#[invariant(...)]` özniteliği mantıksal VE (`&&`) ile birleştirilir.
2. **`impl` bloğu üzerinde:** **Argümansız** yalın `#[invariant]` kullanın. `impl` bloğunda `#[invariant(expr)]` biçiminde argüman vermek **derleme hatasıdır**.
   - `&self` veya `&mut self` alan metotlarda giriş ve çıkışta `Invariant::check_invariant(self)` çağrılır.
   - Sahipli `self` alan metotlarda yalnızca girişte `Invariant::check_invariant(&self)` çağrılır.
   - `Self`, `Option<Self>` veya `Result<Self, _>` döndüren ilişkili yapıcılarda çıkışta değişmez denetlenir (`Some`/`Ok` değerleri açılarak kontrol edilir).
   - `const fn` metotlar ve `#[exempt(...)]` ile işaretlenmiş metotlar atlanır.

### Üst Üste Öznitelik Sırası ve Birleştirme

Bir işlev veya metot üzerinde birden fazla `#[requires]`, `#[ensures]`, `#[invariant]` ve `#[contract]` özniteliği üst üste yazılabilir:

- **Birleştirme (coalescing):** İşlev üzerindeki dış `rattle-contracts` öznitelikleri tek geçişte toplanır; yan tümceler yazıldıkları sırayla birleştirilir.
- **Yürütme sırası:**
  1. Giriş kontrolleri: önce tüm `requires` ve giriş `invariant` koşulları değerlendirilir.
  2. `old(...)` yakalama: ön koşullar geçtikten sonra ve gövde çalışmadan önce `old(...)` anlık görüntüleri alınır (`CHECKS_ENABLED` `false` ise tamamen atlanır).
  3. İşlev gövdesi yürütülür ve dönüş değeri `ret` içine alınır.
  4. Çıkış kontrolleri: `ensures` (ve `*_ensures`) ile çıkış `invariant` koşulları değerlendirilir.
- **`#[exempt]` önceliği:** `#[exempt(...)]` özniteliği `impl` düzeyindeki `#[invariant]` tarafından tanınır ve metodu otomatik değişmez sarmalamasından muaf tutar.
- **Koşullu öznitelikler (`#[cfg_attr]`):** `#[cfg_attr(debug_assertions, requires(...))]` veya `#[cfg_attr(test, requires(...))]` kullanıldığında hem derleyici hem de `cargo-rattle-contracts` iç yan tümceyi tanır.

### Mod A `#[cfg(kani)]` Biçimsel Doğrulama İndirgemesi (`kani` Feature'ı)

`rattle-contracts` / `rattle-macros` üzerinde `kani` Cargo feature'ı etkinleştirilip `#[cfg(kani)]` altında derlendiğinde (örneğin `cargo kani --features kani` veya `cargo rattle-contracts verify`):
- **Ön koşullar (`requires`, giriş `invariant`):** `::kani::assume(expr)` biçimine indirgenir.
- **Son koşullar (`ensures`, `*_ensures`, çıkış `invariant`) ve `#[loop_invariant]`:** `::kani::assert(expr, ...)` biçimine indirgenerek CBMC tarafından açma sınırı (`--unwind`) dahilindeki tüm yollar üzerinde doğrulanır.
- **Boşuna kanıt (vacuity) erişilebilirlik sondası:** Çıkış kontrollerinde `::kani::cover!(true, "rattle_post_reachable")` yayılır; böylece çelişkili/erişilemez ön koşullar yüzünden son koşulun hiç sınanmadan geçmesi (`ProofStatus::Vacuous`) yakalanır.

---

## İfade Operatörleri ve Semantiği

| Yapı | Bağlam | Semantik ve Kısıtlar |
| :--- | :--- | :--- |
| `ret` | `ensures`, `*_ensures` | İşlevin dönüş değerini bağlar (`async fn` için `.await` edilmiş `Output` değeridir). İşlev parametreleri `ret` adını alamaz. |
| `old(expr)` | `ensures`, `*_ensures` | Gövde çalışmadan önce `expr` anlık görüntüsünü yakalar. Autoref uzmanlaşması kullanır: `Copy` türler `.clone()` çağrısı olmadan bit düzeyinde kopyalanır; `Copy` olmayan `Clone` türler `.clone()` çağırır. `CHECKS_ENABLED == false` olduğunda tamamen atlanır. |
| `a => b` | Herhangi bir sözleşme yan tümcesi | Sağdan birleşmeli kısa devre gerektirme (implication) operatörü; `(!(a) \|\| (b))` biçimine indirgenir. Parantez `(...)` içine iner ancak `{...}` ve `match` kollarına dokunmaz (azami iç içe geçme derinliği: `64`). |
| `implies(a, b)` | Sözleşme yan tümcesi / düz Rust kodu | `pub const fn implies(premise: bool, conclusion: bool) -> bool` (`!premise \|\| conclusion`). Normal bir işlev çağrısı olarak iki argümanı da hevesli (eager) değerlendirir; `proptest`/`kani` kod üretiminde `(!a \|\| b)` olarak indirgenir. |

**Derleme zamanında reddedilen `old(...)` kullanımları:**
- `#[requires]`, `#[invariant]` veya `#[loop_invariant]` içinde `old(...)` kullanımı
- İç içe `old(old(...))`
- `old(ret)`
- `old(...)` içinde `&mut` (değiştirilebilir referans) kullanımı

---

## Saflık (Purity) ve Anti-Gaming Kuralları

### Derleme Zamanı Makro Kontrolleri (`rattle-macros`)

- Sözleşme ifadelerinde `unsafe` blokları, atama (`=`) ve `.await` derleme hatasıyla reddedilir.
- `#[spec_fn]` özniteliği `async fn`, `&mut self`, `&mut` parametreleri ve `unsafe` bloklarını reddeder.
- `#[exempt(...)]` derleme zamanında boş olmayan `reason = "..."` ve geçerli ISO `YYYY-MM-DD` `expires = "..."` biçimini doğrular.

### Statik Denetim (`cargo rattle-contracts check`)

| Kural Kimliği | Şiddet | Tetiklenme Koşulu |
| :--- | :--- | :--- |
| `missing_contract` | Hata (baseline uyumlu) | Kapsamdaki işlevde ne sözleşme ne de `#[exempt]` var. |
| `exempt_reason_too_short` | Hata | `#[exempt]` `reason` uzunluğu `require_exempt_reason_min_len` değerinin altında. |
| `exempt_reason_generic` | Hata | `#[exempt]` `reason` alanı `banned_exempt_reasons` listesindeki bir yer tutucuyla eşleşiyor. |
| `exempt_missing_owner` | Hata | `require_exempt_owner = true` iken `owner = "..."` eksik veya boş. |
| `exempt_invalid_date` | Hata | `expires` geçerli bir `YYYY-MM-DD` takvim tarihi değil. |
| `exempt_expired` | Hata | `enforce_exempt_expiry = true` iken `expires` bugünkü UTC tarihinden eski. |
| `tautology` | Uyarı (`deny_tautology` ise Hata) | `warn_tautology = true` iken yan tümce `true` veya `.` üye erişimi içermeyen `x == x`. |
| `duplicate_clause` | Uyarı | Aynı öğede özdeş `requires` veya `ensures` yan tümcesi tekrarlanmış. |
| `impure_contract` | Hata | Yan tümce `unsafe`, `=`, `async`, `.await`, `&mut`, yasaklı metot veya yasaklı makro içeriyor. |
| `impure_spec_fn` | Hata | `#[spec_fn]` içinde `&mut`, içsel değişkenlik (`Cell`, `RefCell`, `UnsafeCell`, `Mutex`, `RwLock`, `Atomic*`) veya saf olmayan işlem var. |
| `opaque_leak` | Hata | `#[opaque]` modülü `internal`, `raw` veya `internal_*` öğelerini `pub use` ile dışa aktarıyor. |
| `opaque_field_leak` | Hata | `#[opaque] pub struct` açık (`pub`) bir alan barındırıyor. |
| `trait_contract_weakened` | Uyarı | Aynı adlı trait implementasyonu, trait metodundaki bir `ensures` yan tümcesini düşürmüş (LSP denetimi). |
| `trait_precondition_strengthened` | Uyarı | Aynı adlı trait implementasyonu, trait metodunda olmayan bir `requires` yan tümcesi eklemiş (LSP denetimi). |
| `unchecked_call_boundary` | Hata (`--deny-unchecked-calls` ile) | Sözleşmeli bir işlev, sözleşmesiz (`missing`) bir işlevi çağırıyor. |
| `unconstrained_input` / `unconstrained_output` | Uyarı (`--warn-io-gaps` ile) | Bir parametre veya `()` dışındaki dönüş değeri `requires`/`ensures` içinde hiç geçmiyor. |
| `opaque_boundary_entry` | Uyarı (`--warn-opaque-entries` ile) | Opak olmayan bir işlev, `#[opaque]` işaretli bir sınıra çağrı yapıyor. |

---

## `external_contract_attrs` ve `#[cfg_attr]`

Mevcut kod tabanlarını (`contracts`, `kani` veya nightly `core::contracts`) bozmadan kademeli geçiş yapmak için `rattle.toml` içinde `policy.external_contract_attrs` tanımlayabilirsiniz:

```toml
[policy]
external_contract_attrs = [
  "contracts::requires",
  "contracts::ensures",
  "contracts::invariant",
  "kani::requires",
  "kani::ensures",
  "core::contracts::requires",
  "core::contracts::ensures",
]
```

Buna ek olarak `cargo-rattle-contracts` tarayıcısı `#[cfg_attr(koşul, requires(...))]` ve `#[cfg_attr(koşul, ensures(...))]` biçimlerini açarak içteki sözleşme yan tümcesini kapsama dahil eder. Örneğin `contracts` crate'indeki `#[test_requires(...)]` yerine `#[cfg_attr(test, requires(...))]` kullanabilirsiniz.

---

## `rattle.toml` Tam Şema Referansı

Tüm alanlar `#[serde(default)]` kullanır ve isteğe bağlıdır.

### `[policy]`

| Anahtar | Tür | Varsayılan | Açıklama |
| :--- | :--- | :--- | :--- |
| `default_scope` | `"pub" \| "pub_crate" \| "all"` | `"pub"` | Sözleşme veya `#[exempt]` gerektiren asgari görünürlük düzeyi. |
| `require_exempt_reason_min_len` | `usize` | `10` | `#[exempt(reason = "...")]` için kırpılmış (trimmed) asgari karakter uzunluğu. |
| `banned_exempt_reasons` | `Vec<String>` | `["todo", "fixme", "trivial", "none", "n/a", "skip", "later", "temp"]` | İstisna gerekçelerinde yasaklanan yer tutucu kelimeler. |
| `require_exempt_owner` | `bool` | `false` | Her `#[exempt]` özniteliğinde `owner = "..."` alanını zorunlu kılar. |
| `enforce_exempt_expiry` | `bool` | `true` | Süresi dolmuş veya geçersiz `expires = "YYYY-MM-DD"` tarihlerinde hata verir. |
| `warn_tautology` | `bool` | `true` | `true` / `x == x` ifadeleri için `tautology` uyarısı üretir. |
| `deny_tautology` | `bool` | `false` | `tautology` bulgularını uyarıdan hataya yükseltir. |
| `purity_denied_methods` | `Vec<String>` | `["push", "pop", "insert", "remove", "clear", "write", "send", "set"]` | Sözleşme yan tümceleri ve `#[spec_fn]` gövdelerinde yasaklanan metot adları. |
| `purity_denied_macros` | `Vec<String>` | `["println", "eprintln", "print", "eprint", "dbg", "todo", "unimplemented"]` | Sözleşme yan tümceleri ve `#[spec_fn]` gövdelerinde yasaklanan makro adları. |
| `external_contract_attrs` | `Vec<String>` | `[]` | Sözleşme olarak kabul edilecek harici öznitelik yolları (ör. `"contracts::requires"`). |

### `[ratchet]`

| Anahtar | Tür | Varsayılan | Açıklama |
| :--- | :--- | :--- | :--- |
| `baseline` | `PathBuf` | `"rattle-baseline.json"` | Hatırlatma ipuçları için denetlenen varsayılan baseline dosya yolu. |
| `allow_growth` | `bool` | `false` | `baseline --update` komutunun `--allow-growth` olmadan yeni istisna eklemesine izin verilip verilmeyeceği. |

### `[paths]`

| Anahtar | Tür | Varsayılan | Açıklama |
| :--- | :--- | :--- | :--- |
| `include` | `Vec<String>` | `["src/**/*.rs"]` | Taranacak Rust dosyalarının glob kalıpları. Çoklu crate workspace kökünde `["crates/*/src/**/*.rs"]` kullanın. |
| `exclude` | `Vec<String>` | `["target/**", "**/tests/**", "**/benches/**", "**/examples/**"]` | Taramadan hariç tutulan glob kalıpları (`#[cfg(test)]` modülleri de otomatik atlanır). |

### `[verify]`

| Anahtar | Tür | Varsayılan | Açıklama |
| :--- | :--- | :--- | :--- |
| `backend` | `"kani"` | `"kani"` | `cargo rattle-contracts verify` tarafından çalıştırılan biçimsel doğrulama arka ucu. |
| `harness_path` | `PathBuf` | `"tests/rattle_kani.rs"` | Üretilen `#[cfg(kani)]` doğrulama koşumlarının yazılacağı dosya yolu. |
| `cache_path` | `PathBuf` | `"target/rattle-proof-cache.json"` | Geçişli (transitive) FNV-1a kanıt önbelleği dosya yolu. |
| `unwind` | `Option<u32>` | `None` | Varsayılan CBMC döngü/özyineleme açma sınırı (`--default-unwind`). |
| `timeout_secs` | `u64` | `120` | Koşum başına saniye cinsinden zaman aşımı sınırı. |
| `require_proved` | `bool` | `false` | Kapsamdaki öğeler `proved` (veya `--allow-bounded` ile `bounded_proved`) değilse hata verir. |
| `arbitrary` | `bool` | `false` | Özel parametre türleri için `kani::any::<T>()` geri dönüş stratejisini açar. |
| `type_bindings` | `BTreeMap<String, String>` | `{}` | Varsayılan genel (generic) tür bağlamaları (ör. `type_bindings = { T = "u32" }`). |
| `kani_bin` | `Option<PathBuf>` | `None` | `PATH` yerine kullanılacak açık `cargo-kani` / `kani` çalıştırılabilir dosya yolu. |

---

## `ProofStatus` ve Manifest Kanıt Alanları (`schema_version = 1`)

`contracts-manifest.json` içindeki her `ContractItem` isteğe bağlı `proof: ProofInfo` bloğu taşır (`not_checked` varsayılanındayken serileştirmede atlanır) ve `ManifestSummary` kanıt sayaçlarını özetler:

| `ProofStatus` (JSON / snake_case) | Anlamı | Kapı Davranışı (`--require-proved`) |
| :--- | :--- | :--- |
| `not_checked` | Henüz biçimsel doğrulama sonucu yok (`v0.3`/`v0.4` manifestleri için varsayılan). | `--require-proved` ile başarısız olur. |
| `proved` | Sınırsız Kani doğrulaması ve `rattle_post_reachable` erişim sondası geçti. | Geçer. |
| `bounded_proved` | Doğrulama yalnızca açık bir `--unwind` açma sınırı altında geçti. | `--allow-bounded` verilmedikçe başarısız olur. |
| `counterexample` | Çözücü, sözleşmeyi ihlal eden somut bir karşı örnek buldu. | Her zaman başarısız olur. |
| `inconclusive` | Çözücü zaman aşımına uğradı, hata verdi veya belirsiz sonuç döndürdü. | `--require-proved` ile başarısız olur. |
| `vacuous` | `kani::cover!("rattle_post_reachable")` erişilemez kaldı (çelişkili `requires` veya ölü son koşul). | `--require-proved` ile başarısız olur. |
| `skipped` | Öğe atlandı (desteklenmeyen imza, `async`/`unsafe` veya yapıcı eksikliği). | Kapsamdaki öğeler için `--require-proved` başarısız olur. |

---

## `rattle-baseline.json` Biçimi

`cargo rattle-contracts baseline` komutu `schema_version = 1` ile deterministik, sıralı bir JSON dosyası üretir:

```json
{
  "schema_version": 1,
  "entries": [
    {
      "id": "crate::legacy::parse_header",
      "file": "src/legacy.rs",
      "rule": "missing_contract"
    }
  ]
}
```

- Yükleme sırasında `schema_version == 1` doğrulanır; farklı bir sürüm varsa CLI çıkış kodu `2` ile reddeder.
- `check --baseline rattle-baseline.json` çalıştırıldığında bu listedeki `(id, file, rule)` üçlüleri hatadan uyarıya düşürülür; listede olmayan her yeni sözleşmesiz öğe derhal hata (`exit 1`) üretir.
- `baseline --update` çözülmüş öğeleri listeden temizler; `allow_growth = false` iken listeye yeni öğe eklenmeye çalışılırsa çıkış kodu `2` ile işlemi durdurur (`--allow-growth` verilmedikçe).

---

## Tam CLI Referansı (`cargo rattle-contracts`)

Araç `cargo rattle-contracts <alt-komut>` veya doğrudan `cargo-rattle-contracts <alt-komut>` biçiminde çalıştırılabilir.

### Alt Komutlar ve Bayraklar

#### `init`
`rattle.toml`, `AGENTS.md` ve isteğe bağlı `.github/workflows/contracts.yml` dosyalarını oluşturur, ardından ilk kuru çalıştırma (dry-run) özetini basar.
- `--root <PATH>` (varsayılan `.`)
- `--with-ci` — `.github/workflows/contracts.yml` dosyasını da yazar
- `--force` — mevcut iskele dosyalarının üzerine yazar

#### `check`
Sözleşme kapsamını, istisna hijyenini, totoloji, saflık ve `#![opaque]` kurallarını denetler.
- `--root <PATH>` (varsayılan `.`)
- `--config <PATH>` — açık `rattle.toml` yolu belirtir
- `--strict` — kapsamı `all` düzeyine çeker (özel/private işlevlerde de sözleşme veya `#[exempt]` ister)
- `--baseline <PATH>` — baseline içindeki `missing_contract` bulgularını uyarıya düşürür; yeni ihlaller yine hata verir
- `--changed-since <GIT_REF>` — yalnızca `<git-ref>...HEAD` farkındaki ve çalışma ağacındaki değişmiş `.rs` dosyalarını tarar
- `--format <text|json|github|sarif>` (varsayılan `text`) — `sarif` çıktısı `uriBaseId: "%SRCROOT%"` ile SARIF `2.1.0` üretir
- `--manifest <PATH>` — aynı anda deterministik `contracts-manifest.json` yazar
- `--manifest-in <PATH>` — önceden `verify` ile üretilmiş bir manifestteki `ProofStatus` alanlarını yükler
- `--deny-unchecked-calls` — sözleşmeli bir işlev sözleşmesiz (`missing`) bir işlevi çağırırsa hata üretir
- `--warn-io-gaps` — `requires`/`ensures` tarafından kısıtlanmayan girdi ve çıktılar için uyarı verir
- `--warn-opaque-entries` — opak olmayan işlevler `#[opaque]` sınırlarına girdiğinde uyarı verir
- `--require-proved` — `--manifest-in` / `--manifest` içindeki sözleşmeli öğeler `ProofStatus::Proved` değilse çıkış kodu `1` verir (`proof_required`, baseline ile bastırılamaz)
- `--allow-bounded` — `--require-proved` etkinken `ProofStatus::BoundedProved` durumuna da izin verir

#### `verify`
Biçimsel doğrulama arka ucunu (`kani`) çalıştırır, geçişli FNV-1a anahtarlarıyla sonuçları önbellekler, manifest `ProofStatus` alanlarını günceller ve `--require-proved` kapısını uygular.
- `--root <PATH>` (varsayılan `.`)
- `--config <PATH>` — açık `rattle.toml` yolu
- `--backend <BACKEND>` — doğrulama arka ucu (`kani`, varsayılan `[verify].backend`)
- `--manifest <PATH>` — öğe bazlı `ProofStatus` ve özet kanıt sayaçlarıyla manifest JSON dosyasını okur/yazar
- `--unwind <N>` — açık CBMC döngü/özyineleme açma sınırı (geçen kanıtları `bounded_proved` olarak sınıflandırır)
- `--timeout-secs <SECS>` — koşum başına saniye cinsinden zaman aşımı (varsayılan `120`)
- `--no-cache` — `[verify].cache_path` önbelleğini atlayıp tüm koşumları yeniden çalıştırır
- `--require-proved` — kapsamdaki sözleşmeli öğelerden herhangi biri `proved` değilse çıkış kodu `1` verir
- `--allow-bounded` — `--require-proved` etkinken `bounded_proved` durumuna izin verir
- `--include-private` — üretilen koşumlara ve doğrulama kapsamına özel (`private`) işlevleri de ekler
- `--arbitrary` — özel parametre türleri için `kani::any::<T>()` geri dönüşünü etkinleştirir
- `--type-binding <PARAM=TYPE>` — genel tür parametresini somut türe bağlar (tekrarlanabilir)
- `--format <text|json|github|sarif>` — tanılama çıktı biçimi
- `-o, --output <PATH>` — üretilen `#[cfg(kani)]` koşumlarının yazılacağı yol (varsayılan `[verify].harness_path`)
- `--kani-bin <PATH>` — `cargo-kani` / `kani` çalıştırılabilir dosya yolunu geçersiz kılar

#### `map`
Çalışma alanı genelinde girdi/çıktı/sınır çağrı grafiği üretir.
- `--root <PATH>` (varsayılan `.`), `--config <PATH>`, `--strict`
- `--format <text|mermaid|dot|json>` (varsayılan `text`)
- `-o, --output <PATH>` — standart çıktı yerine dosyaya yazar

#### `baseline`
Aşamalı ratchet geçişi için `rattle-baseline.json` üretir veya daraltır.
- `--root <PATH>` (varsayılan `.`), `--config <PATH>`, `--strict`
- `--output <PATH>` — varsayılan olarak `[ratchet].baseline` (`rattle-baseline.json`) kullanır
- `--update` — mevcut baseline'ı günceller; çözülen öğeleri çıkarır ve izin verilmedikçe büyümeyi reddeder
- `--allow-growth` — `--update` sırasında yeni öğelerin eklenmesine izin verir

#### `manifest`
Deterministik sıralı `contracts-manifest.json` (`schema_version = 1`) üretir.
- `--root <PATH>` (varsayılan `.`), `--config <PATH>`, `--strict`
- `-o, --output <PATH>` (varsayılan `contracts-manifest.json`)

#### `diff`
PR incelemesi için iki `contracts-manifest.json` anlık görüntüsünü karşılaştırır (`ContractAdded`, `ContractRemoved`, `PreconditionChanged`, `PostconditionChanged`, `InvariantChanged`, `ImplOnlyChanged`, `ProofStatusChanged` vb.).
- `<OLD> <NEW>` — eski ve yeni manifest JSON dosyalarının konumsal yolları
- `--format <md|json>` (varsayılan `md`)
- `--fail-on-removed` — `has_removed_contracts == true` ise çıkış kodu `1` ile sonlanır

#### `proptest` / `kani`
Manifest sözleşmelerinden çalıştırılabilir `proptest` testleri veya `#[cfg(kani)]` kanıt koşumları üretir.
- `--root <PATH>` (varsayılan `.`), `--config <PATH>`
- `--manifest <PATH>` — `--root` taramak yerine önceden üretilmiş manifest dosyasını okur
- `--crate-name <NAME>` — tespit edilen crate adını geçersiz kılar
- `--include-private` — üretilen testlere/koşumlara özel (`private`) işlevleri de dahil eder
- `--arbitrary` — bilinmeyen/özel parametre türleri için `arbitrary::Arbitrary` (`proptest`) veya `kani::any::<T>()` (`kani`) stratejisine geri döner
- `--type-binding <PARAM=TYPE>` — genel (generic) tip parametresini somut bir türe bağlar (tekrarlanabilir, ör. `--type-binding T=u32`)
- `-o, --output <PATH>` — standart çıktı yerine üretilen Rust kodunu dosyaya yazar

#### `verus` (`v0.6.0`)
Desteklenen saf/güvenli sözleşmeli öğeler için `use vstd::prelude::*;` ve `verus! { ... }` modülü üretir (`old(self).field`, `ret` -> `result`, `implies` -> `==>`, `#[spec_fn]` yardımcıları). Gövdesi erişilemeyen veya desteklenmeyen öğeler `external_body`/`admit()` eklenmeden `skipped` işaretlenir.
- `--include-private`, `--arbitrary`, `--type-binding <PARAM=TYPE>`, `-o, --output <PATH>`

#### `verify` (`v0.6.0` arka uçları)
`--backend <kani|creusot|flux|verus>` ve `--verifier-bin <PATH>` (`--kani-bin` korunur) ile `VerifierBackend` çalıştırır; `rattle.toml` içinde `[verify].verifier_bin` desteklenir. `creusot`/`flux`/`verus` `ProofStatus::Proved` kullanır (`BoundedProved` yalnızca `--unwind` ile Kani içindir) ve `audit_no_proof_escapes` kaçış kapılarını (`trusted`, `admit()`, `external_body`, `assume(false)`, `proof_assert!(false)`, `ensures(true)`) engeller.

#### `doctor`
Yerel `rustc`, `rustup` nightly (`rustc-dev`), `cargo-kani`, `cargo-creusot`, `cargo-flux`, `rustc-flux`, `verus`, `rattle.toml`, `rattle-baseline.json` ve `proptest` dev-bağımlılık durumunu kontrol eder.
- `--root <PATH>` (varsayılan `.`)

### Çıkış Kodları

| Kod | Anlamı |
| :---: | :--- |
| `0` | Başarılı (hata yok; kaldırılan sözleşme olmayan veya `--fail-on-removed` verilmeyen `diff`). |
| `1` | `check` içinde politika/kapsam hatası veya `diff --fail-on-removed` ile `has_removed_contracts == true` durumu. |
| `2` | Çalışma zamanı/CLI hatası: eksik `--config` dosyası, geçersiz TOML/JSON, geçersiz `--type-binding`, geçersiz `--changed-since` git ref'i, boyut/dosya sınırı aşımı veya reddedilen baseline büyümesi. |
