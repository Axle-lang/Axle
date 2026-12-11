//! The right to cross the `own ↔ Shared<T>` boundary: `share x` and
//! `unshare s` each end a release the function must hold itself.
//!
//! `share x` moves `x` into a counted block, and the block's last handle
//! releases it. That is the only release when nothing else releases `x`. A
//! value the function was lent, or one held inside something else, keeps its
//! first releaser, and the object is released twice.
//!
//! `unshare s` gives up the reference `s` holds: its decrement is that
//! reference's release. A `Shared<T>` parameter holds its caller's reference,
//! `own` included (on a counted handle `own` co-owns, and the caller's handle
//! stays live), and a field or an element holds its container's. Each holder
//! releases that reference again, and the count underflows. A `Shared<T>` local
//! holds a count of its own, raised by the copy that bound it.
//!
//! | Operand | `share` | `unshare` |
//! |---|---|---|
//! | a fresh value (an allocation, a call result) | held | held |
//! | a local | held, unless it names a lent parameter's storage or is held inside another binding | held |
//! | a parameter, `self` | held under `own` only | refused, `own` included |
//! | a field read, an element read | refused | refused |
//!
//! Every value a branching operand can produce (`share (c ? a : b)`) is asked.
//!
//! Which way it errs: a local is tied to what holds it only by the edges
//! [`super::dependents`] states, so a part reached through `self`, a loop
//! variable or a call whose result names nothing is held, and so are a global,
//! a path and a tuple slot. A missed diagnostic is the side that errs, never a
//! refused program.
//!
//! Entry: the operand of a `ShareOwned` or `TryUnwrapShared` node and the
//! walk's state at it. Exit: a [`TransitionRight`], with one E0521 per value
//! refused.

use axle_diagnostics::Span;
use axle_hir_core::naming;

use axle_hir::expr::{HirExpr, HirFieldExpr, PlaceRef};

use axle_sema_facts::ownership::escape::for_each_value_out;

use super::diagnostics::field_path_of;
use super::state::{BindingKey, State};
use super::tracker::Tracker;
use crate::error::SemanticError;

/// Whether the function may hand a transition's operand over.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TransitionRight {
    /// The function holds the release of every value the operand can be.
    Held,
    /// A value the operand can be has another releaser; E0521 was reported.
    Refused,
}

/// The two crossings of the boundary, named as the source writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Share,
    Unshare,
}

impl TransitionRight {
    /// `share operand`: ask every value the operand can be whether the function
    /// owns it whole, reporting each one it does not.
    pub(super) fn for_share(
        t: &mut Tracker<'_>,
        operand: &HirExpr,
        state: &State,
    ) -> TransitionRight {
        TransitionRight::of(t, Verb::Share, operand, state)
    }

    /// `unshare operand`: ask every value the operand can be whether the
    /// function holds the reference the decrement releases, reporting each one
    /// it does not.
    pub(super) fn for_unshare(
        t: &mut Tracker<'_>,
        operand: &HirExpr,
        state: &State,
    ) -> TransitionRight {
        TransitionRight::of(t, Verb::Unshare, operand, state)
    }

    fn of(t: &mut Tracker<'_>, verb: Verb, operand: &HirExpr, state: &State) -> TransitionRight {
        let mut refusals = Vec::new();
        collect_refusals(t, verb, operand, state, &mut refusals);
        match refusals.is_empty() {
            true => TransitionRight::Held,
            false => {
                t.errors.extend(refusals);
                TransitionRight::Refused
            }
        }
    }
}

fn collect_refusals(
    t: &Tracker<'_>,
    verb: Verb,
    value: &HirExpr,
    state: &State,
    refusals: &mut Vec<SemanticError>,
) {
    if for_each_value_out(value, |branch| {
        collect_refusals(t, verb, branch, state, refusals)
    }) {
        return;
    }
    let value = value.peel_object_casts();
    // Anything but a place is a value made here, which nothing else holds.
    let Some(place) = value.as_place() else {
        return;
    };
    if let Some(refusal) = refusal_of_place(t, verb, place, value.span, state) {
        refusals.push(refusal);
    }
}

