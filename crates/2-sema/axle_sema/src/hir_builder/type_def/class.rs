//! `ClassDecl` → `HirTypeDef::Class` lowering (and, when `is_exception`,
//! `HirTypeDef::Exception` — the two share this body grammar).

use crate::error::SemanticError;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};
use crate::hir_builder::visibility::{resolve_rung, MemberForm};
use axle_ast::declaration::{ClassDecl, ClassMember};
use axle_ast::{FunctionDecl, Visibility};
use axle_diagnostics::Span;
use axle_hir::naming::is_internal;
use axle_hir::{naming, FunctionId, HirField, HirTypeDef, MethodId, TypeId};

use super::layout;
use super::{as_named, diagnose_duplicate_fields, lower_field, record_field_layout_with_vis};
use crate::error::msg::internal::pre_pass_label;

pub(in crate::hir_builder) fn class_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &ClassDecl,
    span: Span,
) -> HirTypeDef {
    // Diagnose duplicate *own* field names: a phantom slot would shift
    // every following offset, and on a class that compounds with the
    // inherited `ExceptionPayload` layout. A field that shadows an
    // inherited name is legal (handled by `flatten_inherited_layout`),
    // so the scope here is the class's own fields only.
    diagnose_duplicate_fields(
        ctx,
        decl.members.iter().filter_map(|m| match m {
            ClassMember::Field(f) => Some((f.name.as_str(), f.span)),
            _ => None,
        }),
    );
    // The layout the declaration promises, if it promises one — read here, at
    // the single point the declaration is seen, rather than re-derived later
    // from a shape that no longer carries the marker.
    super::layout_decl::record_declared_layout(
        ctx,
        id,
        &decl.name,
        decl.extern_abi,
        &decl.annotations,
        span,
    );
    let members = lower_class_members(ctx, id, decl, span);

    // Resolve inheritance *before* recording the field layout so we can
    // prepend the base's fields. Resolving the base may lazily synthesise
    // a stdlib class — that's fine since only the base's layout matters
    // here, not the current class's.
    let (base, traits) = lower_class_inheritance(ctx, decl, span);

    // A derived class inherits its base's fields *and* adds its own, so
    // `self.message` resolves on a subclass that also declares a `line`.
    // Re-declared names are deduped (own shadows inherited) so each name
    // occupies a single slot — keeping the inherited `message` at the
    // offset the native `ExceptionPayload` ABI expects even when a
    // subclass re-declares it.
    let (fields, layout) = match base {
        Some(base_id) => {
            prepend_base_fields(ctx, decl, base_id, (members.fields, members.layout), span)
        }
        None => (members.fields, members.layout),
    };

    record_field_layout_with_vis(ctx, id, layout);
    ctx.naming
        .sigs
        .method_tables
        .insert(id, members.method_table);
    ctx.naming.sigs.class_type_ids.insert(id);

    // `exception E { … }` shares the class body grammar and the same
    // field/base/method lowering above, but stamps a distinct
    // `HirTypeDef::Exception` — a separate circuit from `Class` (never
    // tag-dispatched, own `subclass_closure`, `Exception`-rooted). An
    // exception is non-generic: a `<…>` clause is rejected outright rather
    // than silently dropped, which would leave the fields lowered above
    // referencing an unresolvable `TypeParam`. Handled before the generic
    // bounds below so an exception never records a dead `class_param_bounds`
    // entry.
    if decl.is_exception {
        if !decl.generic_params.is_empty() {
            ctx.err(SemanticError::exception_cannot_be_generic(&decl.name, span));
        }
        return HirTypeDef::Exception {
            name: decl.name.clone(),
            base,
            traits,
            fields,
            methods: members.method_ids,
            span,
        };
    }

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
        ctx.class_param_bounds.insert(id, bounds);
    }

    HirTypeDef::Class {
        name: decl.name.clone(),
        base,
        traits,
        fields,
        methods: members.method_ids,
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

/// Prepend the immediate base-class fields to `own_fields`/`own_layout`
/// so a derived-class instance can read/write inherited fields (e.g.
/// `self.message` on a subclass of `Exception`). The base's layout is
/// itself already composed with *its* base, so the chain is covered
/// transitively — and `passes::preregister_field_layouts` records every
/// user class's layout in base-first order before any body lowers, so
/// the base layout is present here regardless of source declaration
/// order.
///
/// Delegates the own-shadows-inherited dedup to
/// [`super::layout::flatten_inherited_layout`]; inherited fields are
/// attributed to the subclass declaration `span`. Returns the inputs
/// unmodified only if the base genuinely carries no fields.
///
/// A base with **no recorded layout at all** is a different situation and
/// is not absorbed: the chain could not be flattened (depth bound, cycle,
/// or an unsynthesised stdlib base), and composing without it would place
/// every own field at the offset of an inherited one — a wrong GEP in
/// every access, with no diagnostic. It is reported as E0742 and the
/// class keeps its own fields only, so the rest of the compilation still
/// reports what it can.
fn prepend_base_fields(
    ctx: &mut LowerCtx,
    decl: &ClassDecl,
    base_id: TypeId,
    own: (Vec<HirField>, Vec<FieldLayoutEntry>),
    span: Span,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let (own_fields, own_layout) = own;
    let Some(base_layout) = ctx.naming.sigs.field_layouts.get(&base_id).cloned() else {
        let base = decl
            .base_class
            .as_ref()
            .and_then(as_named)
            .unwrap_or_default();
        ctx.err(SemanticError::base_layout_unavailable(
            &decl.name, base, span,
        ));
        return (own_fields, own_layout);
    };
    if base_layout.is_empty() {
        return (own_fields, own_layout);
    }
    layout::flatten_inherited_layout(&base_layout, own_fields, own_layout, span)
}

/// Aggregated output of `lower_class_members`. The four fields are
/// returned together so the caller can install the class's HIR
/// def + the matching layout/method tables in one go.
struct LoweredClassMembers {
    fields: Vec<HirField>,
    layout: Vec<FieldLayoutEntry>,
    method_ids: Vec<FunctionId>,
    method_table: std::collections::HashMap<String, Vec<MethodEntry>>,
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
    decl: &ClassDecl,
    span: Span,
) -> LoweredClassMembers {
    let mut fields: Vec<HirField> = Vec::new();
    let mut layout: Vec<FieldLayoutEntry> = Vec::new();
    let mut method_ids: Vec<FunctionId> = Vec::new();
    let mut method_table: std::collections::HashMap<String, Vec<MethodEntry>> =
        std::collections::HashMap::new();

    // Method overload disambiguation : the IdTable maps
    // `class::method` to one fid (last write wins), so two
    // overloads of `hash` both look up to the same id. Sema's
    // `preregister_ids::on_class` records the per-declaration-position fid;
    // `naming.class_method_fids` joins the class's `TypeId` to that list —
    // the single source of truth for the positional `(method, fid)` matching,
    // also consumed by `passes::lower_decls::lower_class_members`. Ctor / dtor
    // stay on the IdTable lookup path: they are unique per class, so the
    // IdTable holds the correct id by construction.
    //
    // Collected up front, releasing the shared borrow of `ctx.naming`, then
    // consumed in source-member order via a method counter — so the
    // interleaved member ordering (ctor / dtor positions included) is
    // preserved exactly.
    let method_fids = ctx.naming.class_method_fids(decl);
    let mut method_pos: usize = 0;

    for member in &decl.members {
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
            ClassMember::Method(m) => {
                let fid = method_fids.get(method_pos).copied().flatten();
                method_pos += 1;
                let Some(fid) = fid else {
                    ctx.err(SemanticError::pre_pass_missing(
                        &pre_pass_label::method(&naming::qualify(&decl.name, &m.name)),
                        span,
                    ));
                    continue;
                };
                let meth_id = MethodId::new(method_ids.len() as u32);
                method_ids.push(fid);
                method_table
                    .entry(m.name.clone())
                    .or_default()
                    .push(MethodEntry {
                        method: meth_id,
                        function: fid,
                        visibility: member_rung(ctx, m, span),
                        declared_in: ctx.current_module,
                    });
            }
            ClassMember::Constructor(_) => {
                let key = axle_hir::naming::ctor_of(&decl.name);
                let display_key = pre_pass_label::constructor(&key);
                register_class_member_fn(
                    ctx,
                    &key,
                    &display_key,
                    naming::CTOR_NAME,
                    span,
                    &mut method_ids,
                    &mut method_table,
                );
            }
            ClassMember::Destructor(_) => {
                let key = naming::dtor_of(&decl.name);
                let display_key = pre_pass_label::destructor(&key);
                register_class_member_fn(
                    ctx,
                    &key,
                    &display_key,
                    naming::DTOR_NAME,
                    span,
                    &mut method_ids,
                    &mut method_table,
                );
            }
        }
    }

    LoweredClassMembers {
        fields,
        layout,
        method_ids,
        method_table,
    }
}

