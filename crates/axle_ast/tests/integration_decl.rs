use axle_ast::*;

// ============ DECLARATION VARIANTS ============

#[test]
fn test_declaration_function() {
    let func = FunctionDecl {
        name: "test".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        body: Block::empty(Span::new(0, 2)),
        throws: vec![],
        is_synchronized: false,
        is_async: false,
        is_native: false,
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
        name: "x".to_string(),
        field_type: AxleType::I32,
        annotations: vec![],
        visibility: Visibility::Private,
        is_shared: false,
        mutability: Mutability::Mutable,
        is_volatile: false,
        span: Span::new(0, 1),
    };

    let strct = StructDecl {
        name: "Point".to_string(),
        fields: vec![field],
        methods: vec![],
        generic_params: vec![],
        implements: vec![],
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
        is_abstract: false,
            name: "MyClass".to_string(),
        base_class: None,
        interfaces: vec![],
        members: vec![],
        generic_params: vec![],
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
        span: Span::new(0, 3),
    };

    let enm = EnumDecl {
        name: "Color".to_string(),
        variants: vec![variant],
    };

    let decl = Declaration::new(DeclarationKind::Enum(enm), Span::new(0, 10), NodeId::new(0));
    assert!(matches!(decl.kind, DeclarationKind::Enum(_)));
}

#[test]
fn test_declaration_interface() {
    let method = InterfaceMethod {
        name: "draw".to_string(),
        params: vec![],
        return_type: AxleType::Void,
        throws: vec![],
        span: Span::new(0, 4),
    };

    let interface = InterfaceDecl {
        name: "Drawable".to_string(),
        methods: vec![method],
        generic_params: vec![],
    };

    let decl = Declaration::new(
        DeclarationKind::Interface(interface),
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(decl.kind, DeclarationKind::Interface(_)));
}

#[test]
fn test_declaration_import() {
    let import_item = ImportItem {
        name: "ArrayList".to_string(),
        alias: None,
        span: Span::new(0, 10),
    };

    let import = ImportDecl {
        items: vec![import_item],
        source: "std/collections".to_string(),
    };

    let decl = Declaration::new(
        DeclarationKind::Import(import),
        Span::new(0, 10),
        NodeId::new(0),
    );
    assert!(matches!(decl.kind, DeclarationKind::Import(_)));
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

