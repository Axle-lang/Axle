//! The single classifier of a strong-refcount binding's **co-ownership
//! state** — the fact that decides both halves of one inc/dec pair.
//!
//! `hir_passes::memory::refcount_balance` emits the `RefcountInc` where a binding starts
//! co-owning a live `Shared<T>`; `drop_insertion` emits the matching scope-exit
//! `RefcountDec`. They run in different passes, so "did this binding receive a
//! co-ownership inc?" has one answer, computed here and read by both. A dec whose
//! inc was never emitted frees the object while another owner holds it, not
//! merely leaks.
//!
//! The classification is *structural*: it asks what the initialiser is, not how
//! the binding is spelled. Three answers; every consumer matches all three.
//!
//! One inc-side refinement is not modelled: a bare `Borrows` parameter source
//! needs no inc, since `param_rc_convention` proved the callee never retains it.
//! That proof counts "a copy into a local" as a capture, so such a parameter can
//! never source a `let q = p`: the elision only confirms an inc that was not due.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

/// What a binding's initialiser is, for the inc/dec pair.
pub enum RcInitSource<'e> {
    /// The initialiser hands the binding a count of its own (a fresh
    /// `SharedAlloc`, a `Shared`-returning call, a transition, anything the alias
    /// resolver declines to peel). No inc is due; the scope-exit dec releases it.
    ///
    /// A resolved source that is not a balanced shared reference lands here too;
    /// it cannot occur in a well-typed body, and keeping the dec is what the
    /// binding's own type demands.
    SoleOwner,
    /// Aliases a live strong reference through a pure, re-evaluable read chain:
    /// `refcount_balance` prepends a `RefcountInc`, the scope-exit dec balances it.
    AliasIncDue(&'e HirExpr),
    /// Aliases a live strong reference through a chain with a side effect
    /// (`make().field`): the inc cannot be re-emitted without running it twice, so
    /// it is not emitted. **No scope-exit dec may be either**, or it would
    /// decrement a count this binding never raised.
    AliasIncImpossible,
}

/// The binding types whose strong refcount the pair balances: `HeapShared<T>` and
/// the `Nullable<HeapShared<T>>` that `Weak.upgrade` recovers. Both lower to the
/// same null-safe runtime calls, so one predicate serves both sides.
pub fn is_inc_balanced_shared(ty: &HirType) -> bool {
    ty.is_strong_refcounted()
}

/// `true` when `value` is a strong handle that branches (`?:`, `match`,
/// `match type`, `??`) and every path it can yield hands over a count of its
/// own: a fresh value, or an alias `refcount_balance` raised in place (a block
/// whose last statement raises the count its tail yields).
///
/// The paths are the ones [`HirExpr::value_children`] names, the same
/// `refcount_balance` raises, so the two cannot disagree on which arm a count
/// rides. The one question a position taking ownership of a branching value
/// asks: a store it supersedes can release the displaced count, and a
/// `return` of it keeps none of the names the arms read.
pub fn branch_owns_its_count(value: &HirExpr, local_tys: &HashMap<LocalId, HirType>) -> bool {
    is_inc_balanced_shared(&value.ty)
        && value.is_branching_value()
        && path_owns_its_count(value, local_tys)
}

