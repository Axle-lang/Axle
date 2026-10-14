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

/// How strongly one atomic method orders the memory around its access.
///
/// Narrower than the back end's vocabulary on purpose: only the orderings a
/// stdlib method names are representable, and a variant a method's operation
/// refuses (a release load, an acquire store) is excluded by the symbol table
/// rather than by a check at the emission site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AtomicOrdering {
    /// Acquire and release, plus one total order across every such access —
    /// what a method that states no ordering of its own carries.
    SequentiallyConsistent,
    /// A load that sees everything the matching release store wrote before it.
    Acquire,
    /// A store that publishes everything the thread wrote before it.
    Release,
    /// A read-modify-write that both observes and publishes.
    AcquireRelease,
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
    /// How strongly the access orders the memory around it.
    pub ordering: AtomicOrdering,
}

impl AtomicLowering {
    /// Classify the `@link` symbol of a stdlib atomic method, or `None` when it
    /// is not one of them (which keeps the `call` into the native shim).
    pub fn for_symbol(symbol: &str) -> Option<Self> {
        use AtomicCell::{Flag, I32, I64};
        use AtomicOperation::{
            AddDelta, CompareExchange, Decrement, Exchange, Increment, Load, Store,
        };
        use AtomicOrdering::{Acquire, AcquireRelease, Release, SequentiallyConsistent as SeqCst};
        let (cell, operation, ordering) = match symbol {
            atomic_symbol::I32_GET => (I32, Load, SeqCst),
            atomic_symbol::I32_SET => (I32, Store, SeqCst),
            atomic_symbol::I32_INCREMENT_AND_GET => (I32, Increment, SeqCst),
            atomic_symbol::I32_DECREMENT_AND_GET => (I32, Decrement, SeqCst),
            atomic_symbol::I32_ADD_AND_GET => (I32, AddDelta, SeqCst),
            atomic_symbol::I32_COMPARE_AND_SET => (I32, CompareExchange, SeqCst),
            atomic_symbol::I32_SWAP => (I32, Exchange, SeqCst),
            atomic_symbol::I32_GET_ACQUIRE => (I32, Load, Acquire),
            atomic_symbol::I32_SET_RELEASE => (I32, Store, Release),
            atomic_symbol::I32_COMPARE_AND_SET_ACQ_REL => (I32, CompareExchange, AcquireRelease),
            atomic_symbol::I64_GET => (I64, Load, SeqCst),
            atomic_symbol::I64_SET => (I64, Store, SeqCst),
            atomic_symbol::I64_INCREMENT_AND_GET => (I64, Increment, SeqCst),
            atomic_symbol::I64_DECREMENT_AND_GET => (I64, Decrement, SeqCst),
            atomic_symbol::I64_ADD_AND_GET => (I64, AddDelta, SeqCst),
            atomic_symbol::I64_COMPARE_AND_SET => (I64, CompareExchange, SeqCst),
            atomic_symbol::I64_SWAP => (I64, Exchange, SeqCst),
            atomic_symbol::I64_GET_ACQUIRE => (I64, Load, Acquire),
            atomic_symbol::I64_SET_RELEASE => (I64, Store, Release),
            atomic_symbol::I64_COMPARE_AND_SET_ACQ_REL => (I64, CompareExchange, AcquireRelease),
            atomic_symbol::BOOLEAN_GET => (Flag, Load, SeqCst),
            atomic_symbol::BOOLEAN_SET => (Flag, Store, SeqCst),
            atomic_symbol::BOOLEAN_COMPARE_AND_SET => (Flag, CompareExchange, SeqCst),
            atomic_symbol::BOOLEAN_GET_ACQUIRE => (Flag, Load, Acquire),
            atomic_symbol::BOOLEAN_SET_RELEASE => (Flag, Store, Release),
            atomic_symbol::BOOLEAN_COMPARE_AND_SET_ACQ_REL => {
                (Flag, CompareExchange, AcquireRelease)
            }
            _ => return None,
        };
        Some(Self {
            cell,
            operation,
            ordering,
        })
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
                ordering: AtomicOrdering::SequentiallyConsistent,
            })
        );
        assert_eq!(
            AtomicLowering::for_symbol(atomic_symbol::BOOLEAN_COMPARE_AND_SET),
            Some(AtomicLowering {
                cell: AtomicCell::Flag,
                operation: AtomicOperation::CompareExchange,
                ordering: AtomicOrdering::SequentiallyConsistent,
            })
        );
    }

    #[test]
    fn test_for_symbol_ordering_variants_carry_their_ordering() {
        let ordering_of =
            |symbol| AtomicLowering::for_symbol(symbol).map(|l| (l.operation, l.ordering));
        assert_eq!(
            ordering_of(atomic_symbol::I32_GET_ACQUIRE),
            Some((AtomicOperation::Load, AtomicOrdering::Acquire))
        );
        assert_eq!(
            ordering_of(atomic_symbol::I64_SET_RELEASE),
            Some((AtomicOperation::Store, AtomicOrdering::Release))
        );
        assert_eq!(
            ordering_of(atomic_symbol::BOOLEAN_COMPARE_AND_SET_ACQ_REL),
            Some((
                AtomicOperation::CompareExchange,
                AtomicOrdering::AcquireRelease
            ))
        );
        assert_eq!(
            ordering_of(atomic_symbol::I32_GET),
            Some((
                AtomicOperation::Load,
                AtomicOrdering::SequentiallyConsistent
            ))
        );
    }

    #[test]
    fn test_for_symbol_never_pairs_a_load_with_release_or_a_store_with_acquire() {
        for symbol in [
            atomic_symbol::I32_GET_ACQUIRE,
            atomic_symbol::I32_SET_RELEASE,
            atomic_symbol::I64_GET_ACQUIRE,
            atomic_symbol::I64_SET_RELEASE,
            atomic_symbol::BOOLEAN_GET_ACQUIRE,
            atomic_symbol::BOOLEAN_SET_RELEASE,
        ] {
            let lowering = AtomicLowering::for_symbol(symbol).expect("a table symbol");
            let consistent = matches!(
                (lowering.operation, lowering.ordering),
                (AtomicOperation::Load, AtomicOrdering::Acquire)
                    | (AtomicOperation::Store, AtomicOrdering::Release)
            );
            assert!(consistent, "{symbol}");
        }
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
