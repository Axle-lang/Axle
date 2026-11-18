//! Stamp `HirFunction::receiver_retention` — what each constructor does with
//! the object it builds — and `HirFunction::unwind_owner`, who releases the
//! block an allocation obtained when that constructor raises.
//!
//! The walk is `axle_hir_facts`' `ReceiverWalk`, solved by the ownership
//! kernel's greatest fixpoint. It runs before `factory_inline` and
//! `ctor_inline` rewrite any constructor body, so the escape analysis and the
//! allocation lowering, which both read this stamp, read one verdict taken over
//! the body as the author wrote it rather than two taken at two points of the
//! pipeline.
//!
//! A solve the kernel refuses as unconverged stamps every readable constructor
//! as keeping its receiver: the safe direction for both readers (the object
//! stays off the stack and the arena, and a raising constructor's block leaks
//! instead of being freed under a holder).
//!
//! The raising-path owner is the ownership kernel's `decide_unwind` over the
//! retention, so the release the allocation lowering emits is decided here and
//! transcribed there. Every constructor is asked as one that may raise: nothing
//! this early proves otherwise, and whether the raising path exists at all is
//! the poll codegen emits from `may_throw`.
//!
//! Entry: the lowered program. Exit: every constructor carries its retention
//! (`Unread` for one the walk cannot read) and its raising-path owner; every
//! other function keeps the defaults, `Unread` and no owner.

use std::collections::HashSet;

use axle_hir::{FunctionId, HirProgram};
use axle_hir_facts::ownership::param::receiver::ReceiverWalk;

use axle_sema_kernel::ownership::decide::{
    decide_unwind, ConstructorRaising, KeptAt, Retention, RetentionTable,
};

/// What an unconverged solve leaves on every readable constructor: kept, the
/// direction neither reader can be hurt by.
const UNCONVERGED: Retention = Retention::Kept {
    at: KeptAt::Unmodelled,
};

/// Stamp every constructor's receiver retention and, from it, its raising-path
/// owner.
pub(crate) fn run(program: &mut HirProgram) {
    let retentions = ReceiverRetentions::solve(program);
    for f in program.functions.iter_mut().filter(|f| f.is_constructor()) {
        let receiver = retentions.of(f.id);
        f.set_receiver_retention(receiver);
        f.set_unwind_owner(decide_unwind(&ConstructorRaising::MayRaise {
            receiver,
            sole_fields: Vec::new(),
        }));
    }
}

/// The receiver verdicts of one program, solved or refused.
enum ReceiverRetentions {
    /// The kernel's fixpoint converged.
    Solved(RetentionTable<FunctionId>),
    /// It did not; the constructors it would have answered are kept.
    Unconverged { readable: HashSet<FunctionId> },
}

impl ReceiverRetentions {
    fn solve(program: &HirProgram) -> Self {
        let walk = ReceiverWalk::of(program);
        match walk.solve() {
            Ok(table) => ReceiverRetentions::Solved(table),
            Err(_unconverged) => ReceiverRetentions::Unconverged {
                readable: walk.constructors().collect(),
            },
        }
    }

    /// The verdict for constructor `ctor`; one the walk cannot read is
    /// [`Retention::Unread`] either way.
    fn of(&self, ctor: FunctionId) -> Retention {
        match self {
            ReceiverRetentions::Solved(table) => table.get(&ctor),
            ReceiverRetentions::Unconverged { readable } if readable.contains(&ctor) => UNCONVERGED,
            ReceiverRetentions::Unconverged { .. } => Retention::Unread,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::naming::ctor_of;
    use axle_hir::{HirFunction, LeakReason, UnwindOwner};

    use crate::tests::{analyze_code, analyze_code_recovering};

    use super::*;

    /// The constructor of `class`. It must exist, so a renamed class cannot turn
    /// a refusal into a vacuous pass.
    fn ctor_of_class<'p>(program: &'p HirProgram, class: &str) -> &'p HirFunction {
        let name = ctor_of(class);
        program
            .functions
            .iter()
            .find(|f| f.is_constructor() && f.name == name)
            .expect("the fixture declares the constructor")
    }

    /// The retention stamp on the constructor of `class`.
    fn retention_of(program: &HirProgram, class: &str) -> Retention {
        ctor_of_class(program, class).receiver_retention
    }

