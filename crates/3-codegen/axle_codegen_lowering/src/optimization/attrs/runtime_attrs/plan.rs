//! One catalogued row, projected onto the kernel's attribute plan and
//! attached.
//!
//! A row of the sibling `catalogue` is a set of *facts*;
//! [`RuntimeAttrSet::plan`] projects it onto [`FnAttrPlan`] and
//! `annotate::apply_fn_plan` is the single site that attaches anything. A plan
//! is a value with `PartialEq`, so "what does `malloc`'s row come to" is an
//! equality assertion with no LLVM context, and the plan is screened whole
//! before the first attribute lands: a row naming an `allocsize` argument the
//! declaration lacks is refused here, not at a module-wide `verify()`.
//!
//! Three doors, because three kinds of declaration may read the table and they
//! may not read the same rows: [`apply`] for a symbol codegen emits the call
//! sites of, [`apply_if_readonly_query`] and [`apply_if_native_producer`] for a
//! native `@link(symbol = …)` binding, where the allocator-shaping columns would
//! describe an ABI codegen does not control. [`writes_nothing`] is the table read
//! by the runtime-call door instead of by LLVM.

use axle_common::abi::runtime_fn::never_returns;
use axle_hir_core::verdict::MemoryEffect;

use axle_codegen_llvm_kernel::annotate::{self, AttrKind, FnAttrPlan, ReturnAttrPlan};
use axle_codegen_llvm_kernel::ir::Function;
use axle_codegen_llvm_kernel::module::{Linkage, Module};
use axle_codegen_llvm_kernel::types::Types;

use super::catalogue::{RuntimeAttrSet, CATALOG};
use crate::error::CodegenError;
use crate::optimization::attrs;
use crate::optimization::attrs::{memory_effect, names};

/// Re-attach the catalogue to the catalogued symbols the foreign-code fold left
/// in `module` as a declaration or an `available_externally` leaf: the fold
/// replaces codegen's own declaration with rustc's.
pub fn restamp_folded<'ctx>(types: Types<'ctx>, module: &Module<'ctx>) -> Result<(), CodegenError> {
    for function in module.functions() {
        let is_folded_in =
            function.block_count() == 0 || function.linkage() == Linkage::AvailableExternally;
        if is_folded_in {
            apply(types, &function.name(), function)?;
        }
    }
    Ok(())
}

/// Apply the catalogued attribute set for `symbol`. No-op when the
/// symbol is absent from [`CATALOG`].
pub(crate) fn apply<'ctx>(
    types: Types<'ctx>,
    symbol: &str,
    fn_val: Function<'ctx>,
) -> Result<(), CodegenError> {
    let Some(set) = row(symbol) else {
        return Ok(());
    };
    apply_set(types, symbol, fn_val, set)
}

/// Apply the catalogued set for `symbol` to a *native* (`@link(symbol = …)`)
/// declaration, only when the entry is a pure `memory(read)` query; a no-op
/// otherwise.
///
/// A native declaration has no analysed body, so the sema purity pass is silent
/// and [`crate::functions::declare`] stamps only `nounwind`; the
/// catalogue is where the effect of a runtime query is known.
///
/// The `MemoryEffect::ReadOnly` gate is deliberate: allocator and mutating rows
/// (`malloc`, `free`, the arena and refcount helpers) shape codegen-owned call
/// sites through `allocsize` / `alloc_family` / return-`noalias`, meaningful
/// only where codegen controls the ABI, never on a foreign binding. A pure
/// reader carries none of those columns, so `apply_set` stamps exactly the
/// read-purity summary. The narrower location-axis summaries (the
/// `memory(inaccessiblemem: read)` of `axle_arena_mark`) describe helpers whose
/// call sites codegen emits itself, so they are out too.
pub(crate) fn apply_if_readonly_query<'ctx>(
    types: Types<'ctx>,
    symbol: &str,
    fn_val: Function<'ctx>,
) -> Result<(), CodegenError> {
    let Some(set) = row(symbol) else {
        return Ok(());
    };
    if set.memory != MemoryEffect::ReadOnly {
        return Ok(());
    }
    apply_set(types, symbol, fn_val, set)
}

/// Stamp the producer attributes (`noalias` return / `nofree` / `willreturn`)
/// on a *native* (`@link(symbol = …)`) stdlib string producer whose symbol is a
/// catalogued `native_producer` row; a no-op otherwise.
///
/// The allocating counterpart of [`apply_if_readonly_query`]: `__stringRepeat`
/// and `__txtFormatDecimal` are bodyless, so sema is silent, yet they allocate a
/// fresh distinct buffer and free nothing, like the codegen-emitted
/// `__stringConcat`. The `native_producer` gate keeps any allocator or driving
/// row from being re-shaped on a foreign binding.
pub(crate) fn apply_if_native_producer<'ctx>(
    types: Types<'ctx>,
    symbol: &str,
    fn_val: Function<'ctx>,
) -> Result<(), CodegenError> {
    let Some(set) = row(symbol) else {
        return Ok(());
    };
    if !set.native_producer {
        return Ok(());
    }
    apply_set(types, symbol, fn_val, set)
}

