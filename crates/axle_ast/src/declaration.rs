use crate::expression::Expression;
use crate::statement::Block;
use crate::types::AxleType;
use axle_common::{NodeId, Span};

/// Field visibility: public, private, or protected
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
    Protected,
}

/// Top-level or block-scoped declaration.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind: DeclarationKind,
    pub span: Span,
    pub id: NodeId,
    pub annotations: Vec<Annotation>,
    pub is_export: bool,
}

impl Declaration {
    pub fn new(kind: DeclarationKind, span: Span, id: NodeId) -> Self {
        Self {
            kind,
            span,
            id,
            annotations: vec![],
            is_export: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum DeclarationKind {
    /// function name(params) : ReturnType throws Exception1, Exception2 { body }
    Function(FunctionDecl),

    /// var name: Type = value;
    Variable(VariableDecl),

    /// struct Name { fields }
    Struct(StructDecl),

    /// class Name extends Base implements I1, I2 { members }
    Class(ClassDecl),

    /// interface Name { methods }
    Interface(InterfaceDecl),

    /// enum Name { variants }
    Enum(EnumDecl),

    /// type Alias = ExistingType;
    TypeAlias(TypeAliasDecl),

    /// import { X, Y } from "module";
    Import(ImportDecl),

    /// export { X, Y };
    ExportList(Vec<ExportItem>),

    /// impl TypeName { methods }
    ImplBlock(ImplBlockDecl),
}

#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    pub body: Block,
    /// Exception types that can be thrown (must be classes extending Exception)
    pub throws: Vec<AxleType>,
    pub is_synchronized: bool,
    pub is_async: bool,
    pub is_native: bool,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub param_type: AxleType,
    pub ownership: OwnershipKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,
    pub constraints: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct VariableDecl {
    pub name: String,
    pub var_type: Option<AxleType>,
    pub initializer: Option<Expression>,
    pub mutability: Mutability,
    pub is_shared: bool,
    pub is_atomic: bool,
    pub is_volatile: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mutability {
    Mutable, // mutable by default
    Const,   // immutable with const keyword
}

/// Ownership kind for function parameters.
/// Inferred from qualifier syntax: `mut<T>`, `own<T>`, `shared<T>`, or default (Borrowed).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OwnershipKind {
    /// Default — read-only borrow, caller retains ownership
    #[default]
    Borrowed,
    /// `mut<T>` — mutable borrow, caller retains ownership
    Mutable,
    /// `own<T>` — ownership transfer, caller loses variable after call
    Owned,
    /// `shared<T>` — reference-counted, multi-accessor
    Shared,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<StructField>,
    pub methods: Vec<FunctionDecl>,
    pub generic_params: Vec<GenericParam>,
    pub implements: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub field_type: AxleType,
    pub annotations: Vec<Annotation>,
    pub visibility: Visibility,
    pub is_shared: bool,
    pub mutability: Mutability,
    pub is_volatile: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub is_abstract: bool,
    pub base_class: Option<AxleType>,
    pub interfaces: Vec<AxleType>,
    pub members: Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(StructField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(Block),
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params: Vec<Parameter>,
    pub body: Block,
    pub super_args: Option<Vec<Expression>>,
}

#[derive(Debug, Clone)]
pub struct InterfaceDecl {
    pub name: String,
    pub methods: Vec<InterfaceMethod>,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethod {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    /// Exception types that can be thrown (must be classes extending Exception)
    pub throws: Vec<AxleType>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<AxleType>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeAliasDecl {
    pub name: String,
    pub target: AxleType,
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub items: Vec<ImportItem>,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct ImportItem {
    pub name: String,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ExportItem {
    pub name: String,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<AnnotationArg>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AnnotationArg {
    /// @GPU(backend="cuda")
    Named { name: String, value: Expression },
    /// @GPU("cuda")
    Positional(Expression),
}

#[derive(Debug, Clone)]
pub struct ImplBlockDecl {
    pub type_name: String,
    pub methods: Vec<FunctionDecl>,
    pub span: Span,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_declaration_creation() {
        let func = FunctionDecl {
            name: "foo".to_string(),
            params: vec![],
            return_type: AxleType::Void,
            body: Block::empty(Span::new(0, 0)),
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
        assert_eq!(decl.id, NodeId::new(0));
        assert!(!decl.is_export);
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
        };
        assert_eq!(strct.name, "Point");
    }

    #[test]
    fn test_function_decl() {
        let func = FunctionDecl {
            name: "add".to_string(),
            params: vec![
                Parameter {
                    name: "a".to_string(),
                    param_type: AxleType::I32,
                    ownership: OwnershipKind::Borrowed,
                    span: Span::new(0, 1),
                },
                Parameter {
                    name: "b".to_string(),
                    param_type: AxleType::I32,
                    ownership: OwnershipKind::Borrowed,
                    span: Span::new(2, 3),
                },
            ],
            return_type: AxleType::I32,
            body: Block::empty(Span::new(0, 0)),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            is_native: false,
            generic_params: vec![],
        };
        assert_eq!(func.name, "add");
        assert_eq!(func.params.len(), 2);
        assert_eq!(func.return_type, AxleType::I32);
    }

    #[test]
    fn test_class_decl() {
        let class = ClassDecl {
            is_abstract: false,
            name: "Animal".to_string(),
            base_class: None,
            interfaces: vec![],
            members: vec![],
            generic_params: vec![],
        };
        assert_eq!(class.name, "Animal");
    }

    #[test]
    fn test_import_decl() {
        let import = ImportDecl {
            items: vec![ImportItem {
                name: "sqrt".to_string(),
                alias: None,
                span: Span::dummy(),
            }],
            source: "math".to_string(),
        };
        assert_eq!(import.items.len(), 1);
        assert_eq!(import.source, "math");
    }

    #[test]
    fn test_enum_decl() {
        let enm = EnumDecl {
            name: "Status".to_string(),
            variants: vec![
                EnumVariant {
                    name: "Active".to_string(),
                    fields: vec![],
                    span: Span::new(0, 6),
                },
                EnumVariant {
                    name: "Inactive".to_string(),
                    fields: vec![],
                    span: Span::new(8, 16),
                },
            ],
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
}
