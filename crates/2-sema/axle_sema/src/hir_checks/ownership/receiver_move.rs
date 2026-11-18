//! **E0765** — a field of `self` handed to a new owner while `self` keeps it —
//! and **E0788**, its counterpart for a receiver that is consumed.
//!
//! `new Holder(self.store)` into an `own` parameter, `f(self.buf)` into a
//! consuming one, `other.store = self.store`: each gives the value a second
//! owner while `self` stays the first, so two teardowns release it — `self`'s
//! synthesised destructor and the new owner's. The flow lattice charges a
//! transfer to the binding it comes from (`own o.store` makes `o` dead, E0501
//! on the next read), but `self` outlives every statement of the body and has
//! no state there to spend. This rule refuses the transfer where it is
//! written instead.
//!
//! Which transfers count is not decided here: the three verdicts are
//! [`OwnershipFacts`]'s — [`OwnershipFacts::consumes_arg`] for a call,
//! [`OwnershipFacts::allocation_ctor_args`] for a constructor,
//! [`OwnershipFacts::store_consumes`] for a store into a place that outlives
//! the binding — the ones the flow tracker applies, so the two rules agree on
//! what moved. A `Shared<T>` handed on is co-ownership, never a sole transfer,
//! and never reaches here.
//!
//! A local bound to such a field (`let s = self.store;`, `s = self.store;`, or
//! `let t = s;` from one that is) names the same object without owning it —
//! the flow lattice seeds every declared local as an owner, so it would let `s`
//! move freely — and carries the field here: handing `s` on, under a cast or
//! not, is refused as handing `self.store` on. A rebinding to anything else
//! clears it only when it runs on every path (`place_aliases`): a rebinding in
//! one branch leaves the alias standing for the path that skipped it, and a
//! binding at the end of a loop body is seen by a transfer at its start.
//!
//! Conservative in the refusing direction: a field moved out and refilled
//! before anything reads it (`take(self.store); self.store = new Store();`,
//! or the same through a local) is refused too, since the field's own
//! liveness is not modelled.
//!
//! **E0788.** A method taking `own self` owns the object, so a field it
//! returns leaves with the storage the object's teardown would have released:
//! the teardown is withheld, or the buffer would be freed twice. When the class
//! runs a user-written `drop()` (itself or through a base), withholding the
//! teardown skips that `drop()`, and running it after the move would read a
//! field that is gone. Neither is acceptable, so the return is refused.
//!
//! A class whose teardown is synthesised only (or absent) has nothing to skip
//! and may return a field.
//!
//! The same aliases and the same "sole-owned type" verdict as the transfers
//! above decide what counts as a field of `self` being moved.
//!
//! [`OwnershipFacts`]: axle_hir_facts::ownership::retention::OwnershipFacts

use axle_hir::visitor::HirVisit;
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirStmt, HirStmtKind, LocalId,
    ParamId, PlaceRef,
};
use axle_hir_facts::ownership::escape;
use axle_hir_facts::ownership::param::store_away::outlives_the_binding;
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::place_aliases::{AliasWalk, PlaceAliases};
use super::projection::field_path;
use crate::error::SemanticError;

/// Refuse every transfer out of a field of `f`'s receiver.
pub(crate) fn check_function(
    program: &HirProgram,
    facts: &OwnershipFacts,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let Some(receiver) = f.receiver_param() else {
        return;
    };
    let mut visitor = ReceiverMove {
        program,
        facts,
        receiver,
        consumed_with_user_drop: receiver_is_consumed_by_user_drop(program, f, receiver),
        aliases: PlaceAliases::new(),
        errors,
    };
    visitor.visit_block(&f.body);
    if let Some(tail) = &f.body.result {
        visitor.refuse_if_returned(tail);
    }
}

/// Whether `receiver` is an `own self` whose class tears down through a
/// user-written `drop()`, chain included.
fn receiver_is_consumed_by_user_drop(
    program: &HirProgram,
    f: &HirFunction,
    receiver: ParamId,
) -> bool {
    let Some(param) = f.params.iter().find(|p| p.id == receiver) else {
        return false;
    };
    if !param.ownership.retains_argument() {
        return false;
    }
    param
        .ty
        .peel_class_id()
        .and_then(|class| program.types.get(class.0 as usize))
        .and_then(|(_, def)| def.class_facts())
        .is_some_and(|facts| facts.finalization.runs_user_code())
}

