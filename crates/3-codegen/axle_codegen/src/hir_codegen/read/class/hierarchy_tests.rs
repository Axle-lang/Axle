//! Unit tests of the `hierarchy` module.

use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{ClassFacts, HirProgram, TraitEdgeArgs};

use axle_codegen_llvm_kernel::ir::Context;

use super::*;
use crate::hir_codegen::CodegenOptions;

/// A class whose `base` is `base` and whose stamped descendants are
/// `descendants`.
fn class_def(name: &str, base: Option<TypeId>, descendants: Vec<TypeId>) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.to_string(),
        base,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
        facts: ClassFacts {
            descendants,
            ..Default::default()
        },
    }
}

/// A class listing `trait_id` among its traits and deriving from nothing.
fn class_implementing(name: &str, trait_id: TypeId) -> HirTypeDef {
    HirTypeDef::Class {
        name: name.to_string(),
        base: None,
        traits: vec![trait_id],
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
        facts: ClassFacts::default(),
    }
}

fn struct_def(name: &str) -> HirTypeDef {
    HirTypeDef::Struct {
        name: name.to_string(),
        fields: Vec::new(),
        implements: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
    }
}

fn trait_def(name: &str) -> HirTypeDef {
    HirTypeDef::Trait {
        name: name.to_string(),
        type_params: Vec::new(),
        methods: Vec::new(),
        extends: Vec::new(),
        span: Span::dummy(),
    }
}

fn codegen<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(
        context,
        "hierarchy_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for a hand-built program")
}

fn exception(name: &str, base: Option<TypeId>) -> HirTypeDef {
    HirTypeDef::Exception {
        name: name.to_string(),
        base,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        span: Span::dummy(),
    }
}

/// An exception base has subclasses exactly like a class base does: the
/// root `Exception` is the case whose flat access a path-aware TBAA node
/// would contradict.
#[test]
fn test_any_derives_from_counts_exception_bases() {
    let base = TypeId::new(1);
    let derived = TypeId::new(2);
    let types = vec![
        (base, exception("Base", None)),
        (derived, exception("Derived", Some(base))),
    ];
    assert!(any_derives_from(&types, base));
    assert!(!any_derives_from(&types, derived));
}

/// Id of the trait the dispatch fixture routes.
const TRAIT: u32 = 0;
/// Ids of the three classes the dispatch fixture defines after the trait.
const FIRST_CLASS: u32 = 1;
const SECOND_CLASS: u32 = 2;
const THIRD_CLASS: u32 = 3;
/// A trait id whose rows must never leak into [`TRAIT`]'s.
const OTHER_TRAIT: u32 = 9;
/// First function id of each class's dispatch row; the row holds this id and
/// the next.
const FIRST_ROW: u32 = 10;
const SECOND_ROW: u32 = 20;
const THIRD_ROW: u32 = 30;
/// How many classes the ordering test registers rows for.
const SORTED_CLASSES: u32 = 8;
/// A type id nothing defines.
const UNKNOWN: u32 = 99;

/// A two-method dispatch row whose functions are `first` and `first + 1`.
fn row(first: u32) -> Vec<FunctionId> {
    vec![FunctionId::new(first), FunctionId::new(first + 1)]
}

/// The trait at [`TRAIT`] and three classes at [`FIRST_CLASS`],
/// [`SECOND_CLASS`] and [`THIRD_CLASS`].
fn dispatch_hir() -> HirProgram {
    let mut hir = HirProgram::new();
    hir.add_type(trait_def("Source"));
    hir.add_type(class_def("A", None, vec![]));
    hir.add_type(class_def("B", None, vec![]));
    hir.add_type(class_def("C", None, vec![]));
    hir
}

fn trait_receiver() -> HirType {
    HirType::User(TypeId::new(TRAIT))
}

#[test]
fn test_descendants_is_the_stamped_closure_in_stamped_order() {
    let descendants = vec![TypeId::new(3), TypeId::new(5)];
    let mut hir = HirProgram::new();
    let root = hir.add_type(class_def("Root", None, descendants.clone()));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(super::descendants(&cg, root), descendants.as_slice());
}

