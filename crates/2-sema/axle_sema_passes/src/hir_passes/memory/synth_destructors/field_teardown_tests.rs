//! Tests of the one table that says how a field is released: each fact it reads changes
//! exactly the field it is about, and the destructor side and the store side answer alike.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{ArrayElementCleanup, ReleaseShape};

use axle_hir::program::{FieldPayloadOwnership, HirEnumVariant, HirTypeDef};

use super::*;
use crate::hir_passes::synth_destructors::teardown_set::TeardownSet;

const FIRST: FieldIndex = FieldIndex::new(0);
const SECOND: FieldIndex = FieldIndex::new(1);

fn fields(types: Vec<HirType>) -> Vec<HirField> {
    let named = types.into_iter().enumerate();
    named
        .map(|(position, ty)| HirField {
            name: format!("f{position}"),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        })
        .collect()
}

fn class(name: &str, base: Option<TypeId>, types: Vec<HirType>) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.to_string(),
        base,
        traits: Vec::new(),
        fields: fields(types),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
        facts: Default::default(),
    }
}

/// An enum with one variant that carries `payload`.
fn enum_carrying(payload: HirType) -> HirTypeDef {
    HirTypeDef::Enum {
        name: "Slot".into(),
        backing: HirType::I32,
        variants: vec![HirEnumVariant {
            name: "Full".into(),
            fields: vec![payload],
            discriminant: 0,
            span: Span::dummy(),
        }],
        traits: Vec::new(),
        methods: Vec::new(),
        span: Span::dummy(),
    }
}

fn array_of(elem: HirType) -> HirType {
    HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Dynamic,
    }
}

fn nullable(ty: HirType) -> HirType {
    HirType::Nullable(Box::new(ty))
}

fn shared(class: TypeId) -> HirType {
    HirType::HeapShared(Box::new(HirType::User(class)))
}

/// The table as a pass that runs after the destructors are written reads it.
fn release(program: &HirProgram, field: FieldSlot) -> Option<ReleaseShape> {
    let none = HashSet::new();
    release_with(program, &program.destructor_classes(), &none, field)
}

fn release_with(
    program: &HirProgram,
    destructors: &HashSet<TypeId>,
    traits: &HashSet<TypeId>,
    field: FieldSlot,
) -> Option<ReleaseShape> {
    let slots = SlotTables {
        destructors,
        traits,
        types: &program.types,
        handle_classes: &program.stdlib_handle_classes,
    };
    let owned = FieldTeardowns { program, slots }.of_slot(field)?;
    assert_eq!(
        owned.index, field.index,
        "a release names the field it was asked for"
    );
    Some(owned.cleanup)
}

/// A program with one class of `types`, and what was decided of its payloads.
fn holder(types: Vec<HirType>, payloads: FieldPayloadOwnership) -> (HirProgram, TypeId) {
    let mut program = HirProgram::new();
    let holder = program.push_type(class("Holder", None, types));
    program.set_field_payloads(payloads);
    (program, holder)
}

/// Two `string` fields, one of which owns its text: the fact is the field's, not the type's.
#[test]
fn test_field_teardown_string_is_released_only_where_the_field_owns_it() {
    let owner = HirProgram::new().push_type(class("Holder", None, Vec::new()));
    let owned = FieldSlot {
        origin: owner,
        index: SECOND,
    };
    let payloads = FieldPayloadOwnership {
        owned_strings: HashSet::from([owned]),
        shared_slots: HashSet::new(),
    };
    let (program, holder) = holder(vec![HirType::String, HirType::String], payloads);
    assert_eq!(holder, owner);

    let literal = FieldSlot {
        origin: holder,
        index: FIRST,
    };
    assert_eq!(release(&program, literal), None);
    assert_eq!(release(&program, owned), Some(ReleaseShape::String));
}

/// Two arrays of objects, one of whose slots may sit in another array: that one gives its
/// buffer back and leaves the objects.
#[test]
fn test_field_teardown_shared_slots_leave_the_objects_of_that_field_alone() {
    let mut program = HirProgram::new();
    let node = program.push_type(class("Node", None, vec![HirType::I32]));
    let nodes = array_of(HirType::heap_owned_class(node));
    let holder = program.push_type(class("Holder", None, vec![nodes.clone(), nodes]));
    let [alone, shared] = [FIRST, SECOND].map(|index| FieldSlot {
        origin: holder,
        index,
    });
    program.set_field_payloads(FieldPayloadOwnership {
        owned_strings: HashSet::new(),
        shared_slots: HashSet::from([shared]),
    });

    let Some(ReleaseShape::Array(walked)) = release(&program, alone) else {
        panic!("an array field is released as an array");
    };
    assert_ne!(walked, ArrayElementCleanup::None);
    assert_eq!(
        release(&program, shared),
        Some(ReleaseShape::Array(ArrayElementCleanup::None))
    );
}

