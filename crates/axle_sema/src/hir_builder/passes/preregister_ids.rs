//! Pass 1 — `RegisterVisitor`.
//!
//! Reserves `FunctionId` / `TypeId` slots for every top-level
//! declaration so subsequent passes can reference forward-declared
//! and mutually-recursive items by id rather than declaration
//! order. Each function gets a placeholder `HirFunction` pushed
//! onto `program.functions`; pass 3 (`LowerDeclarationsVisitor`) overwrites
//! the slot via `set_function`.

use super::{classify_use_bindings, reg_fn, reg_type, register_import_binding};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::declaration_visitor;
use crate::hir_builder::types;
use axle_ast::declaration::ClassMember;
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, HirTypeDef, TypeId};

/// Bumps `next_type` / `next_fn` as it walks the AST and pushes a
/// placeholder `HirFunction` for every reserved fn slot. Has to
/// allocate the slot up-front (not just bump the counter) so a
/// nested fn pushed during the same walk doesn't land at the
/// outer's reserved index — see `take_fn` for the bug history.
#[derive(Default)]
pub(super) struct RegisterVisitor {
    next_type: u32,
    next_fn: u32,
}

impl RegisterVisitor {
    pub(super) fn new(next_fn: u32, next_type: u32) -> Self {
        Self { next_type, next_fn }
    }

    /// Reserve a `TypeId` by pushing a placeholder `HirTypeDef`, like
    /// `take_fn`. A real slot up-front (not a bare counter bump) stops a
    /// type synthesised lazily mid-lowering from `push_type`-ing onto this
    /// not-yet-committed id. `LowerDeclarationsVisitor` overwrites it via
    /// `set_type`.
    fn take_type(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) -> TypeId {
        let placeholder = HirTypeDef::Struct {
            name: name.to_string(),
            fields: Vec::new(),
            implements: Vec::new(),
            span,
        };
        let id = ctx.program.push_type(placeholder);
        debug_assert_eq!(id.0, self.next_type, "type placeholder drift");
        self.next_type += 1;
        id
    }

    /// Reserve a `FunctionId` by pushing a placeholder `HirFunction`
    /// onto `program.functions`. The slot is overwritten by
    /// `LowerDeclarationsVisitor::on_function` (via `set_function`) once the
    /// real body is ready.
    ///
    /// This has to allocate a real slot up-front — if `take_fn`
    /// only bumped the counter and deferred the push to
    /// `LowerDeclarationsVisitor`, a nested-fn push inside the outer body walk
    /// would land at the outer's reserved slot and swap the two.
    /// A sample that actually reached codegen surfaced the bug as
    /// `outer() + another()` returning 199 instead of 102 because
    /// `functions_by_name[another]` pointed at the outer's body
    /// rather than the real `another()`.
    fn take_fn(&mut self, ctx: &mut LowerCtx, name: &str, span: Span) -> FunctionId {
        // `id` is left at its `Default` and assigned by `push_function`
        // (`f.id = id`), so spelling a placeholder id here would only
        // mislead — the real id is the vector length at push time.
        let placeholder = axle_hir::HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            name: name.to_string(),
            body: axle_hir::HirBlock::empty(span),
            span,
            ..Default::default()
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
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        // A top-level user `fn` cannot shadow a prelude name. The
        // stdlib itself is allowed (the prelude lives inside it).
        if !ctx.is_stdlib_module && ctx.prelude_has(&f.name) {
            ctx.err(SemanticError::prelude_name_reserved(&f.name, span));
        }
        let id = self.take_fn(ctx, &f.name, span);
        reg_fn(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            f.name.clone(),
            id,
            span,
        );
    }

    fn on_struct(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        s: &axle_ast::declaration::StructDecl,
        span: Span,
    ) {
        let id = self.take_type(ctx, &s.name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            s.name.clone(),
            id,
            span,
        );
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        let id = self.take_type(ctx, &c.name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            c.name.clone(),
            id,
            span,
        );
        // Flag the class as a reference type now, so a signature
        // resolved later sees `HeapOwned<User>` even when the class is
        // declared after the referrer (forward-referenced return type).
        ctx.naming.sigs.class_type_ids.insert(id);
        for m in &c.members {
            match m {
                ClassMember::Method(meth) => {
                    let qualified = naming::qualify(&c.name, &meth.name);
                    let fid = self.take_fn(ctx, &qualified, span);
                    // Class methods can be overloaded. The IdTable
                    // maps `class::method` to one fid (last write
                    // wins) — fine for dispatch because the source
                    // of truth lives in `class_method_decl_fids`,
                    // which records the per-declaration-position fid
                    // so `type_def::class::lower_class_members` can
                    // hand each overload its own slot without
                    // rounding through the lossy IdTable lookup.
                    ctx.naming.ids.insert_function(qualified, fid);
                    ctx.naming
                        .sigs
                        .class_method_decl_fids
                        .entry(id)
                        .or_default()
                        .push(fid);
                }
                ClassMember::Constructor(_) => {
                    let ctor = naming::ctor_of(&c.name);
                    let fid = self.take_fn(ctx, &ctor, span);
                    reg_fn(&mut ctx.naming.ids, &mut ctx.errors, ctor, fid, span);
                }
                ClassMember::Destructor(_) => {
                    let dtor = naming::dtor_of(&c.name);
                    let fid = self.take_fn(ctx, &dtor, span);
                    reg_fn(&mut ctx.naming.ids, &mut ctx.errors, dtor, fid, span);
                }
                ClassMember::Field(_) => {}
            }
        }
    }

