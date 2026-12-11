//! HIR → `StdlibMetadata` serialization helpers.
//!
//! Folds every compiled `.axle` module into a single [`StdlibMetadata`]
//! struct: each function's signature, every exported class with its
//! fields / methods / inheritance, the prelude tables read from
//! `axle/prelude.toml`, and the `internal_functions` map of intrinsic
//! roles to their stdlib symbols.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::{env, fs};

use axle_common::abi::stdlib_symbol;
use axle_diagnostics::Span;
use axle_hir_core::naming;
use axle_hir_core::ty::ArraySize;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::HirLValue;
use axle_hir::program::HirTypeDef;
use axle_hir::query::borrowed_return::returns_receiver_field;
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;
use axle_hir_exports::{
    AbstractInstanceExport, GenericBodyRefs, HirClassExport, HirFieldExport, HirTypeRef,
    InternalRole, StdlibMetadata,
};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::abstract_instances::abstract_instances_of;
use super::generic_body_refs::collect_generic_body_refs;
use super::method_links::LinkedMethod;
use super::wait_export::{agreed_wait, frames_by_module, CompiledModule};
use super::{doc_index, exported_rung, ModuleOwnNames, ModuleThrows};

/// Whether `hir_name` is declared by the module `own` describes: its
/// pre-mangling HIR name (bare for a free function, `Class.method` for a
/// method) appears in the module's AST. A name already carrying the FFI prefix
/// was synthesised by sema for a sibling module's declaration, which owns the
/// symbol elsewhere.
pub(crate) fn is_own_function(own: &ModuleOwnNames, hir_name: &str) -> bool {
    !hir_name.starts_with(stdlib_symbol::PREFIX) && own.functions.contains(hir_name)
}

