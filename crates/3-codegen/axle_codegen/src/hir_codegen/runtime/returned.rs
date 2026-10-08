//! The value a runtime call returned, read at the kind its site expects.
//!
//! A runtime symbol's return kind is a fact of its `abi::runtime_fn` row and of
//! the runtime's `extern "C"`, and a site reading the value states which kind
//! it holds it at. The refusal is worded once — `msg::runtime_basic_call_returned_void`
//! for a call that produced nothing, `msg::runtime_return_wrong_kind` for one
//! that produced another kind — and names the symbol the caller passes from
//! `axle_common::abi`, so a renamed symbol cannot leave a stale name in the
//! diagnostic.
//!
//! Entry: a call site or its value, and the symbol it called. Exit: the value
//! at the requested kind, or a `CodegenError::Internal` naming the symbol.

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{CallSite, FromValue, Int, Pointer, Value};

use crate::error::{internal_err, msg, CodegenError};

/// A kind a runtime call's value is read at, with the word its refusal uses.
pub(in crate::hir_codegen) trait RuntimeReturn<'ctx>:
    FromValue<'ctx>
{
    /// What the refusal says the site expected.
    const KIND: msg::ReturnKind;
}

impl<'ctx> RuntimeReturn<'ctx> for Int<'ctx> {
    const KIND: msg::ReturnKind = msg::ReturnKind::Integer;
}

impl<'ctx> RuntimeReturn<'ctx> for Pointer<'ctx> {
    const KIND: msg::ReturnKind = msg::ReturnKind::Pointer;
}

/// The value `site`'s call to `symbol` returned, at kind `K`.
///
/// # Errors
/// `msg::runtime_basic_call_returned_void` when the callee returned nothing,
/// and [`narrow`]'s refusal when it returned another kind.
pub(in crate::hir_codegen) fn of_call<'ctx, K: RuntimeReturn<'ctx>>(
    site: CallSite<'ctx>,
    symbol: &str,
) -> Result<K, CodegenError> {
    let value = downcast::call_site_basic(site)
        .ok_or_else(|| internal_err(msg::runtime_basic_call_returned_void(symbol)))?;
    narrow(value, symbol)
}

/// `value`, which a call to `symbol` returned, at kind `K`.
///
/// # Errors
/// `msg::runtime_return_wrong_kind` when the value is of another kind.
pub(in crate::hir_codegen) fn narrow<'ctx, K: RuntimeReturn<'ctx>>(
    value: Value<'ctx>,
    symbol: &str,
) -> Result<K, CodegenError> {
    K::from_value(value).ok_or_else(|| {
        internal_err(msg::runtime_return_wrong_kind(
            symbol,
            K::KIND,
            value.repr(),
        ))
    })
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_common::IntBits;

    use axle_codegen_kernel::ir::Context;

    use super::*;

    /// An integer the site reads as one comes back unchanged.
    #[test]
    fn test_narrow_integer_return_at_integer_is_ok() {
        let context = Context::new();
        let count: Value = context.types().int(IntBits::B64).const_zero().into();
        let read = narrow::<Int>(count, symbol::JOIN_COUNT);
        assert!(read.is_ok(), "an i64 return read as an integer: {read:?}");
    }

    /// An integer the site reads as a pointer is refused, and the refusal names
    /// the symbol and both kinds.
    #[test]
    fn test_narrow_integer_return_at_pointer_names_the_symbol() {
        let context = Context::new();
        let count: Value = context.types().int(IntBits::B64).const_zero().into();
        let err = narrow::<Pointer>(count, symbol::JOIN_COUNT)
            .expect_err("an i64 return read as a pointer must be refused");
        match err {
            CodegenError::Internal { message } => assert_eq!(
                message,
                msg::runtime_return_wrong_kind(symbol::JOIN_COUNT, msg::ReturnKind::Pointer, "i64")
            ),
            other => panic!("a wrong-kind return is an internal error, got {other:?}"),
        }
    }
}
