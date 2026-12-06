//! User-facing diagnostic strings for the stdlib FFI surface.
//!
//! The single home for the human-readable messages a `native/*.rs`
//! shim raises through `AxleException::raise`, so a message format is
//! defined once and never drifts across the shims that reuse it.
//! `native::errors` carries the Rust-internal `AxleError` typing with the
//! wording of its own variants; the handle accessors in `native::handles`
//! pull their invalid-handle message from here.

/// Built when a handle is null / invalid. Pairs `class` to
/// disambiguate (`"invalid File handle"`, `"invalid Socket handle"`,
/// …).
pub fn invalid_handle_for(class: &str) -> String {
    format!("invalid {} handle", class)
}