/// Build a [`StdlibMetadata`] from the sema-produced HIRs — each function's
/// real signature (params + return type), the prelude list read from
/// `axle/prelude.toml`, and the FFI symbol for every native export. Consumers
/// (sema, codegen) read this once `axle_cli` embeds the bincode blob.
pub(crate) fn build_stdlib_metadata(
    compiled: &[CompiledModule],
    own_by_module: &HashMap<String, ModuleOwnNames>,
    docs_by_module: &HashMap<String, doc_index::ModuleDocs>,
) -> Result<StdlibMetadata, LinkedMethod> {
    use axle_hir::program::HirTypeDef;
    use axle_hir_exports::{
        HirClassExport, HirFunctionExport, HirModuleExport, HirTraitExport, HirTraitMethodExport,
        HirTypeExport, HirTypeExportKind, PreludeSpec, QualifiedName, StdlibMetadata, StdlibModule,
        CURRENT_SCHEMA_VERSION,
    };

    let mut modules = Vec::with_capacity(compiled.len());
    // Empty fallback for modules that declare nothing (e.g. utility
    // modules whose entire surface is `@link(symbol = …)` FFI). `is_own_*`
    // closures below use it to mean "drop everything synthesised by
    // sema into this module's HIR".
    let empty_own = ModuleOwnNames::default();
    // Which functions park their caller — see `wait_export`.
    let all_frames = frames_by_module(compiled, own_by_module)?;
    for ((path, hir, throws_by_fn, rungs_by_fn), frames) in compiled.iter().zip(&all_frames) {
        let own = own_by_module.get(path).unwrap_or(&empty_own);
        // `/** … */` docs recovered from this module's `.axle` source,
        // bound to exports by name below.
        let module_docs = docs_by_module.get(path);
        let is_own_fn = |hir_name: &str| is_own_function(own, hir_name);
        // What each body does with its parameters: the only build that sees
        // the bodies, so the only one that can say.
        let ownership = OwnershipFacts::build(hir);
        let is_own_class = |name: &str| -> bool { own.classes.contains(name) };
        let is_own_trait = |name: &str| -> bool { own.traits.contains(name) };
        // Every method of a **generic** class: its full lowered body travels
        // in the metadata so user compilation monomorphises the class
        // locally, with no per-(K, V) factory shim in `stdlib.bc`.
        let generic_method_names: HashSet<String> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Class {
                    methods,
                    type_params,
                    ..
                } if !type_params.is_empty() => Some(methods),
                _ => None,
            })
            .flatten()
            .filter_map(|&mid| hir.functions.get(mid.0 as usize))
            .map(|f| f.name.clone())
            .collect();
        let functions: Vec<HirFunctionExport> = hir
            .functions
            .iter()
            .filter(|f| is_own_fn(&f.name))
            .map(|f| {
                // A generic class's pure-Axle method body travels whole so
                // user compilation monomorphises it locally; the companion
                // name table lets synthesis re-map the body's stdlib-build
                // ids onto the user program (see `collect_generic_body_refs`).
                let generic_body = (!f.is_native && generic_method_names.contains(&f.name))
                    .then(|| synthesize_generic_body_spans(f.clone()));
                let generic_body_refs = generic_body
                    .as_ref()
                    .map(|bf| collect_generic_body_refs(hir, bf));
                HirFunctionExport {
                    name: f.name.clone(),
                    params: f
                        .params
                        .iter()
                        .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                        .collect(),
                    param_names: f.params.iter().map(|p| p.name.clone()).collect(),
                    return_type: hir_type_to_ref_with_hir(hir, &f.return_type),
                    // Sourced from the AST rather than the HIR: a module is
                    // compiled in isolation, so a cross-module exception
                    // class degrades to `HirType::Error` in `f.throws` and is
                    // lost. User-compilation sema re-resolves each name where
                    // the full metadata is available.
                    throws: throws_by_fn.get(&f.name).cloned().unwrap_or_default(),
                    is_native: f.is_native,
                    is_static: matches!(f.kind, HirFunctionKind::StaticMethod { .. }),
                    ffi_symbol: Some(f.name.clone()),
                    link_symbol: f.link_symbol.clone(),
                    visibility: exported_rung(rungs_by_fn.get(&f.name).copied()),
                    doc: module_docs.and_then(|d| d.for_function(&f.name)),
                    generic_body,
                    generic_body_refs,
                    returns_borrowed_field: returns_receiver_field(f),
                    returns_fresh_alloc: *f.returns_fresh_alloc,
                    kept_params: ownership.exported_keeps(f),
                    param_ownership: f.params.iter().map(|p| p.ownership).collect(),
                    wait: agreed_wait(frames, f, own, path),
                    // What this build's solve proved of the body it compiled,
                    // for the consumer that receives it bodiless. A native's
                    // Rust body is unread, so its own stamp is the fresh
                    // reading: a method that hands its receiver back is an
                    // Axle body ending in `return self`.
                    returned_argument: f.result_alias.whole_input(),
                }
            })
            .collect();

        // Export every `class` declaration so user-compilation sema can
        // synthesise the type on `import` and resolve `let x : Foo = ...`
        // plus method calls.
        let classes: Vec<HirClassExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. }
                    if is_own_class(name) =>
                {
                    class_export(hir, &ownership, def, module_docs, throws_by_fn)
                }
                HirTypeDef::Class { .. }
                | HirTypeDef::Exception { .. }
                | HirTypeDef::Struct { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Alias { .. } => None,
            })
            .collect();

        // Trait declarations are surfaced so user-compilation
        // sema can validate `class X implements Y` and type-check
        // arguments of stdlib functions taking trait receivers.
        let traits: Vec<HirTraitExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Trait {
                    name,
                    type_params,
                    methods,
                    extends,
                    ..
                } if is_own_trait(name) => {
                    let method_exports: Vec<HirTraitMethodExport> = methods
                        .iter()
                        .map(|m| {
                            // A defaulted trait method carries its lowered body
                            // (the one the stdlib build grafted onto an
                            // implementing stdlib class) so a user compilation
                            // can graft it onto its own implementing class.
                            let (default_body, default_body_refs) = if m.has_default {
                                trait_default_body_export(hir, &m.name)
                            } else {
                                (None, None)
                            };
                            HirTraitMethodExport {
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
                                // From the AST, for the reason
                                // `HirFunctionExport::throws` is: a module is
                                // compiled alone, so reading the HIR drops a
                                // cross-module name. Losing it on a *contract*
                                // measures every implementer against nothing.
                                throws: throws_by_fn
                                    .get(&format!("{name}.{}", m.name))
                                    .cloned()
                                    .unwrap_or_default(),
                                default_body,
                                default_body_refs,
                            }
                        })
                        .collect();
                    let extends_names: Vec<String> = extends
                        .iter()
                        .filter_map(|id| type_name_of(hir, *id))
                        .collect();
                    Some(HirTraitExport {
                        name: name.clone(),
                        generic_params: type_params.clone(),
                        methods: method_exports,
                        extends: extends_names,
                    })
                }
                _ => None,
            })
            .collect();

        // Export `enum` declarations so user code can `use` them and resolve
        // `Enum::Variant` / enum-typed signatures. A consuming module
        // synthesises a cross-module enum on demand, so the export is filtered
        // to enums this module declares — else a sibling re-exports borrowed.
        let is_own_enum = |name: &str| -> bool { own.enums.contains(name) };
        let mut types: Vec<HirTypeExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Enum {
                    name,
                    backing,
                    variants,
                    ..
                } if is_own_enum(name) => Some(HirTypeExport {
                    name: name.clone(),
                    kind: HirTypeExportKind::Enum {
                        backing: hir_type_to_ref_with_hir(hir, backing),
                        variants: variants
                            .iter()
                            .map(|v| {
                                // The schema carries only (name, discriminant),
                                // so a payload variant would synthesise
                                // cross-module as all-nullary (a silent
                                // miscompile) — reject it at build time.
                                assert!(
                                    v.fields.is_empty(),
                                    "axle_stdlib build: enum `{}` variant `{}` \
                                     has a payload; stdlib enums must be \
                                     payload-free (the metadata schema cannot \
                                     carry variant fields).",
                                    name,
                                    v.name,
                                );
                                (v.name.clone(), v.discriminant)
                            })
                            .collect(),
                    },
                    doc: module_docs.and_then(|d| d.for_type(name)),
                }),
                _ => None,
            })
            .collect();

        // Carried over from the AST prediscovery pass: the lowered
        // `HirTypeDef::Struct` drops a field's `= <literal>` default, which is
        // source, so rebuilding here could only emit a defaultless record.
        types.extend(own.structs.iter().cloned());

        // Carried over from prediscovery for the same reason a struct export
        // is: the value is source, and the lowered `HirGlobal` folded it into
        // a `HirConstValue` whose string payload is a `StringId` into this
        // build's own table.
        let consts = own.consts.clone();

        modules.push(StdlibModule {
            path: path.clone(),
            hir: HirModuleExport {
                types,
                functions,
                classes,
                traits,
                consts,
            },
        });
    }

    // `axle/prelude.toml` is the single source of truth for the
    // prelude + internal-role tables. The build script parses it
    // once and folds every entry into the metadata — no hardcoded
    // list survives in the Rust source.
    let prelude_toml = load_prelude_toml().unwrap_or_else(|e| {
        panic!(
            "axle_stdlib build pipeline: failed to load axle/prelude.toml: {}",
            e
        )
    });
    let mut prelude = PreludeSpec::default();
    for (name, module) in prelude_toml.free_fns {
        prelude
            .free_functions
            .insert(name.clone(), QualifiedName::new(module, name));
    }
    for (name, module) in prelude_toml.types {
        prelude.types.insert(name, module);
    }
    for (name, module) in prelude_toml.builtin_classes {
        prelude.builtin_classes.insert(name, module);
    }

    // Seed every role from the canonical defaults, then overlay the prelude
    // `[internal]` entries: the shipped blob is self-sufficient, so a consumer
    // reading `internal_functions` directly can't silently miss a role.
    let mut internal_functions = StdlibMetadata::with_defaults().internal_functions;
    for (name, module) in &prelude_toml.internals {
        let Some(role) = internal_role_for(name) else {
            panic!(
                "axle_stdlib build pipeline: [internal] entry `{}` has no \
                 corresponding `InternalRole` variant — add one to \
                 `internal_role_for` in build.rs",
                name,
            );
        };
        internal_functions.insert(role, QualifiedName::new(module.clone(), name.clone()));
    }

    let mut m = StdlibMetadata::empty();
    m.schema_version = CURRENT_SCHEMA_VERSION;
    m.modules = modules;
    m.prelude = prelude;
    m.internal_functions = internal_functions;
    Ok(m)
}

