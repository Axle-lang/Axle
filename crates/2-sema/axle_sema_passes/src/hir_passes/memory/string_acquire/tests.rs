//! What the pass copies, read off the `__string_clone` calls it leaves.

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

use crate::hir_passes::memory::exception_message::ExceptionMessages;
use crate::tests;

/// The fixtures declare `exception`s, whose root class resolves through the
/// stdlib view the plain harness loads.
fn analysed(source: &str) -> HirProgram {
    tests::analyze_code(source).expect("the fixture analyses")
}

/// The copies a body makes of a message source.
const NO_COPY: usize = 0;
const ONE_COPY: usize = 1;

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

impl Copies {
    fn in_function(f: &HirFunction) -> usize {
        let mut copies = Copies { found: 0 };
        walk_hir_function(&mut copies, f);
        copies.found
    }

    fn in_user_fn(program: &HirProgram, name: &str) -> usize {
        Self::in_function(tests::user_fn(program, name))
    }

    fn in_constructor(program: &HirProgram, exception: &str) -> usize {
        let ctor: FunctionId = ExceptionMessages::constructor_of(program, exception);
        Self::in_function(program.function(ctor))
    }
}

const THROWS: &str = "exception Boom {
    pub(file) message : string;

    Boom(m : string) {
        self.message = m;
    }
}
fn borrowed(s : string) : void ! Boom {
    throw Boom(s);
}
fn literal() : void ! Boom {
    throw Boom(\"fixed\");
}
fn built(n : i64) : void ! Boom {
    throw Boom(\"n=\" + n.toString());
}
fn named(n : i64) : void ! Boom {
    let t : string = \"n=\" + n.toString();
    throw Boom(t);
}
fn named_twice(n : i64) : void ! Boom {
    let t : string = \"n=\" + n.toString();
    println(t);
    throw Boom(t);
}
fn main() : i32 { return 0; }
";

/// A source that survives the throw is copied for the exception; a literal,
/// a fresh producer and a dying name are handed to it bare. The control is
/// the name read twice, which is the one name that is not dying.
#[test]
fn test_acquire_copies_only_the_message_source_that_survives() {
    let program = analysed(THROWS);
    let copies = |name: &str| Copies::in_user_fn(&program, name);
    assert_eq!(
        copies("borrowed"),
        ONE_COPY,
        "the caller's buffer is not the exception's"
    );
    assert_eq!(copies("literal"), NO_COPY, "a literal is immortal");
    assert_eq!(copies("built"), NO_COPY, "a concatenation is fresh");
    assert_eq!(
        copies("named"),
        NO_COPY,
        "a name that dies at the throw is handed over"
    );
    assert_eq!(
        copies("named_twice"),
        ONE_COPY,
        "a name read again is not dying"
    );
}

/// The constructor keeps the parameter it hands the field bare, and copies
/// any other value it stores there.
#[test]
fn test_acquire_copies_a_store_that_is_not_the_bound_parameter() {
    let program = analysed(
        "exception Bound {
    pub(file) message : string;

    Bound(m : string) {
        self.message = m;
    }
}
exception Reread {
    pub(file) message : string;

    Reread(m : string) {
        println(m);
        self.message = m;
    }
}
exception Other {
    pub(file) message : string;

    Other(m : string, o : string) {
        self.message = o;
    }
}
fn main() : i32 { return 0; }
",
    );
    assert_eq!(Copies::in_constructor(&program, "Bound"), NO_COPY);
    assert_eq!(
        Copies::in_constructor(&program, "Reread"),
        ONE_COPY,
        "`m` is read twice, so it is no one's to give"
    );
    assert_eq!(
        Copies::in_constructor(&program, "Other"),
        NO_COPY,
        "a lone store of a parameter is bound"
    );
}

/// `super(m)` is a message position when the base stores its parameter, so
/// the derived constructor passes `m` on bare and the site that builds the
/// derived exception makes the one copy.
#[test]
fn test_acquire_copies_once_across_a_super_chain() {
    let program = analysed(
        "exception Base {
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
fn borrowed(s : string) : void ! Derived {
    throw Derived(s);
}
fn main() : i32 { return 0; }
",
    );
    assert_eq!(Copies::in_user_fn(&program, "borrowed"), ONE_COPY);
    assert_eq!(
        Copies::in_constructor(&program, "Derived"),
        NO_COPY,
        "the derived constructor forwards the buffer it was handed"
    );
}

/// An object built from `e.message` outlives `e`, so its base keeps a copy. A base that
/// only reads the text needs none.
#[test]
fn test_acquire_copies_a_view_given_to_the_base_that_keeps_it() {
    let program = analysed(
        "class Kept { pub text : string; Kept(text : string) { self.text = text; } }
class Read { pub size : i64; Read(text : string) { self.size = text.length; } }
class KeptNote extends Kept { KeptNote(e : Exception) { super(e.message); } }
class ReadNote extends Read { ReadNote(e : Exception) { super(e.message); } }
fn main() : i32 { return 0; }
",
    );
    assert_eq!(Copies::in_constructor(&program, "KeptNote"), ONE_COPY);
    assert_eq!(Copies::in_constructor(&program, "ReadNote"), NO_COPY);
}

const VIEWS: &str = "exception Boom {
    pub(file) message : string;

    Boom(m : string) {
        self.message = m;
    }
}
fn returned(e : Boom) : string {
    return e.message;
}
fn measured(e : Boom) : i64 {
    return e.message.length;
}
fn laundered(e : Boom) : string {
    let m : string = e.message;
    return m;
}
fn laundered_twice(e : Boom) : string {
    let m : string = e.message;
    let n : string = m;
    return n;
}
fn looked_at(e : Boom) : i64 {
    let m : string = e.message;
    return m.length;
}
fn chosen(e : Boom, pick : bool) : string {
    return pick ? e.message : \"none\";
}
fn chosen_literal(pick : bool) : string {
    return pick ? \"yes\" : \"none\";
}
fn main() : i32 { return 0; }
";

