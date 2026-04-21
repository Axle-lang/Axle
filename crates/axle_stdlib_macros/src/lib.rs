//! Proc-macros that back the Axle stdlib FFI layer.
//!
//! Audit `AXLE_STDLIB_REFONTE.md` §5.3, §15.
//!
//! The sole entry point today is `#[axle_native]`, which marks a
//! plain Rust function as an Axle stdlib FFI export. The macro
//! expands to `#[no_mangle] pub extern "C" fn …` so the symbol
//! ends up in the static archive with the name the function was
//! declared under. Any type-level coherence check between the
//! function's signature and the matching `native fn` in an
//! `.axle` file is the responsibility of the `axle_stdlib`
//! crate's `build.rs` (audit §5.5) — the macro itself is
//! intentionally dumb so it fails loud at cargo-check time when
//! misused but does not duplicate the validator's work.

use proc_macro::TokenStream;

/// Mark a Rust function as an Axle stdlib FFI export.
///
/// Expands `#[axle_native] fn foo(x: i32) -> i64 { … }` into
/// `#[no_mangle] pub extern "C" fn foo(x: i32) -> i64 { … }`.
///
/// Preserves the original visibility modifier when one is present
/// (the `pub` on `extern "C"` is additive — `pub` functions stay
/// `pub`, `pub(crate)` / private functions are promoted to `pub`).
///
/// The macro does **not** mangle the function name — the caller is
/// expected to follow the convention
/// `__axle_stdlib_{module}_{ClassName}_{method}` (audit §7). A
/// wrong name surfaces as a coherence error at
/// `cargo build -p axle_stdlib` time.
#[proc_macro_attribute]
pub fn axle_native(_attr: TokenStream, item: TokenStream) -> TokenStream {
    // Re-parse the annotated item as a function definition. If it's
    // anything else (impl method, const, struct) `syn` will emit a
    // compile error pointing at the original span.
    let func: syn::ItemFn = match syn::parse(item) {
        Ok(f) => f,
        Err(e) => return e.to_compile_error().into(),
    };

    // Strip any pre-existing visibility — we always emit `pub` so the
    // symbol is reachable from the static archive.
    let mut func = func;
    func.vis = syn::Visibility::Public(syn::token::Pub::default());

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
