//! What this scope owns because a parameter was transferred to it.
//!
//! `own` moves storage across the call: the caller drops its release
//! (`collect_moved_out`) and the callee owes it. But the callee owed it only
//! through a **local** — the ledger is filed at declarations and the scope stack
//! is keyed by `LocalId` — so a parameter the body never binds was released by
//! nobody. The mirror hole is a double free: `own` also lets the callee hand the
//! storage on, and a producer recognising a hand-off files it against a `LocalId`
//! the parameter lacks, so a re-bind was granted a release the hand-off had
//! already given away (`let c = xs; free(xs);` exits 127).
//!
//! Both are one fact filed against the wrong thing, so both are one fact filed
//! against the right one: a parameter's verdict is written into the ledger under
//! [`Backed::Param`] before the walk — a **claim** when this scope is sole owner,
//! a **withholding** when the body hands it on — and every later name collapses
//! onto that backing and gets that verdict rather than a fresh release nobody
//! refused. A solely-owned parameter the body **writes** is retargeted onto its
//! entry binding, so each value it holds is an ordinary local's — the one shape
//! every reclaim already releases.
//!
//! Entry: the body as the author wrote it. Exit: every `own` parameter of a
//! released type carries a ledger verdict, a name reaching one can only get that
//! verdict, and a written one is named only through its entry binding.

use std::collections::{HashMap, HashSet};

use axle_common::Mutability;
use axle_hir::visitor::{self, HirVisitMut};
use axle_hir::{
    collect_binding_writes, naming, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue,
    HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, NodeBuilder, ParamId, TypeId,
};

use axle_hir_facts::ownership::param::capture::{self, CapturePolicy};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::ownership::Origin;

use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, Withheld};
use crate::hir_passes::memory::drop_insertion::program::owned_object::is_drop_owned_object;
use crate::hir_passes::memory::drop_insertion::reclaim::local_reclaim::ReclaimInputs;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The `own` parameters of a type the ledger releases, each with the verdict
/// its body earns.
///
/// `own` transfers: the caller drops its release (`collect_moved_out`) and the
/// callee owes it — unless the callee hands it on in turn. Which of the two it
/// is, is one question, and the answer is filed against the backing.
///
/// The question is
/// [`captured_params`](axle_hir_facts::ownership::param::capture::captured_params), the
/// shared over-approximation of a pointer reaching a position that is not a
/// pure load-through. Every hand-off is one of its positions — `free(xs)`,
/// `return xs`, `sink(own xs)`, `new Holder(xs)`, `spawn`, a closure capture,
/// `&xs`, a `throw` — and reading the *complete* enumeration rather than the
/// list of shapes this pass happens to model is the point: an unmodelled shape
/// reads as handed on, which withholds, which leaks. The other direction
/// double-frees.
///
/// The one position the policy relaxes is `let b = xs`, and the ledger is what
/// pays for it: a second name is `alias`d onto the backing, and a backing
/// carries at most one release, so a re-bind cannot *become* a second releaser.
/// Counting it as a hand-off protected nothing and hid the parameter from the
/// only producer that could file for it — which is why `let c = b; return c.v;`
/// on an `own` object leaked while the same shape on an `own i64[]` did not.
///
/// Three types stay out. A `Shared<T>` is off the ledger entirely (its
/// discipline is exactly-*balanced*, and a parameter's convention is
/// `rc_convention`'s to settle); a `Weak<T>` is released by a `WeakDec` that has
/// no `WeakInc` at an alias, so a claim here would double-decrement; a handle
/// class is a copied `i64` registry index whose transfer the `close` gate
/// decides.
fn owned_param_verdicts(
    f: &HirFunction,
    trait_ids: &HashSet<TypeId>,
    facts: &OwnershipFacts,
) -> Vec<OwnedParam> {
    let captured = capture::captured_params_policy(
        &f.body,
        f.receiver_param().map(|p| p.0),
        CapturePolicy {
            // An argument a proven non-retaining parameter lends is a read, not
            // a hand-off: counting it as one withheld the release of every
            // `own` value the body so much as passed to a getter — a trait
            // method's receiver included.
            arg_is_read_through: &|target, i| !facts.retains_arg(target, i),
            decl_rebind_is_alias: true,
        },
    );
    let written = collect_binding_writes(&f.body).params;
    f.params
        .iter()
        .filter(|p| p.ownership.retains_argument())
        .filter(|p| {
            p.ty.is_dynamic_array() || is_drop_owned_object(&p.ty, |id| trait_ids.contains(&id))
        })
        .map(|p| OwnedParam {
            id: p.id,
            ty: p.ty.clone(),
            name: p.name.clone(),
            handed_on: captured.contains(&p.id.0),
            written: written.contains(&p.id),
        })
        .collect()
}

