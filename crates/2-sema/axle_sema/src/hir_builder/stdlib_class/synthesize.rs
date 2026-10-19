//! Per-class synthesis — turn a `HirClassExport` from the stdlib
//! metadata into an in-program [`HirTypeDef::Class`] entry, with
//! the right field layout (own or inherited), heap-vs-handle
//! lowering choice, and method tables wired through
//! [`super::register`].

use axle_common::abi;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{naming, ClassOrigin, HirType, HirTypeDef, TypeId};

use super::abstract_instances;
use super::definition::{abandon_dispatch, lower_fields, placeholder, stamp_origin};
use super::free_function;
use super::generic_template::{
    remap_template_method_slots, synthesise_generic_template_fn, StdlibSlots,
};
use super::handle_verdict::StdlibClassShape;
use super::register::{
    register_ctor_table_entry, register_empty_ctor, register_exception_ctor,
    register_external_ctor, register_synthetic_ctor,
};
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

    // Reserve the id and register the name first: the definition pushed here is a
    // placeholder, replaced in `materialise`, but its id is final, so every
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
        materialise(
            ctx,
            type_id,
            class_name,
            module_path,
            class_export,
            shape,
            span,
        )
    });
    Some(type_id)
}

/// Build the class `type_id` names from its export — replacing the
/// placeholder [`synthesize`] reserved — register its provenance, and wire
/// its constructor and method table.
fn materialise(
    ctx: &mut LowerCtx,
    type_id: TypeId,
    class_name: &str,
    module_path: String,
    class_export: HirClassExport,
    shape: StdlibClassShape,
    span: Span,
) {
    // Before the fields resolve: they, the signatures and the carried bodies
    // name these instances.
    let abstract_slots = abstract_instances::mint_all(ctx, type_id, &class_export, span);
    let (own_fields, own_layout) = lower_fields(ctx, &class_export, span);

    // The parent's layout is prepended even when the child declares no fields
    // (its chain is already flattened, so one lookup gathers every ancestor),
    // and it must be laid out first: laying this class out as a root would
    // silently give a wrong field offset at every access.
    let parent_id = class_export.extends.first().and_then(|parent_name| {
        if let Some(block) = ctx.parent_layout_block(parent_name) {
            let err = match block {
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
            ctx.err(err);
            return None;
        }
        ctx.with_extends_lookup(class_name, |ctx| synthesize(ctx, parent_name, span))
    });
    let parent_layout = parent_id
        .and_then(|pid| ctx.naming.sigs.field_layouts.get(&pid).cloned())
        .unwrap_or_default();
    // The shared flattener dedups by name: a child re-declaring `message` must
    // shadow the inherited slot, or an exception subclass carries one `message`
    // per ancestor and the native `ExceptionPayload` ABI reads the wrong offset.
    let (fields, layout) =
        layout::flatten_inherited_layout(&parent_layout, own_fields, own_layout, span);

    // Re-link the implemented traits to their `TypeId`s (synthesising first if
    // needed): without it the class carries an empty `traits` list, so
    // `class_implements` and the vtable pass deny the subtype the source declares.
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

    // The circuit is decided before the push, so the type is stamped as the
    // distinct `HirTypeDef::Exception` rather than a `Class` — read, never
    // re-derived. A parent's verdict is honoured too, base-first.
    let parent_is_exception = parent_id
        .map(|pid| ctx.program.class_is_throwable(pid))
        .unwrap_or(false);
    let is_exception_heap = class_export.is_exception || parent_is_exception;

    // `base` is the immediate parent's `TypeId`, so `base_chain` reaches the root
    // and `subclass_closure` links each exception subclass to its ancestors for
    // polymorphic catch. `fields` are already flattened, so `base` drives dispatch
    // only, never layout.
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
            facts: Default::default(),
        }
    };
    ctx.program.set_type(type_id, type_def);
    // `find_class_any_module` answered with the module that **declares** the
    // class, not the one being compiled — which is the whole point: a class
    // declared in `std/net` and named from `std/io` must carry `std/net` in
    // both compilations, or the merged blobs hold two labels for one type.
    ctx.program.set_type_module(type_id, module_path.clone());
    // Record every stdlib class: its layout is frozen in the embedded
    // `stdlib.bc`, so a per-program layout optimisation must leave it
    // untouched (see `HirProgram::stdlib_classes`).
    ctx.program.stdlib_classes.insert(type_id);
    // A heap-lowered throwable stores the exception ref into the catch-variable
    // alloca (vs. a native `i64` handle class); `is_exception_heap` is computed
    // above, so the type is already stamped `HirTypeDef::Exception`. Whether the
    // ctor is compiled asks the **native** half of the shape, not the handle
    // half: a native class with no handle slot (`Async`) keeps its native `_new`,
    // so the handle verdict would send it to a `__ctor` no `stdlib.bc` defines.
    let is_regular_heap = !is_exception_heap && !shape.is_native();
    if is_exception_heap {
        ctx.program.add_stdlib_exception_class(type_id);
    }
    // State the provenance here, where the pass decides it: every class is
    // synthesised from frozen stdlib metadata, so none may be re-laid-out — the
    // handle variant also says the instance is a registry index, never a pointer.
    // A throwable lowers to `HirTypeDef::Exception`, which carries no facts slot.
    let origin = if ctx.program.stdlib_handle_classes.contains(&type_id) {
        ClassOrigin::StdlibHandle
    } else {
        ClassOrigin::StdlibValue
    };
    stamp_origin(ctx, type_id, origin);
    ctx.naming.sigs.field_layouts.insert(type_id, layout);

    // A class whose method table cannot be built in full keeps none: the
    // drift is reported, and `type_id` already names the class, so a
    // reference to it resolves while nothing dispatches through it.
    let Some(mut method_ids) =
        register_methods(ctx, type_id, class_name, &module_path, &class_export, span)
    else {
        abandon_dispatch(ctx, type_id);
        return;
    };
    // Synthesise a `new` ctor: the stdlib `.axle` sources only declare
    // non-ctor methods, but the native side exposes
    // `__axle_stdlib_<module>_<Class>_new(args)`. MethodId placed after
    // regular methods so it can't collide with their method_tables entries.
    let ctor_method_idx = method_ids.len() as u32;
    // An exception class carries a real `(message)` ctor with a body so
    // `super(message)` / `new X(msg)` stores it; a handle class keeps the native
    // `_new` stub. The message sits at the ABI-pinned index — static-asserted by
    // `ExceptionPayload` and codegen's throw load — so read it rather than search
    // by name. A field-less throwable (`Object`, or `extends Object`) has no
    // message and keeps its zero-argument constructor.
    let message_field_index = fields
        .get(abi::EXCEPTION_MESSAGE_FIELD_INDEX as usize)
        .filter(|f| matches!(f.ty, HirType::String))
        .map(|_| abi::EXCEPTION_MESSAGE_FIELD_INDEX as usize);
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
            // A heap-lowered throwable with no `message` field has nothing to
            // store and no native `_new`, so synthesise a defined, empty real ctor
            // with the heap-pointer self ABI instead of an undefined link symbol.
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
        // Body-bearing stdlib class: a *generic* one (`HashMap<K,V>`) carries its
        // ctor body in the metadata, reconstructed as a local template and
        // monomorphised per instance; a non-generic one binds the extern `__ctor`.
        let ctor_export = ctx
            .stdlib_meta
            .lookup_function(&module_path, &naming::ctor_of(class_name))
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
                &class_export,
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
            &class_export,
            span,
        )
    };
    if let Some(ctor_fid) = ctor_fid {
        method_ids.push(ctor_fid);
        // Which of `methods` is the handle constructor, recorded where it is
        // known by construction rather than recovered later by matching a name.
        if ctx.program.stdlib_handle_classes.contains(&type_id) {
            if let Some(facts) = ctx
                .program
                .types_def_mut(type_id)
                .and_then(|d| d.class_facts_mut())
            {
                facts.handle_ctor = Some(ctor_fid);
            }
        }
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
        let slots = StdlibSlots {
            own: &class_export.method_slots,
            abstract_instances: &abstract_slots,
        };
        remap_template_method_slots(ctx, type_id, &slots, span);
    }

    // A handle class declaring the registry-release method registers its FunctionId in
    // `stdlib_handle_teardowns`, so `drop_insertion` stamps a single scope-exit
    // `CloseStdlibHandle` on the handle local's sole owner; a class without one leaks, never
    // double-frees (a handle is a shared `i64`). The method is `HANDLE_RELEASE_METHOD`, not `close()`.
    if ctx.program.stdlib_handle_classes.contains(&type_id) {
        if let Some(release_fid) = ctx
            .naming
            .sigs
            .method_tables
            .get(&type_id)
            .and_then(|table| table.get(naming::HANDLE_RELEASE_METHOD))
            .and_then(|entries| entries.first())
            .map(|entry| entry.function)
        {
            ctx.program.add_stdlib_handle_teardown(type_id, release_fid);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::stdlib_metadata::{
        HirFieldExport, HirFunctionExport, HirModuleExport, HirTypeRef, StdlibMetadata,
        StdlibModule, Visibility,
    };
    use axle_hir::Wait;

    use super::*;
    use crate::error::ErrorCode;

    const MODULE: &str = "std/probe";

    /// One exported method of the probe class under test.
    struct Method {
        name: &'static str,
        is_native: bool,
        is_static: bool,
    }

    fn native_instance(name: &'static str) -> Method {
        Method {
            name,
            is_native: true,
            is_static: false,
        }
    }

    fn axle_body(name: &'static str) -> Method {
        Method {
            name,
            is_native: false,
            is_static: false,
        }
    }

    fn axle_static_body(name: &'static str) -> Method {
        Method {
            name,
            is_native: false,
            is_static: true,
        }
    }

    /// Metadata for a single class `Probe` in `std/probe` carrying
    /// `fields` and `methods`, wired the way `axle_stdlib/build.rs`
    /// exports one: the class's `methods` list holds short names, the
    /// module's `functions` list holds the `Probe.<name>` entries.
    fn meta(fields: &[(&str, HirTypeRef)], methods: Vec<Method>) -> StdlibMetadata {
        let mut m = StdlibMetadata::empty();
        let functions = methods
            .iter()
            .map(|f| HirFunctionExport {
                name: naming::qualified_method_key("Probe", f.name),
                // Instance methods carry the receiver slot at index 0.
                params: if f.is_static {
                    vec![]
                } else {
                    vec![HirTypeRef::User("Probe".into())]
                },
                param_names: vec![],
                return_type: HirTypeRef::I64,
                throws: vec![],
                is_native: f.is_native,
                is_static: f.is_static,
                ffi_symbol: None,
                link_symbol: None,
                visibility: Visibility::Public,
                doc: None,
                generic_body: None,
                generic_body_refs: None,
                returns_borrowed_field: false,
                returns_fresh_alloc: false,
                wait: Wait::Returns,
            })
            .collect();
        let class = HirClassExport {
            name: "Probe".into(),
            fields: fields
                .iter()
                .map(|(n, ty)| HirFieldExport {
                    name: (*n).into(),
                    ty: ty.clone(),
                    visibility: Visibility::Public,
                })
                .collect(),
            methods: methods.iter().map(|f| f.name.to_string()).collect(),
            ..Default::default()
        };
        m.modules.push(StdlibModule {
            path: MODULE.into(),
            hir: HirModuleExport {
                types: vec![],
                functions,
                classes: vec![class],
                traits: vec![],
                consts: Vec::new(),
            },
        });
        m
    }

    /// Synthesise `Probe` from `meta` and report whether the verdict put
    /// it on the native `i64` handle circuit.
    fn is_handle(meta: StdlibMetadata) -> bool {
        let mut ctx = LowerCtx::with_stdlib_metadata(meta);
        let id = synthesize(&mut ctx, "Probe", Span::dummy()).expect("Probe is in the metadata");
        ctx.program.stdlib_handle_classes.contains(&id)
    }

    fn handle_field() -> [(&'static str, HirTypeRef); 1] {
        [("handle", HirTypeRef::I64)]
    }

    /// Metadata whose classes are exactly `classes`, all in `MODULE` and
    /// method-less — the shape a cycle needs and nothing else.
    fn meta_classes(classes: Vec<HirClassExport>) -> StdlibMetadata {
        let mut m = StdlibMetadata::empty();
        m.modules.push(StdlibModule {
            path: MODULE.into(),
            hir: HirModuleExport {
                types: vec![],
                functions: vec![],
                classes,
                traits: vec![],
                consts: Vec::new(),
            },
        });
        m
    }

    fn class_named(name: &str, extends: &[&str], fields: &[(&str, HirTypeRef)]) -> HirClassExport {
        HirClassExport {
            name: name.into(),
            extends: extends.iter().map(|s| s.to_string()).collect(),
            fields: fields
                .iter()
                .map(|(n, ty)| HirFieldExport {
                    name: (*n).into(),
                    ty: ty.clone(),
                    visibility: Visibility::Public,
                })
                .collect(),
            ..Default::default()
        }
    }

    fn reported_a_cycle(ctx: &LowerCtx) -> bool {
        ctx.errors
            .iter()
            .any(|e| e.code == ErrorCode::E0001 && e.message.contains("cycles through"))
    }

    /// `A extends B`, `B extends A`: the second `A` is reached while the
    /// first is still in progress, and its placeholder would hand `B` an
    /// empty parent layout with nothing red. The in-progress set reports the
    /// hierarchy as malformed instead.
    #[test]
    fn test_synthesize_cyclic_extends_chain_is_reported_not_recursed() {
        let mut ctx = LowerCtx::with_stdlib_metadata(meta_classes(vec![
            class_named("A", &["B"], &[]),
            class_named("B", &["A"], &[]),
        ]));
        assert!(synthesize(&mut ctx, "A", Span::dummy()).is_some());
        assert!(reported_a_cycle(&ctx), "{:?}", ctx.errors);
    }

    /// `A { next : B }` with `B extends A`: `B` is reached through `A`'s
    /// **field** walk, so `A` is mid-`materialise` and has no layout entry
    /// yet when `B` asks to inherit it. `B` therefore comes out as a root,
    /// missing `next` — and the point of the refusal is that it is *said*.
    /// It is not a cycle, and reporting one would send a reader up the
    /// `extends` chain, where nothing is wrong.
    #[test]
    fn test_synthesize_parent_reached_through_its_own_field_is_reported_not_silent() {
        let mut ctx = LowerCtx::with_stdlib_metadata(meta_classes(vec![
            class_named("A", &[], &[("next", HirTypeRef::User("B".into()))]),
            class_named("B", &["A"], &[("tag", HirTypeRef::I64)]),
        ]));
        assert!(synthesize(&mut ctx, "A", Span::dummy()).is_some());
        assert!(!reported_a_cycle(&ctx), "{:?}", ctx.errors);
        assert!(
            ctx.errors
                .iter()
                .any(|e| e.message.contains("whose own layout is not finished")),
            "the unfinished parent is named: {:?}",
            ctx.errors
        );
    }

    /// A field typed as its own class — a list node — is a legal class, not
    /// a cycle in any hierarchy. It re-enters through `lower_fields`, and
    /// the id reserved before that walk is what the field resolves to: no
    /// diagnostic, and the field carries the class's own id.
    #[test]
    fn test_synthesize_self_referential_field_resolves_to_the_reserved_id() {
        let mut ctx = LowerCtx::with_stdlib_metadata(meta_classes(vec![class_named(
            "A",
            &[],
            &[("next", HirTypeRef::User("A".into()))],
        )]));
        let id = synthesize(&mut ctx, "A", Span::dummy()).expect("A is in the metadata");
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
        let fields = ctx
            .program
            .type_def(id)
            .class_fields()
            .expect("A is a class");
        // The full shape, not a peeled id: a class reference is
        // `HeapOwned<User(id)>`, and reading through the peel would pass on
        // the by-value `User(id)` a class registered late hands out.
        assert!(
            fields
                .iter()
                .any(|f| matches!(&f.ty, HirType::HeapOwned(inner)
                if matches!(inner.as_ref(), HirType::User(t) if *t == id))),
            "the self-typed field is a reference to the class: {fields:?}"
        );
    }

    /// A throwable **subclass** whose own export carries `is_exception:
    /// false` — a blob that flagged only the root. It has a native instance
    /// method and a field, so read on its own the export says "handle class".
    /// The `extends` chain is what settles it: a throwable is a heap payload
    /// the catch path stores by reference, and putting it on the `i64`
    /// circuit at the same time would type a reference to it two ways with
    /// nothing to report the disagreement.
    #[test]
    fn test_synthesize_subclass_of_a_throwable_is_never_a_handle_class() {
        let mut meta = meta(&handle_field(), vec![native_instance("close")]);
        let module = &mut meta.modules[0].hir;
        module.classes.push(HirClassExport {
            name: "Root".into(),
            is_exception: true,
            ..Default::default()
        });
        module.classes[0].extends = vec!["Root".into()];
        let mut ctx = LowerCtx::with_stdlib_metadata(meta);
        let id = synthesize(&mut ctx, "Probe", Span::dummy()).expect("Probe is in the metadata");
        assert!(
            !ctx.program.stdlib_handle_classes.contains(&id),
            "a throwable never rides the handle circuit"
        );
        assert!(
            ctx.program.class_is_throwable(id),
            "the subclass stays on the exception circuit"
        );
    }

    /// Baseline: an all-native handle class (`ReentrantLock`, `Socket`)
    /// lands on the `i64` circuit.
    #[test]
    fn test_synthesize_all_native_class_is_handle_class() {
        assert!(is_handle(meta(
            &handle_field(),
            vec![native_instance("lock"), native_instance("unlock")],
        )));
    }

    /// The parked-`HttpMethod` shape: a pure-Axle façade method
    /// (`setMethod(HttpMethod)`) delegating to a sibling `extern "C" fn
    /// setMethodRaw` must NOT flip the class off the handle circuit —
    /// `new C()` would take the struct-alloc path and leave the handle
    /// field uninitialised, which the native side then frees as a
    /// registry id.
    #[test]
    fn test_synthesize_handle_class_with_axle_facade_method_stays_handle() {
        assert!(is_handle(meta(
            &handle_field(),
            vec![native_instance("setMethodRaw"), axle_body("setMethod")],
        )));
    }

    /// An overload set whose first entry is an Axle body and a later one an
    /// `extern "C" fn` instance method: the verdict reads the k-th entry of
    /// the name, as the method table does, so the native receiver behind
    /// the body is seen. A first-match lookup answered `false` here from the
    /// body alone, and the class took the struct-alloc path while its
    /// method table carried a handle-receiver shim.
    #[test]
    fn test_synthesize_native_overload_behind_an_axle_body_keeps_the_handle_verdict() {
        assert!(is_handle(meta(
            &handle_field(),
            vec![axle_body("send"), native_instance("send")],
        )));
    }

    /// The `Process` shape: native instance methods beside `static fn`
    /// Axle delegates. A static body carries no receiver, so it says
    /// nothing about how an instance crosses the FFI.
    #[test]
    fn test_synthesize_static_axle_method_does_not_flip_handle_class() {
        assert!(is_handle(meta(
            &handle_field(),
            vec![native_instance("waitFor"), axle_static_body("exit")],
        )));
    }

    /// The `FileInputStream` refutation of a field-shape discriminator: a
    /// body-bearing class carrying a lone `handle : i64` (its libc
    /// `FILE*`) is a regular heap class — it must keep the struct-alloc
    /// path, not lower to a bare `i64`.
    #[test]
    fn test_synthesize_body_bearing_class_with_handle_field_is_regular() {
        assert!(!is_handle(meta(
            &handle_field(),
            vec![axle_body("read"), axle_body("close")],
        )));
    }

    /// A body-bearing struct class (`StringBuilder`) stays regular.
    #[test]
    fn test_synthesize_body_bearing_struct_class_is_regular() {
        assert!(!is_handle(meta(
            &[("data", HirTypeRef::I64), ("len", HirTypeRef::I64)],
            vec![axle_body("append")],
        )));
    }

    /// A field-less class holds no handle slot to lower, so it stays off
    /// the `i64` circuit even with a native instance surface (`Async`).
    #[test]
    fn test_synthesize_field_less_native_class_is_not_handle() {
        assert!(!is_handle(meta(&[], vec![native_instance("sleep")])));
    }

    /// Synthesise `Probe` from `meta` and hand back the whole context, so a
    /// test can read both the stamped facts and the sets they mirror.
    fn synthesised(meta: StdlibMetadata) -> (LowerCtx, TypeId) {
        let mut ctx = LowerCtx::with_stdlib_metadata(meta);
        let id = synthesize(&mut ctx, "Probe", Span::dummy()).expect("Probe is in the metadata");
        (ctx, id)
    }

    /// A declared method the metadata carries no body for is a drift, and a
    /// drifted class keeps no method table at all. The table is what a
    /// carried body's `self.m(…)` slots are matched against by (short name,
    /// k-th occurrence): a table built without the second `a` would seat
    /// `b` where the second `a` belongs and dispatch every later call of
    /// that name to the wrong method.
    #[test]
    fn test_synthesize_missing_overload_body_abandons_the_method_table() {
        let mut meta = meta(
            &[("data", HirTypeRef::I64)],
            vec![axle_body("a"), axle_body("b")],
        );
        // A second overload of `a`, declared by the class and absent from
        // the module's function list.
        meta.modules[0].hir.classes[0].methods.push("a".into());
        let (ctx, id) = synthesised(meta);
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0015),
            "the missing body is reported as `stdlib_method_missing_metadata`: {:?}",
            ctx.errors
        );
        let HirTypeDef::Class { methods, .. } = ctx.program.type_def(id) else {
            panic!("Probe is a Class");
        };
        assert!(
            methods.is_empty(),
            "a table that cannot be built in full is not built at all: {methods:?}"
        );
        assert!(!ctx.naming.sigs.method_tables.contains_key(&id));
    }

    /// The stamped origin must say exactly what the two membership sets say: a
    /// handle class is a `StdlibHandle`, any other synthesised class a
    /// `StdlibValue`, and neither may be re-laid-out here. A class mislabelled
    /// `User` would be re-laid-out against the offsets baked into the embedded
    /// stdlib bitcode, so every field access across that boundary reads the
    /// wrong slot.
    #[test]
    fn test_synthesize_stamped_origin_equals_the_handle_and_stdlib_sets() {
        let (ctx, handle) = synthesised(meta(
            &handle_field(),
            vec![native_instance("lock"), native_instance("unlock")],
        ));
        let facts = ctx
            .program
            .type_def(handle)
            .class_facts()
            .expect("a handle class is a Class definition");
        assert!(ctx.program.stdlib_handle_classes.contains(&handle));
        assert_eq!(facts.origin, ClassOrigin::StdlibHandle);
        assert!(!facts.origin.layout_is_mutable_here());

        let (ctx, value) = synthesised(meta(
            &[("data", HirTypeRef::I64)],
            vec![axle_body("append")],
        ));
        let facts = ctx
            .program
            .type_def(value)
            .class_facts()
            .expect("a regular stdlib class is a Class definition");
        assert!(!ctx.program.stdlib_handle_classes.contains(&value));
        assert!(ctx.program.stdlib_classes.contains(&value));
        assert_eq!(facts.origin, ClassOrigin::StdlibValue);
        assert!(!facts.origin.layout_is_mutable_here());
    }

    /// A handle class registers a teardown only from its `__release` method.
    /// Absence is the conservative direction: the handle leaks rather than
    /// having an aliased registry entry released twice.
    ///
    /// A `close` does **not** stand in for it. The two release different
    /// things: `close()` gives the resource back and a program may call it
    /// twice, while `__release` gives the `Box` back and a second call
    /// reconstructs the same box. Reading the teardown off `close` is what
    /// made a double `close()` heap corruption.
    #[test]
    fn test_synthesize_handle_teardown_registered_only_from_the_release_method() {
        let (ctx, id) = synthesised(meta(&handle_field(), vec![native_instance("lock")]));
        assert_eq!(ctx.program.stdlib_handle_teardown(id), None);

        let (ctx, id) = synthesised(meta(
            &handle_field(),
            vec![native_instance("lock"), native_instance("close")],
        ));
        assert_eq!(
            ctx.program.stdlib_handle_teardown(id),
            None,
            "`close` releases the resource, never the registration"
        );

        let (ctx, id) = synthesised(meta(
            &handle_field(),
            vec![native_instance("lock"), native_instance("__release")],
        ));
        assert!(ctx.program.stdlib_handle_teardown(id).is_some());
    }

    /// A handle class records which of its `methods` is the constructor, and
    /// the recorded id must be the ctor the class was actually given — a
    /// `None` where a constructor is needed is a diagnostic, a wrong id is a
    /// call into the wrong FFI shim.
    #[test]
    fn test_synthesize_handle_class_records_its_constructor() {
        let (ctx, id) = synthesised(meta(&handle_field(), vec![native_instance("lock")]));
        let facts = ctx.program.type_def(id).class_facts().expect("a Class");
        let ctor = facts
            .handle_ctor
            .expect("a handle class gets a native ctor");
        let HirTypeDef::Class { methods, .. } = ctx.program.type_def(id) else {
            unreachable!("a handle class is a Class definition");
        };
        assert_eq!(
            methods.last().copied(),
            Some(ctor),
            "the ctor is the last method slot the synthesis pushed"
        );
    }

    /// A non-handle class records none: it has no handle constructor to name,
    /// and guessing one would route `new C()` through an FFI shim it has not.
    #[test]
    fn test_synthesize_regular_class_records_no_handle_constructor() {
        let (ctx, id) = synthesised(meta(
            &[("data", HirTypeRef::I64)],
            vec![axle_body("append")],
        ));
        let facts = ctx.program.type_def(id).class_facts().expect("a Class");
        assert_eq!(facts.handle_ctor, None);
    }
}
