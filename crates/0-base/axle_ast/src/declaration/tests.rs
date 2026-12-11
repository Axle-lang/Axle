use axle_diagnostics::Span;

use super::*;
use crate::statement::Block;
use crate::types::AxleType;

#[test]
fn test_declaration_creation() {
    let func = FunctionDecl {
        span: Span::dummy(),
        visibility: Default::default(),
        extern_from: None,
        name: "foo".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        return_clause_written: true,
        body: Block::empty(Span::new(0, 0)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
        extern_link: None,
        annotations: Vec::new(),
        is_static: false,
        generic_params: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Function(func),
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert_eq!(decl.id, NodeId::new(0));
}

#[test]
fn test_variable_decl() {
    let var = VariableDecl {
        name: "x".to_string(),
        var_type: Some(AxleType::I32),
        initializer: None,
        mutability: Mutability::Mutable,
        span: Span::dummy(),
    };
    assert_eq!(var.name, "x");
    assert_eq!(var.mutability, Mutability::Mutable);
}

#[test]
fn test_struct_decl() {
    let strct = StructDecl {
        name: "Point".to_string(),
        fields: vec![],
        methods: vec![],
        generic_params: vec![],
        implements: vec![],
        extern_abi: None,
        annotations: vec![],
    };
    assert_eq!(strct.name, "Point");
}

#[test]
fn test_function_decl() {
    let func = FunctionDecl {
        span: Span::dummy(),
        visibility: Default::default(),
        extern_from: None,
        name: "add".to_string(),
        params: vec![
            Parameter {
                name: "a".to_string(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::new(0, 1),
                noalias: false,
            },
            Parameter {
                name: "b".to_string(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::new(2, 3),
                noalias: false,
            },
        ],
        return_type: AxleType::I32,
        return_clause_written: true,
        body: Block::empty(Span::new(0, 0)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
        extern_link: None,
        annotations: Vec::new(),
        is_static: false,
        generic_params: vec![],
    };
    assert_eq!(func.name, "add");
    assert_eq!(func.params.len(), 2);
    assert_eq!(func.return_type, AxleType::I32);
}

#[test]
fn test_class_decl() {
    let class = ClassDecl {
        name: "Animal".to_string(),
        base_class: None,
        traits: vec![],
        members: vec![],
        generic_params: vec![],
        when_blocks: vec![],
        extern_abi: None,
        annotations: Vec::new(),
    };
    assert_eq!(class.name, "Animal");
}

#[test]
fn test_enum_decl() {
    let enm = EnumDecl {
        name: "Status".to_string(),
        backing: None,
        variants: vec![
            EnumVariant {
                name: "Active".to_string(),
                fields: vec![],
                discriminant: None,
                span: Span::new(0, 6),
            },
            EnumVariant {
                name: "Inactive".to_string(),
                fields: vec![],
                discriminant: None,
                span: Span::new(8, 16),
            },
        ],
        methods: vec![],
        implements: vec![],
        raw_conversion: RawConversion::NotOffered,
    };
    assert_eq!(enm.name, "Status");
    assert_eq!(enm.variants.len(), 2);
}

#[test]
fn test_mutability_variants() {
    assert_eq!(Mutability::Mutable, Mutability::Mutable);
    assert_eq!(Mutability::Immutable, Mutability::Immutable);
    assert_ne!(Mutability::Immutable, Mutability::Mutable);
}

#[test]
fn test_generic_param() {
    let param = GenericParam {
        name: "T".to_string(),
        constraints: vec!["Serializable".to_string()],
        constraint_args: vec![vec![]],
        span: Span::new(0, 1),
    };
    assert_eq!(param.name, "T");
    assert_eq!(param.constraints.len(), 1);
}

/// A bound keeps the arguments written on it, and a bound with no recorded
/// entry reads as bare rather than disappearing from the list.
#[test]
fn test_generic_param_bounds_pair_each_name_with_its_arguments() {
    let param = GenericParam {
        name: "T".to_string(),
        constraints: vec!["Iterable".to_string(), "Printable".to_string()],
        constraint_args: vec![vec![AxleType::I32]],
        span: Span::new(0, 1),
    };
    let bounds: Vec<_> = param.bounds().collect();
    assert_eq!(bounds.len(), 2);
    assert_eq!(bounds[0].name, "Iterable");
    assert_eq!(bounds[0].arguments, &[AxleType::I32]);
    assert_eq!(bounds[1].name, "Printable");
    assert!(bounds[1].arguments.is_empty());
}

/// The two questions the ladder answers: what leaves the crate,
/// and how each rung spells itself. The rest of the ordering is stated by
/// the check that reads it, where it has a caller to be right for.
mod visibility_ladder {
    use crate::declaration::Visibility::{Crate, Derived, File, Private, Public};

    #[test]
    fn test_only_pub_crosses_the_crate_boundary() {
        assert!(Public.is_exported());
        for v in [Crate, File, Derived, Private] {
            assert!(!v.is_exported(), "{v} must not leave its crate");
        }
    }

    /// Every rung that has a spelling renders it, and the one that has
    /// none says so rather than naming a keyword the language lacks —
    /// a diagnostic quoting `private` sends the reader looking for it.
    #[test]
    fn test_each_rung_spells_itself_as_the_author_would_write_it() {
        assert_eq!(Public.to_string(), "pub");
        assert_eq!(Crate.to_string(), "pub(crate)");
        assert_eq!(File.to_string(), "pub(file)");
        assert_eq!(Derived.to_string(), "pub(derived)");
        assert_eq!(Private.to_string(), "unmarked");
        assert_eq!(Private.marker(), None, "and nothing to write for it");
    }
}
