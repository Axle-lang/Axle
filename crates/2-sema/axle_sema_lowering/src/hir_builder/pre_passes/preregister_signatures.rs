//! Pass 2 — `SignatureVisitor`.
//!
//! Fills the placeholder `HirFunction`s pushed by Pass 1 with their
//! resolved return types and parameter types so forward references
//! and recursive calls (`fn a() { return b(); }` with `b` declared
//! later) see the right arity / shape before pass 3 lowers any
//! body. Without this, every recursive call would surface as
//! `E0006 Wrong number of arguments`.

use axle_diagnostics::Span;
use axle_hir_core::ids::ParamId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, ExceptionDecl, FunctionDecl, HasGenericParams, Parameter,
    StructDecl,
};
use axle_ast::types::AxleType;
use axle_hir::program::HirParameter;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::{declaration_visitor, types};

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
        return_ty: axle_hir_core::ty::HirType,
        ast_params: &[Parameter],
        span: Span,
    ) {
        Self::record_with_self(
            ctx,
            SignatureDesc {
                fn_name,
                return_ty,
                ast_params,
                span,
                self_class: None,
                kind: HirFunctionKind::Free,
            },
        )
    }

    /// Variant that prepends a synthetic `self : User(class_id)`
    /// parameter at position 0 — the shape every class method /
    /// constructor / destructor gets at lowering time. Without
    /// recording it here, a forward call like `self.helper()` from a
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
        let mut hir_params: Vec<axle_hir::program::HirParameter> =
            Vec::with_capacity(desc.ast_params.len() + usize::from(desc.self_class.is_some()));
        if let Some(class_id) = desc.self_class {
            hir_params.push(HirParameter::self_param(class_id, desc.span));
        }
        for p in desc.ast_params {
            let ty = types::resolve_slot_type_silent(ctx, &p.param_type, p.span);
            // Source `@noalias` annotation; preserved by `param_abi_attrs::run`.
            hir_params.push(
                HirParameter::new(
                    ParamId::new(hir_params.len() as u32),
                    p.name.clone(),
                    ty,
                    p.ownership,
                    p.span,
                )
                .with_noalias(p.noalias),
            );
        }
        // `fid` was just resolved from `lookup_function`, and pass 1 pushed a placeholder
        // `HirFunction` for every registered id into the write-once table, so a missing slot
        // means the id table and the function table fell out of sync — a compiler bug,
        // surfaced as a diagnostic rather than a signature dropped into a spurious E0006.
        let Some(slot) = ctx.program.functions.get_mut(fid.index()) else {
            ctx.err(SemanticError::pre_pass_missing(desc.fn_name, desc.span));
            return;
        };
        slot.return_type = desc.return_ty;
        slot.params = hir_params;
        slot.span = desc.span;
        // The kind matters as much as the arity, for the same reader:
        // `finish_method_call` asks `kind.is_static_method()`. A placeholder left
        // at the `Free` default answers "instance" for a `static fn`, so a call
        // placed above the declaration gets one argument too many (spurious E0006).
        slot.kind = desc.kind;
    }
}

/// The provisional signature to stamp onto a placeholder `HirFunction`
/// during pre-registration: the function name, return type, AST params,
/// span and optional implicit-`self` class. Grouped so the
/// descriptor travels as one named unit across the record helpers.
struct SignatureDesc<'a> {
    fn_name: &'a str,
    return_ty: axle_hir_core::ty::HirType,
    ast_params: &'a [Parameter],
    span: Span,
    self_class: Option<axle_hir_core::ids::TypeId>,
    /// What pass 3 will settle this function as. Recorded here because
    /// the call-site dispatch reads it before pass 3 runs; it mirrors
    /// `function::builder`'s `KindTemplate` → `HirFunctionKind`
    /// translation, with `self_param` at 0 — the position
    /// [`SignatureVisitor::record_with_self`] pushes the receiver into.
    kind: HirFunctionKind,
}

/// Record the provisional signature for one class member. Methods,
/// constructors and destructors each take an implicit `self`, so the
/// class's `self_class` id flows in as the receiver; fields carry no
/// signature. Called inside the class's type-param scope so a `T` in
/// the member signature resolves to `TypeParam`.
fn record_member(
    ctx: &mut LowerCtx,
    class_name: &str,
    self_class: Option<axle_hir_core::ids::TypeId>,
    span: Span,
    m: &ClassMember,
    ctor_index: &mut usize,
) {
    match m {
        ClassMember::Method(meth) => record_method(ctx, class_name, self_class, span, meth),
        ClassMember::Constructor(ctor) => {
            // Each constructor records under its own declaration-indexed key —
            // the same key pass 1 reserved it under — so a forward `new` (or a
            // second constructor) sees this one's arity, not the first's.
            let key = naming::ctor_of_indexed(class_name, *ctor_index);
            *ctor_index += 1;
            SignatureVisitor::record_with_self(
                ctx,
                SignatureDesc {
                    fn_name: &key,
                    return_ty: HirType::Unit,
                    ast_params: &ctor.params,
                    span,
                    self_class,
                    kind: member_kind(self_class, MemberShape::Constructor),
                },
            );
        }
        ClassMember::Destructor(_) => SignatureVisitor::record_with_self(
            ctx,
            SignatureDesc {
                fn_name: &naming::dtor_of(class_name),
                return_ty: HirType::Unit,
                ast_params: &[],
                span,
                self_class,
                kind: member_kind(self_class, MemberShape::Destructor),
            },
        ),
        ClassMember::Field(_) => {}
    }
}

