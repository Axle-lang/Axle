//! Stamp `HirFunction::receiver_retention` — what each constructor does with
//! the object it builds.
//!
//! The walk is `axle_sema_facts`' `ReceiverWalk`, solved by the ownership
//! kernel's greatest fixpoint. It runs before `factory_inline` and
//! `ctor_inline` rewrite any constructor body, so the escape analysis and the
//! allocation lowering, which both read this stamp, read one verdict taken over
//! the body as the author wrote it rather than two taken at two points of the
//! pipeline.
//!
//! The solve always converges: the kernel climbs each verdict, so no walk can
//! keep it moving past its round cap. A refusal would mean the kernel lost that
//! property, and is reported as an internal error rather than read as an answer:
//! taken as "every constructor keeps its receiver", it would heap-allocate every
//! object and release none of them.
//!
//! The raising-path owner, `HirFunction::unwind_owner`, is decided from this
//! retention and from the field plan, which only `drop_insertion` holds, so it
//! is stamped there (`drop_insertion::program::unwind_owners`).
//!
//! Entry: the lowered program. Exit: every constructor carries its retention
//! (`Unread` for one the walk cannot read); every other function keeps the
//! default, `Unread`.

use axle_hir_core::verdict::Retention;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::param::receiver::ReceiverWalk;
use axle_sema_kernel::pass::Changed;
use axle_sema_ownership::decide::Unconverged;

use crate::{error, SemanticError};

/// Stamp every constructor's receiver retention; one the walk cannot read is
/// [`Retention::Unread`](axle_sema_ownership::decide::Retention::Unread).
///
/// A refused solve stamps nothing and reports an internal error at the first
/// constructor (the program start when there is none), so the program is
/// rejected before any reader trusts a default.
pub(crate) fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) -> Changed {
    let retentions = match ReceiverWalk::of(program).solve() {
        Ok(retentions) => retentions,
        Err(Unconverged { rounds }) => {
            let at = program
                .functions
                .iter()
                .find(|f| f.is_constructor())
                .map_or_else(error::program_start_span, |constructor| constructor.span);
            errors.push(SemanticError::retention_unconverged(rounds, at));
            return Changed::No;
        }
    };
    for f in program.functions.iter_mut().filter(|f| f.is_constructor()) {
        let receiver = retentions.get(&f.id);
        note_kept(f, receiver);
        f.set_receiver_retention(receiver);
    }
    Changed::Yes
}

