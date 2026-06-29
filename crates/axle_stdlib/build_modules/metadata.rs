//! HIR → `StdlibMetadata` serialization helpers.
//!
//! Folds every compiled `.axle` module into a single `StdlibMetadata`
//! struct: each function's signature, every exported class with its
//! fields / methods / inheritance, the prelude tables read from
//! `axle/prelude.toml`, and the `internal_functions` map of intrinsic
//! roles to their stdlib symbols.

use super::generic_body_refs::collect_generic_body_refs;
use super::{doc_index, ModuleOwnNames, ModuleThrows};
use std::fs;
use std::path::PathBuf;

/// Build a `StdlibMetadata` from the sema-produced HIRs — each
/// function's real signature (params + return type), the prelude
/// list read from `axle/prelude.toml`, and the FFI symbol for
/// every native export. Consumers (sema, codegen) read this once
/// `axle_cli` embeds the bincode blob.
pub(crate) fn build_stdlib_metadata(
    compiled: &[(String, axle_hir::HirProgram, ModuleThrows)],
    own_by_module: &std::collections::HashMap<String, ModuleOwnNames>,
    docs_by_module: &std::collections::HashMap<String, doc_index::ModuleDocs>,
) -> axle_hir::stdlib_metadata::StdlibMetadata {
    use axle_hir::stdlib_metadata::{
        HirClassExport, HirFieldExport, HirFunctionExport, HirModuleExport, HirTraitExport,
        HirTraitMethodExport, HirTypeExport, HirTypeExportKind, PreludeSpec, QualifiedName,
        StdlibMetadata, StdlibModule, Visibility, CURRENT_SCHEMA_VERSION,
    };
    use axle_hir::HirTypeDef;
    use std::collections::HashMap;

    let mut modules = Vec::with_capacity(compiled.len());
    // Empty fallback for modules that declare nothing (e.g. utility
    // modules whose entire surface is `@link_name` FFI). `is_own_*`
    // closures below use it to mean "drop everything synthesised by
    // sema into this module's HIR".
    let empty_own = ModuleOwnNames::default();
    for (path, hir, throws_by_fn) in compiled {
        let own = own_by_module.get(path).unwrap_or(&empty_own);
        // `/** … */` docs recovered from this module's `.axle` source,
        // bound to exports by name below.
        let module_docs = docs_by_module.get(path);
        // A function belongs to this module iff its (pre-mangling)
        // HIR name appears in the AST. Class-method names mangle to
        // `Class.method` in the HIR; free fn names stay bare. Names
        // already mangled with the FFI prefix come from sema
        // synthesising a sibling-module class — drop them, the real
        // declaration owns the symbol elsewhere.
        let is_own_fn = |hir_name: &str| -> bool {
            if hir_name.starts_with(axle_common::abi::stdlib_symbol::PREFIX) {
                return false;
            }
            own.functions.contains(hir_name)
        };
        let is_own_class = |name: &str| -> bool { own.classes.contains(name) };
        let is_own_trait = |name: &str| -> bool { own.traits.contains(name) };
        // Names of every method (incl. ctor/dtor) of a **generic** class
        // (`type_params` non-empty). Their full lowered `HirFunction` —
        // body included — travels in the metadata so a user compilation can
        // monomorphise the class locally for any type argument, with no
        // hand-written per-(K, V) factory shim in `stdlib.bc`.
        let generic_method_names: std::collections::HashSet<String> = hir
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
                    // `throws` is a `Vec<String>` of exception class
                    // names, sourced from the AST (`collect_throws_names`
                    // in build.rs) rather than the HIR: each stdlib
                    // module is compiled in isolation, so a cross-module
                    // exception class degrades to `HirType::Error` in
                    // `f.throws` and would be lost. The user-compilation
                    // sema re-resolves each name to a `HirType` (see
                    // `resolve_throws_names`) where the full stdlib
                    // metadata IS available — keeping a native method's
                    // declared `throws` contract alive for `may_throw`.
                    throws: throws_by_fn.get(&f.name).cloned().unwrap_or_default(),
                    is_native: f.is_native,
                    is_static: matches!(f.kind, axle_hir::HirFunctionKind::StaticMethod { .. }),
                    ffi_symbol: Some(f.name.clone()),
                    link_name: f.link_name.clone(),
                    visibility: Visibility::Public,
                    doc: module_docs.and_then(|d| d.for_function(&f.name)),
                    generic_body,
                    generic_body_refs,
                }
            })
            .collect();

        // Export every `class` declaration so the user-compilation
        // sema can synthesise the type on `import` and resolve
        // `let x : Foo = ...` + method calls. Before this, classes
        // like `AtomicI32` / `Thread` / `File` / `UnboundedChannel`
        // were defined in the stdlib `.axle` sources but invisible
        // to user code — every imported class name surfaced as
        // `E0014 Undefined type`.
        let classes: Vec<HirClassExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Class {
                    name,
                    fields,
                    base,
                    traits,
                    methods,
                    type_params,
                    ..
                } if is_own_class(name) => {
                    let export_fields: Vec<HirFieldExport> = fields
                        .iter()
                        .map(|f| HirFieldExport {
                            name: f.name.clone(),
                            ty: hir_type_to_ref_with_hir(hir, &f.ty),
                            visibility: Visibility::Public,
                        })
                        .collect();
                    // Class method names in the stdlib's function
                    // table are mangled as `ClassName.methodName`.
                    // Surface the unqualified method names so the
                    // user-compilation synthesiser can rebuild the
                    // qualified lookup with `format!("{class}.{m}")`.
                    //
                    // The constructor (`__ctor`) is filtered out — the
                    // user-compilation sema synthesises it through
                    // `register_synthetic_ctor` directly from the
                    // factory function's signature, not from the
                    // class.methods list. Leaving `__ctor` in this
                    // list would re-trigger the lookup
                    // `<Class>.__ctor` which has no entry in
                    // module.functions and produces a spurious
                    // "missing from metadata" diagnostic (E0015).
                    let method_names: Vec<String> = methods
                        .iter()
                        .filter_map(|&mid| hir.functions.get(mid.0 as usize))
                        .filter(|f| !f.name.ends_with(axle_hir::naming::CTOR_SUFFIX))
                        .filter(|f| f.name != axle_hir::naming::CTOR_NAME)
                        .map(|f| {
                            f.name
                                .split_once('.')
                                .map(|(_, m)| m.to_string())
                                .unwrap_or_else(|| f.name.clone())
                        })
                        .collect();
                    // Transitive — first entry is the immediate
                    // parent, then up the chain. The user-compilation
                    // sema uses this to classify a class as part of
                    // the exception (heap-pointer) hierarchy without
                    // a hardcoded name list; the immediate parent
                    // alone (`IOException -> RuntimeException`) would
                    // miss the `Throwable` ancestor.
                    let extends: Vec<String> = transitive_extends(hir, *base);
                    let implements: Vec<String> = traits
                        .iter()
                        .filter_map(|i| type_name_of(hir, *i))
                        .collect();
                    // Locate the explicit constructor (HIR name
                    // `<Class>::__ctor`) and surface its parameter
                    // types so user-compilation sema can drive the
                    // synthetic ctor straight from the class
                    // declaration — no factory function needed.
                    // Skip the synthetic `self` parameter that the
                    // HIR builder injects on every method (first
                    // param when present).
                    // The constructor's user-facing parameters (the
                    // synthetic `self` at index 0 dropped). Both the types
                    // (for sema's synthetic ctor) and the names (for the
                    // LSP's `new ClassName(` popup) are read off the same
                    // slots, so they stay index-aligned.
                    let ctor_user_params: Vec<&_> = methods
                        .iter()
                        .filter_map(|&mid| hir.functions.get(mid.0 as usize))
                        .find(|f| f.name.ends_with(axle_hir::naming::CTOR_SUFFIX))
                        .map(|f| {
                            f.params
                                .iter()
                                .enumerate()
                                .filter(|(i, p)| {
                                    *i != 0 || p.name != axle_hir::naming::SELF_PARAM_NAME
                                })
                                .map(|(_, p)| p)
                                .collect()
                        })
                        .unwrap_or_default();
                    let ctor_params: Vec<axle_hir::stdlib_metadata::HirTypeRef> = ctor_user_params
                        .iter()
                        .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                        .collect();
                    let ctor_param_names: Vec<String> =
                        ctor_user_params.iter().map(|p| p.name.clone()).collect();
                    let ctor_doc = module_docs.and_then(|d| d.for_ctor(name));
                    let method_docs: Vec<Option<String>> = method_names
                        .iter()
                        .map(|m| module_docs.and_then(|d| d.for_method(name, m)))
                        .collect();
                    // Full slot→name table (ctor included) for generic
                    // classes only — user-side synthesis re-maps the
                    // carried body's `MethodId` slots against it
                    // (`remap_template_method_slots` →
                    // `slot_map.get(method.0)`). A `MethodId` is the
                    // method's position in the class `methods` vec
                    // (scoped to the owner type), so the table is keyed
                    // by that slot index explicitly rather than relying
                    // on `collect` order coinciding with it.
                    let method_slots: Vec<String> = if type_params.is_empty() {
                        Vec::new()
                    } else {
                        let mut slots = vec![String::new(); methods.len()];
                        for (slot, &fid) in methods.iter().enumerate() {
                            if let Some(f) = hir.functions.get(fid.0 as usize) {
                                slots[slot] =
                                    axle_hir::naming::short_method_name(&f.name).to_string();
                            }
                        }
                        slots
                    };
                    Some(HirClassExport {
                        name: name.clone(),
                        fields: export_fields,
                        methods: method_names,
                        extends,
                        implements,
                        ctor_params,
                        ctor_param_names,
                        ctor_doc,
                        generic_params: type_params.clone(),
                        method_docs,
                        method_slots,
                        doc: module_docs.and_then(|d| d.for_type(name)),
                    })
                }
                HirTypeDef::Class { .. }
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
                    methods,
                    extends,
                    ..
                } if is_own_trait(name) => {
                    let method_exports: Vec<HirTraitMethodExport> = methods
                        .iter()
                        .map(|m| HirTraitMethodExport {
                            name: m.name.clone(),
                            params: m
                                .params
                                .iter()
                                .filter(|p| p.name != axle_hir::naming::SELF_PARAM_NAME)
                                .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                                .collect(),
                            return_type: hir_type_to_ref_with_hir(hir, &m.return_type),
                            throws: m
                                .throws
                                .iter()
                                .map(|t| match t {
                                    axle_hir::HirType::User(id) => {
                                        type_name_of(hir, *id).unwrap_or_default()
                                    }
                                    _ => String::new(),
                                })
                                .filter(|s| !s.is_empty())
                                .collect(),
                        })
                        .collect();
                    let extends_names: Vec<String> = extends
                        .iter()
                        .filter_map(|id| type_name_of(hir, *id))
                        .collect();
                    Some(HirTraitExport {
                        name: name.clone(),
                        methods: method_exports,
                        extends: extends_names,
                    })
                }
                _ => None,
            })
            .collect();

        // Export `enum` declarations so user code can `use` them and
        // resolve `Enum::Variant` / enum-typed stdlib signatures (e.g.
        // `FileOutputStream(path, FileOpenMode)`). A consuming module
        // synthesises a cross-module enum into its own HIR on demand, so
        // the export is filtered to enums this module actually declares —
        // `is_own_enum` — otherwise a sibling re-exports an enum it borrows.
        let is_own_enum = |name: &str| -> bool { own.enums.contains(name) };
        let types: Vec<HirTypeExport> = hir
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
                            .map(|v| (v.name.clone(), v.discriminant))
                            .collect(),
                    },
                    doc: module_docs.and_then(|d| d.for_type(name)),
                }),
                _ => None,
            })
            .collect();

        modules.push(StdlibModule {
            path: path.clone(),
            hir: HirModuleExport {
                types,
                functions,
                classes,
                traits,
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

    let mut internal_functions = HashMap::new();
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
    m
}

/// Re-root every span carried by a generic method body on a single
/// source-anonymous synthetic span. The body travels whole in
/// `stdlib_meta.bin` and is re-injected into a user compilation, where
/// the `SourceId`s it accumulated during the stdlib build would point
/// ariadne diagnostics and debug-info at byte ranges of the wrong
/// (stdlib) source file. `Span::RuntimeSynth` marks each node as having
/// no user-source origin — never `Span::dummy()` (CONV-024).
fn synthesize_generic_body_spans(mut f: axle_hir::HirFunction) -> axle_hir::HirFunction {
    use axle_diagnostics::{SourceId, SourceSpan};
    use axle_hir::HirVisitMut;
    let function = SourceSpan::new(SourceId::ANONYMOUS, 0, 0);
    // The function declaration itself, its parameters and its locals
    // are not reached by `HirVisitMut` (which descends only the body),
    // so re-root them explicitly.
    f.span = axle_diagnostics::Span::RuntimeSynth { function };
    for p in &mut f.params {
        p.span = axle_diagnostics::Span::RuntimeSynth { function };
    }
    for l in &mut f.locals {
        l.span = axle_diagnostics::Span::RuntimeSynth { function };
    }
    GenericBodySpanSynth { function }.visit_function(&mut f);
    f
}

/// `HirVisitMut` that stamps a `RuntimeSynth` span on every block,
/// statement and expression of a generic body before descending.
struct GenericBodySpanSynth {
    function: axle_diagnostics::SourceSpan,
}

impl axle_hir::HirVisitMut for GenericBodySpanSynth {
    fn visit_block(&mut self, block: &mut axle_hir::HirBlock) {
        block.span = axle_diagnostics::Span::RuntimeSynth {
            function: self.function,
        };
        axle_hir::walk_hir_block_mut(self, block);
    }

    fn visit_stmt(&mut self, stmt: &mut axle_hir::HirStmt) {
        stmt.span = axle_diagnostics::Span::RuntimeSynth {
            function: self.function,
        };
        axle_hir::walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut axle_hir::HirExpr) {
        expr.span = axle_diagnostics::Span::RuntimeSynth {
            function: self.function,
        };
        axle_hir::walk_hir_expr_mut(self, expr);
    }
}

/// Look up the declared name of a user TypeId inside a HirProgram.
/// Returns `None` for an out-of-range id — callers treat that as
/// "opaque" and downgrade to `Void` in the exported type ref.
pub(crate) fn type_name_of(hir: &axle_hir::HirProgram, id: axle_hir::TypeId) -> Option<String> {
    hir.types.get(id.0 as usize).map(|(_, def)| match def {
        axle_hir::HirTypeDef::Class { name, .. }
        | axle_hir::HirTypeDef::Struct { name, .. }
        | axle_hir::HirTypeDef::Trait { name, .. }
        | axle_hir::HirTypeDef::Enum { name, .. }
        | axle_hir::HirTypeDef::Alias { name, .. } => name.clone(),
    })
}

/// Walk a class' `base` chain and collect every ancestor class
/// name, immediate parent first. Resolution stays within the
/// module's own HIR — runtime roots (`Throwable` / `Exception` /
/// …) are synthesised into it from `runtime_meta`, so an
/// `IOException -> RuntimeException -> Exception -> Throwable`
/// chain resolves fully. A depth cap guards against a malformed
/// cyclic `base` link.
fn transitive_extends(hir: &axle_hir::HirProgram, base: Option<axle_hir::TypeId>) -> Vec<String> {
    const MAX_DEPTH: usize = 64;
    let mut out = Vec::new();
    let mut cur = base;
    while let Some(id) = cur {
        if out.len() >= MAX_DEPTH {
            break;
        }
        match hir.types.get(id.0 as usize) {
            Some((_, axle_hir::HirTypeDef::Class { name, base, .. })) => {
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
fn hir_type_to_ref_with_hir(
    hir: &axle_hir::HirProgram,
    ty: &axle_hir::HirType,
) -> axle_hir::stdlib_metadata::HirTypeRef {
    use axle_hir::stdlib_metadata::HirTypeRef as R;
    use axle_hir::HirType as T;
    match ty {
        T::User(id) => match type_name_of(hir, *id) {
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
                axle_hir::ArraySize::Static(n) => Some(*n),
                axle_hir::ArraySize::Dynamic => None,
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
        T::Task(inner) => R::Task(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Ptr(None) => R::Ptr(None),
        T::Ptr(Some(inner)) => R::Ptr(Some(Box::new(hir_type_to_ref_with_hir(hir, inner)))),
        other => hir_type_to_ref(other),
    }
}

/// Lower a compile-time `HirType` into the shallow serializable
/// `HirTypeRef` used by `StdlibMetadata`. `User(TypeId)` loses the
/// numeric id (which is session-local) and falls back to an empty
/// name — downstream consumers only care about primitive /
/// pointer / array shapes today.
fn hir_type_to_ref(ty: &axle_hir::HirType) -> axle_hir::stdlib_metadata::HirTypeRef {
    use axle_hir::stdlib_metadata::HirTypeRef as R;
    use axle_hir::HirType as T;
    match ty {
        T::I8 => R::I8,
        T::I16 => R::I16,
        T::I32 => R::I32,
        T::I64 => R::I64,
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
                axle_hir::ArraySize::Static(n) => Some(*n),
                axle_hir::ArraySize::Dynamic => None,
            };
            R::Array {
                elem: Box::new(hir_type_to_ref(elem)),
                size,
            }
        }
        T::Tuple(ts) => R::Tuple(ts.iter().map(hir_type_to_ref).collect()),
        T::Range(inner) => R::Range(Box::new(hir_type_to_ref(inner))),
        T::Task(inner) => R::Task(Box::new(hir_type_to_ref(inner))),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref(inner))),
        T::Ptr(None) => R::Ptr(None),
        T::Ptr(Some(inner)) => R::Ptr(Some(Box::new(hir_type_to_ref(inner)))),
        // `User(TypeId)` loses its numeric id at the serialization
        // boundary — the id is session-local — and `Function`
        // signatures are represented structurally elsewhere.
        T::User(_) | T::Function(_) => R::Void,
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
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| "CARGO_MANIFEST_DIR not set".to_string())?;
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

/// Map a `[internal]` name (the `__axle_…` intrinsic) to its
/// corresponding `InternalRole`. The set is fixed;
/// any future intrinsic needs both a TOML entry and a match arm
/// here — the build fails fast if a TOML entry has no
/// corresponding role.
fn internal_role_for(name: &str) -> Option<axle_hir::stdlib_metadata::InternalRole> {
    use axle_hir::stdlib_metadata::InternalRole as R;
    Some(match name {
        "__string_concat" => R::StringConcat,
        "__array_index_get" => R::ArrayIndexGet,
        "__array_index_set" => R::ArrayIndexSet,
        _ => return None,
    })
}
