//! Pre-walk collectors for drop-insertion.
//!
//! Scope-exit cleanup must know, *before* the rewrite walk, three facts
//! about each local so it can decide which scope-exit release to emit
//! (and which to skip to avoid a double-free):
//!
//! - [`collect_locals`] — every local an exit value reads (so a
//!   returned binding is not freed under it).
//! - [`collect_transition_consumed`] — locals consumed by an `own ↔
//!   Shared<T>` transition (the transition lowering frees them itself).
//! - [`collect_moved_out`] — locals moved out of the scope (passed as a
//!   call argument, stored into a field, or spawned) whose new owner
//!   frees them.
//!
//! Each is a small `HirVisit` pass over the function body.

use crate::hir_passes::alias;
use crate::hir_shared::ownership_facts::OwnershipFacts;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
    HirType, HirTypeDef, LocalId, MethodId, TypeId,
};
use std::collections::HashSet;

/// Enum `TypeId`s with ≥1 resource-owning payload field (`string` or an
/// owning object `HeapOwned<User>`) — a local of one gets a scope-exit
/// `DropEnumPayload`. A scalar-only / payload-free enum has nothing to drop,
/// so it is excluded. Keyed off [`HirType::enum_payload_owns_resource`], the
/// same predicate the declaration gate and the codegen drop lowering read.
pub(super) fn collect_owning_enums(program: &HirProgram) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Enum { variants, .. }
                if variants
                    .iter()
                    .any(|v| v.fields.iter().any(|t| t.enum_payload_owns_resource())) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .collect()
}

/// Collect every `LocalId` referenced (read) anywhere inside `expr`.
pub(super) fn collect_locals(expr: &HirExpr) -> HashSet<LocalId> {
    axle_hir::collect_local_reads(expr)
}

/// Collect the locals that may *alias the value* `expr` produces — the
/// subset of reads that genuinely escape through a `return expr` and so
/// must outlive the scope-exit cleanup.
///
/// The difference from [`collect_locals`]: a local passed as a **borrowed
/// positional argument to a free function** cannot be the call's return
/// value (E0513 forbids returning a borrow), so the fresh value can never
/// alias it — that local is pruned from the escaping set and stays
/// freeable at the return. Everything else is kept conservatively: a
/// directly-returned local, a field/index projection, an `own` argument
/// (the callee may hand it back), and every method / constructor / builtin
/// argument (a receiver returns `self`; a ctor stores args into fields).
pub(super) fn collect_exit_escaping_locals(
    expr: &HirExpr,
    facts: &OwnershipFacts,
) -> HashSet<LocalId> {
    let mut v = ExitEscapeCollector {
        locals: HashSet::new(),
        facts,
    };
    v.visit_expr(expr);
    v.locals
}

/// Collect every local that is the direct operand of an `own ↔
/// Shared<T>` transition (`ShareOwned` / `TryUnwrapShared`). The
/// transition lowering frees / drops that operand itself, so the
/// cleanup walker must skip its scope-exit release to avoid a
/// double-free.
pub(super) fn collect_transition_consumed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = TransitionConsumedCollector::default();
    v.visit_block(body);
    v.consumed
}

/// Collect every local that is *moved out* of its scope — passed to an
/// `own` parameter of a call, stored into a field / array slot / through
/// a pointer, or spawned. Its new owner is responsible for freeing it, so
/// a `Shared.try_unwrap` recovery, a heap array buffer, or a `Call`-init
/// owned object in this set must be skipped by the scope-exit drop to
/// avoid a double-free.
///
/// Move vs borrow is read off the callee's parameter ownership
/// (`callee_ownership` / `method_fids`): an argument to an **`own`** param
/// is a move; to a **borrowed** param or method receiver it is not — so a
/// `let m = make(); m.use();` binding stays freeable here. An unknown
/// callee (constructor / builtin / lambda / import — no param list) is
/// conservatively treated as a move, which at worst leaks (memory-safe).
pub(super) fn collect_moved_out(body: &HirBlock, facts: &OwnershipFacts) -> HashSet<LocalId> {
    let mut v = MovedOutCollector {
        moved: HashSet::new(),
        facts,
    };
    v.visit_block(body);
    v.moved
}

/// Collect every local released by an explicit `free(local)` statement.
/// `handle_stmt` does not consume `HirStmtKind::Free`, so a binding the
/// user frees by hand must be skipped by the scope-exit array drop —
/// registering it too would double-free.
pub(super) fn collect_explicit_freed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = ExplicitFreeCollector::default();
    v.visit_block(body);
    v.freed
}

