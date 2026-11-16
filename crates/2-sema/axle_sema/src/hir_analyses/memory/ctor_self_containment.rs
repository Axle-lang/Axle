//! Stamp [`HirProgram::self_contained_ctors`] — the constructors whose receiver
//! outlives no construction, so a heap block abandoned by a constructor that
//! raises can be freed without a surviving reference to it.
//!
//! The question is "does a copy of `self` leave the constructor", which the
//! shared capture walk already answers for the `nocapture` stamp: a field, an
//! element, a global, a closure, a launch, a returned or thrown value, or any
//! call argument it cannot clear counts as a copy. This pass reuses that walk
//! and relaxes exactly one position, `super(…)`, because a constructor chain is
//! the shape every exception class has and `nocapture` must keep refusing it
//! (the base constructor writes through the receiver).
//!
//! `super(…)` is cleared only when the base constructor the node names is
//! itself in the set, so the verdict is a greatest fixpoint over the base
//! chain: start from every constructor with a body, and drop one whenever its
//! walk finds the receiver kept, until nothing moves. A call to an unresolved
//! base, a native or body-less constructor, and an `async` body are never
//! members.
//!
//! Which way "conservative" runs: absence costs a leak on the throwing path
//! (the block is not freed), and membership that was wrong would cost a
//! use-after-free, so every unmodelled position excludes. The one reader is the
//! allocation lowering's raising-constructor edge.
//!
//! Entry: the analysed program, after the transforms. Exit: the set replaced.

use std::collections::HashSet;

use axle_hir::{FunctionId, HirFunction, HirProgram, HirSuperCall};

use axle_hir_facts::ownership::param::capture::{captured_params_policy, CapturePolicy};

/// Publish the constructors whose receiver stays inside the construction.
pub(crate) fn run(program: &mut HirProgram) {
    let contained = self_contained_constructors(program);
    program.set_self_contained_ctors(contained);
}

/// The greatest set of constructors none of which keeps its receiver, a
/// `super(…)` into a member counting as keeping nothing.
fn self_contained_constructors(program: &HirProgram) -> HashSet<FunctionId> {
    let mut contained: HashSet<FunctionId> = program
        .functions
        .iter()
        .filter(|f| is_analysable_constructor(f))
        .map(|f| f.id)
        .collect();
    loop {
        let keeping: Vec<FunctionId> = contained
            .iter()
            .copied()
            .filter(|id| {
                program
                    .functions
                    .get(id.0 as usize)
                    .is_none_or(|f| keeps_receiver(f, &contained))
            })
            .collect();
        if keeping.is_empty() {
            return contained;
        }
        for id in keeping {
            contained.remove(&id);
        }
    }
}

/// A constructor with a body this walk can read: a native one runs code the HIR
/// does not show, and an `async` body is a state machine whose receiver is a
/// frame field.
fn is_analysable_constructor(f: &HirFunction) -> bool {
    f.is_constructor() && f.holds_a_body() && !f.is_async && f.async_frame.is_none()
}

/// Whether a copy of `f`'s receiver leaves its body, taking a `super(…)` into a
/// constructor of `contained` as handing the receiver to something that keeps
/// nothing.
fn keeps_receiver(f: &HirFunction, contained: &HashSet<FunctionId>) -> bool {
    let Some(receiver) = f.receiver_param() else {
        return true;
    };
    let base_keeps_nothing =
        |call: &HirSuperCall| call.base_ctor.is_some_and(|base| contained.contains(&base));
    let policy = CapturePolicy {
        super_call_is_read_through: &base_keeps_nothing,
        ..CapturePolicy::default()
    };
    captured_params_policy(&f.body, Some(receiver.0), policy).contains(&receiver.0)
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
        program.self_contained_ctors.contains(&constructor.id)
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
