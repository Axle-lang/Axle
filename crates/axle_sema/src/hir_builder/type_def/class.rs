//! `ClassDecl` → `HirTypeDef::Class` lowering.

use crate::error::SemanticError;
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx, MethodEntry};
use axle_ast::declaration::{ClassDecl, ClassMember};
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, HirField, HirTypeDef, MethodId, TypeId};

use super::{as_named, lower_field, record_field_layout_with_vis};
use crate::error::msg::internal::pre_pass_label;

pub(in crate::hir_builder) fn class_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &ClassDecl,
    span: Span,
) -> HirTypeDef {
    let members = lower_class_members(ctx, decl, span);

    // Resolve inheritance *before* recording the field layout so we can
    // prepend the base's fields. Resolving the base may lazily synthesise
    // a stdlib class — that's fine since only the base's layout matters
    // here, not the current class's.
    let (base, interfaces) = lower_class_inheritance(ctx, decl, span);

    // A derived class inherits its base's fields *and* adds its own, so
    // `this.message` resolves on a subclass that also declares a `line`.
    // Re-declared names are deduped (own shadows inherited) so each name
    // occupies a single slot — keeping the inherited `message` at the
    // offset the native `ExceptionPayload` ABI expects even when a
    // subclass re-declares it.
    let (fields, layout) = match base {
        Some(base_id) => prepend_base_fields(ctx, base_id, members.fields, members.layout),
        None => (members.fields, members.layout),
    };

    record_field_layout_with_vis(ctx, id, layout);
    ctx.naming
        .sigs
        .method_tables
        .insert(id, members.method_table);
    ctx.naming.sigs.class_type_ids.insert(id);

    let type_params: Vec<String> = decl.generic_params.iter().map(|p| p.name.clone()).collect();
    HirTypeDef::Class {
        name: decl.name.clone(),
        is_abstract: decl.is_abstract,
        base,
        interfaces,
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
    }
}