/// Metadata export for one own stdlib class.
fn class_export(
    hir: &axle_hir::program::HirProgram,
    ownership: &OwnershipFacts,
    def: &axle_hir::program::HirTypeDef,
    module_docs: Option<&doc_index::ModuleDocs>,
    throws_by_fn: &ModuleThrows,
) -> Option<HirClassExport> {
    // Exceptions export through the same class-shaped entry so user sema can
    // `use` and catch them; the circuit travels as `is_exception` because
    // `HirTypeDef` is not serialized and the user side rebuilds the variant.
    let empty_type_params: Vec<String> = Vec::new();
    let (name, fields, base, traits, methods, type_params, is_exception) = match def {
        HirTypeDef::Class {
            name,
            fields,
            base,
            traits,
            methods,
            type_params,
            ..
        } => (name, fields, base, traits, methods, type_params, false),
        HirTypeDef::Exception {
            name,
            fields,
            base,
            traits,
            methods,
            ..
        } => (
            name,
            fields,
            base,
            traits,
            methods,
            &empty_type_params,
            true,
        ),
        _ => return None,
    };
    let method_names = class_method_names(hir, methods);
    let method_docs: Vec<Option<String>> = method_names
        .iter()
        .map(|m| module_docs.and_then(|d| d.for_method(name, m)))
        .collect();
    let ctor = class_ctor(hir, ownership, methods, throws_by_fn);
    Some(HirClassExport {
        name: name.clone(),
        fields: export_fields(hir, fields),
        methods: method_names,
        extends: transitive_extends(hir, *base),
        implements: traits
            .iter()
            .filter_map(|i| type_name_of(hir, *i))
            .collect(),
        ctor_params: ctor.params,
        ctor_param_names: ctor.param_names,
        ctor_throws: ctor.throws,
        ctor_kept_params: ctor.kept_params,
        ctor_param_ownership: ctor.param_ownership,
        ctor_doc: module_docs.and_then(|d| d.for_ctor(name)),
        generic_params: type_params.clone(),
        method_docs,
        method_slots: generic_method_slots(hir, methods, type_params),
        abstract_instances: generic_abstract_instances(hir, fields, methods, type_params),
        doc: module_docs.and_then(|d| d.for_type(name)),
        is_exception,
        has_destructor: declares_destructor(hir, methods, type_params),
    })
}

