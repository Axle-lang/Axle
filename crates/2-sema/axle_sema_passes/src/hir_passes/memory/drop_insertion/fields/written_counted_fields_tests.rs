//! Guards for the counts a raising constructor gives back: the fields that hold a `Shared`
//! or a `Weak`, read from source programs through the whole front end.
//!
//! The count a field holds is its own, whoever else names the object. So the release is owed
//! where the store dominates the raise, and a shared object is no reason to withhold it.

use axle_hir_core::naming::ctor_of;
use axle_hir_core::verdict::{FieldSlot, LeakReason, UnwindOwner};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_ownership::decide::FieldOwner;

use super::written_fields::WrittenFields;

use crate::tests::analyze_code_uninlined;

const PRELUDE: &str = "
exception Boom {
    pub(file) message : string;
    Boom(m : string) { self.message = m; }
}
class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
}
fn raise_if(fail : bool) ! Boom {
    if (fail) { throw Boom(\"x\"); }
}
class Registry {
    pub last : Holder | null;
    Registry() { self.last = null; }
}
fn park(mut reg : Registry, n : Holder) { reg.last = n; }
fn main() : i32 { return 0; }
";

/// The constructor of `Holder`, once `declarations` went through sema.
struct HolderConstructor {
    program: HirProgram,
}

impl HolderConstructor {
    fn of(declarations: &str) -> Self {
        let program = analyze_code_uninlined(&format!("{PRELUDE}\n{declarations}"));
        Self { program }
    }

    fn function(&self) -> &HirFunction {
        let name = ctor_of("Holder");
        let mut functions = self.program.functions.iter();
        functions
            .find(|f| f.is_constructor() && f.name == name)
            .expect("the fixture declares the constructor")
    }

    /// The fields its raising paths owe a release for.
    fn owed_slots(&self) -> Vec<FieldSlot> {
        match &self.function().unwind_owner {
            Some(UnwindOwner::Allocation { fields }) => fields.clone(),
            Some(UnwindOwner::Leaked { .. }) | None => Vec::new(),
        }
    }

    /// [`Self::owed_slots`], by place in the layout.
    fn owed(&self) -> Vec<u32> {
        let slots = self.owed_slots().into_iter();
        slots.map(|slot| slot.index.into()).collect()
    }

    /// The fields its body gives the count of back, one per release.
    fn given_back(&self) -> Vec<u32> {
        let mut counts = GivenBackCounts::default();
        counts.visit_block(&self.function().body);
        counts.fields
    }
}

/// The releases of a count held by a field of `self`.
#[derive(Default)]
struct GivenBackCounts {
    fields: Vec<u32>,
}

impl HirVisit for GivenBackCounts {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::RefcountDec { inner, .. } = &expr.kind {
            if let HirExprKind::Field(field) = &inner.kind {
                self.fields.push(field.index.into());
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// A `Shared` the constructor was given, lent or made: the field holds a count in each case.
#[test]
fn test_written_count_given_back_wherever_the_object_came_from() {
    let stores = [
        ("own given : Shared<Node>, ", "given"),
        ("lent : Shared<Node>, ", "lent"),
        ("", "share new Node(1)"),
    ];
    for (parameter, stored) in stores {
        let ctor = HolderConstructor::of(&format!(
            "
class Holder {{
    pub held : Shared<Node>;
    Holder({parameter}fail : bool) ! Boom {{
        self.held = {stored};
        if (fail) {{ throw Boom(\"x\"); }}
    }}
}}"
        ));
        assert_eq!(ctor.owed(), vec![0], "`self.held = {stored}`");
        assert_eq!(ctor.given_back(), vec![0], "`self.held = {stored}`");
    }
}

/// A handle that may be null, and a weak one, hold a count like any other.
#[test]
fn test_written_count_of_a_nullable_and_of_a_weak_handle_given_back() {
    for (declared, given) in [
        ("Shared<Node> | null", "Shared<Node> | null"),
        ("Weak<Node>", "Weak<Node>"),
    ] {
        let ctor = HolderConstructor::of(&format!(
            "
class Holder {{
    pub held : {declared};
    Holder(own given : {given}, fail : bool) ! Boom {{
        self.held = given;
        raise_if(fail);
    }}
}}"
        ));
        assert_eq!(ctor.owed(), vec![0], "a field of type `{declared}`");
    }
}

/// A raise before the store reads a slot nothing wrote.
#[test]
fn test_written_count_kept_at_a_raise_before_its_store() {
    let ctor = HolderConstructor::of(
        "
class Holder {
    pub held : Shared<Node>;
    Holder(fail : bool) ! Boom {
        if (fail) { throw Boom(\"x\"); }
        self.held = share new Node(1);
    }
}",
    );
    assert_eq!(ctor.given_back(), Vec::<u32>::new());
}

/// Two fields hold the same object, and the raise is between the two stores: one count is
/// given back, for the one field written.
#[test]
fn test_written_count_of_one_object_in_two_fields_given_back_per_field() {
    let ctor = HolderConstructor::of(
        "
class Holder {
    pub first : Shared<Node>;
    pub second : Shared<Node>;
    Holder(node : Shared<Node>, fail : bool) ! Boom {
        self.first = node;
        if (fail) { throw Boom(\"x\"); }
        self.second = node;
    }
}",
    );
    assert_eq!(ctor.owed(), vec![0, 1]);
    assert_eq!(ctor.given_back(), vec![0]);
}

/// A store in a branch does not dominate the raise: the count is a declared leak.
#[test]
fn test_written_count_in_a_branch_is_filed_as_written_off_spine() {
    let ctor = HolderConstructor::of(
        "
class Holder {
    pub held : Shared<Node>;
    Holder(fail : bool) ! Boom {
        if (fail) {
            self.held = share new Node(1);
        } else {
            self.held = share new Node(2);
        }
        raise_if(fail);
    }
}",
    );
    let owed = ctor.owed_slots();
    let mut written = WrittenFields::of(ctor.function());
    assert_eq!(written.close(), Vec::new(), "nothing on the list is owed");
    let off_spine = FieldOwner::Leaked {
        reason: LeakReason::FieldWrittenOffSpine,
    };
    let filed: Vec<_> = owed.iter().map(|slot| written.verdict(*slot)).collect();
    assert_eq!(filed, vec![Some(off_spine)]);
}

/// A constructor that parks `self` leaves the field to the holder, which reads it later.
#[test]
fn test_written_count_of_a_parked_receiver_is_kept() {
    let ctor = HolderConstructor::of(
        "
class Holder {
    pub held : Shared<Node>;
    Holder(mut reg : Registry, fail : bool) ! Boom {
        self.held = share new Node(1);
        park(mut reg, self);
        if (fail) { throw Boom(\"x\"); }
    }
}",
    );
    assert_eq!(ctor.owed(), Vec::<u32>::new());
    assert_eq!(ctor.given_back(), Vec::<u32>::new());
}

/// An object, a count and a number in one class: the two that own something are owed, in
/// declaration order.
#[test]
fn test_written_count_owed_beside_an_owned_object() {
    let ctor = HolderConstructor::of(
        "
class Holder {
    pub held : Shared<Node>;
    pub count : i32;
    pub node : Node;
    Holder(fail : bool) ! Boom {
        self.count = 3;
        self.node = new Node(1);
        self.held = share new Node(2);
        if (fail) { throw Boom(\"x\"); }
    }
}",
    );
    assert_eq!(ctor.owed(), vec![0, 2]);
}
