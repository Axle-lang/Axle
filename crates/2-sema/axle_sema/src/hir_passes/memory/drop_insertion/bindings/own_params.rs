//! What this scope owns because a parameter was transferred to it.
//!
//! `own` moves storage across the call: the caller drops its release
//! (`collect_moved_out`) and the callee owes it. But the callee owed it only
//! through a **local** — the ledger is filed at declarations and the scope stack
//! is keyed by `LocalId` — so a parameter the body never binds was released by
//! nobody. The mirror hole is a double free: `own` also lets the callee hand the
//! storage on, and a producer recognising a hand-off files it against a `LocalId`
//! the parameter lacks, so a re-bind was granted a release the hand-off had
//! already given away (`let c = xs; drop xs;` exits 127).
//!
//! Both are one fact filed against the wrong thing, so both are one fact filed
//! against the right one: a parameter's verdict is written into the ledger
//! under [`Backed::Param`] before the walk — a **claim** when this scope is
//! sole owner, a **withholding** when the body hands it on — and every later
//! name collapses onto that backing and gets that verdict rather than a fresh
//! release nobody refused.
//!
//! A solely-owned parameter is retargeted onto its entry binding, receiver
//! included, so what an exit value names of it is a local the exit's tests can
//! see. One the body **writes** also has each value it holds treated as an
//! ordinary local's — the one shape every reclaim already releases.
//!
//! A `borrowed` enum parameter joins them when a `match` over it hands a payload
//! binder on ([`SurrenderedScrutinees`]): every caller gave the enum up, so this
//! scope is its only releaser, and the payload of the arm that yields nothing
//! would otherwise be released by nobody.
//!
//! Entry: the body as the author wrote it. Exit: every `own` parameter of a
//! released type carries a ledger verdict, a name reaching one can only get that
//! verdict, and a claimed or taken-over one is named only through its entry
//! binding.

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

use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;
use crate::hir_passes::memory::drop_insertion::bindings::surrendered_scrutinees::SurrenderedScrutinees;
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
/// pure load-through. Every hand-off is one of its positions — `drop xs`,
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
/// An enum whose payload owns a resource is one of these types too: it is an
/// inline value, so the payload pointer the caller handed in is this scope's to
/// release through the entry binding's tag-keyed teardown. A `match` binder that
/// handed the payload on would be a second releaser, and the ownership check
/// refuses it for a parameter, so a payload binder here only ever reads.
///
/// A struct value whose fields hold storage is one of these types. The value
/// has no header to say who releases its buffers, so the declared `own` is the
/// only statement that this body does, and the entry binding's teardown the
/// only place it can.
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
    value_destructors: &HashSet<TypeId>,
    owning_enums: &HashSet<TypeId>,
    facts: &OwnershipFacts,
) -> Vec<OwnedParam> {
    let captured = captured_by_body(f, facts);
    let captured_past_matches = captured_by_body_reading_matches(f, facts);
    let written = collect_binding_writes(&f.body).params;
    let surrendered = SurrenderedScrutinees::of(f);
    let transferred = f
        .params
        .iter()
        .filter(|p| p.ownership.retains_argument())
        .filter(|p| {
            p.ty.is_dynamic_array()
                || is_drop_owned_object(&p.ty, |id| trait_ids.contains(&id))
                || matches!(&p.ty, HirType::User(id) if value_destructors.contains(id))
                || matches!(&p.ty, HirType::User(id) if owning_enums.contains(id))
        })
        .map(|p| OwnedParam {
            id: p.id,
            ty: p.ty.clone(),
            name: p.name.clone(),
            handed_on: match matches!(&p.ty, HirType::User(id) if owning_enums.contains(id)) {
                true => captured_past_matches.contains(&p.id.0),
                false => captured.contains(&p.id.0),
            },
            naming: match written.contains(&p.id) {
                true => ParamNaming::Written,
                false => ParamNaming::Read,
            },
        });
    let taken_over = f
        .params
        .iter()
        .filter(|p| surrendered.contains(&p.id))
        .map(|p| OwnedParam {
            id: p.id,
            ty: p.ty.clone(),
            name: p.name.clone(),
            handed_on: false,
            naming: ParamNaming::Scrutinised,
        });
    transferred.chain(taken_over).collect()
}

