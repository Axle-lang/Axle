//! Unit tests of the `instantiate` module.

use axle_hir_core::ids::ArenaId;
use axle_hir_core::ty::ArraySize;

use super::*;
use crate::hir_builder::ctx::InstantiationKey;

fn tid(n: u32) -> TypeId {
    TypeId::new(n)
}

#[test]
fn test_instantiation_key_distinct_class_args_differ() {
    // The cache identity must distinguish `Foo<File>` from `Foo<Socket>`
    // even though both share the `i64` FFI dimension — otherwise the two
    // instances would collide and share one `type_args` (the frozen-return
    // hole). Locks the `Debug`-injectivity dependency of `InstantiationKey`.
    let file = [HirType::User(tid(5))];
    let socket = [HirType::User(tid(6))];
    assert_ne!(InstantiationKey::of(&file), InstantiationKey::of(&socket));
}

#[test]
fn test_instantiation_key_identical_args_match() {
    // Structurally equal argument lists must produce the same key, or the
    // same `Foo<i32>` site would re-instantiate on every reference.
    let a = [HirType::I32, HirType::User(tid(5))];
    let b = [HirType::I32, HirType::User(tid(5))];
    assert_eq!(InstantiationKey::of(&a), InstantiationKey::of(&b));
}

#[test]
fn test_mono_dimension_in_user_class_collapses_to_i64() {
    assert_eq!(args::mono_dimension_in(&HirType::User(tid(5))), Some("i64"));
}

#[test]
fn test_mono_dimension_in_class_wrappers_collapse_to_i64() {
    let user = || Box::new(HirType::User(tid(5)));
    assert_eq!(
        args::mono_dimension_in(&HirType::HeapOwned(user())),
        Some("i64")
    );
    assert_eq!(
        args::mono_dimension_in(&HirType::HeapShared(user())),
        Some("i64")
    );
    assert_eq!(
        args::mono_dimension_in(&HirType::Borrow(user())),
        Some("i64")
    );
    assert_eq!(
        args::mono_dimension_in(&HirType::ArenaRef(user(), ArenaId::new(0))),
        Some("i64")
    );
}

#[test]
fn test_mono_dimension_in_shared_of_class_collapses_to_i64() {
    // `Shared<Point>` lowers to `HeapShared<HeapOwned<User>>` — a nested ownership wrapping
    // around a class. It is a 64-bit refcounted pointer, so it flattens to the `i64`
    // dimension (the first step toward collections of `Shared` elements). Reaching the class
    // needs `peel_class_id`: a one-level check answers "no flat ABI" for this shape.
    let shared_owned_class = HirType::HeapShared(Box::new(HirType::HeapOwned(Box::new(
        HirType::User(tid(5)),
    ))));
    assert_eq!(args::mono_dimension_in(&shared_owned_class), Some("i64"));
}

#[test]
fn test_mono_dimension_in_primitive_defers_to_hir() {
    // Narrow ints / bool / char fold to `i32`; `f32` to `f64`.
    assert_eq!(args::mono_dimension_in(&HirType::I8), Some("i32"));
    assert_eq!(args::mono_dimension_in(&HirType::Bool), Some("i32"));
    assert_eq!(args::mono_dimension_in(&HirType::F32), Some("f64"));
    assert_eq!(args::mono_dimension_in(&HirType::I64), Some("i64"));
}

#[test]
fn test_mono_dimension_in_wrapped_primitive_has_no_flat_abi() {
    // `Wrapper<primitive>` is not a class id — it correctly fails.
    assert_eq!(
        args::mono_dimension_in(&HirType::HeapShared(Box::new(HirType::I32))),
        None
    );
}

#[test]
fn test_mono_dimension_in_composite_returns_none() {
    assert_eq!(
        args::mono_dimension_in(&HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        }),
        None
    );
    assert_eq!(
        args::mono_dimension_in(&HirType::Tuple(vec![HirType::I32, HirType::I32].into())),
        None
    );
    assert_eq!(
        args::mono_dimension_in(&HirType::Nullable(Box::new(HirType::I32))),
        None
    );
}

#[test]
fn test_wrap_class_or_handle_heap_class_wraps_heapowned() {
    let mut ctx = LowerCtx::new();
    let id = tid(7);
    // A registered (non-handle) class wraps in `HeapOwned`.
    ctx.naming.sigs.class_type_ids.insert(id);
    assert_eq!(
        wrap_class_or_handle(&ctx, id),
        HirType::HeapOwned(Box::new(HirType::User(id)))
    );
}

#[test]
fn test_wrap_class_or_handle_handle_class_stays_bare() {
    let ctx = LowerCtx::new();
    // An id absent from `class_type_ids` (a handle class) stays bare.
    assert_eq!(wrap_class_or_handle(&ctx, tid(8)), HirType::User(tid(8)));
}
