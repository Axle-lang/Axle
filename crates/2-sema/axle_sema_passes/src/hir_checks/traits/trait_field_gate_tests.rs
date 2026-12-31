//! Which fields E0709 names: the ones an author wrote, and never a frame's.

use crate::tests;

const JOB: &str = "trait Job { fn run(self) : i32; }
class Tick : Job { pub fn run(self) : i32 { return 1; } }
fn eat(own j : Job) : i32 { return j.run(); }
";

/// How many fields of `declarations` the check refuses. It is asked directly: the
/// pipeline runs it on a program with an entry point, which a fixture does not require.
fn refused_fields(declarations: &str) -> usize {
    let program = tests::analyze_code(&format!("{JOB}{declarations}\n"))
        .expect("nothing else refuses the fixture");
    let mut errors = Vec::new();
    super::check(&program, &mut errors);
    errors.len()
}

#[test]
fn test_trait_field_gate_a_field_of_a_class_is_refused_once() {
    let refused = refused_fields(
        "class Desk { job : Job; Desk(own job : Job) { self.job = job; } }
fn main() : i32 { let d = new Desk(new Tick()); return 0; }",
    );
    assert_eq!(refused, 1);
}

/// A parameter, a local, a parameter handed on along one path and a borrowed one:
/// each is a field of the frame.
#[test]
fn test_trait_field_gate_what_a_waiting_function_holds_is_no_field() {
    for function in [
        "fn f(own j : Job) : i32 { sleep(1); return j.run(); }",
        "fn f(own j : Job) : i32 { let k = j; sleep(1); return k.run(); }",
        "fn f(own j : Job) : i32 { let n = j.run(); sleep(1); if (n > 0) { return eat(own j); } return 0; }",
        "fn f(j : Job) : i32 { sleep(1); return j.run(); }",
    ] {
        let refused = refused_fields(&format!(
            "{function}\nfn main() : i32 {{ return await (spawn f(new Tick())); }}"
        ));
        assert_eq!(refused, 0, "{function}");
    }
}

/// A task beside the field neither hides it nor adds one to the list.
#[test]
fn test_trait_field_gate_a_task_beside_a_refused_field_adds_no_refusal() {
    let refused = refused_fields(
        "class Desk { job : Job; Desk(own job : Job) { self.job = job; } }
fn f(own j : Job) : i32 { sleep(1); return j.run(); }
fn main() : i32 { let d = new Desk(new Tick()); return await (spawn f(new Tick())); }",
    );
    assert_eq!(refused, 1);
}
