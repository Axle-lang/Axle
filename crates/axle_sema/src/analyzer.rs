//! Semantic analyzer module dispatcher.
//!
//! Coordinator that runs the numbered semantic passes:
//! - Pass 1 — declaration collection (pass1_declare module)
//! - Pass 2 — type checking (pass2_typecheck + pass2_resolution)
//! - Pass 3 — type inference / AST walking (pass3_typeinfer + pass3_typewalk)
//! - Pass 4 — exception checking (pass4_exceptions — currently stub)
//! - Pass 5 — ownership / memory (pass5_ownership)
//!
//! Helpers used across passes: [`builtins`], [`context`], [`imports`],
//! [`iter_element`], [`synthesize_class_members`].

#[path = "analyzer/imports.rs"]
pub mod imports;
#[path = "analyzer/pass1_declare.rs"]
pub mod pass1_declare;
#[path = "analyzer/pass2_typecheck/mod.rs"]
pub mod pass2_typecheck;
#[path = "analyzer/pass3_typeinfer.rs"]
pub mod pass3_typeinfer;
// pass3_typewalk retired (audit V4 §18 Phase G.5) — its only role
// was populating AST `resolved_type` for consumers (pass4_exceptions,
// pass5_ownership) that have since moved to HIR. `infer_expr_type`
// (from pass3_typeinfer) is kept alive because pass2_resolution /
// pass2_typecheck still depend on it for intra-pass type checking.
// pass4_exceptions retired (audit V4 §18 Phase G.4) — E0005 now fires
// from hir_builder::exception_check on the finished HIR.
#[path = "analyzer/iter_element.rs"]
pub mod iter_element;
#[path = "analyzer/builtins.rs"]
pub mod builtins;
#[path = "analyzer/pass2_resolution/mod.rs"]
pub mod pass2_resolution;
// pass5_ownership retired (audit V4 §18 Phase G.3) — its diagnostics
// (E0280 / E0281) now fire from hir_builder::ownership_check on the
// finished HIR instead of walking the AST.
#[path = "analyzer/context.rs"]
pub mod context;
#[path = "analyzer/synthesize_class_members.rs"]
pub mod synthesize_class_members;

use crate::{
    SemanticError, SemanticResult, Symbol, SymbolKind, SymbolTable,
    TypedProgram,
};
use crate::ir::{CallGraph, FieldResolution};
use crate::analyzer::context::{ClassCtx, FunctionCtx, LoopCtx, ThrowCtx};
use axle_ast::{AxleType, Mutability, Program};

/// Semantic analyzer for the Axle compiler.
///
/// Runs the six legacy passes (declaration collection, class-member
/// synthesis, type check, type inference, exception check, ownership
/// pass) and then drives `hir_builder::build_hir` to produce the HIR.
///
/// Errors are accumulated across passes so multiple diagnostics can be
/// reported in a single compilation attempt. Call [`Analyzer::analyze`] to
/// run all passes and obtain a [`TypedProgram`] or the accumulated errors.
///
/// The legacy passes will be retired in audit V4 Phase G; at that
/// point the HIR builder becomes the only lowering path.
pub struct Analyzer {
    pub(crate) symbol_table: SymbolTable,
    pub(crate) errors: Vec<SemanticError>,
    /// Enclosing-function contexts (top = innermost function being analysed).
    /// Empty at global scope. See [`FunctionCtx`](context::FunctionCtx).
    pub(crate) function_ctx_stack: Vec<FunctionCtx>,
    /// Enclosing `throw` expression contexts. When non-empty, undefined
    /// function calls are tolerated as implicit exception constructors.
    pub(crate) throw_ctx_stack: Vec<ThrowCtx>,
    /// Enclosing loop contexts. When non-empty, `break` / `continue`
    /// are legal.
    pub(crate) loop_ctx_stack: Vec<LoopCtx>,
    /// Enclosing class contexts. When non-empty, `this` resolves to
    /// `Pointer(Named { name: top.name, .. })`.
    pub(crate) class_ctx_stack: Vec<ClassCtx>,
    /// Call graph populated during Pass 2 (one entry per FunctionCall NodeId).
    pub(crate) call_graph: CallGraph,
    /// Field resolution populated during Pass 2 (one entry per FieldAccess NodeId).
    pub(crate) field_resolution: FieldResolution,
    /// Caller-supplied stdlib metadata (audit §6.4 / §10). When
    /// present, `collect_stdlib_import` uses its module list to
    /// validate `import X from "std/foo"` — no hardcoded module
    /// list survives in sema. `None` means no metadata was
    /// injected (typical unit-test setup); import validation is
    /// skipped in that case.
    pub(crate) stdlib_meta: Option<axle_hir::stdlib_metadata::StdlibMetadata>,
    /// True when compiling a stdlib `.axle` source file. Suppresses
    /// the E0014 diagnostic in the HIR builder for exception types
    /// like `IOException` that are "implicit" in stdlib modules
    /// (declared semantically but not as explicit class declarations
    /// in the same file). User code always has this false.
    pub(crate) is_stdlib_module: bool,
}

