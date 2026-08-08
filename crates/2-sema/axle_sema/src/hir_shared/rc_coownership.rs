//! The single classifier of a strong-refcount binding's **co-ownership
//! state** — the fact that decides both halves of one inc/dec pair.
//!
//! `hir_passes::refcount_balance` emits the `RefcountInc` at every site
//! where a binding starts co-owning a live `Shared<T>`; `drop_insertion`
//! emits the matching scope-exit `RefcountDec`. The two run in different
//! passes over different walkers, so the question "did this binding receive
//! a co-ownership inc?" must have exactly one answer, computed here and
//! read by both. A dec whose inc was never emitted decrements a count that
//! was never raised — the object is freed while another owner still holds
//! it (premature free / use-after-free), not merely leaked.
//!
//! The classification is deliberately *structural*: it asks what the
//! initialiser is, not how the binding is spelled. Three answers, and every
//! consumer matches all three.
//!
//! One refinement lives on the inc side only and is not modelled here: a
//! source that is a bare `Borrows` parameter needs no inc, because
//! `param_rc_convention` proved the callee never retains it and every call
//! site dominates the call. That proof already treats "a copy into a local"
//! as a capture, so a `Borrows` parameter can never be the source of a
//! `let q = p` binding — the elision can only ever confirm an inc that was
//! not due, never suppress one the dec side is counting on.

use std::collections::HashMap;

use axle_hir::{HirExpr, HirExprKind, HirType, LocalId};

/// What a binding's initialiser is, as far as the strong-refcount
/// inc/dec pair is concerned.
pub(crate) enum RcInitSource<'e> {
    /// The initialiser hands the binding a count of its own: a fresh
    /// `SharedAlloc`, a `Shared`-returning call, a transition — anything
    /// the alias resolver declines to peel. No inc is due, and the
    /// scope-exit dec releases exactly that count.
    ///
    /// A resolved source whose own type is *not* a balanced shared
    /// reference lands here too. That shape cannot occur in a well-typed
    /// body (the binding's declared type is strong-refcounted, so the
    /// value assigned to it is as well); treating it as a sole owner keeps
    /// the dec, which is what the binding's own type demands.
    SoleOwner,
    /// The initialiser aliases a live strong reference through a pure,
    /// re-evaluable read chain. `refcount_balance` prepends a
    /// `RefcountInc` on the carried expression, and the scope-exit dec
    /// balances it one-for-one.
    AliasIncDue(&'e HirExpr),
    /// The initialiser aliases a live strong reference through a chain
    /// that carries a side effect (`make().field`), so the inc cannot be
    /// re-emitted without running that effect twice — and is therefore not
    /// emitted at all. **No scope-exit dec may be emitted either**: it
    /// would decrement a count this binding never raised and free the
    /// object out from under the field / element it still lives in.
    AliasIncImpossible,
}

/// `true` for the binding types whose strong refcount the inc/dec pair
/// balances: a strict `HeapShared<T>` and the `Nullable<HeapShared<T>>`
/// that `Weak.upgrade` recovers. Both lower to the same null-safe
/// `axle_refcount_{increment,decrement}` runtime calls, so one predicate
/// serves the inc side and the dec side.
pub(crate) fn is_inc_balanced_shared(ty: &HirType) -> bool {
    ty.is_strong_refcounted()
}

/// Classify what `init` gives the binding it initialises.
///
/// `local_tys` resolves a bare `Local` leaf's declared type — a projection
/// carries the projected type on its own node, but a local read does not.
pub(crate) fn classify_init<'e>(
    init: &'e HirExpr,
    local_tys: &HashMap<LocalId, HirType>,
) -> RcInitSource<'e> {
    let Some(src) = resolve_pure_shared_source(init) else {
        return RcInitSource::SoleOwner;
    };
    // The chosen source is cloned and re-emitted for the inc, so every
    // node it covers must be side-effect-free (a `Field` receiver, an
    // `Index` subscript, …). A `Call` or other effectful node anywhere
    // inside makes the inc impossible — and so makes the dec unsound.
    if !src.is_read_only_expr() {
        return RcInitSource::AliasIncImpossible;
    }
    // The leaf must itself be a strong-refcount binding this pair
    // balances; a projection's own `.ty` is already the field / element
    // type, so it is checked directly.
    let aliases_balanced_shared = match &src.kind {
        HirExprKind::Local(id) => local_tys.get(id).is_some_and(is_inc_balanced_shared),
        _ => is_inc_balanced_shared(&src.ty),
    };
    if aliases_balanced_shared {
        RcInitSource::AliasIncDue(src)
    } else {
        RcInitSource::SoleOwner
    }
}