/// Whether every value `path` can yield owns its count.
///
/// A raised block owns it whatever its tail; any other composite asks each of
/// its sub-values, so a nested branch or a block ending in a bare alias
/// (`if (c) { a } else { b }`) is never read as one opaque, fresh value.
fn path_owns_its_count(path: &HirExpr, local_tys: &HashMap<LocalId, HirType>) -> bool {
    if path.raises_its_own_count() {
        return true;
    }
    match path.value_children() {
        Some(children) => {
            !children.is_empty()
                && children
                    .into_iter()
                    .all(|child| path_owns_its_count(child, local_tys))
        }
        None => matches!(classify_init(path, local_tys), RcInitSource::SoleOwner),
    }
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
    // The source is cloned for the inc, so every node it covers must be effect-free.
    if !src.is_read_only_expr() {
        return RcInitSource::AliasIncImpossible;
    }
    // The leaf must be a binding this pair balances; a projection's `.ty` is already the element type.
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
/// A total match over [`RcInitSource`]: a fourth state forces a decision here.
pub fn scope_exit_dec_due(init: Option<&HirExpr>, local_tys: &HashMap<LocalId, HirType>) -> bool {
    // No initialiser: a later `q = p` raises the count (`refcount_balance::balance_assign`).
    let Some(init) = init else {
        return true;
    };
    match classify_init(init, local_tys) {
        RcInitSource::SoleOwner | RcInitSource::AliasIncDue(_) => true,
        RcInitSource::AliasIncImpossible => false,
    }
}

/// What becomes of the inc/dec pair of one alias binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasPair {
    /// The pair cancels and both halves are dropped.
    NetZero,
    /// The pair stays, for this reason.
    Kept(AliasPairKept),
}

impl AliasPair {
    /// Whether the alias drops its pair.
    pub fn is_net_zero(self) -> bool {
        matches!(self, AliasPair::NetZero)
    }
}

/// The first premise of the elision an alias failed, in the order
/// [`alias_pair_verdicts`] asks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasPairKept {
    /// The alias is assigned after its declaration.
    Repointed,
    /// The binding the alias was read from is assigned.
    SourceRepointed,
    /// The alias is read this many times, more than the single read admitted.
    ReadMoreThanOnce { reads: u32 },
    /// The alias is never read, or its one read is not a projection receiver.
    NotReadAsProjectionReceiver,
    /// The source is read from a position that hands its reference on.
    SourceReadByConsumer,
}

/// The bindings whose strong-refcount pair is **net-zero**: an alias of a
/// `Shared<T>` binding declared **earlier**, written through no lvalue, read
/// exactly once and then only as a projection receiver, and whose **source** is
/// itself never written and never read from a consuming position.
///
/// The source outlives the alias and holds a count throughout, and one projection
/// read hands nothing on, so the inc `refcount_balance` would prepend and the dec
/// `drop_insertion` would append cancel; dropping the pair saves the whole cost of
/// `let alias = cur;`.
///
/// Dropping is a **pair**, so the answer is stamped once on the binding
/// ([`axle_hir::program::HirLocal::refcount_pair_is_net_zero`]) and read by both consumers:
/// `drop_insertion` folds a first store into a declaration before it walks, so a
/// set recomputed on each side would see different bodies and take the dec
/// without the inc.
///
/// # Why the source is asked about too
///
/// "The source holds a count throughout" is a claim about the **source**. A
/// re-pointed source (`cur = other`) releases its old referent at the store, and
/// a source read from a consuming position (a call argument, a `unshare`
/// or `downgrade` transition, a `return`, a `spawn`) hands its reference on; either
/// way the elided retain was paying for a later read.
///
/// Consuming positions are **not enumerated by spelling** (a list of call arguments
/// missed `HirExprKind::TryUnwrapShared`, which is not a call). The *safe* reads
/// are counted (a projection receiver, an assignment's value, a declaration's
/// initialiser) and a source is admitted only when every read is safe; an
/// unnamed position defaults to unsafe.
///
/// # Why narrower than "does not escape"
///
/// A binding handed to a callee that *moves* it must keep both halves, and proving
/// the callee does not move it means reasoning about the callee. So only uses that
/// hand nothing on are admitted: exactly one, a projection receiver. A spawn
/// argument, `return`, store and reassignment are excluded by that count, which
/// also keeps `escape::handover::fate`, the third reader of [`classify_init`], out
/// of the change.
///
/// The answer is a verdict per alias candidate — a binding initialised from a
/// bare, earlier-declared `Shared<T>` local — naming the premise a kept pair
/// failed, so the stamp and the journal read one derivation.
pub fn alias_pair_verdicts(
    body: &HirBlock,
    local_tys: &HashMap<LocalId, HirType>,
) -> HashMap<LocalId, AliasPair> {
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
        .filter_map(|id| {
            let source = walk.source_of.get(id)?;
            Some((*id, walk.pair_of(*id, *source)))
        })
        .collect()
}

