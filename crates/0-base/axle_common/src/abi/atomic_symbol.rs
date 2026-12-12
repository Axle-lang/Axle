//! Stdlib atomic-class FFI symbols — the `std/concurrent` methods whose body is
//! a single hardware atomic on the object behind an `i64` handle.
//!
//! Sema reads this set to stamp `axle_hir_core::tables::atomics::AtomicLowering`; codegen then
//! emits the instruction in place of the `call`. The names are the mangled
//! form `stdlib_symbol::mangle_method` produces, spelt once here so the
//! stamp site names no literal, and the tests below hold each constant equal
//! to what the mangler derives from the class and method.

/// `AtomicI32.get`.
pub const I32_GET: &str = "__axle_stdlib_concurrent_AtomicI32_get";
/// `AtomicI32.set`.
pub const I32_SET: &str = "__axle_stdlib_concurrent_AtomicI32_set";
/// `AtomicI32.incrementAndGet`.
pub const I32_INCREMENT_AND_GET: &str = "__axle_stdlib_concurrent_AtomicI32_incrementAndGet";
/// `AtomicI32.decrementAndGet`.
pub const I32_DECREMENT_AND_GET: &str = "__axle_stdlib_concurrent_AtomicI32_decrementAndGet";
/// `AtomicI32.addAndGet`.
pub const I32_ADD_AND_GET: &str = "__axle_stdlib_concurrent_AtomicI32_addAndGet";
/// `AtomicI32.compareAndSet`.
pub const I32_COMPARE_AND_SET: &str = "__axle_stdlib_concurrent_AtomicI32_compareAndSet";
/// `AtomicI32.swap`.
pub const I32_SWAP: &str = "__axle_stdlib_concurrent_AtomicI32_swap";
/// `AtomicI64.get`.
pub const I64_GET: &str = "__axle_stdlib_concurrent_AtomicI64_get";
/// `AtomicI64.set`.
pub const I64_SET: &str = "__axle_stdlib_concurrent_AtomicI64_set";
/// `AtomicI64.incrementAndGet`.
pub const I64_INCREMENT_AND_GET: &str = "__axle_stdlib_concurrent_AtomicI64_incrementAndGet";
/// `AtomicI64.decrementAndGet`.
pub const I64_DECREMENT_AND_GET: &str = "__axle_stdlib_concurrent_AtomicI64_decrementAndGet";
/// `AtomicI64.addAndGet`.
pub const I64_ADD_AND_GET: &str = "__axle_stdlib_concurrent_AtomicI64_addAndGet";
/// `AtomicI64.compareAndSet`.
pub const I64_COMPARE_AND_SET: &str = "__axle_stdlib_concurrent_AtomicI64_compareAndSet";
/// `AtomicI64.swap`.
pub const I64_SWAP: &str = "__axle_stdlib_concurrent_AtomicI64_swap";
/// `AtomicBoolean.get`.
pub const BOOLEAN_GET: &str = "__axle_stdlib_concurrent_AtomicBoolean_get";
/// `AtomicBoolean.set`.
pub const BOOLEAN_SET: &str = "__axle_stdlib_concurrent_AtomicBoolean_set";
/// `AtomicBoolean.compareAndSet`.
pub const BOOLEAN_COMPARE_AND_SET: &str = "__axle_stdlib_concurrent_AtomicBoolean_compareAndSet";
/// `AtomicI32.getAcquire`.
pub const I32_GET_ACQUIRE: &str = "__axle_stdlib_concurrent_AtomicI32_getAcquire";
/// `AtomicI32.setRelease`.
pub const I32_SET_RELEASE: &str = "__axle_stdlib_concurrent_AtomicI32_setRelease";
/// `AtomicI32.compareAndSetAcqRel`.
pub const I32_COMPARE_AND_SET_ACQ_REL: &str =
    "__axle_stdlib_concurrent_AtomicI32_compareAndSetAcqRel";
