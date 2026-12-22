//! Canonical contract Intermediate Representation (IR), deterministic JSON
//! manifest, PR diff engine, and call-boundary graph for `rattle-contracts`.
//!
//! # Modules
//!
//! - [`manifest`] — Deterministic [`ContractManifest`] schema, item metadata
//!   ([`ContractItem`], [`ContractStatus`], [`ItemKind`], [`Visibility`]),
//!   exemption records, and JSON serialization.
//! - [`diff`] — Semantic PR diffing ([`diff_manifests`], [`ManifestDiff`],
//!   [`DiffKind`]) separating contract changes from implementation-only edits
//!   ([`DiffKind::ImplOnlyChanged`]) and flagging removed contracts.
//! - [`graph`] — Interprocedural contract boundary analysis
//!   ([`build_boundary_map`], [`BoundaryMap`], [`BoundaryFinding`]).
//!
//! # `schema_version = 1` Compatibility
//!
//! All serialized artifacts (`ContractManifest`, `ManifestDiff`, `BoundaryMap`)
//! share schema version `1` ([`MANIFEST_SCHEMA_VERSION`] and
//! [`BOUNDARY_MAP_SCHEMA_VERSION`]):
//!
//! - [`ContractManifest::from_json`] enforces `schema_version == 1` via
//!   [`validate_schema_version`] while applying `#[serde(default)]` to additive
//!   fields so manifests emitted by `v0.3.x` continue to deserialize cleanly.
//! - [`ManifestDiff`] defaults missing `schema_version` fields to `1` during
//!   deserialization.
//! - [`BoundaryMap`] emits `schema_version = 1` for CI/tooling consumers.
//!
//! # Examples
//!
//! ## `ContractManifest` JSON Roundtrip
//!
//! ```rust
//! use rattle_ir::{ContractManifest, ContractStatus, MANIFEST_SCHEMA_VERSION};
//!
//! let v0_3_json = r#"{
//!     "schema_version": 1,
//!     "workspace_root": ".",
//!     "items": [
//!         {
//!             "id": "demo::withdraw",
//!             "kind": "fn",
//!             "visibility": "pub",
//!             "file": "src/lib.rs",
//!             "line": 12,
//!             "signature": "pub fn withdraw(amount: u64) -> u64",
//!             "status": "contracted",
//!             "opaque": false,
//!             "requires": ["amount > 0"],
//!             "ensures": ["ret <= amount"],
//!             "body_hash": "0123456789abcdef"
//!         }
//!     ]
//! }"#;
//!
//! let parsed = ContractManifest::from_json(v0_3_json).expect("valid v1 manifest");
//! assert_eq!(parsed.schema_version, MANIFEST_SCHEMA_VERSION);
//! assert_eq!(parsed.items[0].status, ContractStatus::Contracted);
//!
//! let rebuilt = ContractManifest::new(".", parsed.items.clone(), 0, 0);
//! let pretty = rebuilt.to_json_pretty().expect("serialize");
//! let roundtripped = ContractManifest::from_json(&pretty).expect("roundtrip");
//! assert_eq!(rebuilt, roundtripped);
//! assert_eq!(roundtripped.summary.contracted, 1);
//! ```
//!
//! ## Diffing Two Manifests with `diff_manifests`
//!
//! ```rust
//! use rattle_ir::{diff_manifests, ContractManifest, DiffKind};
//!
//! let old_json = r#"{
//!     "schema_version": 1,
//!     "workspace_root": ".",
//!     "items": [{
//!         "id": "demo::charge",
//!         "kind": "fn",
//!         "visibility": "pub",
//!         "file": "src/lib.rs",
//!         "line": 10,
//!         "signature": "pub fn charge(x: u64) -> u64",
//!         "status": "contracted",
//!         "opaque": false,
//!         "requires": ["x > 0"],
//!         "ensures": ["ret >= x"],
//!         "body_hash": "aaaa000000000001"
//!     }]
//! }"#;
//!
//! let new_json = r#"{
//!     "schema_version": 1,
//!     "workspace_root": ".",
//!     "items": [{
//!         "id": "demo::charge",
//!         "kind": "fn",
//!         "visibility": "pub",
//!         "file": "src/lib.rs",
//!         "line": 10,
//!         "signature": "pub fn charge(x: u64) -> u64",
//!         "status": "contracted",
//!         "opaque": false,
//!         "requires": ["x > 0"],
//!         "ensures": ["ret > 0"],
//!         "body_hash": "aaaa000000000002"
//!     }]
//! }"#;
//!
//! let old = ContractManifest::from_json(old_json).expect("old manifest");
//! let new = ContractManifest::from_json(new_json).expect("new manifest");
//! let diff = diff_manifests(&old, &new);
//!
//! assert!(!diff.has_removed_contracts);
//! assert_eq!(diff.entries.len(), 1);
//! assert_eq!(diff.entries[0].kinds, vec![DiffKind::PostconditionChanged]);
//! ```

pub mod diff;
pub mod graph;
pub mod manifest;

pub use diff::{diff_manifests, DiffEntry, DiffKind, ManifestDiff};
pub use graph::{
    build_boundary_map, BoundaryEdge, BoundaryFinding, BoundaryFindingKind, BoundaryMap,
    BoundaryNode, BoundarySummary, BOUNDARY_MAP_SCHEMA_VERSION,
};
pub use manifest::{
    validate_schema_version, ContractItem, ContractManifest, ContractStatus, ExemptionInfo,
    ItemKind, ManifestSummary, ParamSpec, ProofInfo, ProofStatus, Visibility,
    MANIFEST_SCHEMA_VERSION,
};

/// Deterministic 64-bit FNV-1a hash formatted as 16 lowercase hex chars.
///
/// ```rust
/// use rattle_ir::fnv1a_hex;
///
/// let h1 = fnv1a_hex("amount > 0");
/// let h2 = fnv1a_hex("amount >= 0");
/// assert_eq!(h1.len(), 16);
/// assert_eq!(h1, fnv1a_hex("amount > 0"));
/// assert_ne!(h1, h2);
/// ```
#[must_use]
pub fn fnv1a_hex(input: &str) -> String {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_is_deterministic() {
        assert_eq!(fnv1a_hex("amount > 0"), fnv1a_hex("amount > 0"));
        assert_ne!(fnv1a_hex("amount > 0"), fnv1a_hex("amount >= 0"));
        assert_eq!(fnv1a_hex("").len(), 16);
    }
}