fn refusal_of_place(
    t: &Tracker<'_>,
    verb: Verb,
    place: PlaceRef<'_>,
    span: Span,
    state: &State,
) -> Option<SemanticError> {
    let binding = match place {
        PlaceRef::Param(id) => BindingKey::Param(*id),
        PlaceRef::Local(id) => BindingKey::Local(*id),
        PlaceRef::SelfExpr => BindingKey::Param(t.receiver?),
        PlaceRef::Field(field) | PlaceRef::SafeField(field) => {
            let place = field_place_name(t, field);
            return Some(match verb {
                Verb::Share => SemanticError::share_of_a_field(&place, span),
                Verb::Unshare => SemanticError::unshare_of_a_field(&place, span),
            });
        }
        PlaceRef::Index(_) => {
            return Some(match verb {
                Verb::Share => SemanticError::share_of_an_element(span),
                Verb::Unshare => SemanticError::unshare_of_an_element(span),
            });
        }
        PlaceRef::Global(_) | PlaceRef::ScopedPath { .. } | PlaceRef::TupleAccess { .. } => {
            return None;
        }
    };
    match verb {
        Verb::Share => share_refusal_of_binding(t, binding, span, state),
        Verb::Unshare => unshare_refusal_of_binding(t, binding, span),
    }
}

/// A binding is the function's whole when it was not lent, names no storage a
/// lent parameter holds, and is not held inside another binding.
fn share_refusal_of_binding(
    t: &Tracker<'_>,
    key: BindingKey,
    span: Span,
    state: &State,
) -> Option<SemanticError> {
    let name = t.name_of(key);
    if let Some(param) = t.lent_param(key) {
        return Some(SemanticError::share_of_lent_param(&param.name, span));
    }
    let owners = state.dependents.owners_of(key);
    if let Some(param) = owners.iter().find_map(|owner| t.lent_param(*owner)) {
        return Some(SemanticError::share_of_lent_storage(
            &name,
            &param.name,
            span,
        ));
    }
    let holder = state.dependents.holder_of(key)?;
    Some(SemanticError::share_of_a_part(
        &name,
        &t.name_of(holder),
        span,
    ))
}

/// A parameter's reference is its caller's whatever its declared ownership; a
/// local's is its own.
fn unshare_refusal_of_binding(
    t: &Tracker<'_>,
    key: BindingKey,
    span: Span,
) -> Option<SemanticError> {
    let param = t.param(key)?;
    Some(SemanticError::unshare_of_a_param(&param.name, span))
}

/// The field as the source wrote it: the whole chain when the lattice keys
/// it, the field's own name otherwise.
fn field_place_name(t: &Tracker<'_>, field: &HirFieldExpr) -> String {
    match field_path_of(&field.receiver, field.origin, field.index) {
        Some(path) => t.name_of(path.place),
        None => t
            .program
            .declared_field_name(field.origin, field.index)
            .map(str::to_owned)
            .unwrap_or_else(|| naming::fallback_field_label(field.index)),
    }
}