/// `AtomicI64.getAcquire`.
pub const I64_GET_ACQUIRE: &str = "__axle_stdlib_concurrent_AtomicI64_getAcquire";
/// `AtomicI64.setRelease`.
pub const I64_SET_RELEASE: &str = "__axle_stdlib_concurrent_AtomicI64_setRelease";
/// `AtomicI64.compareAndSetAcqRel`.
pub const I64_COMPARE_AND_SET_ACQ_REL: &str =
    "__axle_stdlib_concurrent_AtomicI64_compareAndSetAcqRel";
/// `AtomicBoolean.getAcquire`.
pub const BOOLEAN_GET_ACQUIRE: &str = "__axle_stdlib_concurrent_AtomicBoolean_getAcquire";
/// `AtomicBoolean.setRelease`.
pub const BOOLEAN_SET_RELEASE: &str = "__axle_stdlib_concurrent_AtomicBoolean_setRelease";
/// `AtomicBoolean.compareAndSetAcqRel`.
pub const BOOLEAN_COMPARE_AND_SET_ACQ_REL: &str =
    "__axle_stdlib_concurrent_AtomicBoolean_compareAndSetAcqRel";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::stdlib_symbol;

    const MODULE: &str = "std/concurrent/concurrent";

    /// A rename on either side of the mangler must break here, not link a
    /// call against a homonym the stamp no longer recognises.
    #[test]
    fn test_every_atomic_symbol_equals_the_mangled_class_method() {
        let table: [(&str, &str, &str); 26] = [
            (I32_GET_ACQUIRE, "AtomicI32", "getAcquire"),
            (I32_SET_RELEASE, "AtomicI32", "setRelease"),
            (
                I32_COMPARE_AND_SET_ACQ_REL,
                "AtomicI32",
                "compareAndSetAcqRel",
            ),
            (I64_GET_ACQUIRE, "AtomicI64", "getAcquire"),
            (I64_SET_RELEASE, "AtomicI64", "setRelease"),
            (
                I64_COMPARE_AND_SET_ACQ_REL,
                "AtomicI64",
                "compareAndSetAcqRel",
            ),
            (BOOLEAN_GET_ACQUIRE, "AtomicBoolean", "getAcquire"),
            (BOOLEAN_SET_RELEASE, "AtomicBoolean", "setRelease"),
            (
                BOOLEAN_COMPARE_AND_SET_ACQ_REL,
                "AtomicBoolean",
                "compareAndSetAcqRel",
            ),
            (I32_GET, "AtomicI32", "get"),
            (I32_SET, "AtomicI32", "set"),
            (I32_INCREMENT_AND_GET, "AtomicI32", "incrementAndGet"),
            (I32_DECREMENT_AND_GET, "AtomicI32", "decrementAndGet"),
            (I32_ADD_AND_GET, "AtomicI32", "addAndGet"),
            (I32_COMPARE_AND_SET, "AtomicI32", "compareAndSet"),
            (I32_SWAP, "AtomicI32", "swap"),
            (I64_GET, "AtomicI64", "get"),
            (I64_SET, "AtomicI64", "set"),
            (I64_INCREMENT_AND_GET, "AtomicI64", "incrementAndGet"),
            (I64_DECREMENT_AND_GET, "AtomicI64", "decrementAndGet"),
            (I64_ADD_AND_GET, "AtomicI64", "addAndGet"),
            (I64_COMPARE_AND_SET, "AtomicI64", "compareAndSet"),
            (I64_SWAP, "AtomicI64", "swap"),
            (BOOLEAN_GET, "AtomicBoolean", "get"),
            (BOOLEAN_SET, "AtomicBoolean", "set"),
            (BOOLEAN_COMPARE_AND_SET, "AtomicBoolean", "compareAndSet"),
        ];
        for (symbol, class, method) in table {
            assert_eq!(symbol, stdlib_symbol::mangle_method(MODULE, class, method));
        }
    }
}
