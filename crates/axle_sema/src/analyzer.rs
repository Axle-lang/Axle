//! Semantic analyzer module dispatcher.
//!
//! Audit V4 §18 Phase G.6 final state — only the HIR-first pipeline
//! remains:
//!
//! 1. **Pass 1** — `pass1_declare::collect_declarations` populates the
//!    global `SymbolTable` with every top-level declaration. This is the
//!    only pre-HIR pass still required: the HIR builder's name resolver
//!    starts from a populated symbol table.
//! 2. **HIR builder** — `hir_builder::build_hir[_with_stdlib]` lowers
//!    the AST into typed HIR, running `escape::promote_stack_allocations`,
//!    `type_check` (E0001 / E0008 / E0009 / E0013 / bool-condition /
//!    return-type mismatch), `ownership_check` (E0280/E0281/E0282),
//!    and `exception_check` (E0005) inline. Arity, init-type, operand-
//!    type and break/continue diagnostics live inside the individual
//!    expression and statement lowerers.
//!
//! All of pass2/pass3/pass4/pass5 (~2 900 legacy lines) have retired;
//! their diagnostics are now emitted from the HIR walkers.

#[path = "analyzer/builtins.rs"]
pub mod builtins;
#[path = "analyzer/imports.rs"]
pub mod imports;
#[path = "analyzer/pass1_declare.rs"]
pub mod pass1_declare;

use crate::{SemanticError, SemanticResult, SymbolTable, TypedProgram};
use axle_ast::Program;

/// Semantic analyzer for the Axle compiler.
///
/// The legacy 6-pass pipeline has retired. `Analyzer` now simply
/// builds the global `SymbolTable` (pass 1) and hands the AST over
/// to `hir_builder`, which produces the typed HIR alongside every
/// residual semantic diagnostic.
pub struct Analyzer {
    pub(crate) symbol_table: SymbolTable,
    pub(crate) errors: Vec<SemanticError>,
    /// Caller-supplied stdlib metadata (audit §6.4 / §10). Used by
    /// `collect_stdlib_import` to validate `import X from "std/foo"`.
    pub(crate) stdlib_meta: Option<axle_hir::stdlib_metadata::StdlibMetadata>,
    /// True when compiling a stdlib `.axle` source file. Suppresses
    /// E0014 in the HIR builder for exception types implicitly declared
    /// in stdlib modules (e.g. `IOException`). User code always has
    /// this false.
    pub(crate) is_stdlib_module: bool,
}

impl Analyzer {
    /// Create a new analyzer with built-in functions pre-registered.
    ///
    /// # Errors
    /// Returns accumulated [`SemanticError`]s if built-in registration
    /// fails. A construction-time failure would indicate a compiler
    /// bug (duplicate builtin names); surfaced through [`SemanticResult`]
    /// so [`crate::analyze`] reports it through the normal diagnostic
    /// channel rather than panicking.
    pub fn new() -> SemanticResult<Self> {
        let mut symbol_table = SymbolTable::new();
        self::builtins::register_builtins(&mut symbol_table)?;
        Ok(Self {
            symbol_table,
            errors: Vec::new(),
            stdlib_meta: None,
            is_stdlib_module: false,
        })
    }

    /// Perform complete semantic analysis on a program.
    ///
    /// Runs pass 1 (declaration collection), then the HIR builder.
    /// The HIR builder performs every type / ownership / exception
    /// diagnostic.
    ///
    /// # Errors
    /// Returns every accumulated [`SemanticError`] from pass 1 or
    /// the HIR builder.
    pub fn analyze(&mut self, program: &Program) -> SemanticResult<TypedProgram> {
        self.analyze_inner(program, None)
    }

    /// Like [`Self::analyze`] but the HIR builder runs against the
    /// supplied stdlib metadata instead of the inline fallback
    /// (audit §6.4). Invoked from `axle_cli` once it
    /// `include_bytes!`s the real `stdlib_meta.bin`.
    pub fn analyze_with_stdlib(
        &mut self,
        program: &Program,
        metadata: axle_hir::stdlib_metadata::StdlibMetadata,
    ) -> SemanticResult<TypedProgram> {
        self.analyze_inner(program, Some(metadata))
    }