/// A class nothing derives from, with no stamp, accepts only itself in a
/// membership test.
#[test]
fn test_descendants_of_a_class_without_a_stamp_is_empty() {
    let mut hir = HirProgram::new();
    let lone = hir.add_type(class_def("Lone", None, vec![]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(super::descendants(&cg, lone).is_empty());
}

/// Only a class carries the stamp: an exception, a struct and an unknown id
/// answer empty rather than failing.
#[test]
fn test_descendants_of_a_type_without_class_facts_is_empty() {
    let mut hir = HirProgram::new();
    let thrown = hir.add_type(exception("Thrown", None));
    let record = hir.add_type(struct_def("Record"));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(super::descendants(&cg, thrown).is_empty());
    assert!(super::descendants(&cg, record).is_empty());
    assert!(super::descendants(&cg, TypeId::new(UNKNOWN)).is_empty());
}

#[test]
fn test_base_chain_yields_the_type_first_then_each_ancestor() {
    let mut hir = HirProgram::new();
    let root = hir.add_type(class_def("Root", None, vec![]));
    let middle = hir.add_type(class_def("Middle", Some(root), vec![]));
    let leaf = hir.add_type(class_def("Leaf", Some(middle), vec![]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let chain: Vec<TypeId> = base_chain(&cg, leaf).collect();

    assert_eq!(chain, [leaf, middle, root]);
}

#[test]
fn test_base_chain_of_a_root_is_the_root_alone() {
    let mut hir = HirProgram::new();
    let root = hir.add_type(class_def("Root", None, vec![]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let chain: Vec<TypeId> = base_chain(&cg, root).collect();

    assert_eq!(chain, [root]);
}

/// An exception hierarchy is walked like a class one: a walk that knew only
/// classes would report an exception as a root.
#[test]
fn test_base_chain_follows_an_exception_hierarchy() {
    let mut hir = HirProgram::new();
    let root = hir.add_type(exception("Root", None));
    let derived = hir.add_type(exception("Derived", Some(root)));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let chain: Vec<TypeId> = base_chain(&cg, derived).collect();

    assert_eq!(chain, [derived, root]);
}

/// A stray id ends the chain at itself instead of panicking.
#[test]
fn test_base_chain_of_an_unknown_id_is_that_id_alone() {
    let hir = HirProgram::new();
    let context = Context::new();
    let cg = codegen(&context, &hir);
    let stray = TypeId::new(UNKNOWN);

    let chain: Vec<TypeId> = base_chain(&cg, stray).collect();

    assert_eq!(chain, [stray]);
}

/// A cycle E0032 reported but did not sever still terminates, each class
/// visited once.
#[test]
fn test_base_chain_of_a_cycle_terminates_without_repeating() {
    let first = TypeId::new(0);
    let second = TypeId::new(1);
    let mut hir = HirProgram::new();
    hir.add_type(class_def("First", Some(second), vec![]));
    hir.add_type(class_def("Second", Some(first), vec![]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let chain: Vec<TypeId> = base_chain(&cg, first).collect();

    assert_eq!(chain, [first, second]);
}

#[test]
fn test_trait_implementers_is_the_stamped_closure() {
    let implementers = vec![TypeId::new(FIRST_CLASS), TypeId::new(THIRD_CLASS)];
    let mut hir = dispatch_hir();
    hir.trait_impl_closure
        .insert(TypeId::new(TRAIT), implementers.clone());
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(trait_implementers(&cg, TypeId::new(TRAIT)), implementers);
}

/// A trait nothing implements has an empty closure, which folds `is` to a
/// constant `false`.
#[test]
fn test_trait_implementers_of_an_unimplemented_trait_is_empty() {
    let hir = dispatch_hir();
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(trait_implementers(&cg, TypeId::new(TRAIT)).is_empty());
}

#[test]
fn test_trait_destroy_fn_is_the_synthesized_function_when_one_exists() {
    let destroy = FunctionId::new(FIRST_ROW);
    let mut hir = dispatch_hir();
    hir.trait_destroy_fns.insert(TypeId::new(TRAIT), destroy);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(trait_destroy_fn(&cg, TypeId::new(TRAIT)), Some(destroy));
}

/// A compilation that skipped the transform keeps the inline switch.
#[test]
fn test_trait_destroy_fn_without_the_transform_is_none() {
    let hir = dispatch_hir();
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(trait_destroy_fn(&cg, TypeId::new(TRAIT)), None);
}

#[test]
fn test_catch_accepts_is_the_stamped_closure() {
    let accepted = vec![
        TypeId::new(FIRST_CLASS),
        TypeId::new(SECOND_CLASS),
        TypeId::new(THIRD_CLASS),
    ];
    let mut hir = dispatch_hir();
    hir.subclass_closure
        .insert(TypeId::new(FIRST_CLASS), accepted.clone());
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(catch_accepts(&cg, TypeId::new(FIRST_CLASS)), accepted);
}

/// A clause always matches at least its own type, even before the closure
/// was stamped.
#[test]
fn test_catch_accepts_without_a_closure_is_the_type_itself() {
    let hir = dispatch_hir();
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(
        catch_accepts(&cg, TypeId::new(SECOND_CLASS)),
        [TypeId::new(SECOND_CLASS)]
    );
}

/// Only exceptions are registered, each under its own id and name, in table
/// order.
#[test]
fn test_exception_registrations_lists_exceptions_only() {
    let mut hir = HirProgram::new();
    hir.add_type(class_def("Plain", None, vec![]));
    let first = hir.add_type(exception("First", None));
    hir.add_type(struct_def("Record"));
    let second = hir.add_type(exception("Second", Some(first)));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(
        exception_registrations(&cg),
        [
            (first.0, "First".to_string()),
            (second.0, "Second".to_string())
        ]
    );
}

#[test]
fn test_exception_registrations_of_a_program_without_exceptions_is_empty() {
    let hir = dispatch_hir();
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(exception_registrations(&cg).is_empty());
}

/// The emitted switch has a fixed case order whatever order the table was
/// filled in.
#[test]
fn test_trait_dispatch_rows_are_sorted_by_class_id() {
    let mut hir = dispatch_hir();
    for class in (FIRST_CLASS..FIRST_CLASS + SORTED_CLASSES).rev() {
        hir.trait_dispatch_rows
            .insert((TypeId::new(TRAIT), TypeId::new(class)), row(FIRST_ROW));
    }
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let rows = trait_dispatch_rows(&cg, TypeId::new(TRAIT), 0, &trait_receiver())
        .expect("complete rows are accepted");

    let classes: Vec<u32> = rows.iter().map(|(class, _)| class.0).collect();
    let expected: Vec<u32> = (FIRST_CLASS..FIRST_CLASS + SORTED_CLASSES).collect();
    assert_eq!(classes, expected);
}

/// The method index selects the slot of every row.
#[test]
fn test_trait_dispatch_rows_pick_the_slot_of_the_method_index() {
    let mut hir = dispatch_hir();
    hir.trait_dispatch_rows.insert(
        (TypeId::new(TRAIT), TypeId::new(FIRST_CLASS)),
        row(FIRST_ROW),
    );
    hir.trait_dispatch_rows.insert(
        (TypeId::new(TRAIT), TypeId::new(THIRD_CLASS)),
        row(THIRD_ROW),
    );
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let first_method = trait_dispatch_rows(&cg, TypeId::new(TRAIT), 0, &trait_receiver())
        .expect("complete rows are accepted");
    let second_method = trait_dispatch_rows(&cg, TypeId::new(TRAIT), 1, &trait_receiver())
        .expect("complete rows are accepted");

    assert_eq!(
        first_method,
        [
            (TypeId::new(FIRST_CLASS), FunctionId::new(FIRST_ROW)),
            (TypeId::new(THIRD_CLASS), FunctionId::new(THIRD_ROW)),
        ]
    );
    assert_eq!(
        second_method,
        [
            (TypeId::new(FIRST_CLASS), FunctionId::new(FIRST_ROW + 1)),
            (TypeId::new(THIRD_CLASS), FunctionId::new(THIRD_ROW + 1)),
        ]
    );
}

/// Another trait's implementers are not this trait's cases.
#[test]
fn test_trait_dispatch_rows_exclude_other_traits() {
    let mut hir = dispatch_hir();
    hir.trait_dispatch_rows.insert(
        (TypeId::new(TRAIT), TypeId::new(FIRST_CLASS)),
        row(FIRST_ROW),
    );
    hir.trait_dispatch_rows.insert(
        (TypeId::new(OTHER_TRAIT), TypeId::new(SECOND_CLASS)),
        row(SECOND_ROW),
    );
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let rows = trait_dispatch_rows(&cg, TypeId::new(TRAIT), 0, &trait_receiver())
        .expect("complete rows are accepted");

    assert_eq!(
        rows,
        [(TypeId::new(FIRST_CLASS), FunctionId::new(FIRST_ROW))]
    );
}

/// A trait with no implementer yields no rows, which the caller reads as an
/// empty switch.
#[test]
fn test_trait_dispatch_rows_of_an_unimplemented_trait_is_empty() {
    let hir = dispatch_hir();
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let rows = trait_dispatch_rows(&cg, TypeId::new(TRAIT), 0, &trait_receiver())
        .expect("no rows is not an error");

    assert!(rows.is_empty());
}

/// A row shorter than the method index is the two phases disagreeing: it is
/// refused rather than dropped from the switch.
#[test]
fn test_trait_dispatch_rows_refuses_a_row_shorter_than_the_method_index() {
    let mut hir = dispatch_hir();
    hir.trait_dispatch_rows.insert(
        (TypeId::new(TRAIT), TypeId::new(FIRST_CLASS)),
        vec![FunctionId::new(FIRST_ROW)],
    );
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let err = trait_dispatch_rows(&cg, TypeId::new(TRAIT), 1, &trait_receiver())
        .expect_err("a short row is refused");

    match err {
        CodegenError::Internal { message } => {
            assert_eq!(message, msg::TRAIT_DISPATCH_ROW_TOO_SHORT);
        }
        other => panic!("expected an internal refusal, got {other:?}"),
    }
}

/// For a trait application only the implementers that bound those arguments
/// stay: another instantiation has a different signature, and a class with
/// no clause binds nothing.
#[test]
fn test_trait_dispatch_rows_of_an_application_keep_only_matching_implementers() {
    let mut hir = dispatch_hir();
    let trait_id = TypeId::new(TRAIT);
    hir.record_trait_edge_args(TraitEdgeArgs {
        class: TypeId::new(FIRST_CLASS),
        trait_id,
        args: vec![HirType::I32],
    });
    hir.record_trait_edge_args(TraitEdgeArgs {
        class: TypeId::new(THIRD_CLASS),
        trait_id,
        args: vec![HirType::I64],
    });
    for (class, first) in [
        (FIRST_CLASS, FIRST_ROW),
        (SECOND_CLASS, SECOND_ROW),
        (THIRD_CLASS, THIRD_ROW),
    ] {
        hir.trait_dispatch_rows
            .insert((trait_id, TypeId::new(class)), row(first));
    }
    let context = Context::new();
    let cg = codegen(&context, &hir);
    let applied = HirType::TraitObject {
        trait_id,
        args: vec![HirType::I32],
    };

    let rows = trait_dispatch_rows(&cg, trait_id, 0, &applied).expect("complete rows are accepted");

    assert_eq!(
        rows,
        [(TypeId::new(FIRST_CLASS), FunctionId::new(FIRST_ROW))]
    );
}

/// A receiver that applies no arguments keeps every implementer.
#[test]
fn test_trait_dispatch_rows_of_an_unapplied_receiver_keep_every_implementer() {
    let mut hir = dispatch_hir();
    let trait_id = TypeId::new(TRAIT);
    hir.record_trait_edge_args(TraitEdgeArgs {
        class: TypeId::new(THIRD_CLASS),
        trait_id,
        args: vec![HirType::I64],
    });
    for (class, first) in [(FIRST_CLASS, FIRST_ROW), (THIRD_CLASS, THIRD_ROW)] {
        hir.trait_dispatch_rows
            .insert((trait_id, TypeId::new(class)), row(first));
    }
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let rows = trait_dispatch_rows(&cg, trait_id, 0, &trait_receiver())
        .expect("complete rows are accepted");

    assert_eq!(rows.len(), 2);
}

#[test]
fn test_has_subclass_is_true_for_a_class_base() {
    let mut hir = HirProgram::new();
    let base = hir.add_type(class_def("Base", None, vec![]));
    let derived = hir.add_type(class_def("Derived", Some(base), vec![]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(has_subclass(&cg, base));
    assert!(!has_subclass(&cg, derived));
}

/// The scan covers the exception circuit, whose bases carry no descendant
/// stamp.
#[test]
fn test_has_subclass_is_true_for_an_exception_base() {
    let mut hir = HirProgram::new();
    let base = hir.add_type(exception("Base", None));
    hir.add_type(exception("Derived", Some(base)));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(has_subclass(&cg, base));
}

/// Implementing a trait is not deriving from it: the trait gains no subclass
/// and keeps its path-aware node.
#[test]
fn test_has_subclass_ignores_a_listed_trait() {
    let mut hir = HirProgram::new();
    let contract = hir.add_type(trait_def("Contract"));
    hir.add_type(class_implementing("Impl", contract));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(!has_subclass(&cg, contract));
}

#[test]
fn test_has_subclass_of_an_unknown_id_is_false() {
    let hir = HirProgram::new();
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(!has_subclass(&cg, TypeId::new(UNKNOWN)));
}
