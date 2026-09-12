use axle_ast::*;

// ============ DECLARATION VARIANTS ============

#[test]
fn test_declaration_function() {
    let func = FunctionDecl {
        visibility: Default::default(),
        extern_from: None,
        name: "test".to_string(),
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
        NodeId::new(0),
    );
    assert!(matches!(decl.kind, DeclarationKind::Function(_)));
}

#[test]
fn test_declaration_struct() {
    let field = StructField {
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
        span: Span::new(0, 1),
    };

    let strct = StructDecl {
        name: "Point".to_string(),
        fields: vec![field],
        methods: vec![],
        generic_params: vec![],
        implements: vec![],
        extern_abi: None,
        annotations: vec![],
    };

    let decl = Declaration::new(
        DeclarationKind::Struct(strct),
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(decl.kind, DeclarationKind::Struct(_)));
}

#[test]
fn test_declaration_class() {
    let class = ClassDecl {
        name: "MyClass".to_string(),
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
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(decl.kind, DeclarationKind::Class(_)));
}

#[test]
fn test_declaration_enum() {
    let variant = EnumVariant {
        name: "Red".to_string(),
        fields: vec![],
        discriminant: None,
        span: Span::new(0, 3),
    };

    let enm = EnumDecl {
        name: "Color".to_string(),
        backing: None,
        variants: vec![variant],
        methods: vec![],
        implements: vec![],
    };

    let decl = Declaration::new(DeclarationKind::Enum(enm), Span::new(0, 10), NodeId::new(0));
    assert!(matches!(decl.kind, DeclarationKind::Enum(_)));
}

#[test]
fn test_declaration_trait() {
    let method = TraitMethod {
        name: "draw".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        throws: vec![],
        default_body: None,
        span: Span::new(0, 4),
    };

    let trait_decl = TraitDecl {
        name: "Drawable".to_string(),
        generic_params: vec![],
        supertraits: vec![],
        methods: vec![method],
        impl_self: vec![],
        annotations: Vec::new(),
        span: Span::new(0, 10),
    };

    let decl = Declaration::new(
        DeclarationKind::Trait(trait_decl),
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(decl.kind, DeclarationKind::Trait(_)));
}

#[test]
fn test_declaration_variable() {
    let var = VariableDecl {
        name: "x".to_string(),
        var_type: Some(AxleType::I32),
        mutability: Mutability::Mutable,
        initializer: Some(Expression::new(
            ExpressionKind::IntLiteral(42),
            Span::new(0, 2),
            NodeId::new(0),
        )),
        is_shared: false,
        is_atomic: false,
        is_volatile: false,
        span: Span::dummy(),
    };

    let decl = Declaration::new(
        DeclarationKind::Variable(var),
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(decl.kind, DeclarationKind::Variable(_)));
}
