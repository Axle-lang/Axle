//! Generic-class instantiation: `ArrayList<i32>` → fresh
//! substituted `HirTypeDef::Class`, cached on
//! `LowerCtx::generic_instances` keyed by `(template_id, mono_dims)`
//! so `ArrayList<MyClass>` and `ArrayList<i32>` share one
//! instantiation (both collapse to the i32 mono dim).
//!
//! - Fields: cloned with `TypeParam(i) → type_args[i]`.
//! - Methods: cloned per-instantiation with FFI symbols mangled
//!   through `mangle_generic_method` and signatures substituted.
//! - Method tables: rebuilt from the cloned methods so dispatch
//!   never falls back to the template (which still carries
//!   TypeParam in its signatures).
//! - Inheritance hooks: `stdlib_handle_classes` /
//!   `class_type_ids` inherited from the template.
//!
//! `try_instantiate` returns `Some(HirType::Error)` on type
//! errors (arity mismatch, non-generic class with args, arg with
//! no flat ABI representation) and `None` when the name isn't a
//! generic class (caller falls back to the standard resolver).
//!
//! Split into per-concern submodules:
//! * [`subst`]        — `substitute`, `remap_user_id`,
//!                      `contains_type_param`.
//! * [`method_clone`] — `clone_method_for_instance` +
//!                      `parse_stdlib_method_symbol`.

mod body_subst;
mod method_clone;
mod subst;

pub(crate) use subst::substitute;

use super::synthesize;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;
use axle_ast::AxleType;
use axle_diagnostics::Span;
use axle_hir::{HirField, HirType, HirTypeDef, TypeId};

use method_clone::clone_method_for_instance;
use subst::contains_type_param;

// Hard cap on `try_instantiate` recursion depth. A self-referential
// generic like `class Bad<T> { x: Bad<Box<T>>; }` would otherwise
// recurse forever (each step adds a `Box<_>` layer). 64 levels is
// well past any realistic nesting (`HashMap<i32, ArrayList<File>>`
// peaks at 3) and small enough to bound stack growth.
const MAX_INSTANTIATE_DEPTH: u32 = 64;

/// Context-aware mono dimension resolution.
///
/// Wraps [`HirType::mono_dimension`] for primitives and extends it
/// for class types: any class id — whether an `i64`-handle stdlib
/// class or an 8-byte heap pointer — collapses to the `i64` mono
/// dimension, because both are 64-bit-wide values at the ABI level
/// (`stdlib_handle_classes` lower to an `i64` raw pointer; non-handle
/// class ids are heap pointers, also 64-bit).
///
/// - `User(id)` / `HeapOwned<User(id)>` / `HeapShared<User(id)>` /
///   `Borrow<User(id)>` / `ArenaRef<User(id)>` → `Some("i64")`.
/// - Anything else falls through to [`HirType::mono_dimension`].
///
/// Handle classes MUST collapse to `"i64"`, never `"i32"`: a
/// 64-bit raw pointer routed through the `_i32` mono dimension
/// would silently truncate every `ArrayList<File>` / `HashMap<…,
/// Socket>` store at the call boundary.
pub(crate) fn mono_dimension_in(ty: &HirType) -> Option<&'static str> {
    let user_id = match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _) => match inner.as_ref() {
            HirType::User(id) => Some(*id),
            _ => None,
        },
        _ => None,
    };
    if user_id.is_some() {
        return Some("i64");
    }
    ty.mono_dimension()
}

/// Try to instantiate a generic class. Returns:
///
/// - `Some(HirType::User(instantiation_id))` on success — the
///   substituted instantiation is registered (or retrieved from
///   cache).
/// - `Some(HirType::Error)` on instantiation error (already
///   reported through `ctx.errors`).
/// - `None` when the name does NOT refer to a known generic class
///   — caller should fall back to the standard resolver.
pub(in crate::hir_builder) fn try_instantiate(
    ctx: &mut LowerCtx,
    name: &str,
    generic_args: &[AxleType],
    span: Span,
) -> Option<HirType> {
    ctx.instantiate_depth += 1;
    if ctx.instantiate_depth > MAX_INSTANTIATE_DEPTH {
        ctx.errors
            .push(SemanticError::generic_instantiation_too_deep(
                name,
                MAX_INSTANTIATE_DEPTH,
                span,
            ));
        ctx.instantiate_depth -= 1;
        return Some(HirType::Error);
    }
    let result = try_instantiate_inner(ctx, name, generic_args, span);
    ctx.instantiate_depth -= 1;
    result
}

