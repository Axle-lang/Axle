//! What giving an object away leaves of its **other names**.
//!
//! `let b = a; eat(own a);` writes one name and gives the object both denote, so
//! the lattice, which keys a binding by its name, needs a second answer for `b`:
//!
//! | The new owner | `b` afterwards |
//! |---|---|
//! | releases the object during the call (`eat(own a)`, `share a`) | gone, like `a`: E0501 |
//! | keeps it (`shelf.put(own a)`, `new Holder(own a)`) | readable, but not to be given again: E0501 |
//! | is not known | as if it kept it |
//!
//! A field read out of the object (`let c = h.n; eat(own h);`) goes with it, and so
//! does a field of that field. An element, or what a getter handed out, is left readable: the callee may have
//! moved it somewhere before the object died.
//!
//! Entry: the binding or field place given, and the relation
//! [`super::dependents`] states. Exit: the other names' states, and one E0501
//! for an object given twice.
//!
//! Which way it errs: a name the relation does not follow stays readable. A
//! missed diagnostic is the side that errs.

use axle_diagnostics::Span;

use super::state::{BindingKey, BindingState, State};
use super::tracker::Tracker;
use crate::error::SemanticError;

/// What the new owner of a given object does with it before the giver goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NewOwner {
    /// The object is gone: every name of it reads freed memory.
    Releases,
    /// The object lives on in its new owner, or nothing proves it does not.
    MayKeep,
}

impl NewOwner {
    /// The owner a callee is, from whether it is proven to release its argument.
    pub(super) fn from_release(released: bool) -> Self {
        match released {
            true => NewOwner::Releases,
            false => NewOwner::MayKeep,
        }
    }
}

/// One value leaving the place it was in: where, and for whom.
///
/// `at` is the expression performing the transfer (call, allocation, store) and
/// is what a transferred **binding** reports. `value` is the operand read from
/// and is what a transferred **field** reports, so the diagnostic is about the
/// value that went, not the allocation that received it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Gift {
    pub(super) at: Span,
    pub(super) value: Span,
    pub(super) new_owner: NewOwner,
}

/// When the new owner releases what `given` denoted, end every live name of that
/// object, and every name of what its fields hold.
///
/// A borrowed name is left as it is: giving away what it lends was refused at
/// the gift.
pub(super) fn end_other_names(
    t: &mut Tracker<'_>,
    given: BindingKey,
    gift: Gift,
    state: &mut State,
) {
    match gift.new_owner {
        NewOwner::MayKeep => return,
        NewOwner::Releases => {}
    }
    let at = gift.at;
    for name in state.dependents.names_ended_with(given) {
        if state.get(name) == Some(BindingState::LiveOwned) {
            state.set(name, BindingState::Consumed { at });
            t.ended_by_gift_of.insert((name, at), given);
        }
    }
}

/// E0501 when the object `key` denotes was already given away under another of
/// its names: two owners would release it. `true` when it was reported.
///
/// A name an earlier site ended is not asked: its read was reported. One that
/// **this** site ended (`pair(own a, own b)`) was read before the gift, and only
/// here is the second hand-over seen.
#[must_use]
pub(super) fn reject_second_gift(
    t: &mut Tracker<'_>,
    key: BindingKey,
    gift: Gift,
    state: &State,
) -> bool {
    let given = match state.get(key) {
        Some(BindingState::LiveOwned) => name_given_away(key, state),
        Some(BindingState::Consumed { at }) if at == gift.at => {
            t.ended_by_gift_of.get(&(key, at)).copied()
        }
        _ => None,
    };
    let Some(given) = given else {
        return false;
    };
    let error = SemanticError::use_after_gift_of(&t.name_of(key), &t.name_of(given), gift.value);
    t.errors.push(error);
    true
}

/// Another name of the object `key` denotes that was given to an owner.
fn name_given_away(key: BindingKey, state: &State) -> Option<BindingKey> {
    state
        .dependents
        .names_of(key)
        .into_iter()
        .find(|name| matches!(state.get(*name), Some(BindingState::Consumed { .. })))
}