/// One `own` parameter and the ledger verdict its body earns.
pub(super) struct OwnedParam {
    pub(super) id: ParamId,
    pub(super) ty: HirType,
    pub(super) name: String,
    /// The body hands the storage on, so this scope releases nothing — and
    /// neither does any name that reaches it.
    pub(super) handed_on: bool,
    /// The body stores into the parameter's own slot, so the name holds more
    /// than the value the caller transferred.
    pub(super) written: bool,
}

/// What filing the `own` parameters produced: the entry bindings to splice at
/// the top of the body, and the written parameters retargeted onto theirs.
pub(super) struct EntryBindings {
    pub(super) stmts: Vec<HirStmt>,
    pub(super) retargeted: Vec<RetargetedParam>,
}

/// A solely-owned parameter the body writes, and the entry binding that names
/// it from the top of the body on.
pub(in super::super) struct RetargetedParam {
    pub(super) param: ParamId,
    pub(in super::super) binding: LocalId,
    pub(in super::super) ty: HirType,
}

impl Walker<'_> {
    /// `true` when this function holds an entry binding whose storage an exit
    /// value could read through.
    ///
    /// Answered for the **function**, not for the expression, on purpose. An
    /// adopted binding aliases a *parameter*, and every "does the exit value
    /// read this binding" test in this pass — `collect_locals`,
    /// `ExitRetention::locals_kept_by` — is keyed by `LocalId`, so a read of the
    /// parameter is invisible to all of them. `return b.v` would then free the
    /// object and read the field afterwards.
    ///
    /// The two exits it steers are both safe answers. A scalar result is
    /// hoisted into a temp before the releases, which is always sound — a copy
    /// aliases nothing. Any other result keeps the entry bindings alive, which
    /// leaks them, and a leak is exactly what this function did before it had
    /// any binding at all.
    pub(in super::super) fn exit_may_read_adopted(&self) -> bool {
        !self.adopted_params.is_empty()
    }

    /// File every `own` parameter's verdict against its backing, and return the
    /// entry bindings the claimed ones need.
    ///
    /// A withholding needs no binding: it says nothing here releases the
    /// storage, and the ledger enforces that against every later name by
    /// itself. A claim needs one, because a scope releases what it holds
    /// through a **declaration** — the ledger is filed at one and the scope
    /// stack is keyed by one. So the binding an author writes to obtain the
    /// release (`let b = xs;`) is written by the pass instead, and every exit
    /// path — returns, fall-through, the unwind edge — carries it without
    /// learning a second kind of name.
    fn file_owned_params(&mut self, params: &[OwnedParam]) -> EntryBindings {
        let mut entry = EntryBindings {
            stmts: Vec::new(),
            retargeted: Vec::new(),
        };
        for p in params {
            if p.handed_on {
                // Discarded deliberately: this runs before the walk, so no name
                // is on the emission stack for a revoked filing to strand.
                let _ = self
                    .releases
                    .withhold(Backed::Param(p.id), Withheld::MovedOut);
                continue;
            }
            let span = self.fn_span;
            let name = naming::owned_param_binding_name(&p.name);
            let local = self.minter.fresh(|_| name.clone(), p.ty.clone(), span);
            self.local_tys.insert(local, p.ty.clone());
            self.adopted_params.insert(local);
            // The transfer is the acquisition: `own` handed the storage in, so
            // the parameter's backing is this body's to release, and every
            // name that reaches it — the entry binding first — inherits that.
            self.releases
                .originate(Backed::Param(p.id), Origin::Acquired);
            // No claim against the parameter itself: the entry binding below is
            // a declaration, and the declaration path files the claim through
            // `join_backing`, which `alias`es the local onto this backing.
            // Filing here too would make that one come back `Held` with no
            // cleanup registered.
            let init = self.build_expr(span, p.ty.clone(), HirExprKind::Param(p.id));
            let mutability = if p.written {
                entry.retargeted.push(RetargetedParam {
                    param: p.id,
                    binding: local,
                    ty: p.ty.clone(),
                });
                Mutability::Mutable
            } else {
                Mutability::Immutable
            };
            entry.stmts.push(HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local,
                    name,
                    ty: p.ty.clone(),
                    init: Some(init),
                    mutability,
                }),
                span,
            ));
        }
        entry
    }

    /// Give `f`'s body its entry: every `own` parameter's verdict filed, the
    /// bindings the claimed ones need spliced in at the top, and the written
    /// ones retargeted onto theirs.
    ///
    /// The verdicts are read off the source, before the entry bindings exist —
    /// which is what makes "the body hands this parameter on" a statement about
    /// what the author wrote. The retarget runs before the splice, so the
    /// bindings' own `Param` initialisers stay the one reading of each slot.
    pub(in super::super) fn enter_body(&mut self, f: &mut HirFunction) {
        let owned_params = owned_param_verdicts(f, self.trait_ids, self.exit_retention.facts);
        let entry = self.file_owned_params(&owned_params);
        retarget_written_params(&mut f.body, &entry.retargeted);
        f.body.stmts.splice(0..0, entry.stmts);
        self.reclaim_retargeted_params(f, &entry.retargeted);
    }

    /// Hand the entry binding of each written parameter to the reclaim, so every
    /// value a store supersedes is released at that store and the last one at
    /// scope exit. Asked once the bindings are spliced into the body, where the
    /// scan reads their initialisers.
    fn reclaim_retargeted_params(&mut self, f: &HirFunction, retargeted: &[RetargetedParam]) {
        if retargeted.is_empty() {
            return;
        }
        let reclaim = ReclaimInputs {
            facts: self.exit_retention.facts,
            returns_owned_fresh: self.returns_owned_fresh,
            moved_out: &self.moved_out,
            value_dtors: &self.value_destructors,
            traits: self.trait_ids,
        };
        self.reclaim_locals
            .extend(reclaim.eligible_retargeted_params(f, retargeted));
        self.rebound_locals
            .extend(retargeted.iter().map(|r| r.binding));
    }
}

/// Rewrite every read and store of a retargeted parameter in `body` into one of
/// its entry binding. Run before the entry bindings are spliced in, so their
/// own `Param` initialisers are the one reading of the slot left.
fn retarget_written_params(body: &mut HirBlock, retargeted: &[RetargetedParam]) {
    if retargeted.is_empty() {
        return;
    }
    let onto: HashMap<ParamId, LocalId> = retargeted.iter().map(|r| (r.param, r.binding)).collect();
    Retarget { onto }.visit_block(body);
}

struct Retarget {
    onto: HashMap<ParamId, LocalId>,
}

impl HirVisitMut for Retarget {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Param(p) = expr.kind {
            if let Some(local) = self.onto.get(&p) {
                expr.kind = HirExprKind::Local(*local);
            }
        }
        visitor::walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Param(p) = lvalue {
            if let Some(local) = self.onto.get(p) {
                *lvalue = HirLValue::Local(*local);
            }
        }
        visitor::walk_hir_lvalue_mut(self, lvalue);
    }
}