/// The one walk [`covered_aliases`] makes: what each local is, how it is read,
/// and how it is written.
struct Coverage<'a> {
    local_tys: &'a HashMap<LocalId, HirType>,
    /// Every local declared **before** the statement being visited. "The source
    /// outlives the alias" means *declared earlier*, not "in an enclosing block":
    /// bindings of one block die in reverse order, so an earlier source is alive
    /// for the alias's whole life. An enclosing-block rule would exclude the shape
    /// this exists for, `let cur = share new Node(..); let alias = cur;`.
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
    /// reference where it is: a projection receiver, an assignment's value, a
    /// declaration's initialiser. An unnamed position is *consuming* by default (a
    /// call argument, a transition, a `return`, a `spawn`, an address-of). A local
    /// is stable only when every read of it is safe.
    safe_uses: HashMap<LocalId, u32>,
    /// The locals some lvalue writes through. An assignment target is a bare
    /// [`HirLValue::Local`] the expression walk never visits, so without this a
    /// re-pointed binding would still read as used once and lose its pair from under
    /// the reassignment's own release.
    written: HashSet<LocalId>,
}

impl HirVisit for Coverage<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            // Before the declaration is recorded, so a self-alias is not read.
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

    /// A closure capture is a read the expression walk never visits; counting it
    /// keeps "exactly one read" honest. The environment's own pair is
    /// self-contained, so a capture is a use, not a transfer.
    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            *self.uses.entry(*id).or_insert(0) += 1;
        }
    }
}

impl Coverage<'_> {
    /// The verdict on `alias`, read from `source`.
    ///
    /// The elision rests on the **source** holding a count throughout, which the
    /// alias's read count cannot see (`let alias = cur; cur = other;`). A
    /// re-pointed source emits a dec of the *old* referent the elided retain
    /// never paid for, and a source read from a consuming position hands its
    /// reference on; both fall out of the `safe_uses` comparison.
    fn pair_of(&self, alias: LocalId, source: LocalId) -> AliasPair {
        let reads = self.uses.get(&alias).copied().unwrap_or(0);
        let kept = if self.written.contains(&alias) {
            AliasPairKept::Repointed
        } else if self.written.contains(&source) {
            AliasPairKept::SourceRepointed
        } else if reads > 1 {
            AliasPairKept::ReadMoreThanOnce { reads }
        } else if reads == 0 || !self.projection_receivers.contains(&alias) {
            AliasPairKept::NotReadAsProjectionReceiver
        } else if self.uses.get(&source) != self.safe_uses.get(&source) {
            // Every read of the source must leave its reference where it is.
            AliasPairKept::SourceReadByConsumer
        } else {
            return AliasPair::NetZero;
        };
        AliasPair::Kept(kept)
    }

    /// The `Shared<T>` binding `init` aliases, when declared earlier and both ends
    /// are strong-refcounted. A **bare** local only: a projection aliases a
    /// reference living in a container, whose lifetime is another argument.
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

/// The `Local` an expression names at its root, or `None` for anything else.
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