/// Resolve `decl.base_class` and `decl.traits` to concrete
/// `TypeId`s via the `IdTable`. Unknown names silently drop —
/// the duplicate diagnostic would have already fired during
/// preregister; emitting again here would double-report.
fn lower_class_inheritance(
    ctx: &mut LowerCtx,
    decl: &ClassDecl,
    span: Span,
) -> (Option<TypeId>, Vec<TypeId>) {
    // An `exception` desugars with its base explicit; a `class`'s `: …`
    // clause leaves `base_class` None and lists every supertype in
    // `traits`. In the latter case we classify each: an id flagged a class
    // in `class_type_ids` (stamped at preregister, so reliable here even
    // for forward references) is the base, everything else is a trait.
    if let Some(base_ty) = &decl.base_class {
        let base = resolve_inherited_type(ctx, base_ty, span);
        let traits = decl
            .traits
            .iter()
            .filter_map(|t| resolve_inherited_type(ctx, t, span))
            .collect();
        // The `extends Exception` (E0001) and cycle (E0032) rejections need
        // the complete base chain (a forward-referenced base is still a
        // placeholder here in pass 3), so they live in
        // `passes::check_inheritance`, order-independent.
        return (base, traits);
    }

    let mut base: Option<TypeId> = None;
    let mut traits: Vec<TypeId> = Vec::new();
    for t in &decl.traits {
        let Some(id) = resolve_inherited_type(ctx, t, span) else {
            continue;
        };
        if ctx.naming.sigs.class_type_ids.contains(&id) {
            if base.is_some() {
                ctx.err(SemanticError::multiple_base_classes(&decl.name, span));
            } else {
                base = Some(id);
            }
        } else {
            traits.push(id);
        }
    }
    (base, traits)
}