fn export_fields(
    hir: &axle_hir::program::HirProgram,
    fields: &[axle_hir::program::HirField],
) -> Vec<HirFieldExport> {
    fields
        .iter()
        .map(|f| HirFieldExport {
            name: f.name.clone(),
            ty: hir_type_to_ref_with_hir(hir, &f.ty),
            // The true source visibility (`HirField.visibility`). Recording it
            // lets user-compilation sema enforce an unmarked visibility on a
            // container's implementation fields, so external code cannot store
            // past an invariant the bounds engine trusts.
            visibility: f.visibility,
        })
        .collect()
}

/// Whether a non-generic class declares its own `drop()`: the user side then
/// binds the destructor compiled into `stdlib.bc` instead of synthesising one
/// from the exported fields, which cannot know what the body releases.
///
/// A generic class carries its bodies whole and is instantiated locally, so its
/// destructor travels with them.
fn declares_destructor(
    hir: &axle_hir::program::HirProgram,
    methods: &[axle_hir_core::ids::FunctionId],
    type_params: &[String],
) -> bool {
    type_params.is_empty()
        && methods
            .iter()
            .filter_map(|&mid| hir.functions.get(mid.0 as usize))
            .any(|f| matches!(f.kind, HirFunctionKind::Destructor { .. }))
}

/// Unqualified method names (the HIR mangles them `Class.method`). The ctor and
/// the dtor are excluded: user sema rebuilds the ctor from the factory
/// signature and binds the dtor from [`HirClassExport::has_destructor`], and an
/// entry for either here would trigger a spurious `<Class>.__ctor` lookup
/// (E0015).
fn class_method_names(
    hir: &axle_hir::program::HirProgram,
    methods: &[axle_hir_core::ids::FunctionId],
) -> Vec<String> {
    methods
        .iter()
        .filter_map(|&mid| hir.functions.get(mid.0 as usize))
        .filter(|f| !f.name.ends_with(naming::CTOR_SUFFIX))
        .filter(|f| !f.name.ends_with(naming::DTOR_SUFFIX))
        .filter(|f| f.name != naming::CTOR_NAME)
        .map(|f| {
            f.name
                .split_once('.')
                .map(|(_, m)| m.to_string())
                .unwrap_or_else(|| f.name.clone())
        })
        .collect()
}

/// What a class export says about its explicit `constructor(...)`.
///
/// One value rather than three returns: the three are read together at the
/// call site, and they answer for one declaration — the signature `new C(...)`
/// is checked against, and the error set that call propagates.
#[derive(Default)]
struct CtorExport {
    /// Parameter types, `self` dropped.
    params: Vec<HirTypeRef>,
    /// Their source names, index-aligned with `params`.
    param_names: Vec<String>,
    /// Exception class names declared after the `!`.
    throws: Vec<String>,
    /// What the body does with each parameter, index-aligned with `params`.
    kept_params: Vec<axle_hir_core::verdict::BodyKeep>,
    /// The convention each parameter is declared with, index-aligned with `params`.
    param_ownership: Vec<axle_common::OwnershipKind>,
}

