//! The copies a body or a constructor makes of a string handed to an exception or to a
//! class, asked of programs.
//!
//! A constructor keeps a parameter it stores bare, so a class that stores one copies nothing.
//! An exception constructor that reads its message before storing it copies it once.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use crate::hir_passes::memory::exception_message::ExceptionMessages;
use crate::tests::{analyze_code, user_fn};

const NO_COPY: usize = 0;
const ONE_COPY: usize = 1;

const CLASSES: &str = "exception Base {
    pub(file) message : string;

    Base(m : string) {
        self.message = m;
    }
}
exception Derived extends Base {
    Derived(m : string) {
        super(m);
    }
}
class Keep { pub m : string; Keep(m : string) { self.m = m; } }
class Count { pub n : i64; Count(m : string) { self.n = m.length; } }
";

const LITERAL: &str = "fn literal() : void ! Derived { throw Derived(\"fixed\"); }\n";
const BUILT: &str =
    "fn built(n : i64) : void ! Derived { throw Derived(\"n=\" + n.toString()); }\n";
const NAMED: &str = "fn named(n : i64) : void ! Derived {
    let t : string = \"n=\" + n.toString();
    throw Derived(t);
}
";
const NAMED_TWICE: &str = "fn named_twice(n : i64) : void ! Derived {
    let t : string = \"n=\" + n.toString();
    println(t);
    throw Derived(t);
}
";
const BORROWED: &str = "fn borrowed(s : string) : void ! Derived { throw Derived(s); }\n";
const MAKE: &str = "fn make(s : string) : Keep { return new Keep(s); }\n";
const MEASURE: &str = "fn measure(s : string) : i64 { let c = new Count(s); return c.n; }\n";
const KEEP_LITERAL: &str = "fn keep_literal() : Keep { return new Keep(\"fixed\"); }\n";
const REREAD: &str = "exception Reread {
    pub(file) message : string;

    Reread(m : string) {
        println(m);
        self.message = m;
    }
}
";

/// Counts the `__string_clone` calls of a body.
struct Copies {
    found: usize,
}

impl HirVisit for Copies {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if call.target.is_string_clone() {
                self.found += 1;
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The copies a function makes.
fn copies_of(f: &HirFunction) -> usize {
    let mut copies = Copies { found: 0 };
    walk_hir_function(&mut copies, f);
    copies.found
}

/// The program of `CLASSES` followed by `functions`.
fn program_of(functions: &str) -> HirProgram {
    let source = format!("{CLASSES}{functions}fn main() : i32 {{ return 0; }}\n");
    analyze_code(&source).expect("the fixture analyses")
}

/// The copies the body of `name` makes.
fn copies_in(program: &HirProgram, name: &str) -> usize {
    copies_of(user_fn(program, name))
}

/// The copies the constructor of the exception `exception` makes.
fn copies_in_constructor(program: &HirProgram, exception: &str) -> usize {
    let ctor = ExceptionMessages::constructor_of(program, exception);
    copies_of(program.function(ctor))
}

/// A literal handed to a derived exception is immortal, so it is forwarded bare; a name read
/// again after the throw is copied.
#[test]
fn test_acquire_super_forwards_a_literal_bare() {
    let program = program_of(&format!("{LITERAL}{NAMED_TWICE}"));
    assert_eq!(copies_in(&program, "literal"), NO_COPY);
    assert_eq!(copies_in(&program, "named_twice"), ONE_COPY);
}

/// A concatenation is fresh, so the derived exception takes it over bare; the name read again
/// is copied.
#[test]
fn test_acquire_super_forwards_a_fresh_concatenation_bare() {
    let program = program_of(&format!("{BUILT}{NAMED_TWICE}"));
    assert_eq!(copies_in(&program, "built"), NO_COPY);
    assert_eq!(copies_in(&program, "named_twice"), ONE_COPY);
}

/// A name that dies at the throw hands its buffer over without a copy.
#[test]
fn test_acquire_super_forwards_a_dying_name_bare() {
    let program = program_of(&format!("{NAMED}{NAMED_TWICE}"));
    assert_eq!(copies_in(&program, "named"), NO_COPY);
    assert_eq!(copies_in(&program, "named_twice"), ONE_COPY);
}

/// A class that stores the parameter it is handed keeps it bare, so the caller's string is not
/// copied; an exception that reads its message before storing it copies that message once.
#[test]
fn test_acquire_plain_constructor_stores_a_bound_parameter_bare() {
    let program = program_of(&format!("{MAKE}{REREAD}"));
    assert_eq!(copies_in(&program, "make"), NO_COPY);
    assert_eq!(copies_in_constructor(&program, "Reread"), ONE_COPY);
}

/// A class that only reads the string it is given keeps nothing; the exception that reads
/// then stores does copy.
#[test]
fn test_acquire_constructor_that_only_reads_a_view_copies_nothing() {
    let program = program_of(&format!("{MEASURE}{REREAD}"));
    assert_eq!(copies_in(&program, "measure"), NO_COPY);
    assert_eq!(copies_in_constructor(&program, "Reread"), ONE_COPY);
}

/// A literal given to a keeping class is immortal, so no copy is made; a borrowed buffer given
/// to the derived exception is copied.
#[test]
fn test_acquire_constructor_given_a_literal_copies_nothing() {
    let program = program_of(&format!("{KEEP_LITERAL}{BORROWED}"));
    assert_eq!(copies_in(&program, "keep_literal"), NO_COPY);
    assert_eq!(copies_in(&program, "borrowed"), ONE_COPY);
}

/// A name read again after the throw is still its owner's, so the derived exception takes a copy.
#[test]
fn test_acquire_super_copies_a_name_read_again() {
    let program = program_of(&format!("{NAMED_TWICE}{NAMED}"));
    assert_eq!(copies_in(&program, "named_twice"), ONE_COPY);
    assert_eq!(copies_in(&program, "named"), NO_COPY);
}
