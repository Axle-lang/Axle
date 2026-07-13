//! `AxleType` → `HirType` resolution.
//!
//! Pure structural mapping: every AST type variant becomes its HIR
//! counterpart. A few variants need context-sensitive decisions
//! that the MVP hard-codes and will revisit later:
//!
//! - `AxleType::Pointer(T)` → `HirType::HeapOwned(T)`. The split
//!   between `HeapOwned` / `HeapShared` / `Borrow` is a Pass-6
//!   (memory) decision that the type-level annotation alone can't
//!   give us; until Pass 6 runs, every pointer is treated as owning.
//! - `AxleType::Named { name, .. }` looks up the name in
//!   `ctx.naming.ids.types_by_name` (populated by `build_hir`'s pre-pass).
//!   A miss emits `E0014` (undefined type) and returns `HirType::Unit`
//!   so the tree stays walkable without a silent sentinel.
//! - `AxleType::Inferred` is a hard error — it must not reach HIR
//!   construction.
//! - `AxleType::Error` silently becomes `HirType::Unit`: the parser
//!   has already reported its syntactic issue.
//!
//! ## Two `AxleType` walkers
//!
//! Two manual descents over the `AxleType` tree coexist — both exhaustive,
//! so adding a wrapper variant breaks the build on each:
//!
//! 1. `named_refs::collect_named_refs` — gathers every referenced type name
//!    (drives lazy stdlib synthesis).
//! 2. `ResolveCtx::resolve` — the final `AxleType → HirType` resolution. It is
//!    threaded the in-scope generic-parameter names (`type_params`) and
//!    rewrites a matching `Named` to `TypeParam` wherever it nests, so there
//!    is a single type-parameter resolver.

use super::{stdlib_class, tables};

mod named_refs;
mod names;

use super::ctx::{IdTable, LowerCtx, SignatureTable};
use crate::SemanticError;
use axle_ast::AxleType;
use axle_diagnostics::Span;
use axle_hir::naming::{FUTURE_TYPE_NAME, SHARED_TYPE_NAME, TASK_TYPE_NAME, WEAK_TYPE_NAME};
#[cfg(test)]
use axle_hir::TypeId;
use axle_hir::{ArraySize, FunctionSig, HirType};
use named_refs::collect_named_refs;
use names::builtin_generic_wrapper;
pub(crate) use names::parse_simd_vec_name;

/// Position of `name` in a positional type-parameter list, as the
/// `u32` index a `HirType::TypeParam` carries. First match wins, so an
/// outer parameter shadows an inner one of the same name. This is the
/// single home of the type-parameter shadowing rule: both the read-only
/// resolver (`ResolveCtx::resolve_named`) and [`LowerCtx::lookup_type_param`]
/// delegate here, so the two lookups cannot drift.
pub(super) fn type_param_index(params: &[String], name: &str) -> Option<u32> {
    params.iter().position(|p| p == name).map(|i| i as u32)
}

