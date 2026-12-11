//! The runtime's exported surface as the [`StdlibMetadata`] blob.
//!
//! Entry: the sema'd [`RuntimeModule`]s of [`super::pipeline`]. Exit: the
//! serialised blob the compiler reads the runtime's `.axle` API off — its
//! functions, classes and traits, with the throw names only the AST remembers.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::query::borrowed_return::returns_receiver_field;
use axle_hir_exports::{
    HirClassExport, HirFieldExport, HirFunctionExport, HirModuleExport, HirTraitExport,
    HirTraitMethodExport, HirTypeRef, StdlibMetadata, StdlibModule, CURRENT_SCHEMA_VERSION,
};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::pipeline::RuntimeModule;

pub(super) fn emit_metadata(compiled: &[RuntimeModule]) -> Result<Vec<u8>, String> {
    let mut metadata = StdlibMetadata::empty();
    metadata.schema_version = CURRENT_SCHEMA_VERSION;
    metadata.modules = compiled.iter().map(module_export).collect();
    metadata.encode().map_err(|e| format!("serialize: {}", e))
}

/// One module's exported surface — its functions, classes and traits — as the
/// metadata blob the consumer reads the runtime's `.axle` API off.
fn module_export(module: &RuntimeModule) -> StdlibModule {
    let hir = &module.hir;
    StdlibModule {
        path: module.path.clone(),
        hir: HirModuleExport {
            types: Vec::new(),
            functions: exported_functions(hir),
            classes: hir
                .types
                .iter()
                .filter_map(|(_, def)| class_export(hir, def))
                .collect(),
            traits: hir
                .types
                .iter()
                .filter_map(|(_, def)| trait_export(hir, def, &module.trait_throws))
                .collect(),
            // The runtime's `.axle` surface declares no module-level constant;
            // the ABI codes it *returns* are the stdlib's to spell, beside the
            // declarations that return them.
            consts: Vec::new(),
        },
    }
}

fn exported_functions(hir: &HirProgram) -> Vec<HirFunctionExport> {
    let ownership = OwnershipFacts::build(hir);
    hir.functions
        .iter()
        .map(|f| HirFunctionExport {
            name: f.name.clone(),
            params: f
                .params
                .iter()
                .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                .collect(),
            param_names: f.params.iter().map(|p| p.name.clone()).collect(),
            return_type: hir_type_to_ref_with_hir(hir, &f.return_type),
            throws: Vec::new(),
            is_native: f.is_native,
            is_static: matches!(f.kind, HirFunctionKind::StaticMethod { .. }),
            ffi_symbol: Some(f.name.clone()),
            link_symbol: f.link_symbol.clone(),
            visibility: Visibility::Public,
            doc: None,

            // Runtime exports are native FFI shims — no carried body.
            generic_body: None,
            generic_body_refs: None,

            // `lang.axle` is where `Exception::getMessage` lives: an Axle body
            // the consumer receives bodiless. Stamp it here, the only place the
            // body exists.
            returns_borrowed_field: returns_receiver_field(f),
            returns_fresh_alloc: *f.returns_fresh_alloc,

            // As above: the body is here and nowhere else.
            kept_params: ownership.exported_keeps(f),
            param_ownership: f.params.iter().map(|p| p.ownership).collect(),

            // `@wait(parks)` or its `Returns` default: as above, the consumer
            // receives the function bodiless.
            wait: f.wait,

            // A body handing back one of its arguments whole, as the solve read
            // it here; a native's stamp is the fresh reading.
            returned_argument: f.result_alias.whole_input(),
        })
        .collect()
}