/// Collect every handle-class local whose own `close` teardown method is
/// invoked explicitly in the body (`h.close()`). Such a call already hands
/// back the handle's single `i64` registry slot, so registering a scope-exit
/// `CloseStdlibHandle` for the same local double-releases it (`handles::release`
/// reconstructs a `Box` — a double-free / SIGSEGV, not a silent no-op). The
/// declaration gate already skips a `moved_out` / `explicit_freed` handle for
/// exactly this reason; this is the method-call teardown shape that gate could
/// not see (`collect_explicit_freed` only recognises `HirStmtKind::Free`).
/// `handle_teardown_methods` is the `(class, method)` identity of each handle
/// class's `close`, resolved once in `run` from `stdlib_handle_teardowns`.
pub(super) fn collect_explicit_handle_closes(
    body: &HirBlock,
    handle_teardown_methods: &HashSet<(TypeId, MethodId)>,
) -> HashSet<LocalId> {
    let mut v = ExplicitHandleCloseCollector {
        teardowns: handle_teardown_methods,
        closed: HashSet::new(),
    };
    v.visit_block(body);
    v.closed
}

struct ExplicitHandleCloseCollector<'a> {
    teardowns: &'a HashSet<(TypeId, MethodId)>,
    closed: HashSet<LocalId>,
}

impl HirVisit for ExplicitHandleCloseCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // A handle method call carries its receiver as the first argument
        // (`h.close()` → `Method{class, method}` with `args = [Local(h)]`).
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Method { class, method } = c.target {
                if self.teardowns.contains(&(class, method)) {
                    if let Some(recv) = c.args.first() {
                        if let HirExprKind::Local(id) = recv.kind {
                            self.closed.insert(id);
                        }
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

struct ExitEscapeCollector<'a> {
    locals: HashSet<LocalId>,
    facts: &'a OwnershipFacts,
}

impl HirVisit for ExitEscapeCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.locals.insert(*id);
            }
            // A free-function call yields a fresh value (or one of its
            // `own` args): descend only into the arguments the callee may
            // hand back. A borrowed positional arg cannot be the return
            // (E0513), so pruning its subtree keeps that local freeable.
            HirExprKind::Call(c) if matches!(c.target, HirCallTarget::Function(_)) => {
                for (i, a) in c.args.iter().enumerate() {
                    if self.facts.retains_arg(&c.target, i) {
                        self.visit_expr(a);
                    }
                }
            }
            // An `ArrayConcat` (`[...a, b]` / `a + b` / `a.concat(b)`) allocates
            // a FRESH buffer and COPIES each segment into it — scalars by value,
            // `Shared<U>` by a per-slot `RefcountInc` (`copy_inc`), a borrowed
            // `string` by pointer. No operand's storage is aliased by the
            // result, so no source local escapes through it: pruning the subtree
            // keeps every spread/element source freeable (else a `return a + b`
            // or a block-valued concat would leak its source buffers — and their
            // per-slot `Shared` refs).
            HirExprKind::ArrayConcat { .. } => {}
            // `arr[i] = s` in a block's tail (or a `return`): the block's
            // value is `s`, and `s` is what escapes. The array is the
            // *destination*, not a way out — walking into the target's
            // receiver marked it escaping and suppressed its scope-exit
            // free, leaking the pointer buffer.
            //
            // Only when the escaping value is a `string`. A local array's
            // elements are classified `StringElemOwnership::Borrowed`
            // (`walker_ops::classify_array_element`), so its cleanup is
            // `ArrayElementCleanup::None`: freeing the buffer frees the
            // pointers, never the strings they point at, and the escaped
            // handle survives untouched.
            //
            // Every other element type keeps the old behaviour, and must:
            // an owning element (`HeapOwned<U>[]`, `Shared<U>[]`) carries a
            // real per-slot cleanup, so freeing the array *would* free the
            // value that just escaped. The narrow gate is the whole
            // soundness argument — widening it past `string` reopens a
            // use-after-free.
            HirExprKind::Assign(a)
                if matches!(a.target, HirLValue::Index { .. })
                    && matches!(a.value.ty, HirType::String) =>
            {
                if let HirLValue::Index { idx, .. } = &a.target {
                    self.visit_expr(idx);
                }
                self.visit_expr(&a.value);
            }
            _ => walk_hir_expr(self, expr),
        }
    }
}

#[derive(Default)]
struct TransitionConsumedCollector {
    consumed: HashSet<LocalId>,
}

impl HirVisit for TransitionConsumedCollector {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        if let HirExprKind::ShareOwned(inner) | HirExprKind::TryUnwrapShared(inner) = &expr.kind {
            if let HirExprKind::Local(id) = inner.kind {
                self.consumed.insert(id);
            }
        }
    }
}

#[derive(Default)]
struct ExplicitFreeCollector {
    freed: HashSet<LocalId>,
}

