//! The five reasons a type ends a synthesis run with a destructor, and the
//! ancestor each one chains to.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{FieldSlot, HirFunctionKind};

use axle_hir::program::{HirEnumVariant, HirField, HirFunction, HirProgram, HirTypeDef};

use super::TeardownSet;

fn span() -> Span {
    Span::new(0, 1)
}

fn field(name: &str, ty: HirType) -> HirField {
    HirField {
        name: name.to_string(),
        ty,
        span: span(),
        visibility: Visibility::Public,
    }
}

/// A field whose type owns heap storage by itself: a dynamic array.
fn buffer() -> HirField {
    field(
        "data",
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        },
    )
}

fn scalar() -> HirField {
    field("count", HirType::I32)
}

/// A field holding a value of `ty` laid out in place.
fn value_of(ty: TypeId) -> HirField {
    field("inner", HirType::User(ty))
}

fn push_class(
    program: &mut HirProgram,
    name: &str,
    base: Option<TypeId>,
    fields: Vec<HirField>,
) -> TypeId {
    program.push_type(HirTypeDef::Class {
        name: name.to_string(),
        base,
        traits: Vec::new(),
        fields,
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: span(),
        facts: Default::default(),
    })
}

fn push_struct(program: &mut HirProgram, name: &str, fields: Vec<HirField>) -> TypeId {
    program.push_type(HirTypeDef::Struct {
        name: name.to_string(),
        fields,
        traits: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: span(),
    })
}

fn push_destructor(program: &mut HirProgram, of: TypeId) {
    program.push_function(HirFunction {
        name: format!("teardown_{of}"),
        kind: HirFunctionKind::Destructor {
            class: of,
            self_param: ParamId::new(0),
        },
        span: span(),
        ..Default::default()
    });
}

fn teardowns(program: &HirProgram) -> TeardownSet {
    TeardownSet::of(program, &HashSet::new())
}

// ── Reason 1: the type declares a destructor ─────────────────────────

#[test]
fn test_teardown_set_explicit_destructor_is_in_both_sets() {
    let mut program = HirProgram::new();
    let class = push_class(&mut program, "Handle", None, vec![scalar()]);
    push_destructor(&mut program, class);
    let set = teardowns(&program);
    assert!(set.explicit().contains(&class));
    assert!(set.all().contains(&class));
}

#[test]
fn test_teardown_set_scalar_class_without_destructor_is_left_out() {
    let mut program = HirProgram::new();
    let class = push_class(&mut program, "Point", None, vec![scalar(), scalar()]);
    let set = teardowns(&program);
    assert!(!set.all().contains(&class));
    assert!(set.explicit().is_empty());
}

// ── Reason 2: a field of its own owns heap storage ───────────────────

#[test]
fn test_teardown_set_owning_field_puts_the_class_in_the_set_only() {
    let mut program = HirProgram::new();
    let class = push_class(&mut program, "Buffer", None, vec![scalar(), buffer()]);
    let set = teardowns(&program);
    assert!(set.all().contains(&class));
    assert!(!set.explicit().contains(&class), "nothing was declared");
}

#[test]
fn test_teardown_set_struct_with_an_owning_field_joins_like_a_class() {
    let mut program = HirProgram::new();
    let holder = push_struct(&mut program, "Holder", vec![buffer()]);
    assert!(teardowns(&program).all().contains(&holder));
}

#[test]
fn test_teardown_set_string_field_counts_only_when_proven_owned() {
    let mut program = HirProgram::new();
    let class = push_class(
        &mut program,
        "Named",
        None,
        vec![scalar(), field("name", HirType::String)],
    );
    assert!(!teardowns(&program).all().contains(&class));
    let owned = HashSet::from([FieldSlot {
        origin: class,
        index: FieldIndex::new(1),
    }]);
    let set = TeardownSet::of(&program, &owned);
    assert!(set.all().contains(&class));
}

/// An enum with one variant whose payload is `payload`.
fn push_enum(program: &mut HirProgram, payload: HirType) -> TypeId {
    program.push_type(HirTypeDef::Enum {
        name: "Slot".to_string(),
        backing: HirType::I32,
        variants: vec![HirEnumVariant {
            name: "Full".to_string(),
            fields: vec![payload],
            discriminant: 0,
            span: span(),
        }],
        traits: Vec::new(),
        methods: Vec::new(),
        span: span(),
    })
}

#[test]
fn test_teardown_set_owning_enum_field_counts_by_type_alone() {
    let mut program = HirProgram::new();
    let slot = push_enum(&mut program, HirType::String);
    let class = push_class(
        &mut program,
        "Holder",
        None,
        vec![scalar(), field("slot", HirType::User(slot))],
    );
    assert!(
        teardowns(&program).all().contains(&class),
        "a field of an owning enum type gives its holder a destructor before any proof"
    );
}