    fn analyze_inner(
        &mut self,
        program: &Program,
        metadata: Option<axle_hir::stdlib_metadata::StdlibMetadata>,
    ) -> SemanticResult<TypedProgram> {
        if let Some(ref m) = metadata {
            self.stdlib_meta = Some(m.clone());
        }

        self.collect_declarations(program)?;

        if !self.errors.is_empty() {
            return Err(std::mem::take(&mut self.errors));
        }

        let hir_result = if self.is_stdlib_module {
            match &self.stdlib_meta {
                Some(m) => crate::hir_builder::build_hir_for_stdlib_with_metadata(program, m),
                None => crate::hir_builder::build_hir_for_stdlib(program),
            }
        } else {
            match &self.stdlib_meta {
                Some(m) => crate::hir_builder::build_hir_with_stdlib(program, m),
                None => crate::hir_builder::build_hir(program),
            }
        };
        match hir_result {
            Ok(hir) => Ok(TypedProgram::new(program.clone()).with_hir(hir)),
            Err(errors) => Err(errors),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_analyzer_creation() {
        let _analyzer = Analyzer::new().expect("builtin registration must succeed");
    }

    #[test]
    fn analyze_populates_hir_types_and_resolves_call_targets() {
        use axle_ast::declaration::{
            Declaration, DeclarationKind, FunctionDecl, StructDecl, StructField, Visibility,
        };
        use axle_ast::expression::{Expression, ExpressionKind};
        use axle_ast::statement::{Block, Statement, StatementKind};
        use axle_ast::types::AxleType;
        use axle_ast::Mutability;
        use axle_common::{NodeId, Span};
        use axle_hir::{HirCallTarget, HirExprKind, HirTypeDef};

        let sp = || Span::new(0, 1);

        let struct_decl = StructDecl {
            name: "Point".into(),
            fields: vec![
                StructField {
                    name: "x".into(),
                    field_type: AxleType::I32,
                    annotations: vec![],
                    visibility: Visibility::Public,
                    is_shared: false,
                    mutability: Mutability::Mutable,
                    is_volatile: false,
                    span: sp(),
                },
                StructField {
                    name: "y".into(),
                    field_type: AxleType::I32,
                    annotations: vec![],
                    visibility: Visibility::Public,
                    is_shared: false,
                    mutability: Mutability::Mutable,
                    is_volatile: false,
                    span: sp(),
                },
            ],
            methods: vec![],
            generic_params: vec![],
            implements: vec![],
        };
        let helper_fn = FunctionDecl {
            name: "helper".into(),
            params: vec![],
            return_type: AxleType::I64,
            body: Block::new(
                vec![Statement::new(
                    StatementKind::Return(Some(Expression::new(
                        ExpressionKind::IntLiteral(0),
                        sp(),
                        NodeId::new(0),
                    ))),
                    sp(),
                    NodeId::new(0),
                )],
                sp(),
            ),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            is_native: false,
            generic_params: vec![],
        };
        let call = Expression::new(
            ExpressionKind::FunctionCall {
                callee: Box::new(Expression::new(
                    ExpressionKind::Identifier("helper".into()),
                    sp(),
                    NodeId::new(0),
                )),
                args: vec![],
                generic_args: vec![],
            },
            sp(),
            NodeId::new(0),
        );
        let main_fn = FunctionDecl {
            name: "main".into(),
            params: vec![],
            return_type: AxleType::I32,
            body: Block::new(
                vec![
                    Statement::new(StatementKind::Expression(call), sp(), NodeId::new(0)),
                    Statement::new(
                        StatementKind::Return(Some(Expression::new(
                            ExpressionKind::IntLiteral(0),
                            sp(),
                            NodeId::new(0),
                        ))),
                        sp(),
                        NodeId::new(0),
                    ),
                ],
                sp(),
            ),
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            is_native: false,
            generic_params: vec![],
        };
        let program = Program::new(
            vec![
                Declaration::new(DeclarationKind::Struct(struct_decl), sp(), NodeId::new(0)),
                Declaration::new(DeclarationKind::Function(helper_fn), sp(), NodeId::new(0)),
                Declaration::new(DeclarationKind::Function(main_fn), sp(), NodeId::new(0)),
            ],
            sp(),
        );

        let mut analyzer = Analyzer::new().unwrap();
        let tp = analyzer.analyze(&program).expect("analyze should succeed");
        let hir = tp.hir.as_ref().expect("HIR must be attached");

        assert_eq!(hir.types.len(), 1);
        let (_, def) = &hir.types[0];
        let HirTypeDef::Struct { name, fields, .. } = def else {
            panic!("expected Struct def");
        };
        assert_eq!(name, "Point");
        assert_eq!(fields.len(), 2);

        assert_eq!(hir.functions.len(), 2);
        let main = hir.functions.iter().find(|f| f.name == "main").unwrap();
        let helper_id = hir.functions.iter().find(|f| f.name == "helper").unwrap().id;

        let first = &main.body.stmts[0];
        let axle_hir::HirStmtKind::Expression(e) = &first.kind else {
            panic!();
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!();
        };
        let HirCallTarget::Function(fid) = &c.target else {
            panic!();
        };
        assert_eq!(*fid, helper_id);
        assert_eq!(e.ty, axle_hir::HirType::I64);
    }

    #[test]
    fn analyze_attaches_hir_for_simple_program() {
        use axle_ast::declaration::{Declaration, DeclarationKind, FunctionDecl};
        use axle_ast::expression::{Expression, ExpressionKind};
        use axle_ast::statement::{Block, Statement, StatementKind};
        use axle_ast::types::AxleType;
        use axle_common::{NodeId, Span};

        let sp = || Span::new(0, 1);
        let body = Block::new(
            vec![Statement::new(
                StatementKind::Return(Some(Expression::new(
                    ExpressionKind::IntLiteral(0),
                    sp(),
                    NodeId::new(0),
                ))),
                sp(),
                NodeId::new(0),
            )],
            sp(),
        );
        let func = FunctionDecl {
            name: "main".into(),
            params: vec![],
            return_type: AxleType::I32,
            body,
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            is_native: false,
            generic_params: vec![],
        };
        let decl = Declaration::new(DeclarationKind::Function(func), sp(), NodeId::new(0));
        let program = Program::new(vec![decl], sp());

        let mut analyzer = Analyzer::new().unwrap();
        let tp = analyzer.analyze(&program).expect("analyze should succeed");
        let hir = tp.hir.as_ref().expect("HIR must be attached");
        assert_eq!(hir.functions.len(), 1);
        assert_eq!(hir.functions[0].name, "main");
    }
}