/// Read the explicit constructor of a class out of its lowered methods.
///
/// The constructor is picked by its **kind**, not by its name: `__ctor` is a
/// spelling and [`HirFunctionKind::Constructor`] is the fact, and a lowering
/// that renamed the one would silently stop matching the other.
///
/// `throws` comes from the by-name AST table rather than `f.throws`, for the
/// reason `HirFunctionExport::throws` gives: a stdlib module is compiled alone,
/// so a cross-module exception is `HirType::Error` here and only its name
/// survives. The table is keyed by the same [`naming::ctor_of`] the lowering
/// gives this function, so the two cannot spell the key differently.
fn class_ctor(
    hir: &axle_hir::program::HirProgram,
    ownership: &OwnershipFacts,
    methods: &[axle_hir_core::ids::FunctionId],
    throws_by_fn: &ModuleThrows,
) -> CtorExport {
    let Some(ctor) = methods
        .iter()
        .filter_map(|&mid| hir.functions.get(mid.0 as usize))
        .find(|f| matches!(f.kind, HirFunctionKind::Constructor { .. }))
    else {
        return CtorExport::default();
    };
    let is_user_param = |(i, p): &(usize, &axle_hir::program::HirParameter)| {
        *i != 0 || p.name != naming::SELF_PARAM_NAME
    };
    let user_params: Vec<&axle_hir::program::HirParameter> = ctor
        .params
        .iter()
        .enumerate()
        .filter(is_user_param)
        .map(|(_, p)| p)
        .collect();
    let kept_params = ctor
        .params
        .iter()
        .enumerate()
        .zip(ownership.exported_keeps(ctor))
        .filter(|(slot, _)| is_user_param(slot))
        .map(|(_, keep)| keep)
        .collect();
    CtorExport {
        kept_params,
        param_ownership: user_params.iter().map(|p| p.ownership).collect(),
        params: user_params
            .iter()
            .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
            .collect(),
        param_names: user_params.iter().map(|p| p.name.clone()).collect(),
        throws: throws_by_fn.get(&ctor.name).cloned().unwrap_or_default(),
    }
}

/// Slot→method-name table for a generic class (empty otherwise) — user-side
/// synthesis re-maps the carried body's `MethodId` slots against it.
fn generic_method_slots(
    hir: &axle_hir::program::HirProgram,
    methods: &[axle_hir_core::ids::FunctionId],
    type_params: &[String],
) -> Vec<String> {
    if type_params.is_empty() {
        return Vec::new();
    }
    method_slot_names(hir, methods)
}

/// The abstract instances a generic class names (empty for any other class).
fn generic_abstract_instances(
    hir: &axle_hir::program::HirProgram,
    fields: &[axle_hir::program::HirField],
    methods: &[axle_hir_core::ids::FunctionId],
    type_params: &[String],
) -> Vec<AbstractInstanceExport> {
    if type_params.is_empty() {
        return Vec::new();
    }
    abstract_instances_of(hir, fields, methods)
}

/// Short member names in slot order — the table a `MethodId` indexes. A slot
/// whose function is absent keeps an empty name, so positions never shift.
pub(crate) fn method_slot_names(
    hir: &axle_hir::program::HirProgram,
    methods: &[axle_hir_core::ids::FunctionId],
) -> Vec<String> {
    methods
        .iter()
        .map(|&fid| match hir.functions.get(fid.0 as usize) {
            Some(f) => naming::short_method_name(&f.name).to_string(),
            None => String::new(),
        })
        .collect()
}

/// Re-root every span carried by a generic method body on a single
/// source-anonymous synthetic span. The body travels whole in
/// `stdlib_meta.bin` and is re-injected into a user compilation, where
/// the `SourceId`s it accumulated during the stdlib build would point
/// ariadne diagnostics and debug-info at byte ranges of the wrong
/// (stdlib) source file. [`Span::RuntimeSynth`] marks each node as having
/// no user-source origin — never `Span::dummy()`.
fn synthesize_generic_body_spans(
    mut f: axle_hir::program::HirFunction,
) -> axle_hir::program::HirFunction {
    use axle_diagnostics::{SourceId, SourceSpan};

    use axle_hir::visitor::HirVisitMut;

    let function = SourceSpan::new(SourceId::ANONYMOUS, 0, 0);
    // The function declaration itself, its parameters and its locals
    // are not reached by `HirVisitMut` (which descends only the body),
    // so re-root them explicitly.
    f.span = Span::RuntimeSynth { function };
    for p in &mut f.params {
        p.span = Span::RuntimeSynth { function };
    }
    for l in &mut f.locals {
        l.span = Span::RuntimeSynth { function };
    }
    GenericBodySpanSynth { function }.visit_function(&mut f);
    f
}

