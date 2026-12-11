//! A value returned into a tagged `T | null` reaches codegen as that type.
//!
//! A `T | null` over a payload laid out inline is a `{ present, value }` pair.
//! Codegen builds the pair where a `NullableWrap` cast says so and nowhere
//! else, so every return path of such a function has to carry the cast — a
//! bare payload or a bare `null` would be stored over the present flag. The
//! case lowering cannot see is a generic body: `T | null` is only a tagged
//! slot once `T` is known.

use axle_hir_core::ty::{nullable, HirType};

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::analyze_code;

/// The type of every value a function's `return` statements hand back.
#[derive(Default)]
struct ReturnedTypes {
    found: Vec<HirType>,
}

impl HirVisit for ReturnedTypes {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.found.push(value.ty.clone());
        }
        walk_hir_stmt(self, stmt);
    }
}

fn returned_types(function: &HirFunction) -> Vec<HirType> {
    let mut returned = ReturnedTypes::default();
    returned.visit_block(&function.body);
    if let Some(tail) = &function.body.result {
        returned.found.push(tail.ty.clone());
    }
    returned.found
}

/// The functions of `program` that return a tagged nullable and have a body.
fn tagged_nullable_returners(program: &HirProgram) -> Vec<&HirFunction> {
    let tagged_users = program.tagged_nullable_user_ids();
    program
        .functions
        .iter()
        .filter(|f| f.is_source_body())
        .filter(|f| match &f.return_type {
            HirType::Nullable(inner) => nullable::is_tagged(inner, &tagged_users),
            _ => false,
        })
        .collect()
}

/// `ArrayList<i64>::get` returns `null` on a bad index and the element
/// otherwise. Neither is an `i64 | null` as written in the generic body.
#[test]
fn test_return_lift_instantiated_generic_accessor_returns_the_slot_type() {
    let program = analyze_code(
        "use std::collections::ArrayList;
         fn main() : i32 {
             let xs : ArrayList<i64> = new ArrayList<i64>();
             xs.add(5);
             let v : i64 = xs.get(0) ?? 0;
             return v as i32;
         }
",
    )
    .expect("the fixture compiles");

    let returners = tagged_nullable_returners(&program);
    assert!(
        returners.iter().any(|f| f.name.contains("get")),
        "the fixture instantiates an accessor returning `i64 | null`"
    );
    for function in returners {
        for returned in returned_types(function) {
            assert_eq!(
                returned, function.return_type,
                "`{}` hands a value back in a shape its signature does not declare",
                function.name
            );
        }
    }
}

/// The same holds for a function the source wrote against a concrete payload.
#[test]
fn test_return_lift_null_literal_into_a_scalar_nullable_is_wrapped() {
    let program = analyze_code(
        "fn pick(flag : bool, value : i64) : i64 | null {
             if (flag) { return value; }
             return null;
         }
         fn main() : i32 {
             let got : i64 = pick(true, 7) ?? 0;
             return got as i32;
         }
",
    )
    .expect("the fixture compiles");

    let pick = program
        .functions
        .iter()
        .find(|f| f.name == "pick")
        .expect("the fixture declares `pick`");
    let returned = returned_types(pick);
    assert_eq!(returned.len(), 2, "`pick` has two return paths");
    assert!(returned.iter().all(|ty| *ty == pick.return_type));
}
