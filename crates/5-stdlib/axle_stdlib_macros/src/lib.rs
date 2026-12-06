//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: nothing in-workspace.
//!
//! Proc-macros that back the Axle stdlib FFI layer.
//!
//! The sole entry point today is `#[axle_native]`, which marks a
//! plain Rust function as an Axle stdlib FFI export. The macro
//! expands to `#[no_mangle] pub extern "C" fn …` so the symbol
//! ends up in the static archive with the name the function was
//! declared under. Type-level coherence between the function's
//! signature and the matching `extern "C" fn` in an `.axle` file is
//! `axle_stdlib/build.rs`'s job — the macro itself stays dumb so
//! it fails loud at cargo-check time when misused without
//! duplicating the validator.

use proc_macro::TokenStream;
use syn::token::Pub;
use syn::Visibility;

mod error;
mod export_attribute;
use error::{compile_error, ERR_ASYNC, ERR_DUP_EXPORT, ERR_EXPLICIT_ABI};
use export_attribute::is_export_attribute;

/// Mark a Rust function as an Axle stdlib FFI export.
///
/// Expands `#[axle_native] fn foo(x: i32) -> i64 { … }` into
/// `#[no_mangle] pub extern "C" fn foo(x: i32) -> i64 { … }`.
///
/// Preserves the original visibility modifier when one is present
/// (the `pub` on `extern "C"` is additive — `pub` functions stay
/// `pub`, `pub(crate)` / private functions are promoted to `pub`).
///
/// The macro does **not** mangle the function name — the caller
/// must follow the convention
/// `__axle_stdlib_{module}_{ClassName}_{method}`. A wrong name
/// surfaces as a coherence error at `cargo build -p axle_stdlib`
/// time.
#[proc_macro_attribute]
pub fn axle_native(_attr: TokenStream, item: TokenStream) -> TokenStream {
    // Re-parse the annotated item as a function definition. If it's
    // anything else (impl method, const, struct) `syn` will emit a
    // compile error pointing at the original span.
    let mut func: syn::ItemFn = match syn::parse(item) {
        Ok(f) => f,
        Err(e) => return e.to_compile_error().into(),
    };

    // The macro emits `#[no_mangle] pub extern "C" <sig>`. Reject inputs
    // where that expansion would be invalid or duplicated, with a pointed
    // error rather than a confusing downstream failure on the synthesised
    // tokens.
    if let Some(async_tok) = func.sig.asyncness {
        return compile_error(async_tok, ERR_ASYNC);
    }
    if let Some(abi) = &func.sig.abi {
        return compile_error(abi, ERR_EXPLICIT_ABI);
    }
    if let Some(attr) = func.attrs.iter().find(|a| is_export_attribute(a)) {
        return compile_error(attr, ERR_DUP_EXPORT);
    }

    // Strip any pre-existing visibility — we always emit `pub` so the
    // symbol is reachable from the static archive.
    func.vis = Visibility::Public(Pub::default());

    let attrs = &func.attrs;
    let sig = &func.sig;
    let block = &func.block;

    let expanded = quote::quote! {
        #(#attrs)*
        #[no_mangle]
        pub extern "C" #sig #block
    };
    expanded.into()
}