/// The class-shaped export of a runtime type.
///
/// A `class` and an `exception` export through the same entry; `is_exception`
/// is what carries the distinction across the crate boundary — `runtime/lang`
/// declares the root of the throwable hierarchy, so dropping exceptions here
/// would leave the user side with no way to tell one from a plain class.
fn class_export(hir: &HirProgram, def: &HirTypeDef) -> Option<HirClassExport> {
    let no_type_params: Vec<String> = Vec::new();
    let (name, fields, methods, type_params, is_exception) = match def {
        HirTypeDef::Class {
            name,
            fields,
            methods,
            type_params,
            ..
        } => (name, fields, methods, type_params, false),
        HirTypeDef::Exception {
            name,
            fields,
            methods,
            ..
        } => (name, fields, methods, &no_type_params, true),
        HirTypeDef::Struct { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => return None,
    };
    Some(HirClassExport {
        name: name.clone(),
        fields: fields
            .iter()
            .map(|f| HirFieldExport {
                name: f.name.clone(),
                ty: hir_type_to_ref_with_hir(hir, &f.ty),
                visibility: Visibility::Public,
            })
            .collect(),
        methods: exported_method_names(hir, methods),
        generic_params: type_params.clone(),
        is_exception,
        // A runtime-discovered class carries only its name, fields, methods and
        // generics; the inheritance / ctor / doc slots are filled by the
        // authoritative metadata pass, so they take their defaults rather than
        // restating each empty.
        ..Default::default()
    })
}

/// The method names a runtime class exports: its own, minus the constructor.
///
/// The user-compilation sema synthesises `<Class>::__ctor` through
/// `register_synthetic_ctor` rather than reading it out of `class.methods`, so
/// exporting the runtime's would re-trigger an `<Class>.__ctor` lookup with no
/// entry in `module.functions`.
fn exported_method_names(hir: &HirProgram, methods: &[FunctionId]) -> Vec<String> {
    methods
        .iter()
        .filter_map(|id| hir.functions.get(id.0 as usize))
        .filter(|f| !f.name.ends_with(naming::CTOR_SUFFIX) && f.name != naming::CTOR_NAME)
        .map(|f| {
            f.name
                .split_once('.')
                .map_or_else(|| f.name.clone(), |(_, method)| method.to_string())
        })
        .collect()
}

/// The trait-shaped export of a runtime type, `None` when it is not a trait.
fn trait_export(
    hir: &HirProgram,
    def: &HirTypeDef,
    trait_throws: &HashMap<String, Vec<String>>,
) -> Option<HirTraitExport> {
    let HirTypeDef::Trait {
        name,
        type_params,
        methods,
        extends,
        ..
    } = def
    else {
        return None;
    };
    Some(HirTraitExport {
        name: name.clone(),
        generic_params: type_params.clone(),
        methods: methods
            .iter()
            .map(|m| HirTraitMethodExport {
                name: m.name.clone(),
                receiver: m.receiver,
                params: m
                    .params
                    .iter()
                    .filter(|p| p.name != naming::SELF_PARAM_NAME)
                    .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                    .collect(),
                param_ownership: m
                    .params
                    .iter()
                    .filter(|p| p.name != naming::SELF_PARAM_NAME)
                    .map(|p| p.ownership)
                    .collect(),
                return_type: hir_type_to_ref_with_hir(hir, &m.return_type),

                // The AST map is the authority — `hir_throw_names` cannot
                // recover the forward-referenced type it holds — and the HIR
                // covers what the map did not.
                throws: trait_throws
                    .get(&format!("{name}.{}", m.name))
                    .cloned()
                    .unwrap_or_else(|| hir_throw_names(hir, &m.throws)),

                // Runtime-level traits (`Closeable`) carry no default bodies;
                // the stdlib build owns the default-graft path
                // (`axle_stdlib::build_modules::metadata`).
                default_body: None,
                default_body_refs: None,
            })
            .collect(),

        // Sema resolves a trait's parents to traits, so a name this cannot read
        // is one whose own declaration already failed.
        extends: extends
            .iter()
            .filter_map(|id| match hir.types.get(id.0 as usize).map(|(_, d)| d) {
                Some(HirTypeDef::Trait { name, .. }) => Some(name.clone()),
                _ => None,
            })
            .collect(),
    })
}

/// The throw type names a trait method's HIR still carries.
///
/// A forward-referenced type — a stdlib exception a runtime trait names, e.g.
/// `Closeable.close() ! IOException` — is unresolved at the runtime build and
/// lowers to [`HirType::Unit`], so this reads nothing for it. Only the AST
/// still has the name; see [`collect_trait_throws`].
fn hir_throw_names(hir: &HirProgram, throws: &[HirType]) -> Vec<String> {
    throws
        .iter()
        .filter_map(|t| match t {
            HirType::User(id) => match hir.types.get(id.0 as usize).map(|(_, d)| d)? {
                HirTypeDef::Class { name, .. } | HirTypeDef::Trait { name, .. } => {
                    Some(name.clone())
                }
                HirTypeDef::Exception { .. }
                | HirTypeDef::Struct { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. } => None,
            },
            _ => None,
        })
        .collect()
}

fn type_name_of(hir: &HirProgram, id: TypeId) -> Option<String> {
    hir.types.get(id.0 as usize).map(|(_, def)| match def {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name.clone(),
    })
}

fn hir_type_to_ref_with_hir(hir: &HirProgram, ty: &HirType) -> HirTypeRef {
    use axle_hir_core::ty::HirType as T;

    use axle_hir_exports::HirTypeRef as R;

    match ty {
        // A trait application encodes as the trait's own name: the wire type
        // has no slot for the arguments, and the bare form is the encoding that
        // fails safe — its contract slots have nothing to bind, so a use of one
        // is refused rather than typed from an argument the blob dropped.
        T::User(id) | T::TraitObject { trait_id: id, .. } => match type_name_of(hir, *id) {
            Some(name) => R::User(name),
            None => R::Void,
        },
        T::HeapOwned(inner) => R::HeapOwned(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::HeapShared(inner) => R::HeapShared(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Borrow(inner) => R::Borrow(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::ArenaRef(inner, _) => R::ArenaRef(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Nullable(inner) => R::Nullable(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Array { elem, size } => {
            let size = match size {
                ArraySize::Static(n) => Some(*n),
                ArraySize::Dynamic => None,
            };
            R::Array {
                elem: Box::new(hir_type_to_ref_with_hir(hir, elem)),
                size,
            }
        }
        T::Tuple(ts) => R::Tuple(
            ts.iter()
                .map(|t| hir_type_to_ref_with_hir(hir, t))
                .collect(),
        ),
        T::Range(inner) => R::Range(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        // The wire type has no window: a runtime signature declares none, and a
        // window is a premise for the analyses of the body that declares it.
        T::Bounded { base, .. } => hir_type_to_ref_with_hir(hir, base),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::I8 => R::I8,
        T::I16 => R::I16,
        T::I32 => R::I32,
        T::I64 => R::I64,
        T::U8 => R::U8,
        T::U16 => R::U16,
        T::U32 => R::U32,
        T::U64 => R::U64,
        T::F32 => R::F32,
        T::F64 => R::F64,
        T::Bool => R::Bool,
        T::Char => R::Char,
        T::String => R::String,
        T::Unit => R::Void,
        T::Ptr(inner) => R::Ptr(
            inner
                .as_ref()
                .map(|t| Box::new(hir_type_to_ref_with_hir(hir, t))),
        ),
        T::TypeParam(index) => R::TypeParam(*index),
        T::Function(sig) => R::Function {
            params: sig
                .params
                .iter()
                .map(|t| hir_type_to_ref_with_hir(hir, t))
                .collect(),
            return_type: Box::new(hir_type_to_ref_with_hir(hir, &sig.return_type)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
        },
        // The shapes the wire type has no slot for. `Void` is what the runtime
        // surface means by them: a `.axle` declaration carrying one is either
        // already rejected by sema or is a value no exported signature takes,
        // and naming each arm keeps the next `HirType` variant a build failure
        // rather than a silent `Void`.
        T::HeapWeak(_) | T::Vec { .. } | T::Error => R::Void,
    }
}
