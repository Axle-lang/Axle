//! Per-class synthesis — turn a `HirClassExport` from the stdlib
//! metadata into an in-program [`HirTypeDef::Class`] entry, with
//! the right field layout (own or inherited), heap-vs-handle
//! lowering choice, and method tables wired through
//! [`super::register`].

use axle_common::abi;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ClassOrigin;

use axle_hir::program::{HirField, HirTypeDef};
use axle_hir_exports::HirClassExport;

use super::abstract_instances;
use super::definition::{abandon_dispatch, lower_fields, placeholder, stamp_origin};
use super::free_function;
use super::generic_template::{
    remap_template_method_slots, synthesise_generic_template_fn, StdlibSlots,
};
use super::handle_verdict::StdlibClassShape;
use super::register::{
    register_ctor_table_entry, register_empty_ctor, register_exception_ctor,
    register_external_ctor, register_synthetic_ctor, CtorSite,
};
use super::register_dtor::{register_external_dtor, DtorSite};
use super::register_methods::register_methods;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{LowerCtx, ParentBlock};
use crate::hir_builder::type_def::layout;

/// Synthesise the class named `class_name` if the stdlib metadata
/// knows about it. Returns the newly-allocated [`TypeId`] on hit
/// and `None` if no matching class exists.
///
/// Safe to call redundantly — if `types_by_name` already has the name, the
/// existing id is returned. Safe to re-enter through a field, too: the id is
/// reserved and the name registered **before** the parent and the field
/// types are lowered (the discipline `synthesize_trait` and `synthesize_enum`
/// follow), so a class whose field is typed as itself — a list node — resolves
/// to the reserved id instead of coming back here. What is not legal is
/// inheriting a class whose own layout is unfinished — either because the
/// `extends` chain cycles, or because that class reached this one from one of
/// its own fields. [`LowerCtx::parent_layout_block`] detects both and names
/// which one it is, so each is reported for what it is rather than laying the
/// parent out from a placeholder.
pub(in crate::hir_builder) fn synthesize(
    ctx: &mut LowerCtx,
    class_name: &str,
    span: Span,
) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(class_name) {
        return Some(id);
    }
    // Free-function imports (factories, top-level helpers) are handled separately:
    // they register a native `HirFunction` so `functions_by_name` resolves calls.
    // Returns `None` for classes so the caller can still try the class path.
    if free_function::synthesize(ctx, class_name, span) {
        return None;
    }
    let (module_path, class_export) = ctx
        .stdlib_meta
        .find_class_any_module(class_name)
        .map(|(m, c)| (m.to_string(), c.clone()))?;
    if let Some(id) = ctx.synthesized_type(class_name) {
        return Some(id);
    }
    let span = super::imported_at(span);

    // Reserve the id and register the name first: the definition pushed here is a
    // placeholder, replaced in `ClassSite::materialise`, but its id is final, so every
    // reference the parent or a field makes resolves to it.
    let type_id = ctx
        .program
        .push_type(placeholder(class_name, &class_export, span));
    ctx.naming.ids.insert_type(class_name.to_string(), type_id);
    // The circuit, inserted before anything resolves a reference to this class:
    // `resolve_user_type` reads `class_type_ids` to tell a class reference from a
    // by-value `User(id)`. The verdict reads only the export and the metadata.
    let shape = StdlibClassShape::of(ctx, &module_path, class_name, &class_export);
    if shape.is_handle() {
        ctx.program.add_stdlib_handle_class(type_id);
    } else {
        ctx.naming.sigs.class_type_ids.insert(type_id);
    }
    ctx.with_layout_in_progress(class_name, |ctx| {
        ClassSite {
            type_id,
            class_name,
            module_path,
            export: class_export,
            shape,
            span,
        }
        .materialise(ctx)
    });
    Some(type_id)
}