impl HirVisit for ExplicitFreeCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(e) = &stmt.kind {
            if let HirExprKind::Local(id) = e.kind {
                self.freed.insert(id);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

struct MovedOutCollector<'a> {
    moved: HashSet<LocalId>,
    facts: &'a OwnershipFacts,
}

impl HirVisit for MovedOutCollector<'_> {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(c) => {
                // Moved when the callee keeps the argument past the call: a
                // sync `own` param, or ANY param of an `async` callee (captured
                // by value into the coroutine frame the `Future` owns, past the
                // dispatch — the reading the escape pass takes via
                // `retains_arg_async`, which drop_insertion must not diverge
                // from). A strong-refcounted argument is co-owned, not moved
                // (rides `refcount_balance`'s inc-per-alias, like the `EnumCtor`
                // payload below), so only a sync `own` move consumes it.
                for (i, a) in c.args.iter().enumerate() {
                    if let HirExprKind::Local(id) = a.kind {
                        let moved = if a.ty.is_strong_refcounted() {
                            self.facts.retains_arg(&c.target, i)
                        } else {
                            self.facts.retains_arg_async(&c.target, i)
                        };
                        if moved {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            HirExprKind::Spawn(inner) => {
                if let HirExprKind::Local(id) = inner.kind {
                    self.moved.insert(id);
                }
            }
            // A local moved into an enum payload (`Variant(local)`) is owned
            // by the enum value from then on — its resource is released by
            // the enum's tag-keyed `DropEnumPayload`. The escape pass keeps
            // the value heap-resident (`escape::collector` marks the same
            // `EnumCtor` payload args), so the enum owns it; a scope-exit
            // free of the source local too would double-free that object /
            // string. Mirrors the `own`-arg and store-into-place moves.
            //
            // Exception — a strong-refcounted (`Shared` / `Nullable<Shared>`)
            // payload is CO-OWNED, not moved: `refcount_balance` raises a
            // `RefcountInc` at this `EnumCtor` and the source keeps its own
            // scope-exit `RefcountDec`, balanced one-for-one against the enum's
            // `DropEnumPayload` dec (the same inc-per-alias policy as a field /
            // array-slot store). Marking it moved here would suppress the
            // source dec and leak the block. Every other payload (owning
            // object, `string`, dynamic array, `Weak`) stays a genuine move.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    if let HirExprKind::Local(id) = arg.kind {
                        if !arg.ty.is_strong_refcounted() {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            // A local stored into a place that outlives the binding — a
            // field, an array slot, or through a pointer — is moved into
            // that location's owner. The escape pass keeps such a value
            // heap-resident (`escape::arena::escape::handle_assign` marks
            // the same `Field` / `Index` / `Deref` targets), so the
            // destination owns it; a scope-exit free here too would
            // double-free.
            HirExprKind::Assign(a)
                if matches!(
                    a.target,
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
                ) =>
            {
                if let HirExprKind::Local(id) = a.value.kind {
                    self.moved.insert(id);
                }
            }
            // Not an ownership-transferring position for a source local: a
            // scope-exit free of the local is still correct here (nothing
            // else took over its storage). Covers leaves/reads, operators,
            // casts, allocations and aggregate *literals* (which copy their
            // operands rather than adopt a source local's slot), the
            // conditional-value forms, and the shared/weak transitions
            // (their operand is `Consumed` and excluded from drop-insertion
            // upstream, not here). `Assign(_)` is the non-place assignment
            // (target is a plain local) that the guarded arm above does not
            // match. Enumerated (not `_`) so a NEW `HirExprKind` that moves a
            // local into an outliving location breaks this match and forces a
            // move/no-move decision — the compile-time guard against a
            // double-free (scope-exit free racing the destination's free).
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
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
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
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            // A `Closure` literal copies its scalar captures into a fresh
            // environment rather than adopting a source local's storage;
            // `EnvCapture` reads the env in a hoisted body. Neither moves a
            // source local out of this scope.
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
    }
}

/// The bound local an expression ultimately reads, when it names one
/// (`a = c`, `a = c as T`, `a = *&c`, `a = { …; c }`). Anything else — an
/// allocation, a call, a field read — returns `None`.
///
/// The wrapper set is [`alias::peel_transparent`], shared with the two
/// sibling classifiers below so all three answer over the same notion of
/// "the same place". Missing a wrapper here makes an aliasing binding look
/// like a fresh owner and registers a second teardown on one allocation.
pub(super) fn peel_to_local(expr: &HirExpr) -> Option<LocalId> {
    match &alias::peel_transparent(expr).kind {
        HirExprKind::Local(id) => Some(*id),
        _ => None,
    }
}

/// `true` when `expr` reads a value **out of a container** through a
/// field or element projection (peeling `Cast`), e.g. `obj.buf` or
/// `arr[i]`. Such a read copies a pointer to storage the container owns,
/// not storage the binding owns: a class's `T[]` / `Weak<T>` field is
/// released by the container's (synthesised) destructor, so a binding
/// initialised from a projection of one already has a releaser and must
/// not register a second scope-exit release of the same backing — that is
/// the double-free `peel_to_local` alone cannot see (it returns `None` for
/// a projection, so the projection binding was wrongly treated as a fresh
/// owner). Does NOT peel through `Local`: a bare `let b = a` re-bind is the
/// `peel_to_local` alias path, handled separately. The transparent wrappers
/// around the projection (`*&obj.buf`, `{ …; obj.buf }`) are stripped by
/// [`alias::peel_transparent`] first, so the projection is recognised through
/// them too.
pub(super) fn init_reads_projection(expr: &HirExpr) -> bool {
    matches!(
        alias::peel_transparent(expr).kind,
        HirExprKind::Field(_) | HirExprKind::SafeField(_) | HirExprKind::Index(_)
    )
}

/// Root of a simple place expression — enough to match a field READ
/// (`let b = self.f`) against a later field STORE (`self.f = …`) of the same
/// field within one function. A complex receiver (`a.b.f`) has no root and
/// is not tracked (the reassignment-ownership promotion then conservatively
/// leaves the aliasing local a non-owner).
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
pub(crate) enum PlaceRoot {
    /// The method's `self` receiver.
    SelfRecv,
    /// A bare local / parameter receiver.
    Local(u32),
}

/// The root of a receiver place, over the same wrapper set as
/// [`peel_to_local`] — a read key and the store key it must match are both
/// built from this, so they cannot disagree on what counts as a wrapper.
fn receiver_root(expr: &HirExpr) -> Option<PlaceRoot> {
    match &alias::peel_transparent(expr).kind {
        HirExprKind::SelfExpr => Some(PlaceRoot::SelfRecv),
        HirExprKind::Local(id) => Some(PlaceRoot::Local(id.0)),
        _ => None,
    }
}

/// The `(receiver-root, field-index)` key of a field-projection READ
/// (`self.f`, `local.f`), peeling casts. `None` for an element projection
/// (`arr[i]`) or a complex receiver.
pub(super) fn projection_field_key(init: &HirExpr) -> Option<(PlaceRoot, u32)> {
    match &alias::peel_transparent(init).kind {
        HirExprKind::Field(fe) => Some((receiver_root(&fe.receiver)?, fe.index)),
        _ => None,
    }
}

/// The `(receiver-root, field-index)` key of a field-STORE lvalue, matching
/// [`projection_field_key`] of the corresponding read.
pub(super) fn lvalue_field_key(lv: &HirLValue) -> Option<(PlaceRoot, u32)> {
    match lv {
        HirLValue::Field {
            receiver, index, ..
        } => Some((receiver_root(receiver)?, *index)),
        _ => None,
    }
}

/// Collects every `target = src` reassignment between two bare locals
/// reachable in an expression — the top-level `a = c` *and* one nested in
/// a compound expression, an argument, or a value-position block arm — so
/// the single-owner alias defuse is not blind to a reassignment buried
/// below the statement root. A non-local target or a non-peelable RHS is
/// skipped (it cannot collapse a single-owner backing).
#[derive(Default)]
pub(super) struct AssignPairs {
    pub(super) pairs: Vec<(LocalId, LocalId)>,
}

impl HirVisit for AssignPairs {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let (Some(target), Some(src)) =
                (assign.target.as_local(), peel_to_local(&assign.value))
            {
                self.pairs.push((target, src));
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod exit_escape_tests {
    use super::*;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{CallEffect, HirCallExpr, HirNodeId, HirType};

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I8)),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `f(arg)` calling `FunctionId(0)`; `arg` is its only parameter.
    fn call_fn0(arg: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(100),
            Span::dummy(),
            HirType::String,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    #[test]
    fn test_collect_exit_escaping_prunes_borrowed_fn_arg() {
        // `return f(buf)` where `buf` is a borrowed param: the fresh
        // `string` can't alias `buf`, so it is pruned (stays freeable).
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], Vec::new());
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), &facts);
        assert!(!escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_own_fn_arg() {
        // An `own` param may be handed back by the callee — kept.
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Owned]], Vec::new());
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), &facts);
        assert!(escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_directly_returned_local() {
        // `return buf` — the local IS the value, never freeable.
        let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
        let escaping = collect_exit_escaping_locals(&local(7), &facts);
        assert!(escaping.contains(&LocalId::new(7)));
    }
}
