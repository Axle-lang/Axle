/// Fast declaration indexing (Phase 0 — Pre-flight Validation)
///
/// Quick linear scan of the program to collect all top-level declarations
/// before any resolution work. Detects duplicate declarations early, enabling
/// fail-fast on duplicate symbols before expensive passes (type checking, inference).
///
/// Called at the beginning of semantic analysis as Phase 0 to validate program
/// structure before Pass 1 (declaration collection in symbol table).

use axle_ast::{DeclarationKind, Program, Span};
use std::collections::HashMap;

/// Source location of a declaration.
/// The declaration name is the HashMap key; this struct only stores the span.
#[derive(Debug, Clone)]
pub struct DeclLocation {
    pub span: Span,
}

/// Fast index of all top-level declarations, keyed by name.
/// Populated during Phase 0 (pre-flight validation) to enable duplicate detection
/// before expensive type-checking passes.
#[derive(Debug, Clone)]
pub struct DeclarationIndex {
    pub functions: HashMap<String, DeclLocation>,
    pub structs: HashMap<String, DeclLocation>,
    pub classes: HashMap<String, DeclLocation>,
    pub interfaces: HashMap<String, DeclLocation>,
    pub enums: HashMap<String, DeclLocation>,
    pub type_aliases: HashMap<String, DeclLocation>,
    pub global_vars: HashMap<String, DeclLocation>,
}

impl DeclarationIndex {
    /// Build a declaration index from a program with duplicate detection.
    ///
    /// This is called during Phase 0 (pre-flight validation) of semantic analysis
    /// to detect duplicate top-level declarations early, before heavy lifting.
    pub fn build(program: &Program) -> crate::SemanticResult<Self> {
        let mut index = Self {
            functions: HashMap::new(),
            structs: HashMap::new(),
            classes: HashMap::new(),
            interfaces: HashMap::new(),
            enums: HashMap::new(),
            type_aliases: HashMap::new(),
            global_vars: HashMap::new(),
        };

        for decl in &program.declarations {
            match &decl.kind {
                DeclarationKind::Function(f) => {
                    let loc = DeclLocation { span: decl.span };
                    if index.functions.insert(f.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: function '{}'", f.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Struct(s) => {
                    let loc = DeclLocation { span: decl.span };
                    if index.structs.insert(s.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: struct '{}'", s.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Class(c) => {
                    let loc = DeclLocation { span: decl.span };
                    if index.classes.insert(c.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: class '{}'", c.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Enum(e) => {
                    let loc = DeclLocation { span: decl.span };
                    if index.enums.insert(e.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: enum '{}'", e.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Variable(v) => {
                    let loc = DeclLocation { span: decl.span };
                    if index.global_vars.insert(v.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: variable '{}'", v.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Interface(i) => {
                    let loc = DeclLocation { span: decl.span };
                    if index.interfaces.insert(i.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: interface '{}'", i.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::TypeAlias(t) => {
                    let loc = DeclLocation { span: decl.span };
                    if index.type_aliases.insert(t.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: type alias '{}'", t.name),
                            decl.span,
                        )]);
                    }
                }
                _ => {}
            }
        }

        Ok(index)
    }

    /// Get all declared names (for debugging and testing), sorted for determinism.
    pub fn get_all_names(&self) -> Vec<String> {
        let mut names = self.functions
            .keys()
            .chain(self.structs.keys())
            .chain(self.classes.keys())
            .chain(self.interfaces.keys())
            .chain(self.enums.keys())
            .chain(self.type_aliases.keys())
            .chain(self.global_vars.keys())
            .cloned()
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// Check if a name is declared (any category).
    /// Useful for validation and testing.
    pub fn contains(&self, name: &str) -> bool {
        self.functions.contains_key(name)
            || self.structs.contains_key(name)
            || self.classes.contains_key(name)
            || self.interfaces.contains_key(name)
            || self.enums.contains_key(name)
            || self.type_aliases.contains_key(name)
            || self.global_vars.contains_key(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Declaration;

    #[test]
    fn test_empty_program() {
        let program = axle_ast::Program {
            declarations: vec![],
            span: Span::dummy(),
        };
        let index = DeclarationIndex::build(&program).unwrap();
        assert_eq!(index.functions.len(), 0);
        assert_eq!(index.structs.len(), 0);
    }

    #[test]
    fn test_duplicate_detection() {
        use axle_ast::{DeclarationKind, FunctionDecl};

        let func1 = Declaration {
            kind: DeclarationKind::Function(FunctionDecl {
                name: "foo".to_string(),
                params: vec![],
                return_type: axle_ast::AxleType::Void,
                body: axle_ast::Block {
                    statements: vec![],
                    span: Span::dummy(),
                },
                throws: vec![],
                is_synchronized: false,
                is_async: false,
                is_native: false,
                generic_params: vec![],
            }),
            span: Span::dummy(),
            id: axle_ast::NodeId::new(0),
            annotations: vec![],
            is_export: false,
        };

        let func2 = Declaration {
            kind: DeclarationKind::Function(FunctionDecl {
                name: "foo".to_string(),
                params: vec![],
                return_type: axle_ast::AxleType::Void,
                body: axle_ast::Block {
                    statements: vec![],
                    span: Span::dummy(),
                },
                throws: vec![],
                is_synchronized: false,
                is_async: false,
                is_native: false,
                generic_params: vec![],
            }),
            span: Span::dummy(),
            id: axle_ast::NodeId::new(1),
            annotations: vec![],
            is_export: false,
        };

        let program = axle_ast::Program {
            declarations: vec![func1, func2],
            span: Span::dummy(),
        };

        let result = DeclarationIndex::build(&program);
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("Duplicate"));
    }
}