#[test]
fn test_teardown_set_payload_free_enum_field_leaves_its_holder_out() {
    let mut program = HirProgram::new();
    let slot = push_enum(&mut program, HirType::I32);
    let class = push_class(
        &mut program,
        "Holder",
        None,
        vec![scalar(), field("slot", HirType::User(slot))],
    );
    assert!(!teardowns(&program).all().contains(&class));
}

#[test]
fn test_teardown_set_owned_string_of_another_field_index_does_not_count() {
    let mut program = HirProgram::new();
    let class = push_class(&mut program, "Named", None, vec![scalar()]);
    let other = push_class(&mut program, "Other", None, vec![scalar()]);
    let owned = HashSet::from([FieldSlot {
        origin: other,
        index: FieldIndex::new(0),
    }]);
    let set = TeardownSet::of(&program, &owned);
    assert!(!set.all().contains(&class));
    assert!(set.all().contains(&other));
}

// ── Reason 3: a field holds a value whose type is in the set ─────────

#[test]
fn test_teardown_set_value_of_an_owner_makes_its_container_an_owner() {
    let mut program = HirProgram::new();
    let inner = push_struct(&mut program, "Inner", vec![buffer()]);
    let outer = push_struct(&mut program, "Outer", vec![scalar(), value_of(inner)]);
    assert!(teardowns(&program).all().contains(&outer));
}

#[test]
fn test_teardown_set_value_chain_is_followed_to_any_depth() {
    let mut program = HirProgram::new();
    let innermost = push_struct(&mut program, "A", vec![buffer()]);
    let middle = push_struct(&mut program, "B", vec![value_of(innermost)]);
    let outer = push_struct(&mut program, "C", vec![value_of(middle)]);
    let outermost = push_class(&mut program, "D", None, vec![value_of(outer)]);
    let set = teardowns(&program);
    for tid in [innermost, middle, outer, outermost] {
        assert!(set.all().contains(&tid), "type {}", tid);
    }
}

#[test]
fn test_teardown_set_value_of_a_plain_type_adds_nothing() {
    let mut program = HirProgram::new();
    let inner = push_struct(&mut program, "Point", vec![scalar()]);
    let outer = push_struct(&mut program, "Line", vec![value_of(inner), value_of(inner)]);
    let set = teardowns(&program);
    assert!(!set.all().contains(&inner));
    assert!(!set.all().contains(&outer));
}

#[test]
fn test_teardown_set_value_of_an_explicitly_destructed_type_adds_nothing_by_itself() {
    // Reason 3 closes over the *owners*: a destructor declared on a type that
    // owns no storage does not make a container of it an owner.
    let mut program = HirProgram::new();
    let inner = push_struct(&mut program, "Logged", vec![scalar()]);
    push_destructor(&mut program, inner);
    let outer = push_struct(&mut program, "Wrapper", vec![value_of(inner)]);
    let set = teardowns(&program);
    assert!(set.all().contains(&inner));
    assert!(!set.all().contains(&outer));
}

#[test]
fn test_teardown_set_two_types_holding_each_other_terminate() {
    let mut program = HirProgram::new();
    let first = push_class(&mut program, "First", None, vec![buffer()]);
    let second = push_class(&mut program, "Second", None, vec![value_of(first)]);
    // `First` gains a field of `Second` after the fact, closing the cycle.
    if let Some((_, HirTypeDef::Class { fields, .. })) =
        program.types.iter_mut().find(|(tid, _)| *tid == first)
    {
        fields.push(value_of(second));
    }
    let set = teardowns(&program);
    assert!(set.all().contains(&first));
    assert!(set.all().contains(&second));
}

// ── Reason 4: an ancestor is in the set ──────────────────────────────

#[test]
fn test_teardown_set_subclass_of_an_owner_gets_a_chain_only_destructor() {
    let mut program = HirProgram::new();
    let base = push_class(&mut program, "Base", None, vec![buffer()]);
    let derived = push_class(
        &mut program,
        "Derived",
        Some(base),
        vec![buffer(), scalar()],
    );
    let leaf = push_class(
        &mut program,
        "Leaf",
        Some(derived),
        vec![buffer(), scalar(), scalar()],
    );
    let set = teardowns(&program);
    assert!(set.all().contains(&derived));
    assert!(set.all().contains(&leaf));
}

// ── Reason 5: a subclass has a release of its own ────────────────────

