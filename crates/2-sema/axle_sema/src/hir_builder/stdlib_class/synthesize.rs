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
use axle_hir::stdlib_metadata::HirClassExport;
use axle_hir::{ClassOrigin, HirField, HirTypeDef, TypeId};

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

    // Which circuit the declaration belongs to is decided *before* the push,
    // so the type is stamped as the distinct `HirTypeDef::Exception` variant
    // rather than a `Class`. The fact is read, never re-derived: the stdlib /
    // runtime build wrote the keyword's verdict into `is_exception`. The
    // parent's verdict is honoured too — parents are synthesised base-first,
    // so `class_is_throwable` (the authoritative variant test) answers for a
    // parent already pushed, which keeps a subclass on its parent's circuit
    // even if a blob ever carried the flag only on the root.
    let parent_is_exception = parent_id
        .map(|pid| ctx.program.class_is_throwable(pid))
        .unwrap_or(false);
    let is_exception_heap = class_export.is_exception || parent_is_exception;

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
            // Read back from the marker the stdlib build recorded, exactly as
            // `is_exception` is. Only the root that declared it carries it.
            checked: class_export.is_checked,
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
    let type_id = ctx.program.push_type(type_def);
    // Record every stdlib class: its layout is frozen in the embedded
    // `stdlib.bc`, so a per-program layout optimisation must leave it
    // untouched (see `HirProgram::stdlib_classes`).
    ctx.program.stdlib_classes.insert(type_id);
    ctx.naming.ids.insert_type(class_name.to_string(), type_id);
    // A heap-lowered throwable stores the exception ref into the
    // catch-variable alloca (vs. a native `i64` handle class). `is_exception_heap`
    // is computed above, before the push, so the type is already stamped
    // `HirTypeDef::Exception`.
    //
    // A stdlib class's instances are **native `i64` handles** iff the
    // class declares a native instance surface — see
    // [`declares_native_instance_method`] for why that, and not the
    // absence of a compiled body, is the discriminator. Everything else
    // is a *regular* (body-bearing) heap class: its ctor and methods are
    // compiled into `stdlib.bc` and `new C()` takes the standard
    // struct-alloc path (`lower_alloc` + `invoke_ctor`).
    let is_native_handle = !is_exception_heap
        && declares_native_instance_method(ctx, &module_path, class_name, &class_export);
    let is_regular_heap = !is_exception_heap && !is_native_handle;
    // A field-less native class (`Async`, whose whole surface is
    // `native fn sleep(self, …)`) holds no handle slot to lower to, so it
    // stays off the `i64` circuit while still binding the native `_new`
    // ctor below.
    if !class_export.fields.is_empty() && is_native_handle {
        ctx.program.add_stdlib_handle_class(type_id);
    } else {
        ctx.naming.sigs.class_type_ids.insert(type_id);
    }
    if is_exception_heap {
        ctx.program.add_stdlib_exception_class(type_id);
    }
    // State the provenance on the definition, at the moment this pass decides
    // it. Every class here is synthesised from frozen stdlib metadata, so none
    // of them may be re-laid-out by this build; the handle variant additionally
    // says the instance is a registry index and never a pointer. A throwable
    // lowers to `HirTypeDef::Exception`, which carries no facts slot, so its
    // provenance stays in `stdlib_exception_classes` alone.
    let origin = if ctx.program.stdlib_handle_classes.contains(&type_id) {
        // The teardown is resolved once the method table is final; until then
        // absence means nobody releases the handle, which leaks rather than
        // releasing an aliased registry entry twice.
        ClassOrigin::StdlibHandle { teardown: None }
    } else {
        ClassOrigin::StdlibValue
    };
    stamp_origin(ctx, type_id, origin);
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
    // The message sits at the index the ABI pins it to, which the runtime's
    // `ExceptionPayload` and codegen's native-throw load both static-assert
    // against. Read that index rather than searching the layout for the name:
    // the offset already has one source of truth, and the name was a fourth
    // derivation of it that nothing tied to the other three.
    //
    // The slot must exist and hold a `string`: a field-less throwable — the
    // root `Object`, or a user class `extends Object` — has no message and
    // keeps its zero-argument constructor.
    let message_field_index = fields
        .get(axle_common::abi::EXCEPTION_MESSAGE_FIELD_INDEX as usize)
        .filter(|f| matches!(f.ty, axle_hir::HirType::String))
        .map(|_| axle_common::abi::EXCEPTION_MESSAGE_FIELD_INDEX as usize);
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
        remap_template_method_slots(ctx, type_id, &class_export.method_slots);
    }

    // A handle class that implements the release contract registers that
    // method's FunctionId, so `hir_passes::drop_insertion` can stamp a single
    // scope-exit `CloseStdlibHandle` on the sole owner of a handle local.
    // Handle classes with no such method are left un-torn-down (a leak, never
    // a double-free — a handle is a shared `i64`, so a naive per-local free
    // double-frees).
    //
    // Which method that is comes from the `@resource` trait's own contract, not
    // from the literal `close`: the trait declares the name, and this file
    // holds none. Still keyed by name off `method_tables` — linking an
    // implementation to its contract by name is the language's rule — so a
    // metadata-skipped overload never shifts the wrong FunctionId in.
    if ctx.program.stdlib_handle_classes.contains(&type_id) {
        let release = ctx
            .program
            .resource_contract()
            .map(|c| c.release.to_string());
        if let Some(close_fid) = release
            .and_then(|release| {
                ctx.naming
                    .sigs
                    .method_tables
                    .get(&type_id)
                    .and_then(|table| table.get(&release))
                    .and_then(|entries| entries.first())
            })
            .map(|entry| entry.function)
        {
            ctx.program.add_stdlib_handle_teardown(type_id, close_fid);
            stamp_origin(
                ctx,
                type_id,
                ClassOrigin::StdlibHandle {
                    teardown: Some(close_fid),
                },
            );
        }
    }

    Some(type_id)
}