/// One stdlib class being turned into a [`HirTypeDef`]: what the metadata says
/// about it, and the id [`synthesize`] reserved for it.
struct ClassSite<'a> {
    type_id: TypeId,
    class_name: &'a str,
    module_path: String,
    export: HirClassExport,
    shape: StdlibClassShape,
    span: Span,
}

impl ClassSite<'_> {
    /// Build the class from its export — replacing the placeholder
    /// [`synthesize`] reserved — register its provenance, and wire its
    /// constructor and method table.
    fn materialise(self, ctx: &mut LowerCtx) {
        let (type_id, class_name, span) = (self.type_id, self.class_name, self.span);
        // Before the fields resolve: they, the signatures and the carried bodies
        // name these instances.
        let abstract_slots = abstract_instances::mint_all(ctx, type_id, &self.export, span);
        let (own_fields, own_layout) = lower_fields(ctx, &self.export, span);

        // The parent is laid out first and its layout prepended, even when the
        // child declares no fields; laying the child out as a root would give a
        // wrong field offset at every access.
        let parent_id = self.lower_parent(ctx);
        let parent_layout = parent_id
            .and_then(|pid| ctx.naming.sigs.field_layouts.get(&pid).cloned())
            .unwrap_or_default();
        // The flattener dedups by name: a re-declared `message` must shadow the
        // inherited slot, or the native `ExceptionPayload` ABI reads the wrong
        // offset.
        let (fields, layout) =
            layout::flatten_inherited_layout(&parent_layout, own_fields, own_layout, span);

        // Without the re-link the class carries an empty `traits` list, so
        // `class_declares_trait` and the vtable pass deny the subtype the source
        // declares.
        let traits: Vec<TypeId> = self
            .export
            .traits
            .iter()
            .filter_map(|trait_name| {
                ctx.naming
                    .ids
                    .lookup_type(trait_name)
                    .or_else(|| super::synthesize_trait(ctx, trait_name, span))
            })
            .collect();

        // Decided before the push so the type is stamped as the distinct
        // `Exception` rather than a `Class`; a parent's verdict is honoured too,
        // base-first.
        let parent_is_exception = parent_id.is_some_and(|pid| ctx.program.class_is_throwable(pid));
        let is_exception_heap = self.export.is_exception || parent_is_exception;

        // `base` is the immediate parent; it drives dispatch and polymorphic
        // catch, never layout, since `fields` are already flattened.
        let type_def = self.type_def(is_exception_heap, parent_id, traits, fields.clone());
        ctx.program.set_type(type_id, type_def);
        // The module that **declares** the class, not the one being compiled, or
        // the merged blobs hold two labels for one type.
        ctx.program
            .set_type_module(type_id, self.module_path.clone());
        // Its layout is frozen in the embedded `stdlib.bc`, so a per-program
        // layout optimisation must leave it untouched.
        ctx.program.add_stdlib_class(type_id);
        if is_exception_heap {
            ctx.program.add_stdlib_exception_class(type_id);
        }
        self.stamp_origin(ctx);
        ctx.naming.sigs.field_layouts.insert(type_id, layout);

        // A class whose method table cannot be built in full keeps none: the
        // drift is reported, and `type_id` already names the class, so a
        // reference to it resolves while nothing dispatches through it.
        let Some(mut method_ids) = register_methods(
            ctx,
            type_id,
            class_name,
            &self.module_path,
            &self.export,
            span,
        ) else {
            abandon_dispatch(ctx, type_id);
            return;
        };
        // MethodId placed after the regular methods so it cannot collide with
        // their `method_tables` entries.
        let ctor_method_idx = method_ids.len() as u32;
        if let Some(ctor_fid) = self.register_ctor(ctx, ctor_method_idx, &fields, is_exception_heap)
        {
            method_ids.push(ctor_fid);
            self.record_handle_ctor(ctx, ctor_fid);
        }
        if let Some(dtor_fid) = self.register_destructor(ctx) {
            method_ids.push(dtor_fid);
        }

        if let Some(
            HirTypeDef::Class { methods: slot, .. } | HirTypeDef::Exception { methods: slot, .. },
        ) = ctx.program.types_def_mut(type_id)
        {
            *slot = method_ids;
        }

        // A generic class's carried bodies address internal `self.method(…)`
        // calls by the stdlib build's method slots; with the user method table
        // final, re-map those slots by name (the ctor shifts them).
        if !self.export.method_slots.is_empty() {
            let slots = StdlibSlots {
                own: &self.export.method_slots,
                abstract_instances: &abstract_slots,
            };
            remap_template_method_slots(ctx, type_id, &slots, span);
        }
        self.register_handle_teardown(ctx);
    }

    /// The `TypeId` of the class's first `extends`, synthesised first, or
    /// `None` when there is none or its layout cannot be taken as a base.
    fn lower_parent(&self, ctx: &mut LowerCtx) -> Option<TypeId> {
        let (class_name, span) = (self.class_name, self.span);
        let parent_name = self.export.extends.first()?;
        if let Some(block) = ctx.parent_layout_block(parent_name) {
            let error = match block {
                ParentBlock::CyclicExtends => {
                    SemanticError::stdlib_metadata_class_cycle(class_name, span)
                }
                ParentBlock::LayoutUnfinished => {
                    SemanticError::stdlib_metadata_parent_layout_unfinished(
                        class_name,
                        parent_name,
                        span,
                    )
                }
            };
            ctx.err(error);
            return None;
        }
        ctx.with_extends_lookup(class_name, |ctx| synthesize(ctx, parent_name, span))
    }

    /// The definition pushed over the placeholder.
    fn type_def(
        &self,
        is_exception_heap: bool,
        base: Option<TypeId>,
        traits: Vec<TypeId>,
        fields: Vec<HirField>,
    ) -> HirTypeDef {
        let name = self.class_name.to_string();
        if is_exception_heap {
            return HirTypeDef::Exception {
                name,
                base,
                traits,
                fields,
                methods: Vec::new(),
                span: self.span,
            };
        }
        HirTypeDef::Class {
            name,
            base,
            traits,
            fields,
            methods: Vec::new(),
            type_params: self.export.generic_params.clone(),
            // Synthesised stdlib classes are templates: the instantiation pass
            // clones them when a `Foo<i32>` site is resolved.
            type_args: Vec::new(),
            template_id: None,
            span: self.span,
            facts: Default::default(),
        }
    }

    /// State the provenance where the pass decides it: every class is
    /// synthesised from frozen stdlib metadata, so none may be re-laid-out, and
    /// the handle variant also says the instance is a registry index, never a
    /// pointer. A throwable lowers to `HirTypeDef::Exception`, which carries no
    /// facts slot.
    fn stamp_origin(&self, ctx: &mut LowerCtx) {
        let origin = if ctx.program.stdlib_handle_classes.contains(&self.type_id) {
            ClassOrigin::StdlibHandle
        } else {
            ClassOrigin::StdlibValue
        };
        stamp_origin(ctx, self.type_id, origin);
    }

    /// Register the constructor the class is created through.
    ///
    /// The stdlib `.axle` sources declare no constructor; the native side
    /// exposes `__axle_stdlib_<module>_<Class>_new(args)`. A heap-lowered
    /// throwable gets a real `(message)` ctor with a body so `super(message)` /
    /// `new X(msg)` stores it, the message sitting at the ABI-pinned field index
    /// (static-asserted by `ExceptionPayload` and read by codegen's throw load).
    fn register_ctor(
        &self,
        ctx: &mut LowerCtx,
        method_idx: u32,
        fields: &[HirField],
        is_exception_heap: bool,
    ) -> Option<FunctionId> {
        let (type_id, class_name, span) = (self.type_id, self.class_name, self.span);
        let site = CtorSite {
            class_id: type_id,
            class_name,
            method_idx,
            span,
        };
        if is_exception_heap {
            let message_field = fields
                .get(abi::EXCEPTION_MESSAGE_FIELD_INDEX as usize)
                .filter(|f| matches!(f.ty, HirType::String))
                .map(|_| abi::EXCEPTION_MESSAGE_FIELD_INDEX);
            // With no `message` field there is nothing to store and no native
            // `_new`, so a defined, empty ctor stands in for an undefined link
            // symbol.
            return Some(match message_field {
                Some(index) => register_exception_ctor(ctx, &site, index),
                None => register_empty_ctor(ctx, &site, &self.export.ctor_params),
            });
        }
        // The native half of the shape decides, not the handle half: a native
        // class with no handle slot keeps its native `_new`, so the
        // handle verdict would send it to a `__ctor` no `stdlib.bc` defines.
        if self.shape.is_native() {
            return register_synthetic_ctor(ctx, &site, &self.module_path, &self.export);
        }
        // A generic class carries its ctor body in the metadata, rebuilt as a
        // local template and monomorphised per instance; a non-generic one
        // binds the extern `__ctor`.
        let ctor_export = ctx
            .stdlib_meta
            .lookup_function(&self.module_path, &naming::ctor_of(class_name))
            .cloned();
        match ctor_export {
            Some(export) if export.generic_body.is_some() => {
                synthesise_generic_template_fn(ctx, type_id, class_name, &export, span)
                    .inspect(|&fid| register_ctor_table_entry(ctx, type_id, method_idx, fid))
            }
            _ => Some(register_external_ctor(
                ctx,
                &site,
                &self.module_path,
                &self.export,
            )),
        }
    }

    /// Record which of `methods` is the handle constructor, where it is known by
    /// construction rather than recovered later by matching a name.
    fn record_handle_ctor(&self, ctx: &mut LowerCtx, ctor_fid: FunctionId) {
        if !ctx.program.stdlib_handle_classes.contains(&self.type_id) {
            return;
        }
        if let Some(facts) = ctx
            .program
            .types_def_mut(self.type_id)
            .and_then(|d| d.class_facts_mut())
        {
            facts.handle_ctor = Some(ctor_fid);
        }
    }

    /// Bind the destructor the class declares, when its export says it has one.
    /// A handle class releases through its registry teardown instead.
    fn register_destructor(&self, ctx: &mut LowerCtx) -> Option<FunctionId> {
        let declared = self.export.has_destructor;
        if !declared || ctx.program.stdlib_handle_classes.contains(&self.type_id) {
            return None;
        }
        let site = DtorSite {
            class_id: self.type_id,
            class_name: self.class_name,
            module_path: &self.module_path,
            span: self.span,
        };
        Some(register_external_dtor(ctx, &site))
    }

    /// A handle class declaring the registry-release method registers it in
    /// `stdlib_handle_teardowns`, so `drop_insertion` stamps a single scope-exit
    /// `CloseStdlibHandle` on the handle local's sole owner. A class without one
    /// leaks and never double-frees: a handle is a shared `i64`. The method is
    /// `HANDLE_RELEASE_METHOD`, not `close()`.
    fn register_handle_teardown(&self, ctx: &mut LowerCtx) {
        if !ctx.program.stdlib_handle_classes.contains(&self.type_id) {
            return;
        }
        let release = ctx
            .naming
            .sigs
            .method_tables
            .get(&self.type_id)
            .and_then(|table| table.get(naming::HANDLE_RELEASE_METHOD))
            .and_then(|entries| entries.first())
            .map(|entry| entry.function);
        if let Some(release_fid) = release {
            ctx.program
                .add_stdlib_handle_teardown(self.type_id, release_fid);
        }
    }
}

#[cfg(test)]
#[path = "synthesize_tests.rs"]
mod tests;