    fn on_interface(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        i: &axle_ast::declaration::InterfaceDecl,
        span: Span,
    ) {
        // A stdlib interface may be synthesised from metadata before this
        // pass runs: `synthesize_user_class_bases` pulls in a class that
        // `implements` it, which calls `synthesize_interface` and registers
        // the name at the synthesised TypeId. Pushing another placeholder
        // and re-registering would hit E0003. Skip both; the existing TypeId
        // is reused — `lower_declarations::on_interface` looks it up via
        // `lookup_type` and overwrites the synthesised skeleton with the
        // source-declared definition.
        if ctx.is_stdlib_module && ctx.naming.ids.lookup_type(&i.name).is_some() {
            return;
        }
        let id = self.take_type(ctx, &i.name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            i.name.clone(),
            id,
            span,
        );
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        e: &axle_ast::declaration::EnumDecl,
        span: Span,
    ) {
        let id = self.take_type(ctx, &e.name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            e.name.clone(),
            id,
            span,
        );
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        a: &axle_ast::declaration::TypeAliasDecl,
        span: Span,
    ) {
        let id = self.take_type(ctx, &a.name, span);
        reg_type(
            &mut ctx.naming.ids,
            &mut ctx.errors,
            a.name.clone(),
            id,
            span,
        );
    }

    fn on_use(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        u: &axle_ast::declaration::UseDecl,
        span: Span,
    ) {
        // Cross-crate `use <dep>::Item;` — the path root names a declared
        // dependency. Resolve each leaf against that crate's exports and
        // bind it for the call/type resolvers, instead of the stdlib
        // import path.
        if let Some(root) = u.path.first().map(|s| s.name.clone()) {
            if ctx.dep_aliases.contains_key(&root) {
                super::xcrate::register_xcrate_use(ctx, &root, &u.tree, span);
                return;
            }
        }

        // Module-form `use` aliases (`use std::math;` / `use std;`)
        // are already registered in `IdTable::module_aliases` by
        // `synthesize_module_namespace`. Only symbol-form leaves
        // (`use std::math::sqrt;`) flow through the regular
        // import-binding path.
        let (symbols, _modules) = classify_use_bindings(&u.path, &u.tree, &ctx.stdlib_meta);
        for (alias, orig) in symbols {
            // `__`-prefixed symbols are stdlib-internal — reject any
            // `use` that names one as alias or target.
            if !ctx.is_stdlib_module
                && (alias.starts_with(naming::INTERNAL_PREFIX)
                    || orig.starts_with(naming::INTERNAL_PREFIX))
            {
                ctx.errors
                    .push(SemanticError::reserved_internal_identifier(&orig, span));
                continue;
            }
            register_import_binding(
                &mut ctx.naming.ids,
                &ctx.stdlib_meta,
                &mut ctx.errors,
                &alias,
                &orig,
                span,
            );
        }
    }

    fn on_variable(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        v: &axle_ast::declaration::VariableDecl,
        span: Span,
    ) {
        // Reject a name already claimed in any namespace (another global,
        // a function, a type, an import). `insert_global` is a raw
        // last-write-wins `HashMap::insert`, so without this guard a
        // redeclared global would compile, leave an orphaned `HirGlobal`
        // on `program.globals`, and silently bias name resolution to the
        // last declaration — the same E0003 `reg_fn` / `reg_type` raise.
        if ctx.naming.ids.is_name_taken(&v.name).is_some() {
            ctx.err(SemanticError::duplicate_declaration(&v.name, span));
            return;
        }
        let (ty, init) = eval_global_const(ctx, v, span);
        let id = axle_hir::GlobalId::new(
            u32::try_from(ctx.program.globals.len())
                .expect("global count exceeds u32 on this target"),
        );
        ctx.program.globals.push(axle_hir::HirGlobal {
            id,
            name: v.name.clone(),
            ty: ty.clone(),
            init,
            span,
        });
        ctx.naming.ids.insert_global(v.name.clone(), id, ty);
    }
}

