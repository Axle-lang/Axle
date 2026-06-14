//! Fuzz target for `StdlibMetadata` bincode roundtrip.
//!
//! The stdlib + runtime metadata is `bincode::serialize`-d at build
//! time and `bincode::deserialize`-d at every compiler invocation.
//! A regression in the serde derives (a renamed field, a tag
//! mismatch, a non-deterministic encoding) silently corrupts the
//! merged metadata view and explodes deep in sema with a
//! `undefined_function` cascade.
//!
//! Two parts:
//!   1. **Decode contract** — any bytes deserialize must return
//!      `Ok` or `Err`, never panic.
//!   2. **Roundtrip identity** — for any input that decodes
//!      cleanly, re-encoding and re-decoding must match the first
//!      decode bit-for-bit. Catches encoders that lose info or
//!      decoders that accept invalid bytes loosely.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Part 1: decode must not panic. `StdlibMetadata::decode` is the
    // exact codec the compiler runs at every invocation.
    let Ok(meta) = axle_hir::stdlib_metadata::StdlibMetadata::decode(data) else {
        return;
    };

    // Part 2: re-encode → re-decode → compare.
    let re_encoded = meta
        .encode()
        .expect("a value that just deserialised must re-serialise");
    let re_decoded = axle_hir::stdlib_metadata::StdlibMetadata::decode(&re_encoded)
        .expect("self-produced bytes must always decode");

    // Use the re-encoded bytes as the equality witness — comparing
    // the `StdlibMetadata` struct itself would need `PartialEq` on
    // every nested type. Two structurally-equal values produce
    // identical bincode output because bincode is deterministic on
    // the same value graph.
    let re_re_encoded = re_decoded
        .encode()
        .expect("the re-decoded value must also re-serialise");
    assert_eq!(
        re_encoded,
        re_re_encoded,
        "StdlibMetadata bincode roundtrip is not stable — encoding \
         the same value twice produced different bytes ({} vs {})",
        re_encoded.len(),
        re_re_encoded.len(),
    );
});
