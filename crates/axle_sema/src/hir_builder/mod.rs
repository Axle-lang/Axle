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
pub mod declaration_visitor;
pub mod stdlib_class;
pub mod escape;
pub mod exception_check;
pub mod expr;
pub mod function;
pub mod function_builder;
pub mod ownership_check;
pub mod scope;
pub mod stmt;
pub mod flow;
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
///    `ctx.naming.types_by_name` / `ctx.naming.functions_by_name` so every
///    subsequent resolver step is position-independent.
///
/// 2. **Conversion pass** — walk again and convert each declaration
///    to its HIR counterpart. Stubs pushed in the same order slot
///    into the IDs allocated in pre-pass.
///
/// Errors accumulated in `ctx` become the `Err` variant; otherwise
/// we hand back the populated program.
/// Options controlling the HIR builder run. Audit v5 Phase N /
/// §15.5: collapses the four previous `build_hir*` entry points
/// (whose signatures only differed by two orthogonal flags) into a
/// single [`build_hir`] + `AnalyzeOptions` form.
#[derive(Default, Clone)]
pub struct AnalyzeOptions<'a> {
    /// Real stdlib metadata emitted by `axle_stdlib`'s build
    /// pipeline, or `None` to use the empty fallback (tests /
    /// early bring-up).
    pub stdlib_meta: Option<&'a axle_hir::stdlib_metadata::StdlibMetadata>,
    /// `true` when compiling a stdlib `.axle` source file.
    /// Suppresses `E0014` for exception types like `IOException`
    /// that are referenced in `throws` clauses but not declared as
    /// classes in the same file.
    pub is_stdlib_module: bool,
}

impl<'a> AnalyzeOptions<'a> {
    pub fn with_stdlib(meta: &'a axle_hir::stdlib_metadata::StdlibMetadata) -> Self {
        Self {
            stdlib_meta: Some(meta),
            is_stdlib_module: false,
        }
    }

    pub fn for_stdlib_module() -> Self {
        Self {
            stdlib_meta: None,
            is_stdlib_module: true,
        }
    }
}

pub fn build_hir(ast: &Program) -> Result<HirProgram, Vec<SemanticError>> {
    build_hir_with_opts(ast, AnalyzeOptions::default())
}