    const FIELD_ONLY: &str = "\
class Gauge {
    pub level : i32;
    constructor(level : i32) { self.level = level; }
}
fn main() : i32 { let g = new Gauge(1); return g.level; }
";

    /// A constructor that only writes its own fields keeps nothing, so the
    /// allocation releases the block it abandons by raising.
    #[test]
    fn test_retention_field_writes_only_contained() {
        let program = analyze_code(FIELD_ONLY).expect("the fixture compiles");
        assert_eq!(retention_of(&program, "Gauge"), Retention::Contained);
        assert_eq!(
            ctor_of_class(&program, "Gauge").unwind_owner,
            Some(UnwindOwner::Allocation { fields: Vec::new() })
        );
    }

    const ESCAPES_THROUGH_A_CALL: &str = "\
class Node {
    pub tag : i32;
    constructor() { self.tag = 1; let seen = observe(self); }
}
@inline(never)
fn observe(n : Node) : i32 { return n.tag; }
class Gauge {
    pub level : i32;
    constructor(level : i32) { self.level = level; }
}
fn main() : i32 { let n = new Node(); let g = new Gauge(1); return n.tag + g.level; }
";

    /// A constructor that hands `self` to a call keeps it as far as the walk can
    /// tell, and an unrelated constructor of the same program stays contained.
    #[test]
    fn test_retention_self_passed_to_a_call_kept_at_callee() {
        let program = analyze_code(ESCAPES_THROUGH_A_CALL).expect("the fixture compiles");
        assert_eq!(
            retention_of(&program, "Node"),
            Retention::Kept { at: KeptAt::Callee }
        );
        assert_eq!(retention_of(&program, "Gauge"), Retention::Contained);
    }

    const STORED_IN_AN_ARGUMENT: &str = "\
class Registry {
    pub last : Node;
}
class Node {
    pub tag : i32;
    constructor(mut reg : Registry) { self.tag = 1; reg.last = self; }
}
fn main() : i32 { return 0; }
";

    /// A constructor that parks `self` in a field of an argument keeps it there.
    #[test]
    fn test_retention_ctor_stores_self_in_arg_field_kept_at_field() {
        let (program, _refused) = analyze_code_recovering(STORED_IN_AN_ARGUMENT);
        assert_eq!(
            retention_of(&program, "Node"),
            Retention::Kept { at: KeptAt::Field }
        );
        assert_eq!(
            ctor_of_class(&program, "Node").unwind_owner,
            Some(UnwindOwner::Leaked {
                reason: LeakReason::ReceiverParked
            })
        );
    }

    /// A function that is no constructor owes no raising-path release.
    #[test]
    fn test_retention_non_constructor_has_no_unwind_owner() {
        let program = analyze_code(FIELD_ONLY).expect("the fixture compiles");
        let main = program
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the fixture declares main");
        assert_eq!(main.unwind_owner, None);
    }

    const SUPER_CHAIN: &str = "\
class Base {
    pub a : i32;
    constructor(a : i32) { self.a = a; }
}
class Derived : Base {
    constructor(a : i32) { super(a); }
}
fn main() : i32 { let d = new Derived(2); return d.a; }
";

    /// `super(…)` into a contained base keeps the derived constructor contained.
    #[test]
    fn test_retention_super_into_contained_base_contained() {
        let program = analyze_code(SUPER_CHAIN).expect("the fixture compiles");
        assert_eq!(retention_of(&program, "Derived"), Retention::Contained);
    }

    const SUPER_INTO_A_KEEPER: &str = "\
class Base {
    pub a : i32;
    constructor() { self.a = 1; let seen = observe(self); }
}
@inline(never)
fn observe(b : Base) : i32 { return b.a; }
class Derived : Base {
    constructor() { super(); }
}
fn main() : i32 { let d = new Derived(); return d.a; }
";

    /// `super(…)` into a constructor that keeps the receiver keeps it too: the
    /// verdict follows the chain, not the spelling of the derived body.
    #[test]
    fn test_retention_super_into_a_keeper_kept() {
        let program = analyze_code(SUPER_INTO_A_KEEPER).expect("the fixture compiles");
        assert!(matches!(
            retention_of(&program, "Base"),
            Retention::Kept { .. }
        ));
        assert_eq!(
            retention_of(&program, "Derived"),
            Retention::Kept { at: KeptAt::Callee }
        );
    }
}
