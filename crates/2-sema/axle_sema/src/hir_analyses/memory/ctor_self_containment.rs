//! Stamp [`HirProgram::ownership_proofs.self_contained_ctors`] — the constructors whose receiver
//! outlives no construction, so a heap block abandoned by a constructor that
//! raises can be freed without a surviving reference to it.
//!
//! The proof is `axle_hir_facts`' `SelfContainedConstructors`, the one engine
//! the escape analysis reads as well: the stamp only publishes it for the
//! allocation lowering's raising-constructor edge, which frees an abandoned block
//! on this proof alone. Absence there costs a leak on the throwing path.
//!
//! Entry: the analysed program, after the transforms. Exit: the set replaced.

use axle_hir::HirProgram;

use axle_hir_facts::ownership::param::self_contained::SelfContainedConstructors;

/// Publish the constructors whose receiver stays inside the construction.
pub(crate) fn run(program: &mut HirProgram) {
    let contained = SelfContainedConstructors::of(program).into_contained();
    program.set_self_contained_ctors(contained);
}

#[cfg(test)]
mod tests {
    use axle_hir::naming::ctor_of;

    use crate::tests::analyze_code;

    use super::*;

    /// Whether the constructor of `class` is in the published set. The
    /// constructor must exist, so a renamed class cannot turn a refusal into a
    /// vacuous pass.
    fn is_contained(program: &HirProgram, class: &str) -> bool {
        let name = ctor_of(class);
        let constructor = program
            .functions
            .iter()
            .find(|f| f.is_constructor() && f.name == name)
            .expect("the fixture declares the constructor");
        program
            .ownership_proofs
            .self_contained_ctors
            .contains(&constructor.id)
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
    fn test_ctor_self_containment_field_writes_only_is_a_member() {
        let program = analyze_code(FIELD_ONLY).expect("the fixture compiles");
        assert!(is_contained(&program, "Gauge"));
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

    /// A constructor that hands `self` to a call keeps it as far as the proof
    /// can tell, and an unrelated constructor of the same program stays a member.
    #[test]
    fn test_ctor_self_containment_self_passed_to_a_call_is_not_a_member() {
        let program = analyze_code(ESCAPES_THROUGH_A_CALL).expect("the fixture compiles");
        assert!(!is_contained(&program, "Node"));
        assert!(is_contained(&program, "Gauge"));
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

    /// `super(…)` into a member keeps the derived constructor a member.
    #[test]
    fn test_ctor_self_containment_super_into_a_member_is_a_member() {
        let program = analyze_code(SUPER_CHAIN).expect("the fixture compiles");
        assert!(is_contained(&program, "Derived"));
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

    /// `super(…)` into a constructor that keeps the receiver is refused too: the
    /// verdict follows the chain, not the spelling of the derived body.
    #[test]
    fn test_ctor_self_containment_super_into_a_keeper_is_not_a_member() {
        let program = analyze_code(SUPER_INTO_A_KEEPER).expect("the fixture compiles");
        assert!(!is_contained(&program, "Base"));
        assert!(!is_contained(&program, "Derived"));
    }
}
