//! AST → HIR construction.
//!
//! Audit §5.1 / §7 Phase 4. `build_hir` is the (eventual) replacement
//! for `axle_sema::analyze` — it consumes a pure AST and produces an
//! owned [`HirProgram`] without mutating the input.
//!
//! This module is currently a **skeleton**: only the entry point and
//! the expression dispatcher are present. Conversion is filled in
//! theme by theme (literals, unary, binary, …) — see the subsequent
//! commits in this series.
//!
//! During the migration, the existing `analyze()` pipeline keeps
//! running unchanged; nothing calls `build_hir` from production
//! code yet.

pub mod builtins;
pub mod ctx;
pub mod escape;
pub mod exception_check;
pub mod expr;
pub mod function;
pub mod function_builder;
pub mod ownership_check;
pub mod scope;
pub mod stmt;
pub mod type_check;
pub mod type_def;
pub mod types;

pub use ctx::SemaCtx;
pub use scope::{ScopeEnv, Symbol, SymbolKind};
pub use types::resolve_type;

use crate::SemanticError;
use axle_ast::{declaration::ClassMember, declaration::DeclarationKind, Program};
use axle_common::Span;
use axle_hir::{naming, FunctionId, HirProgram, HirTypeDef, TypeId};

/// Entry point — convert an AST program to a `HirProgram`.
///
/// Two-pass so declaration order does not constrain references
/// (an `impl`-of-Interface struct may precede the interface; a
/// function may call another defined below it):
///
/// 1. **Pre-pass** — walk the AST, assign a `TypeId` to every
///    `StructDecl` / `ClassDecl` / `InterfaceDecl` / `EnumDecl` /
///    `TypeAliasDecl` and a `FunctionId` to every `FunctionDecl`
///    (plus class methods under `Class::method` mangled names).
///    No body is walked; only names. IDs are recorded in
///    `ctx.types_by_name` / `ctx.functions_by_name` so every
///    subsequent resolver step is position-independent.
///
/// 2. **Conversion pass** — walk again and convert each declaration
///    to its HIR counterpart. Stubs pushed in the same order slot
///    into the IDs allocated in pre-pass.
///
/// Errors accumulated in `ctx` become the `Err` variant; otherwise
/// we hand back the populated program.
pub fn build_hir(ast: &Program) -> Result<HirProgram, Vec<SemanticError>> {
    build_with_ctx(ast, SemaCtx::new())
}

