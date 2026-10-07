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

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    CaptureSource, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, HirType,
    LocalId,
};

/// What a binding's initialiser is, as far as the strong-refcount
/// inc/dec pair is concerned.
pub enum RcInitSource<'e> {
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
pub fn is_inc_balanced_shared(ty: &HirType) -> bool {
    ty.is_strong_refcounted()
}

/// Classify what `init` gives the binding it initialises.
///
/// `local_tys` resolves a bare `Local` leaf's declared type — a projection
/// carries the projected type on its own node, but a local read does not.
pub fn classify_init<'e>(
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
pub fn scope_exit_dec_due(init: Option<&HirExpr>, local_tys: &HashMap<LocalId, HirType>) -> bool {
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

/// The bindings whose strong-refcount pair is **net-zero**: an alias of a
/// `Shared<T>` binding declared **earlier**, written through no lvalue, read
/// exactly once and then only as a projection receiver, and whose **source** is
/// itself never written and never read from a consuming position.
///
/// The source outlives the alias, so the object's count can never reach zero
/// while the alias is live — the source holds a count of its own throughout.
/// And a single projection read hands nothing on. The inc `refcount_balance`
/// would prepend and the dec `drop_insertion` would append therefore cancel,
/// and dropping the pair saves a load, an add, a store, a load, a sub, a store
/// and two guard branches per entry — the whole of what `let alias = cur;`
/// costs.
///
/// Dropping them is a **pair**. The answer is therefore stamped once, on the
/// binding ([`axle_hir::HirLocal::refcount_pair_is_net_zero`]), and read by both
/// consumers: `drop_insertion` folds a first store into a declaration before it
/// walks, so a set recomputed on each side would see two different bodies — a
/// declaration that gained an initialiser after the fact would take the dec
/// without the inc, one short, and free early.
///
/// # Why the source is asked about too
///
/// "The source holds a count throughout" is a claim about the **source**, and
/// nothing about the alias's own reads establishes it. A source re-pointed
/// (`cur = other`) releases its old referent at the store, and a source read
/// from a consuming position — a call argument, a `Shared::try_unwrap` or
/// `downgrade` transition, a `return`, a `spawn` — hands its reference on. In
/// either case the elided retain was the one paying for a later read.
///
/// The consuming positions are therefore **not enumerated by spelling**: a first
/// cut listed call arguments, and missed `HirExprKind::TryUnwrapShared` and the
/// transition nodes, which are not calls — a `try_unwrap` then recovered an
/// object a live alias still held. What is counted instead is the *safe* reads
/// (a projection receiver, an assignment's value, a declaration's initialiser),
/// and a source is admitted only when every read of it is safe. A position the
/// walk does not name defaults to unsafe, so a shape added later is refused
/// rather than admitted.
///
/// # Why the condition is narrower than "does not escape"
///
/// A binding handed to a callee that *moves* it must keep both halves: the
/// callee would own a count that was never raised while `moved_out` withholds
/// the alias's own release — one short again. Proving "the callee does not move
/// it" means reasoning about the callee, so the rule admits only the uses that
/// hand nothing on at all: exactly one, and a projection receiver. A spawn
/// argument, a `return`, a store and a reassignment are each excluded by that
/// count — which is also what keeps the escape analysis's call-argument
/// classifier, the third reader of [`classify_init`], out of the change: it
/// classifies call arguments, and a covered alias is never one.
pub fn covered_aliases(body: &HirBlock, local_tys: &HashMap<LocalId, HirType>) -> HashSet<LocalId> {
    let mut walk = Coverage {
        local_tys,
        declared: HashSet::new(),
        source_of: HashMap::new(),
        safe_uses: HashMap::new(),
        aliases_of_an_enclosing_binding: HashSet::new(),
        uses: HashMap::new(),
        projection_receivers: HashSet::new(),
        written: HashSet::new(),
    };
    walk.visit_block(body);
    walk.aliases_of_an_enclosing_binding
        .iter()
        .filter(|id| {
            // The alias must keep its own reference for its whole life, and so
            // must the binding it aliases: the elision rests on the **source**
            // holding a count throughout, which a reads-only count of the alias
            // cannot see (`let alias = cur; cur = other;` writes `cur`).
            //
            // A re-pointed source is not the shape: the reassignment emits its
            // own dec of the *old* referent (`refcount_balance::balance_assign`),
            // which the elided retain never paid for. Nor is a source any read of
            // which hands its reference on — an `own` callee frees the object, a
            // `Shared::try_unwrap` / `downgrade` transition takes the share, a
            // `return` gives the caller the count this frame stops releasing.
            // All of those fall out of the `safe_uses` comparison below, which
            // is asked of the property rather than of a list of spellings.
            let Some(source) = walk.source_of.get(id) else {
                return false;
            };
            !walk.written.contains(id)
                && !walk.written.contains(source)
                && walk.uses.get(id) == Some(&1)
                && walk.projection_receivers.contains(id)
                // Every read of the source leaves its reference where it is.
                && walk.uses.get(source) == walk.safe_uses.get(source)
        })
        .copied()
        .collect()
}

/// The one walk [`covered_aliases`] makes: what each local is, how it is read,
/// and how it is written.
struct Coverage<'a> {
    local_tys: &'a HashMap<LocalId, HirType>,
    /// Every local declared **before** the statement being visited.
    ///
    /// The relation that makes the elision sound is "the source outlives the
    /// alias", and that is *declared earlier* — not "declared in an enclosing
    /// block". A name cannot be referenced before its declaration, and two
    /// bindings of one block die in reverse order, so a source declared earlier
    /// is alive for the alias's whole life, wherever either of them lives.
    /// Demanding an enclosing block would exclude the shape this exists for:
    /// `let cur = new shared Node(..); let alias = cur;`, both in one body.
    declared: HashSet<LocalId>,
    aliases_of_an_enclosing_binding: HashSet<LocalId>,
    /// How many times each local is read, anywhere in the body.
    uses: HashMap<LocalId, u32>,
    /// The locals read as the receiver of a projection — `a.f`, `a[i]`, `*a`.
    projection_receivers: HashSet<LocalId>,
    /// The source each admitted alias aliases, so the filter below can ask
    /// about the **source's** stability and not only the alias's.
    source_of: HashMap<LocalId, LocalId>,
    /// How many times each local is read from a position that **keeps** its
    /// reference where it is: a projection receiver, the value of an
    /// assignment, the initialiser of a binding.
    ///
    /// A position this does not name is *consuming* by default — a call
    /// argument, a transition (`Shared::try_unwrap`, `Shared::wrap`, a
    /// `downgrade`), a `return`, a `spawn`, an address-of. Enumerating the
    /// consuming shapes by their spelling is what a first cut did, and it
    /// missed `HirExprKind::TryUnwrapShared` — not a `Call` at all — which put
    /// an inc back on the wrong side of a `try_unwrap` and let it recover an
    /// object a live alias still held. The count is asked of the *property*
    /// instead: a local is stable only when every read of it is safe.
    safe_uses: HashMap<LocalId, u32>,
    /// The locals some lvalue writes through — `a = …`, `a += …`.
    ///
    /// An assignment target is a [`HirLValue::Local`], a bare id the expression
    /// walk never visits, so a binding re-pointed after its declaration would
    /// otherwise still read as "used once, as a projection receiver" and have
    /// its pair dropped from under the reassignment's own release.
    written: HashSet<LocalId>,
}