/// Carry a defaulted stdlib trait method's lowered body so a user
/// compilation can graft it onto a class that `implements` the trait and
/// omits the method (the cross-crate mirror of the in-unit
/// `type_def::trait_default` graft). The body source is the one the stdlib
/// build itself already grafted onto an implementing stdlib class —
/// recorded in `trait_default_impls` — re-rooted onto synthetic spans and
/// accompanied by the name table user-side synthesis re-maps its
/// stdlib-relative ids through (mirror of `generic_body` on a generic
/// class method).
///
/// Returns `(None, None)` when no stdlib class grafts the method: the contract
/// is still carried, and the default body links nowhere — the carry-only state
/// for a trait whose only implementer is in a downstream user compilation.
fn trait_default_body_export(
    hir: &axle_hir::program::HirProgram,
    method_name: &str,
) -> (
    Option<axle_hir::program::HirFunction>,
    Option<GenericBodyRefs>,
) {
    let Some(graft) = hir
        .trait_default_impls
        .iter()
        .find(|d| d.method_name == method_name)
    else {
        return (None, None);
    };
    let Some(f) = hir.functions.get(graft.function.0 as usize) else {
        return (None, None);
    };
    let body = synthesize_generic_body_spans(f.clone());
    if !default_body_graftable(&body) {
        panic!(
            "axle_stdlib build pipeline: trait default method `{}` has a body \
             the cross-crate graft cannot relocate yet — it references a field, \
             call, allocation, cast or other id-bearing construct. The metadata \
             trait-default graft currently supports only self-referential \
             primitive bodies (`type_def::trait_default`); lift `axle_sema`'s \
             `StdlibBodyRemapper` into a shared helper and widen the graft \
             before adding a richer stdlib trait default.",
            method_name
        );
    }
    let refs = collect_generic_body_refs(hir, &body);
    (Some(body), Some(refs))
}

/// Whether `body` is within the shape the user-side metadata graft can
/// relocate: a self-referential primitive body (literals / locals /
/// params / `self` / primitive operators, returned or evaluated) carrying
/// no field access, call, allocation, cast or other construct whose
/// embedded id the minimal user-side remap leaves untouched. A `false`
/// here turns into an actionable build error (see
/// [`trait_default_body_export`]) rather than a silent cross-crate
/// miscompile.
fn default_body_graftable(body: &axle_hir::program::HirFunction) -> bool {
    let mut chk = GraftableCheck { ok: true };
    HirVisit::visit_block(&mut chk, &body.body);
    chk.ok
}

/// Read-only walker backing [`default_body_graftable`]. Conservative by
/// construction: any expression / statement outside the primitive
/// allow-set, and any call target or field lvalue, flips `ok` to `false`.
struct GraftableCheck {
    ok: bool,
}

impl axle_hir::visitor::HirVisit for GraftableCheck {
    fn visit_stmt(&mut self, stmt: &axle_hir::stmt::HirStmt) {
        use axle_hir::stmt::HirStmtKind as S;
        match &stmt.kind {
            S::Return(_)
            | S::Expression(_)
            | S::If(_)
            | S::While(_)
            | S::DoWhile(_)
            | S::Block(_)
            | S::Break
            | S::Continue => {}
            _ => self.ok = false,
        }
        visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &axle_hir::expr::HirExpr) {
        use axle_hir::expr::HirExprKind as K;
        match &expr.kind {
            K::IntLiteral(_)
            | K::FloatLiteral(_)
            | K::BoolLiteral(_)
            | K::CharLiteral(_)
            | K::NullLiteral
            | K::Local(_)
            | K::Param(_)
            | K::SelfExpr
            | K::ArithBinary(_)
            | K::LogicBinary(_)
            | K::BitBinary(_)
            | K::RangeBinary(_)
            | K::Unary(_)
            | K::Ternary(_)
            | K::NullCoalesce(_) => {}
            // Any other expression may embed an id the minimal graft does not
            // re-map; reject conservatively (a future variant lands here too).
            _ => self.ok = false,
        }
        visitor::walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &axle_hir::expr::HirLValue) {
        if let HirLValue::Field { .. } = lvalue {
            self.ok = false;
        }
        visitor::walk_hir_lvalue(self, lvalue);
    }

    fn visit_call_target(&mut self, _target: &axle_hir::expr::HirCallTarget) {
        self.ok = false;
    }
}

/// `HirVisitMut` that stamps a `RuntimeSynth` span on every block,
/// statement and expression of a generic body before descending.
struct GenericBodySpanSynth {
    function: axle_diagnostics::SourceSpan,
}

impl axle_hir::visitor::HirVisitMut for GenericBodySpanSynth {
    fn visit_block(&mut self, block: &mut axle_hir::stmt::HirBlock) {
        block.span = Span::RuntimeSynth {
            function: self.function,
        };
        axle_hir::visitor::walk_hir_block_mut(self, block);
    }

    fn visit_stmt(&mut self, stmt: &mut axle_hir::stmt::HirStmt) {
        stmt.span = Span::RuntimeSynth {
            function: self.function,
        };
        axle_hir::visitor::walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut axle_hir::expr::HirExpr) {
        expr.span = Span::RuntimeSynth {
            function: self.function,
        };
        axle_hir::visitor::walk_hir_expr_mut(self, expr);
    }
}