/// Resolve an `AxleType` into its `HirType` counterpart.
///
/// Façade over [`resolve_type_in`] that takes a `&mut LowerCtx` —
/// most of the AST→HIR walk holds the full context anyway. Phases
/// that only need `&IdTable` + `&SignatureTable` (e.g. signature
/// pre-pass) should call [`resolve_type_in`] directly to avoid the
/// detour through `LowerCtx`.
///
/// `span` is used to locate error diagnostics (e.g. `Inferred` leak).
pub(crate) fn resolve_type(ctx: &mut LowerCtx, ty: &AxleType, span: Span) -> HirType {
    // Lazy stdlib-class synthesis: walk the `AxleType` tree
    // collecting every `Named { name }` reference and synthesise
    // each from stdlib metadata before the read-only resolver
    // runs. Lets user code write `throws IOException` /
    // `catch e : ParseException` / `class MyErr extends Exception`
    // without an explicit `use std::lang::Exception;` —
    // resolution stays driven by the metadata rather than a
    // hardcoded list. Cheap: `synthesize` early-returns when the
    // class is already registered, and the visitor never touches
    // primitives.
    let mut pending: Vec<String> = Vec::new();
    collect_named_refs(ty, &mut pending);
    for name in pending {
        // Type-param names shadow user/stdlib types. Skip
        // synthesis: `T` in `class Box<T>` must not trigger a
        // stdlib lookup that might match a coincident class name.
        if ctx.lookup_type_param(&name).is_some() {
            continue;
        }
        if ctx.naming.ids.lookup_type(&name).is_some() {
            continue;
        }
        if let Some((module_path, _)) = ctx.stdlib_meta.find_class_any_module(&name) {
            if !ctx.stdlib_meta.is_prelude_auto_visible(&name) && !ctx.is_stdlib_module {
                // Non-prelude library type — require explicit `use`.
                // Synthesise anyway to suppress cascading diagnostics.
                let module_path = module_path.to_owned();
                ctx.err(SemanticError::stdlib_type_needs_use(
                    &name,
                    &module_path,
                    span,
                ));
            }
            let _ = stdlib_class::synthesize(ctx, &name, span);
        } else if let Some((module_path, _)) = ctx.stdlib_meta.find_trait_any_module(&name) {
            // Lazy synthesis for a trait-typed annotation
            // (`fn drain(s : InputStream)`), inside the stdlib too so a
            // module can name a sibling module's trait as a field /
            // param type. A locally-declared trait is already
            // registered by `preregister_ids`, so the `lookup_type` guard
            // above short-circuits it here — no second copy shadows it.
            if !ctx.stdlib_meta.is_prelude_auto_visible(&name) && !ctx.is_stdlib_module {
                // Non-prelude library type — require explicit `use`.
                let module_path = module_path.to_owned();
                ctx.err(SemanticError::stdlib_type_needs_use(
                    &name,
                    &module_path,
                    span,
                ));
            }
            let _ = stdlib_class::synthesize_trait(ctx, &name, span);
        } else if ctx.stdlib_meta.find_enum_any_module(&name).is_some() {
            // Lazy synthesis for an enum-typed annotation (`sort(dir : Sort)`),
            // resolved silently like a `Enum::Variant` value path so a
            // companion enum needs no `use` beyond the class it accompanies.
            let _ = stdlib_class::synthesize_enum(ctx, &name, span);
        }
    }
    // Type parameters are resolved by the canonical `resolve_type_in` below,
    // which is threaded `ctx.type_param_scope` and rewrites a `Named` matching
    // an in-scope parameter to `TypeParam` wherever it nests (`T`, `T[]`,
    // `(T, T) => i32`).
    // Generic-class instantiation: if the AST type is `Name<args>`
    // where `Name` is a generic class, resolve the args, build
    // (or retrieve cached) the instantiation, and return a
    // `User(instantiation_id)` reference. Falls through to the
    // standard resolver for non-generic uses.
    if let AxleType::Named {
        name, generic_args, ..
    } = ty
    {
        if !generic_args.is_empty() {
            if let Some(instance) = stdlib_class::try_instantiate(ctx, name, generic_args, span) {
                return instance;
            }
        }
    }
    resolve_type_in(
        &ctx.naming.ids,
        &ctx.naming.sigs,
        &mut ctx.errors,
        ctx.is_stdlib_module,
        &ctx.type_param_scope,
        ty,
        span,
    )
}

/// Resolve like [`resolve_type`], but **swallow** any diagnostic
/// produced (`E0014` undefined type, `Inferred` leak, …).
///
/// Used by pass 2 (`preregister_signatures`) so that an unknown
/// type in a signature surfaces exactly **once** — when pass 3
/// (`lower_declarations`) re-resolves the same `AxleType` through
/// `resolve_type` and pushes the canonical diagnostic. Without
/// this split, both passes pushed the same `E0014` for the same
/// span, doubling user-facing diagnostics on `fn f(x: Inconnu) :
/// Inconnu { ... }`.
///
/// Pass 2 is purely informational (it fills placeholder
/// signatures so recursive calls see the right arity); the canonical
/// source of type-resolution diagnostics is pass 3.
pub(crate) fn resolve_type_silent(ctx: &LowerCtx, ty: &AxleType, span: Span) -> HirType {
    let mut sink: Vec<SemanticError> = Vec::new();
    resolve_type_in(
        &ctx.naming.ids,
        &ctx.naming.sigs,
        &mut sink,
        ctx.is_stdlib_module,
        &ctx.type_param_scope,
        ty,
        span,
    )
}

/// Resolve an `AxleType` into its `HirType` counterpart with explicit
/// table references — the canonical implementation.
///
/// Phases that only need name + class tables (e.g. signature
/// collection) can resolve types without holding the whole context.
///
/// * `ids` — the program-wide `IdTable` (read-only).
/// * `sigs` — the program-wide `SignatureTable` (read-only — only
///   `class_type_ids` is consulted to decide HeapOwned-wrap).
/// * `errors` — append-only diagnostic sink.
/// * `is_stdlib_module` — `true` when compiling a stdlib `.axle`
///   source: suppresses `E0014` for implicit exception types.
pub(crate) fn resolve_type_in(
    ids: &IdTable,
    sigs: &SignatureTable,
    errors: &mut Vec<SemanticError>,
    is_stdlib_module: bool,
    type_params: &[String],
    ty: &AxleType,
    span: Span,
) -> HirType {
    let mut ctx = ResolveCtx {
        ids,
        sigs,
        errors,
        is_stdlib_module,
        type_params,
        span,
    };
    ctx.resolve(ty)
}