/// The array behind a list of strings owns its texts; a `string[]` of the program does not.
#[test]
fn test_field_teardown_texts_of_an_array_follow_the_collection_that_owns_them() {
    let texts = array_of(HirType::String);
    let (mut program, holder) =
        holder(vec![texts.clone(), texts], FieldPayloadOwnership::default());
    let [plain, collection] = [FIRST, SECOND].map(|index| FieldSlot {
        origin: holder,
        index,
    });
    program.owned_string_array_fields.insert(collection);

    assert_eq!(
        release(&program, plain),
        Some(ReleaseShape::Array(ArrayElementCleanup::None))
    );
    assert_eq!(
        release(&program, collection),
        Some(ReleaseShape::Array(ArrayElementCleanup::FreeString))
    );
}

/// Before the payloads are decided the answers keep: a text is left, a slot is not walked.
#[test]
fn test_field_teardown_undecided_payloads_leak_and_never_free_twice() {
    let mut program = HirProgram::new();
    let node = program.push_type(class("Node", None, vec![HirType::I32]));
    let nodes = array_of(HirType::heap_owned_class(node));
    let holder = program.push_type(class("Holder", None, vec![HirType::String, nodes]));
    let [text, slots] = [FIRST, SECOND].map(|index| FieldSlot {
        origin: holder,
        index,
    });

    assert_eq!(release(&program, text), None);
    assert_eq!(
        release(&program, slots),
        Some(ReleaseShape::Array(ArrayElementCleanup::None))
    );
}

/// A field that is not there has no release, rather than its neighbour's.
#[test]
fn test_field_teardown_of_a_missing_field_is_nothing() {
    let (program, holder) = holder(
        vec![array_of(HirType::I32)],
        FieldPayloadOwnership::default(),
    );
    let past_the_end = FieldSlot {
        origin: holder,
        index: SECOND,
    };
    assert_eq!(release(&program, past_the_end), None);
}

/// The fields of a base are the base's to release, and the index of the others stays the
/// one of the whole layout.
#[test]
fn test_field_teardown_own_fields_skip_the_ones_of_the_base() {
    let buffer = array_of(HirType::I32);
    let (program, holder) = holder(
        vec![buffer.clone(), HirType::I32, buffer],
        FieldPayloadOwnership::default(),
    );
    let none = HashSet::new();
    let teardowns = FieldTeardowns {
        program: &program,
        slots: SlotTables {
            destructors: &none,
            traits: &none,
            types: &program.types,
            handle_classes: &none,
        },
    };
    let layout = program.type_def(holder).declared_fields();
    let released_from = |own_from: usize| -> Vec<FieldIndex> {
        let own = teardowns.of_own_fields(holder, layout, own_from);
        own.iter().map(|field| field.index).collect()
    };

    let third = FieldIndex::new(2);
    assert_eq!(released_from(0), [FIRST, third]);
    assert_eq!(released_from(1), [third]);
    assert_eq!(released_from(3), []);
}

/// The destructor pass asks before it writes the destructors, a store asks after: every
/// field of a tangled program gets one answer. A class held by value, a chain of bases, a
/// cycle, a base whose subclass owns something, a `Trait[]` and an owning enum each depend
/// on the set of destructors, or on the tables beside it.
#[test]
fn test_field_teardown_answers_alike_before_and_after_the_destructors_are_written() {
    let mut program = HirProgram::new();
    let leaf = program.push_type(class("Leaf", None, vec![HirType::I32]));
    let base = program.push_type(class("Base", None, vec![HirType::I32]));
    let buffer = array_of(HirType::I64);
    let derived = program.push_type(class("Derived", Some(base), vec![HirType::I32, buffer]));
    let slot = program.push_type(enum_carrying(HirType::heap_owned_class(leaf)));
    let empty_slot = program.push_type(enum_carrying(HirType::I32));
    let shape = program.push_type(HirTypeDef::Trait {
        name: "Shape".into(),
        methods: Vec::new(),
        type_params: Vec::new(),
        extends: Vec::new(),
        span: Span::dummy(),
    });
    let itself = TypeId::new(program.types.len() as u32);
    let tangled = program.push_type(class(
        "Tangled",
        None,
        vec![
            HirType::User(derived),
            HirType::User(leaf),
            HirType::heap_owned_class(base),
            array_of(HirType::heap_owned_class(base)),
            array_of(HirType::heap_owned_class(leaf)),
            array_of(HirType::User(shape)),
            HirType::User(slot),
            HirType::User(empty_slot),
            nullable(HirType::heap_owned_class(itself)),
            nullable(shared(derived)),
            HirType::HeapWeak(Box::new(HirType::User(itself))),
            HirType::String,
        ],
    ));
    assert_eq!(tangled, itself);

    let traits = HashSet::from([shape]);
    let nothing_owned = HashSet::new();
    let planned = TeardownSet::of(&program, &nothing_owned).all().clone();
    super::super::run(&mut program);
    let written = program.destructor_classes();
    assert_eq!(
        planned, written,
        "the set the pass acts on is the set it leaves"
    );

    let owners = [leaf, base, derived, tangled];
    let mut released = 0;
    for owner in owners {
        let count = program.type_def(owner).declared_fields().len();
        for index in FieldIndex::first(count) {
            let field = FieldSlot {
                origin: owner,
                index,
            };
            let before = release_with(&program, &planned, &traits, field);
            let after = release_with(&program, &written, &traits, field);
            assert_eq!(before, after, "{field:?}");
            released += usize::from(after.is_some());
        }
    }
    assert!(
        released > owners.len(),
        "the program owns something to compare"
    );
}
