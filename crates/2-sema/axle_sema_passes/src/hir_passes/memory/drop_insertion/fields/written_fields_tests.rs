//! Guards for the field releases a raising constructor files, read from source
//! programs through the whole front end.
//!
//! Each program declares one constructor; the release statements sema leaves in
//! its body are read back as the field they name. Statement lists on raising
//! edges are visited as part of the body, so a release owed only when the
//! constructor raises appears at the `throw` it follows and nowhere on the
//! fall-through.

use axle_hir_core::naming::ctor_of;

use axle_hir_core::verdict::{LeakReason, UnwindOwner};

use axle_hir::expr::HirExprKind;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_ownership::decide::FieldOwner;

use super::written_fields::WrittenFields;

use crate::tests::analyze_code_uninlined;

/// The releases of a field of `self` a body holds, one per statement.
#[derive(Default)]
struct FieldReleases {
    indices: Vec<u32>,
}

impl HirVisit for FieldReleases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let released = match &stmt.kind {
            HirStmtKind::DropOwnedObject { ptr, .. } | HirStmtKind::FreeArray { ptr, .. } => {
                Some(ptr)
            }
            _ => None,
        };
        if let Some(HirExprKind::Field(field)) = released.map(|ptr| &ptr.kind) {
            self.indices.push(field.index.into());
        }
        walk_hir_stmt(self, stmt);
    }
}

fn constructor<'p>(program: &'p HirProgram, class: &str) -> &'p HirFunction {
    let name = ctor_of(class);
    program
        .functions
        .iter()
        .find(|f| f.is_constructor() && f.name == name)
        .expect("the fixture declares the constructor")
}

fn field_releases_in(program: &HirProgram, class: &str) -> Vec<u32> {
    let mut releases = FieldReleases::default();
    releases.visit_block(&constructor(program, class).body);
    releases.indices
}

/// The fields the raising paths of `ctor` owe a release for, by place in the layout.
fn fields_owed_by(ctor: &HirFunction) -> Vec<u32> {
    match &ctor.unwind_owner {
        Some(UnwindOwner::Allocation { fields }) => {
            fields.iter().map(|slot| slot.index.into()).collect()
        }
        other => panic!("the constructor releases its block: {other:?}"),
    }
}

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

fn program_with(holder: &str) -> HirProgram {
    analyze_code_uninlined(&format!("{PRELUDE}\n{holder}"))
}

