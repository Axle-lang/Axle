//! Walk the HIR and stamp [`HirAllocStrategy`] on every allocation
//! site. The decision lives entirely in sema so codegen becomes a
//! transcripteur — for each `HeapAlloc` / `SharedAlloc` /
//! `ArenaAlloc` / `MallocArray` / `ArrayRepeat` site it reads the
//! strategy and dispatches to the matching emission path.
//!
//! Pre-condition : `transforms::uninit_alloc` has already flipped
//! `ArrayRepeat.uninit_ok` where applicable so the classifier sees
//! the final shape.
//!
//! Post-condition : every reachable allocation site has a non-default
//! `strategy` (and, for `MallocArray`, a finalised `runtime_check`).

mod strategy;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

pub(crate) use strategy::{
    array_repeat_freed_when_uninit, classify_array_buffer_init, ArrayBufferDrop,
};

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArrayElementCleanup, ElementOwnership, HirAllocStrategy, HirExpr, HirExprKind, HirFunctionKind,
    HirProgram, HirType, TypeId,
};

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
    let mut router = AllocRouter { has_dtor };
    for f in program.functions.iter_mut() {
        router.visit_block(&mut f.body);
    }
}

struct AllocRouter {
    has_dtor: HashSet<TypeId>,
}

impl AllocRouter {
    /// `true` when a `malloc<T>(n)` buffer must be zeroed, because some
    /// teardown of its elements is a **per-slot walk that reads each slot
    /// pointer**.
    ///
    /// `malloc` leaves the data uninitialised while the header writes
    /// `length = count`, so a slot never written (an `ArrayList`'s capacity
    /// past its length) holds whatever the allocator left there. A walk that
    /// decrements or frees it acts on a garbage pointer; zeroing makes it null,
    /// and every walk shape is null-skipping. A POD element needs no walk, so
    /// it needs no zeroing.
    ///
    /// The question is asked of [`ArrayElementCleanup`] rather than answered
    /// from a second table of element shapes: the walk that reads the slot and
    /// the verdict that names it are one fact, and two tables deciding it is
    /// how a buffer stops being zeroed for a walk that still runs. The match is
    /// exhaustive so a new cleanup variant has to state its answer here instead
    /// of inheriting silence.
    fn zero_data_for(&self, elem: &axle_hir::HirType) -> bool {
        // The widest walk any later caller could ask for. Not an ownership
        // claim: this decides whether the buffer is *zeroed*, and zeroing a
        // buffer whose elements turn out to be borrowed costs a memset and
        // makes an unwritten slot read null instead of garbage. Answering
        // `Borrowed` would leave the slots uninitialised for the one caller
        // that does prove ownership, and its walk would free whatever the
        // allocator left behind.
        let widest = ElementOwnership::owns_objects();
        match ArrayElementCleanup::classify(elem, |c| self.has_dtor.contains(&c), widest) {
            ArrayElementCleanup::RefcountDec(..)
            | ArrayElementCleanup::WeakDec
            | ArrayElementCleanup::DtorThenFree(_)
            | ArrayElementCleanup::FreeString => true,
            // `owns_objects()` withholds the *string* proof — only
            // `hir_builder`'s instantiation stamp holds it — so `classify`
            // cannot name `FreeString` from here however the element reads,
            // and a `string` element arrives as `None`. The walk still exists:
            // a collection's backing `string[]` frees each live slot, and an
            // unwritten slot past the logical length must read null rather
            // than a garbage pointer. This routing site cannot tell which
            // `malloc<string>` feeds a collection, and zeroing one that does
            // not costs a memset and yields a defined null, so it zeroes for
            // all of them; the ownership gate stays in `synth_dtor`.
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
        match &mut expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => {
                // Stdlib FFI-handle classes are short-circuited by
                // codegen before any malloc/calloc path, so the libc
                // strategy is the correct default for every other
                // heap/stack alloc.
                a.strategy = HirAllocStrategy::LibcMalloc;
            }
            HirExprKind::SharedAlloc(a) => {
                a.strategy = HirAllocStrategy::SharedAlloc;
            }
            HirExprKind::ArenaAlloc(a) => {
                a.strategy = HirAllocStrategy::ArenaBump;
            }
            HirExprKind::MallocArray(m) => {
                let (strat, check) = strategy::decide_malloc_array(m);
                m.strategy = strat;
                m.runtime_check = check;
                m.zero_data = self.zero_data_for(&m.elem);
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
                // A spread/concat is a runtime-sized header-bearing libc-heap
                // buffer — its total is never a compile-time constant, so the
                // huge tier (constant-total only) can never apply. The
                // runtime libc-vs-huge tier is chosen inside
                // `malloc_array_core`; the free is tier-agnostic.
                *strat = strategy::decide_array_concat();
            }
            // Every non-allocation variant is enumerated rather than
            // folded into a `_` arm, mirroring the exhaustiveness the
            // codegen dispatchers carry: a future `HirExprKind` that
            // allocates would otherwise fall through here, keep its
            // default `HirAllocStrategy::LibcMalloc`, and be freed by
            // `libc::free` — a silent deallocator mismatch if it really
            // allocated elsewhere (arena, mmap, FFI handle). Adding such
            // a variant must instead break this match's compilation.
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
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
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
