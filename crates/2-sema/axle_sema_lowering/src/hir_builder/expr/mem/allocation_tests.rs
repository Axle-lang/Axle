//! Unit tests for new/arena/new-array/struct_init lowering.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::types::AxleType;
use axle_ast::NodeId;
use axle_hir::expr::HirExprKind;

use crate::error::ErrorCode;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::allocation::*;

fn sp() -> Span {
    Span::new(0, 1)
}

fn buffer<'a>(target: &'a AxleType, count: &'a Expression) -> ArrayAllocation<'a> {
    ArrayAllocation {
        element_type: target,
        count,
        data_init: DataInit::Zeroed,
    }
}

fn int(v: i128) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

#[test]
fn new_emits_heap_alloc() {
    let mut ctx = LowerCtx::new();
    let point_id = TypeId::new(0);
    ctx.naming.ids.insert_type("Point".into(), point_id);
    let e = new_expr(
        &mut ctx,
        "Point",
        &[int(1), int(2)],
        &[],
        AllocShape::Heap,
        sp(),
    );
    let HirExprKind::HeapAlloc(alloc) = e.kind else {
        panic!("expected HeapAlloc node");
    };
    assert_eq!(alloc.ty, point_id);
    assert_eq!(alloc.args.len(), 2);
    assert!(ctx.errors.is_empty());
}

#[test]
fn new_emits_error_for_unknown_type() {
    let mut ctx = LowerCtx::new();
    let e = new_expr(&mut ctx, "Ghost", &[int(1)], &[], AllocShape::Heap, sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

// An unknown GENERIC type must diagnose, mirroring the non-generic
// `new Ghost(...)` E0014 path; the generic branch must not swallow the
// miss silently.
#[test]
fn test_new_generic_unknown_type_emits_undefined_type() {
    let mut ctx = LowerCtx::new();
    let e = new_expr(
        &mut ctx,
        "Ghost",
        &[int(1)],
        &[AxleType::I32],
        AllocShape::Heap,
        sp(),
    );
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(
        ctx.errors.len(),
        1,
        "new Ghost<i32>() must emit exactly one diagnostic, got {:?}",
        ctx.errors
    );
    assert!(
        ctx.errors[0].code == ErrorCode::E0014,
        "expected E0014 (undefined type), got {:?}",
        ctx.errors
    );
}

fn boxed_class_count(source: &str) -> usize {
    let (program, _errors) = crate::tests::analyze_code_recovering(source);
    program
        .types
        .iter()
        .filter(|(_, def)| {
            matches!(def, axle_hir::program::HirTypeDef::Class { name, .. } if name.starts_with("Box"))
        })
        .count()
}

// A struct's layout is its instantiation, so a generic struct cannot be forwarded
// the type parameters of another generic: the refusal is the proof the helper runs
// the monomorphisation checks.
#[test]
fn test_generic_class_forwarding_its_params_into_a_struct_is_e0001() {
    let (_program, errors) = crate::tests::analyze_code_recovering(
        r#"struct Slot<A, B> { k : A; v : B; }
           class Box<A, B> {
               e : Slot<A, B>[];
               constructor() { self.e = new Slot<A, B>[4]; }
           }
           fn main() : i32 { let b : Box<i64, f64> = new Box<i64, f64>(); return 0; }"#,
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0001),
        "{errors:?}"
    );
}

#[test]
fn test_mutually_naming_generic_classes_are_refused_e0001() {
    let (_program, errors) = crate::tests::analyze_code_recovering(
        r#"class List<T> {
               items : T[];
               constructor(items : T[]) { self.items = items; }
               pub fn iterator(self) : ListIterator<T> { return new ListIterator<T>(self); }
           }
           class ListIterator<T> {
               list : List<T>;
               constructor(list : List<T>) { self.list = list; }
           }
           fn main() : i32 { return 0; }"#,
    );
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0001),
        "{errors:?}"
    );
}

#[test]
fn test_generic_free_function_whose_param_appears_in_no_argument_is_e0603() {
    let (_program, errors) = crate::tests::analyze_code_recovering(
        "fn ghost<T>(n : i32) : i32 { return n; } fn main() : i32 { return ghost(5); }",
    );
    assert_eq!(
        errors.iter().filter(|e| e.code == ErrorCode::E0603).count(),
        1,
        "{errors:?}"
    );
}