/// The parameters of `f` the body hands on: returns, parks, passes to a
/// retaining callee, drops, spawns or captures.
///
/// An argument a proven non-retaining parameter lends is a read, not a
/// hand-off: counting it as one withheld the release of every value the body
/// so much as passed to a getter — a trait method's receiver included.
pub(super) fn captured_by_body(f: &HirFunction, facts: &OwnershipFacts) -> HashSet<u32> {
    capture::captured_params_policy(
        &f.body,
        f.receiver_param().map(|p| p.0),
        CapturePolicy {
            arg_is_read_through: &|target, i| !facts.retains_arg(target, i),
            decl_rebind_is_alias: true,
            ..CapturePolicy::default()
        },
    )
}

/// [`captured_by_body`], with a `match` over a bare parameter counted as a read.
///
/// Asked of an owning-enum parameter only: the arms' payload binders copy slots
/// out of the inline value, and a binder that handed one on is refused by the
/// ownership check, so what the `match` itself does is read the tag.
fn captured_by_body_reading_matches(f: &HirFunction, facts: &OwnershipFacts) -> HashSet<u32> {
    capture::captured_params_policy(
        &f.body,
        f.receiver_param().map(|p| p.0),
        CapturePolicy {
            arg_is_read_through: &|target, i| !facts.retains_arg(target, i),
            decl_rebind_is_alias: true,
            match_scrutinee_is_read: true,
            ..CapturePolicy::default()
        },
    )
}

/// How the body names a parameter this scope releases.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ParamNaming {
    /// Read in place: every reading goes through the entry binding, so an exit
    /// value that names the parameter's storage names a local, and the
    /// local-keyed retention and alias tests see it.
    Read,
    /// Stored into: the name holds more than the value the caller transferred,
    /// so every reading and store goes through the entry binding.
    Written,
    /// Matched on once, with a payload binder handed on: the reading goes
    /// through the entry binding, which is then the scrutinee the release is
    /// filed against.
    Scrutinised,
}

/// One `own` parameter and the ledger verdict its body earns.
pub(super) struct OwnedParam {
    pub(super) id: ParamId,
    pub(super) ty: HirType,
    pub(super) name: String,
    /// The body hands the storage on, so this scope releases nothing — and
    /// neither does any name that reaches it.
    pub(super) handed_on: bool,
    pub(super) naming: ParamNaming,
}

/// What filing the parameters produced: the entry bindings to splice at the
/// top of the body, and the parameters named only through theirs — the written
/// ones, whose stores the reclaim follows, the read ones and the scrutinised
/// ones.
pub(super) struct EntryBindings {
    pub(super) stmts: Vec<HirStmt>,
    pub(super) retargeted: Vec<RetargetedParam>,
    pub(super) read: Vec<RetargetedParam>,
    pub(super) scrutinised: Vec<RetargetedParam>,
}

/// A solely-owned parameter the body writes, and the entry binding that names
/// it from the top of the body on.
pub(in super::super) struct RetargetedParam {
    pub(super) param: ParamId,
    pub(in super::super) binding: LocalId,
    pub(in super::super) ty: HirType,
}

impl Walker<'_> {
    /// File every `own` parameter's verdict against its backing, and return the
    /// entry bindings the claimed ones need.
    ///
    /// A withholding needs no binding: it says nothing here releases the
    /// storage, and the ledger enforces that against every later name by
    /// itself.
    ///
    /// A claim needs one, because a scope releases what it holds
    /// through a **declaration** — the ledger is filed at one and the scope
    /// stack is keyed by one. So the binding an author writes to obtain the
    /// release (`let b = xs;`) is written by the pass instead, and every exit
    /// path — returns, fall-through, the unwind edge — carries it without
    /// learning a second kind of name.
    fn file_owned_params(&mut self, params: &[OwnedParam]) -> EntryBindings {
        let mut entry = EntryBindings {
            stmts: Vec::new(),
            retargeted: Vec::new(),
            read: Vec::new(),
            scrutinised: Vec::new(),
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

            // A scrutinised parameter is read through its binding alone, so no
            // exit value can reach it by a name the local-keyed tests miss.
            if p.naming != ParamNaming::Scrutinised {
                self.adopted_params.insert(local);
            }
            if self.sole_object_params.contains(&p.id) {
                self.sole_object_owners.insert(local);
            }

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
            let through_binding = RetargetedParam {
                param: p.id,
                binding: local,
                ty: p.ty.clone(),
            };
            let mutability = match p.naming {
                ParamNaming::Read => {
                    entry.read.push(through_binding);
                    Mutability::Immutable
                }
                ParamNaming::Written => {
                    entry.retargeted.push(through_binding);
                    Mutability::Mutable
                }
                ParamNaming::Scrutinised => {
                    entry.scrutinised.push(through_binding);
                    Mutability::Immutable
                }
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
        let owned_params = owned_param_verdicts(
            f,
            self.trait_ids,
            self.value_destructors,
            self.owning_enums,
            self.exit_retention.facts,
        );
        let mut entry = self.file_owned_params(&owned_params);
        self.bind_caller_owned_params(f, &mut entry);
        let through_binding: HashMap<ParamId, LocalId> = entry
            .retargeted
            .iter()
            .chain(&entry.read)
            .chain(&entry.scrutinised)
            .map(|r| (r.param, r.binding))
            .collect();
        let receiver = f.receiver_param();
        retarget_params(&mut f.body, receiver, through_binding);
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
            types: ReclaimableTypes {
                value_destructors: self.value_destructors,
                traits: self.trait_ids,
                owning_enums: self.owning_enums,
            },
        };
        self.reclaim_locals
            .extend(reclaim.eligible_retargeted_params(f, retargeted));
        self.rebound_locals
            .extend(retargeted.iter().map(|r| r.binding));
    }
}