#[test]
fn test_teardown_set_base_of_an_owner_is_pulled_in_and_its_other_subclass_is_not() {
    let mut program = HirProgram::new();
    let base = push_class(&mut program, "Base", None, vec![scalar()]);
    let derived = push_class(
        &mut program,
        "Derived",
        Some(base),
        vec![scalar(), buffer()],
    );
    let sibling = push_class(
        &mut program,
        "Sibling",
        Some(base),
        vec![scalar(), scalar()],
    );
    let set = teardowns(&program);
    assert!(set.all().contains(&derived));
    assert!(
        set.all().contains(&base),
        "an owner typed `Base` may hold a `Derived`"
    );
    assert!(!set.all().contains(&sibling));
    assert_eq!(
        set.nearest_base_with_destructor(derived),
        None,
        "the base's destructor is empty"
    );
}

// ── The chain target ─────────────────────────────────────────────────

#[test]
fn test_nearest_base_with_destructor_is_the_closest_ancestor_in_the_set() {
    let mut program = HirProgram::new();
    let root = push_class(&mut program, "Root", None, vec![buffer()]);
    let middle = push_class(&mut program, "Middle", Some(root), vec![buffer()]);
    let leaf = push_class(&mut program, "Leaf", Some(middle), vec![buffer()]);
    let set = teardowns(&program);
    assert_eq!(set.nearest_base_with_destructor(leaf), Some(middle));
    assert_eq!(set.nearest_base_with_destructor(middle), Some(root));
}

#[test]
fn test_nearest_base_with_destructor_skips_an_ancestor_outside_the_set() {
    let mut program = HirProgram::new();
    let root = push_class(&mut program, "Root", None, vec![scalar()]);
    push_destructor(&mut program, root);
    let plain = push_class(&mut program, "Plain", None, vec![scalar()]);
    let leaf = push_class(&mut program, "Leaf", Some(plain), vec![scalar(), buffer()]);
    let set = teardowns(&program);
    assert_eq!(set.nearest_base_with_destructor(leaf), None);
    assert_eq!(
        set.nearest_base_with_destructor(root),
        None,
        "a root has no ancestor"
    );
}

#[test]
fn test_nearest_base_with_destructor_never_names_the_type_itself() {
    let mut program = HirProgram::new();
    let class = push_class(&mut program, "Buffer", None, vec![buffer()]);
    assert_eq!(
        teardowns(&program).nearest_base_with_destructor(class),
        None
    );
}

#[test]
fn test_nearest_base_with_destructor_of_an_unknown_type_is_none() {
    let program = HirProgram::new();
    assert_eq!(
        teardowns(&program).nearest_base_with_destructor(TypeId::new(42)),
        None
    );
}

// ── Where a type's own fields start ──────────────────────────────────

#[test]
fn test_own_fields_from_is_the_base_field_count() {
    let mut program = HirProgram::new();
    let base = push_class(&mut program, "Base", None, vec![scalar(), scalar()]);
    let derived = push_class(
        &mut program,
        "Derived",
        Some(base),
        vec![scalar(), scalar(), buffer()],
    );
    let set = teardowns(&program);
    assert_eq!(set.own_fields_from(derived), 2);
    assert_eq!(set.own_fields_from(base), 0);
}

#[test]
fn test_own_fields_from_of_a_struct_and_of_an_unknown_type_is_zero() {
    let mut program = HirProgram::new();
    let holder = push_struct(&mut program, "Holder", vec![buffer()]);
    let set = teardowns(&program);
    assert_eq!(set.own_fields_from(holder), 0);
    assert_eq!(set.own_fields_from(TypeId::new(42)), 0);
}

#[test]
fn test_nearest_base_with_destructor_is_the_closest_ancestor_that_releases() {
    let mut program = HirProgram::new();
    let top = push_class(&mut program, "Top", None, vec![buffer()]);
    let middle = push_class(&mut program, "Middle", Some(top), vec![scalar()]);
    let leaf = push_class(&mut program, "Leaf", Some(middle), vec![scalar()]);
    assert_eq!(
        teardowns(&program).nearest_base_with_destructor(leaf),
        Some(middle),
        "Middle inherits the buffer of Top, so its own teardown releases"
    );
    let mut plain = HirProgram::new();
    let root = push_class(&mut plain, "Root", None, vec![scalar()]);
    let child = push_class(&mut plain, "Child", Some(root), vec![scalar()]);
    assert_eq!(teardowns(&plain).nearest_base_with_destructor(child), None);
}

#[test]
fn test_nearest_base_with_destructor_is_the_base_that_owns_a_buffer() {
    let mut program = HirProgram::new();
    let base = push_class(&mut program, "Base", None, vec![buffer()]);
    let derived = push_class(&mut program, "Derived", Some(base), vec![scalar()]);
    assert_eq!(
        teardowns(&program).nearest_base_with_destructor(derived),
        Some(base)
    );
}