impl Analyzer {
    /// Create a new analyzer with built-in functions pre-registered.
    ///
    /// Registers all standard built-in functions (print, println, exit, sleep, now)
    /// into the global scope.
    ///
    /// # Errors
    /// Returns accumulated [`SemanticError`]s if built-in registration fails.
    /// Construction-time failure would indicate a compiler bug (duplicate
    /// builtin names), but we surface it as [`SemanticResult`] rather than
    /// panicking so the caller — typically [`crate::analyze`] — can report
    /// it through the normal diagnostic channel.
    pub fn new() -> SemanticResult<Self> {
        let mut symbol_table = SymbolTable::new();
        self::builtins::register_builtins(&mut symbol_table)?;
        Ok(Self {
            symbol_table,
            errors: Vec::new(),
            function_ctx_stack: Vec::new(),
            throw_ctx_stack: Vec::new(),
            loop_ctx_stack: Vec::new(),
            class_ctx_stack: Vec::new(),
            call_graph: CallGraph::new(),
            field_resolution: FieldResolution::new(),
            stdlib_meta: None,
            is_stdlib_module: false,
        })
    }

    /// Push a new function-context frame (entering a function body).
    pub(crate) fn push_function_ctx(&mut self, return_type: AxleType) {
        self.function_ctx_stack.push(FunctionCtx { return_type });
    }

    /// Pop the innermost function-context frame.
    pub(crate) fn pop_function_ctx(&mut self) {
        self.function_ctx_stack.pop();
    }

    /// Return type expected by the currently-analysed function, if any.
    pub(crate) fn current_return_type(&self) -> Option<&AxleType> {
        self.function_ctx_stack.last().map(|f| &f.return_type)
    }

    /// Enter a `throw` expression context.
    pub(crate) fn push_throw_ctx(&mut self) {
        self.throw_ctx_stack.push(ThrowCtx);
    }

    /// Leave the innermost `throw` expression context.
    pub(crate) fn pop_throw_ctx(&mut self) {
        self.throw_ctx_stack.pop();
    }

    /// True when at least one `throw` context frame is active.
    pub(crate) fn in_throw_context(&self) -> bool {
        !self.throw_ctx_stack.is_empty()
    }

    /// Enter a loop body — enables `break` / `continue`.
    pub(crate) fn push_loop_ctx(&mut self) {
        self.loop_ctx_stack.push(LoopCtx);
    }

    /// Leave the innermost loop body.
    pub(crate) fn pop_loop_ctx(&mut self) {
        self.loop_ctx_stack.pop();
    }

    /// True when at least one loop frame is active.
    pub(crate) fn in_loop(&self) -> bool {
        !self.loop_ctx_stack.is_empty()
    }

    /// Name of the innermost enclosing class, if any.
    ///
    /// `class_ctx_stack` is currently never pushed — the legacy passes
    /// that would have maintained it (check_types inside a ClassDecl
    /// body) have been rewritten to use symbol-table lookups instead.
    /// Retained because `pass3_typeinfer::infer_expression_type` still
    /// queries this when resolving `this.field` references — removing
    /// it is a sub-task of the Phase G pass3 retirement.
    pub(crate) fn current_class_name(&self) -> Option<&str> {
        self.class_ctx_stack.last().map(|c| c.name.as_str())
    }

