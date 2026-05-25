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

use super::ctx::{IdTable, LowerCtx, SignatureTable};
use crate::SemanticError;
use axle_ast::AxleType;
use axle_diagnostics::Span;
use axle_hir::naming::{ASYNC_FUTURE_TYPE_NAME, FUTURE_TYPE_NAME, SHARED_TYPE_NAME};
#[cfg(test)]
use axle_hir::TypeId;
use axle_hir::{ArraySize, FunctionSig, HirType};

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
    // `catch (ParseException e)` / `class MyErr extends Exception`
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
            let _ = super::stdlib_class::synthesize(ctx, &name, span);
        }
    }
    // Type-param scope intercept: walk the AST tree and rewrite
    // every `Named { name }` whose `name` is in scope into the
    // `TypeParam` HIR variant. Done before the read-only resolver
    // so we don't have to thread the scope into `resolve_type_in`.
    if !ctx.type_param_scope.is_empty() {
        if let Some(ty_hir) = resolve_with_type_params(ctx, ty) {
            return ty_hir;
        }
    }
    // Generic-class instantiation: if the AST type is `Name<args>`
    // where `Name` is a generic class, resolve the args, build
    // (or retrieve cached) the instantiation, and return a
    // `User(instantiation_id)` reference. Falls through to the
    // standard resolver for non-generic uses.
    if let AxleType::Named { name, generic_args } = ty {
        if !generic_args.is_empty() {
            if let Some(instance) =
                super::stdlib_class::try_instantiate(ctx, name, generic_args, span)
            {
                return instance;
            }
        }
    }
    resolve_type_in(
        &ctx.naming.ids,
        &ctx.naming.sigs,
        &mut ctx.errors,
        ctx.is_stdlib_module,
        ty,
        span,
    )
}

/// If `ty` references any in-scope type-parameter name, lower
/// directly to the `TypeParam` form. Returns `None` when the AST
/// type contains no scope-matching `Named`, letting the caller fall
/// through to the standard resolver. Walks structurally — pointer,
/// nullable, range, future, async-future wrappers — so `T*`, `T?`,
/// `Future<T>` all surface their `T` correctly.
///
/// **Composites NOT walked** here: `Tuple<..., T>` /
/// `Function<T>` / generic-class `Foo<T>`. They have no flat ABI
/// representation today (caller must use `ArrayList<T>` style
/// instead), so this walker treats them as leaves and the standard
/// resolver path handles them (which currently surfaces an
/// unknown-name diagnostic for the bare `T`). `Array<T>` IS walked
/// because heap arrays of a type-param (`T[]` in a generic class
/// field) are a load-bearing pattern for pure-Axle collections
/// (SwissTable HashMap, etc.).
fn resolve_with_type_params(ctx: &mut LowerCtx, ty: &AxleType) -> Option<HirType> {
    match ty {
        AxleType::Named { name, generic_args } if generic_args.is_empty() => {
            ctx.lookup_type_param(name).map(HirType::TypeParam)
        }
        AxleType::Pointer(None) => Some(HirType::Ptr(None)),
        AxleType::Pointer(Some(inner)) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Ptr(Some(Box::new(i))))
        }
        AxleType::Nullable(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Nullable(Box::new(i)))
        }
        AxleType::Range(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Range(Box::new(i)))
        }
        AxleType::Future(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::Future(Box::new(i)))
        }
        AxleType::AsyncFuture(inner) => {
            resolve_with_type_params(ctx, inner).map(|i| HirType::AsyncFuture(Box::new(i)))
        }
        AxleType::Array { element_type, size } => {
            let elem = resolve_with_type_params(ctx, element_type)?;
            let hir_size = match size {
                Some(n) => axle_hir::ArraySize::Static(*n as u64),
                None => axle_hir::ArraySize::Dynamic,
            };
            Some(HirType::Array {
                elem: Box::new(elem),
                size: hir_size,
            })
        }
        _ => None,
    }
}

