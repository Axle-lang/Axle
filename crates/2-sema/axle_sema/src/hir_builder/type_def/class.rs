//! `ClassDecl` → `HirTypeDef::Class` and `ExceptionDecl` →
//! `HirTypeDef::Exception` lowering — two declarations, one body grammar,
//! lowered through [`lower_shared_body`] and differing only in what each says
//! around it.
//!
//! The **body** grammar: the members a class declares, and the tables they
//! fill. What it inherits *from* — resolving the `: Base, TraitA` clause and
//! folding the base's recorded layout under the class's own fields — is
//! [`super::class_inherit`], which this module reaches through two calls and
//! nothing else.
//!
//! Entry: a parsed `ClassDecl` whose members already hold pre-reserved
//! `FunctionId`s (`passes::preregister_ids`). Exit: the class's `HirTypeDef`
//! plus the field layout and method table its accesses are resolved against —
//! each method entry carrying the rung `member_rung` settled for it.

use std::collections::HashMap;

use axle_ast::declaration::{ClassBody, ClassDecl, ClassMember, ExceptionDecl};
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirField, HirTypeDef, TypeId};

use super::layout_decl::{self, RecordDecl};
use super::{
    class_inherit, diagnose_duplicate_fields, lower_field, record_field_layout_with_vis,
    Diagnostics,
};
use crate::error::SemanticError;
use crate::hir_builder::annotation::Site;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};

/// What both lowerings take from the shared body: the resolved supertypes, the
/// flattened fields, and the method list. The tables the members fill —
/// layout, methods, the reference-type flag — are installed by
/// [`lower_shared_body`] itself, since neither caller varies them.
struct LoweredBody {
    base: Option<TypeId>,
    traits: Vec<TypeId>,
    fields: Vec<HirField>,
    method_ids: Vec<FunctionId>,
}

/// Lower the part a `class` and an `exception` declare alike, and install the
/// tables that follow from it. What the two do differently — a class's generic
/// parameters, an exception's refusal of them — is their own.
fn lower_shared_body(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: ClassBody<'_>,
    span: Span,
) -> LoweredBody {
    // Diagnose duplicate *own* field names: a phantom slot would shift every
    // following offset, and on a throwable that compounds with the inherited
    // `ExceptionPayload` layout. A field that shadows an inherited name is
    // legal (handled by `flatten_inherited_layout`), so the scope here is the
    // declaration's own fields only.
    diagnose_duplicate_fields(
        ctx,
        decl.members.iter().filter_map(|m| match m {
            ClassMember::Field(f) => Some((f.name.as_str(), f.span)),
            _ => None,
        }),
    );
    let members = lower_class_members(ctx, id, decl, span);

    // Resolve inheritance *before* recording the field layout so the base's
    // fields can be prepended. Resolving the base may lazily synthesise a
    // stdlib type — fine, since only the base's layout matters here.
    let (base, traits) = class_inherit::lower_class_inheritance(ctx, decl, span);

    // A derived type inherits its base's fields *and* adds its own, so
    // `self.message` resolves on a subclass that also declares a `line`.
    // Re-declared names are deduped (own shadows inherited) so each name
    // occupies a single slot — keeping the inherited `message` at the offset
    // the native `ExceptionPayload` ABI expects even when a subclass
    // re-declares it.
    let (fields, layout) = match base {
        Some(base_id) => class_inherit::prepend_base_fields(
            ctx,
            decl,
            base_id,
            (members.fields, members.layout),
            span,
        ),
        None => (members.fields, members.layout),
    };

    record_field_layout_with_vis(ctx, id, layout);
    ctx.naming
        .sigs
        .method_tables
        .insert(id, members.method_table);
    ctx.naming.sigs.class_type_ids.insert(id);

    LoweredBody {
        base,
        traits,
        fields,
        method_ids: members.method_ids,
    }
}

/// `exception E : Base { … }` → [`HirTypeDef::Exception`].
///
/// The same body lowering a class gets, on a distinct circuit: never
/// tag-dispatched, matched through its own `subclass_closure`, rooted at
/// `Exception`. A `<…>` clause is refused rather than dropped — the fields are
/// lowered above, so dropping it would leave them naming an unresolvable
/// `TypeParam`.
pub(in crate::hir_builder) fn exception_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &ExceptionDecl,
    span: Span,
) -> HirTypeDef {
    if !decl.generic_params.is_empty() {
        ctx.err(SemanticError::exception_cannot_be_generic(&decl.name, span));
    }
    let body = lower_shared_body(ctx, id, exception_body(decl), span);
    HirTypeDef::Exception {
        name: decl.name.clone(),
        base: body.base,
        traits: body.traits,
        fields: body.fields,
        methods: body.method_ids,
        span,
    }
}

/// The shared view of an exception declaration. Its own function because
/// `lower_declarations` needs the same view to pair members with their
/// reserved ids.
pub(in crate::hir_builder) fn exception_body(decl: &ExceptionDecl) -> ClassBody<'_> {
    ClassBody {
        name: &decl.name,
        base: decl.base.as_ref(),
        traits: &decl.traits,
        members: &decl.members,
    }
}