/// Source-level tests: each program goes through the real front end, and each
/// refusal sits beside an accepted program that differs by the one fact the
/// rule reads.
#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const CLASSES: &str = r#"
class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    pub fn fresh(self) : Node { return new Node(self.v); }
}
class Out {
    pub child : Node;
    constructor(own c : Node) { self.child = c; }
}
class Holder {
    pub s : Shared<Node>;
    constructor(s : Shared<Node>) { self.s = s; }
}
fn value_of(o : Node | null) : i32 {
    if (o != null) { return o.v; }
    return 0;
}
"#;

    fn program(body: &str) -> String {
        format!("{CLASSES}{body}")
    }

    fn assert_refused_with_e0521_only(body: &str) {
        let codes = refusals(&program(body));
        assert!(!codes.is_empty(), "the source must be refused");
        assert!(
            codes.iter().all(|code| *code == ErrorCode::E0521),
            "{codes:?}"
        );
    }

    fn assert_accepted(body: &str) {
        let source = program(body);
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    const SHARE_OF_A_BORROWED_PARAMETER: &str = r#"
fn keep(n : Node) : Shared<Node> { return share n; }
fn main() : i32 { let n : Node = new Node(1); let s : Shared<Node> = keep(n); return s.v - 1; }
"#;

    const SHARE_OF_AN_OWN_PARAMETER: &str = r#"
fn keep(own n : Node) : Shared<Node> { return share n; }
fn main() : i32 { let n : Node = new Node(1); let s : Shared<Node> = keep(own n); return s.v - 1; }
"#;

    const SHARE_OF_A_MUT_PARAMETER: &str = r#"
fn keep(mut n : Node) : Shared<Node> { n.v = 2; return share n; }
fn main() : i32 { var n : Node = new Node(1); let s : Shared<Node> = keep(mut n); return s.v - 2; }
"#;

    const SHARE_OF_A_LOCAL_NAMING_A_BORROWED_PARAMETER: &str = r#"
fn keep(n : Node) : Shared<Node> { let c : Node = n; return share c; }
fn main() : i32 { let n : Node = new Node(1); let s : Shared<Node> = keep(n); return s.v - 1; }
"#;

    const SHARE_OF_A_FRESH_OBJECT_MADE_FROM_A_BORROWED_PARAMETER: &str = r#"
fn keep(n : Node) : Shared<Node> { let c : Node = n.fresh(); return share c; }
fn main() : i32 { let n : Node = new Node(1); let s : Shared<Node> = keep(n); return s.v - 1; }
"#;

    const SHARE_OF_A_FIELD_OF_AN_OWNED_LOCAL: &str = r#"
fn main() : i32 { let o : Out = new Out(new Node(1)); let s : Shared<Node> = share o.child; return s.v - 1; }
"#;

    const SHARE_OF_A_FIELD_OF_A_BORROWED_PARAMETER: &str = r#"
fn keep(o : Out) : Shared<Node> { return share o.child; }
fn main() : i32 { let o : Out = new Out(new Node(1)); let s : Shared<Node> = keep(o); return s.v - 1; }
"#;

    const SHARE_OF_A_LOCAL_HELD_INSIDE_AN_OWNED_LOCAL: &str = r#"
fn main() : i32 { let o : Out = new Out(new Node(1)); let c : Node = o.child; let s : Shared<Node> = share c; return s.v - 1; }
"#;

    const SHARE_OF_A_SECOND_NAME_FOR_AN_OWNED_LOCAL: &str = r#"
fn main() : i32 { let a : Node = new Node(1); let b : Node = a; let s : Shared<Node> = share b; return s.v - 1; }
"#;

    const SHARE_OF_AN_ELEMENT: &str = r#"
fn main() : i32 { let xs : Node[] = [new Node(1)]; let s : Shared<Node> = share xs[0]; return s.v - 1; }
"#;

    const SHARE_OF_A_BORROWED_RECEIVER: &str = r#"
class Cell {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    pub fn shared(self) : Shared<Cell> { return share self; }
}
fn main() : i32 { let c : Cell = new Cell(1); let s : Shared<Cell> = c.shared(); return s.v - 1; }
"#;

    const SHARE_OF_AN_OWNED_RECEIVER: &str = r#"
class Cell {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    pub fn shared(own self) : Shared<Cell> { return share self; }
}
fn main() : i32 { let c : Cell = new Cell(1); let s : Shared<Cell> = c.shared(); return s.v - 1; }
"#;

    const READ_AFTER_A_REFUSED_SHARE: &str = r#"
fn keep(n : Node) : i32 { let s : Shared<Node> = share n; return n.v + s.v; }
fn main() : i32 { let n : Node = new Node(1); return keep(n) - 2; }
"#;

    const UNSHARE_OF_A_BORROWED_PARAMETER: &str = r#"
fn take(s : Shared<Node>) : i32 { let o : Node | null = unshare s; return value_of(o); }
fn main() : i32 { let s : Shared<Node> = share new Node(1); return take(s) - 1; }
"#;

    const UNSHARE_OF_AN_OWN_PARAMETER: &str = r#"
fn take(own s : Shared<Node>) : i32 { let o : Node | null = unshare s; return value_of(o); }
fn main() : i32 { let s : Shared<Node> = share new Node(1); return take(s) - 1; }
"#;

    const UNSHARE_OF_A_NARROWED_NULLABLE_PARAMETER: &str = r#"
fn take(s : Shared<Node> | null) : i32 {
    if (s == null) { return 0; }
    let o : Node | null = unshare s;
    return value_of(o);
}
fn main() : i32 { let s : Shared<Node> = share new Node(1); return take(s) - 1; }
"#;

    const UNSHARE_OF_A_LOCAL_COPY_OF_A_PARAMETER: &str = r#"
fn take(s : Shared<Node>) : i32 { let mine : Shared<Node> = s; let o : Node | null = unshare mine; return value_of(o); }
fn main() : i32 { let s : Shared<Node> = share new Node(1); return take(s); }
"#;

    const UNSHARE_OF_AN_OWNED_LOCAL: &str = r#"
fn main() : i32 { let s : Shared<Node> = share new Node(1); let o : Node | null = unshare s; return value_of(o) - 1; }
"#;

    const UNSHARE_OF_A_CALL_RESULT: &str = r#"
fn make() : Shared<Node> { return share new Node(1); }
fn main() : i32 { let o : Node | null = unshare make(); return value_of(o) - 1; }
"#;

    const UNSHARE_OF_A_FIELD_OF_AN_OWNED_LOCAL: &str = r#"
fn main() : i32 { let h : Holder = new Holder(share new Node(1)); let o : Node | null = unshare h.s; return value_of(o) - 1; }
"#;

    const UNSHARE_OF_A_FIELD_OF_THE_RECEIVER: &str = r#"
class Keeper {
    pub s : Shared<Node>;
    constructor(s : Shared<Node>) { self.s = s; }
    pub fn take(self) : i32 { let o : Node | null = unshare self.s; return value_of(o); }
}
fn main() : i32 { let k : Keeper = new Keeper(share new Node(1)); return k.take() - 1; }
"#;

    const UNSHARE_OF_A_LOCAL_COPY_OF_A_FIELD: &str = r#"
fn main() : i32 { let h : Holder = new Holder(share new Node(1)); let c : Shared<Node> = h.s; let o : Node | null = unshare c; return value_of(o); }
"#;

    const UNSHARE_OF_AN_ELEMENT: &str = r#"
fn main() : i32 { let xs : Shared<Node>[] = [share new Node(1)]; let o : Node | null = unshare xs[0]; return value_of(o) - 1; }
"#;

    const READ_AFTER_A_REFUSED_UNSHARE: &str = r#"
fn take(s : Shared<Node>) : i32 { let o : Node | null = unshare s; return s.v + value_of(o); }
fn main() : i32 { let s : Shared<Node> = share new Node(1); return take(s) - 2; }
"#;

    #[test]
    fn test_share_right_borrowed_parameter_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_A_BORROWED_PARAMETER);
    }

    #[test]
    fn test_share_right_own_parameter_is_accepted() {
        assert_accepted(SHARE_OF_AN_OWN_PARAMETER);
    }

    #[test]
    fn test_share_right_mut_parameter_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_A_MUT_PARAMETER);
    }

    #[test]
    fn test_share_right_local_naming_a_borrowed_parameter_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_A_LOCAL_NAMING_A_BORROWED_PARAMETER);
    }

    #[test]
    fn test_share_right_fresh_object_made_from_a_borrowed_parameter_is_accepted() {
        assert_accepted(SHARE_OF_A_FRESH_OBJECT_MADE_FROM_A_BORROWED_PARAMETER);
    }

    #[test]
    fn test_share_right_field_of_an_owned_local_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_A_FIELD_OF_AN_OWNED_LOCAL);
    }

    #[test]
    fn test_share_right_field_of_a_borrowed_parameter_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_A_FIELD_OF_A_BORROWED_PARAMETER);
    }

    #[test]
    fn test_share_right_local_held_inside_an_owned_local_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_A_LOCAL_HELD_INSIDE_AN_OWNED_LOCAL);
    }

    #[test]
    fn test_share_right_second_name_for_an_owned_local_is_accepted() {
        assert_accepted(SHARE_OF_A_SECOND_NAME_FOR_AN_OWNED_LOCAL);
    }

    #[test]
    fn test_share_right_element_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_AN_ELEMENT);
    }

    #[test]
    fn test_share_right_borrowed_receiver_is_e0521() {
        assert_refused_with_e0521_only(SHARE_OF_A_BORROWED_RECEIVER);
    }

    #[test]
    fn test_share_right_owned_receiver_is_accepted() {
        assert_accepted(SHARE_OF_AN_OWNED_RECEIVER);
    }

    /// The refused operand is not consumed, so the read after it is not a
    /// second diagnostic for the same misuse.
    #[test]
    fn test_share_right_read_after_a_refused_share_is_one_e0521() {
        assert_eq!(
            refusals(&program(READ_AFTER_A_REFUSED_SHARE)),
            vec![ErrorCode::E0521]
        );
    }

    #[test]
    fn test_unshare_right_borrowed_parameter_is_e0521() {
        assert_refused_with_e0521_only(UNSHARE_OF_A_BORROWED_PARAMETER);
    }

    /// `own` on a counted handle co-owns: the caller's handle stays live, so
    /// the parameter's reference is still the caller's.
    #[test]
    fn test_unshare_right_own_parameter_is_e0521() {
        assert_refused_with_e0521_only(UNSHARE_OF_AN_OWN_PARAMETER);
    }

    #[test]
    fn test_unshare_right_narrowed_nullable_parameter_is_e0521() {
        assert_refused_with_e0521_only(UNSHARE_OF_A_NARROWED_NULLABLE_PARAMETER);
    }

    #[test]
    fn test_unshare_right_local_copy_of_a_parameter_is_accepted() {
        assert_accepted(UNSHARE_OF_A_LOCAL_COPY_OF_A_PARAMETER);
    }

    #[test]
    fn test_unshare_right_owned_local_is_accepted() {
        assert_accepted(UNSHARE_OF_AN_OWNED_LOCAL);
    }

    #[test]
    fn test_unshare_right_call_result_is_accepted() {
        assert_accepted(UNSHARE_OF_A_CALL_RESULT);
    }

    #[test]
    fn test_unshare_right_field_of_an_owned_local_is_e0521() {
        assert_refused_with_e0521_only(UNSHARE_OF_A_FIELD_OF_AN_OWNED_LOCAL);
    }

    #[test]
    fn test_unshare_right_field_of_the_receiver_is_e0521() {
        assert_refused_with_e0521_only(UNSHARE_OF_A_FIELD_OF_THE_RECEIVER);
    }

    #[test]
    fn test_unshare_right_local_copy_of_a_field_is_accepted() {
        assert_accepted(UNSHARE_OF_A_LOCAL_COPY_OF_A_FIELD);
    }

    #[test]
    fn test_unshare_right_element_is_e0521() {
        assert_refused_with_e0521_only(UNSHARE_OF_AN_ELEMENT);
    }

    /// The refused handle is not consumed, so the read after it is not a
    /// second diagnostic for the same misuse.
    #[test]
    fn test_unshare_right_read_after_a_refused_unshare_is_one_e0521() {
        assert_eq!(
            refusals(&program(READ_AFTER_A_REFUSED_UNSHARE)),
            vec![ErrorCode::E0521]
        );
    }
}
