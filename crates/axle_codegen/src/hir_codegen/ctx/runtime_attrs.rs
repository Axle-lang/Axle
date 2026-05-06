//! LLVM function attributes for runtime externs whose observable
//! effects are narrower than "may read and write arbitrary memory
//! and unwind". Today this covers the polling-model exception-state
//! readers and a couple of helpers the codegen calls in the hot
//! post-call path.

use inkwell::context::Context;

/// Apply LLVM function attributes to runtime externs whose
/// observable effects are narrower than "may read and write
/// arbitrary memory and unwind". Today this covers the
/// polling-model exception-state readers + a couple of helpers
/// that the codegen calls in the hot post-call path.
///
/// The attribute is attached at first declaration only;
/// `declare_runtime_fn` short-circuits on subsequent lookups and
/// returns the already-attributed function. Symbols not in the
/// purity set keep the LLVM default (pessimistic, conservative).
///
/// LLVM 18 dropped the legacy `readonly` function-attribute name
/// in favour of `memory(read)`, which inkwell 0.6 doesn't expose
/// via a typed builder. We therefore only apply `nounwind` here —
/// it lets LLVM fold the calls across throwing user-fn calls in
/// the same basic block and avoid emitting unwind-table entries
/// for them. CSE / LICM gains from `memory(read)` will land when
/// the bumped inkwell exposes the attribute (or via raw
/// `LLVMAddAttributeAtIndex` / `llvm-sys` if we go direct).
pub(super) fn apply_runtime_purity_attrs<'ctx>(
    ctx: &'ctx Context,
    symbol: &str,
    fn_val: inkwell::values::FunctionValue<'ctx>,
) {
    use axle_common::abi::symbol as sym;
    // The polling readers + `axle_take_exception` are guaranteed
    // never to unwind. `axle_unhandled_exception` aborts the
    // process (`-> !`) — also nounwind in the LLVM sense (it
    // never returns AT ALL, which is a strict subset of "doesn't
    // unwind"; we additionally tag it `noreturn` below so LLVM
    // can drop everything dominated by the call.
    // `nounwind`: function never unwinds. Polling primitives never
    // throw; libc allocators never throw either (they return null on
    // failure). Marking them lets LLVM elide unwind-table entries
    // and fold calls across throwing user-fn calls in the same BB.
    let is_nounwind = matches!(
        symbol,
        s if s == sym::HAS_EXCEPTION
            || s == sym::CURRENT_EXCEPTION
            || s == sym::CURRENT_EXCEPTION_CLASS_ID
            || s == sym::TAKE_EXCEPTION
            || s == sym::UNHANDLED_EXCEPTION
            || s == sym::MALLOC
            || s == sym::CALLOC
            || s == sym::FREE
    );
    if is_nounwind {
        let nounwind_kind = inkwell::attributes::Attribute::get_named_enum_kind_id("nounwind");
        if nounwind_kind != 0 {
            let attr = ctx.create_enum_attribute(nounwind_kind, 0);
            fn_val.add_attribute(inkwell::attributes::AttributeLoc::Function, attr);
        }
    }
    // `noreturn`: function never returns control to the caller.
    // `axle_unhandled_exception` aborts the process unconditionally,
    // so anything emitted after the call is dead. The IR site
    // already follows it with `unreachable`, but tagging the function
    // itself lets LLVM elide cleanup code dominated by the call even
    // when the caller is inlined into another function.
    if symbol == sym::UNHANDLED_EXCEPTION {
        let noreturn_kind = inkwell::attributes::Attribute::get_named_enum_kind_id("noreturn");
        if noreturn_kind != 0 {
            let attr = ctx.create_enum_attribute(noreturn_kind, 0);
            fn_val.add_attribute(inkwell::attributes::AttributeLoc::Function, attr);
        }
    }
    // `noalias` on the return value: each call returns a pointer
    // that is provably distinct from every other live pointer
    // (libc allocator semantics). Without this, LLVM's alias
    // analysis must assume two `calloc` results in the same
    // function may overlap, blocking vectorisation of
    // `arr_a[i] = arr_b[i] * arr_c[i]` style loops at -O2.
    //
    // libc declares `malloc` / `calloc` as `__attribute__((malloc))`
    // which implies returning a noalias pointer; LLVM's frontend
    // for C code translates that to `noalias` on the return. Our
    // codegen-emitted declarations don't go through clang, so we
    // re-attach the attribute manually here.
    let returns_noalias = matches!(symbol, s if s == sym::MALLOC || s == sym::CALLOC);
    if returns_noalias {
        let noalias_kind = inkwell::attributes::Attribute::get_named_enum_kind_id("noalias");
        if noalias_kind != 0 {
            let attr = ctx.create_enum_attribute(noalias_kind, 0);
            fn_val.add_attribute(inkwell::attributes::AttributeLoc::Return, attr);
        }
    }
}
