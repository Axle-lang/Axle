/// Fast declaration indexing (Pass 0)
///
/// Quick linear scan of the program to collect all top-level declarations
/// before any resolution work. Detects duplicate declarations early.

use axle_ast::{Declaration, DeclarationKind, Program, Span};
use std::collections::HashMap;

/// Location of a declaration in the source
#[derive(Debug, Clone)]
pub struct DeclLocation {
    pub name: String,
    pub span: Span,
}

/// Fast index of all top-level declarations, keyed by name
#[derive(Debug, Clone)]
pub struct DeclarationIndex {
    pub functions: HashMap<String, DeclLocation>,
    pub structs: HashMap<String, DeclLocation>,
    pub classes: HashMap<String, DeclLocation>,
    pub enums: HashMap<String, DeclLocation>,
    pub global_vars: HashMap<String, DeclLocation>,
}

impl DeclarationIndex {
    /// Build a declaration index from a program with duplicate detection
    pub fn build(program: &Program) -> crate::SemanticResult<Self> {
        let mut index = Self {
            functions: HashMap::new(),
            structs: HashMap::new(),
            classes: HashMap::new(),
            enums: HashMap::new(),
            global_vars: HashMap::new(),
        };

        for decl in &program.declarations {
            match &decl.kind {
                DeclarationKind::Function(f) => {
                    let loc = DeclLocation {
                        name: f.name.clone(),
                        span: decl.span,
                    };
                    if index.functions.insert(f.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: function '{}'", f.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Struct(s) => {
                    let loc = DeclLocation {
                        name: s.name.clone(),
                        span: decl.span,
                    };
                    if index.structs.insert(s.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: struct '{}'", s.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Class(c) => {
                    let loc = DeclLocation {
                        name: c.name.clone(),
                        span: decl.span,
                    };
                    if index.classes.insert(c.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: class '{}'", c.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Enum(e) => {
                    let loc = DeclLocation {
                        name: e.name.clone(),
                        span: decl.span,
                    };
                    if index.enums.insert(e.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: enum '{}'", e.name),
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Variable(v) => {
                    let loc = DeclLocation {
                        name: v.name.clone(),
                        span: decl.span,
                    };
                    if index.global_vars.insert(v.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::new(
                            crate::ErrorCode::E0003,
                            format!("Duplicate declaration: variable '{}'", v.name),
                            decl.span,
                        )]);
                    }
                }
                _ => {}
            }
        }

        Ok(index)
    }

    /// Get all declared names (for debugging)
    pub fn get_all_names(&self) -> Vec<String> {
        self.functions
            .keys()
            .chain(self.structs.keys())
            .chain(self.classes.keys())
            .chain(self.enums.keys())
            .chain(self.global_vars.keys())
            .cloned()
            .collect()
    }

    /// Check if a name is declared (any category)
    pub fn contains(&self, name: &str) -> bool {
        self.functions.contains_key(name)
            || self.structs.contains_key(name)
            || self.classes.contains_key(name)
            || self.enums.contains_key(name)
            || self.global_vars.contains_key(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        use axle_ast::{DeclarationKind, FunctionDecl, Parameter};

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