/// Variant of [`build_hir`] that feeds a real
/// `axle_hir::stdlib_metadata::StdlibMetadata` into `SemaCtx`
/// instead of the inline fallback. Used by the CLI once it
/// loads the real `stdlib_meta.bin` emitted by the stdlib's
/// build pipeline (audit §6.4).
///
/// Takes `&StdlibMetadata` so callers do not need to pre-clone when
/// they also store the metadata elsewhere (audit V3 Phase 10).
pub fn build_hir_with_stdlib(
    ast: &Program,
    metadata: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> Result<HirProgram, Vec<SemanticError>> {
    build_with_ctx(ast, SemaCtx::with_stdlib_metadata(metadata.clone()))
}

/// Variant of [`build_hir`] used when compiling a stdlib `.axle` source.
/// Sets `is_stdlib_module = true` in the `SemaCtx` so E0014 is not emitted
/// for exception types like `IOException` that are "implicit" in stdlib
/// (referenced in `throws` clauses but not declared as classes in the same file).
pub fn build_hir_for_stdlib(ast: &Program) -> Result<HirProgram, Vec<SemanticError>> {
    let mut ctx = SemaCtx::new();
    ctx.is_stdlib_module = true;
    build_with_ctx(ast, ctx)
}

/// Combination of [`build_hir_for_stdlib`] and [`build_hir_with_stdlib`]:
/// stdlib context + real `StdlibMetadata`.
pub fn build_hir_for_stdlib_with_metadata(
    ast: &Program,
    metadata: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> Result<HirProgram, Vec<SemanticError>> {
    let mut ctx = SemaCtx::with_stdlib_metadata(metadata.clone());
    ctx.is_stdlib_module = true;
    build_with_ctx(ast, ctx)
}

fn build_with_ctx(ast: &Program, mut ctx: SemaCtx) -> Result<HirProgram, Vec<SemanticError>> {
    preregister_ids(&mut ctx, ast);
    lower_declarations(&mut ctx, ast);

    let mut errors = ctx.take_errors();
    if errors.is_empty() {
        // HIR-based escape analysis: rewrite non-escaping HeapAlloc → StackAlloc.
        // This disconnects storage decisions from the AST-based pass5_ownership
        // and grounds them in the HIR itself (audit V3 §15).
        escape::promote_stack_allocations(&mut ctx.program);
        // Ownership diagnostics (E0280 / E0281) run on the finished
        // HIR — the AST-based `move_analysis` + `borrow_check` that
        // produced these in Analyzer.pass5_ownership are retired in
        // the same commit (audit V4 §18 Phase G.3).
        ownership_check::check(&ctx.program, &mut errors);
        // Checked-exception analysis (E0005) — replaces the AST-based
        // `analyzer::pass4_exceptions` (audit V4 §18 Phase G.4).
        exception_check::check(&ctx.program, &mut errors);
        // Return-flow check (E0001 missing return statement, E0009
        // missing return value). Replaces the AST-based
        // `pass2_typecheck::{check_return, check_function_body}`
        // (audit V4 §18 Phase G.6.1).
        type_check::check(&ctx.program, &mut errors);
        #[cfg(debug_assertions)]
        {
            ctx.program.assert_well_formed();
            ctx.program.validate_references();
        }
        if errors.is_empty() {
            Ok(ctx.program)
        } else {
            Err(errors)
        }
    } else {
        Err(errors)
    }
}

fn preregister_ids(ctx: &mut SemaCtx, ast: &Program) {
    // Helpers — insert + duplicate check in one place.
    fn reg_fn(ctx: &mut SemaCtx, key: String, id: FunctionId, span: Span) {
        if ctx.functions_by_name.insert(key.clone(), id).is_some() {
            ctx.err(SemanticError::duplicate_declaration(&key, span));
        }
    }
    fn reg_type(ctx: &mut SemaCtx, name: String, id: TypeId, span: Span) {
        if ctx.types_by_name.insert(name.clone(), id).is_some() {
            ctx.err(SemanticError::duplicate_declaration(&name, span));
        }
    }

    let mut next_type: u32 = 0;
    let mut next_fn: u32 = 0;
    for decl in &ast.declarations {
        match &decl.kind {
            DeclarationKind::Function(f) => {
                // `analyzer::synthesize_class_members` re-injects
                // every class method as a synthetic top-level
                // `FunctionDecl` (named `ClassName_methodName`,
                // self prepended) for the legacy AST codegen's
                // benefit. HIR lowering walks the class itself
                // via `ClassMember::Method` and builds a properly
                // qualified `ClassName.methodName` there, so the
                // synthetic decls must be filtered out here and in
                // `lower_declarations` — otherwise we'd allocate
                // two FunctionIds for the same method and emit
                // two LLVM functions with different names.
                if decl.id.is_synthetic() {
                    continue;
                }
                // Audit AXLE_STDLIB_REFONTE.md §13.1 / §13.4 — a
                // top-level user `fn` cannot shadow a prelude name.
                // The stdlib itself is allowed (the prelude lives
                // inside it).
                if !ctx.is_stdlib_module && ctx.prelude_has(&f.name) {
                    ctx.err(SemanticError::new(
                        crate::error::ErrorCode::E0003,
                        format!(
                            "`{}` is a reserved prelude function name and \
                             cannot be redeclared at the top level. \
                             Define a method on a class instead if you need a custom `{}`.",
                            f.name, f.name
                        ),
                        decl.span,
                    ));
                }
                reg_fn(ctx, f.name.clone(), FunctionId::new(next_fn), decl.span);
                next_fn += 1;
            }
            DeclarationKind::Struct(s) => {
                reg_type(ctx, s.name.clone(), TypeId::new(next_type), decl.span);
                next_type += 1;
            }
            DeclarationKind::Class(c) => {
                reg_type(ctx, c.name.clone(), TypeId::new(next_type), decl.span);
                next_type += 1;
                for m in &c.members {
                    match m {
                        ClassMember::Method(meth) => {
                            reg_fn(ctx, naming::qualify(&c.name, &meth.name), FunctionId::new(next_fn), decl.span);
                            next_fn += 1;
                        }
                        ClassMember::Constructor(_) => {
                            reg_fn(ctx, axle_hir::naming::ctor_of(&c.name), FunctionId::new(next_fn), decl.span);
                            next_fn += 1;
                        }
                        ClassMember::Destructor(_) => {
                            reg_fn(ctx, axle_hir::naming::dtor_of(&c.name), FunctionId::new(next_fn), decl.span);
                            next_fn += 1;
                        }
                        ClassMember::Field(_) => {}
                    }
                }
            }
            DeclarationKind::Interface(i) => {
                reg_type(ctx, i.name.clone(), TypeId::new(next_type), decl.span);
                next_type += 1;
            }
            DeclarationKind::Enum(e) => {
                reg_type(ctx, e.name.clone(), TypeId::new(next_type), decl.span);
                next_type += 1;
            }
            DeclarationKind::TypeAlias(a) => {
                reg_type(ctx, a.name.clone(), TypeId::new(next_type), decl.span);
                next_type += 1;
            }
            DeclarationKind::ImplBlock(b) => {
                for m in &b.methods {
                    reg_fn(ctx, naming::qualify(&b.type_name, &m.name), FunctionId::new(next_fn), decl.span);
                    next_fn += 1;
                }
            }
            // `import { a, b as c } from "…"` — record each alias
            // in `imports_by_name` so `function_call` can resolve
            // `a(…)` / `c(…)` to either a builtin (when the original
            // name is one) or an opaque `HirCallTarget::Import`.
            DeclarationKind::Import(imp) => {
                for item in &imp.items {
                    let alias = item.alias.clone().unwrap_or_else(|| item.name.clone());
                    ctx.imports_by_name.insert(alias, item.name.clone());
                }
            }
            // Top-level `let global_x : T = …;` — seed
            // `globals_by_name` with the declared type. Identifier
            // resolution inside inner functions falls back to this
            // map so global references don't surface as undefined.
            DeclarationKind::Variable(v) => {
                let ty = match &v.var_type {
                    Some(axle_ast::AxleType::Inferred) | None => axle_hir::HirType::Unit,
                    Some(t) => types::resolve_type(ctx, t, decl.span),
                };
                ctx.globals_by_name.insert(v.name.clone(), ty);
            }
            // ExportList doesn't introduce new ids at the HIR level.
            _ => {}
        }
    }
}

fn lower_declarations(ctx: &mut SemaCtx, ast: &Program) {
    for decl in &ast.declarations {
        // Skip synthetic top-level decls (see `preregister_ids`):
        // class methods are lowered directly from `ClassMember::Method`
        // with proper qualified names and implicit `self`.
        if decl.id.is_synthetic() {
            continue;
        }
        match &decl.kind {
            DeclarationKind::Function(f) => {
                let hf = function::convert(ctx, f, decl.span);
                ctx.program.push_function(hf);
            }
            DeclarationKind::Struct(s) => {
                let id = *ctx
                    .types_by_name
                    .get(&s.name)
                    .expect("pre-pass registers every struct");
                let def = type_def::struct_def(ctx, id, s, decl.span);
                push_type(ctx, def);
            }
            DeclarationKind::Class(c) => {
                let id = *ctx
                    .types_by_name
                    .get(&c.name)
                    .expect("pre-pass registers every class");
                let def = type_def::class_def(ctx, id, c, decl.span);
                push_type(ctx, def);
                // Every class member that the pre-pass allocated a
                // FunctionId for must also land in
                // `program.functions`, in the same order. Methods
                // become ordinary `HirFunction`s; constructors and
                // destructors are lowered under synthetic names.
                for m in &c.members {
                    match m {
                        ClassMember::Method(fd) => {
                            let hf = function::convert_method(
                                ctx,
                                &function::MethodCtx { class_name: &c.name, class_type_id: id },
                                fd,
                                decl.span,
                            );
                            ctx.program.push_function(hf);
                        }
                        ClassMember::Constructor(ctor) => {
                            let hf = function::convert_constructor(
                                ctx, &c.name, ctor, decl.span,
                            );
                            ctx.program.push_function(hf);
                        }
                        ClassMember::Destructor(body) => {
                            let hf = function::convert_destructor(
                                ctx, &c.name, body, decl.span,
                            );
                            ctx.program.push_function(hf);
                        }
                        ClassMember::Field(_) => {}
                    }
                }
            }
            DeclarationKind::ImplBlock(b) => {
                // Lower each method body as a top-level function.
                // The pre-pass already allocated FunctionIds under
                // `TypeName::method_name`, so the push order must
                // match that.
                //
                // Use `convert_method` when the impl target is a known
                // class so that `ctx.current_class` is pinned during
                // body lowering. This allows `this.field` references
                // (the normal pattern for impl-block methods) to
                // resolve correctly via `self_field_ref`. Without it,
                // `this_expr::check` produces `HirType::Unit` and every
                // field access on `this` emits a spurious field-not-found
                // diagnostic.
                let class_type_id = ctx.types_by_name.get(&b.type_name).copied();
                for m in &b.methods {
                    let hf = if let Some(id) = class_type_id {
                        function::convert_method(
                            ctx,
                            &function::MethodCtx { class_name: &b.type_name, class_type_id: id },
                            m,
                            decl.span,
                        )
                    } else {
                        function::convert(ctx, m, decl.span)
                    };
                    ctx.program.push_function(hf);
                }
                // Also extend the method_table of the target type
                // so method calls on that class resolve correctly.
                if let Some(type_id) = ctx.types_by_name.get(&b.type_name).copied() {
                    let table = ctx.method_tables.entry(type_id).or_default();
                    for m in &b.methods {
                        let key = naming::qualify(&b.type_name, &m.name);
                        let fn_id = ctx
                            .functions_by_name
                            .get(&key)
                            .copied()
                            .expect("pre-pass registers every impl-block method");
                        let meth_id = axle_hir::MethodId::new(table.len() as u32);
                        table.insert(
                            m.name.clone(),
                            crate::hir_builder::ctx::MethodEntry {
                                method: meth_id,
                                function: fn_id,
                            },
                        );
                    }
                }
            }
            DeclarationKind::Interface(i) => {
                let def = type_def::interface_def(ctx, i, decl.span);
                push_type(ctx, def);
            }
            DeclarationKind::Enum(e) => {
                let def = type_def::enum_def(ctx, e, decl.span);
                push_type(ctx, def);
            }
            DeclarationKind::TypeAlias(a) => {
                let def = type_def::alias_def(ctx, a, decl.span);
                push_type(ctx, def);
            }
            _ => {}
        }
    }
}

fn push_type(ctx: &mut SemaCtx, def: HirTypeDef) {
    let expected_id = TypeId::new(ctx.program.types.len() as u32);
    ctx.program.types.push((expected_id, def));
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Span;

    #[test]
    fn build_hir_returns_empty_program_for_empty_ast() {
        let ast = Program::empty(Span::dummy());
        let hir = build_hir(&ast).expect("empty program should not error");
        assert!(hir.functions.is_empty());
        assert!(hir.types.is_empty());
        assert!(hir.lambdas.is_empty());
    }
}