/// Prepend the immediate base-class fields to `own_fields`/`own_layout`
/// so a derived-class instance can read/write inherited fields (e.g.
/// `this.message` on a subclass of `Exception`). The base's layout is
/// itself already composed with *its* base, so the chain is covered
/// transitively.
///
/// A field the derived class re-declares shadows the inherited one: the
/// base entry is skipped so each name occupies a single slot. This keeps
/// the inherited `message` at a single, stable offset — the field order
/// the native `ExceptionPayload` ABI depends on — even when a subclass
/// re-declares it.
///
/// Uses the layout table (not the HIR program's type vec) to get visibility
/// data for access checks. Returns the inputs unmodified if the base has no
/// registered layout yet (forward declaration, circular reference, etc.).
fn prepend_base_fields(
    ctx: &LowerCtx,
    base_id: TypeId,
    own_fields: Vec<HirField>,
    own_layout: Vec<FieldLayoutEntry>,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let Some(base_layout) = ctx.naming.sigs.field_layouts.get(&base_id) else {
        return (own_fields, own_layout);
    };
    if base_layout.is_empty() {
        return (own_fields, own_layout);
    }
    let own_names: std::collections::HashSet<&str> =
        own_layout.iter().map(|e| e.name.as_str()).collect();
    let inherited_span = Span::new(0, 0);
    let mut fields = Vec::with_capacity(base_layout.len() + own_fields.len());
    let mut layout = Vec::with_capacity(base_layout.len() + own_layout.len());
    for entry in base_layout {
        if own_names.contains(entry.name.as_str()) {
            continue;
        }
        fields.push(HirField {
            name: entry.name.clone(),
            ty: entry.ty.clone(),
            span: inherited_span,
        });
        layout.push(entry.clone());
    }
    fields.extend(own_fields);
    layout.extend(own_layout);
    (fields, layout)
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
fn lower_class_members(ctx: &mut LowerCtx, decl: &ClassDecl, span: Span) -> LoweredClassMembers {
    let mut fields: Vec<HirField> = Vec::new();
    let mut layout: Vec<FieldLayoutEntry> = Vec::new();
    let mut method_ids: Vec<FunctionId> = Vec::new();
    let mut method_table: std::collections::HashMap<String, Vec<MethodEntry>> =
        std::collections::HashMap::new();

    // Method overload disambiguation : the IdTable maps
    // `class::method` to one fid (last write wins), so two
    // overloads of `hash` both look up to the same id. Sema's
    // `preregister_ids::on_class` records the per-declaration-
    // position fid in `class_method_decl_fids` so we can pick the
    // right one here instead of going through the lossy IdTable
    // lookup. Ctor / dtor stay on the lookup path — they're unique
    // per class so the IdTable holds the correct id by construction.
    let class_id = ctx.naming.ids.lookup_type(&decl.name);
    let method_fids: Vec<FunctionId> = class_id
        .and_then(|id| ctx.naming.sigs.class_method_decl_fids.get(&id).cloned())
        .unwrap_or_default();
    let mut method_pos: usize = 0;

    for member in &decl.members {
        match member {
            ClassMember::Field(f) => {
                let hir_field = lower_field(ctx, f, span);
                layout.push(FieldLayoutEntry {
                    name: hir_field.name.clone(),
                    ty: hir_field.ty.clone(),
                    visibility: f.visibility,
                    is_readonly: f.is_readonly,
                });
                fields.push(hir_field);
            }
            ClassMember::Method(m) => {
                let fid = method_fids.get(method_pos).copied();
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
                    });
            }
            ClassMember::Constructor(_) => {
                let key = axle_hir::naming::ctor_of(&decl.name);
                let display_key = format!("constructor `{}`", key);
                register_class_member_fn(
                    ctx,
                    &key,
                    &display_key,
                    axle_hir::naming::CTOR_NAME,
                    span,
                    &mut method_ids,
                    &mut method_table,
                );
            }
            ClassMember::Destructor(_) => {
                let key = naming::dtor_of(&decl.name);
                let display_key = format!("destructor `{}`", key);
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

/// Resolve `decl.base_class` and `decl.interfaces` to concrete
/// `TypeId`s via the `IdTable`. Unknown names silently drop —
/// the duplicate diagnostic would have already fired during
/// preregister; emitting again here would double-report.
fn lower_class_inheritance(
    ctx: &mut LowerCtx,
    decl: &ClassDecl,
    span: Span,
) -> (Option<TypeId>, Vec<TypeId>) {
    let base = decl
        .base_class
        .as_ref()
        .and_then(|t| resolve_inherited_type(ctx, t, span));
    // A user `class` may not extend `Exception` (or any of its
    // subclasses) — declare it with `exception X(...)` instead. The
    // desugared `exception` form sets `is_exception` and is exempt;
    // the stdlib roots (`Throwable` / `Error` / `Object`) don't descend
    // from `Exception`, so they pass. In stdlib modules a base may not
    // resolve (cross-module isolation → `base` is `None`), so the rule
    // naturally only bites user code where the base is resolvable.
    if !decl.is_exception {
        if let (Some(base_id), Some(exc_id)) = (base, ctx.naming.ids.lookup_type("Exception")) {
            if base_id == exc_id || ctx.program.class_extends(base_id, exc_id) {
                ctx.err(SemanticError::class_extends_exception_forbidden(
                    &decl.name, span,
                ));
            }
        }
    }
    let interfaces = decl
        .interfaces
        .iter()
        .filter_map(|t| resolve_inherited_type(ctx, t, span))
        .collect();
    (base, interfaces)
}

/// Resolve a base-class / interface reference to a registered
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
        ctx.err(SemanticError::type_mismatch(
            "class base must be a named type (interfaces or classes)",
            span,
        ));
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
    // declaration like `exception MyError(...)` (which derives
    // `Exception`) resolves without an explicit `use std::lang::Exception;`.
    // `find_class_any_module` is the gate — interfaces / enums
    // fall through silently and the E0014 below fires.
    if ctx.stdlib_meta.find_class_any_module(name).is_some() {
        crate::hir_builder::stdlib_class::synthesize(ctx, name, span);
        if let Some(id) = ctx.naming.ids.lookup_type(name) {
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
        });
}
