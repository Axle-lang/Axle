//! The read-only structural walk: one `AxleType` variant to its `HirType`
//! counterpart, recursing on component types.
//!
//! Entry is [`ResolveCtx`], built by the parent module's `resolve_type` /
//! `resolve_type_silent` and driven through [`ResolveCtx::resolve`].
//! Everything context-*sensitive* stays in the parent module — lazy stdlib
//! synthesis, generic-class instantiation — so this file decides nothing that
//! depends on what has been registered so far beyond the two tables it is
//! handed.

use axle_diagnostics::Span;
use axle_hir_core::naming;
use axle_hir_core::naming::{FUTURE_TYPE_NAME, RANGE_TYPE_NAME, SHARED_TYPE_NAME, WEAK_TYPE_NAME};
use axle_hir_core::ty::{ArraySize, FnAbi, FunctionSig, HirType, TupleShape};
use axle_hir_core::vector::{VectorElem, VectorShape};

use axle_ast::declaration::ExternAbi;
use axle_ast::types::AxleType;

use super::bounded_window::WrittenWindow;
use super::{
    names::builtin_generic_wrapper, names::parse_simd_vec_name, tables, type_param_index,
    TypePosition,
};
use crate::hir_builder::ctx::{IdTable, SignatureTable};
use crate::SemanticError;

/// Bundle of context threaded through every recursive resolution call. The
/// recursion is dense (every type constructor recurses on its component
/// types), so carrying the references as fields lets each recursion site stay a
/// single-argument `self.resolve(inner)` call.
pub(super) struct ResolveCtx<'a> {
    pub(super) ids: &'a IdTable,
    pub(super) sigs: &'a SignatureTable,
    pub(super) errors: &'a mut Vec<SemanticError>,
    pub(super) unknown_exception: UnknownExceptionPolicy,
    /// In-scope generic type-parameter names, positional — a bare `Named`
    /// matching one resolves to `TypeParam(index)`. Threaded so this
    /// read-only resolver rewrites a type-param anywhere it nests
    /// (`T`, `T[]`, `(T, T) => i32`), consistently with the `&mut`
    /// [`resolve_type`] entry (threaded from `ctx.type_param_scope`).
    pub(super) type_params: &'a [String],
    pub(super) span: Span,
}

impl<'a> ResolveCtx<'a> {
    /// The type `ty` names in `position`: a slot refuses `void`, and answers
    /// [`HirType::Error`] so nothing downstream reports it again.
    pub(super) fn resolve_in(&mut self, ty: &AxleType, position: TypePosition) -> HirType {
        let resolved = self.resolve(ty);
        match (position, &resolved) {
            (TypePosition::Slot, HirType::Unit) => {
                self.errors
                    .push(SemanticError::void_is_not_a_value(self.span));
                HirType::Error
            }
            (TypePosition::Slot | TypePosition::Result, _) => resolved,
        }
    }