/// Record a method's provisional signature, mirroring
/// `convert_method`: a method is an instance method iff it declares a
/// leading `self` receiver and is not `static`. The synthetic `self` is
/// prepended via `self_class`, so an instance method's explicit `self`
/// must be STRIPPED from the user params — else the recorded arity is
/// `2 + n` against the real `1 + n`, a spurious `E0006` at a forward
/// call. An associated function (no `self`) records no receiver.
/// Which of the four in-class shapes a member is. Paired with the
/// owning class id by [`member_kind`] to produce the same
/// [`HirFunctionKind`] pass 3 will settle on.
enum MemberShape {
    Instance,
    Static,
    Constructor,
    Destructor,
}

/// The provisional kind for a class member. `self_param` is
/// [`ParamId::new(0)`] because that is where
/// [`SignatureVisitor::record_with_self`] pushes the synthetic receiver;
/// a member whose class id did not resolve degrades to `Free`, the same
/// fallback `function::builder` takes when a receiver is missing.
fn member_kind(
    self_class: Option<axle_hir_core::ids::TypeId>,
    shape: MemberShape,
) -> HirFunctionKind {
    let Some(class) = self_class else {
        return HirFunctionKind::Free;
    };
    let self_param = ParamId::new(0);
    match shape {
        MemberShape::Instance => HirFunctionKind::Method { class, self_param },
        MemberShape::Static => HirFunctionKind::StaticMethod { class },
        MemberShape::Constructor => HirFunctionKind::Constructor { class, self_param },
        MemberShape::Destructor => HirFunctionKind::Destructor { class, self_param },
    }
}

fn record_method(
    ctx: &mut LowerCtx,
    class_name: &str,
    self_class: Option<axle_hir_core::ids::TypeId>,
    span: Span,
    meth: &FunctionDecl,
) {
    let ty = types::resolve_type_silent(ctx, &meth.return_type, span);
    let key = naming::qualify(class_name, &meth.name);
    let has_self = meth.params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred)
    });
    let is_instance = has_self && !meth.is_static;
    let member_self = if is_instance { self_class } else { None };
    let user_params: &[_] = if is_instance {
        &meth.params[1..]
    } else {
        &meth.params
    };
    let shape = if is_instance {
        MemberShape::Instance
    } else {
        MemberShape::Static
    };
    SignatureVisitor::record_with_self(
        ctx,
        SignatureDesc {
            fn_name: &key,
            return_ty: ty,
            ast_params: user_params,
            span,
            self_class: member_self,
            kind: member_kind(self_class, shape),
        },
    );
}

impl declaration_visitor::DeclarationVisitor for SignatureVisitor {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        f: &FunctionDecl,
        span: Span,
    ) {
        // Bind a generic free function's type parameters so `T` in the
        // signature resolves to `TypeParam` (mirrors `function::convert`'s
        // body scope); the recorded signature drives forward-ref resolution
        // and the per-call instantiation.
        let names = f.generic_param_names();
        ctx.with_type_param_scope(&names, |ctx| {
            let ty = types::resolve_type_silent(ctx, &f.return_type, span);
            Self::record(ctx, &f.name, ty, &f.params, span);
        });
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        c: &ClassDecl,
        span: Span,
    ) {
        // Class methods / ctors / dtors all take an implicit `self`; look the class id up
        // once so every member records the same shape. The lookup is `None` for a declaration
        // pass 1 refused: the name resolves to the library's class, which this pass must not
        // fill with the refused declaration's signatures.
        let Some(self_class) = ctx.naming.ids.declared_type(&c.name) else {
            return;
        };
        // Bind the class's type parameters so a method signature's `T` — bare or nested in
        // a function type — resolves to `TypeParam`, exactly as `convert_method`'s body scope
        // does. Without it the provisional signature a *forward* call checks against would
        // disagree with the body-lowered one, spuriously failing E0001.
        let type_param_names = c.generic_param_names();
        ctx.with_type_param_scope(&type_param_names, |ctx| {
            let mut ctor_index = 0usize;
            for m in &c.members {
                record_member(ctx, &c.name, Some(self_class), span, m, &mut ctor_index);
            }
        });
    }

    /// A struct's methods take the record exactly as a class's do. Without
    /// this hook they keep pass 1's placeholder — an empty parameter list — so
    /// a sibling method lowered earlier sees arity `0` and reports E0006, and
    /// the body only compiles once its callee happens to be declared above it.
    fn on_struct(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        s: &StructDecl,
        span: Span,
    ) {
        let Some(self_class) = ctx.naming.ids.declared_type(&s.name) else {
            return;
        };
        let type_param_names = s.generic_param_names();
        ctx.with_type_param_scope(&type_param_names, |ctx| {
            for m in &s.methods {
                record_method(ctx, &s.name, Some(self_class), span, m);
            }
        });
    }

    /// An enum's methods, recorded for the same reason as a struct's. An enum
    /// declares no type parameters.
    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        e: &EnumDecl,
        span: Span,
    ) {
        let Some(self_class) = ctx.naming.ids.declared_type(&e.name) else {
            return;
        };
        for m in &e.methods {
            record_method(ctx, &e.name, Some(self_class), span, m);
        }
    }

    fn on_exception(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        e: &ExceptionDecl,
        span: Span,
    ) {
        // No type-parameter scope: an exception declares none, and a clause it may not
        // write is refused when its body lowers. Its members take the same implicit `self` a
        // class's do, and its constructor signature is what a subclass's `super(...)` checks against.
        let Some(self_class) = ctx.naming.ids.declared_type(&e.name) else {
            return;
        };
        let mut ctor_index = 0usize;
        for m in &e.members {
            record_member(ctx, &e.name, Some(self_class), span, m, &mut ctor_index);
        }
    }
}
