//! Three sequential declaration-level passes run by `build_with_ctx`.
//!
//! Coherence P-03 / F-06 split these out of `hir_builder/mod.rs`
//! (which used to be 797 L) so the file name advertises the pass
//! machinery directly. Each pass is a `DeclarationVisitor`
//! walked across the AST:
//!
//! 1. [`preregister_ids`] — seed `FunctionId` / `TypeId` slots so
//!    forward references and mutually-recursive declarations resolve
//!    by id, not by declaration order.
//! 2. [`preregister_signatures`] — fill the pre-reserved placeholder
//!    functions with their parameter types + return type so
//!    `calls::resolve_return_type` sees the real arity / shape even
//!    for forward references.
//! 3. [`lower_declarations`] — walk each declaration and build its
//!    `HirFunction` / `HirTypeDef` body, overwriting the placeholders
//!    at the ids reserved in pass 1.
//!
//! The three walker structs + their private helpers
//! (`reg_fn`, `reg_type`, `push_type`) live here; `mod.rs` calls
//! the three entry-point functions and nothing more.

use super::ctx::SemaCtx;
use super::{declaration_visitor, function, type_def, types};
use crate::error::SemanticError;
use axle_ast::{declaration::ClassMember, Program};
use axle_common::Span;
use axle_hir::{naming, FunctionId, HirTypeDef, TypeId};

// ── Pass entry points (pub(super) — called from `build_with_ctx`) ─────────

/// Pass 1 — assign a `FunctionId` / `TypeId` to every declaration,
/// pushing a placeholder `HirFunction` for each so nested-fn walks
/// during pass 3 don't collide with an outer's reserved slot.
pub(super) fn preregister_ids(ctx: &mut SemaCtx, ast: &Program) {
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

/// Pass 2 — fill pre-reserved placeholders with resolved return-type
/// + param-type information. Lets forward references and recursive
/// calls resolve against the real signature before pass 3 lowers
/// bodies.
pub(super) fn preregister_signatures(ctx: &mut SemaCtx, ast: &Program) {
    let mut v = SignatureVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Pass 3 — walk each declaration and lower its body, overwriting
/// the placeholder pushed in pass 1 via
/// [`axle_hir::HirProgram::set_function`].
pub(super) fn lower_declarations(ctx: &mut SemaCtx, ast: &Program) {
    let mut v = LowerVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

// ── Private helpers shared across passes ──────────────────────────────────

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

fn push_type(ctx: &mut SemaCtx, def: HirTypeDef) {
    let expected_id = TypeId::new(ctx.program.types.len() as u32);
    ctx.program.types.push((expected_id, def));
}

/// Flatten a `UseTree` into `(alias_in_scope, original_name)` pairs.
/// The path prefix is ignored — stdlib metadata lookup is
/// module-path-agnostic, matching the legacy `import` behaviour.
fn collect_use_bindings(tree: &axle_ast::declaration::UseTree, out: &mut Vec<(String, String)>) {
    use axle_ast::declaration::{UseItem, UseTree};
    match tree {
        UseTree::Leaf { name, alias, .. } => {
            let local = alias.clone().unwrap_or_else(|| name.clone());
            out.push((local, name.clone()));
        }
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        let local = alias.clone().unwrap_or_else(|| name.clone());
                        out.push((local, name.clone()));
                    }
                    UseItem::Nested { tree, .. } => collect_use_bindings(tree, out),
                }
            }
        }
    }
}

// ── Pass 2: SignatureVisitor ──────────────────────────────────────────────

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

// ── Pass 1: RegisterVisitor ───────────────────────────────────────────────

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

    fn on_use(
        &mut self,
        ctx: &mut SemaCtx,
        _decl: &axle_ast::Declaration,
        u: &axle_ast::declaration::UseDecl,
        span: Span,
    ) {
        // Flatten the UseTree into `(alias_in_scope, original_name)`
        // pairs, then run the same alias-collision / dedup logic as
        // `on_import`. Audit `AXLE_IMPORTS_MIGRATION_ROADMAP.md` §3.
        let mut bindings: Vec<(String, String)> = Vec::new();
        collect_use_bindings(&u.tree, &mut bindings);
        for (alias, orig) in bindings {
            let is_stdlib_synth = ctx.stdlib_meta.find_class_any_module(&orig).is_some()
                || ctx
                    .stdlib_meta
                    .modules
                    .iter()
                    .any(|m| m.hir.functions.iter().any(|f| f.name == orig));
            if !is_stdlib_synth
                && (ctx.naming.functions_by_name.contains_key(&alias)
                    || ctx.naming.types_by_name.contains_key(&alias))
            {
                ctx.err(SemanticError::duplicate_declaration(&alias, span));
                continue;
            }
            if let Some(existing) = ctx.naming.imports_by_name.get(&alias) {
                if existing != &orig {
                    ctx.err(SemanticError::duplicate_declaration(&alias, span));
                }
                continue;
            }
            ctx.naming
                .imports_by_name
                .insert(alias.clone(), orig.clone());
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

// ── Pass 3: LowerVisitor ──────────────────────────────────────────────────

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
            ctx.err(SemanticError::pre_pass_missing(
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
            ctx.err(SemanticError::pre_pass_missing(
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
                        ctx.err(SemanticError::pre_pass_missing(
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
                        ctx.err(SemanticError::pre_pass_missing(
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
                        ctx.err(SemanticError::pre_pass_missing(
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
                ctx.err(SemanticError::pre_pass_missing(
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
                    super::ctx::MethodEntry {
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

// ── `synthesize_imports` stays in `mod.rs` — it's not visitor-based
//    and the logic is tight enough to live beside `build_with_ctx`.
