use axle_ast::*;

// ============================================================================
// Declaration Tests
// ============================================================================

#[test]
fn test_decl_function_simple() {
    let func = FunctionDecl {
        visibility: Default::default(),
        extern_from: None,
        name: "hello".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        return_clause_written: true,
        body: Block::empty(Span::new(0, 2)),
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
        NodeId::new(1),
    );
    assert_eq!(decl.id, NodeId::new(1));
}

#[test]
fn test_decl_function_with_params() {
    let params = vec![
        Parameter {
            name: "x".to_string(),
            param_type: AxleType::I32,
            ownership: OwnershipKind::Borrowed,
            span: Span::new(0, 0),
            noalias: false,
        },
        Parameter {
            name: "y".to_string(),
            param_type: AxleType::I32,
            ownership: OwnershipKind::Borrowed,
            span: Span::new(0, 0),
            noalias: false,
        },
    ];
    let func = FunctionDecl {
        visibility: Default::default(),
        extern_from: None,
        name: "add".to_string(),
        params,
        return_type: AxleType::I32,
        return_clause_written: true,
        body: Block::empty(Span::new(0, 2)),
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
        Span::new(0, 20),
        NodeId::new(2),
    );
    assert!(matches!(decl.kind, DeclarationKind::Function(ref f) if f.params.len() == 2));
}

#[test]
fn test_decl_variable() {
    let var = VariableDecl {
        name: "count".to_string(),
        var_type: Some(AxleType::I32),
        initializer: Some(Expression::new(
            ExpressionKind::IntLiteral(0),
            Span::new(15, 16),
            NodeId::new(0),
        )),
        mutability: Mutability::Mutable,
        is_shared: false,
        is_atomic: false,
        is_volatile: false,
        span: Span::dummy(),
    };
    let decl = Declaration::new(
        DeclarationKind::Variable(var),
        Span::new(0, 16),
        NodeId::new(3),
    );
    assert!(matches!(decl.kind, DeclarationKind::Variable(_)));
}

#[test]
fn test_decl_struct_simple() {
    let struct_decl = StructDecl {
        name: "Point".to_string(),
        fields: vec![],
        methods: vec![],
        generic_params: vec![],
        implements: vec![],
        extern_abi: None,
        annotations: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Struct(struct_decl),
        Span::new(0, 15),
        NodeId::new(4),
    );
    assert!(matches!(decl.kind, DeclarationKind::Struct(ref s) if s.name == "Point"));
}

#[test]
fn test_decl_struct_with_fields() {
    let field1 = StructField {
        is_static: false,
        name: "x".to_string(),
        field_type: AxleType::I32,
        annotations: vec![],
        visibility: Visibility::Private,
        is_shared: false,
        mutability: Mutability::Mutable,
        is_volatile: false,
        is_readonly: false,
        default: None,
        span: Span::new(18, 19),
    };
    let field2 = StructField {
        is_static: false,
        name: "y".to_string(),
        field_type: AxleType::I32,
        annotations: vec![],
        visibility: Visibility::Private,
        is_shared: false,
        mutability: Mutability::Mutable,
        is_volatile: false,
        is_readonly: false,
        default: None,
        span: Span::new(24, 25),
    };
    let struct_decl = StructDecl {
        name: "Point2D".to_string(),
        fields: vec![field1, field2],
        methods: vec![],
        generic_params: vec![],
        implements: vec![],
        extern_abi: None,
        annotations: vec![],
    };
    let decl = Declaration::new(
        DeclarationKind::Struct(struct_decl),
        Span::new(0, 27),
        NodeId::new(5),
    );
    assert!(matches!(decl.kind, DeclarationKind::Struct(ref s) if s.fields.len() == 2));
}

#[test]
fn test_decl_class_simple() {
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
    let decl = Declaration::new(
        DeclarationKind::Class(class),
        Span::new(0, 15),
        NodeId::new(6),
    );
    assert!(matches!(decl.kind, DeclarationKind::Class(ref c) if c.name == "Animal"));
}