/// A read of the field is a view that dies with the exception: it is copied
/// where it leaves the handler and left alone where it is only looked at.
#[test]
fn test_acquire_copies_a_message_read_that_outlives_the_exception() {
    let program = analysed(VIEWS);
    assert_eq!(Copies::in_user_fn(&program, "returned"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "measured"), NO_COPY);
}

/// A local initialised from a view is a view: returning it leaks the
/// exception's buffer unless it is copied, however many locals it passed
/// through. The control is the same local only measured.
#[test]
fn test_acquire_copies_a_view_laundered_through_a_local() {
    let program = analysed(VIEWS);
    assert_eq!(Copies::in_user_fn(&program, "laundered"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "laundered_twice"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "looked_at"), NO_COPY);
}

/// A view inside a branch of the returned value is copied; a branch of
/// literals is not.
#[test]
fn test_acquire_copies_a_view_in_a_branch_of_the_returned_value() {
    let program = analysed(VIEWS);
    assert_eq!(Copies::in_user_fn(&program, "chosen"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "chosen_literal"), NO_COPY);
}

const ESCAPING_VIEWS: &str = "exception Boom {
    pub(file) message : string;

    Boom(m : string) {
        self.message = m;
    }
}
fn in_nullable(e : Boom) : string | null {
    let view : string | null = e.message;
    return view;
}
fn nullable_control(e : Boom) : string | null {
    let view : string | null = e.message.length > 0 ? \"yes\" : \"no\";
    return view;
}
fn through_guard(e : Boom) : string | null {
    return e?.message;
}
fn guard_control(e : Boom) : string {
    return e.message.length > 0 ? \"yes\" : \"no\";
}
fn main() : i32 { return 0; }
";

/// A view bound to a `string | null` is the view under another name: the
/// nullable local leaves with a copy, where a `string` local does.
///
/// The control reads the same field and builds its nullable from literals, so
/// it must leave with none.
#[test]
fn test_acquire_copies_a_view_bound_to_a_nullable() {
    let program = analysed(ESCAPING_VIEWS);
    assert_eq!(Copies::in_user_fn(&program, "in_nullable"), ONE_COPY);
    assert_eq!(
        Copies::in_user_fn(&program, "nullable_control"),
        NO_COPY,
        "a nullable built from literals names no buffer"
    );
}

/// `e?.message` is the same view as `e.message`, and leaves with a copy. The
/// control reads the field only to measure it.
#[test]
fn test_acquire_copies_a_view_read_through_safe_navigation() {
    let program = analysed(ESCAPING_VIEWS);
    assert_eq!(Copies::in_user_fn(&program, "through_guard"), ONE_COPY);
    assert_eq!(
        Copies::in_user_fn(&program, "guard_control"),
        NO_COPY,
        "a measured read leaves nothing"
    );
}

/// Running the pass over a program it already rewrote copies nothing again.
#[test]
fn test_acquire_does_not_copy_a_copy() {
    let mut program = analysed(THROWS);
    let before = Copies::in_user_fn(&program, "borrowed");
    crate::hir_passes::string_acquire::run(&mut program);
    assert_eq!(Copies::in_user_fn(&program, "borrowed"), before);
}

const RETURNED_ELEMENTS: &str = "fn from_owned(own words : string[]) : string {
    return words[0];
}
fn from_local() : string {
    let words : string[] = [\"ab\", \"cd\"];
    return words[1];
}
fn from_borrowed(words : string[]) : string {
    return words[0];
}
fn main() : i32 { return 0; }
";

/// A `string` slot returned out of an array the frame releases leaves as a
/// copy, so the array can be released whole; one read out of a borrowed
/// array is the caller's storage and is handed out as it is.
#[test]
fn test_acquire_copies_a_string_returned_out_of_an_owned_array_only() {
    let program = analysed(RETURNED_ELEMENTS);
    assert_eq!(Copies::in_user_fn(&program, "from_owned"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "from_local"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "from_borrowed"), NO_COPY);
}

const RETURNED_THROUGH_ALIASES: &str = "fn from_local_alias() : string {
    let words : string[] = [\"ab\", \"cd\"];
    let w : string[] = words;
    return w[0];
}
fn from_alias_chain() : string {
    let words : string[] = [\"ab\", \"cd\"];
    let w : string[] = words;
    let v : string[] = w;
    return v[1];
}
fn from_owned_alias(own words : string[]) : string {
    let w : string[] = words;
    return w[0];
}
fn from_borrowed_alias(words : string[]) : string {
    let w : string[] = words;
    return w[0];
}
fn main() : i32 { return 0; }
";

/// A second name on an array the frame releases reads the same slots, so a
/// `string` returned through it leaves as a copy too, however many names it
/// passed through. The control names a borrowed array, whose slots are the
/// caller's.
#[test]
fn test_acquire_copies_a_string_returned_through_an_alias_of_an_owned_array() {
    let program = analysed(RETURNED_THROUGH_ALIASES);
    assert_eq!(Copies::in_user_fn(&program, "from_local_alias"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "from_alias_chain"), ONE_COPY);
    assert_eq!(Copies::in_user_fn(&program, "from_owned_alias"), ONE_COPY);
    assert_eq!(
        Copies::in_user_fn(&program, "from_borrowed_alias"),
        NO_COPY,
        "a name on the caller's array reads the caller's storage"
    );
}
