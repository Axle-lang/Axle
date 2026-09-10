//! What this scope owns because a parameter was transferred to it.
//!
//! `own` moves the storage across the call: the caller drops its release
//! (`collect_moved_out`) and the callee owes it. The callee owed it only ever
//! through a **local**, though — the ledger is filed at declarations and the
//! scope stack is keyed by `LocalId` — so a parameter the body never binds was
//! released by nobody at all.
//!
//! And the mirror of that hole is a double free. `own` also means the callee
//! *may* hand the storage on — to `free`, to another `own` callee, back to the
//! caller — and every producer that recognises a hand-off files it against a
//! `LocalId`. A parameter has none, so nothing was filed, and a `let c = xs`
//! re-bind was granted a release of storage the hand-off had already given
//! away: `let c = xs; free(xs);` exits 127.
//!
//! Both are one fact filed against the wrong thing, so both are one fact filed
//! against the right one. A parameter's verdict is written into the ledger
//! under [`Backed::Param`] before the walk begins — a **claim** when this scope
//! is the sole owner, a **withholding** when the body hands it on — and the
//! ledger answers every later name from there. A re-bind then collapses onto
//! that backing and gets the ledger's answer, whichever of the two it is,
//! rather than a fresh release nobody refused.
//!
//! Entry invariant: the body is the one the author wrote. Exit invariant: every
//! `own` parameter of a released type carries a ledger verdict, and a name
//! reaching one can only get that verdict.

use axle_hir::NodeBuilder;
use axle_hir::{HirExprKind, HirFunction, HirStmt, HirStmtKind, HirType, HirVariableDecl, ParamId};
use axle_hir_facts::ownership::param::capture::CapturePolicy;
use axle_sema_kernel::ownership::Origin;

use super::release::{Backed, Withheld};
use super::{is_drop_owned_object, Walker};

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
/// Two types, because two were measured. A `Shared<T>` is off the ledger
/// entirely (its discipline is exactly-*balanced*, and a parameter's convention
/// is `rc_convention`'s to settle); a `Weak<T>` is released by a `WeakDec` that
/// has no `WeakInc` at an alias, so a claim here would double-decrement; a
/// handle class is a copied `i64` registry index whose transfer the `close`
/// gate decides.
pub(super) fn owned_param_verdicts(f: &HirFunction) -> Vec<OwnedParam> {
    let captured = axle_hir_facts::ownership::param::capture::captured_params_policy(
        &f.body,
        f.receiver_param().map(|p| p.0),
        CapturePolicy {
            decl_rebind_is_alias: true,
            ..CapturePolicy::default()
        },
    );
    f.params
        .iter()
        .filter(|p| p.ownership.retains_argument())
        .filter(|p| p.ty.is_dynamic_array() || is_drop_owned_object(&p.ty))
        .map(|p| OwnedParam {
            id: p.id,
            ty: p.ty.clone(),
            name: p.name.clone(),
            handed_on: captured.contains(&p.id.0),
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
}

impl Walker<'_> {
    /// `true` when this function holds an entry binding whose storage an exit
    /// value could read through.
    ///
    /// Answered for the **function**, not for the expression, on purpose. An
    /// adopted binding aliases a *parameter*, and every "does the exit value
    /// read this binding" test in this pass — `collect_locals`,
    /// `collect_exit_escaping_locals` — is keyed by `LocalId`, so a read of the
    /// parameter is invisible to all of them. `return b.v` would then free the
    /// object and read the field afterwards.
    ///
    /// The two exits it steers are both safe answers. A scalar result is
    /// hoisted into a temp before the releases, which is always sound — a copy
    /// aliases nothing. Any other result keeps the entry bindings alive, which
    /// leaks them, and a leak is exactly what this function did before it had
    /// any binding at all.
    pub(super) fn exit_may_read_adopted(&self) -> bool {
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
    pub(super) fn file_owned_params(&mut self, params: &[OwnedParam]) -> Vec<HirStmt> {
        let mut entry = Vec::new();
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
            let name = axle_hir::naming::owned_param_binding_name(&p.name);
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
            // `join_backing`, which `alias`es the local onto this very backing.
            // Filing here too would make that one come back `Held` and register
            // no cleanup — the release would be owed by a name that emits
            // nothing.
            let init = self.build_expr(span, p.ty.clone(), HirExprKind::Param(p.id));
            entry.push(HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local,
                    name,
                    ty: p.ty.clone(),
                    init: Some(init),
                    mutability: axle_common::Mutability::Const,
                }),
                span,
            ));
        }
        entry
    }
}
