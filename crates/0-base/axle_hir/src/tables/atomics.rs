//! `AtomicLowering` — the stdlib atomic-cell method → hardware atomic table.
//!
//! `AtomicI32`, `AtomicI64` and `AtomicBoolean` keep their value in a boxed cell
//! whose address is the handle an Axle object carries. Each of their methods is
//! one hardware atomic on that cell, so a call through the native shim buys a
//! function call and a null test around what is a single instruction. Sema
//! stamps the matching [`AtomicLowering`] on the method's `extern "C"` stub and
//! codegen emits the instruction at the call site, guarded by the same null
//! test the shim performs.
//!
//! The table lives apart from the `HirFunction` it is stamped on: the symbols it
//! keys on are `axle_common::abi::atomic_symbol`'s, and this is the one place the
//! symbol → operation mapping is read. It is a sibling of
//! [`IntrinsicLowering`](super::intrinsics::IntrinsicLowering) rather than a
//! variant of it: an intrinsic is a pure function of its operand, and a
//! pure-call whitelist is derived from exactly that table, which an operation
//! on shared memory must never join.

use axle_common::abi::atomic_symbol;

/// How wide the cell an atomic method operates on is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AtomicCell {
    /// A 32-bit integer (`AtomicI32`).
    I32,
    /// A 64-bit integer (`AtomicI64`).
    I64,
    /// A one-byte flag (`AtomicBoolean`): LLVM has no atomic `i1`, so the cell
    /// is read and written as `i8`.
    Flag,
}

/// What one atomic method does to its cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AtomicOperation {
    /// `get` — read the value.
    Load,
    /// `set` — write the value, answering nothing.
    Store,
    /// `incrementAndGet` — add one, answering the new value.
    Increment,
    /// `decrementAndGet` — subtract one, answering the new value.
    Decrement,
    /// `addAndGet` — add the operand, answering the new value.
    AddDelta,
    /// `compareAndSet` — store the replacement when the cell holds the
    /// expected value, answering whether it did.
    CompareExchange,
    /// `swap` — store the operand, answering the value it replaced.
    Exchange,
}

impl AtomicOperation {
    /// How many arguments follow the receiver handle.
    pub fn operand_count(self) -> usize {
        match self {
            Self::Load | Self::Increment | Self::Decrement => 0,
            Self::Store | Self::AddDelta | Self::Exchange => 1,
            Self::CompareExchange => 2,
        }
    }
}

/// A direct-to-hardware-atomic lowering for one stdlib atomic method.
///
/// Stamped by sema on the method's `extern "C"` stub; the criterion is the
/// `//!`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AtomicLowering {
    /// The width of the cell the method operates on.
    pub cell: AtomicCell,
    /// What the method does to it.
    pub operation: AtomicOperation,
}

impl AtomicLowering {
    /// Classify the `@link` symbol of a stdlib atomic method, or `None` when it
    /// is not one of them (which keeps the `call` into the native shim).
    pub fn for_symbol(symbol: &str) -> Option<Self> {
        use AtomicCell::{Flag, I32, I64};
        use AtomicOperation::{
            AddDelta, CompareExchange, Decrement, Exchange, Increment, Load, Store,
        };
        let (cell, operation) = match symbol {
            atomic_symbol::I32_GET => (I32, Load),
            atomic_symbol::I32_SET => (I32, Store),
            atomic_symbol::I32_INCREMENT_AND_GET => (I32, Increment),
            atomic_symbol::I32_DECREMENT_AND_GET => (I32, Decrement),
            atomic_symbol::I32_ADD_AND_GET => (I32, AddDelta),
            atomic_symbol::I32_COMPARE_AND_SET => (I32, CompareExchange),
            atomic_symbol::I32_SWAP => (I32, Exchange),
            atomic_symbol::I64_GET => (I64, Load),
            atomic_symbol::I64_SET => (I64, Store),
            atomic_symbol::I64_INCREMENT_AND_GET => (I64, Increment),
            atomic_symbol::I64_DECREMENT_AND_GET => (I64, Decrement),
            atomic_symbol::I64_ADD_AND_GET => (I64, AddDelta),
            atomic_symbol::I64_COMPARE_AND_SET => (I64, CompareExchange),
            atomic_symbol::I64_SWAP => (I64, Exchange),
            atomic_symbol::BOOLEAN_GET => (Flag, Load),
            atomic_symbol::BOOLEAN_SET => (Flag, Store),
            atomic_symbol::BOOLEAN_COMPARE_AND_SET => (Flag, CompareExchange),
            _ => return None,
        };
        Some(Self { cell, operation })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_for_symbol_names_the_cell_and_operation() {
        assert_eq!(
            AtomicLowering::for_symbol(atomic_symbol::I64_ADD_AND_GET),
            Some(AtomicLowering {
                cell: AtomicCell::I64,
                operation: AtomicOperation::AddDelta,
            })
        );
        assert_eq!(
            AtomicLowering::for_symbol(atomic_symbol::BOOLEAN_COMPARE_AND_SET),
            Some(AtomicLowering {
                cell: AtomicCell::Flag,
                operation: AtomicOperation::CompareExchange,
            })
        );
    }

    #[test]
    fn test_for_symbol_leaves_the_constructor_and_release_on_the_call_path() {
        assert_eq!(
            AtomicLowering::for_symbol("__axle_stdlib_concurrent_AtomicI32_new"),
            None
        );
        assert_eq!(
            AtomicLowering::for_symbol("__axle_stdlib_concurrent_AtomicI32___release"),
            None
        );
        assert_eq!(AtomicLowering::for_symbol("sqrt"), None);
    }
}