/// The `HeapShared` source `expr` aliases, peeling `Cast`, `Local` rebinds and
/// `Field` / `SafeField` / `Index` / `Deref` projections. `None` at the first node
/// that is not a pure read: such an init starts a fresh count. The result is the
/// innermost expression whose value is the aliased reference, the one
/// `refcount_balance` clones for the inc.
fn resolve_pure_shared_source(expr: &HirExpr) -> Option<&HirExpr> {
    match &expr.kind {
        HirExprKind::Local(_) => Some(expr),
        // A parameter read is a pure alias of a reference the caller owns.
        HirExprKind::Param(_) => Some(expr),
        // A capture read is one of the reference the environment holds.
        HirExprKind::EnvCapture(_) => Some(expr),
        HirExprKind::Cast(c) => resolve_pure_shared_source(&c.expr),
        // Stop here: its `.ty` is the projected `HeapShared` type the caller checks.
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
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirFieldExpr};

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

    /// A lambda runs any number of times, and its environment holds one count.
    #[test]
    fn test_classify_init_captured_handle_owes_an_inc() {
        let captured = expr(HirExprKind::EnvCapture(0), shared_ty());
        assert!(matches!(
            classify_init(&captured, &tys(&[])),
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

    fn ternary(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        let cond = expr(HirExprKind::BoolLiteral(true), HirType::Bool);
        expr(
            HirExprKind::Ternary(axle_hir::expr::HirConditional {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
            shared_ty(),
        )
    }

    /// A block arm yielding `tail`, with `stmts` ahead of it.
    fn block_arm(stmts: Vec<HirStmt>, tail: HirExpr) -> HirExpr {
        let mut block = axle_hir::stmt::HirBlock::new(stmts, Span::dummy());
        block.result = Some(Box::new(tail));
        expr(HirExprKind::Block(Box::new(block)), shared_ty())
    }

    fn inc_of(local: u32) -> HirStmt {
        let inc = expr(
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: None,
                inner: Box::new(shared_local(local)),
                atomicity: Default::default(),
            },
            HirType::Unit,
        );
        HirStmt::new(HirStmtKind::Expression(inc), Span::dummy())
    }

    fn two_shared_locals() -> HashMap<LocalId, HirType> {
        tys(&[(0, shared_ty()), (1, shared_ty())])
    }

    #[test]
    fn test_branch_owns_its_count_two_fresh_arms() {
        let value = ternary(shared_call(), shared_call());
        assert!(branch_owns_its_count(&value, &tys(&[])));
    }

    /// A bare alias arm names a count its owner keeps: the branch does not own one.
    #[test]
    fn test_branch_owns_its_count_refuses_a_bare_alias_arm() {
        let value = ternary(shared_call(), shared_local(0));
        assert!(!branch_owns_its_count(&value, &two_shared_locals()));
    }

    /// The shape `refcount_balance` leaves behind: each alias raised in place.
    #[test]
    fn test_branch_owns_its_count_accepts_raised_alias_arms() {
        let value = ternary(
            block_arm(vec![inc_of(0)], shared_local(0)),
            block_arm(vec![inc_of(1)], shared_local(1)),
        );
        assert!(branch_owns_its_count(&value, &two_shared_locals()));
    }

    /// `if (c) { a } else { b }` lowers each arm to a block ending in an alias;
    /// a block is not fresh just for being a block.
    #[test]
    fn test_branch_owns_its_count_refuses_a_block_ending_in_an_alias() {
        let value = ternary(
            block_arm(Vec::new(), shared_local(0)),
            block_arm(Vec::new(), shared_local(1)),
        );
        assert!(!branch_owns_its_count(&value, &two_shared_locals()));
    }

    /// A nested branch is asked arm by arm: one bare alias deep inside refuses.
    #[test]
    fn test_branch_owns_its_count_asks_a_nested_branch_arm_by_arm() {
        let owned = ternary(shared_call(), ternary(shared_call(), shared_call()));
        assert!(branch_owns_its_count(&owned, &tys(&[])));
        let leaking = ternary(shared_call(), ternary(shared_call(), shared_local(0)));
        assert!(!branch_owns_its_count(&leaking, &two_shared_locals()));
    }

    #[test]
    fn test_branch_owns_its_count_refuses_a_value_that_does_not_branch() {
        assert!(!branch_owns_its_count(&shared_call(), &tys(&[])));
    }
}
