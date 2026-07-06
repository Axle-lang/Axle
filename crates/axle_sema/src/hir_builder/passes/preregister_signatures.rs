//! Pass 2 — `SignatureVisitor`.
//!
//! Fills the placeholder `HirFunction`s pushed by Pass 1 with their
//! resolved return types and parameter types so forward references
//! and recursive calls (`fn a() { return b(); }` with `b` declared
//! later) see the right arity / shape before pass 3 lowers any
//! body. Without this, every recursive call would surface as
//! `E0006 Wrong number of arguments`.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::declaration_visitor;
use crate::hir_builder::types;
use axle_ast::declaration::ClassMember;
use axle_diagnostics::Span;
use axle_hir::naming;

pub(super) struct SignatureVisitor;

impl SignatureVisitor {
    /// Fill in the placeholder's return type + param types so that
    /// forward references and recursive calls resolve against a
    /// signature that already carries the right arity. The
    /// placeholder itself was pushed by `RegisterVisitor` with an
    /// empty `params` vec — leaving it empty would surface every
    /// recursive call as `E0006 Wrong number of arguments`.
    ///
    /// Type resolution here goes through [`types::resolve_type_silent`]
    /// — pass 2 is purely informational and pass 3
    /// (`lower_declarations`) is the canonical source of
    /// type-resolution diagnostics. Without the silent flavour, an
    /// unknown type in a signature would surface twice (once per
    /// pass), doubling user-facing `E0014`s on the same span.
    fn record(
        ctx: &mut LowerCtx,
        fn_name: &str,
        return_ty: axle_hir::HirType,
        ast_params: &[axle_ast::declaration::Parameter],
        span: Span,
        is_async: bool,
    ) {
        Self::record_with_self(
            ctx,
            SignatureDesc {
                fn_name,
                return_ty,
                ast_params,
                span,
                self_class: None,
                is_async,
            },
        )
    }

    /// Variant that prepends a synthetic `self : User(class_id)`
    /// parameter at position 0 — the shape every class method /
    /// constructor / destructor gets at lowering time. Without
    /// recording it here, a forward call like `this.helper()` from a
    /// sibling method declared earlier sees the placeholder's empty
    /// `params` vec; `check_call_signature` then compares
    /// `expected (0) != found (1)` and surfaces a spurious
    /// `E0006 wrong argument count`.
    fn record_with_self(ctx: &mut LowerCtx, desc: SignatureDesc<'_>) {
        let Some(fid) = ctx.naming.ids.lookup_function(desc.fn_name) else {
            return;
        };

        // Lower the AST params to HIR so the placeholder carries the
        // right arity for `check_call_signature`.
        let mut hir_params: Vec<axle_hir::HirParameter> =
            Vec::with_capacity(desc.ast_params.len() + usize::from(desc.self_class.is_some()));
        if let Some(class_id) = desc.self_class {
            hir_params.push(axle_hir::HirParameter::self_param(class_id, desc.span));
        }
        for p in desc.ast_params {
            let ty = types::resolve_type_silent(ctx, &p.param_type, p.span);
            // Source `@noalias` annotation; preserved by `param_abi_attrs::run`.
            hir_params.push(
                axle_hir::HirParameter::new(
                    axle_hir::ParamId::new(hir_params.len() as u32),
                    p.name.clone(),
                    ty,
                    p.ownership,
                    p.span,
                )
                .with_noalias(p.noalias),
            );
        }
        // `fid` was just resolved from `lookup_function`, and pass 1
        // (`preregister_ids`) pushed a placeholder `HirFunction` for
        // every registered id into the write-once function table. A
        // missing slot therefore means the id table and the function
        // table fell out of sync — a compiler-bug invariant, surfaced
        // as a diagnostic rather than silently dropping the signature
        // (which would resurface downstream as a spurious E0006).
        let Some(slot) = ctx.program.functions.get_mut(fid.0 as usize) else {
            ctx.err(SemanticError::pre_pass_missing(desc.fn_name, desc.span));
            return;
        };
        slot.return_type = desc.return_ty;
        slot.params = hir_params;
        slot.span = desc.span;
        // Recorded here so a recursive / forward call to an
        // `async fn` already types as `Future<T>` — the
        // call-site wrap reads `is_async` off this placeholder.
        slot.is_async = desc.is_async;
    }
}