/// Rewrite every read and store of a parameter in `onto` into one of its entry
/// binding. Run before the entry bindings are spliced in, so their own `Param`
/// initialisers are the one reading of the slot left.
pub(in super::super) fn retarget_params(
    body: &mut HirBlock,
    receiver: Option<ParamId>,
    onto: HashMap<ParamId, LocalId>,
) {
    if onto.is_empty() {
        return;
    }
    Retarget { receiver, onto }.visit_block(body);
}

/// `receiver` is the parameter `self` stands for: a `self` read is a read of
/// that parameter, so it moves onto the entry binding with the rest.
struct Retarget {
    receiver: Option<ParamId>,
    onto: HashMap<ParamId, LocalId>,
}

impl HirVisitMut for Retarget {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let named = match expr.kind {
            HirExprKind::Param(p) => Some(p),
            HirExprKind::SelfExpr => self.receiver,
            _ => None,
        };
        if let Some(local) = named.and_then(|p| self.onto.get(&p)) {
            expr.kind = HirExprKind::Local(*local);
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

#[cfg(test)]
mod tests {
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};
    use axle_hir::HirProgram;

    use super::*;
    use crate::tests;

    /// A holder class whose destructor releases the buffer it holds.
    const HOLD: &str = "class Hold {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }

    drop() {
        drop self.data;
    }
}
";

    /// Counts the release statements of a body at any depth, whatever the type
    /// released.
    #[derive(Default)]
    struct Releases {
        count: usize,
    }