/// User-facing name of a primitive type, for global-mismatch diagnostics.
fn ty_name(ty: &axle_hir::HirType) -> &'static str {
    match ty {
        axle_hir::HirType::I8 => "i8",
        axle_hir::HirType::I16 => "i16",
        axle_hir::HirType::I32 => "i32",
        axle_hir::HirType::I64 => "i64",
        axle_hir::HirType::F32 => "f32",
        axle_hir::HirType::F64 => "f64",
        axle_hir::HirType::Bool => "bool",
        axle_hir::HirType::Char => "char",
        axle_hir::HirType::String => "string",
        _ => "value",
    }
}

/// Evaluate a top-level global's initializer to a constant. Returns the
/// resolved type and value; on a missing / non-constant initializer or a
/// type mismatch it records the diagnostic and returns a safe placeholder
/// (compilation has already failed, so the placeholder never reaches
/// codegen).
fn eval_global_const(
    ctx: &mut LowerCtx,
    v: &axle_ast::declaration::VariableDecl,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    let declared = match &v.var_type {
        Some(axle_ast::AxleType::Inferred) | None => None,
        Some(t) => Some(types::resolve_type(ctx, t, span)),
    };
    match &v.initializer {
        Some(init) => eval_const_expr(ctx, &v.name, declared.as_ref(), init, span),
        None => {
            ctx.err(SemanticError::global_requires_const_initializer(
                &v.name, span,
            ));
            (
                declared.unwrap_or(axle_hir::HirType::I32),
                axle_hir::HirConstValue::Int(0),
            )
        }
    }
}

/// Const-fold a literal (optionally negated) into a `HirConstValue`,
/// coercing to the declared type or inferring one from the literal.
fn eval_const_expr(
    ctx: &mut LowerCtx,
    name: &str,
    declared: Option<&axle_hir::HirType>,
    expr: &axle_ast::Expression,
    span: Span,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    use axle_hir::{HirConstValue as CV, HirType as T};
    match &expr.kind {
        axle_ast::ExpressionKind::IntLiteral(i) => match declared {
            None | Some(T::I32) => (T::I32, CV::Int(*i)),
            Some(t @ (T::I8 | T::I16 | T::I64)) => (t.clone(), CV::Int(*i)),
            Some(t @ (T::F32 | T::F64)) => (t.clone(), CV::Float(*i as f64)),
            Some(t) => mismatch(ctx, name, t, "integer", span, CV::Int(*i)),
        },
        axle_ast::ExpressionKind::FloatLiteral(f) => match declared {
            None | Some(T::F64) => (T::F64, CV::Float(*f)),
            Some(T::F32) => (T::F32, CV::Float(*f)),
            Some(t) => mismatch(ctx, name, t, "float", span, CV::Float(*f)),
        },
        axle_ast::ExpressionKind::BoolLiteral(b) => match declared {
            None | Some(T::Bool) => (T::Bool, CV::Bool(*b)),
            Some(t) => mismatch(ctx, name, t, "bool", span, CV::Bool(*b)),
        },
        axle_ast::ExpressionKind::CharLiteral(c) => match declared {
            None | Some(T::Char) => (T::Char, CV::Char(*c)),
            Some(t) => mismatch(ctx, name, t, "char", span, CV::Char(*c)),
        },
        axle_ast::ExpressionKind::StringLiteral(s) => {
            let id = ctx.intern_string(s.clone());
            match declared {
                None | Some(T::String) => (T::String, CV::Str(id)),
                Some(t) => mismatch(ctx, name, t, "string", span, CV::Str(id)),
            }
        }
        axle_ast::ExpressionKind::Unary {
            op: axle_ast::UnaryOp::Negate,
            operand,
        } => {
            let (ty, val) = eval_const_expr(ctx, name, declared, operand, span);
            match val {
                CV::Int(i) => (ty, CV::Int(-i)),
                CV::Float(f) => (ty, CV::Float(-f)),
                other => {
                    ctx.err(SemanticError::global_requires_const_initializer(name, span));
                    (ty, other)
                }
            }
        }
        _ => {
            ctx.err(SemanticError::global_requires_const_initializer(name, span));
            (
                declared.cloned().unwrap_or(T::I32),
                axle_hir::HirConstValue::Int(0),
            )
        }
    }
}

/// Record a global type-mismatch diagnostic and pass the value through so
/// the placeholder global keeps a coherent shape.
fn mismatch(
    ctx: &mut LowerCtx,
    name: &str,
    declared: &axle_hir::HirType,
    found: &str,
    span: Span,
    val: axle_hir::HirConstValue,
) -> (axle_hir::HirType, axle_hir::HirConstValue) {
    ctx.err(SemanticError::global_type_mismatch(
        name,
        ty_name(declared),
        found,
        span,
    ));
    (declared.clone(), val)
}