/// Variant of [`build_hir`] that feeds a real
/// `axle_hir::stdlib_metadata::StdlibMetadata` into `SemaCtx`. Used
/// by the CLI once it loads the real `stdlib_meta.bin` (audit §6.4).
pub fn build_hir_with_stdlib(
    ast: &Program,
    metadata: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> Result<HirProgram, Vec<SemanticError>> {
    build_hir_with_opts(ast, AnalyzeOptions::with_stdlib(metadata))
}

/// Variant of [`build_hir`] used when compiling a stdlib `.axle`
/// source. Sets `is_stdlib_module = true` in the `SemaCtx`.
pub fn build_hir_for_stdlib(ast: &Program) -> Result<HirProgram, Vec<SemanticError>> {
    build_hir_with_opts(ast, AnalyzeOptions::for_stdlib_module())
}

/// Unified entry point — every prior `build_hir*` funnels here.
pub fn build_hir_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>> {
    let mut ctx = match opts.stdlib_meta {
        Some(m) => SemaCtx::with_stdlib_metadata(m.clone()),
        None => SemaCtx::new(),
    };
    ctx.is_stdlib_module = opts.is_stdlib_module;
    build_with_ctx(ast, ctx)
}

fn build_with_ctx(ast: &Program, mut ctx: SemaCtx) -> Result<HirProgram, Vec<SemanticError>> {
    // Stdlib synthesis runs **first** so the ids it allocates on
    // `program.functions` / `program.types` take slots 0..N.
    // `preregister_ids` then starts its reservation counters from
    // `len()` so user functions / types occupy N.., keeping
    // `functions_by_name` and `types_by_name` lookups consistent
    // with the positions `lower_declarations` ultimately pushes to.
    synthesize_imports(&mut ctx, ast);
    preregister_ids(&mut ctx, ast);
    preregister_signatures(&mut ctx, ast);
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
        // Control-flow validity + reachability (E0008 / E0013
        // break/continue outside loop, E0001 non-bool condition,
        // E0009 missing return value, E0001 missing return
        // statement). Split out of the old `type_check.rs` — see
        // coherence P-02. Replaces the AST-based
        // `pass2_typecheck::{check_return, check_function_body}`.
        flow::check(&ctx.program, &mut errors);
        // Return-expression type compatibility (E0001). Separate
        // from `flow::check` because it's a genuine type rule, not
        // a control-flow one.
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
    // Seed the counters from the current program size so that
    // user-declared functions / types take ids **after** any
    // synthesised by `synthesize_imports`. Without this, every
    // user function would reserve an id already occupied by a
    // stdlib-synthesised native fn and `functions_by_name` would
    // point the user's callers at the wrong target.
    let mut v = RegisterVisitor {
        next_fn: ctx.program.functions.len() as u32,
        next_type: ctx.program.types.len() as u32,
    };
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Post-register pass: walk every `import` and synthesise the
/// stdlib type / free-function signatures the user referenced.
///
/// Runs **after** `preregister_ids` on purpose — pushing onto
/// `program.functions` during the register phase would desync the
/// `RegisterVisitor::next_fn` counter from the real
/// `program.functions.len()`, and every user function would resolve
/// to the wrong id. Running this after the register counter settles
/// means newly pushed synthetic functions append beyond the user
/// range and `functions_by_name` stays consistent.
fn synthesize_imports(ctx: &mut SemaCtx, ast: &Program) {
    for decl in &ast.declarations {
        let DeclarationKind::Import(imp) = &decl.kind else {
            continue;
        };
        for item in &imp.items {
            stdlib_class::synthesize(ctx, &item.name, decl.span);
        }
    }
}

/// Second pre-pass: resolve every declared function's return type
/// into `ctx.naming.fn_return_types`. Runs after `preregister_ids`
/// (which populates `functions_by_name` and `types_by_name`) and
/// before `lower_declarations` (which walks bodies). Lets
/// `calls::resolve_return_type` honour forward references without
/// waiting for the callee's body to land in `program.functions`.
fn preregister_signatures(ctx: &mut SemaCtx, ast: &Program) {
    let mut v = SignatureVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

struct SignatureVisitor;

impl SignatureVisitor {
    /// Fill in the placeholder's return type + param types so that
    /// forward references (`fn a() { return b(); }` with `b`
    /// declared later) and recursive calls resolve against a
    /// signature that already carries the right arity. The
    /// placeholder itself was pushed by `RegisterVisitor` with an
    /// empty `params` vec — leaving it empty would surface every
    /// recursive call as `E0006 Wrong number of arguments`.
    fn record(
        ctx: &mut SemaCtx,
        fn_name: &str,
        return_ty: axle_hir::HirType,
        ast_params: &[axle_ast::declaration::Parameter],
        span: Span,
    ) {
        let Some(fid) = ctx.naming.functions_by_name.get(fn_name).copied() else {
            return;
        };
        ctx.naming.fn_return_types.insert(fid, return_ty.clone());

        // Lower the AST params to HIR so the placeholder carries the
        // right arity for `check_call_signature`.
        let mut hir_params: Vec<axle_hir::HirParameter> = Vec::with_capacity(ast_params.len());
        for p in ast_params {
            let ty = types::resolve_type(ctx, &p.param_type, p.span);
            hir_params.push(axle_hir::HirParameter {
                id: axle_hir::ParamId::new(hir_params.len() as u32),
                name: p.name.clone(),
                ty,
                ownership: p.ownership.clone(),
                span: p.span,
            });
        }
        if let Some(slot) = ctx.program.functions.get_mut(fid.0 as usize) {
            slot.return_type = return_ty;
            slot.params = hir_params;
            slot.span = span;
        }
    }
}

impl declaration_visitor::DeclarationVisitor for SignatureVisitor {
    fn on_function(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        let ty = types::resolve_type(ctx, &f.return_type, span);
        Self::record(ctx, &f.name, ty, &f.params, span);
    }

    fn on_class(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        for m in &c.members {
            match m {
                ClassMember::Method(meth) => {
                    let ty = types::resolve_type(ctx, &meth.return_type, span);
                    let key = naming::qualify(&c.name, &meth.name);
                    Self::record(ctx, &key, ty, &meth.params, span);
                }
                ClassMember::Constructor(ctor) => {
                    Self::record(
                        ctx,
                        &naming::ctor_of(&c.name),
                        axle_hir::HirType::Unit,
                        &ctor.params,
                        span,
                    );
                }
                ClassMember::Destructor(_) => {
                    Self::record(
                        ctx,
                        &naming::dtor_of(&c.name),
                        axle_hir::HirType::Unit,
                        &[],
                        span,
                    );
                }
                ClassMember::Field(_) => {}
            }
        }
    }

    fn on_impl_block(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        b: &axle_ast::declaration::ImplBlockDecl,
        span: Span,
    ) {
        for m in &b.methods {
            let ty = types::resolve_type(ctx, &m.return_type, span);
            let key = naming::qualify(&b.type_name, &m.name);
            Self::record(ctx, &key, ty, &m.params, span);
        }
    }
}

fn reg_fn(ctx: &mut SemaCtx, key: String, id: FunctionId, span: Span) {
    if ctx.naming.functions_by_name.insert(key.clone(), id).is_some() {
        ctx.err(SemanticError::duplicate_declaration(&key, span));
    }
}

fn reg_type(ctx: &mut SemaCtx, name: String, id: TypeId, span: Span) {
    if ctx.naming.types_by_name.insert(name.clone(), id).is_some() {
        ctx.err(SemanticError::duplicate_declaration(&name, span));
    }
}

#[derive(Default)]
struct RegisterVisitor {
    next_type: u32,
    next_fn: u32,
}

impl RegisterVisitor {
    fn take_type(&mut self) -> TypeId {
        let id = TypeId::new(self.next_type);
        self.next_type += 1;
        id
    }

    /// Reserve a `FunctionId` by pushing a placeholder `HirFunction`
    /// onto `program.functions`. The slot is overwritten by
    /// `LowerVisitor::on_function` (via `set_function`) once the
    /// real body is ready.
    ///
    /// This has to allocate a real slot up-front — if `take_fn`
    /// only bumped the counter and deferred the push to
    /// `LowerVisitor`, a nested-fn push inside the outer body walk
    /// would land at the outer's reserved slot and swap the two.
    /// A sample that actually reached codegen surfaced the bug as
    /// `outer() + another()` returning 199 instead of 102 because
    /// `functions_by_name[another]` pointed at the outer's body
    /// rather than the real `another()`.
    fn take_fn(&mut self, ctx: &mut SemaCtx, name: &str, span: Span) -> FunctionId {
        let placeholder = axle_hir::HirFunction {
            id: FunctionId::new(0),
            name: name.to_string(),
            params: Vec::new(),
            return_type: axle_hir::HirType::Unit,
            body: axle_hir::HirBlock::empty(span),
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            locals: Vec::new(),
            span,
        };
        let id = ctx.program.push_function(placeholder);
        debug_assert_eq!(id.0, self.next_fn, "placeholder drift");
        self.next_fn += 1;
        id
    }
}

impl declaration_visitor::DeclarationVisitor for RegisterVisitor {
    fn on_function(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        // Audit AXLE_STDLIB_REFONTE.md §13.1 / §13.4 — a top-level user `fn`
        // cannot shadow a prelude name. The stdlib itself is allowed (the
        // prelude lives inside it).
        if !ctx.is_stdlib_module && ctx.prelude_has(&f.name) {
            ctx.err(SemanticError::prelude_name_reserved(&f.name, span));
        }
        let id = self.take_fn(ctx, &f.name, span);
        reg_fn(ctx, f.name.clone(), id, span);
    }

    fn on_struct(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        s: &axle_ast::declaration::StructDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(ctx, s.name.clone(), id, span);
    }

    fn on_class(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(ctx, c.name.clone(), id, span);
        for m in &c.members {
            match m {
                ClassMember::Method(meth) => {
                    let qualified = naming::qualify(&c.name, &meth.name);
                    let fid = self.take_fn(ctx, &qualified, span);
                    reg_fn(ctx, qualified, fid, span);
                }
                ClassMember::Constructor(_) => {
                    let ctor = naming::ctor_of(&c.name);
                    let fid = self.take_fn(ctx, &ctor, span);
                    reg_fn(ctx, ctor, fid, span);
                }
                ClassMember::Destructor(_) => {
                    let dtor = naming::dtor_of(&c.name);
                    let fid = self.take_fn(ctx, &dtor, span);
                    reg_fn(ctx, dtor, fid, span);
                }
                ClassMember::Field(_) => {}
            }
        }
    }

    fn on_interface(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        i: &axle_ast::declaration::InterfaceDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(ctx, i.name.clone(), id, span);
    }

    fn on_enum(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        e: &axle_ast::declaration::EnumDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(ctx, e.name.clone(), id, span);
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        a: &axle_ast::declaration::TypeAliasDecl,
        span: Span,
    ) {
        let id = self.take_type();
        reg_type(ctx, a.name.clone(), id, span);
    }

    fn on_impl_block(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        b: &axle_ast::declaration::ImplBlockDecl,
        span: Span,
    ) {
        for m in &b.methods {
            let qualified = naming::qualify(&b.type_name, &m.name);
            let fid = self.take_fn(ctx, &qualified, span);
            reg_fn(ctx, qualified, fid, span);
        }
    }

    fn on_import(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        imp: &axle_ast::declaration::ImportDecl,
        span: Span,
    ) {
        for item in &imp.items {
            let alias = item.alias.clone().unwrap_or_else(|| item.name.clone());
            // Audit v5 Phase L: an import alias that collides with an
            // already-declared user function or type is E0004 — ported
            // from the retired `analyzer::collect_import` check.
            // Duplicate imports of the *same* original name are allowed
            // silently (matches `test_import_duplicate_symbol`).
            //
            // Names introduced by `synthesize_imports` (the stdlib
            // class / free-fn shim registered before this pass)
            // must **not** trip the duplicate check — the import
            // literally *is* what asked for them. Consulting the
            // stdlib metadata disambiguates: if the alias matches a
            // stdlib class or free function in any module, skip the
            // collision diagnostic.
            let is_stdlib_synth = ctx
                .stdlib_meta
                .find_class_any_module(&item.name)
                .is_some()
                || ctx
                    .stdlib_meta
                    .modules
                    .iter()
                    .any(|m| m.hir.functions.iter().any(|f| f.name == item.name));
            if !is_stdlib_synth
                && (ctx.naming.functions_by_name.contains_key(&alias)
                    || ctx.naming.types_by_name.contains_key(&alias))
            {
                ctx.err(SemanticError::duplicate_declaration(&alias, span));
                continue;
            }
            if let Some(existing) = ctx.naming.imports_by_name.get(&alias) {
                if existing != &item.name {
                    ctx.err(SemanticError::duplicate_declaration(&alias, span));
                }
                continue;
            }
            ctx.naming
                .imports_by_name
                .insert(alias.clone(), item.name.clone());
            // Stdlib class / free-function synthesis does **not**
            // run here — pushing onto `program.functions` mid-pass
            // would desync `RegisterVisitor::next_fn` from the real
            // `program.functions.len()` and make every subsequent
            // user function resolve to the wrong id. The
            // `synthesize_pending_imports` post-pass runs it once
            // the register pass has finished.
        }
    }

    fn on_variable(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        v: &axle_ast::declaration::VariableDecl,
        span: Span,
    ) {
        let ty = match &v.var_type {
            Some(axle_ast::AxleType::Inferred) | None => axle_hir::HirType::Unit,
            Some(t) => types::resolve_type(ctx, t, span),
        };
        let id = axle_hir::GlobalId::new(ctx.program.globals.len() as u32);
        ctx.program.globals.push(axle_hir::HirGlobal {
            id,
            name: v.name.clone(),
            ty: ty.clone(),
            span,
        });
        ctx.naming.globals_by_name.insert(v.name.clone(), (id, ty));
    }
}

fn lower_declarations(ctx: &mut SemaCtx, ast: &Program) {
    let mut v = LowerVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

struct LowerVisitor;

impl declaration_visitor::DeclarationVisitor for LowerVisitor {
    fn on_function(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        // Overwrite the placeholder slot reserved by `RegisterVisitor`.
        // `push_function` here would append a fresh slot past any
        // nested fns that were pushed during the body walk — see the
        // `outer()+another()` bug fix. Audit D10 / BUG-SEMA-22: a
        // missing registration is a compiler-bug, not a user-facing
        // one, but we emit it as a diagnostic and skip the body
        // instead of panicking.
        let Some(&reserved) = ctx.naming.functions_by_name.get(&f.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &format!("top-level fn `{}`", f.name),
                span,
            ));
            return;
        };
        let hf = function::convert(ctx, f, span);
        ctx.program.set_function(reserved, hf);
    }

    fn on_struct(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        s: &axle_ast::declaration::StructDecl,
        span: Span,
    ) {
        let Some(&id) = ctx.naming.types_by_name.get(&s.name) else {
            ctx.err(crate::error::SemanticError::pre_pass_missing(
                &format!("struct `{}`", s.name),
                span,
            ));
            return;
        };
        let def = type_def::struct_def(ctx, id, s, span);
        push_type(ctx, def);
    }

    fn on_class(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        let Some(&id) = ctx.naming.types_by_name.get(&c.name) else {
            ctx.err(crate::error::SemanticError::pre_pass_missing(
                &format!("class `{}`", c.name),
                span,
            ));
            return;
        };
        let def = type_def::class_def(ctx, id, c, span);
        push_type(ctx, def);
        for m in &c.members {
            match m {
                ClassMember::Method(fd) => {
                    let key = naming::qualify(&c.name, &fd.name);
                    let Some(&reserved) = ctx.naming.functions_by_name.get(&key) else {
                        ctx.err(crate::error::SemanticError::pre_pass_missing(
                            &format!("class method `{}`", key),
                            span,
                        ));
                        continue;
                    };
                    let hf = function::convert_method(
                        ctx,
                        &function::MethodCtx {
                            class_name: &c.name,
                            class_type_id: id,
                        },
                        fd,
                        span,
                    );
                    ctx.program.set_function(reserved, hf);
                }
                ClassMember::Constructor(ctor) => {
                    let key = naming::ctor_of(&c.name);
                    let Some(&reserved) = ctx.naming.functions_by_name.get(&key) else {
                        ctx.err(crate::error::SemanticError::pre_pass_missing(
                            &format!("constructor `{}`", key),
                            span,
                        ));
                        continue;
                    };
                    let hf = function::convert_constructor(ctx, &c.name, ctor, span);
                    ctx.program.set_function(reserved, hf);
                }
                ClassMember::Destructor(body) => {
                    let key = naming::dtor_of(&c.name);
                    let Some(&reserved) = ctx.naming.functions_by_name.get(&key) else {
                        ctx.err(crate::error::SemanticError::pre_pass_missing(
                            &format!("destructor `{}`", key),
                            span,
                        ));
                        continue;
                    };
                    let hf = function::convert_destructor(ctx, &c.name, body, span);
                    ctx.program.set_function(reserved, hf);
                }
                ClassMember::Field(_) => {}
            }
        }
    }

    fn on_impl_block(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        b: &axle_ast::declaration::ImplBlockDecl,
        span: Span,
    ) {
        let class_type_id = ctx.naming.types_by_name.get(&b.type_name).copied();
        for m in &b.methods {
            let key = naming::qualify(&b.type_name, &m.name);
            let Some(&reserved) = ctx.naming.functions_by_name.get(&key) else {
                ctx.err(crate::error::SemanticError::pre_pass_missing(
                    &format!("impl-block method `{}`", key),
                    span,
                ));
                continue;
            };
            let hf = if let Some(id) = class_type_id {
                function::convert_method(
                    ctx,
                    &function::MethodCtx {
                        class_name: &b.type_name,
                        class_type_id: id,
                    },
                    m,
                    span,
                )
            } else {
                function::convert(ctx, m, span)
            };
            ctx.program.set_function(reserved, hf);
        }
        // Also extend the method_table of the target type so method
        // calls on that class resolve correctly.
        if let Some(type_id) = ctx.naming.types_by_name.get(&b.type_name).copied() {
            let table = ctx.naming.method_tables.entry(type_id).or_default();
            for m in &b.methods {
                let key = naming::qualify(&b.type_name, &m.name);
                let Some(fn_id) = ctx.naming.functions_by_name.get(&key).copied() else {
                    // Skip silently here — the diagnostic already
                    // fired in the loop above when we tried to
                    // convert the body. Adding a second error would
                    // only duplicate noise.
                    continue;
                };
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

    fn on_interface(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        i: &axle_ast::declaration::InterfaceDecl,
        span: Span,
    ) {
        let def = type_def::interface_def(ctx, i, span);
        push_type(ctx, def);
    }

    fn on_enum(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        e: &axle_ast::declaration::EnumDecl,
        span: Span,
    ) {
        let def = type_def::enum_def(ctx, e, span);
        push_type(ctx, def);
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        a: &axle_ast::declaration::TypeAliasDecl,
        span: Span,
    ) {
        let def = type_def::alias_def(ctx, a, span);
        push_type(ctx, def);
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