/// Bundle of context threaded through every recursive `resolve_type_in`
/// call. The recursion is dense (every type constructor recurses on its
/// component types), so carrying the four references as fields lets each
/// recursion site stay a single-argument `self.resolve(inner)` call.
struct ResolveCtx<'a> {
    ids: &'a IdTable,
    sigs: &'a SignatureTable,
    errors: &'a mut Vec<SemanticError>,
    is_stdlib_module: bool,
    /// In-scope generic type-parameter names, positional — a bare `Named`
    /// matching one resolves to `TypeParam(index)`. Threaded so this
    /// read-only resolver rewrites a type-param anywhere it nests
    /// (`T`, `T[]`, `(T, T) => i32`), consistently with the `&mut`
    /// [`resolve_type`] entry (threaded from `ctx.type_param_scope`).
    type_params: &'a [String],
    span: Span,
}

impl<'a> ResolveCtx<'a> {
    fn resolve(&mut self, ty: &AxleType) -> HirType {
        match ty {
            AxleType::I8 => HirType::I8,
            AxleType::I16 => HirType::I16,
            AxleType::I32 => HirType::I32,
            AxleType::I64 => HirType::I64,
            AxleType::F32 => HirType::F32,
            AxleType::F64 => HirType::F64,
            AxleType::Boolean => HirType::Bool,
            AxleType::Char => HirType::Char,
            AxleType::String => HirType::String,
            AxleType::Void => HirType::Unit,

            // Raw pointer (libc / libm FFI bindings). `None` =
            // opaque (`*mut void`-like), `Some(T)` = element type
            // known. Both lower to LLVM opaque `ptr` in codegen.
            // Carries no ownership / lifetime — distinct from
            // `HeapOwned` / `HeapShared` / `Borrow`.
            AxleType::Pointer(None) => HirType::Ptr(None),
            AxleType::Pointer(Some(inner)) => HirType::Ptr(Some(Box::new(self.resolve(inner)))),

            AxleType::Array { element_type, size } => self.resolve_array(element_type, *size),

            AxleType::Nullable(inner) => HirType::Nullable(Box::new(self.resolve(inner))),
            AxleType::Range(inner) => HirType::Range(Box::new(self.resolve(inner))),
            AxleType::Task(inner) => HirType::Task(Box::new(self.resolve(inner))),
            AxleType::Future(inner) => HirType::Future(Box::new(self.resolve(inner))),

            AxleType::Tuple(elems) => {
                HirType::Tuple(elems.iter().map(|t| self.resolve(t)).collect())
            }

            AxleType::Function {
                params,
                return_type,
                is_async,
                is_variadic,
            } => self.resolve_function_type(params, return_type, *is_async, *is_variadic),

            AxleType::Named {
                name, generic_args, ..
            } => self.resolve_named(name, generic_args),

            AxleType::Simd { lane, lanes } => {
                let lane_hir = self.resolve(lane);
                // Lane must be a numeric primitive — the codegen
                // `type_mapper` rejects vectors over composites with
                // an internal error, so surface the rule at sema time
                // with a typed message.
                let lane_ok = matches!(
                    lane_hir,
                    HirType::I8
                        | HirType::I16
                        | HirType::I32
                        | HirType::I64
                        | HirType::F32
                        | HirType::F64
                );
                if !lane_ok {
                    self.errors
                        .push(SemanticError::simd_lane_not_numeric(self.span));
                    return HirType::Error;
                }
                HirType::Vec {
                    elem: Box::new(lane_hir),
                    lanes: *lanes,
                    // The `Vec<elem, lanes>` generic form resolves `elem`
                    // to a scalar primitive, all of which are signed in
                    // Axle; the unsigned lanes are spelled `u8x16` and
                    // built by `parse_simd_vec_name`.
                    signed: true,
                }
            }

            AxleType::Inferred => {
                self.errors
                    .push(SemanticError::inferred_leaked_into_hir(self.span));
                HirType::Error
            }

            // Parser already reported its issue; keep the tree walkable.
            AxleType::Error => HirType::Error,
        }
    }

    /// `T[N]` / `T[]` — element type plus optional static size.
    fn resolve_array(&mut self, element_type: &AxleType, size: Option<u64>) -> HirType {
        let elem = self.resolve(element_type);
        let size = match size {
            Some(n) => ArraySize::Static(n),
            None => ArraySize::Dynamic,
        };
        HirType::Array {
            elem: Box::new(elem),
            size,
        }
    }

    /// `fn(T1, T2) -> R` / async / variadic — every component
    /// recurses through `resolve` so the same span propagates.
    fn resolve_function_type(
        &mut self,
        params: &[AxleType],
        return_type: &AxleType,
        is_async: bool,
        is_variadic: bool,
    ) -> HirType {
        HirType::Function(FunctionSig {
            params: params.iter().map(|t| self.resolve(t)).collect(),
            return_type: Box::new(self.resolve(return_type)),
            is_async,
            is_variadic,
        })
    }