/// Source-level tests: each program goes through the real front end, and each
/// refusal sits beside an accepted program that differs by what the new owner
/// does with the object.
#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const DECLARATIONS: &str = "
class Node { pub v : i32[]; Node(n : i32) { self.v = new i32[n]; } }
class Holder { pub n : Node; Holder(own n : Node) { self.n = n; } }
class Shelter { pub h : Holder; Shelter(own h : Holder) { self.h = h; } }
struct Pack { n : Node; k : i32; }
class Reader { pub k : i32; Reader(own n : Node) { self.k = n.v[1]; } }
class Shelf {
    pub one : Node | null;
    pub two : Node | null;
    Shelf() { self.one = null; self.two = null; }
    pub fn put(mut self, own n : Node) : void { self.one = n; }
    pub fn relay(mut self, own n : Node) : void { self.put(own n); }
}
fn eat(own n : Node) : i32 { return n.v[1]; }
fn relay(own n : Node) : i32 { return eat(own n); }
fn eat_array(own n : i32[]) : i32 { return n[1]; }
fn eat_holder(own h : Holder) : i32 { return h.n.v[1]; }
fn eat_shelter(own s : Shelter) : i32 { return s.h.n.v[1]; }
fn eat_pack(own p : Pack) : i32 { return p.n.v[1]; }
fn eat_two(own a : Node, own b : Node) : i32 { return a.v[1] + b.v[1]; }
fn back(own n : Node) : Node { return n; }
fn wrap(own n : Node) : Holder { return new Holder(own n); }
";

    fn in_main(body: &str) -> String {
        format!("{DECLARATIONS}fn main() : i32 {{ {body} }}\n")
    }

    fn assert_given_already(body: &str) {
        assert_eq!(refusals(&in_main(body)), vec![ErrorCode::E0501], "{body}");
    }

    fn assert_accepted(body: &str) {
        let source = in_main(body);
        assert!(accepts(&source), "{body}: {:?}", refusals(&source));
    }

    #[test]
    fn test_gift_to_a_callee_that_releases_ends_every_name() {
        let bodies = [
            "let a = new Node(4); let b = a; eat(own a); return b.v[1];",
            "let a = new Node(4); let b = a; eat(own b); return a.v[1];",
            "let a = new Node(4); let b = a; let c = b; eat(own a); return c.v[1];",
            "let a = new Node(4); let b = a; relay(own a); return b.v[1];",
            "let a = new i32[4]; let b = a; eat_array(own a); return b[1];",
            "let a = new Node(4); let b = a; let r = new Reader(own a); return b.v[1] + r.k;",
            "let a = new Node(4); let b = a; let s = share a; return b.v[1] + s.v[1];",
        ];
        for body in bodies {
            assert_given_already(body);
        }
    }

    #[test]
    fn test_gift_ends_a_field_read_out_of_the_object() {
        assert_given_already(
            "let h = new Holder(new Node(4)); let c = h.n; eat_holder(own h); return c.v[1];",
        );
    }

    /// Each name on the way to the field is a step, whatever holds the field.
    #[test]
    fn test_gift_ends_a_field_reached_through_a_name_or_a_struct() {
        let shelter = "let s = new Shelter(new Holder(new Node(4)));";
        let pack = "let p = Pack { n: new Node(4), k: 2 };";
        let bodies = [
            format!("{shelter} let c = s.h.n; eat_shelter(own s); return c.v[1];"),
            format!("{shelter} let h = s.h; let c = h.n; eat_shelter(own s); return c.v[1];"),
            format!(
                "{shelter} let h = s.h; let c = h.n; let d = c; eat_shelter(own s); return d.v[1];"
            ),
            format!("{pack} let c = p.n; eat_pack(own p); return c.v[1];"),
            format!("{pack} let c = p.n; let d = c; eat_pack(own p); return d.v[1];"),
        ];
        for body in bodies {
            assert_given_already(&body);
        }
    }

    #[test]
    fn test_gift_leaves_a_name_its_fields_no_longer_hold() {
        let shelter = "let s = new Shelter(new Holder(new Node(4)));";
        let pack = "let p = Pack { n: new Node(4), k: 2 };";
        let bodies = [
            format!("{shelter} let h = s.h; let k = h.n.v[1]; eat_shelter(own s); return k;"),
            format!("{shelter} var c = s.h.n; c = new Node(4); eat_shelter(own s); return c.v[1];"),
            format!("{pack} let k = p.k; eat_pack(own p); return k;"),
            format!("{pack} let other = new Node(4); eat_pack(own p); return other.v[1];"),
        ];
        for body in bodies {
            assert_accepted(&body);
        }
    }

    #[test]
    fn test_gift_to_an_owner_that_keeps_the_object_leaves_its_names_readable() {
        let bodies = [
            "let s = new Shelf(); let a = new Node(4); let b = a; s.put(own a); return b.v[1];",
            "let s = new Shelf(); let a = new Node(4); let b = a; s.relay(own a); return b.v[1];",
            "let a = new Node(4); let b = a; let h = new Holder(own a); return b.v[1];",
            "let a = new Node(4); let b = a; let c = back(own a); return b.v[1];",
            "let a = new Node(4); let b = a; let h = wrap(own a); return b.v[1];",
        ];
        for body in bodies {
            assert_accepted(body);
        }
    }

    /// A callee that hands the object back ends its gift: the result is given
    /// like any other name, and still shares its object with the names left.
    #[test]
    fn test_gift_that_comes_back_can_be_given_again() {
        let bodies = [
            "let a = new Node(4); let b = back(own a); return eat(own b);",
            "let a = new Node(4); let b = back(own a); let c = back(own b); return eat(own c);",
            "var a = new Node(4); a = back(own a); return eat(own a);",
        ];
        for body in bodies {
            assert_accepted(body);
        }
        let bodies = [
            "let a = new Node(4); let b = a; let c = back(own a); eat(own c); return b.v[1];",
            "let a = new Node(4); let b = a; let c = back(own a); eat(own b); return eat(own c);",
            "let a = new Node(4); let b = a; let h = wrap(own a); return eat(own b);",
        ];
        for body in bodies {
            assert_given_already(body);
        }
    }

    #[test]
    fn test_gift_leaves_a_name_that_holds_something_else_by_then() {
        let bodies = [
            "let a = new Node(3); var b = a; b = new Node(4); eat(own a); return b.v[1];",
            "var a = new Node(4); let b = a; a = new Node(3); eat(own a); return b.v[1];",
            "let a = new Node(4); let b = a; let r = b.v[1]; eat(own a); return r;",
        ];
        for body in bodies {
            assert_accepted(body);
        }
    }

    #[test]
    fn test_gift_on_one_path_makes_the_other_name_conditional() {
        let body = "let a = new Node(4); let b = a; let n = b.v[1];
            if (n > 0) { eat(own a); }
            return b.v[1];";
        assert_eq!(refusals(&in_main(body)), vec![ErrorCode::E0505]);
    }

    #[test]
    fn test_second_gift_under_another_name_is_refused_whoever_took_the_first() {
        let bodies = [
            "let a = new Node(4); let b = a; return eat_two(own a, own b);",
            "let a = new Node(4); let b = a; eat(own a); return eat(own b);",
            "let s = new Shelf(); let a = new Node(4); let b = a;
             s.put(own a); return eat(own b);",
            "let s = new Shelf(); let a = new Node(4); let b = a;
             s.put(own a); let c = share b; return c.v[1];",
        ];
        for body in bodies {
            assert_given_already(body);
        }
    }

    #[test]
    fn test_two_gifts_of_two_objects_are_accepted() {
        assert_accepted("let a = new Node(4); let b = new Node(4); return eat_two(own a, own b);");
    }

    /// A gift of one object leaves every name of another object readable.
    #[test]
    fn test_gift_of_one_object_leaves_a_name_of_another_readable() {
        assert_accepted("let a = new Node(4); let b = new Node(4); eat(own b); return a.v[1];");
    }

    /// An alias read after its object was given away is a read of a released name.
    #[test]
    fn test_read_through_a_name_after_its_alias_was_given_away_is_refused() {
        let source = in_main("let a = new Node(4); let b = a; eat(own b); return a.v[1];");
        assert!(!accepts(&source), "the object went to `eat`");
    }

    /// A holder that took the object keeps it readable through its own name.
    #[test]
    fn test_gift_into_an_owner_leaves_the_owner_readable() {
        assert_accepted("let a = new Node(4); let h = wrap(own a); return eat_holder(own h);");
    }

    /// The object handed to the holder is not read through the name it left.
    #[test]
    fn test_read_through_a_name_given_into_an_owner_is_refused() {
        let source = in_main("let a = new Node(4); let h = wrap(own a); return a.v[1];");
        assert!(!accepts(&source), "the object went into `h`");
    }
}
