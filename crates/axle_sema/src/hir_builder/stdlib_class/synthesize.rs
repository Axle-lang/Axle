//! Per-class synthesis — turn a `HirClassExport` from the stdlib
//! metadata into an in-program [`HirTypeDef::Class`] entry, with
//! the right field layout (own or inherited), heap-vs-handle
//! lowering choice, and method tables wired through
//! [`super::register`].

use super::free_function;
use super::generic_template::{remap_template_method_slots, synthesise_generic_template_fn};
use super::register::{
    register_ctor_table_entry, register_empty_ctor, register_exception_ctor,
    register_external_ctor, register_synthetic_ctor,
};
use super::register_methods::register_methods;
use super::type_ref::{lower_type_ref, stdlib_visibility_to_ast};
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use axle_diagnostics::Span;
use axle_hir::naming::{EXCEPTION_CLASS_ROOTS, STDLIB_EXCEPTION_NAMES};
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{HirField, HirTypeDef, TypeId};

/// Synthesise the class named `class_name` if the stdlib metadata
/// knows about it. Returns the newly-allocated [`TypeId`] on hit
/// and `None` if no matching class exists.
///
/// Safe to call redundantly — if `types_by_name` already has the
/// name, the existing id is returned.
pub(in crate::hir_builder) fn synthesize(
    ctx: &mut LowerCtx,
    class_name: &str,
    span: Span,
) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(class_name) {
        return Some(id);
    }
    // Free-function imports (factories like `atomicI32New`,
    // top-level helpers like `println`) are handled separately —
    // register a native HirFunction so `functions_by_name` can
    // resolve calls to them. Returns `None` for classes so the
    // caller can still try the class path.
    if free_function::synthesize(ctx, class_name, span) {
        return None;
    }
    let (module_path, class_export) = ctx
        .stdlib_meta
        .find_class_any_module(class_name)
        .map(|(m, c)| (m.to_string(), c.clone()))?;

    let (own_fields, own_layout) = lower_fields(ctx, &class_export, span);

    // Prepend the immediate base class's field layout regardless of
    // whether the child declares its own fields — otherwise
    // `class HttpException extends IOException { code: i32; }` would
    // build a layout missing `message` / `cause` and every
    // `e.message` read from a catch handler would hit the wrong slot.
    // We synthesise the parent first (idempotent — `synthesize`
    // short-circuits on `lookup_type`), copy its layout entries,
    // then append the child's own.
    //
    // Inherited fields have no source form in the child class
    // declaration — attribute them to the call-site span (the user
    // reference that triggered synthesis) rather than a `(0, 0)`
    // sentinel. The parent's `extends` chain has already been
    // flattened into its own layout, so a single immediate-parent
    // lookup gathers every ancestor field transitively.
    let parent_id = class_export
        .extends
        .first()
        .and_then(|parent_name| synthesize(ctx, parent_name, span));
    let parent_layout = parent_id
        .and_then(|pid| ctx.naming.sigs.field_layouts.get(&pid).cloned())
        .unwrap_or_default();
    // Compose the inherited layout via the shared flattener: a name the
    // child re-declares shadows the inherited slot, so each name occupies
    // a single slot. Without the dedup an exception subclass would carry
    // one `message` per ancestor (`RuntimeException` → `[message,
    // message]`, …): the metadata infers a `message` field from every
    // `self.message = …` ctor in the chain. Keeps `message` at the single
    // stable offset the native `ExceptionPayload` ABI depends on.
    let (fields, layout) = crate::hir_builder::type_def::layout::flatten_inherited_layout(
        &parent_layout,
        own_fields,
        own_layout,
        span,
    );

    // Re-link the traits the metadata records this class as
    // implementing, resolving each name to its `TypeId` (synthesising
    // the trait first if a user reference hasn't already). Without
    // this the synthesised class would carry an empty `traits`
    // list, so assignability (`class_implements`) and the
    // trait-vtable pass would deny that e.g. a `FileInputStream` is
    // an `InputStream` — the subtype relation the source declares.
    let traits: Vec<TypeId> = class_export
        .implements
        .iter()
        .filter_map(|iface_name| {
            ctx.naming
                .ids
                .lookup_type(iface_name)
                .or_else(|| super::synthesize_trait(ctx, iface_name, span))
        })
        .collect();

    // Detect Throwable-hierarchy membership *before* the push so the type
    // is stamped as the distinct `HirTypeDef::Exception` circuit, not a
    // `Class`. Membership: a canonical stdlib exception name, an `extends`
    // root, or a parent already stamped throwable. Parents are synthesised
    // base-first, so the parent's variant is settled here — hence
    // `class_is_throwable` (the authoritative variant test) reads it back.
    // The canonical name list covers stdlib roots whose `extends` link is
    // unresolved across the stdlib / runtime crate boundary.
    let parent_is_exception = parent_id
        .map(|pid| ctx.program.class_is_throwable(pid))
        .unwrap_or(false);
    let is_exception_heap = STDLIB_EXCEPTION_NAMES.contains(&class_name)
        || class_export
            .extends
            .iter()
            .any(|e| EXCEPTION_CLASS_ROOTS.contains(&e.as_str()))
        || parent_is_exception;

    // `base` carries the immediate parent's `TypeId` so the synthesised
    // hierarchy shares one coherent `base` chain: `base_chain` reaches the
    // root, `subclass_closure` links each exception subclass to its
    // ancestors (polymorphic catch — `catch e : Exception` captures an
    // `IOException`). The flattened `fields` already hold every inherited
    // field, so `base` drives dispatch only, never layout.
    let type_def = if is_exception_heap {
        HirTypeDef::Exception {
            name: class_name.to_string(),
            base: parent_id,
            traits,
            fields: fields.clone(),
            methods: Vec::new(),
            span,
        }
    } else {
        HirTypeDef::Class {
            name: class_name.to_string(),
            base: parent_id,
            traits,
            fields: fields.clone(),
            methods: Vec::new(),
            type_params: class_export.generic_params.clone(),
            // Synthesised stdlib classes are templates — the instantiation
            // pass clones them when a `Foo<i32>` site is resolved.
            type_args: Vec::new(),
            template_id: None,
            span,
        }
    };
    let type_id = ctx.program.push_type(type_def);
    ctx.naming.ids.insert_type(class_name.to_string(), type_id);
    // A heap-lowered throwable stores the exception ref into the
    // catch-variable alloca (vs. a native `i64` handle class). `is_exception_heap`
    // is computed above, before the push, so the type is already stamped
    // `HirTypeDef::Exception`.
    //
    // A *regular* (body-bearing) stdlib class — at least one non-native
    // method whose body is compiled into `stdlib.bc` — is lowered as a
    // heap struct (real ctor + compiled methods), NOT a native `i64`
    // handle. Native handle classes expose only `native fn` methods
    // (`is_native`), so the presence of a body method is the sole
    // discriminator — *independent* of whether the class carries fields
    // (a field-less utility class with a body still belongs on the
    // struct-alloc path, not the native `_new` shim). Keeps `new C()` on
    // the standard struct-alloc path (`lower_alloc` + `invoke_ctor`).
    let is_regular_heap = !is_exception_heap
        && class_export.methods.iter().any(|m| {
            ctx.stdlib_meta
                .lookup_function(
                    &module_path,
                    &axle_hir::naming::qualified_method_key(class_name, m),
                )
                .map(|f| !f.is_native)
                .unwrap_or(false)
        });
    if !class_export.fields.is_empty() && !is_exception_heap && !is_regular_heap {
        ctx.program.add_stdlib_handle_class(type_id);
    } else {
        ctx.naming.sigs.class_type_ids.insert(type_id);
    }
    if is_exception_heap {
        ctx.program.add_stdlib_exception_class(type_id);
    }
    ctx.naming.sigs.field_layouts.insert(type_id, layout);

    let mut method_ids =
        register_methods(ctx, type_id, class_name, &module_path, &class_export, span);
    // Synthesise a `new` ctor: the stdlib `.axle` sources only declare
    // non-ctor methods, but the native side exposes
    // `__axle_stdlib_<module>_<Class>_new(args)`. MethodId placed after
    // regular methods so it can't collide with their method_tables entries.
    let ctor_method_idx = method_ids.len() as u32;
    // An exception class carries a real `(message)` ctor with a body
    // (`self.message = message`) so `super(message)` / `new X(msg)` link
    // and store the message; a handle class keeps the native `_new` stub
    // that maps to its Rust FFI symbol.
    let message_field_index = fields.iter().position(|f| f.name == "message");
    let ctor_fid = if is_exception_heap {
        match message_field_index {
            Some(idx) => Some(register_exception_ctor(
                ctx,
                type_id,
                class_name,
                ctor_method_idx,
                idx as u32,
                span,
            )),
            // A heap-lowered throwable with no `message` field (the
            // field-less root `Object`, or a user class `extends Object`)
            // has nothing to store and no native `_new` symbol — the
            // native stub `register_synthetic_ctor` emits would be an
            // undefined symbol at link time. Synthesise a defined, empty
            // real ctor with the heap-pointer self ABI instead.
            None => Some(register_empty_ctor(
                ctx,
                type_id,
                class_name,
                ctor_method_idx,
                &class_export.ctor_params,
                span,
            )),
        }
    } else if is_regular_heap {
        // Body-bearing stdlib class. A *generic* one (`HashMap<K, V>`)
        // carries its ctor body in the metadata: reconstruct it as a local
        // template (id-remapped, then monomorphised per instance) so the
        // user binary defines the ctor instead of linking a per-(K, V)
        // factory out of `stdlib.bc`. A non-generic one (`StringBuilder`),
        // or any class whose ctor isn't carried, still binds the extern
        // `__ctor` compiled into `stdlib.bc`.
        let ctor_export = ctx
            .stdlib_meta
            .lookup_function(&module_path, &axle_hir::naming::ctor_of(class_name))
            .cloned();
        match ctor_export {
            Some(export) if export.generic_body.is_some() => synthesise_generic_template_fn(
                ctx, type_id, class_name, &export, span,
            )
            .inspect(|&fid| {
                register_ctor_table_entry(ctx, type_id, ctor_method_idx, fid);
            }),
            _ => Some(register_external_ctor(
                ctx,
                type_id,
                class_name,
                &module_path,
                ctor_method_idx,
                &class_export.ctor_params,
                span,
            )),
        }
    } else {
        register_synthetic_ctor(
            ctx,
            type_id,
            class_name,
            &module_path,
            ctor_method_idx,
            &class_export.ctor_params,
            span,
        )
    };
    if let Some(ctor_fid) = ctor_fid {
        method_ids.push(ctor_fid);
    }

    // Back-fill the method list now that every method FunctionId is known.
    if let Some(
        HirTypeDef::Class { methods: slot, .. } | HirTypeDef::Exception { methods: slot, .. },
    ) = ctx.program.types_def_mut(type_id)
    {
        *slot = method_ids;
    }

    // A generic class's carried bodies address internal `self.method(…)`
    // calls by the stdlib build's method slots; now that the user method
    // table is final, re-map those slots by name (the ctor shifts them).
    if !class_export.method_slots.is_empty() {
        remap_template_method_slots(ctx, type_id, &class_export.method_slots, span);
    }

    Some(type_id)
}

fn lower_fields(
    ctx: &mut LowerCtx,
    export: &HirClassExport,
    span: Span,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let mut fields = Vec::with_capacity(export.fields.len());
    let mut layout = Vec::with_capacity(export.fields.len());
    for f in &export.fields {
        let ty = lower_type_ref(ctx, &f.ty, span);
        fields.push(HirField {
            name: f.name.clone(),
            ty: ty.clone(),
            span,
        });
        layout.push(FieldLayoutEntry {
            name: f.name.clone(),
            ty,
            visibility: stdlib_visibility_to_ast(f.visibility),
            // Stdlib-synthesised fields are never user-`readonly`.
            is_readonly: false,
        });
    }
    (fields, layout)
}