    impl HirVisit for Releases {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if matches!(
                stmt.kind,
                HirStmtKind::FreeArray { .. }
                    | HirStmtKind::DropArray { .. }
                    | HirStmtKind::DropOwnedObject { .. }
                    | HirStmtKind::StackDtor { .. }
                    | HirStmtKind::DropTraitObject { .. }
                    | HirStmtKind::DropEnumPayload { .. }
            ) {
                self.count += 1;
            }
            walk_hir_stmt(self, stmt);
        }
    }

    /// How many release statements the function `name` carries.
    fn releases_in(program: &HirProgram, name: &str) -> usize {
        let f = program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function");
        let mut releases = Releases::default();
        releases.visit_block(&f.body);
        releases.count
    }

    /// An `own` array parameter the body only reads is claimed by the callee and
    /// released once.
    #[test]
    fn test_own_array_param_read_in_place_is_released_once_by_the_callee() {
        let program = tests::analyze_code_uninlined(
            "fn readInPlace(own xs : i64[]) : i64 {
    return xs[0];
}
",
        );
        assert_eq!(releases_in(&program, "readInPlace"), 1);
    }

    /// A borrowed parameter was never handed to this scope, so nothing in the body
    /// may release it.
    #[test]
    fn test_borrowed_array_param_is_never_released_by_the_callee() {
        let program = tests::analyze_code_uninlined(
            "fn peekBorrowed(xs : i64[]) : i64 {
    return xs[0];
}
",
        );
        assert_eq!(releases_in(&program, "peekBorrowed"), 0);
    }

    /// An `own` parameter the body returns is handed on: the caller receives the
    /// buffer, so the callee releases nothing.
    #[test]
    fn test_own_array_param_returned_is_withheld_from_the_callee() {
        let program = tests::analyze_code_uninlined(
            "fn passThrough(own xs : i64[]) : i64[] {
    return xs;
}
",
        );
        assert_eq!(releases_in(&program, "passThrough"), 0);
    }

    /// An `own` parameter passed on to an `own` callee is withheld here, and the
    /// callee it reached releases it once.
    #[test]
    fn test_own_array_param_handed_to_an_own_callee_is_released_only_by_the_callee() {
        let program = tests::analyze_code_uninlined(
            "fn sink(own xs : i64[]) : i64 {
    return xs[0];
}
fn relaySink(own xs : i64[]) : i64 {
    return sink(xs);
}
",
        );
        assert_eq!(releases_in(&program, "relaySink"), 0);
        assert_eq!(releases_in(&program, "sink"), 1);
    }

    /// `let b = xs` renames the parameter; the rename shares its backing, so the
    /// buffer is released once and not once per name.
    #[test]
    fn test_own_array_param_rebound_by_a_declaration_is_released_once() {
        let program = tests::analyze_code_uninlined(
            "fn aliasOnce(own xs : i64[]) : i64 {
    let b : i64[] = xs;
    return b[0];
}
",
        );
        assert_eq!(releases_in(&program, "aliasOnce"), 1);
    }

    /// A parameter parked in a constructor is owned by the object, whose
    /// destructor releases it. The callee therefore releases only the object.
    #[test]
    fn test_own_array_param_parked_in_a_constructor_is_withheld_from_the_callee() {
        let program = tests::analyze_code_uninlined(&format!(
            "{HOLD}fn parkInCtor(own xs : i64[]) : i64 {{
    let h : Hold = new Hold(xs);
    return h.data[0];
}}
"
        ));
        assert_eq!(releases_in(&program, "parkInCtor"), 1);
    }

    /// The same parking through a rename: the second name reaches the parameter's
    /// backing, so the buffer is withheld for the whole body.
    #[test]
    fn test_own_array_param_parked_through_a_rename_is_withheld_from_the_callee() {
        let program = tests::analyze_code_uninlined(&format!(
            "{HOLD}fn aliasParked(own xs : i64[]) : i64 {{
    let c : i64[] = xs;
    let h : Hold = new Hold(c);
    return h.data[0];
}}
"
        ));
        assert_eq!(releases_in(&program, "aliasParked"), 1);
    }

    /// An `own` object parameter the body only reads is torn down by the callee,
    /// once.
    #[test]
    fn test_own_object_param_read_in_place_is_torn_down_once_by_the_callee() {
        let program = tests::analyze_code_uninlined(
            "class Res {
    pub(file) a : i64[];

    constructor(n : i64) {
        self.a = new i64[n];
    }

    drop() {
        drop self.a;
    }
}
fn readObject(own r : Res) : i64 {
    return r.a[0];
}
",
        );
        assert_eq!(releases_in(&program, "readObject"), 1);
    }

    /// An enum whose payload owns an object, the one the parameter cases share.
    const OWNING_ENUM: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
