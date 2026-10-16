//! One catalogued row, projected onto the kernel's attribute plan and
//! attached.
//!
//! A row of the sibling `catalogue`'s table is a set of *facts*;
//! [`RuntimeAttrSet::plan`] projects it onto [`FnAttrPlan`], and
//! `annotate::apply_fn_plan` is the single site that attaches anything. The
//! projection is what makes a row testable: a plan is a value with
//! `PartialEq`, so "what does `malloc`'s row come to" is an equality assertion
//! needing no LLVM context and no printed IR to search — and the plan is
//! screened whole before the first attribute lands, so a row naming an
//! `allocsize` argument the declaration does not have is refused here instead
//! of at a module-wide `verify()`.
//!
//! Three doors, because three kinds of declaration may read the table and they
//! may not read the same rows: [`apply`] for a symbol codegen emits the call
//! sites of, [`apply_if_readonly_query`] and [`apply_if_native_producer`] for a
//! native `@link(symbol = …)` binding, where the allocator-shaping columns would
//! describe an ABI codegen does not control. [`writes_nothing`] is the table read
//! by the runtime-call door instead of by LLVM.

use axle_common::abi::runtime_fn::never_returns;
use axle_hir::analysis::MemoryEffect;

use axle_codegen_kernel::annotate::{self, AttrKind, FnAttrPlan, ReturnAttrPlan};
use axle_codegen_kernel::ir::Function;
use axle_codegen_kernel::module::{Linkage, Module};
use axle_codegen_kernel::types::Types;

use super::catalogue::{RuntimeAttrSet, CATALOG};
use crate::error::CodegenError;
use crate::hir_codegen::optimization::attrs;
use crate::hir_codegen::optimization::attrs::{memory_effect, names};

/// Re-attach the catalogue to the catalogued symbols the foreign-code fold left
/// in `module` as a declaration or an `available_externally` leaf: the fold
/// replaces codegen's own declaration with rustc's.
pub(crate) fn restamp_folded<'ctx>(
    types: Types<'ctx>,
    module: &Module<'ctx>,
) -> Result<(), CodegenError> {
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
pub(in crate::hir_codegen) fn apply<'ctx>(
    types: Types<'ctx>,
    symbol: &str,
    fn_val: Function<'ctx>,
) -> Result<(), CodegenError> {
    let Some(set) = row(symbol) else {
        return Ok(());
    };
    apply_set(types, symbol, fn_val, set)
}

/// Apply the catalogued attribute set for `symbol` to a *native*
/// (`@link(symbol = …)`) declaration, but only when the entry is a pure
/// `memory(read)` query. No-op for any other symbol.
///
/// Native FFI declarations carry no analysed body, so the sema purity
/// pass is silent on them and [`crate::hir_codegen::functions::declare`]
/// otherwise stamps only `nounwind`. The catalogue is the single source
/// of truth for the runtime queries whose effect IS known — this reads
/// the same table the `declare_runtime` path uses.
///
/// The `MemoryEffect::ReadOnly` gate is deliberate: the allocator /
/// mutating rows (`malloc`, `calloc`, `free`, the arena / refcount
/// helpers) shape codegen-owned call sites through `allocsize` /
/// `alloc_family` / return-`noalias`, which are meaningful only where
/// codegen controls the exact ABI — never on a foreign binding. Gating on
/// the read-only summary leaves those bindings untouched (a pure reader
/// carries none of those allocation-shaping columns, so `apply_set` stamps
/// exactly the read-purity summary `nounwind` / `nofree` / `willreturn` /
/// `memory(read)`). The narrower location-axis summaries — e.g. the
/// `memory(inaccessiblemem: read)` of `axle_arena_mark` — are likewise
/// out: they describe a helper whose call sites codegen emits itself.
pub(in crate::hir_codegen) fn apply_if_readonly_query<'ctx>(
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

/// Stamp the producer attributes (`noalias` return / `nofree` /
/// `willreturn`) on a *native* (`@link(symbol = …)`) stdlib string producer whose
/// linked symbol is a catalogued `native_producer` row. No-op for any other
/// symbol.
///
/// The counterpart of [`apply_if_readonly_query`] for the allocating side:
/// `__stringRepeat` / `__txtFormatDecimal` are bodyless native fns, so the
/// sema purity pass is silent and only `nounwind` is stamped upstream — yet
/// they allocate a fresh, distinct buffer and free nothing, exactly like the
/// codegen-emitted `__stringConcat`. The `native_producer` gate is the reason
/// the row is applied here and not through [`apply`]: it fires only for the
/// producer rows, so no allocator / driving row is ever re-shaped on a
/// foreign binding.
pub(in crate::hir_codegen) fn apply_if_native_producer<'ctx>(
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
/// its chunk, so the runtime-call door skips the cursor flush and the chunk
/// refill around it. The direction is the row's: an under-claim here is the
/// same silent miscompile the attribute itself would be, which is why the
/// answer is derived from the one verdict LLVM is also handed rather than kept
/// as a second list.
pub(in crate::hir_codegen) fn writes_nothing(symbol: &str) -> bool {
    row(symbol).is_some_and(|set| set.memory.writes_nothing())
}

