//! `#[axle_native]` rejection messages and the `compile_error!` builder.
//!
//! Declared here so the wording lives in one canonical place rather than
//! inline at each guard — the same rule sema (`SemanticError::*`) and
//! codegen (`error::msg::*`) follow.

use proc_macro::TokenStream;
use syn::Error;

pub(crate) const ERR_ASYNC: &str =
    "#[axle_native] cannot wrap an `async fn` — `extern \"C\"` has no async ABI";
pub(crate) const ERR_EXPLICIT_ABI: &str =
    "#[axle_native] already emits `extern \"C\"`; remove the explicit ABI";
pub(crate) const ERR_DUP_EXPORT: &str =
    "#[axle_native] already emits `#[no_mangle]`; remove the `no_mangle` / `export_name` attribute";

/// Build a `compile_error!` token stream pointing at `tokens`, so the
/// diagnostic lands on the offending part of the user's function rather
/// than the macro call site.
pub(crate) fn compile_error(tokens: impl quote::ToTokens, message: &str) -> TokenStream {
    Error::new_spanned(tokens, message)
        .to_compile_error()
        .into()
}