/// Look up the declared name of a user TypeId inside a HirProgram.
/// Returns `None` for an out-of-range id — callers treat that as
/// "opaque" and downgrade to `Void` in the exported type ref.
pub(crate) fn type_name_of(
    hir: &axle_hir::program::HirProgram,
    id: axle_hir_core::ids::TypeId,
) -> Option<String> {
    hir.types.get(id.0 as usize).map(|(_, def)| match def {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name.clone(),
    })
}

/// Walk a class' `base` chain and collect every ancestor class
/// name, immediate parent first. Resolution stays within the
/// module's own HIR — the runtime root (`Exception`
/// …) are synthesised into it from the runtime's metadata blob, so an
/// `FileNotFoundException -> IOException -> Exception`
/// chain resolves fully. A depth cap guards against a malformed
/// cyclic `base` link.
fn transitive_extends(
    hir: &axle_hir::program::HirProgram,
    base: Option<axle_hir_core::ids::TypeId>,
) -> Vec<String> {
    const MAX_DEPTH: usize = 64;
    let mut out = Vec::new();
    let mut cur = base;
    while let Some(id) = cur {
        if out.len() >= MAX_DEPTH {
            break;
        }
        match hir.types.get(id.0 as usize) {
            Some((
                _,
                HirTypeDef::Class { name, base, .. } | HirTypeDef::Exception { name, base, .. },
            )) => {
                out.push(name.clone());
                cur = *base;
            }
            _ => break,
        }
    }
    out
}

/// Like [`hir_type_to_ref`] but resolves `User(TypeId)` to
/// `HirTypeRef::User(name)` by looking the id up in the HIR. Used
/// for fields/params/returns of exported classes so
/// cross-class references don't collapse to `Void`.
pub(crate) fn hir_type_to_ref_with_hir(
    hir: &axle_hir::program::HirProgram,
    ty: &axle_hir_core::ty::HirType,
) -> HirTypeRef {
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
        // No stdlib signature exposes `Weak<T>` (see the sibling encoder).
        T::HeapWeak(inner) => R::HeapShared(Box::new(hir_type_to_ref_with_hir(hir, inner))),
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
        // The wire type has no window: a stdlib signature declares none, and a
        // window is a premise for the analyses of the body that declares it.
        T::Bounded { base, .. } => hir_type_to_ref_with_hir(hir, base),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Ptr(None) => R::Ptr(None),
        T::Ptr(Some(inner)) => R::Ptr(Some(Box::new(hir_type_to_ref_with_hir(hir, inner)))),
        // A function type must recurse through THIS encoder so a `User`
        // component keeps its name (the plain `hir_type_to_ref` would drop the
        // id to `Void`) — e.g. a callback `(Node) => void` round-trips intact.
        T::Function(sig) => R::Function {
            params: sig
                .params
                .iter()
                .map(|p| hir_type_to_ref_with_hir(hir, p))
                .collect(),
            return_type: Box::new(hir_type_to_ref_with_hir(hir, &sig.return_type)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
        },
        // These variants carry no `TypeId`, so the plain encoder is lossless —
        // delegate per-arm, enumerated with no `_` so a future id-bearing
        // variant breaks the build here rather than dropping its name.
        T::I8
        | T::I16
        | T::I32
        | T::I64
        | T::U8
        | T::U16
        | T::U32
        | T::U64
        | T::F32
        | T::F64
        | T::Bool
        | T::Char
        | T::String
        | T::Unit
        | T::TypeParam(_)
        | T::Vec { .. }
        | T::Error => hir_type_to_ref(ty),
    }
}