/// Walk an `AxleType` tree and collect every `Named { name }` it
/// contains (including nested in `Pointer` / `Array` / `Nullable` /
/// `Range` / `Future` / `Tuple` / `Function` wrappers).
fn collect_named_refs(ty: &AxleType, out: &mut Vec<String>) {
    match ty {
        AxleType::Named { name, generic_args } => {
            out.push(name.clone());
            for g in generic_args {
                collect_named_refs(g, out);
            }
        }
        AxleType::Pointer(Some(inner)) => collect_named_refs(inner, out),
        AxleType::Pointer(None) => {}
        AxleType::Nullable(inner)
        | AxleType::Range(inner)
        | AxleType::Future(inner)
        | AxleType::AsyncFuture(inner) => collect_named_refs(inner, out),
        AxleType::Array { element_type, .. } => collect_named_refs(element_type, out),
        AxleType::Tuple(elems) => {
            for e in elems {
                collect_named_refs(e, out);
            }
        }
        AxleType::Function {
            params,
            return_type,
            ..
        } => {
            for p in params {
                collect_named_refs(p, out);
            }
            collect_named_refs(return_type, out);
        }
        _ => {}
    }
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
    ty: &AxleType,
    span: Span,
) -> HirType {
    let mut ctx = ResolveCtx {
        ids,
        sigs,
        errors,
        is_stdlib_module,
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
            AxleType::Future(inner) => HirType::Future(Box::new(self.resolve(inner))),
            AxleType::AsyncFuture(inner) => HirType::AsyncFuture(Box::new(self.resolve(inner))),

            AxleType::Tuple(elems) => {
                HirType::Tuple(elems.iter().map(|t| self.resolve(t)).collect())
            }

            AxleType::Function {
                params,
                return_type,
                is_async,
                is_variadic,
            } => self.resolve_function_type(params, return_type, *is_async, *is_variadic),

            AxleType::Named { name, generic_args } => self.resolve_named(name, generic_args),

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
                    self.errors.push(SemanticError::type_mismatch(
                        "SIMD vector lane must be a numeric primitive (i8..i64 / f32 / f64)",
                        self.span,
                    ));
                    return HirType::Error;
                }
                HirType::Vec {
                    elem: Box::new(lane_hir),
                    lanes: *lanes,
                }
            }

            AxleType::Inferred => {
                self.errors.push(SemanticError::type_mismatch(
                    "`Inferred` type leaked into HIR construction",
                    self.span,
                ));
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
    /// 1. Builtin single-arg wrappers (`Future<T>`, `AsyncFuture<T>`)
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
            if let Some(vec_ty) = parse_simd_vec_name(name) {
                return vec_ty;
            }
        }
        match super::tables::resolve_user_type_in(self.ids, self.sigs, name) {
            Some(ty) => ty,
            None => self.resolve_unknown_named(name),
        }
    }

    fn resolve_builtin_generic(&mut self, name: &str, inner: &AxleType) -> HirType {
        let resolved_inner = Box::new(self.resolve(inner));
        match name {
            FUTURE_TYPE_NAME => HirType::Future(resolved_inner),
            ASYNC_FUTURE_TYPE_NAME => HirType::AsyncFuture(resolved_inner),
            SHARED_TYPE_NAME => HirType::HeapShared(resolved_inner),
            _ => unreachable!("builtin_generic_wrapper returned Some for unknown name"),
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

/// Parse a SIMD vector type name (`<scalar>x<lanes>`) into its
/// `HirType::Vec` shape. Returns `None` for any other name.
///
/// Recognised scalars: `i8`, `i16`, `i32`, `i64`, `f32`, `f64`.
/// Total bit-width must be 64, 128, 256, or 512.
pub(crate) fn parse_simd_vec_name(name: &str) -> Option<HirType> {
    let (scalar_str, lanes_str) = name.rsplit_once('x')?;
    let lanes: u32 = lanes_str.parse().ok()?;
    if lanes == 0 {
        return None;
    }
    let (elem, scalar_bits) = match scalar_str {
        "i8" => (HirType::I8, 8u32),
        "i16" => (HirType::I16, 16),
        "i32" => (HirType::I32, 32),
        "i64" => (HirType::I64, 64),
        "f32" => (HirType::F32, 32),
        "f64" => (HirType::F64, 64),
        _ => return None,
    };
    let total_bits = scalar_bits.checked_mul(lanes)?;
    if !matches!(total_bits, 64 | 128 | 256 | 512) {
        return None;
    }
    Some(HirType::Vec {
        elem: Box::new(elem),
        lanes,
    })
}

/// If `name<generic_args>` spells a builtin single-arg generic
/// wrapper (`Future<T>`, `AsyncFuture<T>`), return a reference to
/// the inner type argument. Returns `None` for user types or
/// malformed arities.
fn builtin_generic_wrapper<'a>(
    name: &str,
    generic_args: &'a [axle_ast::types::AxleType],
) -> Option<&'a axle_ast::types::AxleType> {
    match (name, generic_args) {
        (n, [inner])
            if n == FUTURE_TYPE_NAME || n == ASYNC_FUTURE_TYPE_NAME || n == SHARED_TYPE_NAME =>
        {
            Some(inner)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