    /// `Name<G…>` — three sub-cases:
    ///
    /// 1. Builtin single-arg wrappers (`Task<T>`, `Future<T>`)
    ///    surfaced as `HirType` variants directly.
    /// 2. Known user type id — looked up in `IdTable`. Class types
    ///    auto-wrap in `HeapOwned` because Axle classes are reference
    ///    types.
    /// 3. Unknown name — `E0014` with `HirType::Error`, except
    ///    inside stdlib sources where implicit exception types
    ///    (IOException, …) fall back to `Unit`.
    fn resolve_named(&mut self, name: &str, generic_args: &[AxleType]) -> HirType {
        if let Some(inner) = builtin_generic_wrapper(name, generic_args) {
            return self.resolve_builtin_generic(name, inner);
        }
        if generic_args.is_empty() {
            // A bare name matching an in-scope generic parameter is a
            // `TypeParam` — checked before the SIMD-sugar and user-type
            // lookups so a class type parameter never collides with a
            // same-named registered type.
            if let Some(i) = type_param_index(self.type_params, name) {
                return HirType::TypeParam(i);
            }
            if let Some(vec_ty) = parse_simd_vec_name(name) {
                return vec_ty;
            }
        }
        match tables::resolve_user_type_in(self.ids, self.sigs, name) {
            Some(ty) => ty,
            None => self.resolve_unknown_named(name),
        }
    }

    fn resolve_builtin_generic(&mut self, name: &str, inner: &AxleType) -> HirType {
        let resolved_inner = Box::new(self.resolve(inner));
        match name {
            TASK_TYPE_NAME => HirType::Task(resolved_inner),
            FUTURE_TYPE_NAME => HirType::Future(resolved_inner),
            // `Shared<T>` / `Weak<T>` are themselves the reference
            // wrapper for a class payload, so their element type is the
            // bare `User(id)` — the exact form `new shared C`
            // (`allocation::AllocShape::Shared`), `Shared::wrap`, and
            // `Shared::downgrade` stamp on the runtime value. A class
            // name resolves to `HeapOwned(User(id))` (classes are
            // reference types); left in place that owning layer would
            // make an annotated `Shared<Node>` read `HeapShared<Node*>`
            // and fail to unify with the `HeapShared<Node>` a value
            // carries. Peel the redundant owning wrap so annotation and
            // value share one canonical form.
            SHARED_TYPE_NAME => HirType::HeapShared(Box::new(peel_class_owner(*resolved_inner))),
            WEAK_TYPE_NAME => HirType::HeapWeak(Box::new(peel_class_owner(*resolved_inner))),
            // `builtin_generic_wrapper` only returns `Some` for the four
            // names above; a fifth here means the two lists drifted.
            // Surface it as an internal diagnostic and yield `Error`
            // instead of aborting the process.
            _ => {
                self.errors
                    .push(SemanticError::builtin_generic_wrapper_desync(
                        name, self.span,
                    ));
                HirType::Error
            }
        }
    }

    /// Stdlib files reference implicit exception types (IOException,
    /// …) that are not declared as classes in the same file. In that
    /// context we fall back to `Unit` so the bitcode-producing
    /// `axle_stdlib` build doesn't break. User code always gets
    /// E0014 + `HirType::Error` instead — otherwise assignability
    /// would silently accept `let x : UnknownType = 42` via the
    /// Unit-absorbs-anything coercion.
    fn resolve_unknown_named(&mut self, name: &str) -> HirType {
        if !self.is_stdlib_module {
            self.errors
                .push(SemanticError::undefined_type(name, self.span));
            HirType::Error
        } else {
            HirType::Unit
        }
    }
}

/// Strip the redundant `HeapOwned` a class name picks up when it is
/// the element of a `Shared<T>` / `Weak<T>` wrapper.
///
/// A class type resolves to `HeapOwned(User(id))` because Axle classes
/// are reference types (`resolve_user_type_in`). Inside a `HeapShared`
/// / `HeapWeak` wrapper that owning layer is redundant — the shared /
/// weak pointer already refers to the block — and it is *not* what the
/// runtime value carries (`new shared C`, `Shared::wrap`,
/// `Shared::downgrade` all stamp a bare `User(id)` inner). Peeling it
/// here keeps the annotated form and the value form identical. A
/// non-class inner (struct `User(id)`, primitive, raw `Ptr`) carries no
/// such wrap and passes through unchanged.
fn peel_class_owner(ty: HirType) -> HirType {
    match ty {
        HirType::HeapOwned(inner) => *inner,
        other => other,
    }
}

#[cfg(test)]
mod tests;
