//! Pass 3 — `LowerDeclarationsVisitor`.
//!
//! Walks each top-level declaration, lowers its body to HIR, and
//! overwrites the placeholder slot reserved by Pass 1
//! (`RegisterVisitor::take_fn` / `take_type`). Function bodies land
//! via `program.set_function`; resolved type definitions overwrite
//! their reserved slot via `program.set_type`.
//!
//! Class bodies dispatch each member to the correct convertor:
//! `convert` for free fns, `convert_method` / `convert_constructor` /
//! `convert_destructor` for the class-bound forms. An `impl` block is
//! lowered with the trait it names (`on_trait`), whose contract its methods
//! answer.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;

use axle_ast::declaration::{
    ClassBody, ClassDecl, ClassMember, ConstructorDecl, EnumDecl, ExceptionDecl, FunctionDecl,
    HasGenericParams, StructDecl, TraitDecl, TraitImpl, TypeAliasDecl,
};
use axle_ast::statement::Block;
use axle_hir::program::DeclaredKind;

use super::impl_index::ImplIndex;
use crate::error::msg::internal::pre_pass_label;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{GenericOwner, LowerCtx};
use crate::hir_builder::{declaration_visitor, function, type_def};

pub(super) struct LowerDeclarationsVisitor<'a> {
    /// Trait declarations by name. A trait's default method bodies live on
    /// its AST (not the HIR contract), so grafting a default onto an
    /// implementing class that omits the method reaches the body through
    /// this map. Borrows the AST that drives the pass.
    pub(super) traits: HashMap<&'a str, &'a TraitDecl>,
    /// The unit's impl blocks by the trait they name.
    pub(super) impls: ImplIndex<'a>,
}