/// Record `origin` on the class definition. A no-op for a type that carries no
/// [`axle_hir::ClassFacts`] — `HirTypeDef::Exception` is a distinct circuit with
/// no facts slot.
fn stamp_origin(ctx: &mut LowerCtx, type_id: TypeId, origin: ClassOrigin) {
    if let Some(facts) = ctx
        .program
        .types_def_mut(type_id)
        .and_then(|d| d.class_facts_mut())
    {
        facts.origin = origin;
    }
}

/// `true` when the class declares at least one `native fn m(self, …)` —
/// the evidence that its instances are native `i64` handles rather than
/// Axle structs.
///
/// A native **instance** declaration *is* the handle receiver ABI: the
/// paired Rust shim takes the `handle : i64` as its first parameter, and
/// `axle_stdlib`'s FFI coherence check fails the build when it does not.
/// A class carrying such a method therefore cannot have struct instances
/// — every call would hand the shim a struct pointer where the registry
/// expects a handle.
///
/// The two rejected discriminators:
///
/// - *"has no compiled body method"* — a pure-Axle façade delegating to a
///   sibling `native fn …Raw` (an enum-typed `setMethod(m : HttpMethod)`
///   over `setMethodRaw(m : i32)`) is a body method, so it would flip a
///   handle class onto the struct-alloc path and let `new C()` hand
///   codegen an uninitialised handle field. Reading the *native* surface
///   instead is stable under adding a façade. `static fn` bodies are the
///   same trap already realised: `Process` pairs eight native instance
///   methods with two `static fn` delegates.
/// - *the field shape* — a regular class may itself carry a lone
///   `handle : i64` (`FileInputStream` holds its libc `FILE*` there)
///   while every method is a compiled Axle body.
///
/// A `static native fn` is not evidence either: it takes no receiver
/// (`HttpClient::getAsync`), so it says nothing about how an instance
/// crosses the FFI.
fn declares_native_instance_method(
    ctx: &LowerCtx,
    module_path: &str,
    class_name: &str,
    export: &HirClassExport,
) -> bool {
    export.methods.iter().any(|m| {
        ctx.stdlib_meta
            .lookup_function(
                module_path,
                &axle_hir::naming::qualified_method_key(class_name, m),
            )
            .map(|f| f.is_native && !f.is_static)
            .unwrap_or(false)
    })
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
            visibility: f.visibility,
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::stdlib_metadata::{
        HirFieldExport, HirFunctionExport, HirModuleExport, HirTypeRef, StdlibMetadata,
        StdlibModule, Visibility,
    };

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
                name: axle_hir::naming::qualified_method_key("Probe", f.name),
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
                link_name: None,
                visibility: Visibility::Public,
                doc: None,
                generic_body: None,
                generic_body_refs: None,
                returns_borrowed_field: false,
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
    /// (`setMethod(HttpMethod)`) delegating to a sibling `native fn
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
        push_resource_trait(&mut ctx);
        let id = synthesize(&mut ctx, "Probe", Span::dummy()).expect("Probe is in the metadata");
        (ctx, id)
    }

    /// The `@resource` trait, which a program must carry before any of its
    /// classes can be said to implement it. Not a fixture convenience: the
    /// teardown registration reads the release method's name off this
    /// declaration, so a program without one finds no teardown to register.
    fn push_resource_trait(ctx: &mut LowerCtx) {
        ctx.program.push_type(axle_hir::HirTypeDef::Trait {
            name: "Closeable".to_string(),
            methods: vec![axle_hir::HirTraitMethod {
                name: "close".to_string(),
                params: vec![],
                return_type: axle_hir::HirType::Unit,
                throws: vec![],
                span: Span::dummy(),
                has_default: false,
            }],
            extends: vec![],
            span: Span::dummy(),
            resource: true,
        });
    }

    /// A handle class whose `close` is there, in a program that declares no
    /// release contract, registers **no** teardown.
    ///
    /// Absence is the conservative direction and the same one a handle with no
    /// `close` already takes: the handle leaks rather than being released
    /// twice — it is a shared `i64`, so a per-local free double-frees. Pinned
    /// because the alternative reading is that this is an oversight.
    #[test]
    fn test_synthesize_registers_no_teardown_without_a_release_contract() {
        let mut ctx = LowerCtx::with_stdlib_metadata(meta(
            &handle_field(),
            vec![native_instance("lock"), native_instance("close")],
        ));
        let id = synthesize(&mut ctx, "Probe", Span::dummy()).expect("Probe is in the metadata");
        assert!(ctx.program.stdlib_handle_classes.contains(&id));
        assert_eq!(ctx.program.stdlib_handle_teardown(id), None);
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
        assert!(matches!(facts.origin, ClassOrigin::StdlibHandle { .. }));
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

    /// A handle class with no `close` records no teardown — in the set and on
    /// the definition alike. Absence is the conservative direction: the handle
    /// leaks rather than having an aliased registry entry released twice.
    #[test]
    fn test_synthesize_handle_teardown_stamp_equals_the_teardown_table() {
        let (ctx, id) = synthesised(meta(&handle_field(), vec![native_instance("lock")]));
        let facts = ctx.program.type_def(id).class_facts().expect("a Class");
        assert_eq!(ctx.program.stdlib_handle_teardown(id), None);
        assert_eq!(facts.origin.handle_teardown(), None);

        let (ctx, id) = synthesised(meta(
            &handle_field(),
            vec![native_instance("lock"), native_instance("close")],
        ));
        let facts = ctx.program.type_def(id).class_facts().expect("a Class");
        assert!(ctx.program.stdlib_handle_teardown(id).is_some());
        assert_eq!(
            facts.origin.handle_teardown(),
            ctx.program.stdlib_handle_teardown(id),
            "the definition and the teardown table must name the same close"
        );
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
