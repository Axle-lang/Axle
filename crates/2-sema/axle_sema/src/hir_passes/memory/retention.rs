//! Stamp `HirFunction::receiver_retention` — what each constructor does with
//! the object it builds.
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
//! Entry: the lowered program. Exit: every readable constructor stamped; every
//! other function keeps [`Retention::Unread`].

use axle_hir::HirProgram;
use axle_hir_facts::ownership::param::receiver::ReceiverWalk;

use axle_sema_kernel::ownership::decide::{KeptAt, Retention};

/// Stamp the receiver retention of every constructor the walk can read.
pub(crate) fn run(program: &mut HirProgram) {
    let walk = ReceiverWalk::of(program);
    let verdicts: Vec<_> = match walk.solve() {
        Ok(table) => table
            .iter()
            .map(|(ctor, verdict)| (*ctor, verdict))
            .collect(),
        Err(_unconverged) => walk
            .constructors()
            .map(|ctor| {
                let kept = Retention::Kept {
                    at: KeptAt::Unmodelled,
                };
                (ctor, kept)
            })
            .collect(),
    };
    for (ctor, verdict) in verdicts {
        if let Some(f) = program.functions.get_mut(ctor.0 as usize) {
            f.set_receiver_retention(verdict);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::naming::ctor_of;

    use crate::tests::analyze_code;

    use super::*;

    /// The stamp on the constructor of `class`. The constructor must exist, so a
    /// renamed class cannot turn a refusal into a vacuous pass.
    fn retention_of(program: &HirProgram, class: &str) -> Retention {
        let name = ctor_of(class);
        program
            .functions
            .iter()
            .find(|f| f.is_constructor() && f.name == name)
            .expect("the fixture declares the constructor")
            .receiver_retention
    }

    const FIELD_ONLY: &str = "\
class Gauge {
    pub level : i32;
    constructor(level : i32) { self.level = level; }
}
fn main() : i32 { let g = new Gauge(1); return g.level; }
";

    /// A constructor that only writes its own fields keeps nothing.
    #[test]
    fn test_retention_field_writes_only_contained() {
        let program = analyze_code(FIELD_ONLY).expect("the fixture compiles");
        assert_eq!(retention_of(&program, "Gauge"), Retention::Contained);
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
        let (program, _refused) = crate::tests::analyze_code_recovering(STORED_IN_AN_ARGUMENT);
        assert_eq!(
            retention_of(&program, "Node"),
            Retention::Kept { at: KeptAt::Field }
        );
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