/// The provisional signature to stamp onto a placeholder `HirFunction`
/// during pre-registration: the function name, return type, AST params,
/// span, optional implicit-`self` class, and async flag. Grouped so the
/// descriptor travels as one named unit across the record helpers.
struct SignatureDesc<'a> {
    fn_name: &'a str,
    return_ty: axle_hir::HirType,
    ast_params: &'a [axle_ast::declaration::Parameter],
    span: Span,
    self_class: Option<axle_hir::TypeId>,
    is_async: bool,
}

impl declaration_visitor::DeclarationVisitor for SignatureVisitor {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        f: &axle_ast::declaration::FunctionDecl,
        span: Span,
    ) {
        // Bind a generic free function's type parameters so `T` in the
        // signature resolves to `TypeParam` (mirrors `function::convert`'s
        // body scope); the recorded signature drives forward-ref resolution
        // and the per-call instantiation.
        let names: Vec<String> = f.generic_params.iter().map(|p| p.name.clone()).collect();
        ctx.with_type_param_scope(&names, |ctx| {
            let ty = types::resolve_type_silent(ctx, &f.return_type, span);
            Self::record(ctx, &f.name, ty, &f.params, span, f.is_async);
        });
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::Declaration,
        c: &axle_ast::declaration::ClassDecl,
        span: Span,
    ) {
        // Class methods / ctors / dtors all take an implicit `self`.
        // Look the class id up once so every member records the same
        // shape (`fn(self, …)`); `lookup_type` returns `None` only when
        // the class itself is forward-referenced before its `class C`
        // declaration is registered, which `preregister_ids` rules out
        // by walking the AST in declaration order before this pass.
        let self_class = ctx.naming.ids.lookup_type(&c.name);
        for m in &c.members {
            match m {
                ClassMember::Method(meth) => {
                    let ty = types::resolve_type_silent(ctx, &meth.return_type, span);
                    let key = naming::qualify(&c.name, &meth.name);
                    // Mirror `convert_method`: a method is an instance method
                    // iff it declares a leading `self` receiver (and is not
                    // `static`). The provisional signature prepends the
                    // synthetic `self` via `self_class` and must therefore
                    // STRIP the explicit `self` from the user params — else the
                    // recorded arity is `2 + n` against the real `1 + n`, a
                    // spurious `E0006` at a forward call. An associated
                    // function (no `self`) records no receiver.
                    let has_self = meth.params.first().is_some_and(|p| {
                        p.name == naming::SELF_PARAM_NAME
                            && matches!(p.param_type, axle_ast::AxleType::Inferred)
                    });
                    let is_instance = has_self && !meth.is_static;
                    let member_self = if is_instance { self_class } else { None };
                    let user_params: &[_] = if is_instance {
                        &meth.params[1..]
                    } else {
                        &meth.params
                    };
                    Self::record_with_self(
                        ctx,
                        SignatureDesc {
                            fn_name: &key,
                            return_ty: ty,
                            ast_params: user_params,
                            span,
                            self_class: member_self,
                            is_async: meth.is_async,
                        },
                    );
                }
                ClassMember::Constructor(ctor) => {
                    Self::record_with_self(
                        ctx,
                        SignatureDesc {
                            fn_name: &naming::ctor_of(&c.name),
                            return_ty: axle_hir::HirType::Unit,
                            ast_params: &ctor.params,
                            span,
                            self_class,
                            is_async: false,
                        },
                    );
                }
                ClassMember::Destructor(_) => {
                    Self::record_with_self(
                        ctx,
                        SignatureDesc {
                            fn_name: &naming::dtor_of(&c.name),
                            return_ty: axle_hir::HirType::Unit,
                            ast_params: &[],
                            span,
                            self_class,
                            is_async: false,
                        },
                    );
                }
                ClassMember::Field(_) => {}
            }
        }
    }
}