/// File that nothing may free the object `constructor` builds on its word
/// alone, which is also why its block leaks when the constructor raises.
fn note_kept(constructor: &HirFunction, receiver: Retention) {
    let (blocker, fate) = match receiver {
        Retention::Contained => return,
        Retention::Kept { .. } => (Blocker::ConstructorParksReceiver, "outlives the call"),
        Retention::Unread => (Blocker::ConstructorUnread, "is not followed past the call"),
    };
    record(|| Decision {
        pass: "retention",
        function: Some(constructor.id),
        node: None,
        subject: Subject::InputFlow,
        outcome: Outcome::Declined(blocker),
        detail: format!("what `{}` builds {fate}", constructor.name),
    });
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming::ctor_of;
    use axle_hir_core::verdict::{KeptAt, LeakReason, Retention, UnwindOwner};

    use axle_hir::program::HirFunction;

    use crate::tests::{analyze_code, analyze_code_recovering, SELF_CALLING_TABLE};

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

    /// The fixtures park the receiver on purpose and may earn ownership
    /// diagnostics, but never the pass's own refusal: that would leave the
    /// stamps below as defaults read as answers.
    fn assert_no_internal_refusal(refused: &[SemanticError]) {
        let internal: Vec<&str> = refused
            .iter()
            .map(|error| error.message.as_str())
            .filter(|message| message.starts_with("internal:"))
            .collect();
        assert!(internal.is_empty(), "{internal:?}");
    }

    /// The retention stamp on the constructor of `class`.
    fn retention_of(program: &HirProgram, class: &str) -> Retention {
        ctor_of_class(program, class).receiver_retention
    }

    const FIELD_ONLY: &str = "\
class Gauge {
    pub level : i32;
    Gauge(level : i32) { self.level = level; }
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
class Registry {
    pub last : Node;
}
class Node {
    pub tag : i32;
    Node(mut reg : Registry) { self.tag = 1; park(mut reg, self); }
}
@inline(never)
fn park(mut reg : Registry, n : Node) : void { reg.last = n; }
class Gauge {
    pub level : i32;
    Gauge(level : i32) { self.level = level; }
}
fn main() : i32 { let g = new Gauge(1); return g.level; }
";

    /// A constructor that hands `self` to a callee parking it keeps it there,
    /// and an unrelated constructor of the same program stays contained.
    #[test]
    fn test_retention_self_passed_to_a_parking_call_kept_at_callee() {
        let (program, refused) = analyze_code_recovering(ESCAPES_THROUGH_A_CALL);
        assert_no_internal_refusal(&refused);
        assert_eq!(
            retention_of(&program, "Node"),
            Retention::Kept { at: KeptAt::Callee }
        );
        assert_eq!(retention_of(&program, "Gauge"), Retention::Contained);
    }

    /// A constructor that calls a method of its own, which only writes the
    /// receiver's fields, keeps no copy of it: the call lends `self`.
    #[test]
    fn test_retention_ctor_calling_its_own_method_contained() {
        let program = analyze_code(&format!(
            "{SELF_CALLING_TABLE}fn main() : i32 {{ let t = new Table(4); return t.at(1) - 1; }}"
        ))
        .expect("the fixture compiles");
        assert_eq!(retention_of(&program, "Table"), Retention::Contained);
    }

    const RESULT_NAMES_THE_RECEIVER: &str = "\
class Node {
    pub tag : i32;
    Node() { self.tag = 1; var me = self.me(); me.tag = 2; }
    fn me(self) : Node { return self; }
}
fn main() : i32 { let n = new Node(); return n.tag - 2; }
";

    /// A callee that keeps nothing but returns its receiver hands the caller a
    /// copy of `self` through the result, so the call is not a lending.
    #[test]
    fn test_retention_ctor_call_whose_result_names_self_kept_at_callee() {
        let program = analyze_code(RESULT_NAMES_THE_RECEIVER).expect("the fixture compiles");
        assert_eq!(
            retention_of(&program, "Node"),
            Retention::Kept { at: KeptAt::Callee }
        );
    }

    const FIELD_METHOD_RETURNS_A_STRING: &str = "\
struct Spot {
    pub dir : string = \"\";
    pub fn root(self) : string {
        if (self.dir.byteLength > 0) { return self.dir; }
        return \"fallback\";
    }
}
class Boot {
    pub spot : Spot;
    pub problem : string = \"\";
    Boot(dir : string) {
        self.spot = Spot { dir: dir };
        let r : string = self.spot.root();
        self.problem = r;
    }
}
fn main() : i32 { let b = new Boot(\"x\"); return b.problem.byteLength as i32 - 1; }
";

    /// A struct method called on a field of the receiver is handed an address
    /// inside the object; one that keeps nothing and returns a `string` hands
    /// back a buffer, never that address, so the call lends the receiver.
    #[test]
    fn test_retention_ctor_calling_a_field_method_returning_a_string_contained() {
        let program = analyze_code(FIELD_METHOD_RETURNS_A_STRING).expect("the fixture compiles");
        assert_eq!(retention_of(&program, "Boot"), Retention::Contained);
    }

    const FIELD_METHOD_RETURNS_AN_ADDRESS: &str = "\
struct Spot {
    pub n : i32 = 0;
    pub fn at(mut self) : ptr<i32> {
        unsafe { return (&self.n) as ptr<i32>; }
    }
}
class Boot {
    pub spot : Spot;
    Boot() {
        self.spot = Spot { n: 1 };
        let p : ptr<i32> = self.spot.at();
    }
}
fn main() : i32 { let b = new Boot(); return b.spot.n - 1; }
";

    /// The same call whose value is a pointer into the struct carries the
    /// receiver's address out of the constructor.
    #[test]
    fn test_retention_ctor_calling_a_field_method_returning_a_pointer_into_it_kept() {
        let program = analyze_code(FIELD_METHOD_RETURNS_AN_ADDRESS).expect("the fixture compiles");
        assert!(matches!(
            retention_of(&program, "Boot"),
            Retention::Kept { .. }
        ));
    }

    const FIELD_METHOD_STORES_ITS_RECEIVER: &str = "\
struct Spot {
    pub dir : string = \"\";
    pub fn park(self, mut reg : Registry) : string {
        reg.last = self;
        return \"parked\";
    }
}
class Registry {
    pub last : Spot;
    Registry() { self.last = Spot { dir: \"\" }; }
}
class Boot {
    pub spot : Spot;
    pub problem : string = \"\";
    Boot(mut reg : Registry) {
        self.spot = Spot { dir: \"x\" };
        let r : string = self.spot.park(mut reg);
        self.problem = r;
    }
}
fn main() : i32 { return 0; }
";

    /// A struct method that stores its receiver is a holder: a `string` value
    /// does not make that call a lending.
    ///
    /// The copy stored is a struct value and carries no address of the object;
    /// the verdict stays kept because the holders half is not weakened for it.
    #[test]
    fn test_retention_ctor_calling_a_field_method_that_stores_its_receiver_kept() {
        let program = analyze_code(FIELD_METHOD_STORES_ITS_RECEIVER).expect("the fixture compiles");
        assert!(matches!(
            retention_of(&program, "Boot"),
            Retention::Kept { .. }
        ));
    }

    const STORED_IN_AN_ARGUMENT: &str = "\
class Registry {
    pub last : Node;
}
class Node {
    pub tag : i32;
    Node(mut reg : Registry) { self.tag = 1; reg.last = self; }
}
fn main() : i32 { return 0; }
";

    /// A constructor that parks `self` in a field of an argument keeps it there.
    #[test]
    fn test_retention_ctor_stores_self_in_arg_field_kept_at_field() {
        let (program, refused) = analyze_code_recovering(STORED_IN_AN_ARGUMENT);
        assert_no_internal_refusal(&refused);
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
    Base(a : i32) { self.a = a; }
}
class Derived extends Base {
    Derived(a : i32) { super(a); }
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
class Registry {
    pub last : Base;
}
class Base {
    pub a : i32;
    Base(mut reg : Registry) { self.a = 1; park(mut reg, self); }
}
@inline(never)
fn park(mut reg : Registry, b : Base) : void { reg.last = b; }
class Derived extends Base {
    Derived(mut reg : Registry) { super(mut reg); }
}
fn main() : i32 { return 0; }
";

    /// `super(…)` into a constructor that keeps the receiver keeps it too: the
    /// verdict follows the chain, not the spelling of the derived body.
    #[test]
    fn test_retention_super_into_a_keeper_kept() {
        let (program, refused) = analyze_code_recovering(SUPER_INTO_A_KEEPER);
        assert_no_internal_refusal(&refused);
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