#[test]
fn test_decl_class_with_base() {
    let class = ClassDecl {
        name: "Dog".to_string(),
        base_class: Some(AxleType::Named {
            name: "Animal".to_string(),
            generic_args: vec![],
            is_dyn: false,
        }),
        traits: vec![],
        members: vec![],
        generic_params: vec![],
        when_blocks: vec![],
        is_exception: false,
        extern_abi: None,
        annotations: Vec::new(),
    };
    let decl = Declaration::new(
        DeclarationKind::Class(class),
        Span::new(0, 20),
        NodeId::new(7),
    );
    assert!(matches!(
        decl.kind,
        DeclarationKind::Class(ref c) if c.base_class.is_some()
    ));
}

#[test]
fn test_decl_trait() {
    let trait_decl = TraitDecl {
        name: "Drawable".to_string(),
        generic_params: vec![],
        supertraits: vec![],
        methods: vec![],
        impl_self: vec![],
        annotations: Vec::new(),
        span: Span::new(0, 20),
    };
    let decl = Declaration::new(
        DeclarationKind::Trait(trait_decl),
        Span::new(0, 20),
        NodeId::new(8),
    );
    assert!(matches!(decl.kind, DeclarationKind::Trait(_)));
}

#[test]
fn test_decl_enum() {
    let var_a = EnumVariant {
        name: "A".to_string(),
        fields: vec![],
        discriminant: None,
        span: Span::new(0, 0),
    };
    let var_b = EnumVariant {
        name: "B".to_string(),
        fields: vec![AxleType::I32],
        discriminant: None,
        span: Span::new(0, 0),
    };
    let enm = EnumDecl {
        name: "Result".to_string(),
        backing: None,
        variants: vec![var_a, var_b],
        methods: vec![],
        implements: vec![],
    };
    let decl = Declaration::new(DeclarationKind::Enum(enm), Span::new(0, 20), NodeId::new(9));
    assert!(matches!(
        decl.kind,
        DeclarationKind::Enum(ref e) if e.variants.len() == 2
    ));
}

#[test]
fn test_decl_type_alias() {
    let alias = TypeAliasDecl {
        name: "StringList".to_string(),
        target: AxleType::Array {
            element_type: Box::new(AxleType::String),
            size: None,
        },
    };
    let decl = Declaration::new(
        DeclarationKind::TypeAlias(alias),
        Span::new(0, 25),
        NodeId::new(10),
    );
    assert!(matches!(decl.kind, DeclarationKind::TypeAlias(_)));
}

#[test]
fn test_generic_param_simple() {
    let param = GenericParam {
        name: "T".to_string(),
        constraints: vec![],
        span: Span::new(0, 1),
    };
    assert_eq!(param.name, "T");
}

#[test]
fn test_generic_param_with_constraints() {
    let param = GenericParam {
        name: "T".to_string(),
        constraints: vec!["Serializable".to_string(), "Cloneable".to_string()],
        span: Span::new(0, 1),
    };
    assert_eq!(param.constraints.len(), 2);
}

#[test]
fn test_constructor_decl() {
    let ctor = ConstructorDecl {
        params: vec![],
        throws: vec![],
        body: Block::empty(Span::new(0, 2)),
    };
    assert!(ctor.params.is_empty());
    assert!(ctor.throws.is_empty());
}

#[test]
fn test_program_creation() {
    let decl = Declaration::new(
        DeclarationKind::Variable(VariableDecl {
            name: "x".to_string(),
            var_type: Some(AxleType::I32),
            initializer: None,
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: Span::dummy(),
        }),
        Span::new(0, 5),
        NodeId::new(1),
    );
    let program = Program::new(vec![decl], Span::new(0, 5));
    assert_eq!(program.declarations.len(), 1);
}

// ============================================================================
