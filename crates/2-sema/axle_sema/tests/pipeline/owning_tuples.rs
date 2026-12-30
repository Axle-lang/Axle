//! A tuple that owns something is compiled as a struct, and one that owns nothing
//! is left as written.

use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::stmt::HirStmtKind;
use axle_hir_core::ty::HirType;

use super::{analyze_code, count_stmts, user_fn};

const NODE: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    drop() { println(\"drop ${self.v}\"); }
}";

/// `body` as `fn job(n : i32) : i32`, after [`NODE`] and `declarations`.
fn job(declarations: &str, body: &str) -> HirProgram {
    let source = format!("{NODE}\n{declarations}\nfn job(n : i32) : i32 {{ {body} }}\nfn main() : i32 {{ return job(1); }}");
    analyze_code(&source).unwrap_or_else(|errors| panic!("`{body}`: {errors:?}"))
}

/// The names of the structs that stand for a tuple, in declaration order.
fn tuple_structs(program: &HirProgram) -> Vec<&str> {
    program
        .types
        .iter()
        .filter(|(id, _)| program.tuple_structs.contains(id))
        .map(|(_, definition)| definition.name())
        .collect()
}

fn releases_in_job(program: &HirProgram) -> usize {
    count_stmts(program, "job", |kind| {
        matches!(
            kind,
            HirStmtKind::DropOwnedObject { .. }
                | HirStmtKind::FreeArray { .. }
                | HirStmtKind::StackDtor { .. }
        )
    })
}

#[test]
fn test_owning_tuple_becomes_a_struct_named_as_it_is_written() {
    let program = job("", "let t = (new Node(n), 4); return t.0.v + t.1;");
    assert_eq!(tuple_structs(&program), ["(Node, i32)"]);
}

#[test]
fn test_owning_tuple_of_plain_values_is_left_as_written() {
    let program = job("", "let t = (n, 2.5, true); return t.0;");
    assert!(program.tuple_structs.is_empty());
    let job = user_fn(&program, "job");
    assert!(job.locals.iter().any(|l| matches!(l.ty, HirType::Tuple(_))));
}

/// Two tuples of one type must stay of one type: the result of a call and the
/// name that receives it.
#[test]
fn test_owning_tuple_of_one_shape_is_one_struct() {
    let program = job(
        "fn pair(n : i32) : (node : Node, k : i32) { return (new Node(n), 4); }",
        "let t = pair(n); let u = (new Node(n), 5); return t.node.v + u.1;",
    );
    assert_eq!(tuple_structs(&program).len(), 1);
}

/// The nested tuple is declared first, so the field that holds it names a struct.
#[test]
fn test_owning_tuple_in_a_tuple_leaves_no_tuple_behind() {
    let program = job("", "let t = ((new Node(n), 1), n); return (t.0).0.v;");
    assert_eq!(tuple_structs(&program).len(), 2);
    for (id, definition) in &program.types {
        if let (true, HirTypeDef::Struct { fields, .. }) =
            (program.tuple_structs.contains(id), definition)
        {
            assert!(fields.iter().all(|f| !matches!(f.ty, HirType::Tuple(_))));
        }
    }
}

#[test]
fn test_owning_tuple_releases_its_object_once_wherever_it_comes_from() {
    let declarations = "
        fn pair(n : i32) : (Node, i32) { return (new Node(n), 4); }
        fn later(n : i32) : (Node, i32) { sleep(1); return (new Node(n), 4); }";
    let bodies = [
        "let t = (new Node(n), 4); return t.0.v;",
        "let t = pair(n); return t.0.v;",
        "let (a, b) = pair(n); return a.v + b;",
        "let t = await spawn later(n); return t.0.v;",
        "let k = new Node(n); let t = (k, 4); return t.0.v + k.v;",
    ];
    for body in bodies {
        assert_eq!(releases_in_job(&job(declarations, body)), 1, "`{body}`");
    }
}

/// A trait cannot be written as the type of a field, and a tuple that holds one
/// writes no field: it compiles, and only its other parts are released.
#[test]
fn test_owning_tuple_holding_a_trait_is_not_refused_as_a_field() {
    let declarations = "
        trait Named { fn name(self) : i32; }
        class Horn : Named { Horn() {} pub fn name(self) : i32 { return 1; } }
        fn made() : Named { return new Horn(); }";
    let program = job(
        declarations,
        "let t = (made(), new Node(n)); return t.0.name() + t.1.v;",
    );
    assert_eq!(tuple_structs(&program), ["(Named, Node)"]);
}

/// A struct that holds an owning tuple owns something, so copying it must be asked
/// for, as it must for a struct that holds the object directly.
#[test]
fn test_struct_holding_an_owning_tuple_is_not_copied_in_silence() {
    let source = format!(
        "{NODE}
         struct Hold {{ pub t : (Node, i32) }}
         fn main() : i32 {{
             let h = Hold {{ t: (new Node(1), 1) }};
             let g = h;
             return g.t.0.v;
         }}"
    );
    let errors = analyze_code(&source).expect_err("the copy makes two owners");
    assert!(
        errors.iter().any(|e| e.to_string().contains("Hold")),
        "{errors:?}"
    );
}