fn try_instantiate_inner(
    ctx: &mut LowerCtx,
    name: &str,
    generic_args: &[AxleType],
    span: Span,
) -> Option<HirType> {
    // Lazy-synthesise stdlib classes on first reference. Non-prelude
    // library classes require an explicit `use`; synthesise anyway so
    // downstream errors don't cascade past the actionable diagnostic.
    let template_id = ctx.naming.ids.lookup_type(name).or_else(|| {
        if let Some((module_path, _)) = ctx.stdlib_meta.find_class_any_module(name) {
            if !ctx.stdlib_meta.is_prelude_auto_visible(name) && !ctx.is_stdlib_module {
                let module_path = module_path.to_owned();
                ctx.errors
                    .push(crate::error::SemanticError::stdlib_type_needs_use(
                        name,
                        &module_path,
                        span,
                    ));
            }
            synthesize(ctx, name, span)
        } else {
            None
        }
    })?;
    // One snapshot of the template's class def covers every fetch
    // below. Bounds-checked: `naming.ids` may have a pre-pass entry
    // whose `program.types` slot isn't filled yet — bail rather
    // than panic.
    let template_def = ctx
        .program
        .types
        .get(template_id.0 as usize)
        .map(|(_, def)| def.clone())?;
    let (
        template_params,
        template_fields,
        template_methods,
        template_is_abstract,
        template_base,
        template_interfaces,
    ) = match template_def {
        HirTypeDef::Class {
            type_params,
            fields,
            methods,
            is_abstract,
            base,
            interfaces,
            ..
        } if !type_params.is_empty() => {
            (type_params, fields, methods, is_abstract, base, interfaces)
        }
        HirTypeDef::Class { type_params, .. } if type_params.is_empty() => {
            ctx.errors
                .push(SemanticError::non_generic_class_with_type_args(name, span));
            return Some(HirType::Error);
        }
        // Non-class named type — let the standard resolver handle
        // it (e.g. `Task<T>` is a builtin wrapper).
        _ => return None,
    };

    if generic_args.len() != template_params.len() {
        ctx.errors.push(SemanticError::generic_arity_mismatch(
            name,
            template_params.len(),
            generic_args.len(),
            span,
        ));
        return Some(HirType::Error);
    }

    let resolved_args: Vec<HirType> = generic_args
        .iter()
        .map(|g| resolve_type(ctx, g, span))
        .collect();

    // Forwarded generic (`class ArrayList<T> implements List<T>`):
    // don't materialise — the real instantiation happens at user
    // sites with concrete args. Return the template id unchanged.
    if resolved_args.iter().any(contains_type_param) {
        return Some(HirType::User(template_id));
    }

    // An arg that failed to resolve (`ArrayList<Unknown>`) already
    // pushed its E0014 in `resolve_type`. Bail before the mono-dim scan
    // so we don't stack a second, redundant `generic_arg_no_flat_abi`
    // diagnostic on the same span for the one underlying cause.
    if resolved_args.iter().any(|a| matches!(a, HirType::Error)) {
        return Some(HirType::Error);
    }

    // Refuse args with no flat ABI shape (Array, Tuple, …).
    let mut mono_dims: Vec<&'static str> = Vec::with_capacity(resolved_args.len());
    for (idx, arg) in resolved_args.iter().enumerate() {
        match mono_dimension_in(arg) {
            Some(dim) => mono_dims.push(dim),
            None => {
                ctx.errors
                    .push(SemanticError::generic_arg_no_flat_abi(name, idx + 1, span));
                return Some(HirType::Error);
            }
        }
    }

    let cache_key = (template_id, mono_dims.clone());
    if let Some(&existing) = ctx.generic_instances.get(&cache_key) {
        return Some(wrap_class_or_handle(ctx, existing));
    }

    let substituted_fields: Vec<HirField> = template_fields
        .iter()
        .map(|f| HirField {
            name: f.name.clone(),
            ty: substitute(&f.ty, &resolved_args),
            span: f.span,
        })
        .collect();

    let pretty_name = format!("{}<{}>", name, mono_dims.join(", "));

    // Push first with empty `methods` — the per-method clones need
    // `instance_id` for their `HirFunctionKind::Method.class` field.
    let instance_id = ctx.program.push_type(HirTypeDef::Class {
        name: pretty_name,
        is_abstract: template_is_abstract,
        base: template_base,
        interfaces: template_interfaces,
        fields: substituted_fields,
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: resolved_args.clone(),
        template_id: Some(template_id),
        span,
    });

    // Clone methods per-instantiation with substituted sigs + mangled
    // FFI symbols. Keep a `template_fid → instance_fid` map for the
    // dispatch-table rebuild below: re-parsing the mangled name would
    // mis-split `…_ArrayList_i32_add` and assign the method to the
    // key "i32_add" instead of "add".
    let inst = method_clone::Instantiation {
        template_class_name: name,
        mono_dims: &mono_dims,
        resolved_args: &resolved_args,
        template_id,
        instance_id,
    };
    let mut fid_map: std::collections::HashMap<axle_hir::FunctionId, axle_hir::FunctionId> =
        std::collections::HashMap::new();
    let instance_methods: Vec<axle_hir::FunctionId> = template_methods
        .iter()
        .filter_map(|&fid| {
            let new_fid = clone_method_for_instance(ctx, fid, &inst)?;
            fid_map.insert(fid, new_fid);
            Some(new_fid)
        })
        .collect();
    if let Some(HirTypeDef::Class { methods: slot, .. }) = ctx.program.types_def_mut(instance_id) {
        *slot = instance_methods;
    }

    // Inherit handle/class-type registrations from the template.
    if ctx.program.stdlib_handle_classes.contains(&template_id) {
        ctx.program.add_stdlib_handle_class(instance_id);
    }
    if ctx.naming.sigs.class_type_ids.contains(&template_id) {
        ctx.naming.sigs.class_type_ids.insert(instance_id);
    }

    clone_field_layout(ctx, template_id, instance_id, &resolved_args);
    rebuild_method_table(ctx, template_id, instance_id, &fid_map);

    ctx.generic_instances.insert(cache_key, instance_id);
    Some(wrap_class_or_handle(ctx, instance_id))
}

