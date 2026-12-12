//! Attribute kinds.

use crate::tests::annotate::annotation_doors::*;

/// Each kind and the spelling LLVM resolves it by.
const SPELLINGS: &[(AttrKind, &str)] = &[
    (AttrKind::Nounwind, "nounwind"),
    (AttrKind::Noreturn, "noreturn"),
    (AttrKind::Nofree, "nofree"),
    (AttrKind::Nosync, "nosync"),
    (AttrKind::Willreturn, "willreturn"),
    (AttrKind::Mustprogress, "mustprogress"),
    (AttrKind::Inlinehint, "inlinehint"),
    (AttrKind::Alwaysinline, "alwaysinline"),
    (AttrKind::Noinline, "noinline"),
    (AttrKind::Cold, "cold"),
    (AttrKind::Speculatable, "speculatable"),
    (AttrKind::Nonnull, "nonnull"),
    (AttrKind::Noundef, "noundef"),
    (AttrKind::Noalias, "noalias"),
    (AttrKind::ReadonlyParam, "readonly"),
    (AttrKind::WriteonlyParam, "writeonly"),
    (AttrKind::CapturesNone, "captures"),
    (AttrKind::Uwtable, "uwtable"),
];

/// The kinds legal on a function itself.
const FUNCTION_KINDS: &[AttrKind] = &[
    AttrKind::Nounwind,
    AttrKind::Noreturn,
    AttrKind::Nofree,
    AttrKind::Nosync,
    AttrKind::Willreturn,
    AttrKind::Mustprogress,
    AttrKind::Inlinehint,
    AttrKind::Alwaysinline,
    AttrKind::Noinline,
    AttrKind::Cold,
    AttrKind::Speculatable,
    AttrKind::Uwtable,
];

/// A spelling resolves to the id LLVM itself gives that word. A kind routed to a
/// neighbour's spelling would attach another attribute and print as it should.
#[test]
fn test_enum_kind_id_is_the_id_llvm_gives_each_spelling() {
    for (kind, spelling) in SPELLINGS {
        let id = enum_kind_id(*kind);

        assert_ne!(id, 0, "{kind:?} must resolve to a known attribute");
        assert_eq!(
            id,
            Attribute::get_named_enum_kind_id(spelling),
            "{kind:?} must be spelled `{spelling}`"
        );
    }
}

/// Two kinds sharing an id would make one attach the other.
#[test]
fn test_enum_kind_id_is_distinct_for_every_kind() {
    for (index, (first, _)) in SPELLINGS.iter().enumerate() {
        for (second, _) in &SPELLINGS[index + 1..] {
            assert_ne!(
                enum_kind_id(*first),
                enum_kind_id(*second),
                "{first:?} and {second:?} share an id"
            );
        }
    }
}

/// Removing a kind is the inverse of attaching it, for every function-position
/// kind: a removal keyed on another id leaves the attribute in place.
#[test]
fn test_remove_fn_attr_undoes_apply_fn_attr_for_every_function_kind() {
    let ctx = Context::new();
    let module = ctx.open_module("annotation_remove_all");
    for (index, kind) in FUNCTION_KINDS.iter().enumerate() {
        let name = format!("subject_{index}");
        let f = two_ptr_declaration(&ctx, &module, &name);

        apply_fn_attr(ctx.types(), f, *kind);
        assert!(
            declaration_line(&module.ir_text(), &name).contains('#'),
            "{kind:?} must attach"
        );

        remove_fn_attr(f, *kind);
        assert!(
            !declaration_line(&module.ir_text(), &name).contains('#'),
            "{kind:?} must detach"
        );
    }
}