impl declaration_visitor::DeclarationVisitor for LowerDeclarationsVisitor<'_> {
    fn on_function(
        &mut self,
        ctx: &mut LowerCtx,
        decl: &axle_ast::declaration::Declaration,
        f: &FunctionDecl,
        span: Span,
    ) {
        // Overwrite the slot `RegisterVisitor` reserved: a `push_function` here
        // would append past any nested fns pushed during the body walk. A missing
        // reservation is reported and the body skipped.
        let Some(reserved) = ctx.naming.ids.lookup_function(&f.name) else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::function(&f.name),
                span,
            ));
            return;
        };
        // Every generic application over the function's parameters is attributed
        // to it, so an instantiation can rebind them.
        let hf = ctx.with_template_in_progress(GenericOwner::Function(reserved), |ctx| {
            function::convert(ctx, f, &decl.annotations, span)
        });
        ctx.program.set_function(reserved, hf);
    }

    fn on_struct(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        s: &StructDecl,
        span: Span,
    ) {
        let Some(id) = ctx.declared_type_id(&s.name, DeclaredKind::Struct, span) else {
            return;
        };
        // Push the struct's type-parameter scope before lowering any member, as
        // `on_class` does: without it `A` in `struct Pair<A, B>` resolves to E0014
        // in user code and to a silent `Unit` under the stdlib fallback.
        let type_params = s.generic_param_names();
        let traits = &self.traits;
        ctx.with_type_param_scope(&type_params, |ctx| {
            let def = type_def::struct_def(ctx, id, s, span);
            ctx.program.set_type(id, def);
            ctx.stamp_type_declared_here(id);
            lower_struct_methods(ctx, s, id, span);
            // Fill each defaulted trait method the struct omits, into the
            // `FunctionId` pass 1 reserved for it. Runs after the struct's own
            // members so the default body's `self.<member>` references resolve.
            type_def::fill_struct_default_bodies(ctx, s, id, traits, span);
        });
    }

    fn on_class(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        c: &ClassDecl,
        span: Span,
    ) {
        let Some(id) = ctx.declared_type_id(&c.name, DeclaredKind::Class, span) else {
            return;
        };
        // Push the class's type-parameter scope before lowering any member: field types,
        // method sigs, ctor params, method bodies. Without it, `T` inside `class Box<T>`
        // resolves to `Unit` or `E0014`, silently breaking generic typechecking.
        let type_params = c.generic_param_names();
        let traits = &self.traits;
        ctx.with_type_param_scope(&type_params, |ctx| {
            // The whole body, trait-default grafts included, so every generic
            // application written in it is attributed to this class.
            ctx.with_template_in_progress(GenericOwner::Class(id), |ctx| {
                let def = type_def::class_def(ctx, id, c, span);
                ctx.program.set_type(id, def);
                ctx.stamp_type_declared_here(id);
                lower_class_members(ctx, type_def::class_body(c), id, span);
                // Lower each `when T is Bound { … }` group into a gated method template, recorded
                // off the class's own method table so it is reachable only through an instantiation
                // that satisfies the bound. Runs after the members so a gated method never shadows one.
                type_def::lower_when_methods(ctx, c, id, span);
                // Fills the `FunctionId` pass 1 reserved for each defaulted trait
                // method the class omits, after the members so `self.<member>`
                // resolves.
                type_def::fill_trait_default_bodies(ctx, c, id, traits, span);
            });
        });
    }

    fn on_exception(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        e: &ExceptionDecl,
        span: Span,
    ) {
        let Some(id) = ctx.declared_type_id(&e.name, DeclaredKind::Exception, span) else {
            return;
        };
        // No type-parameter scope and no `when` groups: an exception declares
        // neither. No trait-default bodies either — it declares no trait.
        let def = type_def::exception_def(ctx, id, e, span);
        ctx.program.set_type(id, def);
        ctx.stamp_type_declared_here(id);
        lower_class_members(ctx, type_def::exception_body(e), id, span);
    }

    fn on_trait(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        t: &TraitDecl,
        span: Span,
    ) {
        let Some(id) = ctx.declared_type_id(&t.name, DeclaredKind::Trait, span) else {
            return;
        };
        // The type-parameter scope comes first, as in `on_class`: a
        // `trait List<T>` states its contract in terms of `T`, which would
        // otherwise resolve to E0014 (or a silent `Unit` in a stdlib source).
        let type_params = t.generic_param_names();
        let def =
            ctx.with_type_param_scope(&type_params, |ctx| type_def::trait_def(ctx, id, t, span));
        ctx.program.set_type(id, def);
        ctx.stamp_type_declared_here(id);
        // Lower the impl blocks into the slots reserved in pass 1, and record
        // the targets that answer the whole contract for the bound check.
        let targets = type_def::TraitImplLowering {
            ctx,
            decl: t,
            trait_id: id,
            impls: self.impls.blocks_of(&t.name),
            declared_here: self.impls.declared_types(),
        }
        .run();
        if !targets.is_empty() {
            ctx.generics.trait_impl_targets.insert(id, targets);
        }
    }

    /// A block whose trait the unit declares is lowered with that trait
    /// (`on_trait`); one naming any other trait breaks the orphan rule.
    fn on_impl(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        block: &TraitImpl,
        span: Span,
    ) {
        let declared = block
            .trait_name()
            .is_some_and(|name| self.traits.contains_key(name));
        if !declared {
            let named = block.trait_ref.to_string();
            ctx.err(SemanticError::impl_trait_not_in_this_crate(&named, span));
        }
    }

    fn on_enum(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        e: &EnumDecl,
        span: Span,
    ) {
        let Some(id) = ctx.declared_type_id(&e.name, DeclaredKind::Enum, span) else {
            return;
        };
        let def = type_def::enum_def(ctx, id, e, span);
        ctx.program.set_type(id, def);
        ctx.stamp_type_declared_here(id);
        lower_enum_methods(ctx, e, id, span);
        // Fill each defaulted trait method the enum omits, into the
        // `FunctionId` pass 1 reserved for it. Runs after the enum's own
        // methods so a default calling `self.<method>()` resolves.
        type_def::fill_enum_default_bodies(ctx, e, id, &self.traits, span);
    }

    fn on_type_alias(
        &mut self,
        ctx: &mut LowerCtx,
        _decl: &axle_ast::declaration::Declaration,
        a: &TypeAliasDecl,
        span: Span,
    ) {
        let Some(id) = ctx.declared_type_id(&a.name, DeclaredKind::Alias, span) else {
            return;
        };
        let def = type_def::alias_def(ctx, a, span);
        ctx.program.set_type(id, def);
    }
}

