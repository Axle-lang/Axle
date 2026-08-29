use super::*;
use crate::statement::Block;
use crate::types::AxleType;
use axle_diagnostics::Span;

#[test]
fn test_declaration_creation() {
    let func = FunctionDecl {
        extern_from: None,
        name: "foo".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        body: Block::empty(Span::new(0, 0)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
        extern_link: None,
        annotations: Vec::new(),
        is_inline: false,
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
        is_shared: false,
        is_atomic: false,
        is_volatile: false,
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
        body: Block::empty(Span::new(0, 0)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
        extern_link: None,
        annotations: Vec::new(),
        is_inline: false,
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
        is_exception: false,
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
    };
    assert_eq!(enm.name, "Status");
    assert_eq!(enm.variants.len(), 2);
}

#[test]
fn test_mutability_variants() {
    assert_eq!(Mutability::Mutable, Mutability::Mutable);
    assert_eq!(Mutability::Const, Mutability::Const);
    assert_ne!(Mutability::Const, Mutability::Mutable);
}

#[test]
fn test_generic_param() {
    let param = GenericParam {
        name: "T".to_string(),
        constraints: vec!["Serializable".to_string()],
        span: Span::new(0, 1),
    };
    assert_eq!(param.name, "T");
    assert_eq!(param.constraints.len(), 1);
}

/// The ladder, as a table. Four of the five rungs nest — a wider one
/// grants everything a narrower one does — and `protected` sits outside
/// that nesting because it names types, not places.
mod visibility_ladder {
    use crate::Visibility::{Crate, File, Private, Protected, Public};

    #[test]
    fn test_only_pub_crosses_the_crate_boundary() {
        assert!(Public.is_exported());
        for v in [Crate, File, Protected, Private] {
            assert!(!v.is_exported(), "{v} must not leave its crate");
        }
    }

    #[test]
    fn test_pub_and_pub_crate_reach_every_file_of_the_crate() {
        for v in [Public, Crate] {
            assert!(v.reaches_crate(), "{v} reaches the crate");
        }
        for v in [File, Protected, Private] {
            assert!(!v.reaches_crate(), "{v} stops short of the crate");
        }
    }

    /// `protected` grants nothing to a neighbour — the divergence from
    /// Java, where the same word also opens the package.
    #[test]
    fn test_protected_does_not_reach_its_own_file() {
        assert!(!Protected.reaches_file());
        assert!(!Private.reaches_file());
        for v in [File, Crate, Public] {
            assert!(v.reaches_file(), "{v} reaches its file");
        }
    }

    #[test]
    fn test_each_rung_spells_itself_as_the_author_would_write_it() {
        assert_eq!(Public.to_string(), "pub");
        assert_eq!(Crate.to_string(), "pub(crate)");
        assert_eq!(File.to_string(), "pub(file)");
        assert_eq!(Protected.to_string(), "protected");
        assert_eq!(Private.to_string(), "private");
    }
}
