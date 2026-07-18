//! `std/io` native implementations.
//!
//! `std/io` is pure Axle over the libc stdio bindings (`std/ffi/libc/fs`)
//! plus the `axle_libc_stdin` runtime shim that `Scanner` binds by
//! `@link_name`; it declares no `#[axle_native]` stdlib symbols of its
//! own, so this module is intentionally empty.