/// Whether a call to `symbol` writes no memory at all, read off its row's
/// `memory` verdict. An uncatalogued symbol answers `false`.
///
/// A callee that writes nothing can neither mark nor rewind the arena nor swap
/// its chunk, so the runtime-call door skips the cursor flush and chunk refill
/// around it. An under-claim here is the same silent miscompile as in the
/// attribute, hence the answer comes from the one verdict LLVM is handed, not a
/// second list.
pub(crate) fn writes_nothing(symbol: &str) -> bool {
    row(symbol).is_some_and(|set| set.memory.writes_nothing())
}

/// The attribute plan the catalogue projects for `symbol`, or `None` when the
/// table holds no row for it.
///
/// The value is [`RuntimeAttrSet::plan`], the one [`apply_set`] hands to
/// `annotate::apply_fn_plan`, so a guard reading it and a declaration stamped by
/// [`apply`] cannot disagree about what a row says. Public because `apply` is
/// crate-private and a plan is not printable without an LLVM context: a caller
/// compares structure (which attribute, which position), never a rendering.
pub fn planned_runtime_attributes(symbol: &str) -> Option<FnAttrPlan> {
    row(symbol).map(|set| set.plan(symbol))
}

/// The catalogued row for `symbol`, when it has one.
fn row(symbol: &str) -> Option<RuntimeAttrSet> {
    CATALOG.iter().find(|(s, _)| *s == symbol).map(|(_, a)| *a)
}

fn apply_set<'ctx>(
    types: Types<'ctx>,
    symbol: &str,
    fn_val: Function<'ctx>,
    set: RuntimeAttrSet,
) -> Result<(), CodegenError> {
    Ok(annotate::apply_fn_plan(types, fn_val, &set.plan(symbol))?)
}

impl RuntimeAttrSet {
    /// The row projected onto the kernel's attribute plan — the whole of
    /// what this symbol deserves, as one value.
    ///
    /// `noreturn` is the one fact that is not a column: it comes from
    /// `abi::never_returns`, the list sema reads too, so a diagnostic and an
    /// optimisation cannot disagree about which calls end a path.
    fn plan(self, symbol: &str) -> FnAttrPlan {
        FnAttrPlan {
            fn_attrs: self.fn_attrs(symbol),
            // The map onto the kernel spec owns the skip-the-default policy:
            // an effect that equals LLVM's implicit full read-write answers
            // `None`, so no redundant `memory(...)` is planned.
            memory: memory_effect::memory_effect_spec(self.memory),
            allocsize: self.allocsize,
            alloc_kind: self.allockind,
            strings: self.strings(),
            ret: self.return_plan(),
            ..Default::default()
        }
    }

    /// The zero-payload function attributes the row states — a column added
    /// to the struct is a row added here.
    fn fn_attrs(self, symbol: &str) -> Vec<AttrKind> {
        attrs::holding([
            (self.nounwind, AttrKind::Nounwind),
            (never_returns(symbol), AttrKind::Noreturn),
            (self.nofree, AttrKind::Nofree),
            (self.nosync, AttrKind::Nosync),
            (self.willreturn, AttrKind::Willreturn),
            (self.cold, AttrKind::Cold),
            (self.speculatable, AttrKind::Speculatable),
            (self.noinline, AttrKind::Noinline),
        ])
        .collect()
    }

    /// The `alloc-family` string attribute, when the row carries one. The
    /// sibling `allockind` is an integer attribute and travels as
    /// [`FnAttrPlan::alloc_kind`].
    fn strings(self) -> Vec<(String, String)> {
        self.alloc_family
            .map(|family| (names::FN_ALLOC_FAMILY.to_string(), family.to_string()))
            .into_iter()
            .collect()
    }

    /// The return position: `noalias` or nothing. A runtime helper promises
    /// no byte count and no pointee alignment — `dereferenceable` and `align`
    /// are the user-function path's, where a class layout backs the claim.
    fn return_plan(self) -> ReturnAttrPlan {
        ReturnAttrPlan {
            attrs: if self.returns_noalias {
                vec![AttrKind::Noalias]
            } else {
                Vec::new()
            },
            dereferenceable: None,
            align: None,
            range: None,
        }
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
