//! The routing walk: visits every function body and stamps each allocation site
//! with the strategy `strategy` decides, plus the zeroing a per-slot teardown needs.

use std::collections::HashSet;

use axle_hir::ty::ElementClassFacts;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArrayElementCleanup, ArrayInit, ElementOwnership, HirAllocStrategy, HirExpr, HirExprKind,
    HirFunctionKind, HirProgram, HirType, HirTypeDef, TypeId,
};

use super::strategy;

/// Top-level entry point: visit every function body, stamping each
/// allocation site with its finalised strategy.
pub(crate) fn run(program: &mut HirProgram) {
    // Classes with a destructor (explicit or synthesised — `synth_dtor`
    // runs in `hir_builder`, before this analysis). Read to decide which
    // `MallocArray` data regions need zeroing so their per-element teardown
    // is null-safe over unwritten slots (see `AllocRouter::zero_data_for`).
    let has_dtor: HashSet<TypeId> = program
        .functions
        .iter()
        .filter_map(|f| match f.kind {
            HirFunctionKind::Destructor { class, .. } => Some(class),
            _ => None,
        })
        .collect();
    // A `dyn Trait` element's per-slot teardown dispatches on the runtime tag,
    // so its buffer must be zeroed like any other teardown-bearing element.
    let trait_ids: HashSet<TypeId> = program
        .types
        .iter()
        .filter(|(_, def)| matches!(def, HirTypeDef::Trait { .. }))
        .map(|(id, _)| *id)
        .collect();
    // A user class is heap-laid-out even when it declares no destructor, so a
    // `malloc<P>(n)` of one must be zeroed before its per-slot free walk. The
    // registry-index handle classes are excluded: their slots hold no address.
    let heap_classes: HashSet<TypeId> = program
        .types
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| {
            axle_hir::ty::is_heap_class(
                program.types.as_slice(),
                &program.stdlib_handle_classes,
                *id,
            )
        })
        .collect();
    let mut router = AllocRouter {
        has_dtor,
        trait_ids,
        heap_classes,
    };
    for f in program.functions.iter_mut() {
        router.visit_block(&mut f.body);
    }
}

pub(super) struct AllocRouter {
    pub(super) has_dtor: HashSet<TypeId>,
    pub(super) trait_ids: HashSet<TypeId>,
    pub(super) heap_classes: HashSet<TypeId>,
}

impl AllocRouter {
    /// `true` when a `malloc<T>(n)` buffer must be zeroed because some
    /// teardown of its elements is a per-slot walk that reads each slot pointer.
    ///
    /// `malloc` leaves the data uninitialised while the header writes
    /// `length = count`, so a slot never written holds allocator garbage; zeroing
    /// makes it null, and every walk shape skips null. A POD element needs
    /// neither walk nor zeroing.
    ///
    /// The verdict is asked of [`ArrayElementCleanup`] rather than a second table
    /// of element shapes, and the match is exhaustive so a new cleanup variant
    /// must state its answer.
    ///
    /// The element is classified under the **widest** ownership any later caller
    /// could prove: zeroing a borrowed-element buffer costs a memset, while
    /// answering `Borrowed` would leave slots uninitialised for the caller that
    /// does own them.
    ///
    /// A `string` element is zeroed although `classify` answers `None`: the
    /// string proof lives in `hir_builder`'s instantiation stamp, and this site
    /// cannot tell which `malloc<string>` feeds a collection's freeing walk.
    fn zero_data_for(&self, elem: &axle_hir::HirType) -> bool {
        let widest = ElementOwnership::owns_objects();
        match ArrayElementCleanup::classify_with_facts(
            elem,
            ElementClassFacts {
                has_dtor: |c| self.has_dtor.contains(&c),
                is_trait: |id| self.trait_ids.contains(&id),
                is_heap_class: |id| self.heap_classes.contains(&id),
            },
            widest,
        ) {
            ArrayElementCleanup::RefcountDec(..)
            | ArrayElementCleanup::WeakDec
            | ArrayElementCleanup::DtorThenFree(_)
            | ArrayElementCleanup::FreeString
            | ArrayElementCleanup::TraitObject(_) => true,
            ArrayElementCleanup::None => matches!(elem, HirType::String),
        }
    }
}

impl HirVisitMut for AllocRouter {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Stamp at this node (no child borrow held), then recurse via
        // the canonical exhaustive walk so every nested allocation is
        // reached — including those in lvalue targets and deep
        // expression positions a hand-rolled walk could miss.
        let holder = strategy::ArrayHolder::of(&expr.ty);
        match &mut expr.kind {
            HirExprKind::Prefetch(_) => {}
            HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => {
                // Stdlib FFI-handle classes are short-circuited by
                // codegen before any malloc/calloc path, so the libc
                // strategy is the correct default for every other
                // heap/stack alloc.
                a.set_strategy(HirAllocStrategy::LibcMalloc);
            }
            HirExprKind::SharedAlloc(a) => {
                a.set_strategy(HirAllocStrategy::SharedAlloc);
            }
            HirExprKind::ArenaAlloc(a) => {
                a.set_strategy(HirAllocStrategy::ArenaBump);
            }
            HirExprKind::MallocArray(m) => {
                let (strat, check) = strategy::decide_malloc_array(m, holder);
                m.set_strategy(strat);
                m.runtime_check = check;
                m.zero_data = m.init == ArrayInit::Zeroed || self.zero_data_for(&m.elem);
            }
            HirExprKind::ArrayRepeat {
                value,
                count,
                uninit_ok,
                strategy: strat,
                fill_byte,
                headered,
            } => {
                *strat = strategy::decide_array_repeat(value, count, *uninit_ok, *headered);
                // Stamp the byte-replicable fill byte alongside the tier so
                // codegen reads it instead of re-classifying the lowered
                // value. A `uninit_ok` buffer skips the fill entirely, so its
                // byte is irrelevant — leave it `None`.
                *fill_byte = if *uninit_ok {
                    None
                } else {
                    strategy::byte_replicable_fill_byte(value)
                };
            }
            HirExprKind::HeapArrayInit {
                strategy: strat, ..
            } => {
                // A dynamic `T[]` literal is always a header-bearing libc-heap
                // buffer (never stack / arena), so the paired scope-exit
                // `DropArray` releases it with `libc::free`. Mirrors the
                // `headered` `ArrayRepeat` tier decision.
                *strat = HirAllocStrategy::LibcMalloc;
            }
            HirExprKind::ArrayConcat {
                strategy: strat, ..
            } => {
                // A spread/concat is a runtime-sized header-bearing libc-heap buffer —
                // never a compile-time constant total, so the constant-only huge tier
                // cannot apply. The libc-vs-huge split is chosen at runtime; the free is tier-agnostic.
                *strat = strategy::decide_array_concat();
            }
            // Non-allocation variants are enumerated, not folded into `_`:
            // a future allocating `HirExprKind` would otherwise fall through,
            // keep the default `LibcMalloc` and be freed by `libc::free` — a
            // silent deallocator mismatch if it really allocated elsewhere.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}