/// The attribute plan the catalogue projects for `symbol`, or `None` when the
/// table holds no row for it.
///
/// This re-exposes the projection and nothing else: the value comes from
/// [`RuntimeAttrSet::plan`], the same one [`apply_set`] hands to
/// `annotate::apply_fn_plan`, so a guard reading here and a declaration stamped
/// by [`apply`] cannot disagree about what a row says.
///
/// It exists because every other check of the catalogue stops at the crate
/// boundary. `apply` is `pub(in crate::hir_codegen)`, and a plan is not
/// printable without an LLVM context, so the pair "the row says X" and "the
/// emitted declaration carries X" had no single reader: the catalogue's own
/// suite holds a row to the other rows and to the declared signature, and the
/// isolated IR guards read one symbol each. This closes that seam the cheap
/// way — a caller compares structure (which attribute, which position), never
/// a rendering this module would have had to re-implement.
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
    /// `symbol` is read for the one fact that is not a column:
    /// `noreturn` comes from `abi::never_returns`, not from a row of this
    /// table. Sema reads the same list — a `catch` handler whose only
    /// statement is `exit` ends the path it is written on, and nothing else
    /// can tell that handler from one that forgets to yield a value. Two
    /// lists of one fact drift, and this one would drift between a
    /// diagnostic and an optimisation.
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
    /// no byte count — `dereferenceable` is the user-function path's, where a
    /// class layout backs the claim.
    fn return_plan(self) -> ReturnAttrPlan {
        ReturnAttrPlan {
            attrs: if self.returns_noalias {
                vec![AttrKind::Noalias]
            } else {
                Vec::new()
            },
            dereferenceable: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::{host_symbol as host_sym, stdlib_text, symbol as sym};
    use axle_common::IntBits;

    use axle_codegen_kernel::annotate::{AllocFnKind, AllocSizePlan};
    use axle_codegen_kernel::calls::{CallArgs, FnParams};
    use axle_codegen_kernel::ir::Context;
    use axle_codegen_kernel::machine;

    use super::*;
    use crate::hir_codegen::optimization::attrs::runtime_attrs::catalogue::STUB;

    #[test]
    fn catalog_entries_are_unique() {
        let mut seen: Vec<&str> = Vec::new();
        for (s, _) in CATALOG {
            assert!(!seen.contains(s), "duplicate catalogue entry for {}", s);
            seen.push(s);
        }
    }

    #[test]
    fn allocators_carry_returns_noalias() {
        let m = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::MALLOC)
            .map(|(_, a)| *a)
            .expect("malloc in catalogue");
        assert!(m.returns_noalias);
        let c = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::CALLOC)
            .map(|(_, a)| *a)
            .expect("calloc in catalogue");
        assert!(c.returns_noalias);
    }

    #[test]
    fn unhandled_is_noreturn() {
        let u = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::UNHANDLED_EXCEPTION)
            .map(|(_, a)| *a)
            .expect("unhandled in catalogue");
        assert!(never_returns(sym::UNHANDLED_EXCEPTION));
        assert!(u.nounwind);
    }

    /// Every allocator entry carries `allocsize` so LLVM can
    /// reason about the returned buffer's size at the call site
    /// without re-deriving from the allocator body. Locks the
    /// invariant : a new allocator-shaped entry that forgets the
    /// flag fails this test.
    #[test]
    fn allocators_carry_allocsize() {
        // `SHARED_ALLOC` is deliberately absent: it returns a payload
        // pointer offset past its allocation base, so it carries NO
        // `allocsize` (see `shared_alloc_carries_only_returns_noalias`).
        let malloc_shape = AllocSizePlan::bytes(0);
        let calloc_shape = AllocSizePlan::elements(1, 0);
        let allocators = [
            (sym::MALLOC, malloc_shape),
            (sym::CALLOC, calloc_shape),
            (sym::HUGE_ALLOC, malloc_shape),
            (sym::HUGE_CALLOC, calloc_shape),
            (sym::ARENA_ALLOC_SLOW, malloc_shape),
        ];
        for (name, expected) in allocators {
            let entry = CATALOG
                .iter()
                .find(|(s, _)| *s == name)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalogue missing entry for {}", name));
            assert_eq!(
                entry.allocsize,
                Some(expected),
                "{} must carry allocsize({:?})",
                name,
                expected
            );
        }
    }

    /// `alloc-family` partitions the allocator graph so LLVM
    /// knows e.g. `axle_shared_alloc` returns can't be freed
    /// through `free`, and `__axle_runtime_huge_alloc` returns
    /// can't be `axle_shared_free`'d. Lock the partition here so
    /// a future allocator added to the wrong family fails the
    /// test instead of producing silently-incorrect aliasing
    /// assumptions downstream.
    #[test]
    fn allocators_carry_alloc_family() {
        // `SHARED_ALLOC` is deliberately absent: an `alloc-family` tag comes
        // with the allocator model it must NOT carry (offset return).
        let by_family = [
            (names::ALLOC_FAMILY_MALLOC, sym::MALLOC),
            (names::ALLOC_FAMILY_MALLOC, sym::CALLOC),
            (names::ALLOC_FAMILY_AXLE_HUGE, sym::HUGE_ALLOC),
            (names::ALLOC_FAMILY_AXLE_HUGE, sym::HUGE_CALLOC),
            (names::ALLOC_FAMILY_AXLE_ARENA, sym::ARENA_ALLOC_SLOW),
        ];
        for (family, name) in by_family {
            let entry = CATALOG
                .iter()
                .find(|(s, _)| *s == name)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalogue missing entry for {}", name));
            assert_eq!(
                entry.alloc_family,
                Some(family),
                "{} must carry alloc-family={:?}",
                name,
                family
            );
        }
    }

    /// Every exception / abort path is cold — LLVM can then keep
    /// the bodies off the hot icache lines. Regression-locked here
    /// so a future entry that mirrors one of these helpers can't
    /// silently drop the flag.
    #[test]
    fn exception_paths_are_cold() {
        for s in &[
            sym::UNHANDLED_EXCEPTION,
            sym::THROW,
            sym::NATIVE_THROW,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
        ] {
            let entry = CATALOG
                .iter()
                .find(|(name, _)| name == s)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalogue missing entry for {}", s));
            assert!(entry.cold, "{} must carry the `cold` attribute", s);
        }
    }

    /// Exception-state pollers stamp `readonly`.
    #[test]
    fn exception_pollers_are_readonly() {
        for s in &[sym::HAS_EXCEPTION, sym::CURRENT_EXCEPTION_CLASS_ID] {
            let entry = CATALOG
                .iter()
                .find(|(name, _)| name == s)
                .map(|(_, a)| *a)
                .unwrap_or_else(|| panic!("catalogue missing entry for {}", s));
            assert_eq!(
                entry.memory,
                MemoryEffect::ReadOnly,
                "{} must carry memory(read)",
                s
            );
        }
    }

    /// `axle_string_byte_len` is a pure O(1) header read — `readonly`,
    /// `willreturn`, `nofree`, `nounwind`, and no allocation-shaping
    /// column (it returns an `i64`, not a fresh pointer). Locks the row
    /// so the string-benchmark CSE lever can't silently regress.
    #[test]
    fn string_byte_len_is_a_readonly_query() {
        let e = entry(sym::STRING_BYTE_LEN);
        assert_eq!(e.memory, MemoryEffect::ReadOnly, "byte_len is a pure read");
        assert!(e.willreturn, "byte_len is straight-line, always returns");
        assert!(e.nofree, "byte_len frees nothing");
        assert!(e.nounwind, "byte_len never unwinds");
        assert!(!e.returns_noalias, "byte_len returns an i64, not a pointer");
        assert!(e.allocsize.is_none(), "byte_len is not an allocator");
        assert!(e.alloc_family.is_none(), "byte_len is not an allocator");
    }

    /// `axle_string_byte_at` / `axle_string_char_count_prefix` are pure
    /// reads over a string's header + payload — `readonly`, `willreturn`,
    /// `nofree`, `nounwind`, and no allocation-shaping column, exactly
    /// like `axle_string_byte_len`. Locks the rows so the CSE lever the
    /// stdlib's `.byteAt` / `.length` hot paths rely on can't silently
    /// regress.
    #[test]
    fn string_byte_at_and_char_count_prefix_are_readonly_queries() {
        for s in &[sym::STRING_BYTE_AT, sym::STRING_CHAR_COUNT_PREFIX] {
            let e = entry(s);
            assert_eq!(e.memory, MemoryEffect::ReadOnly, "{s} is a pure read");
            assert!(e.willreturn, "{s} is straight-line, always returns");
            assert!(e.nofree, "{s} frees nothing");
            assert!(e.nounwind, "{s} never unwinds");
            assert!(!e.returns_noalias, "{s} returns an i32, not a pointer");
            assert!(e.allocsize.is_none(), "{s} is not an allocator");
            assert!(e.alloc_family.is_none(), "{s} is not an allocator");
        }
    }

    /// `axle_arena_mark(cursor: i64) -> u64` takes no pointer and reads
    /// only allocator-private thread-local counters, so its summary is
    /// `memory(inaccessiblemem: read)` — strictly narrower than
    /// `ReadOnly`, which would still let the call read (and therefore
    /// force a reload of) the caller's `@axle_arena_cursor`. Locks the
    /// row: widening it back to `ReadOnly`/`None` reintroduces a
    /// redundant cursor load after every mark site.
    #[test]
    fn arena_mark_reads_only_inaccessible_memory() {
        let e = entry(sym::ARENA_MARK);
        assert_eq!(e.memory, MemoryEffect::InaccessibleMemRead);
        assert!(e.nofree, "the mark only reads counters");
        assert!(e.willreturn, "the mark is straight-line");
        assert!(e.allocsize.is_none(), "the mark is not an allocator");
    }

    /// The rewinding / bump-allocating arena helpers write allocator state
    /// the mark only observes, so neither may inherit the mark's read-only
    /// location summary.
    #[test]
    fn arena_mutators_carry_no_read_only_memory_summary() {
        for s in &[
            sym::ARENA_RESET_TO_MARK,
            sym::ARENA_RESET,
            sym::ARENA_ALLOC_SLOW,
        ] {
            let e = entry(s);
            assert_ne!(e.memory, MemoryEffect::InaccessibleMemRead, "{s}");
            assert_ne!(e.memory, MemoryEffect::ReadOnly, "{s}");
        }
    }

    /// The native-binding gate only fires for `readonly` rows, so the
    /// `malloc` / `calloc` / `free` libc bindings (also `@link(symbol = …)`
    /// native fns) are never re-shaped through this path.
    #[test]
    fn readonly_query_gate_skips_allocators_and_free() {
        for s in &[sym::MALLOC, sym::CALLOC, sym::FREE] {
            let e = entry(s);
            assert_ne!(
                e.memory,
                MemoryEffect::ReadOnly,
                "{s} is not a readonly query — the native gate must skip it"
            );
        }
    }

    #[test]
    fn free_does_not_carry_nofree() {
        let f = CATALOG
            .iter()
            .find(|(s, _)| *s == sym::FREE)
            .map(|(_, a)| *a)
            .expect("free in catalogue");
        assert!(!f.nofree, "free must NOT carry nofree");
    }

    fn entry(name: &str) -> RuntimeAttrSet {
        CATALOG
            .iter()
            .find(|(s, _)| *s == name)
            .map(|(_, a)| *a)
            .unwrap_or_else(|| panic!("catalogue missing entry for {name}"))
    }

    /// Every Axle runtime helper in the catalogue is `nounwind` — a panic
    /// across the FFI boundary is a runtime invariant violation, so LLVM
    /// may elide unwind tables and fold across these calls.
    #[test]
    fn refcount_arena_mutex_clock_are_nounwind() {
        for s in &[
            sym::REFCOUNT_INCREMENT,
            sym::REFCOUNT_DECREMENT,
            sym::ARENA_ALLOCATE,
            sym::ARENA_RESET,
            sym::ARENA_MARK,
            sym::ARENA_RESET_TO_MARK,
            sym::MUTEX_LOCK,
            sym::MUTEX_UNLOCK,
            sym::NOW,
            sym::EXIT,
        ] {
            assert!(entry(s).nounwind, "{s} must carry nounwind");
        }
    }

    /// `nofree` is OFF for the helpers that free (or sit on the free
    /// chain): `refcount_decrement` (last-drop → dtor + shared_free),
    /// `arena_reset` (recycles every chunk) and `arena_reset_to_mark`
    /// (recycles the chunks taken since the mark).
    #[test]
    fn freeing_helpers_omit_nofree() {
        assert!(!entry(sym::REFCOUNT_DECREMENT).nofree);
        assert!(!entry(sym::ARENA_RESET).nofree);
        assert!(!entry(sym::ARENA_RESET_TO_MARK).nofree);
        // The mark only reads the allocator's counters, so it keeps `nofree`.
        assert!(entry(sym::ARENA_MARK).nofree);
        assert!(entry(sym::REFCOUNT_INCREMENT).nofree);
        assert!(entry(sym::MUTEX_UNLOCK).nofree);
    }

    /// The whole coroutine / async family is `nounwind` (panic = abort), so
    /// LLVM stops treating every await as an unwind barrier. Locks the row set
    /// the async server's IR depends on.
    #[test]
    fn coro_family_is_nounwind() {
        for s in &[
            sym::SPAWN_ARGS_ALLOC,
            sym::SPAWN_ARGS_FREE,
            sym::CORO_CREATE,
            sym::CORO_AWAIT,
            sym::AWAIT,
            sym::CORO_IS_DONE,
            sym::TASK_IS_ALIVE,
            sym::CORO_WAIT_FOR,
            sym::CORO_CANCEL,
            sym::JOIN_BEGIN,
            sym::JOIN_STEP,
            sym::JOIN_COUNT,
            sym::JOIN_RESULTS,
            sym::JOIN_FINISH,
            sym::TASK_SPAWN,
            sym::TASK_SPAWN_RELEASING,
            sym::RAISE_TIMEOUT,
        ] {
            assert!(entry(s).nounwind, "{s} must carry nounwind");
        }
    }

    /// The frame allocator is malloc-shaped, and the readiness peeks reach only
    /// inaccessible memory — which keeps frame-field loads live across each
    /// re-entry guard — while still *writing* it, because their answer is state
    /// another thread changes.
    #[test]
    fn test_spawn_alloc_is_malloc_shaped_and_peeks_write_inaccessible_memory() {
        let a = entry(sym::SPAWN_ARGS_ALLOC);
        assert!(a.returns_noalias, "a fresh frame is noalias");
        assert_eq!(a.allocsize, Some(AllocSizePlan::bytes(0)), "size arg 0");
        assert_eq!(a.alloc_family, Some(names::ALLOC_FAMILY_AXLE_FRAME));
        assert!(!entry(sym::SPAWN_ARGS_FREE).nofree, "free frees the frame");
        for s in &[sym::CORO_IS_DONE, sym::TASK_IS_ALIVE] {
            let e = entry(s);
            assert_eq!(e.memory, MemoryEffect::InaccessibleMem, "{s}");
            assert!(
                !e.memory.writes_nothing(),
                "{s}: a read-only peek is hoisted out of the loop polling it"
            );
            assert!(e.willreturn && e.nofree, "{s} is a non-driving peek");
        }
    }

    /// `axle_coro_create` reaches no `other` memory (it registers a frame,
    /// runs no user code), so it carries the argmem+inaccessible read-write
    /// summary; `axle_coro_await` carries NO memory summary — bounding it
    /// would let LLVM forward a caller global across a suspension a resumed
    /// coroutine mutated (a miscompile).
    #[test]
    fn coro_create_bounds_memory_await_does_not() {
        assert_eq!(
            entry(sym::CORO_CREATE).memory,
            MemoryEffect::ArgAndInaccessibleMem,
            "create registers a frame and reaches no other memory"
        );
        assert_eq!(
            entry(sym::CORO_AWAIT).memory,
            MemoryEffect::Unknown,
            "await drives resumed user code — its memory effect is unbounded"
        );
    }

    /// The two native string producers carry the `native_producer` gate and
    /// the producer columns, but no `memory` summary (they are absent from
    /// the read-only gate). `__stringConcat` is codegen-emitted, so it is a
    /// producer WITHOUT the native gate.
    #[test]
    fn native_string_producers_carry_producer_columns() {
        for s in &[
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ] {
            let e = entry(s);
            assert!(e.native_producer, "{s} is a native-path producer");
            assert!(e.returns_noalias, "{s} returns a fresh buffer");
            assert!(e.nofree, "{s} frees nothing observable");
            assert!(
                e.willreturn && e.nounwind,
                "{s} always returns, never unwinds"
            );
            assert_eq!(
                e.memory,
                MemoryEffect::ArgAndInaccessibleMem,
                "{s} reads its sources and allocates, reaching no caller global"
            );
        }
        assert!(
            !entry(stdlib_text::STRING_CONCAT_MANGLED).native_producer,
            "concat is codegen-emitted, not a native-path producer"
        );
    }

    /// The variadic `axle_string_concat_n` allocator carries the SAME producer
    /// attributes as its binary sibling `__stringConcat`, so a flat 3+-part
    /// concat is not pessimised harder than a 2-part one. Locks the parity: a
    /// future edit that drops one side's `nounwind` / `noalias` / `nofree` /
    /// `willreturn` fails here. Neither carries an `allocsize` hint (the result
    /// size is the sum of the parts' lengths, not a single-argument function).
    #[test]
    fn variadic_concat_matches_binary_concat_producer_shape() {
        let n = entry(sym::STRING_CONCAT_N);
        let binary = entry(stdlib_text::STRING_CONCAT_MANGLED);
        assert!(
            n.nounwind && n.returns_noalias && n.nofree && n.willreturn,
            "concat_n must carry the full producer set"
        );
        assert_eq!(n.nounwind, binary.nounwind, "nounwind parity");
        assert_eq!(n.returns_noalias, binary.returns_noalias, "noalias parity");
        assert_eq!(n.nofree, binary.nofree, "nofree parity");
        assert_eq!(n.willreturn, binary.willreturn, "willreturn parity");
        assert!(
            n.allocsize.is_none(),
            "concat_n size is a sum, no allocsize"
        );
        assert!(binary.allocsize.is_none(), "binary concat has no allocsize");
    }

    /// A blocking lock is not `willreturn`; `__axle_exit` is `noreturn`.
    #[test]
    fn lock_not_willreturn_exit_noreturn() {
        assert!(!entry(sym::MUTEX_LOCK).willreturn, "lock can block forever");
        assert!(never_returns(sym::EXIT));
        assert!(!entry(sym::MUTEX_LOCK).nosync);
        assert!(!entry(sym::REFCOUNT_INCREMENT).nosync);
    }

    // ───────────────────────────── golden matrix ─────────────────────────────
    //
    // A hand-maintained mirror of every `CATALOG` row's EXACT attribute set.
    // Independent second source: a wrong attribute flipped on any row — or a
    // reintroduction of the allocator model on `SHARED_ALLOC` — fails here
    // instead of shipping as an IR-corruption bug with no diagnostic.

    /// The exact base-pointer allocator set: the symbols whose returned
    /// pointer IS the base of their allocation, so LLVM may model them as
    /// allocations (`allocsize` + `allockind` + `alloc-family`).
    /// `SHARED_ALLOC` is NOT here — it returns a payload pointer offset past
    /// its base (the -O2 miscompile this whole file guards).
    const ALLOCATOR_MODEL_SYMBOLS: &[&str] = &[
        sym::MALLOC,
        sym::CALLOC,
        sym::HUGE_ALLOC,
        sym::HUGE_CALLOC,
        sym::ARENA_ALLOC_SLOW,
        sym::SPAWN_ARGS_ALLOC,
    ];

    /// Compare a catalogued row against its expected column set, field by
    /// field (`RuntimeAttrSet` has no `PartialEq`, and a per-field failure
    /// message names the offending column).
    fn assert_exact(name: &str, exp: RuntimeAttrSet) {
        let got = entry(name);
        assert_eq!(got.nounwind, exp.nounwind, "{name}: nounwind");
        assert_eq!(
            got.returns_noalias, exp.returns_noalias,
            "{name}: returns_noalias"
        );
        assert_eq!(got.nofree, exp.nofree, "{name}: nofree");
        assert_eq!(got.nosync, exp.nosync, "{name}: nosync");
        assert_eq!(got.willreturn, exp.willreturn, "{name}: willreturn");
        assert_eq!(got.cold, exp.cold, "{name}: cold");
        // These two are the pair that decides whether a call may leave the
        // block it was emitted in. A wrong `speculatable` lets LLVM run a
        // guarded call unguarded; a wrong `noinline` sinks a helper's own loop
        // into the caller's hot one. Both are silent, so both are compared.
        assert_eq!(got.speculatable, exp.speculatable, "{name}: speculatable");
        assert_eq!(got.noinline, exp.noinline, "{name}: noinline");
        assert_eq!(got.allocsize, exp.allocsize, "{name}: allocsize");
        assert_eq!(got.allockind, exp.allockind, "{name}: allockind");
        assert_eq!(got.alloc_family, exp.alloc_family, "{name}: alloc_family");
        assert_eq!(got.memory, exp.memory, "{name}: memory");
        assert_eq!(
            got.native_producer, exp.native_producer,
            "{name}: native_producer"
        );
    }

    /// The complete golden matrix. Every `CATALOG` row is mirrored exactly
    /// once; the final length assertion forces a new catalogue row to be added
    /// here (and thus consciously attributed) before it can land.
    #[test]
    fn catalog_matches_golden_attribute_matrix_exactly() {
        let uninit = AllocFnKind::FRESH_UNINITIALIZED;
        let zeroed = AllocFnKind::FRESH_ZEROED;
        let fam_malloc = names::ALLOC_FAMILY_MALLOC;
        let fam_huge = names::ALLOC_FAMILY_AXLE_HUGE;
        let fam_arena = names::ALLOC_FAMILY_AXLE_ARENA;
        let fam_frame = names::ALLOC_FAMILY_AXLE_FRAME;
        let ro = MemoryEffect::ReadOnly;
        let inacc = MemoryEffect::InaccessibleMemRead;
        let readnone = MemoryEffect::None;
        let alloc = MemoryEffect::InaccessibleMem;
        let argpriv = MemoryEffect::ArgAndInaccessibleMem;
        // The same summary read as a claim about state: runtime-private memory,
        // written as well as read, with no block handed out (`__axle_now`, the
        // task peeks).
        let inacc_rw = MemoryEffect::InaccessibleMem;
        let unbounded = MemoryEffect::Unknown;

        let golden: &[(&str, RuntimeAttrSet)] = &[
            // Loop-invariant division magic prep — a pure integer transform
            // (`memory(none)`), hoisted by LICM.
            (
                sym::SDIV_MAGIC,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    nosync: true,
                    willreturn: true,
                    speculatable: true,
                    noinline: true,
                    memory: readnone,
                    ..STUB
                },
            ),
            // Host last-level cache size — a cached constant from the caller's
            // side, whose body touches the runtime's own atomic and nothing of
            // the caller's.
            (
                host_sym::LLC_BYTES,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    nosync: true,
                    willreturn: true,
                    memory: inacc_rw,
                    ..STUB
                },
            ),
            // Exception-state pollers — pure reads of the TLS slot.
            (
                sym::HAS_EXCEPTION,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    nosync: true,
                    willreturn: true,
                    memory: ro,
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
                    memory: ro,
                    ..STUB
                },
            ),
            (
                sym::TAKE_EXCEPTION,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            // O(1) / bounded string header reads.
            (
                sym::STRING_BYTE_LEN,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            (
                sym::STRING_BYTE_AT,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            (
                sym::STRING_CHAR_COUNT_PREFIX,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: ro,
                    ..STUB
                },
            ),
            // Abort / throw / panic paths.
            (
                sym::UNHANDLED_EXCEPTION,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::THROW,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::NATIVE_THROW,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::REGISTER_EXCEPTION_CLASS,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::REGISTER_EXCEPTION_CLASSES,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::EXCEPTION_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    cold: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::PANIC_MSG,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::PANIC_OOB,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::PANIC_NARROW,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // libc base-pointer allocators.
            (
                sym::MALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_malloc),
                    memory: alloc,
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
                    allocsize: Some(AllocSizePlan::elements(1, 0)),
                    allockind: Some(zeroed),
                    alloc_family: Some(fam_malloc),
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            // The huge tier's release. `sym::FREE` needs no `memory` because
            // LLVM knows that name; this one it does not, so an absent summary
            // leaves it a full clobber of every location.
            (
                sym::HUGE_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: MemoryEffect::ArgAndInaccessibleMem,
                    ..STUB
                },
            ),
            // Huge-page base-pointer allocators.
            (
                sym::HUGE_ALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_huge),
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::HUGE_CALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::elements(1, 0)),
                    allockind: Some(zeroed),
                    alloc_family: Some(fam_huge),
                    memory: alloc,
                    ..STUB
                },
            ),
            // The offset-return allocator — noalias ONLY, no allocator model.
            (
                sym::SHARED_ALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            // The cache behind it: noalias, no allocator model, its own free.
            (
                sym::SHARED_CACHE_ALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::SHARED_CACHE_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::ARENA_ALLOC_SLOW,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_arena),
                    memory: argpriv,
                    ..STUB
                },
            ),
            // Refcount atomics.
            (
                sym::REFCOUNT_INCREMENT,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::REFCOUNT_DECREMENT,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // Arena helpers.
            (
                sym::ARENA_ALLOCATE,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_RESET,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::ARENA_MARK,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_RESET_TO_MARK,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            // Arena finalizers: the registration, the watermark read, and the
            // drain. Only the drain runs user code, and it is the only one of
            // the three that cannot be bounded.
            (
                sym::ARENA_PUSH_FINALIZER,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_FINALIZERS_LEN,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc,
                    ..STUB
                },
            ),
            (
                sym::ARENA_RUN_FINALIZERS_TO,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // Mutex / clock / exit.
            (
                sym::MUTEX_LOCK,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::MUTEX_UNLOCK,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::NOW,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc_rw,
                    ..STUB
                },
            ),
            (
                sym::EXIT,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // Coroutine / async family.
            (
                sym::SPAWN_ARGS_ALLOC,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    allocsize: Some(AllocSizePlan::bytes(0)),
                    allockind: Some(uninit),
                    alloc_family: Some(fam_frame),
                    memory: alloc,
                    ..STUB
                },
            ),
            (
                sym::SPAWN_ARGS_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::CORO_CREATE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: MemoryEffect::ArgAndInaccessibleMem,
                    ..STUB
                },
            ),
            (
                sym::CORO_IS_DONE,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc_rw,
                    ..STUB
                },
            ),
            (
                sym::TASK_IS_ALIVE,
                RuntimeAttrSet {
                    nounwind: true,
                    nofree: true,
                    willreturn: true,
                    memory: inacc_rw,
                    ..STUB
                },
            ),
            // The stackful launch — a hand-off to a peer, so unbounded.
            (
                sym::TASK_SPAWN,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::TASK_SPAWN_RELEASING,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // The timeout's raise — `axle_native_throw`'s shape.
            (
                sym::RAISE_TIMEOUT,
                RuntimeAttrSet {
                    nounwind: true,
                    cold: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::CORO_AWAIT,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::AWAIT,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::CORO_WAIT_FOR,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::CORO_CANCEL,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_BEGIN,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_STEP,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_COUNT,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_RESULTS,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            (
                sym::JOIN_FINISH,
                RuntimeAttrSet {
                    nounwind: true,
                    memory: unbounded,
                    ..STUB
                },
            ),
            // String producers — fresh noalias buffer, no allocator model
            // (the result size is a sum of the inputs, not a single arg).
            (
                stdlib_text::STRING_CONCAT_MANGLED,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::STRING_CONCAT_N,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                sym::STRING_CLONE,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            // The owned-string release: its own block plus the recycler's
            // state, no caller global, and it may hand the block to the allocator.
            (
                sym::STRING_POOL_FREE,
                RuntimeAttrSet {
                    nounwind: true,
                    willreturn: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                stdlib_text::STRING_REPEAT_MANGLED,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    native_producer: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
            (
                stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
                RuntimeAttrSet {
                    nounwind: true,
                    returns_noalias: true,
                    nofree: true,
                    willreturn: true,
                    native_producer: true,
                    memory: argpriv,
                    ..STUB
                },
            ),
        ];

        for (name, exp) in golden {
            assert_exact(name, *exp);
        }
        assert_eq!(
            golden.len(),
            CATALOG.len(),
            "every CATALOG row must be mirrored exactly once in the golden \
             matrix — a new row was added without a conscious attribute set"
        );
    }

    /// **The class-of-bug lock.** The allocator model (`allocsize` +
    /// `allockind` + `alloc-family`) may be carried by EXACTLY the
    /// base-pointer allocators and no other symbol. Re-adding it to
    /// `SHARED_ALLOC` (or to any future offset-returning allocator) reddens
    /// this test — the -O2 miscompile cannot silently return.
    #[test]
    fn allocator_model_is_carried_by_exactly_the_base_pointer_allocators() {
        for (name, set) in CATALOG {
            let has_model = set.allocsize.is_some();
            let expected = ALLOCATOR_MODEL_SYMBOLS.contains(name);
            assert_eq!(
                has_model, expected,
                "{name}: allocator model presence must match the base-pointer set"
            );
        }
    }

    /// The three allocator-model columns always travel as a unit: a row with
    /// `allocsize` but no `alloc-family` (or vice versa) is a half-model LLVM
    /// reads inconsistently. Locks that no one adds one column without the
    /// others.
    #[test]
    fn allocator_model_columns_are_all_present_or_all_absent() {
        for (name, set) in CATALOG {
            let a = set.allocsize.is_some();
            let k = set.allockind.is_some();
            let f = set.alloc_family.is_some();
            assert_eq!(a, k, "{name}: allocsize vs allockind must agree");
            assert_eq!(k, f, "{name}: allockind vs alloc-family must agree");
        }
    }

    /// `SHARED_ALLOC` carries `returns_noalias` and the purity hints, and
    /// NONE of the allocator-model columns — the offset-return invariant, the
    /// exact fix for the -O2 miscompile.
    #[test]
    fn shared_alloc_carries_only_returns_noalias_no_allocator_model() {
        let e = entry(sym::SHARED_ALLOC);
        assert!(e.returns_noalias, "a fresh shared pointer is noalias");
        assert!(e.nounwind && e.nofree && e.willreturn, "purity hints stay");
        assert!(
            e.allocsize.is_none(),
            "NO allocsize — the returned pointer is not the allocation base"
        );
        assert!(
            e.allockind.is_none(),
            "NO allockind — not a modellable alloc"
        );
        assert!(
            e.alloc_family.is_none(),
            "NO alloc-family — an offset return joins no free-pairing family"
        );
        assert_eq!(
            e.memory,
            MemoryEffect::InaccessibleMem,
            "the offset return bars the allocator MODEL, not the memory summary: the block is storage no caller could name before the call"
        );
    }

    /// The malloc-shape base allocators return uninitialised memory sized by a
    /// single argument.
    #[test]
    fn malloc_shape_allocators_are_uninitialized_single_arg() {
        for s in &[sym::MALLOC, sym::HUGE_ALLOC, sym::ARENA_ALLOC_SLOW] {
            let e = entry(s);
            assert_eq!(
                e.allocsize,
                Some(AllocSizePlan::bytes(0)),
                "{s}: single size arg"
            );
            assert_eq!(
                e.allockind,
                Some(AllocFnKind::FRESH_UNINITIALIZED),
                "{s}: uninitialised"
            );
        }
        // The frame allocator is malloc-shaped too.
        let frame = entry(sym::SPAWN_ARGS_ALLOC);
        assert_eq!(frame.allocsize, Some(AllocSizePlan::bytes(0)));
        assert_eq!(frame.allockind, Some(AllocFnKind::FRESH_UNINITIALIZED));
    }

    /// The calloc-shape base allocators return zeroed memory sized by
    /// `elt = arg1`, `num = arg0` — the two indices are DISTINCT (an inversion
    /// would compute the wrong buffer size).
    #[test]
    fn calloc_shape_allocators_are_zeroed_two_arg() {
        for s in &[sym::CALLOC, sym::HUGE_CALLOC] {
            let e = entry(s);
            assert_eq!(
                e.allocsize,
                Some(AllocSizePlan::elements(1, 0)),
                "{s}: (elt=1, num=0)"
            );
            assert_eq!(e.allockind, Some(AllocFnKind::FRESH_ZEROED), "{s}: zeroed");
            let alloc = e.allocsize.expect("calloc-shape has allocsize");
            assert_ne!(
                Some(alloc.elt_size_arg),
                alloc.num_elts_arg,
                "{s}: elt and num indices must differ"
            );
        }
    }

    /// `alloc-family` partitions the allocator graph into exactly the intended
    /// alloc/free pairing groups: the libc `malloc`/`calloc` pair, the huge-page
    /// `huge_alloc`/`huge_calloc` pair, and one single-allocator family each for
    /// arena and frame. Crucially `axle_shared` has NO members — `SHARED_ALLOC`
    /// dropped its family with the rest of the allocator model. A future
    /// allocator landing in the wrong family (or re-adding `axle_shared`)
    /// reddens here.
    #[test]
    fn alloc_family_partition_is_exactly_the_intended_groups() {
        use std::collections::HashMap;

        let mut by_family: HashMap<&str, Vec<&str>> = HashMap::new();
        for (name, set) in CATALOG {
            if let Some(fam) = set.alloc_family {
                by_family.entry(fam).or_default().push(name);
            }
        }
        let mut group = |fam: &str| {
            let mut members = by_family
                .remove(fam)
                .unwrap_or_else(|| panic!("family {fam} must be present"));
            members.sort_unstable();
            members
        };
        assert_eq!(
            group(names::ALLOC_FAMILY_MALLOC),
            {
                let mut e = vec![sym::CALLOC, sym::MALLOC];
                e.sort_unstable();
                e
            },
            "malloc family is exactly malloc + calloc"
        );
        assert_eq!(
            group(names::ALLOC_FAMILY_AXLE_HUGE),
            {
                let mut e = vec![sym::HUGE_ALLOC, sym::HUGE_CALLOC];
                e.sort_unstable();
                e
            },
            "huge family is exactly huge_alloc + huge_calloc"
        );
        assert_eq!(
            group(names::ALLOC_FAMILY_AXLE_ARENA),
            vec![sym::ARENA_ALLOC_SLOW],
            "arena family holds only the slow-path allocator"
        );
        assert_eq!(
            group(names::ALLOC_FAMILY_AXLE_FRAME),
            vec![sym::SPAWN_ARGS_ALLOC],
            "frame family holds only the spawn-args allocator"
        );
        // The offset-return allocator's family must be entirely absent:
        // SHARED_ALLOC carries no `"axle_shared"` family, so this asserts on
        // the literal rather than the constant.
        assert!(
            !by_family.contains_key("axle_shared"),
            "axle_shared must have NO members — SHARED_ALLOC carries no family"
        );
        assert!(
            by_family.is_empty(),
            "no unexpected alloc-family remains: {by_family:?}"
        );
    }

    /// The `allockind` kinds and `alloc-family` constants hold their exact LLVM
    /// spellings — a rename that silently diverged from the runtime's
    /// free-pairing tags would corrupt LLVM's alloc/free reasoning.
    #[test]
    fn allockind_and_family_constants_have_exact_spellings() {
        assert_eq!(
            AllocFnKind::FRESH_UNINITIALIZED.spelling(),
            "alloc,uninitialized"
        );
        assert_eq!(AllocFnKind::FRESH_ZEROED.spelling(), "alloc,zeroed");
        assert_eq!(names::ALLOC_FAMILY_MALLOC, "malloc");
        assert_eq!(names::ALLOC_FAMILY_AXLE_HUGE, "axle_huge");
        assert_eq!(names::ALLOC_FAMILY_AXLE_ARENA, "axle_arena");
        assert_eq!(names::ALLOC_FAMILY_AXLE_FRAME, "axle_frame");
        // Every catalogued allockind is one of the two known spellings.
        for (name, set) in CATALOG {
            if let Some(k) = set.allockind {
                assert!(
                    k == AllocFnKind::FRESH_UNINITIALIZED || k == AllocFnKind::FRESH_ZEROED,
                    "{name}: unknown allockind {k:?}"
                );
            }
        }
    }

    /// `nosync` is stamped on EXACTLY the helpers that touch no atomic /
    /// observable synchronised state: the two exception-state pollers, the
    /// pure `sdiv_magic` transform, and the host cache-size query.
    #[test]
    fn nosync_is_carried_by_exactly_the_pure_and_polling_helpers() {
        for (name, set) in CATALOG {
            let expected = *name == sym::HAS_EXCEPTION
                || *name == sym::CURRENT_EXCEPTION_CLASS_ID
                || *name == sym::SDIV_MAGIC
                || *name == host_sym::LLC_BYTES;
            assert_eq!(set.nosync, expected, "{name}: nosync");
        }
    }

    /// `speculatable` is stamped on EXACTLY the total, `memory(none)` query.
    /// The attribute says a call may be executed where the program would not
    /// have executed it — sound only for a helper that cannot fault, diverge
    /// or observe anything, so the set is closed on purpose: a helper that
    /// caches into a static, however privately, is not in it.
    #[test]
    fn speculatable_is_carried_by_exactly_the_total_pure_queries() {
        for (name, set) in CATALOG {
            let expected = *name == sym::SDIV_MAGIC;
            assert_eq!(set.speculatable, expected, "{name}: speculatable");
            if set.speculatable {
                assert_eq!(
                    set.memory,
                    MemoryEffect::None,
                    "{name}: a speculatable helper must also read and write nothing"
                );
                assert!(
                    set.willreturn && set.nounwind,
                    "{name}: a speculatable helper must be total"
                );
            }
        }
    }

    /// `noreturn` is stamped on EXACTLY the process-terminating helpers.
    /// `THROW` / `NATIVE_THROW` stash into the TLS slot and RETURN (the poll
    /// epilogue propagates), so they must NOT be `noreturn`.
    #[test]
    fn noreturn_is_carried_by_exactly_the_terminating_helpers() {
        let terminating = [
            sym::UNHANDLED_EXCEPTION,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
            sym::EXIT,
        ];
        for (name, _) in CATALOG {
            let expected = terminating.contains(name);
            assert_eq!(never_returns(name), expected, "{name}: noreturn");
        }
        assert!(
            !never_returns(sym::THROW),
            "throw returns to the poll epilogue"
        );
        assert!(!never_returns(sym::NATIVE_THROW), "native throw returns");
    }

    /// `cold` is stamped on EXACTLY the exception / panic paths and the
    /// once-per-process exception registration, and on NO
    /// allocator (a cold allocator would be laid off the hot path it drives).
    #[test]
    fn cold_is_carried_by_exactly_the_exception_paths() {
        let cold_set = [
            sym::UNHANDLED_EXCEPTION,
            sym::THROW,
            sym::NATIVE_THROW,
            sym::REGISTER_EXCEPTION_CLASS,
            sym::REGISTER_EXCEPTION_CLASSES,
            sym::EXCEPTION_FREE,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
            sym::RAISE_TIMEOUT,
        ];
        for (name, set) in CATALOG {
            assert_eq!(set.cold, cold_set.contains(name), "{name}: cold");
        }
        for s in ALLOCATOR_MODEL_SYMBOLS {
            assert!(!entry(s).cold, "{s}: an allocator is never cold");
        }
    }

    /// Every catalogued runtime helper is `nounwind` — under `panic = abort`
    /// no runtime call can unwind, and the whole optimisation story (folding
    /// the `axle_has_exception` poll across calls) rests on it.
    #[test]
    fn every_catalog_entry_is_nounwind() {
        for (name, set) in CATALOG {
            assert!(
                set.nounwind,
                "{name}: every runtime helper must be nounwind"
            );
        }
    }

    /// `returns_noalias` is carried by EXACTLY the pointer-returning producers
    /// (allocators + string producers). A void / integer-returning helper that
    /// grew a return-position `noalias` would be nonsense LLVM might act on.
    #[test]
    fn returns_noalias_is_carried_by_exactly_the_pointer_producers() {
        let producers = [
            sym::MALLOC,
            sym::CALLOC,
            sym::HUGE_ALLOC,
            sym::HUGE_CALLOC,
            sym::SHARED_ALLOC,
            sym::SHARED_CACHE_ALLOC,
            sym::ARENA_ALLOC_SLOW,
            sym::SPAWN_ARGS_ALLOC,
            sym::STRING_CONCAT_N,
            sym::STRING_CLONE,
            stdlib_text::STRING_CONCAT_MANGLED,
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ];
        for (name, set) in CATALOG {
            assert_eq!(
                set.returns_noalias,
                producers.contains(name),
                "{name}: returns_noalias"
            );
        }
    }

    /// Every row states a `memory(…)` verdict, and every **refusal** to bound
    /// one is named here with its reason.
    ///
    /// The type already forces a verdict to be typed out — `memory` is not an
    /// `Option`. What the type cannot force is that the verdict was *thought
    /// about*: `MemoryEffect::Unknown` emits exactly what an unclassified row
    /// does, so a row that keeps it out of inertia is indistinguishable
    /// from one that keeps it out of necessity — and LLVM then treats the call
    /// as a read-write clobber of every location.
    ///
    /// So the refusals are enumerated. A row that wants `Unknown` joins this
    /// list and says why above its entry in the catalogue; a row that drops
    /// off the list has to bound itself. The direction is the reason the list
    /// is worth its maintenance: **an under-claim is a silent miscompile**
    /// (LLVM forwards a load across a call that wrote it), an over-claim only
    /// loses a fold.
    #[test]
    fn every_row_states_a_memory_verdict_and_every_refusal_is_named() {
        // Deliberately unbounded, grouped by the argument that makes it so.
        let unbounded = [
            // Synchronisation edges.
            sym::REFCOUNT_INCREMENT,
            sym::REFCOUNT_DECREMENT,
            sym::MUTEX_LOCK,
            sym::MUTEX_UNLOCK,
            // The same publication edge, crossed by a launch.
            sym::TASK_SPAWN,
            sym::TASK_SPAWN_RELEASING,
            // Drives user code.
            sym::CORO_AWAIT,
            sym::AWAIT,
            sym::CORO_WAIT_FOR,
            sym::CORO_CANCEL,
            sym::JOIN_BEGIN,
            sym::JOIN_STEP,
            sym::JOIN_COUNT,
            sym::JOIN_RESULTS,
            sym::JOIN_FINISH,
            sym::ARENA_RUN_FINALIZERS_TO,
            // Cold.
            sym::THROW,
            sym::NATIVE_THROW,
            sym::PANIC_MSG,
            sym::PANIC_OOB,
            sym::PANIC_NARROW,
            sym::UNHANDLED_EXCEPTION,
            sym::EXIT,
            sym::RAISE_TIMEOUT,
        ];
        for (name, set) in CATALOG {
            if set.memory == MemoryEffect::Unknown {
                assert!(
                    unbounded.contains(name),
                    "{name} leaves its memory effect unbounded without saying why. Either bound it, or list it in `unbounded` above with the argument that makes the refusal necessary — an absent summary is a full read-write clobber of every location, which is a wrong claim rather than a missing one."
                );
            } else {
                assert!(
                    !unbounded.contains(name),
                    "{name} is listed as deliberately unbounded but now carries a summary; drop it from the list"
                );
            }
        }
    }

    /// The bounded half, spelled out: which rows claim what, and why that is
    /// the shape of each family.
    #[test]
    fn bounded_summaries_partition_exactly() {
        let read_only = [
            sym::HAS_EXCEPTION,
            sym::CURRENT_EXCEPTION_CLASS_ID,
            sym::STRING_BYTE_LEN,
            sym::STRING_BYTE_AT,
            sym::STRING_CHAR_COUNT_PREFIX,
        ];
        let inaccessible_read = [sym::ARENA_MARK, sym::ARENA_FINALIZERS_LEN];
        let allocator = [
            sym::MALLOC,
            sym::CALLOC,
            sym::HUGE_ALLOC,
            sym::HUGE_CALLOC,
            sym::SHARED_ALLOC,
            sym::SHARED_CACHE_ALLOC,
            sym::ARENA_ALLOCATE,
            sym::SPAWN_ARGS_ALLOC,
            sym::ARENA_PUSH_FINALIZER,
            sym::TAKE_EXCEPTION,
        ];
        let inaccessible_readwrite = [
            sym::NOW,
            sym::CORO_IS_DONE,
            sym::TASK_IS_ALIVE,
            host_sym::LLC_BYTES,
        ];
        let arg_and_private = [
            sym::FREE,
            sym::HUGE_FREE,
            sym::SHARED_CACHE_FREE,
            sym::SPAWN_ARGS_FREE,
            sym::REGISTER_EXCEPTION_CLASS,
            sym::REGISTER_EXCEPTION_CLASSES,
            sym::EXCEPTION_FREE,
            sym::ARENA_ALLOC_SLOW,
            sym::ARENA_RESET,
            sym::ARENA_RESET_TO_MARK,
            sym::CORO_CREATE,
            sym::STRING_CONCAT_N,
            sym::STRING_CLONE,
            sym::STRING_POOL_FREE,
            stdlib_text::STRING_CONCAT_MANGLED,
            stdlib_text::STRING_REPEAT_MANGLED,
            stdlib_text::TXT_FORMAT_DECIMAL_MANGLED,
        ];
        let none = [sym::SDIV_MAGIC];

        for (name, set) in CATALOG {
            let expected = if read_only.contains(name) {
                MemoryEffect::ReadOnly
            } else if inaccessible_read.contains(name) {
                MemoryEffect::InaccessibleMemRead
            } else if allocator.contains(name) || inaccessible_readwrite.contains(name) {
                MemoryEffect::InaccessibleMem
            } else if arg_and_private.contains(name) {
                MemoryEffect::ArgAndInaccessibleMem
            } else if none.contains(name) {
                MemoryEffect::None
            } else {
                MemoryEffect::Unknown
            };
            assert_eq!(set.memory, expected, "{name}: memory summary");
        }
    }

    /// Cross-crate ABI lock: the offset-return allocator's LLVM symbol name is
    /// exactly the one the runtime exports, and the base allocators keep their
    /// libc / runtime spellings. A rename here without a matching runtime edit
    /// is a link-time break or a wrong-symbol link.
    #[test]
    fn catalog_symbol_names_match_the_abi_constants() {
        assert_eq!(sym::SHARED_ALLOC, "axle_shared_alloc");
        assert_eq!(sym::MALLOC, "malloc");
        assert_eq!(sym::CALLOC, "calloc");
        assert_eq!(sym::FREE, "free");
        assert_eq!(sym::HUGE_ALLOC, "__axle_runtime_huge_alloc");
        assert_eq!(sym::HUGE_CALLOC, "__axle_runtime_huge_calloc");
        assert_eq!(sym::ARENA_ALLOC_SLOW, "axle_arena_alloc_slow");
        assert_eq!(sym::SPAWN_ARGS_ALLOC, "axle_spawn_args_alloc");
        assert_eq!(sym::EXIT, "__axle_exit");
    }

    /// The catalogued allocators that ARE registered in `runtime_fn` agree on
    /// signature shape: `MALLOC` / `SHARED_ALLOC` are `(i64) -> ptr`, and every
    /// `allocsize` argument index the catalogue stamps is a valid parameter
    /// slot for that signature (an out-of-range index is UB LLVM reads off a
    /// non-existent argument).
    #[test]
    fn catalogued_allocators_agree_with_runtime_fn_signatures() {
        use axle_common::abi::runtime_fn::{ReturnTy, RUNTIME_FUNCTIONS};

        let def = |symbol: &str| {
            RUNTIME_FUNCTIONS
                .iter()
                .find(|d| d.llvm_symbol == symbol)
                .unwrap_or_else(|| panic!("{symbol} missing from RUNTIME_FUNCTIONS"))
        };
        for s in &[sym::MALLOC, sym::SHARED_ALLOC] {
            let d = def(s);
            assert_eq!(d.ret, ReturnTy::Ptr, "{s} returns a pointer");
            assert_eq!(d.params.len(), 1, "{s} takes one size argument");
        }
        // `SHARED_ALLOC` keeps its `(i64) -> ptr` runtime signature even though
        // it carries no `allocsize` (the payload-offset return is why).
        assert!(
            entry(sym::SHARED_ALLOC).allocsize.is_none(),
            "shared alloc carries no allocsize despite its (i64)->ptr shape"
        );
        // Every catalogued `allocsize` index must be a real parameter slot of
        // the declared signature; `apply_fn_plan` refuses an out-of-range
        // operand in a build, this reads the same question off the two tables.
        // Only the symbols `RUNTIME_FUNCTIONS` describes can be asked.
        for (name, set) in CATALOG {
            let (Some(alloc), Some(d)) = (
                set.allocsize,
                RUNTIME_FUNCTIONS.iter().find(|d| d.llvm_symbol == *name),
            ) else {
                continue;
            };
            let arity = d.params.len() as u32;
            for slot in [Some(alloc.elt_size_arg), alloc.num_elts_arg]
                .into_iter()
                .flatten()
            {
                assert!(
                    slot < arity,
                    "{name}: allocsize names argument {slot} of a {arity}-parameter signature"
                );
            }
        }
    }

    // ─────────────────────── the row projected onto a plan ───────────────────────

    /// `malloc`'s row comes to exactly the attribute set LLVM reads off a
    /// libc allocator — asserted as an **equality of values**, with no LLVM
    /// context and no printed IR.
    ///
    /// This is what the projection buys: an IR text search cannot tell
    /// `noalias` on the return from `noalias` on a parameter, and a plan says
    /// which position each attribute lands on, as data.
    #[test]
    fn malloc_row_projects_onto_the_libc_allocator_plan() {
        let set = entry(sym::MALLOC);
        assert_eq!(
            set.plan(sym::MALLOC),
            FnAttrPlan {
                // No `nosync`: libc's allocator takes a lock, so it
                // synchronises.
                fn_attrs: vec![AttrKind::Nounwind, AttrKind::Nofree, AttrKind::Willreturn],
                memory: memory_effect::memory_effect_spec(MemoryEffect::InaccessibleMem),
                allocsize: Some(AllocSizePlan::bytes(0)),
                alloc_kind: Some(AllocFnKind::FRESH_UNINITIALIZED),
                strings: vec![(
                    names::FN_ALLOC_FAMILY.to_string(),
                    names::ALLOC_FAMILY_MALLOC.to_string()
                )],
                ret: ReturnAttrPlan {
                    attrs: vec![AttrKind::Noalias],
                    dereferenceable: None,
                },
                ..Default::default()
            }
        );
    }

    /// `noreturn` is the one attribute that is not a column: it comes from
    /// `abi::never_returns`, which sema reads too. The projection takes the
    /// symbol for exactly that, so the plan of a never-returning helper
    /// carries it and the plan of a row without one does not — and the pair
    /// is what would go silent if the projection stopped consulting the list.
    #[test]
    fn a_never_returning_symbol_earns_noreturn_from_the_shared_list() {
        assert!(
            never_returns(sym::EXIT),
            "the shared list names __axle_exit"
        );
        assert!(
            entry(sym::EXIT)
                .plan(sym::EXIT)
                .fn_attrs
                .contains(&AttrKind::Noreturn),
            "a never-returning helper's plan must carry noreturn"
        );
        assert!(
            !entry(sym::MALLOC)
                .plan(sym::MALLOC)
                .fn_attrs
                .contains(&AttrKind::Noreturn),
            "a returning allocator's plan must not"
        );
    }

    // ─────────────────── end-to-end round-trip through `apply` ───────────────────

    /// Stamping `SHARED_ALLOC` through the real `apply` path emits a
    /// return-position `noalias` and NONE of the allocator-model attributes in
    /// the printed IR. This is the standing proof at the IR level: even if a
    /// future edit reintroduced the columns to the row, this reads the actual
    /// LLVM output and fails.
    #[test]
    fn apply_shared_alloc_emits_noalias_but_no_allocator_model_in_ir() {
        let ctx = Context::new();
        let module = ctx.open_module("t");
        let ptr = ctx.types().pointer();
        let i64_ty = ctx.types().int(IntBits::B64);
        let f = module.declare_function(
            sym::SHARED_ALLOC,
            FnParams::new().and(i64_ty).fn_type(ptr),
            None,
        );
        apply(ctx.types(), sym::SHARED_ALLOC, f)
            .expect("the catalogued row must apply to the signature it is declared with");
        let ir = module.ir_text();
        assert!(
            ir.contains("noalias"),
            "shared alloc keeps noalias; got:\n{ir}"
        );
        assert!(
            !ir.contains("allocsize"),
            "shared alloc must carry NO allocsize; got:\n{ir}"
        );
        assert!(
            !ir.contains("allockind"),
            "shared alloc must carry NO allockind; got:\n{ir}"
        );
        assert!(
            !ir.contains("alloc-family"),
            "shared alloc must carry NO alloc-family; got:\n{ir}"
        );
    }

    /// The cache allocator's row: a fresh block, nothing freed.
    #[test]
    fn test_shared_cache_alloc_row_hands_out_a_fresh_block_and_frees_nothing() {
        let e = entry(sym::SHARED_CACHE_ALLOC);
        assert!(
            e.returns_noalias,
            "a recycled or fresh block is held by no one else"
        );
        assert!(e.nounwind && e.nofree && e.willreturn);
        assert_eq!(
            e.memory,
            MemoryEffect::InaccessibleMem,
            "its state is the thread's free list"
        );
        assert!(
            e.allocsize.is_none() && e.allockind.is_none() && e.alloc_family.is_none(),
            "no allocator model: the pair is the cache's own free, not libc's"
        );
    }

    /// Unlike its allocator, the cache's free may free.
    #[test]
    fn test_shared_cache_free_row_may_free_and_writes_only_its_argument() {
        let e = entry(sym::SHARED_CACHE_FREE);
        assert!(!e.nofree, "a full class goes back to the allocator");
        assert!(e.nounwind && e.willreturn);
        assert_eq!(e.memory, MemoryEffect::ArgAndInaccessibleMem);
        assert!(!e.returns_noalias, "it returns nothing");
    }

    /// A bare declaration the fold left behind comes out carrying its row.
    #[test]
    fn test_restamp_folded_attributes_a_declaration() {
        let ctx = Context::new();
        let module = ctx.open_module("t");
        let ptr = ctx.types().pointer();
        let i64_ty = ctx.types().int(IntBits::B64);
        module.declare_function(
            sym::SHARED_CACHE_ALLOC,
            FnParams::new().and(i64_ty).fn_type(ptr),
            None,
        );
        restamp_folded(ctx.types(), &module).expect("a catalogued declaration restamps");
        let ir = module.ir_text();
        let declaration = ir
            .lines()
            .find(|l| l.contains(&format!("@{}", sym::SHARED_CACHE_ALLOC)))
            .unwrap_or_else(|| {
                panic!(
                    "the declaration is printed; got:
{ir}"
                )
            });
        assert!(
            declaration.contains("noalias"),
            "the folded-in declaration must carry the row's return noalias; got:
{ir}"
        );
    }

    /// The release the folded `axle_string_free` leaf calls arrives as rustc's
    /// bare declaration; after the restamp it is bounded to its argument and the
    /// recycler's state, and still may free. Without the row it carries no
    /// `memory(…)` at all, which LLVM reads as a clobber of every global.
    #[test]
    fn test_restamp_folded_bounds_the_string_pool_release() {
        let ctx = Context::new();
        let module = ctx.open_module("t");
        let ptr = ctx.types().pointer();
        let i64_ty = ctx.types().int(IntBits::B64);
        module.declare_function(
            sym::STRING_POOL_FREE,
            FnParams::new()
                .and(ptr)
                .and(i64_ty)
                .fn_type_void(ctx.types()),
            None,
        );
        restamp_folded(ctx.types(), &module).expect("a catalogued declaration restamps");
        let ir = module.ir_text();
        assert!(
            ir.contains("memory(argmem: readwrite, inaccessiblemem: readwrite)"),
            "the release must be bounded to its argument and the recycler; got:\n{ir}"
        );
        assert!(
            !ir.contains("nofree"),
            "the release hands blocks back to the allocator; got:\n{ir}"
        );
    }

    /// Stamping `MALLOC` through `apply` emits the full allocator model — the
    /// contrast that proves the `SHARED_ALLOC` absence above is a deliberate
    /// difference, not a broken stamping path.
    #[test]
    fn apply_malloc_emits_the_full_allocator_model_in_ir() {
        let ctx = Context::new();
        let module = ctx.open_module("t");
        let ptr = ctx.types().pointer();
        let i64_ty = ctx.types().int(IntBits::B64);
        let f =
            module.declare_function(sym::MALLOC, FnParams::new().and(i64_ty).fn_type(ptr), None);
        apply(ctx.types(), sym::MALLOC, f)
            .expect("the catalogued row must apply to the signature it is declared with");
        let ir = module.ir_text();
        assert!(ir.contains("noalias"), "malloc is noalias; got:\n{ir}");
        assert!(ir.contains("allocsize(0)"), "malloc size arg 0; got:\n{ir}");
        assert!(
            ir.contains("allockind(\"alloc,uninitialized\")"),
            "malloc allockind; got:\n{ir}"
        );
        assert!(
            !ir.contains("\"allockind\"="),
            "allockind is LLVM's integer attribute, not a string one; got:\n{ir}"
        );
        assert!(
            ir.contains("\"alloc-family\"=\"malloc\""),
            "malloc family; got:\n{ir}"
        );
    }

    /// A symbol absent from `CATALOG` is a no-op for `apply` — no attribute is
    /// stamped, so an unrelated function keeps LLVM's pessimistic default.
    #[test]
    fn apply_unknown_symbol_stamps_nothing() {
        let ctx = Context::new();
        let module = ctx.open_module("t");
        let signature = FnParams::new().fn_type_void(ctx.types());
        let f = module.declare_function("not_a_runtime_symbol", signature, None);
        apply(ctx.types(), "not_a_runtime_symbol", f)
            .expect("the catalogued row must apply to the signature it is declared with");
        let ir = module.ir_text();
        assert!(
            !ir.contains("nounwind") && !ir.contains("noalias"),
            "an uncatalogued symbol earns no attributes; got:\n{ir}"
        );
    }

    /// The runtime-call door's question, answered off the `memory` verdict and
    /// nothing else: a pure reader writes nothing, a peek whose answer another
    /// thread writes does, and a name the table does not hold gets the
    /// conservative answer.
    #[test]
    fn test_writes_nothing_follows_the_memory_verdict() {
        assert!(writes_nothing(sym::HAS_EXCEPTION), "the poll only reads");
        assert!(writes_nothing(sym::STRING_BYTE_LEN), "a header read");
        assert!(
            !writes_nothing(sym::TASK_IS_ALIVE),
            "the peek's state moves"
        );
        assert!(!writes_nothing(sym::AWAIT), "await drives user code");
        assert!(
            !writes_nothing("not_a_runtime_symbol"),
            "an uncatalogued callee may write anything"
        );
        for (name, set) in CATALOG {
            assert_eq!(
                writes_nothing(name),
                set.memory.writes_nothing(),
                "{name}: the answer is the row's verdict"
            );
        }
    }

    /// The native-producer gate stamps the producer columns on the two native
    /// string producers and is a no-op for a codegen-emitted producer
    /// (`__stringConcat`) and for a plain allocator (`malloc`).
    #[test]
    fn apply_if_native_producer_fires_only_for_native_rows() {
        let ctx = Context::new();
        let module = ctx.open_module("t");
        let ptr = ctx.types().pointer();
        let rep = module.declare_function(
            stdlib_text::STRING_REPEAT_MANGLED,
            FnParams::new().and(ptr).fn_type(ptr),
            None,
        );
        apply_if_native_producer(ctx.types(), stdlib_text::STRING_REPEAT_MANGLED, rep)
            .expect("the catalogued row must apply to the signature it is declared with");
        assert!(
            rep.text().contains("noalias"),
            "native producer earns its noalias return"
        );
        let cat = module.declare_function(
            stdlib_text::STRING_CONCAT_MANGLED,
            FnParams::new().and(ptr).fn_type(ptr),
            None,
        );
        apply_if_native_producer(ctx.types(), stdlib_text::STRING_CONCAT_MANGLED, cat)
            .expect("the catalogued row must apply to the signature it is declared with");
        assert!(
            !cat.text().contains("noalias"),
            "concat is codegen-emitted — the native gate must skip it"
        );
    }

    // ──────────────── what `-O2` makes of the allocator model ────────────────

    /// `fn dead(n : i64) { allocator(n); }` with `allocator` declared and
    /// attributed through [`apply`], run through LLVM's `default<O2>`. Returns
    /// the optimised module's IR.
    fn optimised_dead_allocation(allocator: &str) -> String {
        let ctx = Context::new();
        let module = ctx.open_module("dead");
        let i64_ty = ctx.types().int(IntBits::B64);
        let allocator_fn = module.declare_function(
            allocator,
            FnParams::new().and(i64_ty).fn_type(ctx.types().pointer()),
            None,
        );
        apply(ctx.types(), allocator, allocator_fn)
            .expect("the row must apply to the signature it is declared with");
        let dead = module.declare_function(
            "dead",
            FnParams::new().and(i64_ty).fn_type_void(ctx.types()),
            None,
        );
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(dead, "entry"));
        let size = dead
            .param(0)
            .and_then(|v| v.as_int())
            .expect("dead takes an i64 size");
        ir.call(allocator_fn, &CallArgs::new().and(size), "block")
            .expect("the allocation call");
        ir.ret(None).expect("a void return");
        module
            .verify()
            .expect("the dead-allocation fixture verifies");

        let host = machine::build_machine(
            machine::host_triple(),
            "generic",
            "",
            machine::OptLevel::None,
            machine::DEFAULT_RELOC,
        )
        .expect("the host triple must yield a machine");
        machine::run_pipeline(&module, &host, machine::PassPipeline::plain("default<O2>"))
            .expect("the O2 pipeline runs");
        module.ir_text()
    }

    /// An allocation whose block nothing reads is deleted at `-O2`, which is the
    /// consequence of marking the row with LLVM's integer `allockind`. Under the
    /// inert string spelling the call stayed: LLVM never consulted it. The huge
    /// tier is the probe because LLVM's library-function table knows `malloc` by
    /// name and would delete that call whatever the row said.
    #[test]
    fn test_an_unused_huge_allocation_is_deleted_at_o2() {
        let ir = optimised_dead_allocation(sym::HUGE_ALLOC);
        let body: String = ir
            .lines()
            .skip_while(|line| !(line.starts_with("define") && line.contains("@dead(")))
            .take_while(|line| !line.starts_with('}'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !body.contains(&format!("@{}(", sym::HUGE_ALLOC)),
            "an unused allocation must be deleted; got:\n{ir}"
        );
    }

    /// The contrast: a freeing-capable helper with no allocator model keeps its
    /// call even when the result is unused, so the deletion above comes from the
    /// `allockind` marking and not from the probe.
    #[test]
    fn test_an_unused_call_without_the_allocator_model_is_kept_at_o2() {
        let ir = optimised_dead_allocation(sym::SHARED_ALLOC);
        assert!(
            ir.contains(&format!("@{}(", sym::SHARED_ALLOC)),
            "a call with no allocator model must survive; got:\n{ir}"
        );
    }
}
