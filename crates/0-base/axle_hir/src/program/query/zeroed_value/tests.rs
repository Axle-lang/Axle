//! What each type is missing when its bytes are zero, asked type by type and
//! through every way of nesting one value in another.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, FnAbi, FunctionSig, HirType, TupleShape};

use crate::program::{HirEnumVariant, HirField, HirProgram, HirTypeDef};

use super::FieldPath;

/// The value itself is missing a pointer.
fn itself() -> Vec<FieldPath> {
    vec![path(&[])]
}

fn path(steps: &[u32]) -> FieldPath {
    FieldPath {
        steps: steps.iter().map(|step| FieldIndex::new(*step)).collect(),
    }
}

fn object() -> HirType {
    HirType::HeapOwned(Box::new(HirType::I32))
}

fn callback() -> HirType {
    HirType::Function(FunctionSig {
        params: vec![HirType::I32],
        return_type: Box::new(HirType::I32),
        is_variadic: false,
        abi: FnAbi::default(),
    })
}

fn array_of(size: ArraySize) -> HirType {
    HirType::Array {
        elem: Box::new(object()),
        size,
    }
}

fn add_struct(program: &mut HirProgram, field_types: Vec<HirType>) -> HirType {
    let fields = field_types
        .into_iter()
        .map(|ty| HirField {
            name: "f".into(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        })
        .collect();
    HirType::User(program.push_type(HirTypeDef::Struct {
        name: "S".into(),
        fields,
        traits: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
    }))
}

/// An enum of one variant per `(discriminant, payload)`.
fn add_enum(program: &mut HirProgram, variants: Vec<(i128, Vec<HirType>)>) -> HirType {
    let variants = variants
        .into_iter()
        .map(|(discriminant, fields)| HirEnumVariant {
            name: "V".into(),
            fields,
            discriminant,
            span: Span::dummy(),
        })
        .collect();
    HirType::User(program.push_type(HirTypeDef::Enum {
        name: "E".into(),
        backing: HirType::I32,
        variants,
        traits: Vec::new(),
        methods: Vec::new(),
        span: Span::dummy(),
    }))
}

#[test]
fn test_null_places_pointer_types_miss_themselves() {
    let program = HirProgram::new();
    for ty in [
        object(),
        HirType::HeapShared(Box::new(HirType::I32)),
        HirType::HeapWeak(Box::new(HirType::I32)),
        HirType::Borrow(Box::new(HirType::I32)),
        HirType::String,
        array_of(ArraySize::Dynamic),
        callback(),
    ] {
        assert_eq!(program.null_places_when_zeroed(&ty), itself(), "{ty:?}");
    }
}

#[test]
fn test_null_places_types_with_a_zero_miss_nothing() {
    let program = HirProgram::new();
    for ty in [
        HirType::I32,
        HirType::F64,
        HirType::Bool,
        HirType::Unit,
        HirType::Nullable(Box::new(object())),
        HirType::Nullable(Box::new(callback())),
        HirType::Ptr(Some(Box::new(HirType::I8))),
        array_of(ArraySize::Static(2)),
        HirType::Tuple(TupleShape::unlabelled(vec![HirType::I32, HirType::Bool])),
    ] {
        assert!(program.null_places_when_zeroed(&ty).is_empty(), "{ty:?}");
    }
}

/// Each field of a struct is a place of its own, named from the outside in.
#[test]
fn test_null_places_struct_lists_every_field_through_nesting() {
    let mut program = HirProgram::new();
    let inner = add_struct(&mut program, vec![HirType::I32, HirType::String]);
    let outer = add_struct(&mut program, vec![object(), HirType::I32, inner]);
    assert_eq!(
        program.null_places_when_zeroed(&outer),
        vec![path(&[0]), path(&[2, 1])]
    );
}

/// The same struct held twice is read twice: only a definition inside itself is
/// skipped.
#[test]
fn test_null_places_one_struct_in_two_fields_is_listed_for_both() {
    let mut program = HirProgram::new();
    let pair = add_struct(&mut program, vec![object()]);
    let outer = add_struct(&mut program, vec![pair.clone(), pair]);
    assert_eq!(
        program.null_places_when_zeroed(&outer),
        vec![path(&[0, 0]), path(&[1, 0])]
    );
}

#[test]
fn test_null_places_tuple_is_missing_as_a_whole() {
    let mut program = HirProgram::new();
    let inner = add_struct(&mut program, vec![HirType::I32, callback()]);
    let tuple = HirType::Tuple(TupleShape::unlabelled(vec![HirType::I32, inner]));
    assert_eq!(program.null_places_when_zeroed(&tuple), itself());
}

/// Zero selects the variant numbered zero, wherever it is written.
#[test]
fn test_null_places_enum_follows_the_variant_numbered_zero() {
    let mut program = HirProgram::new();
    let full_first = add_enum(&mut program, vec![(0, vec![object()]), (1, vec![])]);
    let empty_first = add_enum(&mut program, vec![(0, vec![]), (1, vec![object()])]);
    let zero_last = add_enum(&mut program, vec![(3, vec![]), (0, vec![object()])]);
    let no_zero = add_enum(&mut program, vec![(1, vec![object()])]);
    assert_eq!(program.null_places_when_zeroed(&full_first), itself());
    assert!(program.null_places_when_zeroed(&empty_first).is_empty());
    assert_eq!(program.null_places_when_zeroed(&zero_last), itself());
    assert!(program.null_places_when_zeroed(&no_zero).is_empty());
}

/// An enum whose first variant holds the enum again ends, and still reports the
/// pointer beside it.
#[test]
fn test_null_places_enum_holding_itself_terminates() {
    let mut program = HirProgram::new();
    let own_id = TypeId::new(program.types.len() as u32);
    let tree = add_enum(
        &mut program,
        vec![(0, vec![HirType::User(own_id), object()]), (1, vec![])],
    );
    assert_eq!(program.null_places_when_zeroed(&tree), itself());
}

#[test]
fn test_field_path_store_covers_itself_and_what_it_encloses_only() {
    assert!(path(&[1]).covers(&path(&[1])));
    assert!(path(&[1]).covers(&path(&[1, 2])));
    assert!(!path(&[1, 2]).covers(&path(&[1])));
    assert!(!path(&[1, 2]).covers(&path(&[1, 3])));
}