/// Clone the template's field layout into the instantiation, mapping
/// each entry type through the type-argument substitution.
fn clone_field_layout(
    ctx: &mut LowerCtx,
    template_id: TypeId,
    instance_id: TypeId,
    resolved_args: &[HirType],
) {
    let Some(layout) = ctx.naming.sigs.field_layouts.get(&template_id).cloned() else {
        return;
    };
    let substituted_layout: Vec<_> = layout
        .into_iter()
        .map(|entry| crate::hir_builder::ctx::FieldLayoutEntry {
            name: entry.name,
            ty: substitute(&entry.ty, resolved_args),
            visibility: entry.visibility,
            is_readonly: entry.is_readonly,
        })
        .collect();
    ctx.naming
        .sigs
        .field_layouts
        .insert(instance_id, substituted_layout);
}

/// Build the instantiation's dispatch table from the template's: the
/// template keys on the unmangled short method names (`"add"`, `"get"`),
/// so reuse those keys and rewrite each `MethodEntry`'s `FunctionId`
/// through `fid_map`. Re-parsing the mangled clone name would mis-split
/// `…_ArrayList_i32_add` into the key `"i32_add"`.
fn rebuild_method_table(
    ctx: &mut LowerCtx,
    template_id: TypeId,
    instance_id: TypeId,
    fid_map: &std::collections::HashMap<axle_hir::FunctionId, axle_hir::FunctionId>,
) {
    let template_table = ctx
        .naming
        .sigs
        .method_tables
        .get(&template_id)
        .cloned()
        .unwrap_or_default();
    let mut table: std::collections::HashMap<String, Vec<crate::hir_builder::ctx::MethodEntry>> =
        std::collections::HashMap::new();
    for (short, entries) in template_table {
        let remapped: Vec<_> = entries
            .into_iter()
            .filter_map(|e| {
                fid_map
                    .get(&e.function)
                    .map(|&new_fid| crate::hir_builder::ctx::MethodEntry {
                        method: e.method,
                        function: new_fid,
                    })
            })
            .collect();
        if !remapped.is_empty() {
            table.insert(short, remapped);
        }
    }
    ctx.naming.sigs.method_tables.insert(instance_id, table);
}

/// Mirror [`crate::hir_builder::tables::resolve_user_type_in`]: when the
/// resolved id is a class type (recorded in
/// `sigs.class_type_ids` — both user-declared classes and stdlib
/// non-handle classes go there), wrap the bare `User(id)` in
/// `HeapOwned` so callers downstream (variable-decl typing, method
/// dispatch, escape analysis) treat the generic instance the same
/// way a non-generic class would. Stdlib handle classes
/// (`stdlib_handle_classes`) stay bare — they lower to an `i64`
/// value at the ABI layer and aren't reference types.
fn wrap_class_or_handle(ctx: &LowerCtx, id: TypeId) -> HirType {
    if ctx.naming.sigs.class_type_ids.contains(&id) {
        HirType::HeapOwned(Box::new(HirType::User(id)))
    } else {
        HirType::User(id)
    }
}

/// Look up a method's substituted signature given the receiver's
/// instantiation TypeId. Used by call-site typecheck.
///
/// Returns `None` if the type isn't a generic instantiation —
/// caller should use the method's raw signature.
pub(crate) fn method_substitution(ctx: &LowerCtx, receiver: TypeId) -> Option<Vec<HirType>> {
    let def = ctx
        .program
        .types
        .get(receiver.0 as usize)
        .map(|(_, def)| def)?;
    match def {
        HirTypeDef::Class { type_args, .. } if !type_args.is_empty() => Some(type_args.clone()),
        _ => None,
    }
}