/// A store that is a statement of the body, then a raise: the field is
/// released at the raise.
#[test]
fn test_written_field_released_at_the_raise_after_its_store() {
    let program = program_with(
        "
class Holder {
    pub a : Node;
    Holder(fail : bool) ! Boom {
        self.a = new Node(1);
        if (fail) { throw Boom(\"x\"); }
    }
}",
    );
    assert_eq!(field_releases_in(&program, "Holder"), vec![0]);
}

/// A raise before the store reads a slot nothing wrote: no release is filed
/// for it.
#[test]
fn test_written_field_not_released_at_a_raise_before_its_store() {
    let program = program_with(
        "
class Holder {
    pub a : Node;
    Holder(fail : bool) ! Boom {
        if (fail) { throw Boom(\"x\"); }
        self.a = new Node(1);
    }
}",
    );
    assert_eq!(field_releases_in(&program, "Holder"), Vec::<u32>::new());
}

/// Two stores around a raise: only the first is released at it.
#[test]
fn test_written_fields_released_only_once_written() {
    let program = program_with(
        "
class Holder {
    pub a : Node;
    pub b : Node;
    Holder(fail : bool) ! Boom {
        self.a = new Node(1);
        if (fail) { throw Boom(\"x\"); }
        self.b = new Node(2);
    }
}",
    );
    assert_eq!(field_releases_in(&program, "Holder"), vec![0]);
}

/// A store nested in a branch does not dominate the raises after it: the field
/// leaks, declared, rather than being released on a path that may not have
/// written it.
#[test]
fn test_written_field_in_a_branch_is_not_released() {
    let program = program_with(
        "
class Holder {
    pub a : Node;
    Holder(fail : bool) ! Boom {
        if (fail) {
            self.a = new Node(1);
            throw Boom(\"x\");
        }
        self.a = new Node(2);
    }
}",
    );
    assert_eq!(field_releases_in(&program, "Holder"), Vec::<u32>::new());
}

/// A field the verdict names but the body writes only inside a branch is a
/// declared leak in the constructor's field table, and is owed nothing more.
#[test]
fn test_written_field_only_in_a_branch_is_filed_as_written_off_spine() {
    let program = program_with(
        "
class Holder {
    pub a : Node;
    Holder(fail : bool) ! Boom {
        if (fail) {
            self.a = new Node(1);
        } else {
            self.a = new Node(2);
        }
        raise_if(fail);
    }
}",
    );
    let ctor = constructor(&program, "Holder");
    let owed = match &ctor.unwind_owner {
        Some(UnwindOwner::Allocation { fields }) => fields.clone(),
        other => panic!("the constructor releases its block: {other:?}"),
    };
    assert!(!owed.is_empty(), "the field is proven sole-held");
    let mut written = WrittenFields::of(ctor);
    assert_eq!(written.close(), Vec::new(), "nothing on the list is owed");
    for index in owed {
        assert_eq!(
            written.verdict(index),
            Some(FieldOwner::Leaked {
                reason: LeakReason::FieldWrittenOffSpine
            })
        );
    }
}

/// A constructor that parks `self` leaves the block, and so every field,
/// reachable from the holder: nothing is released on the raise.
#[test]
fn test_written_field_of_a_parked_receiver_is_not_released() {
    let program = program_with(
        "
class Holder {
    pub a : Node;
    Holder(mut reg : Registry, fail : bool) ! Boom {
        self.a = new Node(1);
        park(mut reg, self);
        if (fail) { throw Boom(\"x\"); }
    }
}",
    );
    let ctor = constructor(&program, "Holder");
    assert!(
        matches!(ctor.unwind_owner, Some(UnwindOwner::Leaked { .. })),
        "the receiver is parked: {:?}",
        ctor.unwind_owner
    );
    assert_eq!(field_releases_in(&program, "Holder"), Vec::<u32>::new());
}

/// The verdict names the field the plan proves sole-held, and a scalar field is
/// not one.
#[test]
fn test_unwind_owner_names_the_owning_fields_only() {
    let program = program_with(
        "
class Holder {
    pub count : i32;
    pub a : Node;
    Holder(fail : bool) ! Boom {
        self.count = 3;
        self.a = new Node(1);
        if (fail) { throw Boom(\"x\"); }
    }
}",
    );
    let ctor = constructor(&program, "Holder");
    assert_eq!(fields_owed_by(ctor), vec![1]);
}

/// A raise after the constructor's last store is the only exit that releases
/// the field, and it does so through the verdict the caller's unwind arm reads:
/// no statement anywhere in the body, fall-through included, releases it.
#[test]
fn test_written_field_not_released_on_the_normal_exit() {
    let program = program_with(
        "
class Holder {
    pub a : Node;
    Holder(fail : bool) ! Boom {
        self.a = new Node(1);
        raise_if(fail);
    }
}",
    );
    let ctor = constructor(&program, "Holder");
    assert_eq!(
        fields_owed_by(ctor),
        vec![0],
        "the raising edge of `raise_if` releases the field"
    );
    assert_eq!(
        field_releases_in(&program, "Holder"),
        Vec::<u32>::new(),
        "the fall-through carries no release of the field"
    );
}

/// A base class that owns one object, and its base constructor.
const BASE: &str = "
class Base {
    pub low : Node;
    Base(own low : Node) { self.low = low; }
}";

/// `super(..)` completes with the fields of the base written, so a raise after it releases
/// them with the ones of the class.
#[test]
fn test_written_field_of_the_base_released_once_super_completed() {
    let program = program_with(&format!(
        "{BASE}
class Holder extends Base {{
    pub high : Node;
    Holder(fail : bool) ! Boom {{
        super(new Node(1));
        self.high = new Node(2);
        if (fail) {{ throw Boom(\"x\"); }}
    }}
}}"
    ));
    assert_eq!(
        fields_owed_by(constructor(&program, "Holder")),
        vec![0, 1],
        "the base's first"
    );
    let mut released = field_releases_in(&program, "Holder");
    released.sort_unstable();
    assert_eq!(released, vec![0, 1]);
}

/// Every level of the hierarchy is built once the nearest `super(..)` returns.
#[test]
fn test_written_field_of_a_base_of_the_base_released_once_super_completed() {
    let program = program_with(&format!(
        "{BASE}
class Middle extends Base {{
    pub mid : Node;
    Middle() {{ super(new Node(1)); self.mid = new Node(2); }}
}}
class Holder extends Middle {{
    Holder(fail : bool) ! Boom {{
        super();
        if (fail) {{ throw Boom(\"x\"); }}
    }}
}}"
    ));
    let mut released = field_releases_in(&program, "Holder");
    released.sort_unstable();
    assert_eq!(released, vec![0, 1]);
}

/// The base constructor raises: it releases what it wrote, and the derived one releases
/// nothing on that edge.
#[test]
fn test_written_field_of_a_base_that_raises_released_by_the_base_alone() {
    let program = program_with(
        "
class Base {
    pub low : Node;
    Base(fail : bool) ! Boom { self.low = new Node(1); if (fail) { throw Boom(\"x\"); } }
}
class Holder extends Base {
    Holder(fail : bool) ! Boom { super(fail); }
}",
    );
    assert_eq!(field_releases_in(&program, "Base"), vec![0]);
    assert_eq!(field_releases_in(&program, "Holder"), Vec::<u32>::new());
}

/// A field of the base stored again by the derived class: the slot holds one object at the
/// raise, and it is released once.
#[test]
fn test_written_field_of_the_base_stored_again_is_released_once() {
    let program = program_with(&format!(
        "{BASE}
class Holder extends Base {{
    Holder(fail : bool) ! Boom {{
        super(new Node(1));
        self.low = new Node(2);
        if (fail) {{ throw Boom(\"x\"); }}
    }}
}}"
    ));
    assert_eq!(field_releases_in(&program, "Holder"), vec![0]);
}
