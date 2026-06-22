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

/// Pushes a placeholder `HirTypeDef` / `HirFunction` for every reserved
/// slot as it walks the AST. The slot is allocated up-front (not a bumped
/// counter) so a nested fn pushed during the same walk can't land at the
/// outer's reserved index; the reserved id is always the table length at
/// push time (`push_*` assigns it), so the visitor carries no id counter.
#[derive(Default)]
pub(super) struct RegisterVisitor;

impl RegisterVisitor {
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
        debug_assert_eq!(
            id.0 as usize,
            ctx.program.types.len() - 1,
            "type placeholder drift: id must be the table length at push"
        );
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
        // `id` is left at its `Default`; `push_function` assigns the real
        // id (the vector length at push time), so a placeholder would mislead.
        let placeholder = axle_hir::HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            name: name.to_string(),
            body: axle_hir::HirBlock::empty(span),
            span,
            ..Default::default()
        };
        let id = ctx.program.push_function(placeholder);
        debug_assert_eq!(
            id.0 as usize,
            ctx.program.functions.len() - 1,
            "placeholder drift: id must be the table length at push"
        );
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
        // Reject a name already claimed in any namespace. `insert_global`
        // is a raw last-write-wins `HashMap::insert`, so without this guard
        // a redeclared global would compile, orphan a `HirGlobal`, and bias
        // resolution to the last declaration — the E0003 `reg_fn` raise.
        if ctx.naming.ids.is_name_taken(&v.name).is_some() {
            ctx.err(SemanticError::duplicate_declaration(&v.name, span));
            return;
        }
        let (ty, init) = eval_global_const(ctx, v, span);
        // `push_global` mints the id from `globals.len()` in its home,
        // so the id↔slot mapping stays a single source of truth.
        let id = ctx.program.push_global(axle_hir::HirGlobal {
            id: axle_hir::GlobalId::default(),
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
    // Pass 1 only reserves ids; resolve the declared type SILENTLY (no
    // lazy stdlib synthesis, no E0014 push) so this pass stays free of
    // order-dependent diagnostics — a global typed by a not-yet-reserved
    // user class would otherwise fail here purely on source order. Globals
    // are primitive-only (`eval_const_expr` only accepts literal
    // initialisers), so the silent resolver returns the right type; a
    // genuine type/initialiser disagreement surfaces as
    // `global_type_mismatch` in `eval_const_expr`.
    let declared = match &v.var_type {
        Some(axle_ast::AxleType::Inferred) | None => None,
        Some(t) => Some(types::resolve_type_silent(ctx, t, span)),
    };
    match &v.initializer {
        Some(init) => eval_const_expr(ctx, &v.name, declared.as_ref(), init, span),
        None => {
            ctx.err(SemanticError::global_requires_const_initializer(
                &v.name, span,
            ));
            // Already errored: fall back to `Error` (not `I32`) so later
            // uses of this global short-circuit on `HirType::Error` rather
            // than emit a second, misleading "expected i32" cascade.
            (
                declared.unwrap_or(axle_hir::HirType::Error),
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
            // Already errored: `Error` (not `I32`) so downstream uses
            // short-circuit instead of cascading an "expected i32" diagnostic.
            (
                declared.cloned().unwrap_or(T::Error),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_ast::{Expression, ExpressionKind, NodeId, UnaryOp};
    use axle_hir::{HirConstValue as CV, HirType as T};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_lit(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn float_lit(v: f64) -> Expression {
        Expression::new(ExpressionKind::FloatLiteral(v), sp(), NodeId::new(0))
    }

    fn bool_lit(b: bool) -> Expression {
        Expression::new(ExpressionKind::BoolLiteral(b), sp(), NodeId::new(0))
    }

    /// A bare integer literal with no declared type infers `i32`.
    #[test]
    fn test_eval_const_expr_int_no_decl_infers_i32() {
        let mut ctx = LowerCtx::new();
        let (ty, val) = eval_const_expr(&mut ctx, "g", None, &int_lit(7), sp());
        assert_eq!(ty, T::I32);
        assert!(matches!(val, CV::Int(7)));
        assert!(ctx.errors.is_empty(), "well-typed literal must not error");
    }

    /// An integer literal declared `f64` coerces to a float constant.
    #[test]
    fn test_eval_const_expr_int_to_declared_float_coerces() {
        let mut ctx = LowerCtx::new();
        let (ty, val) = eval_const_expr(&mut ctx, "g", Some(&T::F64), &int_lit(3), sp());
        assert_eq!(ty, T::F64);
        assert!(matches!(val, CV::Float(f) if (f - 3.0).abs() < f64::EPSILON));
        assert!(ctx.errors.is_empty());
    }

    /// `-5` negates an integer literal in place.
    #[test]
    fn test_eval_const_expr_negation_negates_int() {
        let mut ctx = LowerCtx::new();
        let neg = Expression::new(
            ExpressionKind::Unary {
                op: UnaryOp::Negate,
                operand: Box::new(int_lit(5)),
            },
            sp(),
            NodeId::new(0),
        );
        let (ty, val) = eval_const_expr(&mut ctx, "g", None, &neg, sp());
        assert_eq!(ty, T::I32);
        assert!(matches!(val, CV::Int(-5)));
    }

    /// A `bool` literal against a declared `i32` is a type mismatch
    /// (E0001 `global_type_mismatch`): the error case.
    #[test]
    fn test_eval_const_expr_bool_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let (ty, _val) = eval_const_expr(&mut ctx, "g", Some(&T::I32), &bool_lit(true), sp());
        // The placeholder keeps the *declared* type so the global slot
        // stays coherent, but a diagnostic must have fired.
        assert_eq!(ty, T::I32);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0001),
            "bool initialiser for an i32 global must surface a type-mismatch; got {:#?}",
            ctx.errors
        );
    }

    /// A `float` literal against a declared `i32` is likewise a mismatch.
    #[test]
    fn test_eval_const_expr_float_vs_declared_int_mismatch() {
        let mut ctx = LowerCtx::new();
        let before = ctx.errors.len();
        let _ = eval_const_expr(&mut ctx, "g", Some(&T::I32), &float_lit(1.5), sp());
        assert!(
            ctx.errors.len() > before,
            "float initialiser for an i32 global must record a diagnostic"
        );
    }
}