struct ReceiverMove<'a> {
    program: &'a HirProgram,
    facts: &'a OwnershipFacts,
    /// The receiver as a parameter, for a body that names it that way rather
    /// than as `self`.
    receiver: ParamId,
    /// The receiver is consumed and its class runs a user-written `drop()`:
    /// a field returned out of it would skip that `drop()`.
    consumed_with_user_drop: bool,
    /// Locals currently bound to a field of the receiver, with the field's
    /// path. Grown and cleared in source order, a loop body turn by turn, as
    /// `borrow_escape` tracks its aliases.
    aliases: PlaceAliases<String>,
    errors: &'a mut Vec<SemanticError>,
}

impl ReceiverMove<'_> {
    /// E0765 when `value` is a field of the receiver, or a local bound to one.
    fn refuse_if_receiver_field(&mut self, value: &HirExpr) {
        if let Some(path) = self.names_receiver_field(value) {
            self.errors
                .push(SemanticError::move_out_of_receiver(&path, value.span));
        }
    }

    /// E0788 when a value `return`ed is a sole-owned field of a consumed
    /// receiver whose class runs a user-written `drop()`. Each branch of a
    /// value-position conditional is a return position.
    fn refuse_if_returned(&mut self, value: &HirExpr) {
        if !self.consumed_with_user_drop {
            return;
        }
        if escape::for_each_value_out(value, |branch| self.refuse_if_returned(branch)) {
            return;
        }
        if !self.facts.store_consumes(&value.ty) {
            return;
        }
        if let Some(path) = self.names_receiver_field(value) {
            self.errors
                .push(SemanticError::owner_drop_skipped_by_field_move(
                    &path, value.span,
                ));
        }
    }

    /// The path of `value` when it is a field projection rooted at the receiver.
    fn receiver_field(&self, value: &HirExpr) -> Option<String> {
        let receiver = self.receiver;
        let receiver_root = |root: PlaceRef<'_>| match root {
            PlaceRef::SelfExpr => Some("self".to_owned()),
            PlaceRef::Param(id) => (*id == receiver).then(|| "self".to_owned()),
            PlaceRef::Local(_)
            | PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::Field(_)
            | PlaceRef::SafeField(_)
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. } => None,
        };
        field_path(self.program, value, &receiver_root)
    }

    /// The field of the receiver `value` names: directly, through a local
    /// bound to one (itself bound through another), or under a cast — an
    /// upcast into a base-class parameter hands on the same object.
    fn names_receiver_field(&self, value: &HirExpr) -> Option<String> {
        let mut value = value;
        while let HirExprKind::Cast(c) = &value.kind {
            value = &c.expr;
        }
        if let HirExprKind::Local(id) = &value.kind {
            return self.aliases.get(*id).cloned();
        }
        self.receiver_field(value)
    }

    /// Record, or clear, what a local is bound to.
    fn rebind(&mut self, local: LocalId, value: Option<&HirExpr>) {
        let path = value.and_then(|v| self.names_receiver_field(v));
        self.aliases.rebind(local, path);
    }
}

impl AliasWalk for ReceiverMove<'_> {
    type Place = String;

    fn aliases(&mut self) -> &mut PlaceAliases<String> {
        &mut self.aliases
    }

    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>> {
        Some(&mut *self.errors)
    }
}

impl HirVisit for ReceiverMove<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.refuse_if_returned(value);
        }
        self.walk_tracked_stmt(stmt);
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            self.rebind(d.local, d.init.as_ref());
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            for (i, arg) in c.args.iter().enumerate() {
                if self.facts.consumes_arg(&c.target, i) {
                    self.refuse_if_receiver_field(arg);
                }
            }
        }
        for arg in self.facts.allocation_ctor_args(expr) {
            if arg.consumes() {
                self.refuse_if_receiver_field(arg.value);
            }
        }
        if let HirExprKind::Assign(a) = &expr.kind {
            if outlives_the_binding(&a.target) && self.facts.store_consumes(&a.value.ty) {
                self.refuse_if_receiver_field(&a.value);
            }
        }
        self.walk_tracked_expr(expr);
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Local(id) = &a.target {
                self.rebind(*id, Some(&a.value));
            }
        }
    }
}

