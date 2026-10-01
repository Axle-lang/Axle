use super::{walk_block, walk_expression, walk_type, AstVisitor};
use crate::declaration::{
    Annotation, AnnotationArg, ClassDecl, ClassMember, Declaration, DeclarationKind, EnumDecl,
    ExceptionDecl, FunctionDecl, ImplSelfBody, StructDecl, TraitDecl, TypePattern,
};
use crate::program::Program;

pub fn walk_program(visitor: &mut dyn AstVisitor, program: &Program) {
    visitor.visit_program(program);
    for decl in &program.declarations {
        walk_declaration(visitor, decl);
    }
}

pub fn walk_declaration(visitor: &mut dyn AstVisitor, decl: &Declaration) {
    visitor.visit_declaration(decl);
    match &decl.kind {
        DeclarationKind::Function(f) => walk_function(visitor, f),
        DeclarationKind::Class(c) => walk_class(visitor, c),
        DeclarationKind::Exception(e) => walk_exception(visitor, e),
        DeclarationKind::Struct(s) => walk_struct(visitor, s),
        DeclarationKind::Trait(t) => walk_trait(visitor, t),
        DeclarationKind::Enum(e) => walk_enum(visitor, e),
        DeclarationKind::Variable(v) => {
            if let Some(ty) = &v.var_type {
                walk_type(visitor, ty);
            }
            if let Some(init) = &v.initializer {
                walk_expression(visitor, init);
            }
        }
        DeclarationKind::TypeAlias(ta) => {
            walk_type(visitor, &ta.target);
        }
        DeclarationKind::Use(u) => visitor.visit_use(u),
    }
    for ann in &decl.annotations {
        walk_annotation(visitor, ann);
    }
}

pub fn walk_function(visitor: &mut dyn AstVisitor, func: &FunctionDecl) {
    visitor.visit_function(func);
    for param in &func.params {
        walk_type(visitor, &param.param_type);
    }
    walk_type(visitor, &func.return_type);
    walk_block(visitor, &func.body);
}

/// The member bodies a `class` and an `exception` declare alike — the body
/// grammar the two share, walked once so neither can drift from the other.
fn walk_class_members(visitor: &mut dyn AstVisitor, members: &[ClassMember]) {
    for member in members {
        match member {
            ClassMember::Field(field) => {
                walk_type(visitor, &field.field_type);
            }
            ClassMember::Method(method) => {
                walk_function(visitor, method);
            }
            ClassMember::Constructor(ctor) => {
                for param in &ctor.params {
                    walk_type(visitor, &param.param_type);
                }
                walk_block(visitor, &ctor.body);
            }
            ClassMember::Destructor(body) => {
                walk_block(visitor, body);
            }
        }
    }
}

pub fn walk_exception(visitor: &mut dyn AstVisitor, exception: &ExceptionDecl) {
    visitor.visit_exception(exception);
    // The header's type references, for the same reason a class's are walked:
    // `exception E : Base, Trait` names real types, and a pass collecting every
    // mention (LSP hover, a bound walk) must see them — the trait entries
    // included, since the refusal that meets them needs their spans.
    if let Some(base) = &exception.base {
        walk_type(visitor, base);
    }
    for trait_ref in &exception.traits {
        walk_type(visitor, trait_ref);
    }
    walk_class_members(visitor, &exception.members);
}

pub fn walk_class(visitor: &mut dyn AstVisitor, class: &ClassDecl) {
    visitor.visit_class(class);
    // The class header's type references — `class Foo : Base implements A, B`
    // — are real type mentions any pass collecting every type reference (an
    // LSP hover / bound-verification walk) must see. Skipping them drops the
    // base-class and trait type subtrees from the walk entirely.
    if let Some(base_class) = &class.base_class {
        walk_type(visitor, base_class);
    }
    for trait_ref in &class.traits {
        walk_type(visitor, trait_ref);
    }
    walk_class_members(visitor, &class.members);
    // `when T: … { fn … }` conditional methods are real bodies gated on a
    // bound; a walk that skipped them would silently miss their parameter
    // / return types and statements (e.g. an LSP or bound-verification
    // pass walking the AST).
    for when_block in &class.when_blocks {
        for method in &when_block.methods {
            walk_function(visitor, method);
        }
    }
}

