//! Unit tests of the `synthesize` module.

use axle_hir_core::naming::Visibility;
use axle_hir_core::verdict::Wait;

use axle_hir_exports::{
    HirFieldExport, HirFunctionExport, HirModuleExport, HirTypeRef, StdlibMetadata, StdlibModule,
};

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
            kept_params: Vec::new(),
            param_ownership: Vec::new(),
            wait: Wait::Returns,
            returned_argument: None,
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