    /// Register function parameters in the current scope.
    ///
    /// Duplicates are tolerated silently (via `define_if_absent`) so that
    /// Pass 2 and Pass 3 can share the same helper without cascading
    /// duplicate-name errors across passes. A separate
    /// [`Self::check_unique_param_names`] emits E0001 exactly once per
    /// duplicate, from Pass 2 only.
    ///
    /// The parameter's `OwnershipKind` drives its mutability:
    ///   - `mut<T>`    → Mutable (caller granted exclusive write access)
    ///   - anything else (Borrowed / Owned / Shared) → Const
    pub(crate) fn register_function_params(
        &mut self,
        func: &axle_ast::FunctionDecl,
    ) {
        use axle_ast::OwnershipKind;
        for param in &func.params {
            let mutability = match param.ownership {
                OwnershipKind::Mutable => Mutability::Mutable,
                _ => Mutability::Const,
            };
            let param_symbol = Symbol {
                name: param.name.clone(),
                kind: SymbolKind::Parameter,
                symbol_type: param.param_type.clone(),
                span: param.span,
                mutability,
                is_shared: false,
                is_initialized: true,
            };
            self.symbol_table.define_if_absent(param_symbol);
        }
    }

    /// Emit E0001 for any duplicate parameter name in `func.params`.
    ///
    /// Runs only from Pass 2 — Pass 3 trusts Pass 2 to have validated.
    pub(crate) fn check_unique_param_names(&mut self, func: &axle_ast::FunctionDecl) {
        use std::collections::HashSet;
        let mut seen: HashSet<&str> = HashSet::new();
        for param in &func.params {
            if !seen.insert(param.name.as_str()) {
                self.errors.push(SemanticError::new(
                    crate::error::ErrorCode::E0001,
                    format!("Duplicate parameter name '{}'", param.name),
                    param.span,
                ));
            }
        }
    }

    /// Check if a type exists: built-in types valid, Named types validated against symbol table.
    fn type_exists(&self, ty: &AxleType, span: axle_ast::Span) -> Result<(), SemanticError> {
        if ty.is_builtin() {
            return Ok(());
        }

        match ty {
            AxleType::Named { name, generic_args } => {
                // Built-in generic type wrappers recognized by name
                if name == "atomic" || name == "ptr" {
                    for arg in generic_args {
                        self.type_exists(arg, span)?;
                    }
                    return Ok(());
                }
                self.symbol_table.lookup(name).map(|_| ())
                    .ok_or_else(|| SemanticError::undefined_type(name, span))
            }
            AxleType::Array { element_type, .. } => {
                self.type_exists(element_type, span)
            }
            AxleType::Tuple(types) => {
                types.iter().try_for_each(|t| self.type_exists(t, span))
            }
            AxleType::Function { params, return_type, .. } => {
                params.iter().try_for_each(|p| self.type_exists(p, span))?;
                self.type_exists(return_type, span)
            }
            AxleType::Pointer(inner) | AxleType::Nullable(inner)
            | AxleType::Future(inner) | AxleType::AsyncFuture(inner) => {
                self.type_exists(inner, span)
            }
            _ => Err(SemanticError::new(
                crate::error::ErrorCode::E0014,
                format!("Unknown type: {:?}", ty),
                span,
            )),
        }
    }

    /// Perform complete semantic analysis on a program.
    ///
    /// Runs passes in order:
    /// 0. Pre-flight validation — detect duplicate top-level declarations early
    /// 1. Declaration collection — all top-level symbols registered
    /// 2. Type checking — statement and expression types verified + resolved_type populated
    /// 3. Type inference — `auto` variable types resolved (stub, phase 05)
    /// 4. Exception checking — throw/catch consistency (stub, phase 05)
    /// 5. Backfill identifier types — populate type_map for codegen
    ///
    /// Sema mutates a local clone of the input program so that the owned
    /// `TypedProgram.program` carries `resolved_type` on every expression
    /// (Phase A invariant: `resolved_type` is the primary source of truth).
    ///
    /// # Errors
    /// Returns all accumulated [`SemanticError`]s if any pass produced errors.
    /// Errors from different passes can be returned together.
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
        // Pin the metadata on `self` so the legacy passes (notably
        // `imports::collect_stdlib_import`) can validate module
        // names against the embedded catalog.
        if let Some(ref m) = metadata {
            self.stdlib_meta = Some(m.clone());
        }