/// Source-level refusals of the receiver rules, through the real front end.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    const OWN_SELF_RETURNS_FIELD_OF_CLASS_WITH_DROP: &str = r#"
class Handle {
    pub(file) buf : i32[];
    constructor() {
        self.buf = new i32[2];
        self.buf[0] = 5;
    }
    drop() {
        println("closing");
    }
    pub fn take(own self) : i32[] {
        return self.buf;
    }
}
fn main() : i32 {
    let h = new Handle();
    let b = h.take();
    return b[0];
}
"#;

    /// Without a user `drop()` the teardown the move withholds has nothing to
    /// skip, so the same return is legal.
    const OWN_SELF_RETURNS_FIELD_OF_CLASS_WITHOUT_DROP: &str = r#"
class Handle {
    pub(file) buf : i32[];
    constructor() {
        self.buf = new i32[2];
        self.buf[0] = 5;
    }
    pub fn take(own self) : i32[] {
        return self.buf;
    }
}
fn main() : i32 {
    let h = new Handle();
    let b = h.take();
    return b[0];
}
"#;

    const FIELD_HANDED_TO_AN_OWN_PARAMETER_IN_A_CONSTRUCTOR: &str = r#"
class Store {
    pub buf : i32[],
    constructor() {
        self.buf = new i32[4096];
    }
}
class Holder {
    store : Store,
    constructor(own s : Store) {
        self.store = s;
    }
}
class Owner {
    pub store : Store,
    holder : Holder,
    constructor() {
        self.store = new Store();
        self.holder = new Holder(self.store);
    }
}
fn main() : i32 {
    let o : Owner = new Owner();
    return 0;
}
"#;

    /// `s` names `self.store` on the first turn and `self.spare` on the next, so
    /// the loop is walked twice and the transfer refused on both turns: one site,
    /// reported once.
    const FIELD_ALIAS_HANDED_ON_ON_TWO_TURNS: &str = r#"
class Store {
    pub buf : i32[],
    constructor() {
        self.buf = new i32[16];
    }
}
fn keep(own s : Store) : i32 {
    return s.buf[0];
}
class Owner {
    store : Store,
    spare : Store,
    constructor() {
        self.store = new Store();
        self.spare = new Store();
    }
    pub fn spend(self) : i32 {
        let mut s : Store = self.store;
        let mut total : i32 = 0;
        let mut turn : i32 = 0;
        while (turn < 2) {
            total = total + keep(s);
            s = self.spare;
            turn = turn + 1;
        }
        return total;
    }
}
fn main() : i32 {
    let o : Owner = new Owner();
    return o.spend();
}
"#;

    #[test]
    fn test_receiver_move_field_alias_handed_on_on_two_turns_is_one_e0765() {
        assert_eq!(
            refusals(FIELD_ALIAS_HANDED_ON_ON_TWO_TURNS),
            vec![ErrorCode::E0765]
        );
    }

    #[test]
    fn test_receiver_move_own_self_returning_a_field_of_a_class_with_drop_is_e0788() {
        assert_eq!(
            refusals(OWN_SELF_RETURNS_FIELD_OF_CLASS_WITH_DROP),
            vec![ErrorCode::E0788]
        );
    }

    #[test]
    fn test_receiver_move_own_self_returning_a_field_of_a_class_without_drop_is_accepted() {
        assert!(
            accepts(OWN_SELF_RETURNS_FIELD_OF_CLASS_WITHOUT_DROP),
            "{:?}",
            refusals(OWN_SELF_RETURNS_FIELD_OF_CLASS_WITHOUT_DROP)
        );
    }

    #[test]
    fn test_receiver_move_field_handed_to_an_own_parameter_in_a_constructor_is_e0765() {
        assert_eq!(
            refusals(FIELD_HANDED_TO_AN_OWN_PARAMETER_IN_A_CONSTRUCTOR),
            vec![ErrorCode::E0765]
        );
    }
}