// Two `Box<i32>` uses are one instance: the second must reuse the first, so the
// count of boxed classes equals the count for a single use.
#[test]
fn test_generic_class_instantiated_twice_with_one_argument_adds_no_instance() {
    let once = "class Box<T> { value : T; constructor(v : T) { self.value = v; } } \
                fn main() : void { let a : Box<i32> = new Box<i32>(1); }";
    let twice = "class Box<T> { value : T; constructor(v : T) { self.value = v; } } \
                 fn main() : void { let a : Box<i32> = new Box<i32>(1); \
                 let b : Box<i32> = new Box<i32>(2); }";
    assert!(boxed_class_count(once) >= 1);
    assert_eq!(boxed_class_count(twice), boxed_class_count(once));
}

#[test]
fn test_generic_class_instantiated_with_a_second_argument_adds_exactly_one_instance() {
    let once = "class Box<T> { value : T; constructor(v : T) { self.value = v; } } \
                fn main() : void { let a : Box<i32> = new Box<i32>(1); }";
    let two_args = "class Box<T> { value : T; constructor(v : T) { self.value = v; } } \
                    fn main() : void { let a : Box<i32> = new Box<i32>(1); \
                    let b : Box<i64> = new Box<i64>(2); }";
    assert_eq!(boxed_class_count(two_args), boxed_class_count(once) + 1);
}

// Two constructors accept an `i32` — one exactly, one by widening — so neither is
// chosen, and the source never named the one that would run.
#[test]
fn test_constructor_overloads_both_accepting_an_argument_are_e0774() {
    let (_program, errors) = crate::tests::analyze_code_recovering(
        r#"class C {
               pub v : i64;
               constructor(a : i32) { self.v = a; }
               constructor(a : i64) { self.v = a; }
           }
           fn main() : i32 { let n : i32 = 1; let c : C = new C(n); return c.v as i32; }"#,
    );
    assert_eq!(
        errors.iter().filter(|e| e.code == ErrorCode::E0774).count(),
        1,
        "{errors:?}"
    );
}

/// `new T[n]` is typed as the dynamic array it allocates, not as a
/// pointer to one element: the buffer carries the `[capacity|length]` header
/// a `T[]` reads, and the spelling is what lets it be indexed, measured,
/// iterated and passed to a `T[]` parameter.
#[test]
fn test_new_array_types_its_result_as_a_dynamic_array() {
    let mut ctx = LowerCtx::new();
    let ten = int(10);
    let e = new_array(&mut ctx, buffer(&AxleType::I32, &ten), sp());
    assert_eq!(
        e.ty,
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    );
    let HirExprKind::NewArray(m) = e.kind else {
        panic!();
    };
    assert_eq!(m.elem, HirType::I32);
}

/// `new T[n]` promises its slots are zero; `alloc_routing` turns the promise
/// into the zero-fill codegen emits.
#[test]
fn test_new_array_promises_zeroed_slots() {
    let mut ctx = LowerCtx::new();
    let four = int(4);
    let e = new_array(&mut ctx, buffer(&AxleType::I32, &four), sp());
    let HirExprKind::NewArray(m) = e.kind else {
        panic!("expected a NewArray");
    };
    assert_eq!(m.elem, HirType::I32);
    assert_eq!(m.data_init, axle_common::DataInit::Zeroed);
}

// A non-storable (`Unit`) element must be rejected with a front-end
// diagnostic, not deferred to a codegen internal error.
// `new void[n]` resolves the element to `Unit`.
#[test]
fn test_new_array_unit_element_emits_error() {
    let mut ctx = LowerCtx::new();
    let four = int(4);
    let e = new_array(&mut ctx, buffer(&AxleType::Void, &four), sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert!(
        !ctx.errors.is_empty(),
        "new void[n] must emit a sema diagnostic for the unsized element"
    );
}

#[test]
fn arena_allocate_carries_arena_id() {
    let mut ctx = LowerCtx::new();
    ctx.naming.ids.insert_type("Point".into(), TypeId::new(0));
    let e = arena_allocate(&mut ctx, "Point", &[int(1)], &[], sp());
    assert!(matches!(e.kind, HirExprKind::ArenaAlloc { .. }));
    assert!(ctx.errors.is_empty());
}

#[test]
fn arena_allocate_emits_error_for_unknown_type() {
    let mut ctx = LowerCtx::new();
    let e = arena_allocate(&mut ctx, "Ghost", &[], &[], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}