/// Resolve a base-class / trait reference to a registered
/// `TypeId`. An unnamed (e.g. structural / tuple / function) base
/// pushes E0001 and an unknown named base pushes E0014; both return
/// `None` so the caller keeps walking the rest of the inheritance
/// list without poisoning the HIR.
fn resolve_inherited_type(
    ctx: &mut LowerCtx,
    ty: &axle_ast::AxleType,
    span: Span,
) -> Option<TypeId> {
    let Some(name) = as_named(ty) else {
        ctx.err(SemanticError::class_base_not_named(span));
        return None;
    };
    if let Some(id) = ctx.naming.ids.lookup_type(name) {
        return Some(id);
    }
    // Stdlib `.axle` sources can extend classes that live in
    // sibling modules — e.g. `class IOException extends Exception`
    // where `Exception` is declared in `runtime/lang`. The full
    // resolution table isn't available during single-module sema
    // (each stdlib file is analysed in isolation), so under
    // `is_stdlib_module` we silently drop unknown bases rather
    // than throwing E0014. The codegen pass that materialises the
    // class layout sees the merged metadata and binds the parent
    // properly there.
    if ctx.is_stdlib_module {
        return None;
    }
    // User code path: lazy-synthesise the stdlib class so a user
    // declaration like `exception MyError { … }` (which derives
    // `Exception`) resolves without an explicit `use std::lang::Exception;`.
    // `find_class_any_module` is the gate — traits / enums
    // fall through silently and the E0014 below fires.
    if ctx.stdlib_meta.find_class_any_module(name).is_some() {
        crate::hir_builder::stdlib_class::synthesize(ctx, name, span);
        if let Some(id) = ctx.naming.ids.lookup_type(name) {
            return Some(id);
        }
    }
    // A stdlib *trait* named in the clause (`implements Eq`, pushed by
    // `@derive`, or a hand-written `class C : Closeable`) must also be
    // lazy-synthesised — otherwise the reference resolves to nothing and
    // E0014 fires even though the trait exists in the stdlib metadata.
    if ctx.stdlib_meta.find_trait_any_module(name).is_some() {
        if let Some(id) = crate::hir_builder::stdlib_class::synthesize_trait(ctx, name, span) {
            return Some(id);
        }
    }
    ctx.err(SemanticError::undefined_type(name, span));
    None
}

/// Body shared by Method / Constructor / Destructor registration
/// — look up the pre-reserved `FunctionId`, append it to the
/// method id list, and bind it in the method table under
/// `table_key`. On a miss, emit `pre_pass_missing(display_key)`
/// and skip the member.
fn register_class_member_fn(
    ctx: &mut LowerCtx,
    lookup_key: &str,
    display_key: &str,
    table_key: &str,
    span: Span,
    method_ids: &mut Vec<FunctionId>,
    method_table: &mut std::collections::HashMap<String, Vec<MethodEntry>>,
) {
    let Some(fn_id) = ctx.naming.ids.lookup_function(lookup_key) else {
        ctx.err(SemanticError::pre_pass_missing(display_key, span));
        return;
    };
    let meth_id = MethodId::new(method_ids.len() as u32);
    method_ids.push(fn_id);
    method_table
        .entry(table_key.to_string())
        .or_default()
        .push(MethodEntry {
            method: meth_id,
            function: fn_id,
            // A constructor / destructor is reached by `new C()` and by
            // teardown, not through a name the ladder governs: a class you can
            // name is a class you can build.
            visibility: Visibility::Public,
            declared_in: ctx.current_module,
        });
}

/// The rung a class method sits at, refusing the one contradiction the two
/// spellings of privacy can produce.
///
/// `__` names the reserved internal namespace, which carries three jobs
/// besides privacy — collision refusal, builtin dispatch key, ABI symbol
/// name. A widening marker on such a name would leave the method reachable
/// while every reader of [`axle_hir::HirFunction::is_private`] still derived
/// "private" from the prefix, and the relational discharges read that field
/// to claim a class's own methods are the complete set of a helper's call
/// sites. Refusing the pair keeps the two answers one answer.
fn member_rung(ctx: &mut LowerCtx, m: &FunctionDecl, span: Span) -> Visibility {
    let rung = resolve_rung(MemberForm::Class, m.visibility);
    if is_internal(&m.name) && rung != Visibility::Private {
        ctx.err(SemanticError::visibility_on_internal_method(&m.name, span));
        return Visibility::Private;
    }
    rung
}