/// Lower a compile-time `HirType` into the shallow serializable [`HirTypeRef`]
/// used by [`StdlibMetadata`]. `User(TypeId)` loses the numeric id (which is
/// session-local) and falls back to an empty name — downstream consumers only
/// care about primitive / pointer / array shapes.
fn hir_type_to_ref(ty: &axle_hir_core::ty::HirType) -> HirTypeRef {
    use axle_hir_core::ty::HirType as T;

    use axle_hir_exports::HirTypeRef as R;

    match ty {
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
        T::HeapOwned(inner) => R::HeapOwned(Box::new(hir_type_to_ref(inner))),
        T::HeapShared(inner) => R::HeapShared(Box::new(hir_type_to_ref(inner))),
        // No stdlib signature exposes `Weak<T>`, so this arm is never
        // reached; encode it as the same pointer shape as `Shared<T>`
        // (the metadata `HirTypeRef` has no weak variant).
        T::HeapWeak(inner) => R::HeapShared(Box::new(hir_type_to_ref(inner))),
        T::Borrow(inner) => R::Borrow(Box::new(hir_type_to_ref(inner))),
        T::ArenaRef(inner, _) => R::ArenaRef(Box::new(hir_type_to_ref(inner))),
        T::Nullable(inner) => R::Nullable(Box::new(hir_type_to_ref(inner))),
        T::Array { elem, size } => {
            let size = match size {
                ArraySize::Static(n) => Some(*n),
                ArraySize::Dynamic => None,
            };
            R::Array {
                elem: Box::new(hir_type_to_ref(elem)),
                size,
            }
        }
        T::Tuple(ts) => R::Tuple(ts.iter().map(hir_type_to_ref).collect()),
        T::Range(inner) => R::Range(Box::new(hir_type_to_ref(inner))),
        // The wire type has no window: a stdlib signature declares none, and a
        // window is a premise for the analyses of the body that declares it.
        T::Bounded { base, .. } => hir_type_to_ref(base),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref(inner))),
        T::Ptr(None) => R::Ptr(None),
        T::Ptr(Some(inner)) => R::Ptr(Some(Box::new(hir_type_to_ref(inner)))),
        T::User(_) => R::Void,
        // Without the HIR there is no name to resolve the id to, so a trait
        // application loses it exactly as a bare reference does; the
        // HIR-aware sibling above is the encoder exported signatures use.
        T::TraitObject { .. } => R::Void,
        // A function type serializes structurally (its component types
        // recurse, so an inner `TypeParam` survives) — a generic method
        // taking a comparator / callback round-trips.
        T::Function(sig) => R::Function {
            params: sig.params.iter().map(hir_type_to_ref).collect(),
            return_type: Box::new(hir_type_to_ref(&sig.return_type)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
        },
        // `Error` is a compile-time-only marker; serialize as `Void`
        // so the .bin format stays oblivious to error recovery.
        T::Error => R::Void,
        // Stdlib API surface is scalar - SIMD types never cross the boundary.
        T::Vec { .. } => R::Void,
        // Generic type parameter — preserved across the metadata
        // round-trip so user-compilation sema can substitute the
        // concrete type arg at each instantiation site.
        T::TypeParam(idx) => R::TypeParam(*idx),
    }
}

/// Parsed `axle/prelude.toml`. Three lists of `(name, module)`
/// tuples, one per declared section.
pub(crate) struct PreludeToml {
    pub(crate) free_fns: Vec<(String, String)>,
    pub(crate) types: Vec<(String, String)>,
    pub(crate) internals: Vec<(String, String)>,
    pub(crate) builtin_classes: Vec<(String, String)>,
}

/// Read `axle/prelude.toml` and split it by section. Mini-parser
/// on purpose: the build script can't pull the full `toml` crate
/// without adding a dep, and the file format is trivially
/// regular (header + `k = "v"` lines).
pub(crate) fn load_prelude_toml() -> Result<PreludeToml, String> {
    let manifest_dir =
        env::var("CARGO_MANIFEST_DIR").map_err(|_| "CARGO_MANIFEST_DIR not set".to_string())?;
    let path = PathBuf::from(manifest_dir)
        .join("axle")
        .join("prelude.toml");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let mut out = PreludeToml {
        free_fns: Vec::new(),
        types: Vec::new(),
        internals: Vec::new(),
        builtin_classes: Vec::new(),
    };
    let mut current: Option<&'static str> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        current = match line {
            "[free_functions]" => Some("free_functions"),
            "[types]" => Some("types"),
            "[internal]" => Some("internal"),
            "[builtin_classes]" => Some("builtin_classes"),
            s if s.starts_with('[') => None,
            _ => {
                if let Some((lhs, rhs)) = line.split_once('=') {
                    let name = lhs.trim().trim_matches('"').to_string();
                    let module = rhs.trim().trim_matches('"').to_string();
                    match current {
                        Some("free_functions") => out.free_fns.push((name, module)),
                        Some("types") => out.types.push((name, module)),
                        Some("internal") => out.internals.push((name, module)),
                        Some("builtin_classes") => out.builtin_classes.push((name, module)),
                        _ => {}
                    }
                }
                current
            }
        };
    }
    Ok(out)
}

/// Map a `[internal]` name (the `__axle_…` intrinsic) to its corresponding
/// [`InternalRole`]. The set is fixed; any future intrinsic needs both a TOML
/// entry and a match arm here — the build fails fast if a TOML entry has no
/// corresponding role.
fn internal_role_for(name: &str) -> Option<InternalRole> {
    use axle_hir_exports::InternalRole as R;
    Some(match name {
        "__string_concat" => R::StringConcat,
        "__array_index_get" => R::ArrayIndexGet,
        "__array_index_set" => R::ArrayIndexSet,
        _ => return None,
    })
}