enum Slot { Empty, Full(Node) }
";

    /// An `own` enum parameter the body only matches is released by the callee:
    /// the `match` reads the tag and a binder copies a slot out.
    #[test]
    fn test_own_enum_param_matched_in_place_is_released_once_by_the_callee() {
        let program = tests::analyze_code_uninlined(&format!(
            "{OWNING_ENUM}fn matched(own s : Slot) : i32 {{
    return match s {{ Slot::Full(n) => n.v, Slot::Empty => 0 }};
}}
"
        ));
        assert_eq!(releases_in(&program, "matched"), 1);
    }

    /// An `own` enum parameter the body never reads still arrives owned.
    #[test]
    fn test_own_enum_param_never_read_is_released_once_by_the_callee() {
        let program = tests::analyze_code_uninlined(&format!(
            "{OWNING_ENUM}fn ignored(own s : Slot) : i32 {{
    return 7;
}}
"
        ));
        assert_eq!(releases_in(&program, "ignored"), 1);
    }

    /// An `own` enum parameter the body returns is handed on, so the callee
    /// releases nothing.
    #[test]
    fn test_own_enum_param_returned_is_withheld_from_the_callee() {
        let program = tests::analyze_code_uninlined(&format!(
            "{OWNING_ENUM}fn handedBack(own s : Slot) : Slot {{
    return s;
}}
"
        ));
        assert_eq!(releases_in(&program, "handedBack"), 0);
    }

    /// An `own` enum parameter passed to another `own` parameter is released by
    /// the callee it reached, and not by the relay.
    #[test]
    fn test_own_enum_param_handed_to_an_own_callee_is_released_only_by_the_callee() {
        let program = tests::analyze_code_uninlined(&format!(
            "{OWNING_ENUM}fn sink(own s : Slot) : i32 {{
    return match s {{ Slot::Full(n) => n.v, Slot::Empty => 0 }};
}}
fn relay(own s : Slot) : i32 {{
    return sink(s);
}}
"
        ));
        assert_eq!(releases_in(&program, "relay"), 0);
        assert_eq!(releases_in(&program, "sink"), 1);
    }

    /// An `own` array the body reads only as numbers, handing out a pointer
    /// that names none of it, is released by the callee: nothing the exit
    /// returns can have been read through it.
    #[test]
    fn test_own_array_param_read_as_numbers_is_released_when_a_pointer_leaves() {
        let program = tests::analyze_code_uninlined(
            "fn growCopy(own b : i8[], n : i64) : i8[] {
    let mut m : i8[] = new i8[n];
    let mut i : i64 = 0;
    while (i < b.length) {
        m[i] = b[i];
        i = i + 1;
    }
    return m;
}
",
        );
        assert_eq!(releases_in(&program, "growCopy"), 1);
    }

    /// The same parameter named by the value that leaves stays unreleased: the
    /// value is evaluated after the release otherwise.
    #[test]
    fn test_own_array_param_named_by_the_returned_pointer_is_not_released() {
        let program = tests::analyze_code_uninlined(
            "fn passBack(own b : i8[]) : i8[] {
    return b;
}
fn firstOf(own b : i64[]) : i64[] {
    let mut m : i64[] = new i64[2];
    m[0] = b[0];
    return identity(m, b[1]);
}
fn identity(own xs : i64[], skipped : i64) : i64[] {
    return xs;
}
",
        );
        assert_eq!(releases_in(&program, "passBack"), 0);
        assert_eq!(releases_in(&program, "firstOf"), 0);
    }

    /// A parameter bound to a second name can be read through it, so it is spared
    /// whatever the value names.
    #[test]
    fn test_own_array_param_rebound_to_a_name_is_not_released_when_a_pointer_leaves() {
        let program = tests::analyze_code_uninlined(
            "fn viaName(own b : i8[]) : i8[] {
    let c : i8[] = b;
    return c;
}
",
        );
        assert_eq!(releases_in(&program, "viaName"), 0);
    }

    /// An `own` array of strings the body reads a length out of, handing out a
    /// fresh buffer: the exit value names none of it, so the callee releases it.
    #[test]
    fn test_own_array_param_read_as_a_length_is_released_when_a_fresh_buffer_leaves() {
        let program = tests::analyze_code_uninlined(
            "fn lengths(own words : string[], n : i64) : i64[] {
    let mut out : i64[] = new i64[n];
    out[0] = words[0].length as i64;
    return out;
}
",
        );
        assert_eq!(releases_in(&program, "lengths"), 1);
    }

    /// An object handed out directly out of an `own` array lives in the array's
    /// buffer, so the array is spared.
    #[test]
    fn test_own_array_param_object_element_returned_keeps_the_array() {
        let program = tests::analyze_code_uninlined(
            "class Item {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    drop() { self.v = 0; }
}
fn pick(own items : Item[]) : Item {
    return items[0];
}
",
        );
        assert_eq!(releases_in(&program, "pick"), 0);
    }

    /// A `string` slot returned out of an `own` array leaves as a copy
    /// (`string_acquire`), so the exit value names none of the array and the
    /// callee releases it.
    #[test]
    fn test_own_array_param_string_element_returned_is_copied_and_the_array_released() {
        let program = tests::analyze_code_uninlined(
            "fn pick(own words : string[]) : string {
    return words[0];
}
",
        );
        assert_eq!(releases_in(&program, "pick"), 1);
    }

    /// The same element behind a second name: the alias carries the array to the
    /// exit.
    #[test]
    fn test_own_array_param_element_returned_through_a_name_keeps_the_array() {
        let program = tests::analyze_code_uninlined(
            "fn pickNamed(own words : string[]) : string {
    let s : string = words[0];
    return s;
}
",
        );
        assert_eq!(releases_in(&program, "pickNamed"), 0);
    }
}