/// Lower each member of a class body into its reserved function slot.
///
/// Methods pair with their reserved `FunctionId` through the shared
/// [`SignatureTable::class_methods_with_fids`] iterator, constructors through
/// the per-class declaration-order `class_ctor_decl_fids` — overloads have no
/// single name to look up. Relying on the IdTable's
/// `lookup_function(<class>::<name>)` instead would write every overload's body
/// to the same (last-inserted) slot. Destructors have a single name, so they
/// resolve through the IdTable directly. Each member lowers into a disjoint
/// reserved slot, so methods and ctor/dtor can be walked in two passes without
/// observable effect.
fn lower_class_members(ctx: &mut LowerCtx, c: ClassBody<'_>, id: TypeId, span: Span) {
    // Snapshot the `(method, fid)` pairing up front so the iterator's
    // shared borrow of `ctx.naming.sigs` is released before the mutable
    // `convert_method` / `set_function` calls below.
    let pairs: Vec<(&FunctionDecl, Option<FunctionId>)> =
        ctx.naming.sigs.class_methods_with_fids(id, c).collect();
    for (fd, reserved) in pairs {
        lower_method(ctx, c, id, fd, reserved, span);
    }
    // Constructors are paired with their reserved ids by declaration position,
    // the same way methods are: a class may declare several, each reserved under
    // its own indexed key, and the IdTable's canonical `Class::__ctor` key holds
    // only the first.
    let ctor_fids: Vec<FunctionId> = ctx
        .naming
        .sigs
        .class_ctor_decl_fids
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let mut ctor_pos = 0usize;
    for m in c.members {
        match m {
            ClassMember::Constructor(ctor) => {
                let index = ctor_pos;
                ctor_pos += 1;
                let key = naming::ctor_of_indexed(c.name, index);
                match ctor_fids.get(index).copied() {
                    Some(reserved) => {
                        lower_constructor_into(ctx, c.name, &key, ctor, reserved, span)
                    }
                    None => ctx.err(SemanticError::pre_pass_missing(
                        &pre_pass_label::constructor(&key),
                        span,
                    )),
                }
            }
            ClassMember::Destructor(dtor) => lower_destructor(ctx, c.name, &dtor.body, span),
            ClassMember::Method(_) | ClassMember::Field(_) => {}
        }
    }
    // The constructor the author did not write, filled by the field defaults.
    // Lowered through `lower_constructor` like any other so the synthesised one
    // and a hand-written empty one cannot diverge.
    if function::needs_synthetic_constructor(c.members) {
        lower_constructor(ctx, c.name, &function::synthetic_constructor(span), span);
    }
}

/// Lower one class method into the `FunctionId` reserved for its
/// declaration position (`reserved`, supplied by
/// [`SignatureTable::class_methods_with_fids`]). A `None` `reserved`
/// means the pre-pass reserved fewer slots than there are method members
/// — a compiler bug, surfaced as `pre_pass_missing` rather than a panic.
fn lower_method(
    ctx: &mut LowerCtx,
    c: ClassBody<'_>,
    id: TypeId,
    fd: &FunctionDecl,
    reserved: Option<FunctionId>,
    span: Span,
) {
    let Some(reserved) = reserved else {
        let key = naming::qualify(c.name, &fd.name);
        ctx.err(SemanticError::pre_pass_missing(
            &pre_pass_label::method(&key),
            span,
        ));
        return;
    };
    let hf = function::convert_method(
        ctx,
        &function::MethodCtx {
            class_name: c.name,
            class_type_id: id,
        },
        fd,
        span,
    );
    ctx.program.set_function(reserved, hf);
}

