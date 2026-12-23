[English README](https://github.com/Veba-n/rattle-contracts/blob/main/README.md) · [Türkçe Ana Sayfa](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md)

# `rattle-contracts` Türkçe Dokümantasyon Merkezi

`rattle-contracts` (`v0.6.1`), stabil Rust projelerinde (`1.71+`) çalışma zamanı sözleşme kontrolleri, statik politika denetimi, aşamalı geçiş (ratchet), otomatik özellik testi üretimi ve Kani sınırlı model denetimi (`verify` + `ProofStatus`) sunan bir **Hibrit Design-by-Contract ve Biçimsel Doğrulama Köprüsü**dür.

> **Not:** Bu proje Anthropic'in Rattle (`anthropics/rattle`) projesinden esinlenmiş bağımsız bir topluluk projesidir; Anthropic ile bağlantılı değildir ve Anthropic tarafından onaylanmamıştır.

---

## Okuma Sırası: Nereden Başlamalısınız?

Hedefinize göre aşağıdaki okuma yolunu izleyebilirsiniz:

1. **Projeye yeni başlayanlar (ilk 15 dakika):**
   - Kurulum ve 30 saniyelik çalışan örnek için [Türkçe Ana Sayfa](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md).
   - Tüm öznitelikler (`#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[exempt]`), `old(...)`, `=>` ve `rattle.toml` anahtarları için [DSL ve CLI Rehberi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md).
2. **Mevcut / büyük bir kod tabanına kademeli geçiş yapanlar:**
   - Çoklu crate workspace ratchet, 50.000 satırlık eski repoda Faz 0..4 geçiş planı, `contracts 0.6.11` göçü ve GitHub Actions `SARIF v2.1.0` kurulumu için [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md).
3. **Gömülü (`#![no_std]`) ve bare-metal geliştiriciler:**
   - `thumbv6m-none-eabi` (`portable-atomic` + `custom-handler` + `log`/`defmt`), `thumbv7em-none-eabihf` (`tracing`) ve özel `ViolationHandler` örnekleri için [Kullanım Tarifleri](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) (Bölüm 4 ve 9).
4. **Mimariyi incelemek ve katkıda bulunmak isteyenler:**
   - 6 crate katmanı, `OldCapture` autoref uzmanlaşması, `__rattle_call_once`, `CHECKS_ENABLED`, `rattle-ir` (`schema_version = 1`), `proptest`/`kani` kod üretimi, güvenlik sınırları ve nightly `rattle-lint` için [Mimari Rehber](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/mimari.md).

---

## Türkçe Rehberler

| Belge | Odak Alanı | Kimler İçin? |
| :--- | :--- | :--- |
| [README.tr.md](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md) | Hızlı başlangıç, crate özeti, CLI özeti, feature/MSRV tablosu | Herkes |
| [dsl-rehberi.md](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/dsl-rehberi.md) | DSL söz dizimi, `kani` Mod A, `rattle.toml` (`[verify]`), `ProofStatus`, tam CLI bayrakları | Sözleşme yazan ve CI kuran geliştiriciler |
| [kullanim-tarifleri.md](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/kullanim-tarifleri.md) | Kopyalanabilir senaryolar, eski kod göçü, `#![no_std]`, `proptest`/`kani`/`verify`, CI, SSS | Takım liderleri, gömülü ve CI mühendisleri |
| [mimari.md](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/mimari.md) | İç tasarım, `#[cfg(kani)]` lowering, `ProofStatus`/IR/diff, geçişli kanıt önbelleği | Katkıda bulunanlar ve derin inceleme yapanlar |

## İngilizce Referans Belgeleri

İngilizce özgün belgelere doğrudan erişim için:

- [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md)
- [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md)
- [Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md)
- [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md)
- [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md)

## `v0.6.0` Doğrulama Matrisi Özeti

- **Hibrit katmanlar:** Çalışma zamanı (`runtime-checks-debug` / `runtime-checks`), statik politika (`check`), özellik tabanlı test (`proptest`), Kani CBMC sınırlı model denetimi (`kani` Mod A / `kani-contracts` Mod B + `verify` + `--require-proved`, [`.github/workflows/kani.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/kani.yml)) ve gerçek araçlarla engelleyici CI'da doğrulanan (pozitif + negatif mutant) tümdengelimli/inceltme köprüleri (`creusot`, `flux`, `verus`: [`creusot.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/creusot.yml), [`flux.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/flux.yml), [`verus.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/verus.yml)).
- **Platformlar:** Linux, macOS, Windows.
- **Derleyiciler ve MSRV:** Kütüphaneler `rustc 1.71+` (Edition 2021; `defmt` için `1.81+`), CLI `rustc 1.88+` (Edition 2024), `core-contracts` ve `rattle-lint` nightly.
- **Hedef mimariler:** `thumbv6m-none-eabi`, `thumbv7em-none-eabihf`, `wasm32-unknown-unknown`.
