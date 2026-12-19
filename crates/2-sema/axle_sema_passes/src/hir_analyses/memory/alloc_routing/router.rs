//! The routing walk: visits every function body and stamps each allocation site
//! with the strategy `strategy` decides, plus the zeroing every `new T[n]` promises.

use axle_common::DataInit;
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::{journal, strategy};

/// Top-level entry point: visit every function body, stamping each
/// allocation site with its finalised strategy.
pub(crate) fn run(program: &mut HirProgram) {
    let mut router = AllocRouter;
    for f in program.functions.iter_mut() {
        router.visit_block(&mut f.body);
    }
}

pub(super) struct AllocRouter;

impl HirVisitMut for AllocRouter {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Stamp at this node (no child borrow held), then recurse via
        // the canonical exhaustive walk so every nested allocation is
        // reached — including those in lvalue targets and deep
        // expression positions a hand-rolled walk could miss.
        let holder = strategy::ArrayHolder::of(&expr.ty);
        let node = expr.id;
        match &mut expr.kind {
            HirExprKind::Prefetch(_) => {}
            HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => {
                // Stdlib FFI-handle classes are short-circuited by
                // codegen before any malloc/calloc path, so the libc
                // strategy is the correct default for every other
                // heap/stack alloc.
                a.set_strategy(HirAllocStrategy::LibcUnzeroed);
            }
            HirExprKind::SharedAlloc(a) => {
                a.set_strategy(HirAllocStrategy::SharedAlloc);
            }
            HirExprKind::ArenaAlloc(a) => {
                a.set_strategy(HirAllocStrategy::ArenaBump);
            }
            HirExprKind::NewArray(m) => {
                // `new unzeroed T[n]` promises the program writes each slot first, but
                // an element that owns something is torn down slot by slot, so a slot
                // nobody wrote must read null. A generic body learns its element type
                // only once instantiated, which is why this is decided here and not
                // where the form is written.
                m.settle_unzeroed_request();
                let (strat, check) = strategy::decide_new_array(m, holder);
                journal::NewArrayAccount::of(m, holder, strat).record(m, strat, check);
                m.set_strategy(strat);
                m.set_count_check(check);
            }
            HirExprKind::ArrayRepeat {
                value,
                count,
                fill_elision,
                headered,
                ..
            } => {
                let strat = strategy::decide_array_repeat(value, count, *fill_elision, *headered);
                journal::record_array_repeat(node, value, count, *headered, strat);
                // Stamp the byte-replicable fill byte alongside the tier so
                // codegen reads it instead of re-classifying the lowered
                // value. An elided-fill buffer skips the fill entirely, so its
                // byte is irrelevant — leave it `None`.
                let fill = if fill_elision.is_elided() {
                    None
                } else {
                    strategy::byte_replicable_fill_byte(value)
                };
                // The allocation provides the zero fill itself when the fill is the
                // zero byte; any other fill writes every slot after it, and no fill
                // (`fill_elision`) leaves the slots to the program.
                let data_init = match fill {
                    Some(0) => DataInit::Zeroed,
                    Some(_) | None => DataInit::Unzeroed,
                };
                let writes = [
                    expr.kind.set_array_form_strategy(strat),
                    expr.kind.set_array_repeat_fill_byte(fill),
                    expr.kind.set_array_repeat_data_init(data_init),
                ];
                debug_assert!(
                    writes.iter().all(|write| write.was_written()),
                    "an ArrayRepeat arm reached a write door of another form"
                );
            }
            HirExprKind::HeapArrayInit { .. } => {
                // A dynamic `T[]` literal is always a header-bearing libc-heap
                // buffer (never stack / arena), so the paired scope-exit
                // `DropArray` releases it with `libc::free`. Mirrors the
                // `headered` `ArrayRepeat` tier decision.
                let write = expr
                    .kind
                    .set_array_form_strategy(HirAllocStrategy::LibcUnzeroed);
                debug_assert!(
                    write.was_written(),
                    "a HeapArrayInit arm reached a write door of another form"
                );
            }
            HirExprKind::ArrayConcat { .. } => {
                // A spread/concat is a runtime-sized header-bearing libc-heap buffer —
                // never a compile-time constant total, so the constant-only huge tier
                // cannot apply. The libc-vs-huge split is chosen at runtime; the free is tier-agnostic.
                let write = expr
                    .kind
                    .set_array_form_strategy(strategy::decide_array_concat());
                debug_assert!(
                    write.was_written(),
                    "an ArrayConcat arm reached a write door of another form"
                );
            }
            // Non-allocation variants are enumerated, not folded into `_`:
            // a future allocating `HirExprKind` would otherwise fall through,
            // keep the default `LibcUnzeroed` and be freed by `libc::free` — a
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
