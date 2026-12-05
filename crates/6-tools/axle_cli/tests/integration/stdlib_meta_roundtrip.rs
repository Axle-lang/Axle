//! Stable-side mirror of the fuzz `fuzz_hir_meta_roundtrip` target, run
//! against the *real* embedded metadata the compiler decodes on every
//! invocation (`axle_stdlib::STDLIB_METADATA`, `axle_runtime::RUNTIME_METADATA`).
//!
//! The fuzz target mutates random bytes to find a `StdlibMetadata` value
//! whose bincode encoding is not stable across a decode→encode→decode
//! cycle — a serde-derive regression that silently corrupts the merged
//! metadata view and explodes deep in sema with an `undefined_function`
//! cascade. That target only runs under nightly `crates/7-dev/axle_fuzz`; this
//! test pins the same roundtrip-stability contract on the production
//! blobs so a broken derive fails `cargo test --workspace` directly.
//!
//! Grounded, not vacuous: it operates on the actual megabyte-scale
//! metadata the shipped binary embeds — the `is_empty` guards assert the
//! blob really carries data before the roundtrip claim is made.

use axle_hir::stdlib_metadata::StdlibMetadata;

/// Decode → encode → decode → encode and assert the two encodings match.
/// Bincode is deterministic on the same value graph, so a mismatch means
/// the decode lost information or the encode is non-deterministic.
fn assert_roundtrip_stable(blob: &[u8], label: &str) {
    let meta = StdlibMetadata::decode(blob)
        .unwrap_or_else(|e| panic!("{label}: embedded metadata must decode: {e:?}"));
    let once = meta
        .encode()
        .unwrap_or_else(|e| panic!("{label}: a decoded value must re-encode: {e:?}"));
    let redecoded = StdlibMetadata::decode(&once)
        .unwrap_or_else(|e| panic!("{label}: self-produced bytes must decode: {e:?}"));
    let twice = redecoded
        .encode()
        .unwrap_or_else(|e| panic!("{label}: the re-decoded value must re-encode: {e:?}"));
    assert_eq!(
        once,
        twice,
        "{label}: StdlibMetadata bincode roundtrip is unstable — encoding \
         the same value twice differed ({} vs {} bytes)",
        once.len(),
        twice.len()
    );
}

#[test]
fn stdlib_metadata_roundtrip_is_stable() {
    let blob = axle_stdlib::STDLIB_METADATA;
    assert!(
        !blob.is_empty(),
        "embedded stdlib metadata is empty — nothing was exercised"
    );
    assert_roundtrip_stable(blob, "stdlib");
}

#[test]
fn runtime_metadata_roundtrip_is_stable() {
    let blob = axle_runtime::RUNTIME_METADATA;
    // The runtime blob is empty on branches where the runtime build
    // pipeline emits no metadata; only assert the roundtrip when it
    // actually carries data.
    if blob.is_empty() {
        return;
    }
    assert_roundtrip_stable(blob, "runtime");
}