pub fn walk_struct(visitor: &mut dyn AstVisitor, strct: &StructDecl) {
    visitor.visit_struct(strct);
    for method in &strct.methods {
        walk_function(visitor, method);
    }
    for field in &strct.fields {
        walk_type(visitor, &field.field_type);
    }
}

pub fn walk_trait(visitor: &mut dyn AstVisitor, trait_decl: &TraitDecl) {
    visitor.visit_trait(trait_decl);
    // Supertraits are listed after `:` (`trait Display : Show`); each is a
    // real type reference an LSP / bound-verification pass must see.
    for supertrait in &trait_decl.supertraits {
        walk_type(visitor, supertrait);
    }
    for method in &trait_decl.methods {
        for param in &method.params {
            walk_type(visitor, &param.param_type);
        }
        walk_type(visitor, &method.return_type);
        for thrown in &method.throws {
            walk_type(visitor, thrown);
        }
        if let Some(body) = &method.default_body {
            walk_block(visitor, body);
        }
    }
    // The central `impl Self { Type => body }` table: each branch carries a
    // type pattern (with real type references) and either an inline
    // expression or block body. A walk that skipped them would miss those
    // sub-nodes entirely.
    for branch in &trait_decl.impl_self {
        walk_type_pattern(visitor, &branch.pattern);
        match &branch.body {
            ImplSelfBody::Expr(expr) => walk_expression(visitor, expr),
            ImplSelfBody::Block(block) => walk_block(visitor, block),
            // Delegation names a function and `unsupported` carries only a
            // message string — neither holds a walkable sub-node.
            ImplSelfBody::Delegate(_) | ImplSelfBody::Unsupported(_) => {}
        }
    }
}

/// Walk the type references held by a type-level pattern — the left side of
/// an `impl Self` branch or a `match type` arm. `Wildcard` holds none; the
/// other forms carry one or more bound types sema must resolve.
pub fn walk_type_pattern(visitor: &mut dyn AstVisitor, pattern: &TypePattern) {
    match pattern {
        TypePattern::Type(ty) => walk_type(visitor, ty),
        TypePattern::AnyOf(types) => {
            for ty in types {
                walk_type(visitor, ty);
            }
        }
        TypePattern::Wildcard => {}
        TypePattern::WildcardWhere(bounds) => {
            for bound in bounds {
                walk_type(visitor, bound);
            }
        }
    }
}

pub fn walk_enum(visitor: &mut dyn AstVisitor, enum_decl: &EnumDecl) {
    visitor.visit_enum(enum_decl);
    // `enum E : i32` — the backing integer type is a real type reference
    // controlling the tag width; a walk that skipped it never sees it.
    if let Some(backing) = &enum_decl.backing {
        walk_type(visitor, backing);
    }
    for variant in &enum_decl.variants {
        for field in &variant.fields {
            walk_type(visitor, field);
        }
        // `Red = 5` — the explicit discriminant initializer is a real
        // sub-expression sema (and any `AstVisitor`-based pass) must see.
        if let Some(discriminant) = &variant.discriminant {
            walk_expression(visitor, discriminant);
        }
    }
    // Inherent enum methods (`enum E { … fn area(self): i32 {…} }`) are real
    // bodies mirroring the struct-body method path; a walk that skipped them
    // would miss their parameter / return types and statements entirely,
    // exactly as `walk_struct` walks `strct.methods`.
    for method in &enum_decl.methods {
        walk_function(visitor, method);
    }
}

