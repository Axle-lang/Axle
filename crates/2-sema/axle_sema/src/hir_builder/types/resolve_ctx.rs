//! The read-only structural walk: one `AxleType` variant to its `HirType`
//! counterpart, recursing on component types.
//!
//! Entry is [`super::resolve_type_in`], which builds the context and calls
//! [`ResolveCtx::resolve`]. Everything context-*sensitive* stays in the parent
//! module — lazy stdlib synthesis, generic-class instantiation — so this file
//! decides nothing that depends on what has been registered so far beyond the
//! two tables it is handed.

use axle_ast::{AxleType, ExternAbi};
use axle_diagnostics::Span;
use axle_hir::naming::{FUTURE_TYPE_NAME, SHARED_TYPE_NAME, TASK_TYPE_NAME, WEAK_TYPE_NAME};
use axle_hir::{naming, FnAbi};
use axle_hir::{ArraySize, FunctionSig, HirType, TupleShape, VectorElem, VectorShape};

use super::{names::builtin_generic_wrapper, names::parse_simd_vec_name, tables, type_param_index};
use crate::hir_builder::ctx::{IdTable, SignatureTable};
use crate::SemanticError;

/// Bundle of context threaded through every recursive `resolve_type_in`
/// call. The recursion is dense (every type constructor recurses on its
/// component types), so carrying the four references as fields lets each
/// recursion site stay a single-argument `self.resolve(inner)` call.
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
            AxleType::Pointer(Some(inner)) => HirType::Ptr(Some(Box::new(self.resolve(inner)))),

            AxleType::Array { element_type, size } => self.resolve_array(element_type, *size),

            AxleType::Nullable(inner) => HirType::Nullable(Box::new(self.resolve(inner))),
            AxleType::Range(inner) => HirType::Range(Box::new(self.resolve(inner))),
            AxleType::Task(inner) => HirType::Task(Box::new(self.resolve(inner))),
            AxleType::Future(inner) => HirType::Future(Box::new(self.resolve(inner))),

            // The written names ride through resolution: they are what
            // makes `size.w` resolvable, and `TupleShape::labelled` is
            // where a list that does not cover the elements is dropped.
            AxleType::Tuple(elems, labels) => HirType::Tuple(TupleShape::labelled(
                elems.iter().map(|t| self.resolve(t)).collect(),
                labels.clone(),
            )),

            AxleType::Function {
                params,
                return_type,
                is_async,
                is_variadic,
                abi,
            } => self.resolve_function_type(params, return_type, *is_async, *is_variadic, *abi),

            AxleType::Named {
                name, generic_args, ..
            } => self.resolve_named(name, generic_args),

            AxleType::Simd { lane, lanes } => {
                let lane_hir = self.resolve(lane);
                // `VectorElem` answers both halves of the lane question at
                // once — is it a numeric primitive, and which signedness is
                // it — and `VectorShape::vec` then builds the `Vec` from that
                // one answer: the **bit** type into `elem`, the signedness
                // into `signed`.
                //
                // Going through it is what keeps this path and
                // `parse_simd_vec_name` (which resolves the same `u8x16`
                // written as a name) producing the *same* type. Building the
                // `Vec` here by hand meant storing the lane type verbatim and
                // a `signed` decided separately, so `u8x16` resolved to
                // `elem: U8, signed: true` — a contradiction whose two halves
                // disagree, and which compares unequal to the identical type
                // from the other path while rendering identically to it.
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
        abi: Option<axle_ast::ExternAbi>,
    ) -> HirType {
        HirType::Function(FunctionSig {
            params: params.iter().map(|t| self.resolve(t)).collect(),
            return_type: Box::new(self.resolve(return_type)),
            is_async,
            is_variadic,
            // One surface ABI today, and the match is exhaustive so a
            // second one has to answer here rather than inherit C's shape.
            abi: match abi {
                None => FnAbi::Axle,
                Some(ExternAbi::C) => FnAbi::C,
            },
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

    /// A named type no table resolves. E0014 + [`HirType::Error`], except
    /// under [`UnknownExceptionPolicy::Degrade`], which is the one case that
    /// has a real reason.
    fn resolve_unknown_named(&mut self, name: &str) -> HirType {
        if matches!(self.unknown_exception, UnknownExceptionPolicy::Degrade)
            && naming::STDLIB_EXCEPTION_NAMES.contains(&name)
        {
            return HirType::Unit;
        }
        self.errors
            .push(SemanticError::undefined_type(name, self.span));
        HirType::Error
    }
}

/// What an unresolved throwable name costs — and it is a fact about the
/// compilation, not a licence a source can claim.
///
/// A name that degrades to `Unit` is a name nothing downstream can check: the
/// `!` set it was written in holds a type with no class id, so
/// `exception_check` skips it. That is the shape the stdlib's error contracts
/// were weaker than user code's under, and there is exactly one compilation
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
    /// ByteBuffr)` types its parameter `void`, assignability accepts `Unit` in
    /// both directions at a call argument, and the Axle signature silently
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