/// Lower each inherent struct method into the `FunctionId` reserved for
/// its declaration position (`class_method_decl_fids`, declaration-order
/// aligned with `decl.methods`). Mirrors [`lower_class_members`] for the
/// method-only struct body. A method whose first parameter is the `self`
/// receiver becomes an instance method (pointer self, `self` bound);
/// otherwise it is a receiver-less associated function dispatched via
/// `StructName::assoc(...)`.
fn lower_struct_methods(ctx: &mut LowerCtx, s: &StructDecl, id: TypeId, span: Span) {
    let fids: Vec<FunctionId> = ctx
        .naming
        .sigs
        .class_method_decl_fids
        .get(&id)
        .cloned()
        .unwrap_or_default();
    for (pos, fd) in s.methods.iter().enumerate() {
        let Some(reserved) = fids.get(pos).copied() else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::method(&naming::qualify(&s.name, &fd.name)),
                span,
            ));
            continue;
        };
        let hf = function::convert_method(
            ctx,
            &function::MethodCtx {
                class_name: &s.name,
                class_type_id: id,
            },
            fd,
            span,
        );
        ctx.program.set_function(reserved, hf);
    }
}

/// Lower each inherent enum method into the `FunctionId` reserved for its
/// declaration position (`class_method_decl_fids`, declaration-order aligned
/// with `decl.methods`). Mirrors [`lower_struct_methods`] for the enum body.
/// An instance method (`self` receiver) takes the enum value by value; an
/// associated function (no `self`) is dispatched via `EnumName::assoc(...)`.
fn lower_enum_methods(ctx: &mut LowerCtx, e: &EnumDecl, id: TypeId, span: Span) {
    let fids: Vec<FunctionId> = ctx
        .naming
        .sigs
        .class_method_decl_fids
        .get(&id)
        .cloned()
        .unwrap_or_default();
    for (pos, fd) in e.methods.iter().enumerate() {
        let Some(reserved) = fids.get(pos).copied() else {
            ctx.err(SemanticError::pre_pass_missing(
                &pre_pass_label::method(&naming::qualify(&e.name, &fd.name)),
                span,
            ));
            continue;
        };
        let hf = function::convert_enum_method(
            ctx,
            &function::MethodCtx {
                class_name: &e.name,
                class_type_id: id,
            },
            fd,
            span,
        );
        ctx.program.set_function(reserved, hf);
    }
}

/// Lower a class constructor into its reserved slot, resolved through
/// the IdTable by its single canonical name (`naming::ctor_of`). The
/// synthesised constructor (the field defaults of a class that declares none)
/// takes this path; a user-declared one is lowered positionally, through
/// [`lower_constructor_into`], because a class may declare several.
fn lower_constructor(ctx: &mut LowerCtx, class_name: &str, ctor: &ConstructorDecl, span: Span) {
    let key = naming::ctor_of(class_name);
    let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
        ctx.err(SemanticError::pre_pass_missing(
            &pre_pass_label::constructor(&key),
            span,
        ));
        return;
    };
    lower_constructor_into(ctx, class_name, &key, ctor, reserved, span);
}

/// Lower a constructor into the `FunctionId` its declaration position reserved,
/// naming the resulting function `fn_key` (the indexed key it was reserved
/// under). The pairing is positional, so two constructors cannot collide on the
/// canonical key the way the IdTable's last-write-wins would.
fn lower_constructor_into(
    ctx: &mut LowerCtx,
    class_name: &str,
    fn_key: &str,
    ctor: &ConstructorDecl,
    reserved: FunctionId,
    span: Span,
) {
    let hf = function::convert_constructor(ctx, class_name, fn_key, ctor, span);
    ctx.program.set_function(reserved, hf);
}