pub fn walk_annotation(visitor: &mut dyn AstVisitor, annotation: &Annotation) {
    visitor.visit_annotation(annotation);
    for arg in &annotation.args {
        match arg {
            AnnotationArg::Named { name: _, value } => {
                walk_expression(visitor, value);
            }
            AnnotationArg::Positional(value) => {
                walk_expression(visitor, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{NodeId, OwnershipKind};
    use axle_diagnostics::Span;

    use super::*;
    use crate::declaration::{
        AnnotationArg, ClassMember, ConstructorDecl, EnumVariant, GenericParam, ImplSelfBody,
        ImplSelfBranch, Mutability, Parameter, StructField, TraitMethod, Visibility, WhenBlock,
    };
    use crate::declaration::{TypeAliasDecl, UseDecl, UseTree, VariableDecl};
    use crate::expression::{Expression, ExpressionKind};
    use crate::pattern::Pattern;
    use crate::statement::{Block, Statement, StatementKind};
    use crate::types::AxleType;

    /// Records one tag per `visit_*` call, in call order. `visit_type`
    /// embeds the type's own `Display` rendering; the composite-node
    /// visitors embed the name the test gave that node — enough for two
    /// differently-shaped declarations to never produce the same sequence.
    #[derive(Default)]
    struct DeclRecorder {
        events: Vec<String>,
    }

    fn expr_int(n: i128) -> Expression {
        Expression::new(
            ExpressionKind::IntLiteral(n),
            Span::new(0, 1),
            NodeId::new(0),
        )
    }

    impl AstVisitor for DeclRecorder {
        fn visit_program(&mut self, _: &Program) {
            self.events.push("program".to_string());
        }
        fn visit_declaration(&mut self, decl: &Declaration) {
            let tag = match &decl.kind {
                DeclarationKind::Function(f) => format!("decl_fn:{}", f.name),
                DeclarationKind::Class(c) => format!("decl_class:{}", c.name),
                DeclarationKind::Exception(e) => format!("decl_exception:{}", e.name),
                DeclarationKind::Struct(s) => format!("decl_struct:{}", s.name),
                DeclarationKind::Trait(t) => format!("decl_trait:{}", t.name),
                DeclarationKind::Enum(e) => format!("decl_enum:{}", e.name),
                DeclarationKind::Variable(v) => format!("decl_var:{}", v.name),
                DeclarationKind::TypeAlias(ta) => format!("decl_alias:{}", ta.name),
                DeclarationKind::Use(_) => "decl_use".to_string(),
            };
            self.events.push(tag);
        }
        fn visit_function(&mut self, func: &FunctionDecl) {
            self.events.push(format!("func:{}", func.name));
        }
        fn visit_class(&mut self, class: &ClassDecl) {
            self.events.push(format!("class:{}", class.name));
        }
        fn visit_exception(&mut self, exception: &ExceptionDecl) {
            self.events.push(format!("exception:{}", exception.name));
        }
        fn visit_struct(&mut self, strct: &StructDecl) {
            self.events.push(format!("struct:{}", strct.name));
        }
        fn visit_trait(&mut self, trait_decl: &TraitDecl) {
            self.events.push(format!("trait:{}", trait_decl.name));
        }
        fn visit_enum(&mut self, enum_decl: &EnumDecl) {
            self.events.push(format!("enum:{}", enum_decl.name));
        }
        fn visit_use(&mut self, _use_decl: &UseDecl) {
            self.events.push("use".to_string());
        }
        fn visit_statement(&mut self, _: &crate::statement::Statement) {
            self.events.push("stmt".to_string());
        }
        fn visit_expression(&mut self, expr: &Expression) {
            let tag = match &expr.kind {
                ExpressionKind::IntLiteral(n) => n.to_string(),
                ExpressionKind::Identifier(s) => s.clone(),
                _ => "?".to_string(),
            };
            self.events.push(format!("expr:{}", tag));
        }
        fn visit_type(&mut self, ty: &AxleType) {
            self.events.push(format!("type:{}", ty));
        }
        fn visit_block(&mut self, block: &Block) {
            self.events
                .push(format!("block:{}", block.statements.len()));
        }
        fn visit_pattern(&mut self, _pattern: &Pattern) {
            self.events.push("pattern".to_string());
        }
        fn visit_annotation(&mut self, annotation: &Annotation) {
            self.events.push(format!("annotation:{}", annotation.name));
        }
    }

    fn empty_function(name: &str) -> FunctionDecl {
        FunctionDecl {
            visibility: Default::default(),
            extern_from: None,
            name: name.to_string(),
            params: vec![],
            return_type: AxleType::Void,
            return_clause_written: true,
            body: Block::empty(Span::new(0, 1)),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            extern_link: None,
            is_inline: false,
            is_static: false,
            generic_params: vec![],
            annotations: Vec::new(),
        }
    }

    fn param(name: &str, ty: AxleType) -> Parameter {
        Parameter {
            name: name.to_string(),
            param_type: ty,
            ownership: OwnershipKind::Borrowed,
            span: Span::new(0, 1),
            noalias: false,
        }
    }

    #[test]
    fn test_walk_program_visits_program_then_each_declaration_in_order() {
        let d1 = Declaration::new(
            DeclarationKind::Function(empty_function("a")),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let d2 = Declaration::new(
            DeclarationKind::Function(empty_function("b")),
            Span::new(0, 1),
            NodeId::new(1),
        );
        let program = Program::new(vec![d1, d2], Span::new(0, 1));
        let mut v = DeclRecorder::default();
        walk_program(&mut v, &program);
        assert_eq!(
            v.events,
            vec![
                "program".to_string(),
                "decl_fn:a".to_string(),
                "func:a".to_string(),
                "type:void".to_string(),
                "block:0".to_string(),
                "decl_fn:b".to_string(),
                "func:b".to_string(),
                "type:void".to_string(),
                "block:0".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_program_empty_visits_program_marker_only() {
        let program = Program::empty(Span::new(0, 1));
        let mut v = DeclRecorder::default();
        walk_program(&mut v, &program);
        assert_eq!(v.events, vec!["program".to_string()]);
    }

    #[test]
    fn test_walk_declaration_dispatches_annotations_after_the_kind() {
        let mut decl = Declaration::new(
            DeclarationKind::Variable(VariableDecl {
                name: "x".to_string(),
                var_type: Some(AxleType::I32),
                initializer: Some(expr_int(1)),
                mutability: Mutability::Mutable,
                is_shared: false,
                is_atomic: false,
                is_volatile: false,
                span: Span::new(0, 1),
            }),
            Span::new(0, 1),
            NodeId::new(0),
        );
        decl.annotations = vec![Annotation {
            name: "GPU".to_string(),
            args: vec![AnnotationArg::Positional(expr_int(2))],
            span: Span::new(0, 1),
        }];
        let mut v = DeclRecorder::default();
        walk_declaration(&mut v, &decl);
        assert_eq!(
            v.events,
            vec![
                "decl_var:x".to_string(),
                "type:i32".to_string(),
                "expr:1".to_string(),
                "annotation:GPU".to_string(),
                "expr:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_declaration_type_alias_visits_target_type() {
        let decl = Declaration::new(
            DeclarationKind::TypeAlias(TypeAliasDecl {
                name: "Id".to_string(),
                target: AxleType::I64,
            }),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = DeclRecorder::default();
        walk_declaration(&mut v, &decl);
        assert_eq!(
            v.events,
            vec!["decl_alias:Id".to_string(), "type:i64".to_string()]
        );
    }

    #[test]
    fn test_walk_declaration_use_dispatches_to_visit_use_with_no_recursion() {
        let decl = Declaration::new(
            DeclarationKind::Use(UseDecl {
                path: vec![],
                tree: UseTree::Leaf {
                    name: "io".to_string(),
                    alias: None,
                    span: Span::new(0, 1),
                },
                span: Span::new(0, 1),
            }),
            Span::new(0, 1),
            NodeId::new(0),
        );
        let mut v = DeclRecorder::default();
        walk_declaration(&mut v, &decl);
        assert_eq!(v.events, vec!["decl_use".to_string(), "use".to_string()]);
    }

    #[test]
    fn test_walk_function_visits_param_types_then_return_type_then_body() {
        let mut func = empty_function("add");
        func.params = vec![param("a", AxleType::I32), param("b", AxleType::F64)];
        func.return_type = AxleType::Boolean;
        func.body = Block::new(
            vec![Statement::new(
                StatementKind::Expression(expr_int(9)),
                Span::new(0, 1),
                NodeId::new(0),
            )],
            Span::new(0, 1),
        );
        let mut v = DeclRecorder::default();
        walk_function(&mut v, &func);
        assert_eq!(
            v.events,
            vec![
                "func:add".to_string(),
                "type:i32".to_string(),
                "type:f64".to_string(),
                "type:bool".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:9".to_string(),
            ]
        );
    }

    /// `FunctionDecl::throws` is never walked, unlike `TraitMethod::throws`
    /// a few tests below. Any pass collecting type references purely
    /// through `AstVisitor` misses a free function's declared exception
    /// set. Locks in the current gap; see the mirrored gap test in
    /// `walk_statements.rs` for the constructor / catch-clause cases.
    #[test]
    fn test_walk_function_throws_not_walked_documents_gap() {
        let mut func = empty_function("risky");
        func.throws = vec![AxleType::Named {
            name: "RiskyException".to_string(),
            generic_args: vec![],
            is_dyn: false,
        }];
        let mut v = DeclRecorder::default();
        walk_function(&mut v, &func);
        assert!(
            !v.events.iter().any(|e| e.contains("RiskyException")),
            "FunctionDecl::throws became reachable; update this test alongside the fix"
        );
    }

    #[test]
    fn test_walk_class_visits_field_method_constructor_and_destructor_members_in_order() {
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
        let method = empty_function("area");
        let ctor = ConstructorDecl {
            params: vec![param("x", AxleType::I32)],
            throws: vec![],
            body: Block::empty(Span::new(0, 1)),
        };
        let dtor = Block::new(
            vec![Statement::new(
                StatementKind::Expression(expr_int(5)),
                Span::new(0, 1),
                NodeId::new(0),
            )],
            Span::new(0, 1),
        );
        let class = ClassDecl {
            name: "Shape".to_string(),
            base_class: None,
            traits: vec![],
            members: vec![
                ClassMember::Field(field),
                ClassMember::Method(method),
                ClassMember::Constructor(ctor),
                ClassMember::Destructor(dtor),
            ],
            generic_params: vec![],
            when_blocks: vec![],
            extern_abi: None,
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_class(&mut v, &class);
        assert_eq!(
            v.events,
            vec![
                "class:Shape".to_string(),
                "type:i32".to_string(),  // field
                "func:area".to_string(), // method
                "type:void".to_string(), // method return type
                "block:0".to_string(),   // method body
                "type:i32".to_string(),  // constructor param
                "block:0".to_string(),   // constructor body
                "block:1".to_string(),   // destructor body
                "stmt".to_string(),
                "expr:5".to_string(),
            ]
        );
    }

    /// The `when T: … { fn … }` conditional-method groups are real bodies
    /// gated on a generic bound. This test proves the walk descends into
    /// them: it is the anti-regression check for the `for when_block in
    /// &class.when_blocks` loop in `walk_class` — deleting that loop turns
    /// this test red without touching anything else.
    #[test]
    fn test_walk_class_visits_when_block_methods() {
        let class = ClassDecl {
            name: "Box".to_string(),
            base_class: None,
            traits: vec![],
            members: vec![],
            generic_params: vec![GenericParam {
                name: "T".to_string(),
                constraints: vec![],
                span: Span::new(0, 1),
            }],
            when_blocks: vec![WhenBlock {
                type_param: "T".to_string(),
                bounds: vec!["Ord".to_string()],
                methods: vec![empty_function("compare")],
                span: Span::new(0, 1),
            }],
            extern_abi: None,
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_class(&mut v, &class);
        assert_eq!(
            v.events,
            vec![
                "class:Box".to_string(),
                "func:compare".to_string(),
                "type:void".to_string(),
                "block:0".to_string(),
            ]
        );
    }

    /// The class header carries real type references: `class Dog : Animal
    /// implements Speaks, Runs`. This proves the walk descends into
    /// `base_class` then each entry of `traits`, in order, before the
    /// members — deleting either descent in `walk_class` turns this red.
    #[test]
    fn test_walk_class_visits_base_class_then_traits_before_members() {
        let class = ClassDecl {
            name: "Dog".to_string(),
            base_class: Some(AxleType::Named {
                name: "Animal".to_string(),
                generic_args: vec![],
                is_dyn: false,
            }),
            traits: vec![
                AxleType::Named {
                    name: "Speaks".to_string(),
                    generic_args: vec![],
                    is_dyn: false,
                },
                AxleType::Named {
                    name: "Runs".to_string(),
                    generic_args: vec![],
                    is_dyn: false,
                },
            ],
            members: vec![ClassMember::Field(StructField {
                is_static: false,
                name: "age".to_string(),
                field_type: AxleType::I32,
                annotations: vec![],
                visibility: Visibility::Private,
                is_shared: false,
                mutability: Mutability::Mutable,
                is_volatile: false,
                is_readonly: false,
                default: None,
                span: Span::new(0, 1),
            })],
            generic_params: vec![],
            when_blocks: vec![],
            extern_abi: None,
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_class(&mut v, &class);
        assert_eq!(
            v.events,
            vec![
                "class:Dog".to_string(),
                "type:Animal".to_string(), // base_class
                "type:Speaks".to_string(), // first trait
                "type:Runs".to_string(),   // second trait
                "type:i32".to_string(),    // field member
            ]
        );
    }

    #[test]
    fn test_walk_class_with_no_members_or_when_blocks_visits_marker_only() {
        let class = ClassDecl {
            name: "Empty".to_string(),
            base_class: None,
            traits: vec![],
            members: vec![],
            generic_params: vec![],
            when_blocks: vec![],
            extern_abi: None,
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_class(&mut v, &class);
        assert_eq!(v.events, vec!["class:Empty".to_string()]);
    }

    /// The exception header carries real type references, exactly as a class's
    /// does: `exception Boom : Base, Loggable`. This proves the walk descends
    /// into `base` then each entry of `traits`, in order, before the members —
    /// deleting either descent in `walk_exception` turns this red.
    #[test]
    fn test_walk_exception_visits_base_then_traits_before_members() {
        let exception = ExceptionDecl {
            name: "Boom".to_string(),
            base: Some(AxleType::Named {
                name: "Base".to_string(),
                generic_args: vec![],
                is_dyn: false,
            }),
            traits: vec![
                AxleType::Named {
                    name: "Loggable".to_string(),
                    generic_args: vec![],
                    is_dyn: false,
                },
                AxleType::Named {
                    name: "Retryable".to_string(),
                    generic_args: vec![],
                    is_dyn: false,
                },
            ],
            members: vec![ClassMember::Field(StructField {
                is_static: false,
                name: "code".to_string(),
                field_type: AxleType::I32,
                annotations: vec![],
                visibility: Visibility::Private,
                is_shared: false,
                mutability: Mutability::Mutable,
                is_volatile: false,
                is_readonly: false,
                default: None,
                span: Span::new(0, 1),
            })],
            generic_params: vec![],
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_exception(&mut v, &exception);
        assert_eq!(
            v.events,
            vec![
                "exception:Boom".to_string(),
                "type:Base".to_string(),      // base
                "type:Loggable".to_string(),  // first trait
                "type:Retryable".to_string(), // second trait
                "type:i32".to_string(),       // field member
            ]
        );
    }

    /// An exception that declares nothing but its name visits its marker and
    /// stops — no header descent to run, no members to walk.
    #[test]
    fn test_walk_exception_with_no_header_or_members_visits_marker_only() {
        let exception = ExceptionDecl {
            name: "Empty".to_string(),
            base: None,
            traits: vec![],
            members: vec![],
            generic_params: vec![],
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_exception(&mut v, &exception);
        assert_eq!(v.events, vec!["exception:Empty".to_string()]);
    }

    #[test]
    fn test_walk_struct_visits_methods_then_fields() {
        let strct = StructDecl {
            name: "Point".to_string(),
            fields: vec![
                StructField {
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
                },
                StructField {
                    is_static: false,
                    name: "y".to_string(),
                    field_type: AxleType::F32,
                    annotations: vec![],
                    visibility: Visibility::Private,
                    is_shared: false,
                    mutability: Mutability::Mutable,
                    is_volatile: false,
                    is_readonly: false,
                    default: None,
                    span: Span::new(0, 1),
                },
            ],
            methods: vec![empty_function("norm")],
            generic_params: vec![],
            implements: vec![],
            extern_abi: None,
            annotations: vec![],
        };
        let mut v = DeclRecorder::default();
        walk_struct(&mut v, &strct);
        assert_eq!(
            v.events,
            vec![
                "struct:Point".to_string(),
                "func:norm".to_string(),
                "type:void".to_string(),
                "block:0".to_string(),
                "type:i32".to_string(),
                "type:f32".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_trait_visits_supertraits_methods_and_impl_self_table_in_order() {
        let trait_decl = TraitDecl {
            name: "Speak".to_string(),
            generic_params: vec![],
            supertraits: vec![AxleType::Named {
                name: "Show".to_string(),
                generic_args: vec![],
                is_dyn: false,
            }],
            methods: vec![TraitMethod {
                name: "speak".to_string(),
                params: vec![param("volume", AxleType::I32)],
                return_type: AxleType::String,
                throws: vec![AxleType::Named {
                    name: "SpeakError".to_string(),
                    generic_args: vec![],
                    is_dyn: false,
                }],
                default_body: Some(Block::new(
                    vec![Statement::new(
                        StatementKind::Expression(expr_int(3)),
                        Span::new(0, 1),
                        NodeId::new(0),
                    )],
                    Span::new(0, 1),
                )),
                span: Span::new(0, 1),
            }],
            impl_self: vec![ImplSelfBranch {
                pattern: TypePattern::Type(AxleType::I32),
                body: ImplSelfBody::Expr(expr_int(11)),
                span: Span::new(0, 1),
            }],
            span: Span::new(0, 1),
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_trait(&mut v, &trait_decl);
        assert_eq!(
            v.events,
            vec![
                "trait:Speak".to_string(),
                "type:Show".to_string(),       // supertrait
                "type:i32".to_string(),        // method param
                "type:String".to_string(),     // method return type
                "type:SpeakError".to_string(), // method throws
                "block:1".to_string(),         // method default body
                "stmt".to_string(),
                "expr:3".to_string(),
                "type:i32".to_string(), // impl_self pattern
                "expr:11".to_string(),  // impl_self Expr body
            ]
        );
    }

    #[test]
    fn test_walk_trait_impl_self_block_body_visits_the_block() {
        let trait_decl = TraitDecl {
            name: "Zero".to_string(),
            generic_params: vec![],
            supertraits: vec![],
            methods: vec![],
            impl_self: vec![ImplSelfBranch {
                pattern: TypePattern::Wildcard,
                body: ImplSelfBody::Block(Block::new(
                    vec![Statement::new(
                        StatementKind::Expression(expr_int(1)),
                        Span::new(0, 1),
                        NodeId::new(0),
                    )],
                    Span::new(0, 1),
                )),
                span: Span::new(0, 1),
            }],
            span: Span::new(0, 1),
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_trait(&mut v, &trait_decl);
        assert_eq!(
            v.events,
            vec![
                "trait:Zero".to_string(),
                "block:1".to_string(),
                "stmt".to_string(),
                "expr:1".to_string(),
            ]
        );
    }

    /// `Delegate` and `Unsupported` carry only a string; walking them must
    /// not attempt to descend into a nonexistent sub-node.
    #[test]
    fn test_walk_trait_impl_self_delegate_and_unsupported_carry_no_walkable_child() {
        let trait_decl = TraitDecl {
            name: "Delegated".to_string(),
            generic_params: vec![],
            supertraits: vec![],
            methods: vec![],
            impl_self: vec![
                ImplSelfBranch {
                    pattern: TypePattern::Wildcard,
                    body: ImplSelfBody::Delegate("otherFn".to_string()),
                    span: Span::new(0, 1),
                },
                ImplSelfBranch {
                    pattern: TypePattern::Wildcard,
                    body: ImplSelfBody::Unsupported("nope".to_string()),
                    span: Span::new(0, 1),
                },
            ],
            span: Span::new(0, 1),
            annotations: Vec::new(),
        };
        let mut v = DeclRecorder::default();
        walk_trait(&mut v, &trait_decl);
        assert_eq!(v.events, vec!["trait:Delegated".to_string()]);
    }

    #[test]
    fn test_walk_type_pattern_any_of_visits_every_alternative() {
        let pattern = TypePattern::AnyOf(vec![AxleType::I8, AxleType::I16, AxleType::I32]);
        let mut v = DeclRecorder::default();
        walk_type_pattern(&mut v, &pattern);
        assert_eq!(
            v.events,
            vec![
                "type:i8".to_string(),
                "type:i16".to_string(),
                "type:i32".to_string()
            ]
        );
    }

    #[test]
    fn test_walk_type_pattern_wildcard_visits_nothing() {
        let mut v = DeclRecorder::default();
        walk_type_pattern(&mut v, &TypePattern::Wildcard);
        assert!(v.events.is_empty());
    }

    #[test]
    fn test_walk_type_pattern_wildcard_where_visits_every_bound() {
        let pattern = TypePattern::WildcardWhere(vec![AxleType::I32, AxleType::Boolean]);
        let mut v = DeclRecorder::default();
        walk_type_pattern(&mut v, &pattern);
        assert_eq!(
            v.events,
            vec!["type:i32".to_string(), "type:bool".to_string()]
        );
    }

    #[test]
    fn test_walk_enum_visits_each_variant_field_type_in_order() {
        let enum_decl = EnumDecl {
            name: "Shape".to_string(),
            backing: None,
            variants: vec![
                EnumVariant {
                    name: "Circle".to_string(),
                    fields: vec![AxleType::F64],
                    discriminant: None,
                    span: Span::new(0, 1),
                },
                EnumVariant {
                    name: "Rect".to_string(),
                    fields: vec![AxleType::F64, AxleType::F64],
                    discriminant: None,
                    span: Span::new(0, 1),
                },
            ],
            methods: vec![],
            implements: vec![],
        };
        let mut v = DeclRecorder::default();
        walk_enum(&mut v, &enum_decl);
        assert_eq!(
            v.events,
            vec![
                "enum:Shape".to_string(),
                "type:f64".to_string(),
                "type:f64".to_string(),
                "type:f64".to_string(),
            ]
        );
    }

    /// Inherent enum methods are real bodies. This proves the walk descends
    /// into them: it is the anti-regression check for the `for method in
    /// &enum_decl.methods` loop in `walk_enum` — deleting that loop turns
    /// this test red without touching anything else, exactly like the
    /// struct-method and `when`-block-method walks.
    #[test]
    fn test_walk_enum_visits_inherent_methods() {
        let enum_decl = EnumDecl {
            name: "Dir".to_string(),
            backing: None,
            variants: vec![],
            methods: vec![empty_function("opposite")],
            implements: vec![],
        };
        let mut v = DeclRecorder::default();
        walk_enum(&mut v, &enum_decl);
        assert_eq!(
            v.events,
            vec![
                "enum:Dir".to_string(),
                "func:opposite".to_string(),
                "type:void".to_string(),
                "block:0".to_string(),
            ]
        );
    }

    /// `enum Color : i32 { Red = 5, Green }` carries a backing type and an
    /// explicit discriminant initializer. This proves the walk descends into
    /// `backing` then each present `variant.discriminant` — deleting either
    /// descent in `walk_enum` turns this red. A variant with no discriminant
    /// (`Green`) contributes no event.
    #[test]
    fn test_walk_enum_visits_backing_type_then_variant_discriminants() {
        let enum_decl = EnumDecl {
            name: "Color".to_string(),
            backing: Some(AxleType::I32),
            variants: vec![
                EnumVariant {
                    name: "Red".to_string(),
                    fields: vec![],
                    discriminant: Some(expr_int(5)),
                    span: Span::new(0, 1),
                },
                EnumVariant {
                    name: "Green".to_string(),
                    fields: vec![],
                    discriminant: None,
                    span: Span::new(0, 1),
                },
            ],
            methods: vec![],
            implements: vec![],
        };
        let mut v = DeclRecorder::default();
        walk_enum(&mut v, &enum_decl);
        assert_eq!(
            v.events,
            vec![
                "enum:Color".to_string(),
                "type:i32".to_string(), // backing
                "expr:5".to_string(),   // Red discriminant
            ]
        );
    }

    #[test]
    fn test_walk_enum_with_no_variants_visits_marker_only() {
        let enum_decl = EnumDecl {
            name: "Empty".to_string(),
            backing: None,
            variants: vec![],
            methods: vec![],
            implements: vec![],
        };
        let mut v = DeclRecorder::default();
        walk_enum(&mut v, &enum_decl);
        assert_eq!(v.events, vec!["enum:Empty".to_string()]);
    }

    #[test]
    fn test_walk_annotation_visits_named_and_positional_arg_values_in_order() {
        let annotation = Annotation {
            name: "GPU".to_string(),
            args: vec![
                AnnotationArg::Named {
                    name: "backend".to_string(),
                    value: expr_int(1),
                },
                AnnotationArg::Positional(expr_int(2)),
            ],
            span: Span::new(0, 1),
        };
        let mut v = DeclRecorder::default();
        walk_annotation(&mut v, &annotation);
        assert_eq!(
            v.events,
            vec![
                "annotation:GPU".to_string(),
                "expr:1".to_string(),
                "expr:2".to_string(),
            ]
        );
    }

    #[test]
    fn test_walk_annotation_with_no_args_visits_marker_only() {
        let annotation = Annotation {
            name: "Inline".to_string(),
            args: vec![],
            span: Span::new(0, 1),
        };
        let mut v = DeclRecorder::default();
        walk_annotation(&mut v, &annotation);
        assert_eq!(v.events, vec!["annotation:Inline".to_string()]);
    }
}