impl HirVisit for Coverage<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            // Asked *before* the declaration is recorded, so a binding
            // aliasing itself is not read.
            if let Some(init) = &decl.init {
                if let Some(root) = root_local(init) {
                    *self.safe_uses.entry(root).or_insert(0) += 1;
                }
                if let Some(source) = self.aliased_source(init, decl.local) {
                    self.aliases_of_an_enclosing_binding.insert(decl.local);
                    self.source_of.insert(decl.local, source);
                }
            }
            self.declared.insert(decl.local);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = &expr.kind {
            *self.uses.entry(*id).or_insert(0) += 1;
        }
        if let Some(id) = projection_receiver(expr) {
            self.projection_receivers.insert(id);
            *self.safe_uses.entry(id).or_insert(0) += 1;
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let Some(root) = root_local(&assign.value) {
                *self.safe_uses.entry(root).or_insert(0) += 1;
            }
        }
        walk_hir_expr(self, expr);
        self.visit_expr_post(expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Local(id) = lvalue {
            self.written.insert(*id);
        }
        walk_hir_lvalue(self, lvalue);
    }

    /// A closure capture is a read the expression walk never visits — the
    /// captured binding's value leaves the frame into the environment. Counting
    /// it keeps "exactly one read" honest; the environment's own pair
    /// (`refcount_on_capture` / the env drop) is self-contained, so a capture is
    /// a use and not a transfer.
    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            *self.uses.entry(*id).or_insert(0) += 1;
        }
    }
}

impl Coverage<'_> {
    /// The `Shared<T>` binding `init` aliases, when that binding is declared
    /// earlier in the walk and both ends are strong-refcounted. A **bare**
    /// local only: a projection (`obj.shared`, `arr[i]`) aliases a reference
    /// that lives in a container, whose own lifetime is a different argument
    /// than the one made here.
    fn aliased_source(&self, init: &HirExpr, alias: LocalId) -> Option<LocalId> {
        let src = resolve_pure_shared_source(init)?;
        let HirExprKind::Local(source) = &src.kind else {
            return None;
        };
        if !self
            .local_tys
            .get(&alias)
            .is_some_and(is_inc_balanced_shared)
        {
            return None;
        }
        if !self
            .local_tys
            .get(source)
            .is_some_and(is_inc_balanced_shared)
        {
            return None;
        }
        self.declared.contains(source).then_some(*source)
    }
}

/// The `Local` an expression names at its root, or `None` when it names
/// anything else — the argument of a call, or a `return` value, whose reference
/// leaves this frame.
fn root_local(expr: &HirExpr) -> Option<LocalId> {
    match &resolve_pure_shared_source(expr)?.kind {
        HirExprKind::Local(id) => Some(*id),
        _ => None,
    }
}

/// The `Local` read at the root of a projection — `a.f`, `a[i]`, `*a` — or
/// `None` for any other expression.
fn projection_receiver(expr: &HirExpr) -> Option<LocalId> {
    let receiver = match &expr.kind {
        HirExprKind::Field(f) => &f.receiver,
        HirExprKind::SafeField(f) => &f.receiver,
        HirExprKind::Index(i) => &i.receiver,
        HirExprKind::Deref(inner) => inner,
        _ => return None,
    };
    match &receiver.kind {
        HirExprKind::Local(id) => Some(*id),
        _ => None,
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
    use axle_diagnostics::Span;
    use axle_hir::{FunctionId, HirCallExpr, HirCallTarget, HirFieldExpr, HirNodeId, TypeId};

    use super::*;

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
                target: HirCallTarget::Function(FunctionId::new(0)),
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
