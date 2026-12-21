pub mod diff;
pub mod graph;
pub mod manifest;

pub use diff::{DiffEntry, DiffKind, ManifestDiff, diff_manifests};
pub use graph::{
    BOUNDARY_MAP_SCHEMA_VERSION, BoundaryEdge, BoundaryFinding, BoundaryFindingKind, BoundaryMap,
    BoundaryNode, BoundarySummary, build_boundary_map,
};
pub use manifest::{
    ContractItem, ContractManifest, ContractStatus, ExemptionInfo, ItemKind,
    MANIFEST_SCHEMA_VERSION, ManifestSummary, ParamSpec, Visibility,
};

/// Deterministic 64-bit FNV-1a hash formatted as 16 lowercase hex chars.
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
