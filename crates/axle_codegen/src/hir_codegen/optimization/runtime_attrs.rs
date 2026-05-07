//! Catalogue of LLVM function attributes for the runtime helpers
//! Axle's codegen emits (`axle_*`, `malloc` / `calloc` / `free`).
//!
//! P1.4 of the optimisation refonte
//! (`.claude/audit/failures/AXLE_AUDIT_OPTIMISATION_COMPLET.md` §7.5)
//! migrates the per-symbol `matches!` chains that previously lived
//! in `ctx::runtime_attrs` to a single keyed table. New attributes
//! land by adding a column to [`RuntimeAttrSet`] + a row to
//! [`CATALOG`].
//!
//! Today the catalog covers `nounwind`, `noreturn`, `noalias` (on
//! the return), `nofree`, `nosync`, and `willreturn`. The typed
//! `memory(...)` attribute (audit 3.2.12-16) is intentionally
//! omitted: inkwell 0.6 doesn't expose the typed builder, so the
//! tag would need raw `llvm-sys` plumbing. Added in a follow-up
//! once the codegen crate gains a `MemoryEffects` shim.

use axle_common::abi::symbol as sym;
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Bool-flagged attribute set for a single runtime symbol. Adding
/// a new attribute is one line in this struct + one column in
/// [`CATALOG`] + one stamp in [`apply_set`].
#[derive(Debug, Clone, Copy, Default)]
struct RuntimeAttrSet {
    /// Function never unwinds. Lets LLVM elide unwind-table entries
    /// and fold calls across throwing user-fn calls in the same BB.
    nounwind: bool,
    /// Function never returns to the caller. Anything dominated by
    /// the call is dead.
    noreturn: bool,
    /// Each call returns a pointer distinct from every other live
    /// pointer (libc allocator semantics). Stamped on the return
    /// position, not the function. Critical for vectorising
    /// `out[i] = a[i] * b[i]` style loops without TBAA.
    returns_noalias: bool,
    /// Function does not free any memory the caller can observe.
    /// Lets LLVM hoist loads across the call.
    nofree: bool,
    /// Function does not synchronise (no atomics on observable
    /// state). Permits cross-call CSE in multi-threaded code.
    nosync: bool,
    /// Function is guaranteed to return (no infinite loops, no
    /// unbounded recursion). Pairs naturally with `nounwind`.
    willreturn: bool,
}

/// Per-symbol catalogue. Entries are matched by `==` against the
/// runtime symbol name passed to [`apply`]. Symbols absent from the
/// catalogue keep the LLVM default (pessimistic).
///
/// Order matches the previous `matches!` chain so an audit-style
/// diff is trivial.
const CATALOG: &[(&str, RuntimeAttrSet)] = &[
    // Exception state polling — never throws / always returns /
    // doesn't free anything observable.
    (
        sym::HAS_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            ..STUB
        },
    ),
    (
        sym::CURRENT_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            ..STUB
        },
    ),
    (
        sym::CURRENT_EXCEPTION_CLASS_ID,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            nosync: true,
            willreturn: true,
            ..STUB
        },
    ),
    (
        sym::TAKE_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            nofree: true,
            willreturn: true,
            ..STUB
        },
    ),
    // `axle_unhandled_exception` aborts the process — never
    // returns and never unwinds (a strict subset of "doesn't
    // unwind").
    (
        sym::UNHANDLED_EXCEPTION,
        RuntimeAttrSet {
            nounwind: true,
            noreturn: true,
            ..STUB
        },
    ),
    // libc allocators — return a fresh, noalias pointer; never
    // unwind; never free anything the caller already holds.
    (
        sym::MALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            ..STUB
        },
    ),
    (
        sym::CALLOC,
        RuntimeAttrSet {
            nounwind: true,
            returns_noalias: true,
            nofree: true,
            willreturn: true,
            ..STUB
        },
    ),
    // `free` clearly DOES free memory — `nofree` stays off.
    (
        sym::FREE,
        RuntimeAttrSet {
            nounwind: true,
            willreturn: true,
            ..STUB
        },
    ),
];

/// Identity row used to spell out partial table entries via
/// `..STUB`. Avoids the `RuntimeAttrSet { ..Default::default() }`
/// dance which `const` doesn't accept (Default isn't const-stable).
const STUB: RuntimeAttrSet = RuntimeAttrSet {
    nounwind: false,
    noreturn: false,
    returns_noalias: false,
    nofree: false,
    nosync: false,
    willreturn: false,
};

/// Apply the catalogued attribute set for `symbol`. No-op when the
/// symbol is absent from [`CATALOG`].
pub(crate) fn apply<'ctx>(
    context: &'ctx Context,
    symbol: &str,
    fn_val: FunctionValue<'ctx>,
) {
    let Some(set) = CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a) else {
        return;
    };
    apply_set(context, fn_val, set);
}

fn apply_set<'ctx>(
    context: &'ctx Context,
    fn_val: FunctionValue<'ctx>,
    set: RuntimeAttrSet,
) {
    if set.nounwind {
        add_fn_enum(context, fn_val, "nounwind");
    }
    if set.noreturn {
        add_fn_enum(context, fn_val, "noreturn");
    }
    if set.nofree {
        add_fn_enum(context, fn_val, "nofree");
    }
    if set.nosync {
        add_fn_enum(context, fn_val, "nosync");
    }
    if set.willreturn {
        add_fn_enum(context, fn_val, "willreturn");
    }
    if set.returns_noalias {
        add_return_enum(context, fn_val, "noalias");
    }
}

fn add_fn_enum<'ctx>(context: &'ctx Context, fn_val: FunctionValue<'ctx>, name: &str) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    fn_val.add_attribute(AttributeLoc::Function, attr);
}

fn add_return_enum<'ctx>(context: &'ctx Context, fn_val: FunctionValue<'ctx>, name: &str) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    fn_val.add_attribute(AttributeLoc::Return, attr);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_are_unique() {
        let mut seen: Vec<&str> = Vec::new();
        for (s, _) in CATALOG {
            assert!(!seen.contains(s), "duplicate catalog entry for {}", s);
            seen.push(s);
        }
    }

    #[test]
    fn allocators_carry_returns_noalias() {
        let m = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::MALLOC)
            .map(|(_, a)| *a)
            .expect("malloc in catalog");
        assert!(m.returns_noalias);
        let c = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::CALLOC)
            .map(|(_, a)| *a)
            .expect("calloc in catalog");
        assert!(c.returns_noalias);
    }

    #[test]
    fn unhandled_is_noreturn() {
        let u = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::UNHANDLED_EXCEPTION)
            .map(|(_, a)| *a)
            .expect("unhandled in catalog");
        assert!(u.noreturn);
        assert!(u.nounwind);
    }

    #[test]
    fn free_does_not_carry_nofree() {
        let f = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::FREE)
            .map(|(_, a)| *a)
            .expect("free in catalog");
        assert!(!f.nofree, "free must NOT carry nofree");
    }
}