/// Lower a class destructor into its reserved slot, resolved through the
/// IdTable by its single canonical name (`naming::dtor_of`).
fn lower_destructor(ctx: &mut LowerCtx, class_name: &str, body: &Block, span: Span) {
    let key = naming::dtor_of(class_name);
    let Some(reserved) = ctx.naming.ids.lookup_function(&key) else {
        ctx.err(SemanticError::pre_pass_missing(
            &pre_pass_label::destructor(&key),
            span,
        ));
        return;
    };
    let hf = function::convert_destructor(ctx, class_name, body, span);
    ctx.program.set_function(reserved, hf);
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::HirExprKind;
    use axle_hir::stmt::HirStmtKind;

    use crate::tests::analyze_code;

    /// Two overloaded class methods (same name, different signature) each
    /// lower into their OWN reserved `FunctionId` slot, with genuinely
    /// distinct bodies. `lower_class_members`'s doc warns that resolving
    /// each member through `IdTable::lookup_function(<class>::<name>)` instead
    /// of the position-paired `class_methods_with_fids` iterator would
    /// write every overload's body into the same (last-inserted) slot —
    /// this locks the position-paired pairing against that regression by
    /// checking both bodies survive with their own distinct return value.
    #[test]
    fn test_overloaded_methods_each_get_a_distinct_lowered_body() {
        let src = "\
class Box {\n\
    tag : i32;\n\
    Box() { self.tag = 0; }\n\
    pub fn take(self, x : i64) : i64 { return x + 1; }\n\
    pub fn take(self, s : string) : i64 { return 99; }\n\
}\n\
fn call_i64(b : Box) : i64 { return b.take(41); }\n\
fn call_str(b : Box) : i64 { return b.take(\"hi\"); }\n\
";
        let hir = analyze_code(src).expect("overloaded-method program compiles");
        let takes: Vec<&axle_hir::program::HirFunction> = hir
            .functions
            .iter()
            .filter(|f| f.name.ends_with("take"))
            .collect();
        assert_eq!(
            takes.len(),
            2,
            "both overloads must reach the HIR as distinct functions, got {:?}",
            takes.iter().map(|f| &f.name).collect::<Vec<_>>()
        );
        // Distinguish the two lowered bodies by their returned value: the `i64` overload
        // returns `x + 1` (an ArithBinary), the `string` overload the literal `99`. An
        // explicit `return …;` lands as a trailing `HirStmtKind::Return` statement (not
        // `body.result` — that slot is for an *implicit* tail expression), so pull the kind from there.
        fn returned_kind(
            f: &axle_hir::program::HirFunction,
        ) -> Option<&axle_hir::expr::HirExprKind> {
            f.body.stmts.iter().find_map(|s| match &s.kind {
                HirStmtKind::Return(Some(e)) => Some(&e.kind),
                _ => None,
            })
        }
        let has_arith_return = takes
            .iter()
            .any(|f| matches!(returned_kind(f), Some(HirExprKind::ArithBinary(_))));
        // The `i32` literal `99` returned from an `i64`-typed function is
        // implicitly widened, so the returned kind is a `Cast` wrapping
        // the literal rather than the bare literal.
        let has_literal_99_return = takes.iter().any(|f| match returned_kind(f) {
            Some(HirExprKind::IntLiteral(99)) => true,
            Some(HirExprKind::Cast(c)) => {
                matches!(c.expr.kind, HirExprKind::IntLiteral(99))
            }
            _ => false,
        });
        assert!(
            has_arith_return && has_literal_99_return,
            "each overload must carry its own distinct body, got {:?}",
            takes.iter().map(|f| returned_kind(f)).collect::<Vec<_>>()
        );
    }

    /// Struct methods lower position-aligned the same way class methods
    /// do: two same-named struct methods with different bodies must both
    /// survive as distinct `HirFunction`s.
    #[test]
    fn test_struct_overloaded_methods_each_get_a_distinct_lowered_body() {
        let src = "\
struct Box {\n\
    tag : i32,\n\
    pub fn take(self, x : i64) : i64 { return x + 1; }\n\
    pub fn take(self, s : string) : i64 { return 99; }\n\
}\n\
";
        let hir = analyze_code(src).expect("overloaded struct method program compiles");
        let takes: Vec<&axle_hir::program::HirFunction> = hir
            .functions
            .iter()
            .filter(|f| f.name.ends_with("take"))
            .collect();
        assert_eq!(
            takes.len(),
            2,
            "both struct overloads must reach the HIR as distinct functions, got {:?}",
            takes.iter().map(|f| &f.name).collect::<Vec<_>>()
        );
    }

    /// `lower_destructor` overwrites the `Class::__dtor` slot reserved by
    /// pass 1 with the real lowered `drop()` body, keyed by
    /// `naming::dtor_of` through the IdTable — the destructor's body must
    /// survive lowering, not stay the pass-1 empty placeholder.
    #[test]
    fn test_destructor_body_is_lowered_into_reserved_slot() {
        let src = "\
class Res {\n\
    v : i64;\n\
    Res() { self.v = 0; }\n\
    drop() { self.v = 99; }\n\
}\n\
";
        let hir = analyze_code(src).expect("class-with-destructor program compiles");
        let key = naming::dtor_of("Res");
        let dtor = hir
            .functions
            .iter()
            .find(|f| f.name == key)
            .unwrap_or_else(|| panic!("destructor slot `{key}` not found in lowered program"));
        assert!(
            matches!(dtor.kind, HirFunctionKind::Destructor { .. }),
            "the reserved slot must be rebound as a Destructor, got {:?}",
            dtor.kind
        );
        // Locate `self.v = 99;` — proves the real `drop()` body (not the
        // pass-1 empty placeholder) was lowered into this slot. A single
        // statement in the block lands in `body.result` (the implicit
        // tail slot), not `body.stmts` — check both.
        let is_assign_99 = |e: &axle_hir::expr::HirExpr| {
            matches!(
                &e.kind,
                HirExprKind::Assign(a)
                    if matches!(a.value.kind, HirExprKind::IntLiteral(99))
            )
        };
        let assigns_99 = dtor.body.stmts.iter().any(|s| match &s.kind {
            HirStmtKind::Expression(e) => is_assign_99(e),
            _ => false,
        }) || dtor.body.result.as_deref().is_some_and(is_assign_99);
        assert!(
            assigns_99,
            "destructor body must carry `self.v = 99`, got {:#?}",
            dtor.body
        );
    }

    /// Two overloaded enum methods (same name, different signature) each
    /// lower into their own reserved `FunctionId` slot — mirrors the
    /// class / struct position-paired pairing
    /// ([`test_overloaded_methods_each_get_a_distinct_lowered_body`]) for
    /// [`lower_enum_methods`].
    #[test]
    fn test_enum_overloaded_methods_each_get_a_distinct_lowered_body() {
        let src = "\
enum Status {\n\
    Ok,\n\
    Err,\n\
    fn describe(self, x : i64) : i64 { return x + 1; }\n\
    fn describe(self, s : string) : i64 { return 99; }\n\
}\n\
";
        let hir = analyze_code(src).expect("overloaded enum method program compiles");
        let describes: Vec<&axle_hir::program::HirFunction> = hir
            .functions
            .iter()
            .filter(|f| f.name.ends_with("describe"))
            .collect();
        assert_eq!(
            describes.len(),
            2,
            "both enum overloads must reach the HIR as distinct functions, got {:?}",
            describes.iter().map(|f| &f.name).collect::<Vec<_>>()
        );
    }
}