/// `true` when a binding of a strong-refcounted type initialised by
/// `init` (or by nothing) owes a scope-exit `RefcountDec`.
///
/// A total match over [`RcInitSource`], so a fourth co-ownership state
/// cannot be added without deciding what the dec side does with it.
pub(crate) fn scope_exit_dec_due(
    init: Option<&HirExpr>,
    local_tys: &HashMap<LocalId, HirType>,
) -> bool {
    // No initialiser: the reference arrives through a later `q = p`, whose
    // inc `refcount_balance::balance_assign` emits at the store. The
    // binding therefore holds a raised count at scope exit.
    let Some(init) = init else {
        return true;
    };
    match classify_init(init, local_tys) {
        RcInitSource::SoleOwner | RcInitSource::AliasIncDue(_) => true,
        RcInitSource::AliasIncImpossible => false,
    }
}

/// Resolve `expr` to the `HeapShared` source expression it aliases,
/// peeling `Cast` / `Local`-rebind / `Field` / `SafeField` / `Index` /
/// `Deref` projections. Bails to `None` the moment the chain hits a node
/// that is not a pure read (a `Call`, an allocation, an arithmetic
/// expression, …): such an init starts a fresh count. The returned
/// reference is the innermost expression whose value is the aliased
/// reference — the one `refcount_balance` clones for the inc.
fn resolve_pure_shared_source(expr: &HirExpr) -> Option<&HirExpr> {
    match &expr.kind {
        HirExprKind::Local(_) => Some(expr),
        // A parameter read is a pure alias of a strong reference the caller
        // owns — e.g. `add(value : Shared<U>)` storing `value` into a slot.
        HirExprKind::Param(_) => Some(expr),
        HirExprKind::Cast(c) => resolve_pure_shared_source(&c.expr),
        // A shared field / element / deref read aliases the reference
        // stored there. Stop at this node: its `.ty` carries the projected
        // `HeapShared` type the caller checks, and re-reading it for the
        // inc is a pure load.
        HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::Deref(_) => Some(expr),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirCallExpr, HirCallTarget, HirFieldExpr, HirNodeId, TypeId};

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))))
    }

    fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn shared_local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)), shared_ty())
    }

    fn tys(entries: &[(u32, HirType)]) -> HashMap<LocalId, HirType> {
        entries
            .iter()
            .map(|(id, ty)| (LocalId::new(*id), ty.clone()))
            .collect()
    }

    /// `f()` — a `Shared`-returning call starts the count at 1.
    fn shared_call() -> HirExpr {
        expr(
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
            shared_ty(),
        )
    }

    /// `<receiver>.shared` — a projection whose purity follows the
    /// receiver's.
    fn shared_field(receiver: HirExpr) -> HirExpr {
        expr(
            HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), 0, TypeId::new(1))),
            shared_ty(),
        )
    }

    #[test]
    fn test_classify_init_fresh_call_is_a_sole_owner() {
        let m = tys(&[]);
        assert!(matches!(
            classify_init(&shared_call(), &m),
            RcInitSource::SoleOwner
        ));
        assert!(scope_exit_dec_due(Some(&shared_call()), &m));
    }

    #[test]
    fn test_classify_init_pure_local_alias_owes_an_inc() {
        let m = tys(&[(0, shared_ty())]);
        assert!(matches!(
            classify_init(&shared_local(0), &m),
            RcInitSource::AliasIncDue(_)
        ));
        assert!(scope_exit_dec_due(Some(&shared_local(0)), &m));
    }

    #[test]
    fn test_classify_init_pure_projection_alias_owes_an_inc() {
        let m = tys(&[(0, HirType::User(TypeId::new(1)))]);
        let init = shared_field(expr(
            HirExprKind::Local(LocalId::new(0)),
            HirType::User(TypeId::new(1)),
        ));
        assert!(matches!(
            classify_init(&init, &m),
            RcInitSource::AliasIncDue(_)
        ));
    }

    /// The one that matters: `make().shared` aliases a live reference, but
    /// the chain runs a call, so no inc can be re-emitted for it. The dec
    /// must be withheld too — emitting it decrements a count this binding
    /// never raised and frees the object early.
    #[test]
    fn test_classify_init_impure_alias_forbids_the_scope_exit_dec() {
        let m = tys(&[]);
        let init = shared_field(shared_call());
        assert!(matches!(
            classify_init(&init, &m),
            RcInitSource::AliasIncImpossible
        ));
        assert!(
            !scope_exit_dec_due(Some(&init), &m),
            "an inc that could not be emitted must not be balanced by a dec"
        );
    }

    #[test]
    fn test_scope_exit_dec_due_without_an_initialiser() {
        assert!(
            scope_exit_dec_due(None, &tys(&[])),
            "the reference arrives through a later assignment, which incs"
        );
    }
}
