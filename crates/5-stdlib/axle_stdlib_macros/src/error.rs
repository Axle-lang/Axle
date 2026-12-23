//! `#[axle_native]` rejection messages.
//!
//! Declared here so the wording lives in one canonical place rather than
//! inline at each guard — the same rule sema (`SemanticError::*`) and
//! codegen (`error::msg::*`) follow.

pub(crate) const ERR_ASYNC: &str =
    "#[axle_native] cannot wrap an `async fn` — `extern \"C\"` has no async ABI";
pub(crate) const ERR_CONST: &str =
    "#[axle_native] cannot wrap a `const fn` — the expansion `extern \"C\"` precedes the qualifier";
pub(crate) const ERR_UNSAFE: &str =
    "#[axle_native] cannot wrap an `unsafe fn` — the exported shim is a safe `extern \"C\"` function";
pub(crate) const ERR_GENERIC: &str =
    "#[axle_native] cannot wrap a generic fn — a C symbol has no type parameters";
pub(crate) const ERR_EXPLICIT_ABI: &str =
    "#[axle_native] already emits `extern \"C\"`; remove the explicit ABI";
pub(crate) const ERR_DUP_EXPORT: &str =
    "#[axle_native] already emits `#[no_mangle]`; remove the `no_mangle` / `export_name` attribute";