        // Clone needed: legacy passes mutate the AST (synthesize_class_members
        // appends synthetic FunctionDecls) while callers keep the original.
        // Once TypedProgram no longer holds the Program (Phase 13), the public
        // API can take Program by value and this clone disappears (audit V3 §10).
        let mut program = program.clone();

        self.collect_declarations(&program)?;
        self.synthesize_and_register_class_members(&mut program);
        self.check_types(&mut program)?;
        // pass3_typewalk / pass3_typeinfer retired — they only filled
        // AST `resolved_type` which legacy pass4 / pass5 consumed;
        // both are now HIR-based (audit V4 §18 Phase G.5).
        // pass4_exceptions retired — hir_builder::exception_check
        // runs on the HIR instead (audit V4 §18 Phase G.4).
        // pass5_ownership retired — hir_builder::ownership_check runs
        // on the HIR instead (audit V4 §18 Phase G.3).

        if self.errors.is_empty() {
            // Run the HIR builder. Partial propagation (audit V4 §18
            // Phase F.1 / G.3): errors with codes E0280/E0281 from
            // `hir_builder::ownership_check` are surfaced up to the
            // caller (they replaced the AST-based pass5_ownership).
            // Other HIR-builder diagnostics (E0002 for globals/imports/
            // nested fns, E0014 for generics) are still dropped via
            // `.ok()` because the legacy passes haven't been retired
            // yet — surfacing them would break currently-valid
            // programs. When those passes go, this filter flips to a
            // simple `?` propagation.
            let hir_result = if self.is_stdlib_module {
                match &self.stdlib_meta {
                    Some(m) => crate::hir_builder::build_hir_for_stdlib_with_metadata(&program, m),
                    None => crate::hir_builder::build_hir_for_stdlib(&program),
                }
            } else {
                match &self.stdlib_meta {
                    Some(m) => crate::hir_builder::build_hir_with_stdlib(&program, m),
                    None => crate::hir_builder::build_hir(&program),
                }
            };
            let (hir, hir_errors) = match hir_result {
                Ok(hir) => (Some(hir), Vec::new()),
                Err(errors) => (None, errors),
            };
            // Promote only the diagnostics produced by the retired
            // legacy passes (E0005 pass4_exceptions; E0280/E0281/E0282
            // pass5_ownership). Everything else stays dropped because
            // the still-running legacy passes would otherwise emit a
            // duplicate or contradict (F.1 dependency on the rest of
            // Phase G).
            let promoted: Vec<_> = hir_errors
                .into_iter()
                .filter(|e| {
                    matches!(
                        e.code,
                        crate::error::ErrorCode::E0005
                            | crate::error::ErrorCode::E0280
                            | crate::error::ErrorCode::E0281
                            | crate::error::ErrorCode::E0282
                    )
                })
                .collect();
            if !promoted.is_empty() {
                return Err(promoted);
            }
            let tp = TypedProgram::new(program);
            Ok(match hir {
                Some(h) => tp.with_hir(h),
                None => tp,
            })
        } else {
            Err(std::mem::take(&mut self.errors))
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
        // Program with a struct, a callee, and a caller:
        //   struct Point { x: int, y: int }
        //   fn helper() : void {}
        //   fn main() : int { helper(); return 0; }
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

        // Struct landed on the types table.
        assert_eq!(hir.types.len(), 1);
        let (_, def) = &hir.types[0];
        let HirTypeDef::Struct { name, fields, .. } = def else {
            panic!("expected Struct def");
        };
        assert_eq!(name, "Point");
        assert_eq!(fields.len(), 2);

        // Functions landed too.
        assert_eq!(hir.functions.len(), 2);
        let main = hir.functions.iter().find(|f| f.name == "main").unwrap();
        let helper_id = hir.functions.iter().find(|f| f.name == "helper").unwrap().id;

        // Main's first statement is the call; its target must be
        // `HirCallTarget::Function(helper_id)` — not the placeholder 0.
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
        // Call's own type propagates helper's return type (I64).
        assert_eq!(e.ty, axle_hir::HirType::I64);
    }

    #[test]
    fn analyze_attaches_hir_for_simple_program() {
        // Minimal program: `fn main() : int { return 0; }`
        // Built directly from AST so we don't depend on the parser.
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