/// The shared view of a class declaration.
pub(in crate::hir_builder) fn class_body(decl: &ClassDecl) -> ClassBody<'_> {
    ClassBody {
        name: &decl.name,
        base: decl.base_class.as_ref(),
        traits: &decl.traits,
        members: &decl.members,
    }
}

pub(in crate::hir_builder) fn class_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &ClassDecl,
    span: Span,
) -> HirTypeDef {
    // The layout the declaration promises, if it promises one — read here, at
    // the single point the declaration is seen, rather than re-derived later
    // from a shape that no longer carries the marker.
    layout_decl::record_declared_layout(
        ctx,
        id,
        RecordDecl {
            name: &decl.name,
            extern_abi: decl.extern_abi,
            annotations: &decl.annotations,
            site: Site::Class,
            span,
        },
    );
    let body = lower_shared_body(ctx, id, class_body(decl), span);

    let type_params: Vec<String> = decl.generic_params.iter().map(|p| p.name.clone()).collect();

    // Resolve each type parameter's trait bounds to trait ids, recorded
    // for the instantiation-time bound check (E0601). Only stored when at
    // least one parameter is bounded — most classes have none.
    if decl
        .generic_params
        .iter()
        .any(|p| !p.constraints.is_empty())
    {
        let bounds: Vec<Vec<TypeId>> = decl
            .generic_params
            .iter()
            .map(|p| {
                p.constraints
                    .iter()
                    .filter_map(|c| ctx.naming.ids.lookup_type(c))
                    .collect()
            })
            .collect();
        ctx.generics.param_bounds.insert(id, bounds);
    }

    HirTypeDef::Class {
        name: decl.name.clone(),
        base: body.base,
        traits: body.traits,
        fields: body.fields,
        methods: body.method_ids,
        type_params,
        // User-declared classes start as templates: no concrete
        // instantiation, no template id. Sema's instantiation pass
        // (`stdlib_class::instantiate`) clones them with these two
        // fields populated when `Foo<i32>` is referenced.
        type_args: Vec::new(),
        template_id: None,
        span,
        facts: Default::default(),
    }
}

/// Aggregated output of `lower_class_members`. The four fields are
/// returned together so the caller can install the class's HIR
/// def + the matching layout/method tables in one go.
struct LoweredClassMembers {
    fields: Vec<HirField>,
    layout: Vec<FieldLayoutEntry>,
    method_ids: Vec<FunctionId>,
    method_table: HashMap<String, Vec<MethodEntry>>,
}

/// Walk every member of a class declaration and split into:
/// - the field layout (HirField + visibility for access checks),
/// - the method id list (in declaration order),
/// - the per-class method table mapping method name → (id, fn).
///
/// Each method/ctor/dtor reference looks up the placeholder id
/// reserved by pass 1; a missed lookup emits `E0014` (pre-pass
/// missing) and skips the member rather than poisoning later
/// dispatch.
fn lower_class_members(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: ClassBody<'_>,
    span: Span,
) -> LoweredClassMembers {
    let mut fields: Vec<HirField> = Vec::new();
    let mut layout: Vec<FieldLayoutEntry> = Vec::new();
    for member in decl.members {
        match member {
            // A `static` field is class-level storage. It takes no instance
            // slot and no GEP offset, so it contributes nothing *here* — but
            // it is not dropped: `preregister_ids` registered it in pass 1 as
            // a global keyed `Class::FIELD`, which is where its type is
            // resolved, its initialiser const-folded, and its diagnostics
            // raised. An empty arm in a lowering loop usually means a
            // modifier read and discarded; this one means the member is
            // lowered somewhere a per-instance layout cannot express.
            //
            // It is still seen by `diagnose_duplicate_fields` above, so a
            // static and an instance field of one name collide — a class has
            // one member namespace, whichever side of the instance a member
            // lives on.
            ClassMember::Field(f) if f.is_static => {}
            ClassMember::Field(f) => {
                let hir_field = lower_field(ctx, f, span);
                layout.push(FieldLayoutEntry {
                    name: hir_field.name.clone(),
                    ty: hir_field.ty.clone(),
                    visibility: f.visibility,
                    declared_in: ctx.current_module,
                    declared_by: Some(id),
                    is_readonly: f.is_readonly,
                    // A class's construction site is its constructor, so the
                    // default is kept as source here and lowered there — the
                    // same rule a struct's default follows towards its literal.
                    default: f.default.as_deref().cloned(),
                });
                fields.push(hir_field);
            }
            // The method half is `class_methods`: the same walk runs in
            // `passes::preregister_method_tables` before any body is lowered,
            // which is what lets a call reach a class declared further down.
            ClassMember::Method(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => {}
        }
    }

    let methods = super::class_methods(ctx, decl, span, Diagnostics::Emit);

    LoweredClassMembers {
        fields,
        layout,
        method_ids: methods.method_ids,
        method_table: methods.method_table,
    }
}
