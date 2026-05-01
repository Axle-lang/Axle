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
use axle_hir::naming::{ASYNC_FUTURE_TYPE_NAME, FUTURE_TYPE_NAME};
#[cfg(test)]
use axle_hir::TypeId;
use axle_hir::{ArraySize, FunctionSig, HirType};

/// Peel pointer wrappers and `Nullable` / `Array` containers to
/// find the element type for indexing. Returns the indexable
/// element when one exists, otherwise `HirType::Unit` (callers
/// emit a diagnostic if they need one).
///
/// Heap-pointer wrappers (`HeapOwned<T>`, `HeapShared<T>`,
/// `Borrow<T>`, `ArenaRef<T>`) treat `T` as the element type — the
/// pointer addresses a flat run of `T`s, exactly the shape
/// `malloc<T>(count)` and `T[count]` produce. When the inner is
/// itself an `Array` shape (a pointer to a fixed-size array) we peel
/// the array as well so callers see the element type rather than the
/// array wrapper.
pub fn peel_indexable(ty: &HirType) -> HirType {
    match ty {
        HirType::Array { elem, .. } => (**elem).clone(),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::ArenaRef(inner, _) => match inner.as_ref() {
            HirType::Array { elem, .. } => (**elem).clone(),
            other => other.clone(),
        },
        HirType::Nullable(inner) => peel_indexable(inner),
        _ => HirType::Unit,
    }
}