    pub(super) fn resolve(&mut self, ty: &AxleType) -> HirType {
        match ty {
            AxleType::I8 => HirType::I8,
            AxleType::I16 => HirType::I16,
            AxleType::I32 => HirType::I32,
            AxleType::I64 => HirType::I64,
            AxleType::U8 => HirType::U8,
            AxleType::U16 => HirType::U16,
            AxleType::U32 => HirType::U32,
            AxleType::U64 => HirType::U64,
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
            AxleType::Pointer(Some(inner)) => {
                HirType::Ptr(Some(Box::new(self.resolve_unstored(inner))))
            }

            AxleType::Array { element_type, size } => self.resolve_array(element_type, *size),

            // A window is a slot's: the payload of a nullable, an element, a
            // pointee are positions no store checks, so `resolve_nested` refuses
            // one there. Only the slot's own type may be bounded.
            AxleType::Nullable(inner) => HirType::Nullable(Box::new(self.resolve_nested(inner))),
            AxleType::Range(inner) => HirType::Range(Box::new(self.resolve_nested(inner))),
            AxleType::Future(inner) => HirType::Future(Box::new(self.resolve_unstored(inner))),

            AxleType::Bounded {
                base,
                lo,
                hi,
                inclusive,
            } => self.resolve_bounded(&WrittenWindow {
                base,
                lo,
                hi,
                inclusive: *inclusive,
            }),

            // The written names ride through resolution: they are what
            // makes `size.w` resolvable, and `TupleShape::labelled` is
            // where a list that does not cover the elements is dropped.
            AxleType::Tuple(elems, labels) => HirType::Tuple(TupleShape::labelled(
                elems.iter().map(|t| self.resolve_nested(t)).collect(),
                labels.clone(),
            )),

            AxleType::Function {
                params,
                return_type,
                is_variadic,
                abi,
            } => self.resolve_function_type(params, return_type, *is_variadic, *abi),

            AxleType::Named {
                name, generic_args, ..
            } => self.resolve_named(name, generic_args),

            AxleType::Simd { lane, lanes } => {
                let lane_hir = self.resolve_nested(lane);
                // `VectorElem` answers the lane question once (numeric? which
                // signedness?) and `VectorShape` builds the `Vec` from it, so
                // this path and `parse_simd_vec_name` produce the same type —
                // hand-building gave `u8x16` a `signed: true` contradiction.
                let Some(elem) = VectorElem::from_hir_type(&lane_hir) else {
                    self.errors
                        .push(SemanticError::simd_lane_not_numeric(self.span));
                    return HirType::Error;
                };
                VectorShape::new(elem, *lanes).vec()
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
        let elem = self.resolve_nested(element_type);
        let size = match size {
            Some(n) => ArraySize::Static(n),
            None => ArraySize::Dynamic,
        };
        HirType::Array {
            elem: Box::new(elem),
            size,
        }
    }

    /// `fn(T1, T2) -> R` / variadic — every component
    /// recurses through `resolve` so the same span propagates.
    fn resolve_function_type(
        &mut self,
        params: &[AxleType],
        return_type: &AxleType,
        is_variadic: bool,
        abi: Option<axle_ast::declaration::ExternAbi>,
    ) -> HirType {
        HirType::Function(FunctionSig {
            params: params.iter().map(|t| self.resolve_nested(t)).collect(),
            return_type: Box::new(self.resolve_unstored(return_type)),
            is_variadic,
            // One surface ABI, and the match is exhaustive so a
            // second one has to answer here rather than inherit C's shape.
            abi: match abi {
                None => FnAbi::Axle,
                Some(ExternAbi::C) => FnAbi::C,
            },
        })
    }

    /// `Name<G…>` — three sub-cases:
    ///
    /// 1. Builtin single-arg wrappers (`Future<T>`)
    ///    surfaced as `HirType` variants directly.
    /// 2. Known user type id — looked up in `IdTable`. Class types
    ///    auto-wrap in `HeapOwned` because Axle classes are reference
    ///    types; a trait carrying arguments becomes a
    ///    [`HirType::TraitObject`].
    /// 3. Unknown name — `E0014` with `HirType::Error`, except
    ///    inside stdlib sources where implicit exception types
    ///    (IOException, …) fall back to `Unit`.
    fn resolve_named(&mut self, name: &str, generic_args: &[AxleType]) -> HirType {
        if let Some(range) = self.range_type(name, generic_args) {
            return range;
        }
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
            Some(ty) => self.trait_application(ty, generic_args),
            None => self.resolve_unknown_named(name),
        }
    }

    /// `Range<T>` written as a type: the value `a..b` materialises. A type the
    /// program declares under the same name shadows it, and a spelling without
    /// exactly one argument is left to the name lookup to refuse.
    fn range_type(&mut self, name: &str, generic_args: &[AxleType]) -> Option<HirType> {
        let [element] = generic_args else {
            return None;
        };
        if name != RANGE_TYPE_NAME {
            return None;
        }
        if tables::resolve_user_type_in(self.ids, self.sigs, name).is_some() {
            return None;
        }
        Some(HirType::Range(Box::new(self.resolve_nested(element))))
    }

    /// `resolved` as the **trait application** `generic_args` makes of it, or
    /// `resolved` itself for every other application — a class or struct is
    /// monomorphised by `stdlib_class::try_instantiate` (a distinct `TypeId`
    /// holds its arguments, so the resolver never sees it), and a bare name
    /// writes none.
    ///
    /// A trait is not monomorphised — one declaration carries the dispatch
    /// rows, the conformance edges and the RTTI path — so its arguments have
    /// nowhere else to live than the type. Building it here rather than at the
    /// entry point is what makes a *nested* application (`Source<i32>[]`,
    /// `Source<i32> | null`) resolve like a top-level one: this is the one
    /// place every position goes through.
    ///
    /// The arguments resolve in the position's own scope, so a `Source<T>`
    /// written inside a generic declaration carries `TypeParam(i)` and is bound
    /// where that declaration is instantiated.
    fn trait_application(&mut self, resolved: HirType, generic_args: &[AxleType]) -> HirType {
        if generic_args.is_empty() {
            return resolved;
        }
        let Some(trait_id) = resolved.peel_class_id() else {
            return resolved;
        };
        if !self.sigs.trait_type_ids.contains(&trait_id) {
            return resolved;
        }
        let args = generic_args
            .iter()
            .map(|arg| self.resolve_nested(arg))
            .collect();
        HirType::TraitObject { trait_id, args }
    }

    /// Resolve a builtin wrapper `Future<T>` / `Shared<T>` / `Weak<T>`.
    /// `Shared` / `Weak` take the bare `User(id)` element — the form
    /// `share new C` / `share` / `downgrade` stamp — peeling the
    /// `HeapOwned` a class name resolves to, so an annotated `Shared<Node>`
    /// unifies with the value's `HeapShared<Node>` instead of reading
    /// `HeapShared<Node*>`.
    fn resolve_builtin_generic(&mut self, name: &str, inner: &AxleType) -> HirType {
        // A task may finish with nothing; a shared block always holds something.
        let resolved_inner = Box::new(match name {
            FUTURE_TYPE_NAME => self.resolve_unstored(inner),
            _ => self.resolve_nested(inner),
        });
        match name {
            FUTURE_TYPE_NAME => HirType::Future(resolved_inner),
            // `Shared<T>` / `Weak<T>` take the bare `User(id)` element — peel
            // the owning wrap a class name resolves to so annotation and value
            // share one canonical form (see the doc).
            SHARED_TYPE_NAME => HirType::HeapShared(Box::new(peel_class_owner(*resolved_inner))),
            WEAK_TYPE_NAME => HirType::HeapWeak(Box::new(peel_class_owner(*resolved_inner))),
            // `builtin_generic_wrapper` returns `Some` only for the three names
            // above; a fourth means the two lists drifted — surface an internal
            // diagnostic rather than abort the process.
            _ => {
                self.errors
                    .push(SemanticError::builtin_generic_wrapper_desync(
                        name, self.span,
                    ));
                HirType::Error
            }
        }
    }

    /// A named type no table resolves. E0014 + [`HirType::Error`], except
    /// under [`UnknownExceptionPolicy::Degrade`], which is the one case that
    /// has a real reason.
    fn resolve_unknown_named(&mut self, name: &str) -> HirType {
        if matches!(self.unknown_exception, UnknownExceptionPolicy::Degrade)
            && naming::STDLIB_EXCEPTION_NAMES.contains(&name)
        {
            return HirType::Unit;
        }
        self.errors.push(self.ids.undefined_type(name, self.span));
        HirType::Error
    }
}

/// What an unresolved throwable name costs — and it is a fact about the
/// compilation, not a licence a source can claim.
///
/// A name that degrades to `Unit` is a name nothing downstream can check: the
/// `!` set it was written in holds a type with no class id, so
/// `exception_check` skips it. That is the shape under which the stdlib's error
/// contracts are weaker than user code's, and there is exactly one compilation
/// where it is unavoidable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum UnknownExceptionPolicy {
    /// Every unresolved name is E0014. User code, and the stdlib's own build:
    /// it runs `prediscover_stdlib_classes` first, so every class declared in
    /// any sibling module is already resolvable and a name that still fails is
    /// a name that is wrong.
    Reject,
    /// A name in `STDLIB_EXCEPTION_NAMES` becomes `Unit` instead.
    ///
    /// The runtime's own `.axle` sources declare contracts against classes the
    /// *stdlib* declares — `Closeable.close() ! IOException` — and the stdlib
    /// is built on top of the runtime, so at that point the declaration does
    /// not exist anywhere to be found. Closed over a named list, never open to
    /// whatever a source misspells: open, it absorbs a typo, `fn read(b :
    /// ByteBuffr)` types its parameter `void`, and the Axle signature silently
    /// stops matching its `#[axle_native]` shim — a divergence
    /// `axle_stdlib/build.rs` does not catch, because it compares the mangled
    /// *name* and not the effective parameter shape. The first thing that
    /// notices is the linker, or nothing at all.
    Degrade,
}

/// Strip the redundant `HeapOwned` a class name picks up when it is
/// the element of a `Shared<T>` / `Weak<T>` wrapper.
///
/// A class type resolves to `HeapOwned(User(id))` because Axle classes
/// are reference types (`resolve_user_type_in`). Inside a `HeapShared`
/// / `HeapWeak` wrapper that owning layer is redundant — the shared /
/// weak pointer already refers to the block — and it is *not* what the
/// runtime value carries (`share new C`, `share`,
/// `downgrade` all stamp a bare `User(id)` inner). Peeling it
/// here keeps the annotated form and the value form identical. A
/// non-class inner (struct `User(id)`, primitive, raw `Ptr`) carries no
/// such wrap and passes through unchanged.
fn peel_class_owner(ty: HirType) -> HirType {
    match ty {
        HirType::HeapOwned(inner) => *inner,
        other => other,
    }
}