/// Resolve an `AxleType` into its `HirType` counterpart.
///
/// Façade over [`resolve_type_in`] that takes a `&mut LowerCtx` for
/// the 59 existing call sites. New code that only needs `&IdTable`
/// + `&SignatureTable` should call [`resolve_type_in`] directly.
///
/// `span` is used to locate error diagnostics (e.g. `Inferred` leak).
pub fn resolve_type(ctx: &mut LowerCtx, ty: &AxleType, span: Span) -> HirType {
    resolve_type_in(
        &ctx.naming.ids,
        &ctx.naming.sigs,
        &mut ctx.errors,
        ctx.is_stdlib_module,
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
pub fn resolve_type_silent(ctx: &LowerCtx, ty: &AxleType, span: Span) -> HirType {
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
/// Vague 2.4 of the rearchitecture (`AXLE_REARCHITECTURE.md` §3.4 / F-02)
/// extracted this from the `&mut LowerCtx` shape so phases that only
/// need name + class tables (e.g. signature collection) can resolve
/// types without holding the whole context.
///
/// * `ids` — the program-wide `IdTable` (read-only).
/// * `sigs` — the program-wide `SignatureTable` (read-only — only
///   `class_type_ids` is consulted to decide HeapOwned-wrap).
/// * `errors` — append-only diagnostic sink.
/// * `is_stdlib_module` — `true` when compiling a stdlib `.axle`
///   source: suppresses `E0014` for implicit exception types.
pub fn resolve_type_in(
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

/// Bundle of context flowed through every recursive `resolve_type_in`
/// call. Avoids the 6-arg signature noise that the previous shape
/// repeated at every recursion site (≈ 12 occurrences).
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

            // MVP: every AST pointer becomes an owning heap pointer.
            // Pass 6 (memory) narrows this to Borrow / HeapShared /
            // ArenaRef based on escape analysis.
            AxleType::Pointer(inner) => HirType::HeapOwned(Box::new(self.resolve(inner))),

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
        match self.ids.types_by_name.get(name).copied() {
            Some(id) if self.sigs.class_type_ids.contains(&id) => {
                HirType::HeapOwned(Box::new(HirType::User(id)))
            }
            Some(id) => HirType::User(id),
            None => self.resolve_unknown_named(name),
        }
    }

    fn resolve_builtin_generic(&mut self, name: &str, inner: &AxleType) -> HirType {
        let resolved_inner = Box::new(self.resolve(inner));
        match name {
            FUTURE_TYPE_NAME => HirType::Future(resolved_inner),
            ASYNC_FUTURE_TYPE_NAME => HirType::AsyncFuture(resolved_inner),
            _ => unreachable!("builtin_generic_wrapper returned Some for unknown name"),
        }
    }

    /// Stdlib files reference implicit exception types (IOException,
    /// …) that are not declared as classes in the same file — keep
    /// the legacy `Unit` fallback so the bitcode-producing
    /// `axle_stdlib` build doesn't break. User code always gets
    /// E0014 + `HirType::Error` (so assignability doesn't silently
    /// accept `let x : UnknownType = 42` via Unit-absorbs-anything).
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

/// If `name<generic_args>` spells a builtin single-arg generic
/// wrapper (`Future<T>`, `AsyncFuture<T>`), return a reference to
/// the inner type argument. Returns `None` for user types or
/// malformed arities.
fn builtin_generic_wrapper<'a>(
    name: &str,
    generic_args: &'a [axle_ast::types::AxleType],
) -> Option<&'a axle_ast::types::AxleType> {
    match (name, generic_args) {
        (n, [inner]) if n == FUTURE_TYPE_NAME || n == ASYNC_FUTURE_TYPE_NAME => Some(inner),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> LowerCtx {
        LowerCtx::new()
    }

    fn sp() -> Span {
        Span::dummy()
    }

    #[test]
    fn primitives_map_one_to_one() {
        let mut c = ctx();
        assert_eq!(resolve_type(&mut c, &AxleType::I8, sp()), HirType::I8);
        assert_eq!(resolve_type(&mut c, &AxleType::I16, sp()), HirType::I16);
        assert_eq!(resolve_type(&mut c, &AxleType::I32, sp()), HirType::I32);
        assert_eq!(resolve_type(&mut c, &AxleType::I64, sp()), HirType::I64);
        assert_eq!(resolve_type(&mut c, &AxleType::F32, sp()), HirType::F32);
        assert_eq!(resolve_type(&mut c, &AxleType::F64, sp()), HirType::F64);
        assert_eq!(
            resolve_type(&mut c, &AxleType::Boolean, sp()),
            HirType::Bool
        );
        assert_eq!(resolve_type(&mut c, &AxleType::Char, sp()), HirType::Char);
        assert_eq!(
            resolve_type(&mut c, &AxleType::String, sp()),
            HirType::String
        );
        assert_eq!(resolve_type(&mut c, &AxleType::Void, sp()), HirType::Unit);
        assert!(c.errors.is_empty());
    }

    #[test]
    fn pointer_becomes_heap_owned() {
        let mut c = ctx();
        let resolved = resolve_type(&mut c, &AxleType::Pointer(Box::new(AxleType::I32)), sp());
        assert_eq!(resolved, HirType::HeapOwned(Box::new(HirType::I32)));
    }

    #[test]
    fn array_static_and_dynamic() {
        let mut c = ctx();
        let r = resolve_type(
            &mut c,
            &AxleType::Array {
                element_type: Box::new(AxleType::I64),
                size: Some(10),
            },
            sp(),
        );
        assert_eq!(
            r,
            HirType::Array {
                elem: Box::new(HirType::I64),
                size: ArraySize::Static(10),
            }
        );

        let r = resolve_type(
            &mut c,
            &AxleType::Array {
                element_type: Box::new(AxleType::Boolean),
                size: None,
            },
            sp(),
        );
        assert_eq!(
            r,
            HirType::Array {
                elem: Box::new(HirType::Bool),
                size: ArraySize::Dynamic,
            }
        );
    }

    #[test]
    fn nullable_range_future_recurse() {
        let mut c = ctx();
        let n = resolve_type(&mut c, &AxleType::Nullable(Box::new(AxleType::Char)), sp());
        assert_eq!(n, HirType::Nullable(Box::new(HirType::Char)));

        let r = resolve_type(&mut c, &AxleType::Range(Box::new(AxleType::I32)), sp());
        assert_eq!(r, HirType::Range(Box::new(HirType::I32)));

        let f = resolve_type(&mut c, &AxleType::Future(Box::new(AxleType::Boolean)), sp());
        assert_eq!(f, HirType::Future(Box::new(HirType::Bool)));
    }

    #[test]
    fn tuple_recurses_elementwise() {
        let mut c = ctx();
        let t = resolve_type(
            &mut c,
            &AxleType::Tuple(vec![AxleType::I32, AxleType::String, AxleType::Boolean]),
            sp(),
        );
        assert_eq!(
            t,
            HirType::Tuple(vec![HirType::I32, HirType::String, HirType::Bool])
        );
    }

    #[test]
    fn function_signature_preserves_flags() {
        let mut c = ctx();
        let f = resolve_type(
            &mut c,
            &AxleType::Function {
                params: vec![AxleType::I32, AxleType::String],
                return_type: Box::new(AxleType::Boolean),
                is_async: true,
                is_variadic: false,
            },
            sp(),
        );
        match f {
            HirType::Function(sig) => {
                assert_eq!(sig.params, vec![HirType::I32, HirType::String]);
                assert_eq!(*sig.return_type, HirType::Bool);
                assert!(sig.is_async);
                assert!(!sig.is_variadic);
            }
            other => panic!("expected Function, got {:?}", other),
        }
    }

    #[test]
    fn named_unknown_emits_e0014_and_returns_error() {
        // Unknown named types in user code must resolve to
        // `HirType::Error` so assignability's Unit-absorbs-anything
        // rule cannot mask secondary diagnostics.
        let mut c = ctx();
        let r = resolve_type(
            &mut c,
            &AxleType::Named {
                name: "Point".into(),
                generic_args: vec![],
            },
            sp(),
        );
        assert_eq!(r, HirType::Error, "unknown type must resolve to Error");
        assert!(
            !c.errors.is_empty(),
            "E0014 must have been emitted for unknown type"
        );
    }

    #[test]
    fn named_known_resolves_from_table() {
        let mut c = ctx();
        c.naming
            .ids
            .types_by_name
            .insert("Point".into(), TypeId::new(7));
        let r = resolve_type(
            &mut c,
            &AxleType::Named {
                name: "Point".into(),
                generic_args: vec![],
            },
            sp(),
        );
        assert_eq!(r, HirType::User(TypeId::new(7)));
    }

    #[test]
    fn named_class_resolves_to_heap_owned() {
        // Classes are reference types — `Counter` → `HeapOwned(User(id))`.
        let mut c = ctx();
        let id = TypeId::new(3);
        c.naming.ids.types_by_name.insert("Counter".into(), id);
        c.naming.sigs.class_type_ids.insert(id);
        let r = resolve_type(
            &mut c,
            &AxleType::Named {
                name: "Counter".into(),
                generic_args: vec![],
            },
            sp(),
        );
        assert_eq!(r, HirType::HeapOwned(Box::new(HirType::User(id))));
    }

    #[test]
    fn named_struct_stays_user_type() {
        // Structs are value types — `Point` → `User(id)` (no HeapOwned wrapper).
        let mut c = ctx();
        let id = TypeId::new(4);
        c.naming.ids.types_by_name.insert("Point".into(), id);
        // NOT inserted into class_type_ids → treated as a value type.
        let r = resolve_type(
            &mut c,
            &AxleType::Named {
                name: "Point".into(),
                generic_args: vec![],
            },
            sp(),
        );
        assert_eq!(r, HirType::User(id));
    }

    #[test]
    fn inferred_raises_error_and_returns_error_ty() {
        let mut c = ctx();
        let r = resolve_type(&mut c, &AxleType::Inferred, sp());
        assert_eq!(r, HirType::Error);
        assert_eq!(c.errors.len(), 1);
    }

    #[test]
    fn error_type_passes_through_silently() {
        let mut c = ctx();
        let r = resolve_type(&mut c, &AxleType::Error, sp());
        assert_eq!(r, HirType::Error);
        assert!(c.errors.is_empty());
    }
}
